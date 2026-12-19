//! Per-frame pointer, wheel, keyboard and IME input for [`crate::Ui`].

/// Keyboard events understood by the toolkit.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum UiKey {
    /// Move focus to the next enabled widget in registration order.
    Tab,
    /// Move focus to the previous enabled widget (Shift+Tab).
    BackTab,
    /// Activate the focused button, checkbox or toggle. Inserts a `\n` line
    /// break in a focused [`crate::Ui::text_area_with_font`] /
    /// [`crate::Ui::text_area_with_family`]; ignored by single-line text
    /// inputs.
    Enter,
    /// Application-level cancel. The toolkit never consumes it; handle it in
    /// the application (for example by calling [`crate::Ui::clear_focus`]).
    Escape,
    /// Delete the character before the caret of a focused text input (or the
    /// selected range of a font-rendered input; see
    /// [`crate::Ui::text_input_with_font`]). For the bitmap `text_input` it
    /// deletes the last committed character.
    Backspace,
    /// Delete the character after the caret of a focused Unicode text input
    /// (or its selected range). Ignored by the bitmap `text_input`, sliders
    /// and other widgets.
    Delete,
    /// Move a focused slider left (decrease) or the caret of a focused
    /// Unicode text input one character left. With
    /// [`UiInput::shift_down`] the selection anchor stays put and the
    /// selection is extended/collapsed towards the left.
    Left,
    /// Move a focused slider right (increase) or the caret of a focused
    /// Unicode text input one character right. With [`UiInput::shift_down`]
    /// the selection anchor stays put.
    Right,
    /// Move the caret of a focused Unicode text input to the start of the
    /// text (single line) or of the current logical line (text area). With
    /// [`UiInput::shift_down`] the selection anchor stays put. Ignored by
    /// the bitmap `text_input`, sliders and other widgets.
    Home,
    /// Move the caret of a focused Unicode text input to the end of the text
    /// (single line) or of the current logical line (text area). With
    /// [`UiInput::shift_down`] the selection anchor stays put. Ignored by
    /// the bitmap `text_input`, sliders and other widgets.
    End,
    /// Move a focused slider up (increase) or the caret of a focused text
    /// area to the visual row above, keeping the visual column as closely as
    /// possible. With [`UiInput::shift_down`] the selection anchor stays put.
    Up,
    /// Move a focused slider down (decrease) or the caret of a focused text
    /// area to the visual row below, keeping the visual column as closely as
    /// possible. With [`UiInput::shift_down`] the selection anchor stays put.
    Down,
    /// Select the whole text of a focused Unicode text input / text area.
    /// Ignored by other widgets.
    SelectAll,
    /// Copy the selected text of a focused Unicode text input / text area
    /// into [`crate::Ui::take_clipboard_writes`] without changing the text.
    /// Works in read-only inputs; ignored by other widgets.
    Copy,
    /// Copy the selected text into [`crate::Ui::take_clipboard_writes`] and
    /// delete it from the value. Rejected while the input is read-only or
    /// disabled.
    Cut,
    /// Insert the text of [`UiInput::clipboard`] at the caret, replacing the
    /// selection. Rejected while the input is read-only or disabled.
    Paste,
    /// Printable character. The bitmap [`crate::Ui::text_input`] inserts it
    /// only when it is printable ASCII; [`crate::Ui::text_input_with_font`]
    /// inserts any non-control character at its caret;
    /// [`crate::Ui::text_area_with_font`] additionally treats `'\n'` as a
    /// line break. Other widgets ignore it except for `Char(' ')`, which
    /// activates a focused button, checkbox or toggle. Committed Unicode text
    /// arrives through [`UiInput::ime_commit`] (or as `Char` for the Unicode
    /// text inputs).
    ///
    /// While [`UiInput::ctrl_down`] is set, the letters `a`, `c`, `x` and `v`
    /// (either case) are interpreted as [`UiKey::SelectAll`], `Copy`, `Cut`
    /// and `Paste` by the Unicode text inputs instead of being inserted, and
    /// other `Char` events are ignored by them.
    Char(char),
}

/// One frame of pointer, wheel, keyboard and IME input.
///
/// # Semantics
///
/// This is a snapshot for a single frame:
///
/// * `pointer_pos` is the current pointer position in physical pixels.
/// * `pointer_down` is the button level *after* this frame's events.
/// * `pointer_pressed` / `pointer_released` are one-frame edges that happened
///   during this frame. A synthesized click sets both.
/// * `wheel` accumulates wheel deltas for the frame; positive scrolls up/away.
/// * `key_events` holds key events in arrival order for this frame.
/// * `focus_lost` asks [`crate::Ui::begin`] to drop focus and all in-flight
///   press/drag state and to ignore this frame's pointer, key and IME events.
/// * `ime_preedit` is a snapshot of the current IME composition text (not yet
///   committed); the host replaces it on every frame with
///   [`UiInput::push_preedit`] and clears it when composition ends.
/// * `ime_commit` holds the strings committed by the IME during this frame,
///   in order; append with [`UiInput::push_ime_commit`]. A frame may carry
///   several commits.
/// * `shift_down` and `ctrl_down` are held-modifier snapshots for the frame's
///   pointer/key events (`winit` hosts update them from the last key event of
///   the frame). They default to `false`; the old constructors and
///   [`UiInput::push_key`] keep working unchanged.
/// * `clipboard` is the host's clipboard text snapshot for the frame, read by
///   paste commands. The toolkit never reads the system clipboard itself: the
///   host copies its clipboard contents into `clipboard` before
///   [`crate::Ui::begin`] and writes the strings returned by
///   [`crate::Ui::take_clipboard_writes`] back after the frame.
///
/// The struct can be rebuilt from scratch every frame or reused by calling
/// [`UiInput::clear`] after each frame, which keeps `pointer_pos`,
/// `pointer_down`, the held-modifier snapshots (`shift_down`, `ctrl_down`)
/// and `clipboard` but drops the one-frame fields (including the IME preedit
/// snapshot and commit events).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct UiInput {
    /// Pointer position in physical pixels, top-left origin.
    pub pointer_pos: [f32; 2],
    /// Whether the primary pointer button is held down after this frame.
    pub pointer_down: bool,
    /// One-frame edge: the pointer button was pressed during this frame.
    pub pointer_pressed: bool,
    /// One-frame edge: the pointer button was released during this frame.
    pub pointer_released: bool,
    /// Accumulated wheel delta for this frame; positive scrolls up/away.
    pub wheel: f32,
    /// Key events in arrival order for this frame.
    pub key_events: Vec<UiKey>,
    /// Window or device focus was lost during this frame.
    pub focus_lost: bool,
    /// Current IME composition text snapshot (uncommitted, display only).
    pub ime_preedit: String,
    /// IME commit strings produced during this frame, in arrival order.
    pub ime_commit: Vec<String>,
    /// Whether a Shift key was held for this frame's events.
    ///
    /// Shift+Left/Right/Home/End/Up/Down extend the selection of a focused
    /// Unicode text input or text area, and Shift+click extends the selection
    /// from its anchor. Held-key state: [`UiInput::clear`] does not reset it.
    pub shift_down: bool,
    /// Whether a Control key was held for this frame's events.
    ///
    /// The Unicode text inputs interpret `Char('a'/'c'/'x'/'v')` (either
    /// case) as select-all/copy/cut/paste while this is `true`. Held-key
    /// state: [`UiInput::clear`] does not reset it.
    pub ctrl_down: bool,
    /// Host clipboard text snapshot for this frame.
    ///
    /// Paste commands insert this text. It defaults to empty and
    /// [`UiInput::clear`] does not reset it (it is a host-provided snapshot,
    /// not a one-frame edge).
    pub clipboard: String,
}

impl UiInput {
    /// Empty input for a frame: pointer at the origin, no events, modifiers
    /// released and an empty clipboard snapshot.
    pub fn new() -> Self {
        Self::default()
    }

    /// Clears one-frame fields while keeping pointer position, button level,
    /// the held-modifier snapshots (`shift_down`, `ctrl_down`) and the
    /// `clipboard` snapshot.
    ///
    /// Clears the press/release edges, `wheel`, `key_events`, `focus_lost`,
    /// and also the IME fields (`ime_preedit` and `ime_commit`). Call this
    /// after [`crate::Ui::begin`] when reusing one `UiInput` across frames;
    /// building a fresh `UiInput` every frame is equally valid.
    pub fn clear(&mut self) {
        self.pointer_pressed = false;
        self.pointer_released = false;
        self.wheel = 0.0;
        self.key_events.clear();
        self.focus_lost = false;
        self.ime_preedit.clear();
        self.ime_commit.clear();
    }

    /// Moves the pointer without changing its button level.
    pub fn at(&mut self, pos: [f32; 2]) {
        self.pointer_pos = pos;
    }

    /// Moves the pointer and records a press edge with `pointer_down = true`.
    pub fn press(&mut self, pos: [f32; 2]) {
        self.at(pos);
        self.pointer_down = true;
        self.pointer_pressed = true;
    }

    /// Moves the pointer and records a release edge with `pointer_down = false`.
    pub fn release(&mut self, pos: [f32; 2]) {
        self.at(pos);
        self.pointer_down = false;
        self.pointer_released = true;
    }

    /// Adds wheel delta for the frame; positive scrolls up/away.
    pub fn scroll(&mut self, delta: f32) {
        self.wheel += delta;
    }

    /// Queues a key event.
    pub fn push_key(&mut self, key: UiKey) {
        self.key_events.push(key);
    }

    /// Queues a character as [`UiKey::Char`].
    pub fn push_char(&mut self, character: char) {
        self.key_events.push(UiKey::Char(character));
    }

    /// Replaces the IME composition snapshot with `text`.
    ///
    /// Pass the empty string when composition ends without a commit; the
    /// snapshot is display-only and never becomes part of a text input value.
    pub fn push_preedit(&mut self, text: &str) {
        self.ime_preedit.clear();
        self.ime_preedit.push_str(text);
    }

    /// Appends one IME commit string for this frame.
    ///
    /// Multiple calls accumulate in order; each string is committed to the
    /// focused text input as a whole (appended to the value by the bitmap
    /// `text_input`, inserted at the caret by
    /// [`crate::Ui::text_input_with_font`] / `text_area_with_font`, replacing
    /// a selection; truncated only at the `max_chars` character boundary).
    pub fn push_ime_commit(&mut self, text: &str) {
        self.ime_commit.push(text.to_owned());
    }
}
