//! Per-widget response type and internal widget registry entries.

use crate::UiKey;

/// Result of a widget call for the current frame.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Response {
    /// The pointer is over this widget and no later-drawn widget covers it.
    ///
    /// Disabled widgets are never hovered. Non-interactive helpers (`label`,
    /// `panel`, `progress`) report raw pointer containment without z-order.
    pub hovered: bool,
    /// The pointer is held down inside this widget after a press that started
    /// inside it. Buttons, checkboxes and text inputs cancel this when the
    /// pointer leaves while pressed; sliders keep the drag captured.
    pub pressed: bool,
    /// The widget was activated this frame: the pointer was released inside
    /// after a press that started inside, or `Enter` / `Space` was pressed
    /// while the widget was focused.
    pub clicked: bool,
    /// The widget wrote a different value this frame: a checkbox/toggle
    /// flipped, a slider moved (including clamping) or a text input changed.
    pub changed: bool,
    /// The widget currently owns keyboard focus.
    pub focused: bool,
    /// Focus moved to this widget during this frame.
    pub just_focused: bool,
    /// Whether the widget responded to input at all this frame.
    pub enabled: bool,
}

impl Response {
    /// Neutral response: no interaction, `enabled` is `true`.
    pub fn none() -> Self {
        Self {
            hovered: false,
            pressed: false,
            clicked: false,
            changed: false,
            focused: false,
            just_focused: false,
            enabled: true,
        }
    }
}

impl Default for Response {
    fn default() -> Self {
        Self::none()
    }
}

/// One interactive widget recorded during a frame, in draw order.
#[derive(Clone, Copy, Debug)]
pub(crate) struct WidgetEntry {
    pub(crate) id: u64,
    pub(crate) rect: [f32; 4],
    /// Effective clip rectangle when the widget was registered; hover and
    /// pointer press require the pointer inside both `rect` and `clip`.
    pub(crate) clip: [f32; 4],
    pub(crate) enabled: bool,
}

/// Whether `key` activates a focused button, checkbox or toggle.
pub(crate) fn is_activation(key: UiKey) -> bool {
    matches!(key, UiKey::Enter | UiKey::Char(' '))
}

/// Deterministic FNV-1a hash of a widget identifier.
pub(crate) fn widget_id(id: &str) -> u64 {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for byte in id.bytes() {
        hash ^= u64::from(byte);
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    hash
}
