//! Draws I420 video frames with OpenGL: three single-channel textures (Y, U, V) and a
//! fragment shader that converts YUV to RGB, so the CPU never converts or scales pixels.

use eframe::egui_glow;
use eframe::glow::{self, HasContext};
use vault_player::{uses_bt709, yuv_coefficients, Frame, PixelFormat, Recycler, LUMA_SCALE};

const VERTEX: &str = r#"
out vec2 v_uv;
void main() {
    // Full-viewport quad from gl_VertexID (triangle strip, no vertex buffer).
    vec2 p = vec2(float(gl_VertexID & 1), float((gl_VertexID >> 1) & 1));
    // Row 0 of the image is its top edge.
    v_uv = vec2(p.x, 1.0 - p.y);
    gl_Position = vec4(p * 2.0 - 1.0, 0.0, 1.0);
}
"#;

const FRAGMENT: &str = r#"
#ifdef GL_ES
precision mediump float;
#endif
uniform sampler2D u_y;
uniform sampler2D u_u;
uniform sampler2D u_v;
uniform vec4 u_coef;  // Rv, Gu, Gv, Bu
uniform float u_luma; // 255 / 219 for limited-range luma
uniform vec2 u_scale; // visible part of the frame (padding rows/columns excluded)
uniform vec2 u_max;   // last visible luma texel centre
uniform vec2 u_max_c; // last visible chroma texel centre
in vec2 v_uv;
out vec4 frag_color;
void main() {
    vec2 uv = v_uv * u_scale;
    vec2 uvc = min(uv, u_max_c);
    float y = u_luma * (texture(u_y, min(uv, u_max)).r - 16.0 / 255.0);
    float u = texture(u_u, uvc).r - 128.0 / 255.0;
    float v = texture(u_v, uvc).r - 128.0 / 255.0;
    vec3 rgb = vec3(y + u_coef.x * v, y - u_coef.y * u - u_coef.z * v, y + u_coef.w * u);
    frag_color = vec4(clamp(rgb, 0.0, 1.0), 1.0);
}
"#;

pub struct VideoRenderer {
    program: glow::Program,
    vao: glow::VertexArray,
    textures: [glow::Texture; 3],
    tex_sizes: [(i32, i32); 3],
    u_coef: Option<glow::UniformLocation>,
    u_luma: Option<glow::UniformLocation>,
    u_scale: Option<glow::UniformLocation>,
    u_max: Option<glow::UniformLocation>,
    u_max_c: Option<glow::UniformLocation>,
    /// Visible-area crop of the current frame, see `vault_player::crop_uv`.
    crop: [f32; 6],
    max_side: u32,
    bt709: bool,
    has_image: bool,
    /// Frame waiting for upload at the next paint.
    pending: Option<(Frame, Recycler)>,
}

impl VideoRenderer {
    /// Fails on GL contexts without GLSL 1.40 / ES 3.0 (single-channel textures, gl_VertexID);
    /// the caller then falls back to RGBA frames drawn by egui.
    pub fn new(gl: &glow::Context) -> Result<Self, String> {
        let version = egui_glow::ShaderVersion::get(gl);
        if !version.is_new_shader_interface() {
            return Err(format!("unsupported shader version {version:?}"));
        }
        unsafe {
            let program = gl.create_program()?;
            let mut shaders = Vec::new();
            for (kind, src) in [(glow::VERTEX_SHADER, VERTEX), (glow::FRAGMENT_SHADER, FRAGMENT)] {
                let shader = gl.create_shader(kind)?;
                gl.shader_source(shader, &format!("{}\n{}", version.version_declaration(), src));
                gl.compile_shader(shader);
                if !gl.get_shader_compile_status(shader) {
                    let log = gl.get_shader_info_log(shader);
                    gl.delete_shader(shader);
                    for s in shaders {
                        gl.delete_shader(s);
                    }
                    gl.delete_program(program);
                    return Err(log);
                }
                gl.attach_shader(program, shader);
                shaders.push(shader);
            }
            gl.link_program(program);
            for s in shaders {
                gl.detach_shader(program, s);
                gl.delete_shader(s);
            }
            if !gl.get_program_link_status(program) {
                let log = gl.get_program_info_log(program);
                gl.delete_program(program);
                return Err(log);
            }
            let vao = gl.create_vertex_array()?;
            let textures = [gl.create_texture()?, gl.create_texture()?, gl.create_texture()?];
            for t in textures {
                gl.bind_texture(glow::TEXTURE_2D, Some(t));
                gl.tex_parameter_i32(glow::TEXTURE_2D, glow::TEXTURE_MIN_FILTER, glow::LINEAR as i32);
                gl.tex_parameter_i32(glow::TEXTURE_2D, glow::TEXTURE_MAG_FILTER, glow::LINEAR as i32);
                gl.tex_parameter_i32(glow::TEXTURE_2D, glow::TEXTURE_WRAP_S, glow::CLAMP_TO_EDGE as i32);
                gl.tex_parameter_i32(glow::TEXTURE_2D, glow::TEXTURE_WRAP_T, glow::CLAMP_TO_EDGE as i32);
            }
            gl.bind_texture(glow::TEXTURE_2D, None);
            gl.use_program(Some(program));
            for (i, name) in ["u_y", "u_u", "u_v"].iter().enumerate() {
                gl.uniform_1_i32(gl.get_uniform_location(program, name).as_ref(), i as i32);
            }
            let u_coef = gl.get_uniform_location(program, "u_coef");
            let u_luma = gl.get_uniform_location(program, "u_luma");
            let u_scale = gl.get_uniform_location(program, "u_scale");
            let u_max = gl.get_uniform_location(program, "u_max");
            let u_max_c = gl.get_uniform_location(program, "u_max_c");
            gl.use_program(None);
            let max_side = gl.get_parameter_i32(glow::MAX_TEXTURE_SIZE).max(2048) as u32;
            Ok(Self {
                program,
                vao,
                textures,
                tex_sizes: [(0, 0); 3],
                u_coef,
                u_luma,
                u_scale,
                u_max,
                u_max_c,
                crop: [1.0, 1.0, 1.0, 1.0, 1.0, 1.0],
                max_side,
                bt709: true,
                has_image: false,
                pending: None,
            })
        }
    }

    /// Largest texture side the GPU accepts; frames are scaled down only beyond this.
    pub fn max_side(&self) -> u32 {
        self.max_side
    }

    /// Queue a frame for upload at the next paint. A frame still waiting is replaced.
    pub fn submit(&mut self, frame: Frame, recycler: Recycler) {
        if frame.layout.format != PixelFormat::I420 {
            recycler.recycle(frame);
            return;
        }
        if let Some((old, r)) = self.pending.replace((frame, recycler)) {
            r.recycle(old);
        }
    }

    /// Upload any queued frame, then draw the current one over the paint callback's viewport.
    pub fn paint(&mut self, gl: &glow::Context) {
        unsafe {
            if let Some((frame, recycler)) = self.pending.take() {
                self.upload(gl, &frame);
                recycler.recycle(frame);
            }
            if !self.has_image {
                return;
            }
            gl.use_program(Some(self.program));
            gl.bind_vertex_array(Some(self.vao));
            for (i, t) in self.textures.iter().enumerate() {
                gl.active_texture(glow::TEXTURE0 + i as u32);
                gl.bind_texture(glow::TEXTURE_2D, Some(*t));
            }
            let [rv, gu, gv, bu] = yuv_coefficients(self.bt709);
            gl.uniform_4_f32(self.u_coef.as_ref(), rv, gu, gv, bu);
            gl.uniform_1_f32(self.u_luma.as_ref(), LUMA_SCALE);
            let c = self.crop;
            gl.uniform_2_f32(self.u_scale.as_ref(), c[0], c[1]);
            gl.uniform_2_f32(self.u_max.as_ref(), c[2], c[3]);
            gl.uniform_2_f32(self.u_max_c.as_ref(), c[4], c[5]);
            gl.draw_arrays(glow::TRIANGLE_STRIP, 0, 4);
            gl.active_texture(glow::TEXTURE0);
            gl.bind_vertex_array(None);
        }
    }

    unsafe fn upload(&mut self, gl: &glow::Context, frame: &Frame) {
        unsafe {
            let old_align = gl.get_parameter_i32(glow::UNPACK_ALIGNMENT);
            gl.pixel_store_i32(glow::UNPACK_ALIGNMENT, 1);
            gl.active_texture(glow::TEXTURE0);
            for i in 0..3 {
                let p = frame.layout.planes[i];
                let (w, h) = (p.pitch as i32, p.lines as i32);
                gl.bind_texture(glow::TEXTURE_2D, Some(self.textures[i]));
                let data = glow::PixelUnpackData::Slice(Some(frame.plane(i)));
                if self.tex_sizes[i] == (w, h) {
                    gl.tex_sub_image_2d(glow::TEXTURE_2D, 0, 0, 0, w, h, glow::RED, glow::UNSIGNED_BYTE, data);
                } else {
                    gl.tex_image_2d(glow::TEXTURE_2D, 0, glow::R8 as i32, w, h, 0, glow::RED, glow::UNSIGNED_BYTE, data);
                    self.tex_sizes[i] = (w, h);
                }
            }
            gl.bind_texture(glow::TEXTURE_2D, None);
            gl.pixel_store_i32(glow::UNPACK_ALIGNMENT, old_align);
        }
        self.bt709 = uses_bt709(frame.width, frame.height);
        self.crop = vault_player::crop_uv(frame.width, frame.height, frame.visible);
        self.has_image = true;
    }

    /// Forget the last frame and shrink the textures to one black pixel, so no decrypted
    /// picture stays in GPU memory after playback ends or the library is locked.
    pub fn release(&mut self, gl: &glow::Context) {
        if let Some((frame, recycler)) = self.pending.take() {
            recycler.recycle(frame);
        }
        if !self.has_image {
            return;
        }
        unsafe {
            let old_align = gl.get_parameter_i32(glow::UNPACK_ALIGNMENT);
            gl.pixel_store_i32(glow::UNPACK_ALIGNMENT, 1);
            gl.active_texture(glow::TEXTURE0);
            for (i, t) in self.textures.iter().enumerate() {
                gl.bind_texture(glow::TEXTURE_2D, Some(*t));
                let black = [0u8];
                gl.tex_image_2d(
                    glow::TEXTURE_2D, 0, glow::R8 as i32, 1, 1, 0, glow::RED, glow::UNSIGNED_BYTE,
                    glow::PixelUnpackData::Slice(Some(&black)),
                );
                self.tex_sizes[i] = (1, 1);
            }
            gl.bind_texture(glow::TEXTURE_2D, None);
            gl.pixel_store_i32(glow::UNPACK_ALIGNMENT, old_align);
        }
        self.has_image = false;
    }

    /// Free all GL objects (app exit).
    pub fn destroy(&mut self, gl: &glow::Context) {
        self.release(gl);
        unsafe {
            for t in self.textures {
                gl.delete_texture(t);
            }
            gl.delete_vertex_array(self.vao);
            gl.delete_program(self.program);
        }
    }
}
