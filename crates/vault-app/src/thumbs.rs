use egui::{ColorImage, Context, TextureHandle, TextureOptions};
use rusqlite::Connection;
use std::collections::{HashMap, HashSet};
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::{Arc, Mutex};
use vault_core::Library;

type Req = (u64, String, String); // (generation, media id, thumbnail ref)
type Res = (u64, String, Option<ColorImage>);

#[derive(Default)]
struct Source {
    generation: u64,
    library: Option<Library>,
}

/// Background thumbnail decoder + texture cache. Each worker keeps one DB connection per library.
pub struct Thumbs {
    tx: Sender<Req>,
    rx: Receiver<Res>,
    source: Arc<Mutex<Source>>,
    generation: u64,
    cache: HashMap<String, Option<TextureHandle>>,
    pending: HashSet<String>,
}

pub fn decode_bytes(bytes: &[u8], max_side: u32) -> Option<ColorImage> {
    let img = image::load_from_memory(bytes).ok()?;
    let img = if img.width().max(img.height()) > max_side { img.thumbnail(max_side, max_side) } else { img };
    let rgba = img.to_rgba8();
    Some(ColorImage::from_rgba_unmultiplied([rgba.width() as usize, rgba.height() as usize], rgba.as_raw()))
}

impl Thumbs {
    pub fn new(ctx: &Context) -> Self {
        let (tx, req_rx) = channel::<Req>();
        let (res_tx, rx) = channel::<Res>();
        let req_rx = Arc::new(Mutex::new(req_rx));
        let source = Arc::new(Mutex::new(Source::default()));
        for _ in 0..3 {
            let (req_rx, res_tx, ctx, source) = (req_rx.clone(), res_tx.clone(), ctx.clone(), source.clone());
            std::thread::spawn(move || {
                let mut conn: Option<(u64, Connection)> = None;
                loop {
                    let job = req_rx.lock().unwrap().recv();
                    let Ok((gen, id, thumb_ref)) = job else { break };
                    let (cur_gen, lib) = {
                        let s = source.lock().unwrap();
                        (s.generation, s.library.clone())
                    };
                    let img = match lib {
                        Some(lib) if gen == cur_gen => {
                            if conn.as_ref().map(|(g, _)| *g) != Some(gen) {
                                conn = lib.open_connection().ok().map(|c| (gen, c));
                            }
                            conn.as_ref()
                                .and_then(|(_, c)| lib.read_with(c, &thumb_ref).ok())
                                .and_then(|b| decode_bytes(&b, 512))
                        }
                        _ => {
                            conn = None;
                            None
                        }
                    };
                    if res_tx.send((gen, id, img)).is_err() {
                        break;
                    }
                    ctx.request_repaint();
                }
            });
        }
        Self { tx, rx, source, generation: 0, cache: HashMap::new(), pending: HashSet::new() }
    }

    /// Point the workers at a (new) library, or `None` on lock. Drops all cached textures.
    pub fn set_library(&mut self, lib: Option<Library>) {
        self.generation += 1;
        let mut s = self.source.lock().unwrap();
        s.generation = self.generation;
        s.library = lib;
        drop(s);
        self.cache.clear();
        self.pending.clear();
    }

    pub fn poll(&mut self, ctx: &Context) {
        while let Ok((gen, id, img)) = self.rx.try_recv() {
            if gen != self.generation {
                continue;
            }
            self.pending.remove(&id);
            let tex = img.map(|i| ctx.load_texture(format!("thumb-{id}"), i, TextureOptions::LINEAR));
            self.cache.insert(id, tex);
        }
    }

    pub fn get(&mut self, id: &str, thumb_ref: Option<&str>) -> Option<&TextureHandle> {
        if !self.cache.contains_key(id) && !self.pending.contains(id) {
            if let Some(r) = thumb_ref {
                self.pending.insert(id.to_string());
                let _ = self.tx.send((self.generation, id.to_string(), r.to_string()));
            }
        }
        self.cache.get(id).and_then(|t| t.as_ref())
    }

    pub fn invalidate(&mut self, id: &str) {
        self.cache.remove(id);
        self.pending.remove(id);
    }
}
