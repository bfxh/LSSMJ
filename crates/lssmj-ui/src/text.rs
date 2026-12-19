//! Rich-text styles and the shared line-breaking layout used by
//! [`crate::UiCanvas::text_wrapped`] and [`crate::UiCanvas::rich_text`].
//!
//! Layout works on character cells of `8 * scale` pixels; the line height of a
//! line is the largest glyph cell on that line. Line breaking is greedy:
//!
//! * explicit `\n` starts a new line (an empty line still occupies its line
//!   height);
//! * runs of spaces are the preferred break opportunity, and trailing spaces
//!   are dropped from the end of every line;
//! * a run of ASCII non-space characters is kept together as one word unless
//!   the word is wider than the full line, in which case it is broken by
//!   character;
//! * every non-ASCII non-space character is treated as its own breakable unit,
//!   so CJK and other unspaced scripts wrap per character.

/// Minimum effective glyph scale shared by wrapped and rich text.
///
/// Matches the clamp applied by [`crate::UiCanvas::text`].
pub(crate) const MIN_SCALE: f32 = 0.25;

/// Tolerance used when comparing accumulated widths against `max_width`.
const FIT_EPSILON: f32 = 1e-4;

/// Style of one rich-text span.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TextStyle {
    /// Glyph color (linear RGBA).
    pub color: [f32; 4],
    /// Glyph scale. Values below `0.25` are clamped to `0.25` for layout and
    /// drawing, matching [`crate::UiCanvas::text`].
    pub scale: f32,
    /// Draws a line along the bottom row of each glyph cell.
    pub underline: bool,
    /// Draws a line through the middle of each glyph cell.
    pub strikethrough: bool,
    /// Optional background block drawn behind each glyph cell, before the
    /// glyphs and decoration lines.
    pub background: Option<[f32; 4]>,
}

impl Default for TextStyle {
    fn default() -> Self {
        Self {
            color: [1.0, 1.0, 1.0, 1.0],
            scale: 1.0,
            underline: false,
            strikethrough: false,
            background: None,
        }
    }
}

/// One run of text sharing a single [`TextStyle`].
#[derive(Clone, Debug, PartialEq)]
pub struct Span {
    /// Text of the span. `\n` forces a line break; spaces are preferred break
    /// opportunities.
    pub text: String,
    /// Style applied to every character of [`Span::text`].
    pub style: TextStyle,
}

impl Span {
    /// Creates a span from its text and style.
    pub fn new(text: impl Into<String>, style: TextStyle) -> Self {
        Self {
            text: text.into(),
            style,
        }
    }
}

/// Ordered sequence of styled [`Span`]s for [`crate::UiCanvas::rich_text`] and
/// [`crate::Ui::rich_text`].
#[derive(Clone, Debug, Default, PartialEq)]
pub struct RichText {
    spans: Vec<Span>,
}

impl RichText {
    /// Creates a rich-text value with no spans.
    pub fn new() -> Self {
        Self::default()
    }

    /// Appends `text` with `style`; builder style, returns `self`.
    pub fn span(mut self, text: impl Into<String>, style: TextStyle) -> Self {
        self.spans.push(Span::new(text, style));
        self
    }

    /// Appends plain `text` with `color` and `scale`, no decorations and no
    /// background; builder style, returns `self`.
    pub fn plain(mut self, text: impl Into<String>, color: [f32; 4], scale: f32) -> Self {
        self.spans.push(Span::new(
            text,
            TextStyle {
                color,
                scale,
                ..TextStyle::default()
            },
        ));
        self
    }

    /// Whether the value has no spans or only spans with empty text.
    pub fn is_empty(&self) -> bool {
        self.spans.iter().all(|span| span.text.is_empty())
    }

    /// Spans in draw order.
    pub fn spans(&self) -> &[Span] {
        &self.spans
    }

    /// Every character of every span paired with its span style, in order.
    pub(crate) fn styled_chars(&self) -> Vec<(char, TextStyle)> {
        let capacity = self.spans.iter().map(|span| span.text.len()).sum();
        let mut chars = Vec::with_capacity(capacity);
        for span in &self.spans {
            for ch in span.text.chars() {
                chars.push((ch, span.style));
            }
        }
        chars
    }
}

/// A laid-out character with its horizontal offset from the start of its line.
#[derive(Clone, Debug)]
pub(crate) struct LaidChar {
    pub(crate) ch: char,
    pub(crate) style: TextStyle,
    pub(crate) x: f32,
}

/// One laid-out line.
#[derive(Clone, Debug)]
pub(crate) struct LaidLine {
    pub(crate) chars: Vec<LaidChar>,
    pub(crate) width: f32,
    pub(crate) height: f32,
}

/// Effective glyph scale after clamping to [`MIN_SCALE`].
pub(crate) fn effective_scale(style: &TextStyle) -> f32 {
    style.scale.max(MIN_SCALE)
}

/// Height of one glyph cell in pixels for an already clamped `scale`.
pub(crate) fn cell_height(scale: f32) -> f32 {
    8.0 * scale
}

fn advance(style: &TextStyle) -> f32 {
    cell_height(effective_scale(style))
}

fn slice_width(chars: &[(char, TextStyle)]) -> f32 {
    chars.iter().map(|(_, style)| advance(style)).sum()
}

/// A breakable unit inside one hard line.
enum Unit {
    /// A run of spaces.
    Spaces(Vec<(char, TextStyle)>),
    /// Either a maximal run of ASCII non-space characters or a single
    /// non-ASCII non-space character.
    Word(Vec<(char, TextStyle)>),
}

fn tokenize(paragraph: &[(char, TextStyle)]) -> Vec<Unit> {
    let mut units = Vec::new();
    let mut index = 0;
    while index < paragraph.len() {
        let (ch, _) = paragraph[index];
        if ch == ' ' {
            let mut run = Vec::new();
            while index < paragraph.len() && paragraph[index].0 == ' ' {
                run.push(paragraph[index]);
                index += 1;
            }
            units.push(Unit::Spaces(run));
        } else if ch.is_ascii() {
            let mut run = Vec::new();
            while index < paragraph.len()
                && paragraph[index].0 != ' '
                && paragraph[index].0.is_ascii()
            {
                run.push(paragraph[index]);
                index += 1;
            }
            units.push(Unit::Word(run));
        } else {
            units.push(Unit::Word(vec![paragraph[index]]));
            index += 1;
        }
    }
    units
}

/// Lays out styled characters into lines.
///
/// `max_width` is only consulted when `wrap` is true. `default_scale` is the
/// scale used for empty lines before any non-empty line has established one
/// (for example a leading `\n`).
pub(crate) fn layout(
    styled: &[(char, TextStyle)],
    max_width: f32,
    wrap: bool,
    default_scale: f32,
) -> Vec<LaidLine> {
    let mut lines = Vec::new();
    let mut empty_scale = default_scale.max(MIN_SCALE);

    let mut start = 0;
    let mut paragraphs = Vec::new();
    for (index, &(ch, _)) in styled.iter().enumerate() {
        if ch == '\n' {
            paragraphs.push((start, index));
            start = index + 1;
        }
    }
    paragraphs.push((start, styled.len()));

    for (para_start, para_end) in paragraphs {
        let paragraph = &styled[para_start..para_end];
        if paragraph.is_empty() {
            lines.push(LaidLine {
                chars: Vec::new(),
                width: 0.0,
                height: cell_height(empty_scale),
            });
            continue;
        }

        let mut current: Vec<(char, TextStyle)> = Vec::new();
        for unit in tokenize(paragraph) {
            match unit {
                Unit::Spaces(chars) => {
                    let width = slice_width(&chars);
                    if !wrap || slice_width(&current) + width <= max_width + FIT_EPSILON {
                        current.extend(chars);
                    } else if !current.is_empty() {
                        // The spaces do not fit at the end of this line: break
                        // here and drop them instead of carrying them over.
                        finish_line(&mut lines, &mut current, &mut empty_scale);
                    }
                }
                Unit::Word(chars) => {
                    let width = slice_width(&chars);
                    if !wrap || slice_width(&current) + width <= max_width + FIT_EPSILON {
                        current.extend(chars);
                        continue;
                    }
                    if !current.is_empty() {
                        finish_line(&mut lines, &mut current, &mut empty_scale);
                    }
                    if width <= max_width + FIT_EPSILON || chars.len() == 1 {
                        current.extend(chars);
                    } else {
                        // A word wider than a whole line breaks per character.
                        for (ch, style) in chars {
                            let char_width = advance(&style);
                            if !current.is_empty()
                                && slice_width(&current) + char_width > max_width + FIT_EPSILON
                            {
                                finish_line(&mut lines, &mut current, &mut empty_scale);
                            }
                            current.push((ch, style));
                        }
                    }
                }
            }
        }
        finish_line(&mut lines, &mut current, &mut empty_scale);
    }

    lines
}

/// Trims trailing spaces from `current`, lays the characters out horizontally
/// and appends the finished line.
fn finish_line(
    lines: &mut Vec<LaidLine>,
    current: &mut Vec<(char, TextStyle)>,
    empty_scale: &mut f32,
) {
    while matches!(current.last(), Some((ch, _)) if *ch == ' ') {
        current.pop();
    }
    let mut chars = Vec::with_capacity(current.len());
    let mut x = 0.0;
    let mut max_scale = 0.0f32;
    for &(ch, style) in current.iter() {
        let scale = effective_scale(&style);
        max_scale = max_scale.max(scale);
        chars.push(LaidChar { ch, style, x });
        x += cell_height(scale);
    }
    let height = if chars.is_empty() {
        cell_height(*empty_scale)
    } else {
        *empty_scale = max_scale;
        cell_height(max_scale)
    };
    lines.push(LaidLine {
        chars,
        width: x,
        height,
    });
    current.clear();
}
