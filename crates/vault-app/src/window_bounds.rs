//! Size limit of the main window, and its position and size between launches.

use egui::{pos2, vec2, Pos2, Vec2, ViewportInfo};
use serde_json::{json, Value};

/// Narrower than half of a small laptop display. Every screen still fits at this size.
pub const MIN_SIZE: Vec2 = Vec2::new(480.0, 480.0);
pub const DEFAULT_SIZE: Vec2 = Vec2::new(1280.0, 800.0);

/// Bounds to remember. `None` in full screen or while minimized, so the last normal size stays.
pub fn to_save(v: &ViewportInfo) -> Option<Value> {
    if v.fullscreen == Some(true) || v.minimized == Some(true) {
        return None;
    }
    // Restoring sets the size of the content, not of the frame. Saving the frame's size would
    // make the window taller by its title bar at every launch.
    let (position, size) = (v.outer_rect?.min, v.inner_rect?.size());
    Some(json!({"x": position.x, "y": position.y, "width": size.x, "height": size.y}))
}

/// Position and content size to open the window with.
pub fn restore(saved: Option<&Value>) -> Option<(Pos2, Vec2)> {
    let get = |key: &str| Some(saved?.get(key)?.as_f64()? as f32);
    let size = vec2(get("width")?, get("height")?).max(MIN_SIZE);
    Some((pos2(get("x")?, get("y")?), size))
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui::Rect;

    /// A window whose content is `size`, with a 28 px title bar above it.
    fn viewport(size: Vec2) -> ViewportInfo {
        ViewportInfo {
            inner_rect: Some(Rect::from_min_size(pos2(100.0, 78.0), size)),
            outer_rect: Some(Rect::from_min_size(pos2(100.0, 50.0), size + vec2(0.0, 28.0))),
            ..Default::default()
        }
    }

    #[test]
    fn keeps_the_size_across_launches() {
        let saved = to_save(&viewport(vec2(700.0, 500.0)));
        assert_eq!(restore(saved.as_ref()), Some((pos2(100.0, 50.0), vec2(700.0, 500.0))));
    }

    #[test]
    fn allows_small_windows_down_to_the_minimum() {
        let small = json!({"x": 0.0, "y": 0.0, "width": 600.0, "height": 500.0});
        assert_eq!(restore(Some(&small)), Some((pos2(0.0, 0.0), vec2(600.0, 500.0))));
        let tiny = json!({"x": 0.0, "y": 0.0, "width": 100.0, "height": 100.0});
        assert_eq!(restore(Some(&tiny)), Some((pos2(0.0, 0.0), MIN_SIZE)));
    }

    #[test]
    fn ignores_full_screen_and_minimized() {
        let mut v = viewport(vec2(700.0, 500.0));
        v.fullscreen = Some(true);
        assert_eq!(to_save(&v), None);
        let mut v = viewport(vec2(700.0, 500.0));
        v.minimized = Some(true);
        assert_eq!(to_save(&v), None);
    }

    #[test]
    fn ignores_missing_or_broken_values() {
        assert_eq!(restore(None), None);
        assert_eq!(restore(Some(&Value::Null)), None);
        let no_height = json!({"x": 0.0, "y": 0.0, "width": 600.0});
        assert_eq!(restore(Some(&no_height)), None);
    }
}
