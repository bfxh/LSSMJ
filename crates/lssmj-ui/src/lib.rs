//! Immediate-mode HUD canvas and game UI toolkit for LSSMJ-hosted games.
//!
//! The crate has two layers:
//!
//! * [`UiCanvas`] / [`UiVertex`]: the low-level layer. Clipped screen-space
//!   rectangles, outlines, 8x8 bitmap text and crosshairs in physical pixels,
//!   emitted as plain triangle vertices (no wgpu types), so a renderer can
//!   upload the list as its overlay pass. Drawing is clipped by the viewport
//!   and by a nested clip stack ([`UiCanvas::push_clip`],
//!   [`UiCanvas::pop_clip`], [`UiCanvas::current_clip`]); it also offers
//!   space-preferred wrapped text ([`UiCanvas::text_wrapped`],
//!   [`UiCanvas::text_wrapped_size`]) and styled rich text
//!   ([`UiCanvas::rich_text`]). Rounded/capsule shapes, circles and soft
//!   shadows are tessellated on the CPU ([`UiCanvas::rounded_rect`],
//!   [`UiCanvas::rounded_rect_gradient`], [`UiCanvas::rounded_rect_quad`],
//!   [`UiCanvas::rounded_outline`], [`UiCanvas::rounded_outline_gradient`],
//!   [`UiCanvas::circle`], [`UiCanvas::circle_gradient`],
//!   [`UiCanvas::rounded_shadow`], [`UiCanvas::triangle`]), sharing the same
//!   clip stack and 1-pixel alpha-feathered edges.
//! * [`unicode`]: Unicode text on top of the same canvas. [`FontFace`] wraps
//!   caller-supplied font bytes (shaping with `rustybuzz`, rasterization with
//!   `fontdue` into an R8 coverage atlas page); [`FontFamily`] adds fallback
//!   faces that share the primary's single atlas page and glyph cache.
//!   [`unicode::bidi`] provides the simplified bidi run decomposition
//!   ([`layout_bidi_runs`]). [`UiCanvas`] keeps a second vertex list of
//!   textured [`GlyphVertex`] quads plus the [`UiAtlasPage`] they sample
//!   ([`UiCanvas::glyph_vertices`], [`UiCanvas::set_glyph_atlas`],
//!   [`UiCanvas::draw_shaped_line`], [`UiCanvas::unicode_text`],
//!   [`UiCanvas::unicode_text_wrapped`], [`UiCanvas::unicode_rich_text`] and
//!   their `*_with_family` variants), clipped by the same clip stack as the
//!   flat vertices.
//! * [`Ui`]: an immediate-mode toolkit on top of the canvas, adding a
//!   [`Theme`], per-frame [`UiInput`] routing (pointer, wheel, keyboard and
//!   IME), persistent focus/press/hover/drag/scroll state,
//!   [`ColumnLayout`]/[`RowLayout`] helpers, clip-aware hit testing, persistent
//!   scroll areas ([`ScrollArea`], [`Ui::begin_scroll`], [`Ui::end_scroll`])
//!   and the standard widgets `panel`, `label`, `button`,
//!   `checkbox`/`toggle`, `slider`, `progress`, `text_input` and `rich_text`.
//!   Widgets return [`Response`] and use physical pixel rectangles. Unicode
//!   widgets taking a caller-owned [`FontFace`] (or [`FontFamily`] via the
//!   `*_with_family` variants) are [`Ui::unicode_label`],
//!   [`Ui::rich_text_with_font`], [`Ui::text_input_with_font`] and
//!   [`Ui::text_area_with_font`]: font-rendered Unicode text editing with
//!   caret, selection (Shift+arrows/Home/End, drag, Shift+click, select-all),
//!   clipboard commands (copy/cut/paste through [`UiInput::clipboard`] and
//!   [`Ui::take_clipboard_writes`]), horizontal scrolling (single line),
//!   soft wrapping, vertical scrolling and multi-line editing (text area).
//!   The bitmap [`Ui::text_input`] keeps its original ASCII, append-only API
//!   and behavior.
//!
//! Limitations: the built-in bitmap font used by the standard widgets and the
//! bitmap text input display is fixed 8x8 ASCII (other glyphs render as `?`;
//! the bitmap input still stores committed Unicode text, while the Unicode
//! text widgets render arbitrary Unicode through a caller-owned [`FontFace`]
//! or [`FontFamily`]). Unicode layout uses one shared R8 atlas page per font
//! or family, per-character font fallback within a [`FontFamily`] and a
//! simplified bidi run decomposition (see [`unicode::bidi`]) that covers
//! strong LTR/RTL characters, digits and neutral resolution but not full
//! UAX#9 (no explicit embeddings, weak types, bracket pairs or glyph
//! mirroring). The toolkit as a whole has no animation, scroll inertia or
//! nested scrolling, and text widgets never read or write the system
//! clipboard directly: the host provides [`UiInput::clipboard`] and drains
//! [`Ui::take_clipboard_writes`].

#![forbid(unsafe_code)]
#![deny(missing_docs)]

mod input;
mod layout;
mod shape;
mod text;
mod theme;
mod ui;
pub mod unicode;
mod widgets;

pub use input::{UiInput, UiKey};
pub use layout::{Align, ColumnLayout, RowLayout};
pub use text::{RichText, Span, TextStyle};
pub use theme::Theme;
pub use ui::{ScrollArea, Ui};
pub use unicode::{
    BidiDirection, BidiRun, FontError, FontFace, FontFamily, GlyphAtlas, GlyphSlot, ShapedGlyph,
    ShapedLine, bidi_base_direction, layout_bidi_runs,
};
pub use widgets::Response;

use font8x8::{BASIC_FONTS, UnicodeFonts};

/// One screen-space vertex in physical pixels; `pos` is top-left origin.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct UiVertex {
    /// Pixel coordinate.
    pub pos: [f32; 2],
    /// Linear RGBA color.
    pub color: [f32; 4],
}

/// One textured Unicode glyph vertex in physical pixels; `pos` is top-left
/// origin.
///
/// `uv` addresses the R8 coverage atlas page supplied with
/// [`UiCanvas::set_glyph_atlas`] (or copied from a [`FontFace`] by the
/// `unicode_*` canvas helpers). Renderers sample the R8 value as alpha and
/// multiply it with `color`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct GlyphVertex {
    /// Pixel coordinate.
    pub pos: [f32; 2],
    /// Atlas texture coordinate in `0..=1` (u right, v down, top-left
    /// origin).
    pub uv: [f32; 2],
    /// Linear RGBA color; sampled R8 coverage scales the alpha.
    pub color: [f32; 4],
}

/// Snapshot of the R8 coverage atlas page sampled by a canvas' glyph vertices.
///
/// `r8` is row-major, top-left origin, one byte per pixel and must hold
/// `width * height` bytes. `version` is a producer-chosen monotonic counter
/// (for [`FontFace`] it increases every time a pixel changes) so a renderer
/// can cache its GPU texture while version and data stay unchanged and
/// re-upload when either changes. A canvas holds one page at a time.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UiAtlasPage {
    /// Page width in pixels.
    pub width: u32,
    /// Page height in pixels.
    pub height: u32,
    /// Row-major R8 coverage pixels (`0..=255`).
    pub r8: Vec<u8>,
    /// Producer version of the pixel data.
    pub version: u64,
}

/// A single frame of HUD vertices for one viewport size.
///
/// # Clipping
///
/// Every vertex-emitting helper clips against the viewport and the current
/// clip rectangle. The clip starts as the whole viewport; [`UiCanvas::push_clip`]
/// pushes the intersection of its argument with the current clip and
/// [`UiCanvas::pop_clip`] restores the previous clip. When the stack is empty
/// (or the top entry equals the viewport) drawing behaves exactly like plain
/// viewport clipping. [`UiCanvas::clear`] and [`UiCanvas::resize`] also reset
/// the clip stack. Textured glyph quads are clipped the same way: a quad is
/// cut to the clip rectangle and its UVs are interpolated to the kept region.
///
/// # Layers
///
/// Flat geometry and 8x8 bitmap text go to [`UiCanvas::vertices`]; Unicode
/// glyphs go to a separate [`UiCanvas::glyph_vertices`] list drawn on top of
/// them and sampling the [`UiCanvas::atlas_page`]. Both lists are cleared by
/// [`UiCanvas::clear`] and [`UiCanvas::resize`], while the atlas page snapshot
/// survives clearing so renderers can keep their cached texture.
#[derive(Debug)]
pub struct UiCanvas {
    width: f32,
    height: f32,
    vertices: Vec<UiVertex>,
    glyphs: Vec<GlyphVertex>,
    atlas_page: Option<UiAtlasPage>,
    clip_stack: Vec<[f32; 4]>,
}

impl UiCanvas {
    /// An empty canvas for a viewport in physical pixels.
    pub fn new(width: u32, height: u32) -> Self {
        Self {
            width: width as f32,
            height: height as f32,
            vertices: Vec::new(),
            glyphs: Vec::new(),
            atlas_page: None,
            clip_stack: Vec::new(),
        }
    }

    /// Viewport width in pixels.
    pub fn width(&self) -> f32 {
        self.width
    }

    /// Viewport height in pixels.
    pub fn height(&self) -> f32 {
        self.height
    }

    /// Resets the vertex lists (flat vertices and glyph vertices) and the clip
    /// stack while keeping the viewport size and the last glyph atlas page.
    pub fn clear(&mut self) {
        self.vertices.clear();
        self.glyphs.clear();
        self.clip_stack.clear();
    }

    /// Drops the scene (flat vertices and glyph vertices), resizes the
    /// viewport and resets the clip stack. The glyph atlas page snapshot is
    /// kept; it does not depend on the viewport size.
    pub fn resize(&mut self, width: u32, height: u32) {
        self.width = width as f32;
        self.height = height as f32;
        self.vertices.clear();
        self.glyphs.clear();
        self.clip_stack.clear();
    }

    /// Emitted triangles in draw order. Positions are physical pixels.
    pub fn vertices(&self) -> &[UiVertex] {
        &self.vertices
    }

    /// Whether nothing was drawn: no flat vertices and no glyph vertices.
    pub fn is_empty(&self) -> bool {
        self.vertices.is_empty() && self.glyphs.is_empty()
    }

    /// Appends already-clipped vertices from another canvas or toolkit frame.
    pub fn append_vertices(&mut self, vertices: &[UiVertex]) {
        self.vertices.extend_from_slice(vertices);
    }

    /// Merges another canvas' flat vertices, glyph layer and atlas snapshot.
    pub fn append_canvas(&mut self, other: &Self) {
        self.vertices.extend_from_slice(other.vertices());
        self.glyphs.extend_from_slice(other.glyph_vertices());
        if let Some(page) = other.atlas_page() {
            self.atlas_page = Some(page.clone());
        }
    }

    /// Pushes a clip rectangle `[x, y, width, height]` in physical pixels.
    ///
    /// The pushed clip is the intersection of `rect` with the current clip
    /// (which already includes the viewport), so nested clips intersect and an
    /// empty intersection clips everything until it is popped.
    pub fn push_clip(&mut self, rect: [f32; 4]) {
        let current = self.current_clip();
        self.clip_stack.push(intersect_rect(current, rect));
    }

    /// Pops the most recent clip rectangle, restoring the previous clip.
    ///
    /// Does nothing when the clip stack is empty.
    pub fn pop_clip(&mut self) {
        self.clip_stack.pop();
    }

    /// Effective clip rectangle `[x, y, width, height]` for drawing right now.
    ///
    /// This is the top of the clip stack, or the whole viewport
    /// `[0, 0, width, height]` when the stack is empty. The returned rectangle
    /// is always contained in the viewport.
    pub fn current_clip(&self) -> [f32; 4] {
        self.clip_stack
            .last()
            .copied()
            .unwrap_or([0.0, 0.0, self.width, self.height])
    }

    /// Draws a clipped rectangle `[x, y, width, height]` in physical pixels.
    ///
    /// The rectangle is intersected with the current clip and the viewport.
    pub fn rect(&mut self, rect: [f32; 4], color: [f32; 4]) {
        let clip = self.current_clip();
        let clip_x1 = clip[0] + clip[2];
        let clip_y1 = clip[1] + clip[3];
        let x0 = rect[0].max(clip[0]).min(clip_x1);
        let y0 = rect[1].max(clip[1]).min(clip_y1);
        let x1 = (rect[0] + rect[2]).max(clip[0]).min(clip_x1);
        let y1 = (rect[1] + rect[3]).max(clip[1]).min(clip_y1);
        if x1 <= x0 || y1 <= y0 {
            return;
        }
        self.quad(x0, y0, x1, y1, color);
    }

    /// Draws a 1-pixel outline rectangle.
    pub fn outline(&mut self, rect: [f32; 4], color: [f32; 4]) {
        let thickness = 1.0;
        let [x, y, w, h] = rect;
        self.rect([x, y, w, thickness], color);
        self.rect([x, y + h - thickness, w, thickness], color);
        self.rect([x, y, thickness, h], color);
        self.rect([x + w - thickness, y, thickness, h], color);
    }

    /// Width and height in pixels of `text` at `scale`.
    pub fn text_size(&self, text: &str, scale: f32) -> [f32; 2] {
        let glyphs = text.chars().count() as f32;
        [glyphs * 8.0 * scale, 8.0 * scale]
    }

    /// Draws uppercase 8x8 bitmap text at `(x, y)`, where `y` is the top edge.
    ///
    /// Characters are 5 pixels wide with one blank column; lowercase input is
    /// uppercased. Unsupported glyphs render as `?`. Glyph pixels are clipped
    /// by the current clip and the viewport; the pen advance is unaffected by
    /// clipping.
    pub fn text(&mut self, x: f32, y: f32, scale: f32, color: [f32; 4], text: &str) {
        let scale = scale.max(0.25);
        let mut pen_x = x;
        for ch in text.chars() {
            self.glyph(ch, pen_x, y, scale, color);
            pen_x += 8.0 * scale;
        }
    }

    /// Draws a single glyph at `pen_x` with an already clamped `scale`.
    ///
    /// Shared by [`UiCanvas::text`], [`UiCanvas::text_wrapped`] and
    /// [`UiCanvas::rich_text`] so all three emit identical vertices per glyph.
    fn glyph(&mut self, ch: char, pen_x: f32, y: f32, scale: f32, color: [f32; 4]) {
        let upper = ch.to_ascii_uppercase();
        let glyph = BASIC_FONTS.get(upper).or_else(|| BASIC_FONTS.get('?'));
        if let Some(glyph) = glyph {
            for (row, bits) in glyph.iter().enumerate() {
                let mut col = 0u32;
                while col < 8 {
                    if bits & (1 << col) == 0 {
                        col += 1;
                        continue;
                    }
                    let run_start = col;
                    while col < 8 && bits & (1 << col) != 0 {
                        col += 1;
                    }
                    self.rect(
                        [
                            pen_x + run_start as f32 * scale,
                            y + row as f32 * scale,
                            (col - run_start) as f32 * scale,
                            scale,
                        ],
                        color,
                    );
                }
            }
        }
    }

    /// Draws text wrapped to `max_width` pixels and returns the occupied
    /// height in pixels.
    ///
    /// Breaking rules (greedy, character cells of `8 * scale` pixels):
    ///
    /// * `\n` starts a new line; an empty line still occupies `8 * scale`
    ///   pixels;
    /// * lines break at spaces when possible and trailing spaces are dropped;
    /// * a word wider than a whole line is broken by character, and every
    ///   non-ASCII character is its own breakable unit (so CJK wraps per
    ///   character);
    /// * drawing starts at `(x, y)` (top-left); glyphs are clipped by the
    ///   current clip and the viewport.
    ///
    /// An empty `text`, or a `max_width` of zero or less, draws nothing and
    /// returns `0.0`. `scale` is clamped to at least `0.25` (like
    /// [`UiCanvas::text`]) and is used for both layout and drawing.
    pub fn text_wrapped(
        &mut self,
        x: f32,
        y: f32,
        max_width: f32,
        scale: f32,
        color: [f32; 4],
        text: &str,
    ) -> f32 {
        if text.is_empty() || max_width <= 0.0 {
            return 0.0;
        }
        let scale = scale.max(text::MIN_SCALE);
        let lines = wrapped_lines_plain(text, max_width, scale);
        let mut pen_y = y;
        for line in &lines {
            for c in &line.chars {
                self.glyph(c.ch, x + c.x, pen_y, scale, color);
            }
            pen_y += line.height;
        }
        pen_y - y
    }

    /// Size `[width, height]` that [`UiCanvas::text_wrapped`] would occupy for
    /// `text` at `max_width` and `scale`, without drawing.
    ///
    /// Uses the same line breaking and scale clamp as
    /// [`UiCanvas::text_wrapped`]; the width is the widest laid-out line, the
    /// height the sum of all line heights. Returns `[0.0, 0.0]` for empty
    /// `text` or `max_width <= 0.0`.
    pub fn text_wrapped_size(text: &str, max_width: f32, scale: f32) -> [f32; 2] {
        if text.is_empty() || max_width <= 0.0 {
            return [0.0, 0.0];
        }
        let scale = scale.max(text::MIN_SCALE);
        let lines = wrapped_lines_plain(text, max_width, scale);
        let mut width = 0.0f32;
        let mut height = 0.0f32;
        for line in &lines {
            width = width.max(line.width);
            height += line.height;
        }
        [width, height]
    }

    /// Draws styled rich text at `(x, y)` (top-left) and returns the actual
    /// `[width, height]` occupied.
    ///
    /// Spans are laid out in order, character by character, on character cells
    /// of `8 * scale` pixels. `scale` values below `0.25` are clamped to
    /// `0.25`. Line breaking follows the same greedy rules as
    /// [`UiCanvas::text_wrapped`]: hard breaks at `\n`, preferred breaks at
    /// spaces, per-character breaks for non-ASCII characters and for ASCII
    /// words wider than `max_width`. When `wrap` is `false`, `max_width` is
    /// ignored and only `\n` breaks lines.
    ///
    /// Every line is as tall as its largest `8 * scale` glyph cell; empty
    /// lines take the scale of the most recent non-empty line (or of the first
    /// span with text, or `1.0` when only empty lines exist). Trailing spaces
    /// of a line are not drawn, measured or returned.
    ///
    /// Per character the draw order is: (1) all background blocks of the line
    /// (`background` color, covering the glyph cell and the full line height),
    /// (2) the glyph in `color`, (3) the `underline` line on the bottom row of
    /// the cell and the `strikethrough` line through its vertical middle, both
    /// in `color` with thickness `scale.max(1.0)`. Everything is clipped by the
    /// current clip and the viewport. Empty rich text, or `wrap` with
    /// `max_width <= 0.0`, draws nothing and returns `[0.0, 0.0]`.
    pub fn rich_text(
        &mut self,
        x: f32,
        y: f32,
        max_width: f32,
        wrap: bool,
        rich: &RichText,
    ) -> [f32; 2] {
        if rich.is_empty() || (wrap && max_width <= 0.0) {
            return [0.0, 0.0];
        }
        let default_scale = rich
            .spans()
            .iter()
            .find(|span| !span.text.is_empty())
            .map(|span| span.style.scale)
            .unwrap_or(1.0);
        let styled = rich.styled_chars();
        let lines = text::layout(&styled, max_width, wrap, default_scale);
        let mut pen_y = y;
        let mut widest = 0.0f32;
        for line in &lines {
            for c in &line.chars {
                if let Some(background) = c.style.background {
                    let scale = text::effective_scale(&c.style);
                    self.rect(
                        [x + c.x, pen_y, text::cell_height(scale), line.height],
                        background,
                    );
                }
            }
            for c in &line.chars {
                let scale = text::effective_scale(&c.style);
                let glyph_x = x + c.x;
                let glyph_width = text::cell_height(scale);
                self.glyph(c.ch, glyph_x, pen_y, scale, c.style.color);
                let thickness = scale.max(1.0);
                if c.style.underline {
                    self.rect(
                        [
                            glyph_x,
                            pen_y + glyph_width - thickness,
                            glyph_width,
                            thickness,
                        ],
                        c.style.color,
                    );
                }
                if c.style.strikethrough {
                    self.rect(
                        [
                            glyph_x,
                            pen_y + 4.0 * scale - thickness * 0.5,
                            glyph_width,
                            thickness,
                        ],
                        c.style.color,
                    );
                }
            }
            pen_y += line.height;
            widest = widest.max(line.width);
        }
        [widest, pen_y - y]
    }

    /// Draws text horizontally centered around `center_x`.
    pub fn text_centered(
        &mut self,
        center_x: f32,
        y: f32,
        scale: f32,
        color: [f32; 4],
        text: &str,
    ) {
        let width = self.text_size(text, scale)[0];
        self.text(center_x - width * 0.5, y, scale, color, text);
    }

    /// Draws a crosshair whose arms leave a `gap`-pixel hole at `(x, y)`.
    pub fn crosshair(&mut self, x: f32, y: f32, arm: f32, gap: f32, color: [f32; 4]) {
        self.rect([x - arm, y, arm - gap, 1.0], color);
        self.rect([x + gap, y, arm - gap, 1.0], color);
        self.rect([x, y - arm, 1.0, arm - gap], color);
        self.rect([x, y + gap, 1.0, arm - gap], color);
    }

    fn quad(&mut self, x0: f32, y0: f32, x1: f32, y1: f32, color: [f32; 4]) {
        let a = UiVertex {
            pos: [x0, y0],
            color,
        };
        let b = UiVertex {
            pos: [x1, y0],
            color,
        };
        let c = UiVertex {
            pos: [x1, y1],
            color,
        };
        let d = UiVertex {
            pos: [x0, y1],
            color,
        };
        self.vertices.extend_from_slice(&[a, b, c, a, c, d]);
    }
}

/// Lays out single-style text with the shared wrap engine.
fn wrapped_lines_plain(text: &str, max_width: f32, scale: f32) -> Vec<text::LaidLine> {
    let style = TextStyle {
        color: [1.0; 4],
        scale,
        ..TextStyle::default()
    };
    let styled: Vec<(char, TextStyle)> = text.chars().map(|ch| (ch, style)).collect();
    text::layout(&styled, max_width, true, scale)
}

/// Whether `pos` lies inside `rect` `[x, y, width, height]`.
///
/// Edges are inclusive on the left/top and exclusive on the right/bottom;
/// rectangles with a non-positive width or height contain nothing.
pub fn rect_contains(rect: [f32; 4], pos: [f32; 2]) -> bool {
    rect[2] > 0.0
        && rect[3] > 0.0
        && pos[0] >= rect[0]
        && pos[0] < rect[0] + rect[2]
        && pos[1] >= rect[1]
        && pos[1] < rect[1] + rect[3]
}

/// Intersection of two `[x, y, width, height]` rectangles.
///
/// The result has non-negative width and height; it has zero width or height
/// when the rectangles do not overlap.
pub fn intersect_rect(a: [f32; 4], b: [f32; 4]) -> [f32; 4] {
    let x0 = a[0].max(b[0]);
    let y0 = a[1].max(b[1]);
    let x1 = (a[0] + a[2]).min(b[0] + b[2]);
    let y1 = (a[1] + a[3]).min(b[1] + b[3]);
    [x0, y0, (x1 - x0).max(0.0), (y1 - y0).max(0.0)]
}

/// Shrinks `rect` `[x, y, width, height]` by `inset` on every edge.
///
/// The resulting width and height never go below zero.
pub fn inset_rect(rect: [f32; 4], inset: f32) -> [f32; 4] {
    [
        rect[0] + inset,
        rect[1] + inset,
        (rect[2] - inset * 2.0).max(0.0),
        (rect[3] - inset * 2.0).max(0.0),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rectangles_clip_to_the_viewport() {
        let mut ui = UiCanvas::new(100, 50);
        ui.rect([90.0, 40.0, 30.0, 30.0], [1.0; 4]);
        assert_eq!(ui.vertices().len(), 6);
        for vertex in ui.vertices() {
            assert!(vertex.pos[0] >= 0.0 && vertex.pos[0] <= 100.0);
            assert!(vertex.pos[1] >= 0.0 && vertex.pos[1] <= 50.0);
        }
        ui.clear();
        ui.rect([-50.0, -50.0, 20.0, 20.0], [1.0; 4]);
        assert!(ui.is_empty());

        ui.outline([10.0, 10.0, 20.0, 10.0], [0.0, 1.0, 0.0, 1.0]);
        assert!(!ui.is_empty());
    }

    #[test]
    fn bitmap_text_has_expected_metrics_and_vertices() {
        let mut ui = UiCanvas::new(200, 80);
        assert_eq!(ui.text_size("AB", 2.0), [32.0, 16.0]);
        ui.text(4.0, 6.0, 2.0, [1.0; 4], "SCORE 3/8");
        assert!(!ui.is_empty());
        assert!(ui.vertices().len() > "SCORE 3/8".len() * 6);
        for vertex in ui.vertices() {
            assert!(vertex.pos[0] >= 0.0 && vertex.pos[0] <= 200.0);
            assert!(vertex.pos[1] >= 0.0 && vertex.pos[1] <= 80.0);
        }

        let mut centered = UiCanvas::new(200, 80);
        centered.text_centered(100.0, 10.0, 1.0, [1.0; 4], "GAME");
        let min_x = centered
            .vertices()
            .iter()
            .map(|vertex| vertex.pos[0])
            .fold(f32::INFINITY, f32::min);
        let max_x = centered
            .vertices()
            .iter()
            .map(|vertex| vertex.pos[0])
            .fold(f32::NEG_INFINITY, f32::max);
        assert!((min_x + max_x) * 0.5 > 95.0 && (min_x + max_x) * 0.5 < 105.0);
    }

    #[test]
    fn resize_clears_and_updates_bounds() {
        let mut ui = UiCanvas::new(40, 20);
        ui.rect([0.0, 0.0, 10.0, 10.0], [1.0; 4]);
        ui.resize(80, 60);
        assert!(ui.is_empty());
        assert_eq!(ui.width(), 80.0);
        assert_eq!(ui.height(), 60.0);
        ui.crosshair(40.0, 30.0, 8.0, 2.0, [1.0; 4]);
        assert_eq!(ui.vertices().len(), 24);
    }
}
