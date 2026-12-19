//! Theme colors and metrics used by [`crate::Ui`] widgets.

/// Visual theme for [`crate::Ui`] widgets.
///
/// All colors are linear RGBA with alpha in `0..=1`; all metrics are physical
/// pixels except `scale`, which multiplies the built-in 8x8 bitmap font and a
/// few widget metrics. `scale` should stay positive.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Theme {
    /// Background fill of panels and input fields.
    pub panel: [f32; 4],
    /// One-pixel border color for panels and widgets.
    pub panel_border: [f32; 4],
    /// Primary text color.
    pub text: [f32; 4],
    /// Secondary text color, also used for disabled labels and handles.
    pub text_dim: [f32; 4],
    /// Accent color for selection, slider fill and the text-input caret.
    pub accent: [f32; 4],
    /// Surface color of a hovered widget.
    pub hover: [f32; 4],
    /// Surface color of a pressed widget.
    pub pressed: [f32; 4],
    /// Fill color used for disabled widgets.
    pub disabled: [f32; 4],
    /// Color of the focus ring drawn around focused widgets.
    pub focus: [f32; 4],
    /// Color reserved for errors or destructive states.
    pub danger: [f32; 4],
    /// Color reserved for success or confirmation states.
    pub success: [f32; 4],
    /// Multiplier applied to the 8x8 bitmap font and widget metrics.
    pub scale: f32,
    /// Default padding inside panels, fields and buttons, in pixels.
    pub padding: f32,
    /// Default gap between items produced by layout helpers, in pixels.
    pub gap: f32,
}

impl Theme {
    /// The default dark theme.
    pub const DARK: Theme = Theme {
        panel: [0.07, 0.08, 0.11, 0.92],
        panel_border: [0.28, 0.32, 0.40, 1.0],
        text: [0.92, 0.94, 0.98, 1.0],
        text_dim: [0.55, 0.60, 0.68, 1.0],
        accent: [0.30, 0.65, 1.00, 1.0],
        hover: [0.16, 0.21, 0.30, 1.0],
        pressed: [0.22, 0.30, 0.44, 1.0],
        disabled: [0.13, 0.15, 0.18, 0.85],
        focus: [0.95, 0.80, 0.30, 1.0],
        danger: [0.90, 0.32, 0.32, 1.0],
        success: [0.35, 0.78, 0.42, 1.0],
        scale: 1.0,
        padding: 6.0,
        gap: 8.0,
    };

    /// Returns [`Theme::DARK`], the same value as [`Theme::default`].
    pub fn dark() -> Self {
        Self::DARK
    }
}

impl Default for Theme {
    fn default() -> Self {
        Self::DARK
    }
}
