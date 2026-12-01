//! D-03 input routing v0.
//!
//! Platform shells collect raw input (winit or the native toolkit); this crate
//! maps it to `lssmj_view::InputEvent`, using the current frame's hit table to
//! fill `hit`. It owns no window, renderer, focus policy or IME UI.
//!
//! v0 `InputEvent` only has `kind` / `hit` / `text`. Pointer phase, key name and
//! wheel delta are carried in `text` until view-api grows dedicated fields.

#![forbid(unsafe_code)]

use lssmj_view::{HitEntry, InputEvent, InputKind};

#[derive(Clone, Debug, PartialEq)]
pub enum RawInput {
    PointerMove { x: f32, y: f32 },
    PointerDown { x: f32, y: f32 },
    PointerUp { x: f32, y: f32 },
    Wheel { delta: f32 },
    Key { key: String },
    Text { text: String },
    Ime { text: String },
    Focus { focused: bool },
}

#[derive(Debug)]
pub struct InputRouter {
    frame_id: u64,
    hits: Vec<HitEntry>,
    hover_hit: Option<u32>,
    focus_hit: Option<u32>,
}

impl InputRouter {
    pub fn new(frame_id: u64, hits: Vec<HitEntry>) -> Self {
        Self {
            frame_id,
            hits,
            hover_hit: None,
            focus_hit: None,
        }
    }

    /// Swap in the hit table of a freshly presented frame. Focus survives only
    /// if its id still exists in the new table.
    pub fn set_frame(&mut self, frame_id: u64, hits: Vec<HitEntry>) {
        if self
            .focus_hit
            .is_some_and(|id| !hits.iter().any(|hit| hit.id == id))
        {
            self.focus_hit = None;
        }
        self.hover_hit = None;
        self.frame_id = frame_id;
        self.hits = hits;
    }

    pub fn frame_id(&self) -> u64 {
        self.frame_id
    }

    pub fn hits(&self) -> &[HitEntry] {
        &self.hits
    }

    pub fn hover_hit(&self) -> Option<u32> {
        self.hover_hit
    }

    pub fn focus_hit(&self) -> Option<u32> {
        self.focus_hit
    }

    pub fn route(&mut self, raw: RawInput) -> InputEvent {
        let (kind, hit, text) = match raw {
            RawInput::PointerMove { x, y } => {
                let hit = self.hit_at(x, y);
                self.hover_hit = hit;
                (InputKind::Pointer, hit, Some("move".to_owned()))
            }
            RawInput::PointerDown { x, y } => {
                let hit = self.hit_at(x, y);
                self.hover_hit = hit;
                self.focus_hit = hit;
                (InputKind::Pointer, hit, Some("down".to_owned()))
            }
            RawInput::PointerUp { x, y } => {
                let hit = self.hit_at(x, y);
                self.hover_hit = hit;
                (InputKind::Pointer, hit, Some("up".to_owned()))
            }
            RawInput::Wheel { delta } => (
                InputKind::Wheel,
                self.focus_target(),
                Some(delta.to_string()),
            ),
            RawInput::Key { key } => (InputKind::Key, self.focus_target(), Some(key)),
            RawInput::Text { text } => (InputKind::Text, self.focus_target(), Some(text)),
            RawInput::Ime { text } => (InputKind::Ime, self.focus_target(), Some(text)),
            RawInput::Focus { focused } => (
                InputKind::Focus,
                self.focus_target(),
                Some(focused.to_string()),
            ),
        };
        InputEvent {
            frame_id: self.frame_id,
            kind,
            hit,
            text,
        }
    }

    fn focus_target(&self) -> Option<u32> {
        self.focus_hit.or(self.hover_hit)
    }

    /// Topmost hit: `hits` is in draw order, so later entries win.
    fn hit_at(&self, x: f32, y: f32) -> Option<u32> {
        self.hits
            .iter()
            .rev()
            .find(|hit| {
                let [rx, ry, rw, rh] = hit.rect;
                x >= rx && y >= ry && x < rx + rw && y < ry + rh
            })
            .map(|hit| hit.id)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hits() -> Vec<HitEntry> {
        vec![
            HitEntry {
                id: 10,
                rect: [0.0, 0.0, 100.0, 100.0],
            },
            HitEntry {
                id: 20,
                rect: [20.0, 20.0, 40.0, 40.0],
            },
        ]
    }

    #[test]
    fn overlapping_hits_use_topmost() {
        let mut router = InputRouter::new(1, hits());
        let event = router.route(RawInput::PointerDown { x: 30.0, y: 30.0 });
        assert_eq!(event.kind, InputKind::Pointer);
        assert_eq!(event.hit, Some(20));
        assert_eq!(event.text.as_deref(), Some("down"));
        assert_eq!(event.frame_id, 1);
    }

    #[test]
    fn outside_hit_table_is_none() {
        let mut router = InputRouter::new(1, hits());
        let event = router.route(RawInput::PointerMove { x: 200.0, y: 30.0 });
        assert_eq!(event.hit, None);
        assert_eq!(router.hover_hit(), None);
        assert_eq!(router.focus_hit(), None);
    }

    #[test]
    fn pointer_down_sets_focus_for_key_and_text() {
        let mut router = InputRouter::new(1, hits());
        router.route(RawInput::PointerDown { x: 10.0, y: 10.0 });
        assert_eq!(router.focus_hit(), Some(10));
        let key = router.route(RawInput::Key {
            key: "Space".to_owned(),
        });
        assert_eq!(key.kind, InputKind::Key);
        assert_eq!(key.hit, Some(10));
        assert_eq!(key.text.as_deref(), Some("Space"));
        let text = router.route(RawInput::Text {
            text: "hi".to_owned(),
        });
        assert_eq!(text.kind, InputKind::Text);
        assert_eq!(text.hit, Some(10));
        assert_eq!(text.text.as_deref(), Some("hi"));
    }

    #[test]
    fn set_frame_clears_focus_if_id_disappears() {
        let mut router = InputRouter::new(1, hits());
        router.route(RawInput::PointerDown { x: 10.0, y: 10.0 });
        assert_eq!(router.focus_hit(), Some(10));
        router.set_frame(
            2,
            vec![HitEntry {
                id: 20,
                rect: [20.0, 20.0, 40.0, 40.0],
            }],
        );
        assert_eq!(router.focus_hit(), None);
        let key = router.route(RawInput::Key {
            key: "A".to_owned(),
        });
        assert_eq!(key.hit, None);
    }
}
