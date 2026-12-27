//! Immediate-mode [`Ui`] context built on top of [`UiCanvas`].
//!
//! The context keeps interaction state (focus, the pressed/clicked candidate,
//! slider drag, hover and per-scroll-area offsets) across frames and draws
//! widgets into the internal canvas in call order. It never depends on a
//! windowing system: tests and headless frames drive it with [`UiInput`]
//! values.

use std::collections::HashMap;

use crate::input::{UiInput, UiKey};
use crate::layout::Align;
use crate::text::{RichText, TextStyle};
use crate::theme::Theme;
use crate::unicode::bidi::{self, BidiDirection};
use crate::unicode::font::{Engine, LayoutChar, LineLayout};
use crate::unicode::{FontError, FontFace, FontFamily};
use crate::widgets::{Response, WidgetEntry, is_activation, widget_id};
use crate::{UiCanvas, UiVertex, inset_rect, rect_contains};

/// Width of the scrollbar strip reserved on the right edge of a scrolling
/// viewport, in pixels.
const SCROLLBAR_WIDTH: f32 = 6.0;
/// Pixels of content offset per wheel unit inside a scroll area.
const SCROLL_WHEEL_STEP: f32 = 24.0;

/// Handle to one scroll area opened by [`Ui::begin_scroll`].
///
/// `rect` is the viewport in screen pixels and `content_rect` is the whole
/// scrollable content in screen pixels, so its top edge moves up as `offset`
/// grows. Widgets inside the area are placed with [`ScrollArea::rect`], which
/// converts content coordinates to screen coordinates and reserves the
/// scrollbar strip when the content is taller than the viewport.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ScrollArea {
    /// Stable identifier hash derived from the `id` string passed to
    /// [`Ui::begin_scroll`].
    pub id: u64,
    /// Viewport rectangle `[x, y, width, height]` in screen pixels (negative
    /// width or height is clamped to zero).
    pub rect: [f32; 4],
    /// Full content rectangle in screen pixels:
    /// `[viewport.x, viewport.y - offset, content_width, content_height]`,
    /// where `content_width` is the viewport width minus the scrollbar strip
    /// when `max_offset > 0`.
    pub content_rect: [f32; 4],
    /// Current vertical scroll offset in pixels: `0` shows the top of the
    /// content, larger values move the content up, clamped to
    /// `0..=max_offset`.
    pub offset: f32,
    /// Largest valid offset: `max(0, content_height - viewport.height)`.
    pub max_offset: f32,
}

impl ScrollArea {
    /// Converts a rectangle in content coordinates to screen coordinates.
    ///
    /// `content_y` is measured from the top of the content; the result is
    /// `[viewport.x, viewport.y + content_y - offset, content_width, height]`
    /// with `content_width = viewport.width - scrollbar width` when
    /// `max_offset > 0`, otherwise the full viewport width.
    pub fn rect(&self, content_y: f32, height: f32) -> [f32; 4] {
        [
            self.content_rect[0],
            self.rect[1] + content_y - self.offset,
            self.content_rect[2],
            height,
        ]
    }
}

/// State of one active scroll area between `begin_scroll` and `end_scroll`.
#[derive(Clone, Copy, Debug)]
struct ScrollFrame {
    area: ScrollArea,
    content_height: f32,
}

/// Persistent caret, selection and scroll state of one Unicode text widget,
/// keyed by widget id.
#[derive(Clone, Copy, Debug)]
struct TextEditState {
    /// Caret position as a Unicode scalar (`char`) index into the value,
    /// always clamped to `0..=char_count` when loaded.
    cursor: usize,
    /// Selection anchor as a `char` index; `anchor == cursor` means there is
    /// no selection. Always clamped to `0..=char_count` when loaded.
    anchor: usize,
    /// Horizontal scroll offset in pixels for single-line inputs: the text is
    /// drawn shifted left by this amount inside the field's inner rectangle.
    scroll: f32,
    /// Vertical scroll offset in pixels for multi-line text areas: rows are
    /// drawn shifted up by this amount inside the area's inner rectangle.
    scroll_y: f32,
}

/// Persistent immediate-mode UI context.
///
/// # Frames
///
/// Keep one `Ui` alive and call [`Ui::begin`] once per frame before drawing
/// widgets. Widgets append vertices to the internal [`UiCanvas`] in call order,
/// so later widgets draw on top and win hit testing.
///
/// Hit testing uses the widget rectangles registered during the previous
/// frame, intersected with the clip rectangle that was active when each widget
/// was registered. A widget therefore needs one frame to become interactive,
/// and a widget that moves is hit at its previous rectangle for one frame.
/// Widget identifiers must be unique within a frame.
///
/// # Clipping
///
/// [`Ui::push_clip`] / [`Ui::pop_clip`] forward to the internal canvas clip
/// stack; drawing is clipped to it and widgets registered while a clip is
/// active only receive hover and pointer presses while the pointer lies inside
/// both the widget rectangle and that clip. The clip stack is reset by
/// [`Ui::begin`] every frame.
///
/// # Scrolling
///
/// [`Ui::begin_scroll`] opens a persistent scroll area for an `id`: it applies
/// the frame's wheel delta when the pointer is inside the viewport, clamps the
/// stored offset to `0..=max(0, content_height - viewport.height)`, pushes the
/// viewport as clip and returns a [`ScrollArea`] whose [`ScrollArea::rect`]
/// maps content coordinates to screen coordinates. Draw the widgets of the
/// area with those rectangles and finish with [`Ui::end_scroll`], which pops
/// the clip and draws the scrollbar track and thumb when `max_offset > 0`.
/// Offsets persist across frames by `id` (also across frames where the area is
/// not drawn) and are clamped again whenever the area is reopened, so shrinking
/// the content pulls the offset back into range.
///
/// Wheel ownership is explicit and draw-order based: the first consumer in a
/// frame wins. A scroll area consumes the frame's wheel in `begin_scroll` when
/// the pointer is inside its viewport; a hovered slider consumes it in
/// `slider`. Consumers after the winner in the same frame see that the wheel
/// was already consumed and ignore it, so calling `begin_scroll` before the
/// widgets inside it prevents a hovered slider from also acting on the wheel
/// (and calling it after a hovered slider lets the slider win instead).
/// Several scroll areas may be opened and closed sequentially in one frame;
/// nested scroll areas are not supported (the outer area would consume the
/// wheel first).
///
/// Widgets scrolled or clipped outside the viewport are clipped visually, are
/// not hovered and cannot be pressed or clicked with the pointer. Keyboard
/// focus is kept when a focused widget scrolls out of view: it still reports
/// `focused`, can still be activated with `Enter`/`Space` (or adjusted with
/// arrow keys), and `Tab`/`BackTab` still visit clipped widgets.
///
/// # Input semantics
///
/// [`UiInput`] carries the pointer level plus one-frame press/release edges.
/// Pressing the pointer over the topmost enabled widget makes that widget the
/// active press candidate and focuses it. Releasing while the candidate is
/// still pressed and the pointer is inside it reports `clicked`; moving the
/// pointer out of a button, checkbox or text input while pressed cancels the
/// candidate. Pressing on empty space clears focus. Sliders capture the drag
/// after a press inside and keep following the pointer, clamped to their range,
/// until release.
///
/// # Focus
///
/// `Tab` and `BackTab` move focus in registration (= draw) order over enabled
/// widgets and wrap around. A focused button, checkbox or toggle is activated
/// by `Enter` or `Space`; a focused slider is adjusted with the arrow keys and
/// a hovered slider accepts the wheel unless a scroll area already consumed it
/// this frame. The bitmap [`Ui::text_input`] inserts printable ASCII
/// characters, accepts IME commits (see [`Ui::text_input`]) and handles
/// `Backspace`; its Unicode sibling [`Ui::text_input_with_font`] additionally
/// supports caret movement with the arrow keys, `Home`/`End`, `Delete`,
/// insertion at the caret and horizontal scrolling, with all text shaped and
/// drawn through a caller-owned [`FontFace`] on the canvas glyph layer.
/// `Escape` is left to the application; call [`Ui::clear_focus`] if it should
/// close a form. [`UiInput::focus_lost`] drops focus and all in-flight
/// interaction (and ignores the frame's IME events), and clicking empty space
/// also clears focus. Focus only exists while interactive widgets are
/// registered. [`Ui::has_text_focus`] and [`Ui::text_input_focused`] report
/// whether a text input (bitmap or font-rendered) owns focus in the current
/// frame so the application can toggle its IME.
///
/// # Limitations
///
/// The built-in bitmap font used by the standard widgets and by text inputs is
/// the fixed 8x8 ASCII font (unsupported glyphs render as `?`); text inputs
/// still store committed Unicode text, which callers can display with
/// [`Ui::unicode_label`] or [`Ui::rich_text_with_font`] using a caller-owned
/// [`FontFace`] or [`FontFamily`]. Unicode layout uses one atlas page per
/// font/family and a simplified bidi run decomposition (see
/// [`crate::unicode::bidi`]) with combined-script shaping by `rustybuzz`.
/// There is no scroll inertia or nested scrolling. The bitmap `text_input`
/// displays its fixed 8x8 ASCII font and always appends at the end (there is
/// no caret movement inside it). [`Ui::text_input_with_font`] (single line)
/// and [`Ui::text_area_with_font`] (multi-line, soft wrapping, vertical
/// scrolling) render through a caller-owned [`FontFace`] or [`FontFamily`]
/// (with per-character fallback and one shared atlas page), keep persistent
/// caret, selection anchor and scroll state per widget id, and support
/// Shift-selection, mouse click/drag selection, select-all, copy/cut/paste
/// through the host clipboard snapshot ([`UiInput::clipboard`] /
/// [`Ui::take_clipboard_writes`]) and read-only mode
/// ([`Ui::with_read_only`]). A focused bitmap text input always shows its
/// caret after the committed text and IME preedit unless
/// [`Ui::set_caret_visible`] is used. Colors include alpha and the vertex
/// output never depends on wgpu.
#[derive(Debug)]
pub struct Ui {
    canvas: UiCanvas,
    input: UiInput,
    theme: Theme,
    size: [u32; 2],
    enabled: bool,
    caret_visible: bool,
    focus: Option<u64>,
    active: Option<u64>,
    drag: Option<u64>,
    hover: Option<u64>,
    release_pending: Option<u64>,
    focus_before: Option<u64>,
    text_focus: Option<u64>,
    wheel_consumed: bool,
    read_only: bool,
    clipboard_writes: Vec<String>,
    scroll_offsets: HashMap<u64, f32>,
    text_edits: HashMap<u64, TextEditState>,
    scroll_stack: Vec<ScrollFrame>,
    last: Vec<WidgetEntry>,
    building: Vec<WidgetEntry>,
}

impl Ui {
    /// Creates a context for a viewport in physical pixels with an initial theme.
    ///
    /// Call [`Ui::begin`] before drawing the first frame.
    pub fn new(width: u32, height: u32, theme: Theme) -> Self {
        Self {
            canvas: UiCanvas::new(width, height),
            input: UiInput::new(),
            theme,
            size: [width, height],
            enabled: true,
            caret_visible: true,
            focus: None,
            active: None,
            drag: None,
            hover: None,
            release_pending: None,
            focus_before: None,
            text_focus: None,
            wheel_consumed: false,
            read_only: false,
            clipboard_writes: Vec::new(),
            scroll_offsets: HashMap::new(),
            text_edits: HashMap::new(),
            scroll_stack: Vec::new(),
            last: Vec::new(),
            building: Vec::new(),
        }
    }

    /// Starts a frame: resets the canvas (vertices and clip stack), stores
    /// input and theme, and routes global focus changes (`focus_lost`, `Tab`,
    /// `BackTab`, click focusing and click-on-empty defocusing).
    ///
    /// The theme applies to widgets drawn during this frame and replaces the
    /// theme stored by the previous frame. Per-frame wheel ownership and text
    /// focus tracking are reset here; scroll offsets persist.
    pub fn begin(&mut self, width: u32, height: u32, input: UiInput, theme: Theme) {
        if self.size != [width, height] {
            self.canvas.resize(width, height);
            self.size = [width, height];
        } else {
            self.canvas.clear();
        }

        self.input = input;
        self.theme = theme;
        self.wheel_consumed = false;
        self.text_focus = None;
        // Areas left open by a previous frame cannot be closed any more.
        self.scroll_stack.clear();

        std::mem::swap(&mut self.last, &mut self.building);
        self.building.clear();
        self.focus_before = self.focus;

        // A release edge left over from an earlier frame is stale.
        if self.release_pending.is_some() {
            self.release_pending = None;
            self.drag = None;
        }
        // Without a held button or a release edge, press state cannot be live.
        if !self.input.pointer_down && !self.input.pointer_released {
            self.active = None;
            self.drag = None;
        }

        self.hover = None;
        if self.input.focus_lost {
            self.focus = None;
            self.active = None;
            self.drag = None;
            self.release_pending = None;
            return;
        }

        // Later registered widgets draw on top, so scan back to front. A
        // widget only counts as hovered when the pointer is also inside the
        // clip that was active when it was registered.
        for entry in self.last.iter().rev() {
            if entry.enabled
                && rect_contains(entry.rect, self.input.pointer_pos)
                && rect_contains(entry.clip, self.input.pointer_pos)
            {
                self.hover = Some(entry.id);
                break;
            }
        }

        // Focus cannot outlive the widgets that can own it.
        if !self.last.iter().any(|entry| entry.enabled) {
            self.focus = None;
        }

        let keys = self.input.key_events.clone();
        for key in keys {
            match key {
                UiKey::Tab => self.move_focus(false),
                UiKey::BackTab => self.move_focus(true),
                _ => {}
            }
        }

        if self.input.pointer_pressed {
            // A fresh press cancels any stale drag (sliders and text widgets
            // start their own drag after `begin`).
            self.drag = None;
            match self.hover {
                Some(id) => {
                    self.active = Some(id);
                    self.focus = Some(id);
                }
                None => {
                    self.focus = None;
                }
            }
        }
        if self.input.pointer_released {
            self.release_pending = self.active.take();
        }
    }

    /// Canvas holding the vertices emitted so far this frame.
    pub fn canvas(&self) -> &UiCanvas {
        &self.canvas
    }

    /// Shorthand for [`UiCanvas::vertices`] on the internal canvas.
    pub fn vertices(&self) -> &[UiVertex] {
        self.canvas.vertices()
    }

    /// Theme used for drawing during the current frame.
    pub fn theme(&self) -> &Theme {
        &self.theme
    }

    /// Replaces the theme used for drawing subsequent widgets.
    pub fn set_theme(&mut self, theme: Theme) {
        self.theme = theme;
    }

    /// Whether widgets drawn from now on respond to input.
    pub fn is_enabled(&self) -> bool {
        self.enabled
    }

    /// Enables or disables interaction and weakens styling until changed.
    ///
    /// Prefer [`Ui::with_enabled`] for a scoped override.
    pub fn set_enabled(&mut self, enabled: bool) {
        self.enabled = enabled;
    }

    /// Runs `f` with interaction enabled or disabled, restoring the previous
    /// state afterwards. Widgets drawn inside a disabled scope do not respond,
    /// are not hovered, are skipped by `Tab` and are drawn with weak styling.
    pub fn with_enabled<R>(&mut self, enabled: bool, f: impl FnOnce(&mut Self) -> R) -> R {
        let previous = self.enabled;
        self.enabled = enabled;
        let result = f(self);
        self.enabled = previous;
        result
    }

    /// Whether Unicode text inputs drawn from now on are read-only.
    pub fn is_read_only(&self) -> bool {
        self.read_only
    }

    /// Sets read-only mode for Unicode text inputs / text areas until changed.
    ///
    /// A read-only input keeps normal (enabled) styling, focus, caret,
    /// selection, navigation and copying, but rejects edits: typed
    /// characters, IME commits, `Backspace`, `Delete`, `Enter`, `Cut` and
    /// `Paste` are ignored and never report `changed`. Prefer
    /// [`Ui::with_read_only`] for a scoped override.
    pub fn set_read_only(&mut self, read_only: bool) {
        self.read_only = read_only;
    }

    /// Runs `f` with read-only mode enabled or disabled, restoring the
    /// previous state afterwards.
    pub fn with_read_only<R>(&mut self, read_only: bool, f: impl FnOnce(&mut Self) -> R) -> R {
        let previous = self.read_only;
        self.read_only = read_only;
        let result = f(self);
        self.read_only = previous;
        result
    }

    /// Returns and clears the clipboard strings produced by copy/cut commands
    /// of the Unicode text inputs since the last call.
    ///
    /// Every non-empty selection copied (`Copy` / Ctrl+C) or cut (`Cut` /
    /// Ctrl+X) pushes its text here in command order. The host writes each
    /// string to the system clipboard after the frame. The queue is
    /// independent of [`UiInput::clipboard`] and is not cleared by
    /// [`Ui::begin`].
    pub fn take_clipboard_writes(&mut self) -> Vec<String> {
        std::mem::take(&mut self.clipboard_writes)
    }

    /// Current selection of the Unicode text widget `id` as normalized
    /// `(start, end)` character indices (`start < end`), or `None` when there
    /// is no selection or the widget has never been drawn.
    ///
    /// Indices are Unicode scalar (`char`) offsets in the widget's value and
    /// may be stale after the caller replaces the value; the next frame's
    /// text widget clamps them.
    pub fn text_selection(&self, id: &str) -> Option<(usize, usize)> {
        let state = self.text_edits.get(&widget_id(id))?;
        if state.anchor == state.cursor {
            return None;
        }
        Some(if state.anchor < state.cursor {
            (state.anchor, state.cursor)
        } else {
            (state.cursor, state.anchor)
        })
    }

    /// Drops keyboard focus and any in-flight press or drag.
    pub fn clear_focus(&mut self) {
        self.focus = None;
        self.active = None;
        self.drag = None;
        self.release_pending = None;
        self.text_focus = None;
    }

    /// Whether any widget currently owns keyboard focus.
    pub fn has_focus(&self) -> bool {
        self.focus.is_some()
    }

    /// Whether a text input owns keyboard focus in the current frame.
    ///
    /// This is true after a [`Ui::text_input`] or
    /// [`Ui::text_input_with_font`] call in this frame reported a focused,
    /// enabled input, and stays true until the next [`Ui::begin`] or
    /// [`Ui::clear_focus`]. Call it after drawing the frame's text inputs (for
    /// example right before presenting the frame) to decide whether the host
    /// should allow IME input.
    pub fn has_text_focus(&self) -> bool {
        self.text_focus.is_some()
    }

    /// Whether the text input identified by `id` owns keyboard focus in the
    /// current frame.
    ///
    /// Same timing as [`Ui::has_text_focus`]: it reflects the `text_input` /
    /// `text_input_with_font` calls made so far this frame.
    pub fn text_input_focused(&self, id: &str) -> bool {
        self.text_focus == Some(widget_id(id))
    }

    /// Pushes a clip rectangle onto the context's clip stack.
    ///
    /// Drawing and newly registered widgets are clipped to the intersection of
    /// `rect` with the current clip and the viewport until [`Ui::pop_clip`].
    pub fn push_clip(&mut self, rect: [f32; 4]) {
        self.canvas.push_clip(rect);
    }

    /// Pops the most recent clip rectangle; no-op when the stack is empty.
    pub fn pop_clip(&mut self) {
        self.canvas.pop_clip();
    }

    /// Effective clip rectangle for drawing and hit testing right now.
    ///
    /// Equals [`UiCanvas::current_clip`] on the internal canvas.
    pub fn current_clip(&self) -> [f32; 4] {
        self.canvas.current_clip()
    }

    /// Whether focused text inputs draw a caret; enabled by default.
    pub fn set_caret_visible(&mut self, visible: bool) {
        self.caret_visible = visible;
    }

    /// Whether focused text inputs draw a caret.
    pub fn caret_visible(&self) -> bool {
        self.caret_visible
    }

    /// Draws a background panel with a border. Not interactive.
    pub fn panel(&mut self, rect: [f32; 4]) -> Response {
        let theme = self.theme;
        self.canvas.rect(rect, theme.panel);
        self.canvas.outline(rect, theme.panel_border);
        self.passive_response(rect)
    }

    /// Draws left-aligned text at the theme scale, vertically centered. Not
    /// interactive; the response only reports pointer containment.
    pub fn label(&mut self, rect: [f32; 4], text: &str) -> Response {
        self.label_aligned(rect, text, self.theme.scale, Align::Left)
    }

    /// Like [`Ui::label`] with an explicit glyph scale.
    pub fn label_scaled(&mut self, rect: [f32; 4], text: &str, scale: f32) -> Response {
        self.label_aligned(rect, text, scale, Align::Left)
    }

    /// Draws horizontally centered text, vertically centered. Not interactive.
    pub fn label_centered(&mut self, rect: [f32; 4], text: &str) -> Response {
        self.label_aligned(rect, text, self.theme.scale, Align::Center)
    }

    /// Like [`Ui::label_centered`] with an explicit glyph scale.
    pub fn label_centered_scaled(&mut self, rect: [f32; 4], text: &str, scale: f32) -> Response {
        self.label_aligned(rect, text, scale, Align::Center)
    }

    /// Draws text with the requested horizontal alignment, vertically centered.
    /// Not interactive; the response only reports pointer containment.
    pub fn label_aligned(
        &mut self,
        rect: [f32; 4],
        text: &str,
        scale: f32,
        align: Align,
    ) -> Response {
        let theme = self.theme;
        let color = if self.enabled {
            theme.text
        } else {
            theme.text_dim
        };
        let size = self.canvas.text_size(text, scale);
        let inner = inset_rect(rect, theme.padding);
        let x = match align {
            Align::Left => inner[0],
            Align::Center => rect[0] + (rect[2] - size[0]) * 0.5,
            Align::Right => inner[0] + inner[2] - size[0],
        };
        let y = rect[1] + (rect[3] - size[1]) * 0.5;
        self.canvas.text(x, y, scale, color, text);
        self.passive_response(rect)
    }

    /// Draws [`RichText`] inside `rect` and reports pointer containment.
    ///
    /// The text starts at the top-left corner of `rect`; `max_width` is
    /// `rect[2]` and `wrap` controls wrapping as in [`UiCanvas::rich_text`].
    /// Drawing is clipped to `rect` (intersected with the current clip), and
    /// there is no vertical scrolling: content taller than `rect` is simply
    /// clipped. Use [`Ui::begin_scroll`] / [`Ui::end_scroll`] with
    /// [`ScrollArea::rect`] to place rich text in a scrolling region. Not
    /// interactive; the response only reports hover (clip-aware pointer
    /// containment).
    pub fn rich_text(&mut self, rect: [f32; 4], rich: &RichText, wrap: bool) -> Response {
        self.canvas.push_clip(rect);
        self.canvas.rich_text(rect[0], rect[1], rect[2], wrap, rich);
        self.canvas.pop_clip();
        self.passive_response(rect)
    }

    /// Draws a single line of Unicode text with a caller-owned [`FontFace`]
    /// inside `rect` and reports pointer containment.
    ///
    /// The text is laid out with [`UiCanvas::unicode_text`] at `px` pixels in
    /// `color`, left-aligned at `rect` inset by `theme.padding` and vertically
    /// centered in `rect` using the font's line height for `px`. Drawing is
    /// clipped to `rect` intersected with the current clip; the glyph atlas
    /// page is synced from `font`. Not interactive: the response only reports
    /// hover, like [`Ui::label`]. Returns a [`FontError`] for invalid pixel
    /// sizes or a full atlas/cache without drawing anything.
    ///
    /// This is the toolkit entry point for displaying caller text that the
    /// 8x8 bitmap font cannot show, for example Chinese labels or committed IME
    /// text of a [`Ui::text_input`] (the input itself still displays ASCII).
    pub fn unicode_label(
        &mut self,
        rect: [f32; 4],
        text: &str,
        px: f32,
        color: [f32; 4],
        font: &mut FontFace,
    ) -> Result<Response, FontError> {
        let theme = self.theme;
        let line_height = font.line_height(px)?;
        let inner = inset_rect(rect, theme.padding);
        let y = rect[1] + (rect[3] - line_height) * 0.5;
        self.canvas.push_clip(rect);
        let result = self.canvas.unicode_text(inner[0], y, px, color, text, font);
        self.canvas.pop_clip();
        result?;
        Ok(self.passive_response(rect))
    }

    /// [`Ui::unicode_label`] with a caller-owned [`FontFamily`]: characters
    /// missing from the primary font fall back to the next family face, all
    /// glyphs share the family's single atlas page and the text is ordered
    /// with the simplified bidi rules.
    pub fn unicode_label_with_family(
        &mut self,
        rect: [f32; 4],
        text: &str,
        px: f32,
        color: [f32; 4],
        family: &mut FontFamily,
    ) -> Result<Response, FontError> {
        let theme = self.theme;
        let line_height = family.line_height(px)?;
        let inner = inset_rect(rect, theme.padding);
        let y = rect[1] + (rect[3] - line_height) * 0.5;
        self.canvas.push_clip(rect);
        let result = self
            .canvas
            .unicode_text_with_family(inner[0], y, px, color, text, family);
        self.canvas.pop_clip();
        result?;
        Ok(self.passive_response(rect))
    }

    /// Draws [`RichText`] with a caller-owned [`FontFace`] inside `rect` and
    /// reports pointer containment.
    ///
    /// The text starts at the top-left corner of `rect`; `rect[2]` is the wrap
    /// width, `wrap` and `base_px` are forwarded to
    /// [`UiCanvas::unicode_rich_text_sized`], where each span's pixel size is
    /// `base_px * style.scale`. Span colors, backgrounds, underlines and
    /// strikethroughs are honored, and a single span may mix Latin and CJK
    /// text. Drawing is clipped to `rect` intersected with the current clip;
    /// there is no vertical scrolling. Not interactive; the response only
    /// reports hover, exactly like [`Ui::rich_text`]. Returns a [`FontError`]
    /// for invalid pixel sizes or a full atlas/cache.
    pub fn rich_text_with_font(
        &mut self,
        rect: [f32; 4],
        rich: &RichText,
        wrap: bool,
        base_px: f32,
        font: &mut FontFace,
    ) -> Result<Response, FontError> {
        self.canvas.push_clip(rect);
        let result = self
            .canvas
            .unicode_rich_text_sized(rect[0], rect[1], rect[2], base_px, wrap, rich, font);
        self.canvas.pop_clip();
        result?;
        Ok(self.passive_response(rect))
    }

    /// [`Ui::rich_text_with_font`] with a caller-owned [`FontFamily`]:
    /// per-character font fallback into one shared atlas page, bidi reordered
    /// lines and the same styling, wrapping and clipping rules.
    pub fn rich_text_with_family(
        &mut self,
        rect: [f32; 4],
        rich: &RichText,
        wrap: bool,
        base_px: f32,
        family: &mut FontFamily,
    ) -> Result<Response, FontError> {
        self.canvas.push_clip(rect);
        let result = self.canvas.unicode_rich_text_sized_with_family(
            rect[0], rect[1], rect[2], base_px, wrap, rich, family,
        );
        self.canvas.pop_clip();
        result?;
        Ok(self.passive_response(rect))
    }

    /// Draws a button with centered text.
    ///
    /// The response reports hover, press and click as described on
    /// [`Response`]; `Enter` or `Space` activates a focused button.
    pub fn button(&mut self, id: &str, rect: [f32; 4], label: &str) -> Response {
        let key = widget_id(id);
        let enabled = self.enabled;
        self.register(key, rect, enabled);

        let (hovered, pressed, clicked_pointer) = self.button_like(key, rect, enabled);
        let (focused, just_focused) = self.focus_flags(key);
        let clicked = clicked_pointer || (enabled && focused && self.any_activation());

        let theme = self.theme;
        let fill = if !enabled {
            theme.disabled
        } else if pressed {
            theme.pressed
        } else if hovered {
            theme.hover
        } else {
            theme.panel
        };
        let text_color = if enabled { theme.text } else { theme.text_dim };
        self.canvas.rect(rect, fill);
        self.canvas.outline(rect, theme.panel_border);
        let size = self.canvas.text_size(label, theme.scale);
        let x = rect[0] + (rect[2] - size[0]) * 0.5;
        let y = rect[1] + (rect[3] - size[1]) * 0.5;
        self.canvas.text(x, y, theme.scale, text_color, label);
        if enabled && focused {
            self.draw_focus_ring(rect);
        }

        Response {
            hovered,
            pressed,
            clicked,
            changed: false,
            focused,
            enabled,
            just_focused,
        }
    }

    /// Draws a checkbox (label to the right) bound to `value`.
    ///
    /// A click or `Enter`/`Space` while focused flips the value and reports
    /// `changed` and `clicked`.
    pub fn checkbox(
        &mut self,
        id: &str,
        rect: [f32; 4],
        value: &mut bool,
        label: &str,
    ) -> Response {
        let key = widget_id(id);
        let enabled = self.enabled;
        self.register(key, rect, enabled);

        let (hovered, pressed, clicked_pointer) = self.button_like(key, rect, enabled);
        let (focused, just_focused) = self.focus_flags(key);
        let mut clicked = clicked_pointer;
        let mut changed = false;
        if enabled && clicked {
            *value = !*value;
            changed = true;
        }
        if enabled && focused && self.any_activation() {
            *value = !*value;
            clicked = true;
            changed = true;
        }

        let theme = self.theme;
        let side = rect[3].max(0.0);
        let box_rect = [rect[0], rect[1], side, side];
        let fill = if !enabled {
            theme.disabled
        } else if pressed {
            theme.pressed
        } else if hovered {
            theme.hover
        } else {
            theme.panel
        };
        self.canvas.rect(box_rect, fill);
        self.canvas.outline(box_rect, theme.panel_border);
        if *value {
            let check_scale = ((side - 2.0) / 8.0).max(0.25);
            let check_color = if enabled {
                theme.accent
            } else {
                theme.text_dim
            };
            self.canvas.text_centered(
                box_rect[0] + side * 0.5,
                box_rect[1] + (side - 8.0 * check_scale) * 0.5,
                check_scale,
                check_color,
                "X",
            );
        }
        if !label.is_empty() {
            let text_color = if enabled { theme.text } else { theme.text_dim };
            let x = rect[0] + side + theme.padding;
            let y = rect[1] + (rect[3] - 8.0 * theme.scale) * 0.5;
            self.canvas.text(x, y, theme.scale, text_color, label);
        }
        if enabled && focused {
            self.draw_focus_ring(rect);
        }

        Response {
            hovered,
            pressed,
            clicked,
            changed,
            focused,
            enabled,
            just_focused,
        }
    }

    /// Alias for [`Ui::checkbox`]; a boolean toggle rendered as a checkbox.
    pub fn toggle(&mut self, id: &str, rect: [f32; 4], value: &mut bool, label: &str) -> Response {
        self.checkbox(id, rect, value, label)
    }

    /// Draws a horizontal slider bound to `value`.
    ///
    /// Pressing or dragging maps the pointer x over the full widget width to
    /// `min..=max`; the drag is captured across frames and clamped to the range.
    /// Arrow keys move a focused slider by `(max - min) / 100` per event, and a
    /// hovered slider changes by the same step per wheel unit. `changed` is
    /// true when the widget wrote a different value, including clamping an
    /// out-of-range value passed in by the caller. When `label` is non-empty it
    /// is drawn above the track.
    ///
    /// Wheel events are consumed at most once per frame in draw order: a
    /// hovered slider ignores the wheel when a scroll area already consumed it
    /// earlier in the frame, and consumes it itself otherwise (so a scroll area
    /// opened later in the frame does not also scroll). See the [`Ui`] type
    /// docs for the ownership rules.
    pub fn slider(
        &mut self,
        id: &str,
        rect: [f32; 4],
        value: &mut f32,
        min: f32,
        max: f32,
        label: &str,
    ) -> Response {
        let key = widget_id(id);
        let enabled = self.enabled;
        self.register(key, rect, enabled);

        let hovered = enabled && self.hover == Some(key);
        if enabled && self.input.pointer_pressed && self.active == Some(key) {
            self.drag = Some(key);
        }
        let dragging = enabled
            && self.drag == Some(key)
            && (self.input.pointer_down || self.input.pointer_released);
        let pressed = enabled && self.drag == Some(key) && self.input.pointer_down;
        let mut clicked = false;
        if enabled && self.release_pending == Some(key) {
            self.release_pending = None;
            clicked = true;
        }
        let (focused, just_focused) = self.focus_flags(key);

        let (low, high) = if min <= max { (min, max) } else { (max, min) };
        let range = high - low;
        let step = range / 100.0;
        let original = *value;
        let mut new_value = original;

        if enabled {
            if dragging {
                let t = if rect[2] > 0.0 {
                    ((self.input.pointer_pos[0] - rect[0]) / rect[2]).clamp(0.0, 1.0)
                } else {
                    0.0
                };
                new_value = low + t * range;
            }
            if focused {
                let keys = self.input.key_events.clone();
                for event in keys {
                    match event {
                        UiKey::Left | UiKey::Down => new_value -= step,
                        UiKey::Right | UiKey::Up => new_value += step,
                        _ => {}
                    }
                }
            }
            if hovered && !self.wheel_consumed && self.input.wheel != 0.0 {
                new_value += step * self.input.wheel.signum();
                self.wheel_consumed = true;
            }
        }
        new_value = new_value.clamp(low, high);
        let changed = new_value != original;
        *value = new_value;

        if self.input.pointer_released && self.drag == Some(key) {
            self.drag = None;
        }

        let theme = self.theme;
        let scale = theme.scale;
        let label_height = if label.is_empty() {
            0.0
        } else {
            8.0 * scale + theme.padding * 0.5
        };
        let track_rect = [
            rect[0],
            rect[1] + label_height,
            rect[2],
            (rect[3] - label_height).max(0.0),
        ];
        if !label.is_empty() {
            self.canvas
                .text(rect[0], rect[1], scale, theme.text_dim, label);
        }
        let track_height = (track_rect[3] * 0.35).clamp(2.0, 8.0);
        let track_y = track_rect[1] + (track_rect[3] - track_height) * 0.5;
        let track_background = if enabled { theme.panel } else { theme.disabled };
        self.canvas.rect(
            [track_rect[0], track_y, track_rect[2], track_height],
            track_background,
        );
        let t = if range > 0.0 {
            ((new_value - low) / range).clamp(0.0, 1.0)
        } else {
            0.0
        };
        let fill_color = if enabled {
            theme.accent
        } else {
            theme.text_dim
        };
        self.canvas.rect(
            [track_rect[0], track_y, track_rect[2] * t, track_height],
            fill_color,
        );
        let handle_width = (6.0 * scale).max(4.0).min(track_rect[2].max(0.0));
        let handle_limit = (track_rect[0] + track_rect[2] - handle_width).max(track_rect[0]);
        let handle_x = (track_rect[0] + track_rect[2] * t - handle_width * 0.5)
            .clamp(track_rect[0], handle_limit);
        let handle_color = if enabled { theme.text } else { theme.text_dim };
        let handle_rect = [handle_x, track_rect[1], handle_width, track_rect[3]];
        self.canvas.rect(handle_rect, handle_color);
        self.canvas.outline(handle_rect, theme.panel_border);
        if enabled && focused {
            self.draw_focus_ring(rect);
        }

        Response {
            hovered,
            pressed,
            clicked,
            changed,
            focused,
            enabled,
            just_focused,
        }
    }

    /// Draws a single-line text input bound to `value`.
    ///
    /// # Editing
    ///
    /// While the input is focused and enabled it processes input in this
    /// order: every string in [`UiInput::ime_commit`] (in order), then the
    /// frame's key events. Committed strings are appended to `value` as-is —
    /// Unicode is preserved in the `String` even though the bitmap font renders
    /// unsupported glyphs as `?`. Printable ASCII [`UiKey::Char`] values are
    /// appended too; other characters are ignored. `max_chars` limits the
    /// length in Unicode scalar values (`char`s) across both key and IME input;
    /// a commit that would exceed the limit is truncated at a `char` boundary
    /// and the rest is dropped. `0` means unlimited. `Backspace` removes the
    /// last committed character.
    ///
    /// # IME preedit
    ///
    /// [`UiInput::ime_preedit`] is a display-only composition snapshot: it is
    /// drawn after the committed text in the theme's `accent` color with an
    /// accent underline, and is never written into `value`. The caret is drawn
    /// after the preedit (or after the text when there is no preedit). The
    /// toolkit does not edit or consume preedit text: the host IME owns
    /// composition, and `Backspace` always deletes the last committed
    /// character even while a preedit is shown. Commits and preedit are only
    /// applied/displayed while the input is focused and enabled; on
    /// [`UiInput::focus_lost`] they are ignored and the preedit is not shown.
    ///
    /// # Display
    ///
    /// There is no horizontal scrolling: when committed text plus preedit is
    /// wider than the field, the tail is shown. [`Response::changed`] is true
    /// when this call appended committed text (from keys or IME) or removed a
    /// character with `Backspace`. `Home`, `End`, `Delete`, `Left` and `Right`
    /// are ignored, and non-ASCII [`UiKey::Char`] values are not inserted.
    ///
    /// This bitmap-font method keeps its original ASCII, append-only behavior.
    /// For a Unicode input with a persistent caret, insertion at the caret,
    /// `Home`/`End`/`Delete`/arrow navigation and horizontal scrolling, all
    /// rendered through a caller-owned [`FontFace`] on the canvas glyph layer,
    /// use [`Ui::text_input_with_font`].
    pub fn text_input(
        &mut self,
        id: &str,
        rect: [f32; 4],
        value: &mut String,
        max_chars: usize,
    ) -> Response {
        let key = widget_id(id);
        let enabled = self.enabled;
        self.register(key, rect, enabled);

        let (hovered, pressed, clicked) = self.button_like(key, rect, enabled);
        let (focused, just_focused) = self.focus_flags(key);
        let mut changed = false;
        if enabled && focused {
            self.text_focus = Some(key);
            let commits = self.input.ime_commit.clone();
            for commit in commits {
                let room = if max_chars == 0 {
                    usize::MAX
                } else {
                    max_chars.saturating_sub(value.chars().count())
                };
                for ch in commit.chars().take(room) {
                    value.push(ch);
                    changed = true;
                }
            }
            let keys = self.input.key_events.clone();
            for event in keys {
                match event {
                    UiKey::Char(character) if character == ' ' || character.is_ascii_graphic() => {
                        if max_chars == 0 || value.chars().count() < max_chars {
                            value.push(character);
                            changed = true;
                        }
                    }
                    UiKey::Backspace if value.pop().is_some() => {
                        changed = true;
                    }
                    _ => {}
                }
            }
        }

        let theme = self.theme;
        let scale = theme.scale;
        let inner = inset_rect(rect, theme.padding);
        let fill = if !enabled {
            theme.disabled
        } else if pressed {
            theme.pressed
        } else if hovered {
            theme.hover
        } else {
            theme.panel
        };
        self.canvas.rect(rect, fill);
        self.canvas.outline(rect, theme.panel_border);

        let glyph_width = 8.0 * scale;
        let capacity = if glyph_width > 0.0 && inner[2] > 0.0 {
            (inner[2] / glyph_width).floor() as usize
        } else {
            0
        };
        let text_color = if enabled { theme.text } else { theme.text_dim };
        let text_y = inner[1] + (inner[3] - 8.0 * scale) * 0.5;
        let preedit = if enabled && focused {
            self.input.ime_preedit.as_str()
        } else {
            ""
        };
        let total = value.chars().count();
        let preedit_total = preedit.chars().count();
        let skip = (total + preedit_total).saturating_sub(capacity);
        let committed_shown: String = value.chars().skip(skip.min(total)).take(capacity).collect();
        let committed_count = committed_shown.chars().count();
        let preedit_shown: String = preedit
            .chars()
            .skip(skip.saturating_sub(total))
            .take(capacity.saturating_sub(committed_count))
            .collect();
        let preedit_count = preedit_shown.chars().count();
        self.canvas
            .text(inner[0], text_y, scale, text_color, &committed_shown);
        let mut shown_count = committed_count;
        if preedit_count > 0 {
            let preedit_x = inner[0] + committed_count as f32 * glyph_width;
            self.canvas
                .text(preedit_x, text_y, scale, theme.accent, &preedit_shown);
            let thickness = scale.max(1.0);
            self.canvas.rect(
                [
                    preedit_x,
                    text_y + 8.0 * scale - thickness,
                    preedit_count as f32 * glyph_width,
                    thickness,
                ],
                theme.accent,
            );
            shown_count += preedit_count;
        }
        if enabled && focused && self.caret_visible {
            let caret_x = inner[0] + shown_count as f32 * glyph_width;
            let caret_width = (1.5 * scale).max(1.0);
            self.canvas
                .rect([caret_x, text_y, caret_width, 8.0 * scale], theme.accent);
        }
        if enabled && focused {
            self.draw_focus_ring(rect);
        }

        Response {
            hovered,
            pressed,
            clicked,
            changed,
            focused,
            enabled,
            just_focused,
        }
    }

    /// Draws a single-line Unicode text input bound to `value`, shaping and
    /// rendering the text with a caller-owned [`FontFace`].
    ///
    /// This is the Unicode/FontFace counterpart of [`Ui::text_input`]. The
    /// bitmap-font `text_input` keeps its signature and its ASCII, append-only
    /// behavior; this method renders every committed character, preedit
    /// character, selection highlight and the caret through the canvas glyph
    /// layer ([`UiCanvas::draw_shaped_line`] plus the atlas synced from
    /// `font`), even when `value` is pure ASCII, and never uses the 8x8 bitmap
    /// font. Registration, hover, press/release/click, disabled handling, the
    /// focus ring, `Tab`/`BackTab` cycling, click-on-empty defocusing,
    /// [`Ui::has_text_focus`] and [`Ui::text_input_focused`] work exactly like
    /// the bitmap input. `px` is the glyph pixel size (quantized by the
    /// engine).
    ///
    /// For a multi-line text area use [`Ui::text_area_with_font`]; for a
    /// multi-font family sharing one atlas use
    /// [`Ui::text_input_with_family`]. Both accept the same editing commands.
    ///
    /// # Editing, selection and clipboard
    ///
    /// The caret and the selection anchor are Unicode scalar (`char`) indices
    /// in `0..=char_count`; they are clamped to the current character count
    /// on every call, so they stay valid when the caller edits `value` or
    /// changes `max_chars`. A field that has never been seen starts with the
    /// caret at the end of `value` and no selection. `max_chars` limits the
    /// total length in `char`s (`0` means unlimited); characters that do not
    /// fit are dropped, existing text is never truncated.
    ///
    /// While the input is focused and enabled it processes input in this
    /// order:
    ///
    /// 1. **Pointer press / drag**: a press inside the field (the press that
    ///    focuses it, or a later press while focused) moves the caret to the
    ///    character boundary nearest to the pointer's visual position. Without
    ///    Shift the selection collapses there; with [`UiInput::shift_down`]
    ///    the existing anchor is kept (Shift+click extends the selection).
    ///    Holding the button and dragging moves the caret to the nearest
    ///    boundary under the pointer (clamped to the field's text) while the
    ///    anchor stays fixed, selecting a range.
    /// 2. **IME commits**: every string in [`UiInput::ime_commit`], in order,
    ///    replaces the selection (or inserts at the caret when there is none)
    ///    as-is, truncated at a `char` boundary when `max_chars` leaves less
    ///    room; the caret moves past the inserted characters.
    /// 3. **Key events** in arrival order:
    ///    * [`UiKey::Char`] inserts the character at the caret / replaces the
    ///      selection when it is not a control character; printable ASCII,
    ///      spaces and arbitrary Unicode scalars are accepted. While
    ///      [`UiInput::ctrl_down`] is set, `Char('a'|'A')`, `Char('c'|'C')`,
    ///      `Char('x'|'X')` and `Char('v'|'V')` act as select-all, copy, cut
    ///      and paste, and other characters are ignored;
    ///    * [`UiKey::SelectAll`] selects the whole text (`anchor = 0`,
    ///      `cursor = len`);
    ///    * [`UiKey::Copy`] pushes the selected text (if any) to
    ///      [`Ui::take_clipboard_writes`] without changing `value`;
    ///    * [`UiKey::Cut`] pushes the selected text to the clipboard queue and
    ///      deletes it; [`UiKey::Paste`] inserts
    ///      [`UiInput::clipboard`] at the caret, replacing the selection.
    ///      Single-line paste drops CR/LF and other control characters;
    ///    * [`UiKey::Backspace`] / [`UiKey::Delete`] delete the selection when
    ///      there is one, otherwise the character before / after the caret;
    ///    * [`UiKey::Left`] / [`UiKey::Right`] move the caret by one character
    ///      (clamped to `0..=char_count`); without Shift a non-empty selection
    ///      collapses to its start / end. With [`UiInput::shift_down`] the
    ///      anchor stays put and the selection grows or shrinks;
    ///    * [`UiKey::Home`] / [`UiKey::End`] jump to the start / end of the
    ///      text, keeping the anchor with Shift;
    ///    * `Tab` / `BackTab` (handled globally by [`Ui::begin`]), `Enter`,
    ///      `Escape`, `Up` and `Down` are ignored; `Enter` never activates a
    ///      text input.
    ///
    /// All editing operations replace the selected range first, so typing,
    /// IME commits and paste overwrite a selection and Backspace/Delete remove
    /// it before touching neighbouring characters. With the caret at a
    /// boundary and no selection they keep their original behavior.
    /// [`Response::changed`] is true only when this call modified `value`
    /// (typed/committed/pasted characters inserted or text deleted by
    /// Backspace, Delete, Cut or a replacing edit); moving the caret, changing
    /// the selection, clicking, scrolling, copying, showing a preedit or
    /// rejecting an edit do not report `changed`. There is no selection,
    /// drag-select, clipboard or multi-line behavior in the bitmap
    /// [`Ui::text_input`].
    ///
    /// # Read-only and disabled
    ///
    /// A disabled input (`with_enabled(false)`) does not focus, accepts no
    /// input at all and reports `enabled == false`. A read-only input
    /// ([`Ui::with_read_only`]) stays enabled and focusable, allows caret
    /// movement, selection, Shift-selection, `SelectAll` and `Copy` (so text
    /// can be copied out), but rejects typing, IME commits, Backspace, Delete,
    /// Cut and Paste without reporting `changed`.
    ///
    /// # Persistent state
    ///
    /// Caret, selection anchor and horizontal scroll offset are persisted per
    /// widget `id`, independently of focus: they survive frames, blur and
    /// re-focus (and frames that do not draw the widget). On
    /// [`UiInput::focus_lost`], [`Ui::begin`] drops focus and in-flight press
    /// state, the frame's IME and key events are ignored, and the stored caret
    /// and selection stay where they were (still clamped to the current
    /// text). Selection highlighting is drawn only while the input is focused
    /// and enabled. [`Ui::text_selection`] reads the persisted selection.
    ///
    /// # IME preedit
    ///
    /// [`UiInput::ime_preedit`] is a display-only composition snapshot: it is
    /// drawn in the theme's `accent` color with an accent underline at the
    /// caret position, between the committed text before and after the caret,
    /// and is never written into `value`. It does not move the caret. While a
    /// preedit is shown the caret is drawn after the preedit. Commits and
    /// preedit are only applied/displayed while the input is focused and
    /// enabled; on [`UiInput::focus_lost`] they are ignored and the preedit is
    /// not drawn. `Backspace` and `Delete` always edit the committed `value`
    /// even while a preedit is shown (replacing/removing the selection first).
    ///
    /// # Rendering and bidi
    ///
    /// Styling follows [`Ui::text_input`]: background `disabled` / `pressed` /
    /// `hover` / `panel`, a one-pixel `panel_border` outline, committed text in
    /// `text` (`text_dim` when disabled), preedit, selection highlight and
    /// caret in `accent` (the selection uses the accent color with alpha
    /// scaled to 35%), and the focus ring when focused and enabled. The line
    /// box is vertically centered in `rect` using the engine line height; the
    /// text starts at `rect` inset by `theme.padding`. The whole display line
    /// (committed text plus preedit at the caret) is shaped, split into
    /// simplified bidi runs and ordered visually left-to-right; by default
    /// the paragraph base direction is that of `value` (first strong
    /// character). Draw order per frame: background, outline, selection
    /// rectangles, preedit underline, glyphs, caret, then the focus ring,
    /// with glyphs, selection and caret clipped to
    /// `[inner.x, rect.y, inner.width, rect.height]` (intersected with the
    /// active clip stack).
    ///
    /// The caret is a plain rectangle of height `line_height` at the visual
    /// boundary after the committed text before the caret and the preedit (if
    /// any), with width `(quantized_px * 0.08).max(1.0)` — the same factor as
    /// the preedit underline thickness. It is drawn only when the input is
    /// enabled, focused and [`Ui::set_caret_visible`] is `true`. When the
    /// caret or the selection would leave the inner horizontal range, the
    /// stored scroll offset is adjusted just enough to keep the caret (and
    /// the selection span, when it fits) inside, then clamped to
    /// `0..=(line_width + caret_width - inner_width).max(0)`; the offset
    /// persists per `id` and is clamped back when the text shrinks.
    ///
    /// # Errors
    ///
    /// An invalid `px` returns [`FontError::InvalidPx`] before the widget is
    /// registered, drawn or edited. Layout and rasterization finish before
    /// any vertex is emitted, so other errors ([`FontError::AtlasFull`],
    /// [`FontError::GlyphCacheFull`], ...) also leave the canvas untouched for
    /// this call; edits already applied earlier in the call stay in `value`
    /// and the stored state is updated again on the next successful call.
    pub fn text_input_with_font(
        &mut self,
        id: &str,
        rect: [f32; 4],
        value: &mut String,
        max_chars: usize,
        font: &mut FontFace,
        px: f32,
    ) -> Result<Response, FontError> {
        self.text_input_engine(id, rect, value, max_chars, font.engine_mut(), px)
    }

    /// [`Ui::text_input_with_font`] with a caller-owned [`FontFamily`].
    ///
    /// Every character is shaped by the first family face that contains it
    /// (the primary wins when several do), all glyphs are rasterized into the
    /// family's single shared atlas page and emitted on the canvas' one glyph
    /// layer. Editing, selection, clipboard, read-only and error behavior are
    /// identical to [`Ui::text_input_with_font`].
    pub fn text_input_with_family(
        &mut self,
        id: &str,
        rect: [f32; 4],
        value: &mut String,
        max_chars: usize,
        family: &mut FontFamily,
        px: f32,
    ) -> Result<Response, FontError> {
        self.text_input_engine(id, rect, value, max_chars, family.engine_mut(), px)
    }

    #[allow(clippy::too_many_arguments)]
    fn text_input_engine(
        &mut self,
        id: &str,
        rect: [f32; 4],
        value: &mut String,
        max_chars: usize,
        engine: &mut Engine,
        px: f32,
    ) -> Result<Response, FontError> {
        // Reject an invalid pixel size before touching any state or canvas.
        engine.line_height(px)?;
        let px_q = Engine::quantize_px(px)?;
        let key = widget_id(id);
        let enabled = self.enabled;
        self.register(key, rect, enabled);

        let (hovered, pressed, clicked) = self.button_like(key, rect, enabled);
        let (focused, just_focused) = self.focus_flags(key);
        let active_focus = enabled && focused;
        let editing = active_focus && !self.read_only;

        let mut len = value.chars().count();
        let state = self.text_edits.get(&key).copied().unwrap_or(TextEditState {
            cursor: len,
            anchor: len,
            scroll: 0.0,
            scroll_y: 0.0,
        });
        let mut cursor = state.cursor.min(len);
        let mut anchor = state.anchor.min(len);
        let mut scroll = if state.scroll.is_finite() {
            state.scroll
        } else {
            0.0
        };
        let mut changed = false;

        let preedit_text = if active_focus {
            self.input.ime_preedit.clone()
        } else {
            String::new()
        };
        let preedit_len = preedit_text.chars().count();
        let mut base = bidi::bidi_base_direction(value.as_str());

        if active_focus {
            // 1. Pointer press places the caret (and starts a drag-selection);
            //    drag frames move the caret while keeping the anchor.
            let press_here =
                self.input.pointer_pressed && self.active == Some(key) && self.pointer_hits(rect);
            let dragging = self.drag == Some(key) && self.input.pointer_down;
            if press_here || dragging {
                let chars = single_line_display_chars(value, cursor, &preedit_text);
                let layout = engine.layout_styled_line(&chars, px, base)?;
                let inner = inset_rect(rect, self.theme.padding);
                let local_x = self.input.pointer_pos[0] - inner[0] + scroll.max(0.0);
                let display_index = nearest_boundary(&layout.boundary_x, local_x);
                let clicked_cursor =
                    display_to_committed(display_index, cursor.min(len), preedit_len).min(len);
                cursor = clicked_cursor;
                if press_here {
                    if !self.input.shift_down {
                        anchor = clicked_cursor;
                    }
                    self.drag = Some(key);
                }
            }
            if self.input.pointer_released && self.drag == Some(key) {
                self.drag = None;
            }
            // 2./3. IME commits and key events.
            self.process_text_events(
                value,
                max_chars,
                false,
                editing,
                engine,
                px,
                f32::INFINITY,
                &mut cursor,
                &mut anchor,
                &mut changed,
            )?;
        }
        len = value.chars().count();
        cursor = cursor.min(len);
        anchor = anchor.min(len);
        base = bidi::bidi_base_direction(value.as_str());

        // Shape the final display line (committed text with the preedit
        // inserted at the caret) and rasterize every glyph before emitting
        // any geometry, so font errors leave the canvas untouched.
        let display_chars = single_line_display_chars(value, cursor, &preedit_text);
        let layout = engine.layout_styled_line(&display_chars, px, base)?;
        for glyph in &layout.glyphs {
            engine.ensure_glyph_quantized(glyph.face, glyph.gid, px_q)?;
        }
        // Layout and rasterization succeeded, so this frame reports focus.
        if active_focus {
            self.text_focus = Some(key);
        }

        let theme = self.theme;
        let line_height = layout.line_height;
        let thickness = (layout.px * 0.08).max(1.0);
        let caret_width = thickness;
        let total_width = layout.width;
        let caret_display = (cursor + preedit_len).min(layout.char_count);
        let caret_content_x = layout.boundary_x[caret_display];
        let preedit_at = cursor.min(len);
        let (sel_start, sel_end) = selection_range(anchor, cursor, len);
        let mut selected = vec![false; layout.char_count];
        for index in sel_start..sel_end {
            let display_index = committed_char_to_display(index, preedit_at, preedit_len);
            if display_index < layout.char_count {
                selected[display_index] = true;
            }
        }
        let spans = if active_focus {
            selection_spans(&layout, &selected)
        } else {
            Vec::new()
        };

        let inner = inset_rect(rect, theme.padding);
        let max_offset = (total_width + caret_width - inner[2]).max(0.0);
        let mut min_x = caret_content_x;
        let mut max_x = caret_content_x + caret_width;
        for (left, right) in &spans {
            min_x = min_x.min(*left);
            max_x = max_x.max(*right);
        }
        if active_focus {
            // Keep the whole caret visible first (the original behavior).
            if caret_content_x + caret_width > scroll + inner[2] {
                scroll = caret_content_x + caret_width - inner[2];
            }
            if caret_content_x < scroll {
                scroll = caret_content_x;
            }
            // Then reveal the selection as far as possible without pushing
            // the caret out of the inner rectangle.
            if sel_start < sel_end {
                if min_x < scroll {
                    let candidate = min_x;
                    if caret_content_x + caret_width <= candidate + inner[2] {
                        scroll = candidate;
                    }
                }
                if max_x > scroll + inner[2] {
                    let candidate = max_x - inner[2];
                    if caret_content_x >= candidate {
                        scroll = candidate;
                    }
                }
            }
        }
        let scroll = scroll.clamp(0.0, max_offset);
        self.text_edits.insert(
            key,
            TextEditState {
                cursor,
                anchor,
                scroll,
                scroll_y: 0.0,
            },
        );

        let fill = if !enabled {
            theme.disabled
        } else if pressed {
            theme.pressed
        } else if hovered {
            theme.hover
        } else {
            theme.panel
        };
        self.canvas.rect(rect, fill);
        self.canvas.outline(rect, theme.panel_border);

        let text_color = if enabled { theme.text } else { theme.text_dim };
        let text_y = rect[1] + (rect[3] - line_height) * 0.5;
        let origin_x = inner[0] - scroll;
        self.canvas.sync_atlas_engine(engine);
        self.canvas
            .push_clip([inner[0], rect[1], inner[2], rect[3]]);
        if active_focus {
            let highlight = selection_color(&theme);
            for (left, right) in &spans {
                self.canvas.rect(
                    [origin_x + left, text_y, right - left, line_height],
                    highlight,
                );
            }
        }
        if active_focus && preedit_len > 0 {
            let start = preedit_at.min(layout.char_count);
            let end = (preedit_at + preedit_len).min(layout.char_count);
            let mut left = f32::INFINITY;
            let mut right = f32::NEG_INFINITY;
            for &(box_left, box_right) in layout.char_box.iter().take(end).skip(start) {
                left = left.min(box_left);
                right = right.max(box_right);
            }
            if right > left {
                self.canvas.rect(
                    [
                        origin_x + left,
                        text_y + line_height - thickness,
                        right - left,
                        thickness,
                    ],
                    theme.accent,
                );
            }
        }
        for glyph in &layout.glyphs {
            let slot = engine.ensure_glyph_quantized(glyph.face, glyph.gid, px_q)?;
            if slot.size[0] > 0.0 && slot.size[1] > 0.0 {
                let gx = origin_x + glyph.x + glyph.x_offset + slot.left;
                let gy = text_y + layout.ascent - glyph.y_offset - slot.top;
                let color = if glyph.tag == 1 {
                    theme.accent
                } else {
                    text_color
                };
                self.canvas
                    .push_glyph_quad(gx, gy, slot.size[0], slot.size[1], slot.uv, color);
            }
        }
        if active_focus && self.caret_visible {
            self.canvas.rect(
                [origin_x + caret_content_x, text_y, caret_width, line_height],
                theme.accent,
            );
        }
        self.canvas.pop_clip();
        if active_focus {
            self.draw_focus_ring(rect);
        }

        Ok(Response {
            hovered,
            pressed,
            clicked,
            changed,
            focused,
            enabled,
            just_focused,
        })
    }

    /// Draws a multi-line Unicode text area bound to `value`, shaping and
    /// rendering the text with a caller-owned [`FontFace`].
    ///
    /// # Layout and display
    ///
    /// `value` may contain `\n` line breaks. Logical lines are split at `\n`
    /// and each logical line is soft-wrapped to the inner width
    /// (`rect.width - 2 * theme.padding`) for display only: soft wraps are
    /// **not** inserted into `value`, and `value` is only ever modified by
    /// editing commands. Wrapping is greedy per character/word on the shaped
    /// advances; a single character wider than the row still occupies its own
    /// row. Every visual row is shaped and reordered with the simplified bidi
    /// rules using its logical line's base direction (first strong character
    /// of that line). Rows are stacked top-to-bottom at the engine line height
    /// starting at `rect` inset by `theme.padding` and clipped to that inner
    /// rectangle.
    ///
    /// There is no horizontal scrolling: long lines wrap. Vertical scrolling
    /// is tracked per widget `id` and follows the caret whenever the text area
    /// is focused and enabled: the caret's visual row is kept inside the inner
    /// rectangle (scrolling just enough, clamped to
    /// `0..=(row_count * line_height - inner_height).max(0)`). Styling matches
    /// [`Ui::text_input_with_font`]: `disabled` / `pressed` / `hover` /
    /// `panel` background, a one-pixel outline, committed text in `text`
    /// (`text_dim` when disabled), preedit/selection/caret in `accent`
    /// (selection highlight uses accent at 35% alpha), and the focus ring.
    /// The caret is drawn at the visual position of the logical caret on its
    /// row; selection highlighting covers the selected characters on every
    /// visible row (selected `\n` characters have no glyph and add no box).
    ///
    /// # Editing and navigation
    ///
    /// Caret, anchor, selection and clipboard commands are the same character
    /// (`char`) indexed model as [`Ui::text_input_with_font`], extended to
    /// multiple lines:
    ///
    /// * [`UiKey::Enter`] (or `UiKey::Char('\n')`) inserts a `\n` at the caret
    ///   / replaces the selection when editing is allowed and `max_chars`
    ///   leaves room; `max_chars` counts all characters including newlines
    ///   (`0` unlimited).
    /// * `Backspace` deletes the selected range if there is one; without a
    ///   selection it deletes the character before the caret — which deletes
    ///   a `\n` and joins the previous line when the caret is at a line
    ///   start. `Delete` deletes the selection, or the character after the
    ///   caret (a `\n` at a line end joins the next line).
    /// * `Left` / `Right` move by one character across line breaks (newlines
    ///   are logical characters); without Shift a selection collapses to its
    ///   start / end, with Shift the anchor stays put and the selection
    ///   extends across lines.
    /// * `Home` / `End` move to the start / end of the caret's logical line
    ///   (not the visual row), keeping the anchor with Shift.
    /// * `Up` / `Down` move the caret to the visual row above / below
    ///   (including soft-wrapped rows) at the nearest character boundary to
    ///   the caret's current visual x position, so the visual column is kept
    ///   as closely as possible. With Shift the anchor stays put. On the
    ///   first / last visual row `Up` / `Down` leave the caret unchanged.
    ///   Vertical navigation uses the committed-text geometry; an active IME
    ///   preedit is display-only and does not shift hit testing.
    /// * `SelectAll` selects the whole value; `Copy` pushes the selected text
    ///   (including `\n` characters) to [`Ui::take_clipboard_writes`] without
    ///   modifying the value; `Cut` does the same and deletes the selection;
    ///   `Paste` inserts [`UiInput::clipboard`] at the caret replacing the
    ///   selection. Text-area paste normalizes CRLF and lone CR to `\n` and
    ///   drops other control characters, truncating only at the `max_chars`
    ///   boundary.
    /// * Pointer press positions the caret at the nearest character boundary
    ///   on the clicked visual row (clamped to the first/last row when
    ///   clicking above/below the rows); dragging extends the selection from
    ///   the press anchor across rows; Shift+click keeps the existing anchor.
    ///   Click hit testing uses committed-text geometry.
    /// * IME commits replace the selection / insert at the caret exactly like
    ///   the single-line input. [`UiInput::ime_preedit`] is drawn
    ///   display-only on the caret's visual row at the caret position, and an
    ///   IME commit replaces the selection.
    ///
    /// No-selection behavior is explicit: without a selection every command
    /// above acts on the caret as described, and `Backspace`/`Delete`/typing
    /// keep their original single-character semantics.
    ///
    /// Read-only ([`Ui::with_read_only`]) and disabled behavior match
    /// [`Ui::text_input_with_font`]: read-only allows selection, navigation
    /// and copy only; disabled accepts no input. `changed` is true only when
    /// `value` was modified. Caret, anchor and vertical scroll persist per
    /// widget `id`; [`Ui::has_text_focus`] / [`Ui::text_input_focused`]
    /// include this widget.
    ///
    /// # Errors
    ///
    /// Invalid `px` returns [`FontError::InvalidPx`] before registration,
    /// drawing or editing. Layout and rasterization are completed for the
    /// drawn rows before any vertex is emitted, so atlas/cache errors leave
    /// the canvas untouched for the call (edits already applied stay in
    /// `value`).
    pub fn text_area_with_font(
        &mut self,
        id: &str,
        rect: [f32; 4],
        value: &mut String,
        max_chars: usize,
        font: &mut FontFace,
        px: f32,
    ) -> Result<Response, FontError> {
        self.text_area_engine(id, rect, value, max_chars, font.engine_mut(), px)
    }

    /// [`Ui::text_area_with_font`] with a caller-owned [`FontFamily`]: each
    /// character is shaped by the first family face that contains it, all
    /// glyphs share the family's single atlas page and are emitted on the
    /// canvas' one glyph layer. Editing, wrapping, scrolling, bidi and error
    /// behavior are identical to [`Ui::text_area_with_font`].
    pub fn text_area_with_family(
        &mut self,
        id: &str,
        rect: [f32; 4],
        value: &mut String,
        max_chars: usize,
        family: &mut FontFamily,
        px: f32,
    ) -> Result<Response, FontError> {
        self.text_area_engine(id, rect, value, max_chars, family.engine_mut(), px)
    }

    #[allow(clippy::too_many_arguments)]
    fn text_area_engine(
        &mut self,
        id: &str,
        rect: [f32; 4],
        value: &mut String,
        max_chars: usize,
        engine: &mut Engine,
        px: f32,
    ) -> Result<Response, FontError> {
        engine.line_height(px)?;
        let px_q = Engine::quantize_px(px)?;
        let key = widget_id(id);
        let enabled = self.enabled;
        self.register(key, rect, enabled);
        let (hovered, pressed, clicked) = self.button_like(key, rect, enabled);
        let (focused, just_focused) = self.focus_flags(key);
        let active_focus = enabled && focused;
        let editing = active_focus && !self.read_only;
        let theme = self.theme;
        let inner = inset_rect(rect, theme.padding);
        let max_width = inner[2];

        let len = value.chars().count();
        let state = self.text_edits.get(&key).copied().unwrap_or(TextEditState {
            cursor: len,
            anchor: len,
            scroll: 0.0,
            scroll_y: 0.0,
        });
        let mut cursor = state.cursor.min(len);
        let mut anchor = state.anchor.min(len);
        let mut scroll_y = if state.scroll_y.is_finite() {
            state.scroll_y
        } else {
            0.0
        };
        let mut changed = false;

        let preedit_text = if active_focus {
            self.input.ime_preedit.clone()
        } else {
            String::new()
        };
        let preedit_len = preedit_text.chars().count();

        if active_focus {
            let press_here =
                self.input.pointer_pressed && self.active == Some(key) && self.pointer_hits(rect);
            let dragging = self.drag == Some(key) && self.input.pointer_down;
            if press_here || dragging {
                let layout = build_area_layout(engine, value, px, max_width)?;
                let index = area_hit_test(&layout, inner, scroll_y, self.input.pointer_pos);
                cursor = index;
                if press_here {
                    if !self.input.shift_down {
                        anchor = index;
                    }
                    self.drag = Some(key);
                }
            }
            if self.input.pointer_released && self.drag == Some(key) {
                self.drag = None;
            }
            self.process_text_events(
                value,
                max_chars,
                true,
                editing,
                engine,
                px,
                max_width,
                &mut cursor,
                &mut anchor,
                &mut changed,
            )?;
        }
        let len = value.chars().count();
        cursor = cursor.min(len);
        anchor = anchor.min(len);

        // Layout of the edited value for drawing.
        let layout = build_area_layout(engine, value, px, max_width)?;
        let cursor_row_index = layout.cursor_row(cursor);
        let cursor_row = &layout.rows[cursor_row_index];
        let local_cursor = cursor
            .saturating_sub(cursor_row.doc_start)
            .min(cursor_row.layout.char_count);

        // Display layout of the caret row with the IME preedit inserted at
        // the caret (other rows use their committed layout).
        let cursor_display_layout: Option<LineLayout> = if active_focus && preedit_len > 0 {
            let row_chars: Vec<char> = value
                .chars()
                .skip(cursor_row.doc_start)
                .take(cursor_row.doc_end - cursor_row.doc_start)
                .collect();
            let mut display_chars: Vec<LayoutChar> =
                Vec::with_capacity(row_chars.len() + preedit_len);
            for (index, &ch) in row_chars.iter().enumerate() {
                if index == local_cursor {
                    for p in preedit_text.chars() {
                        display_chars.push(LayoutChar {
                            ch: clean_line_char(p),
                            tag: 1,
                        });
                    }
                }
                display_chars.push(LayoutChar { ch, tag: 0 });
            }
            if local_cursor >= row_chars.len() {
                for p in preedit_text.chars() {
                    display_chars.push(LayoutChar {
                        ch: clean_line_char(p),
                        tag: 1,
                    });
                }
            }
            Some(engine.layout_styled_line(&display_chars, px, cursor_row.base)?)
        } else {
            None
        };
        let cursor_preedit_len = if cursor_display_layout.is_some() {
            preedit_len
        } else {
            0
        };

        let line_height = layout.line_height;
        let total_height = layout.rows.len() as f32 * line_height;
        let max_scroll = (total_height - inner[3]).max(0.0);
        if active_focus {
            let row_top = cursor_row_index as f32 * line_height;
            let row_bottom = row_top + line_height;
            if row_top < scroll_y {
                scroll_y = row_top;
            }
            if row_bottom > scroll_y + inner[3] {
                scroll_y = row_bottom - inner[3];
            }
        }
        let scroll_y = scroll_y.clamp(0.0, max_scroll);

        let row_is_visible = |row_index: usize| -> bool {
            let row_top = inner[1] + row_index as f32 * line_height - scroll_y;
            row_top + line_height > inner[1] + 1e-4 && row_top < inner[1] + inner[3] - 1e-4
        };
        let row_layout_for = |row_index: usize| -> &LineLayout {
            if row_index == cursor_row_index
                && let Some(display) = &cursor_display_layout
            {
                return display;
            }
            &layout.rows[row_index].layout
        };
        // Rasterize every glyph of the rows to be drawn before emitting any
        // geometry so font errors leave the canvas untouched.
        for row_index in 0..layout.rows.len() {
            if !row_is_visible(row_index) {
                continue;
            }
            for glyph in &row_layout_for(row_index).glyphs {
                engine.ensure_glyph_quantized(glyph.face, glyph.gid, px_q)?;
            }
        }
        if active_focus {
            self.text_focus = Some(key);
        }

        let (sel_start, sel_end) = selection_range(anchor, cursor, len);
        let thickness = (layout.px * 0.08).max(1.0);
        let caret_width = thickness;
        let text_color = if enabled { theme.text } else { theme.text_dim };
        let highlight = selection_color(&theme);
        self.text_edits.insert(
            key,
            TextEditState {
                cursor,
                anchor,
                scroll: state.scroll,
                scroll_y,
            },
        );

        let fill = if !enabled {
            theme.disabled
        } else if pressed {
            theme.pressed
        } else if hovered {
            theme.hover
        } else {
            theme.panel
        };
        self.canvas.rect(rect, fill);
        self.canvas.outline(rect, theme.panel_border);
        self.canvas.sync_atlas_engine(engine);
        self.canvas.push_clip(inner);
        for (row_index, row) in layout.rows.iter().enumerate() {
            if !row_is_visible(row_index) {
                continue;
            }
            let row_top = inner[1] + row_index as f32 * line_height - scroll_y;
            let is_cursor_row = row_index == cursor_row_index;
            let row_layout = row_layout_for(row_index);
            let preedit_at = if is_cursor_row { local_cursor } else { 0 };
            let preedit_on_row = if is_cursor_row { cursor_preedit_len } else { 0 };
            if active_focus && sel_start < sel_end {
                let local_start = sel_start.saturating_sub(row.doc_start);
                let local_end = sel_end.min(row.doc_end).saturating_sub(row.doc_start);
                let row_len = row.doc_end - row.doc_start;
                if local_start < local_end && local_end <= row_len {
                    let mut selected = vec![false; row_layout.char_count];
                    for index in local_start..local_end {
                        let display_index =
                            committed_char_to_display(index, preedit_at, preedit_on_row);
                        if display_index < row_layout.char_count {
                            selected[display_index] = true;
                        }
                    }
                    for (left, right) in selection_spans(row_layout, &selected) {
                        self.canvas.rect(
                            [inner[0] + left, row_top, right - left, line_height],
                            highlight,
                        );
                    }
                }
            }
            if is_cursor_row && active_focus && preedit_on_row > 0 {
                let start = preedit_at.min(row_layout.char_count);
                let end = (preedit_at + preedit_on_row).min(row_layout.char_count);
                let mut left = f32::INFINITY;
                let mut right = f32::NEG_INFINITY;
                for &(box_left, box_right) in row_layout.char_box.iter().take(end).skip(start) {
                    left = left.min(box_left);
                    right = right.max(box_right);
                }
                if right > left {
                    self.canvas.rect(
                        [
                            inner[0] + left,
                            row_top + line_height - thickness,
                            right - left,
                            thickness,
                        ],
                        theme.accent,
                    );
                }
            }
            for glyph in &row_layout.glyphs {
                let slot = engine.ensure_glyph_quantized(glyph.face, glyph.gid, px_q)?;
                if slot.size[0] > 0.0 && slot.size[1] > 0.0 {
                    let gx = inner[0] + glyph.x + glyph.x_offset + slot.left;
                    let gy = row_top + row_layout.ascent - glyph.y_offset - slot.top;
                    let color = if glyph.tag == 1 {
                        theme.accent
                    } else {
                        text_color
                    };
                    self.canvas
                        .push_glyph_quad(gx, gy, slot.size[0], slot.size[1], slot.uv, color);
                }
            }
            if is_cursor_row && active_focus && self.caret_visible {
                let caret_boundary = (local_cursor + preedit_on_row).min(row_layout.char_count);
                let caret_x = row_layout.boundary_x[caret_boundary];
                self.canvas.rect(
                    [inner[0] + caret_x, row_top, caret_width, line_height],
                    theme.accent,
                );
            }
        }
        self.canvas.pop_clip();
        if active_focus {
            self.draw_focus_ring(rect);
        }

        Ok(Response {
            hovered,
            pressed,
            clicked,
            changed,
            focused,
            enabled,
            just_focused,
        })
    }

    /// Draws a progress bar; `value` is clamped to `0..=1`.
    ///
    /// Not interactive: the response only reports pointer containment. A
    /// non-empty `label` is drawn centered over the bar.
    pub fn progress(&mut self, rect: [f32; 4], value: f32, label: &str) -> Response {
        let theme = self.theme;
        let enabled = self.enabled;
        let t = value.clamp(0.0, 1.0);
        let background = if enabled { theme.panel } else { theme.disabled };
        self.canvas.rect(rect, background);
        self.canvas.rect(
            [rect[0], rect[1], rect[2] * t, rect[3]],
            if enabled {
                theme.accent
            } else {
                theme.text_dim
            },
        );
        self.canvas.outline(rect, theme.panel_border);
        if !label.is_empty() {
            let size = self.canvas.text_size(label, theme.scale);
            let x = rect[0] + (rect[2] - size[0]) * 0.5;
            let y = rect[1] + (rect[3] - size[1]) * 0.5;
            self.canvas.text(
                x,
                y,
                theme.scale,
                if enabled { theme.text } else { theme.text_dim },
                label,
            );
        }
        self.passive_response(rect)
    }

    /// Opens a persistent scroll area for `id` and returns its handle.
    ///
    /// `viewport` is `[x, y, width, height]` in screen pixels (negative width
    /// or height is clamped to zero) and `content_height` is the total height
    /// of the content in pixels. The stored offset for `id` (initially `0`) is
    /// clamped to `0..=max(0, content_height - viewport.height)`. If the
    /// pointer is inside `viewport` and this frame's wheel has not been
    /// consumed yet, the wheel scrolls the area: `offset -= wheel * 24.0`
    /// pixels (positive wheel scrolls up/away, moving the content down),
    /// clamped to the same range. The wheel is then marked consumed for this
    /// frame so later sliders and scroll areas ignore it; a slider drawn
    /// before this call may already have consumed the wheel, in which case the
    /// area does not scroll. See the [`Ui`] type docs for the full ownership
    /// rules.
    ///
    /// The viewport rectangle is pushed onto the clip stack; every widget
    /// drawn until [`Ui::end_scroll`] is clipped to it and only hovered or
    /// pressed while the pointer is inside the viewport. Areas must be closed
    /// with [`Ui::end_scroll`] in the same frame, in reverse order; nested
    /// areas are not supported. Offsets persist across frames (even frames
    /// that do not open the area) and are clamped again on every call.
    pub fn begin_scroll(
        &mut self,
        id: &str,
        viewport: [f32; 4],
        content_height: f32,
    ) -> ScrollArea {
        let key = widget_id(id);
        let vp = [
            viewport[0],
            viewport[1],
            viewport[2].max(0.0),
            viewport[3].max(0.0),
        ];
        let content_height = content_height.max(0.0);
        let max_offset = (content_height - vp[3]).max(0.0);
        let mut offset = self
            .scroll_offsets
            .get(&key)
            .copied()
            .unwrap_or(0.0)
            .clamp(0.0, max_offset);
        if !self.wheel_consumed
            && self.input.wheel != 0.0
            && rect_contains(vp, self.input.pointer_pos)
        {
            offset = (offset - self.input.wheel * SCROLL_WHEEL_STEP).clamp(0.0, max_offset);
            self.wheel_consumed = true;
        }
        self.scroll_offsets.insert(key, offset);
        let content_width = if max_offset > 0.0 {
            (vp[2] - SCROLLBAR_WIDTH).max(0.0)
        } else {
            vp[2]
        };
        let area = ScrollArea {
            id: key,
            rect: vp,
            content_rect: [vp[0], vp[1] - offset, content_width, content_height],
            offset,
            max_offset,
        };
        self.canvas.push_clip(vp);
        self.scroll_stack.push(ScrollFrame {
            area,
            content_height,
        });
        area
    }

    /// Closes the most recently opened scroll area.
    ///
    /// Pops the viewport clip pushed by [`Ui::begin_scroll`] and, when the area
    /// can scroll (`max_offset > 0`), draws its scrollbar after the pop: a
    /// `6`-pixel-wide track on the right edge of the viewport in the theme's
    /// `panel` color and a thumb in the theme's `text_dim` color. The thumb
    /// height is `viewport.height * viewport.height / content_height` (at
    /// least `8` pixels, at most the viewport height) and slides from the top
    /// of the track at offset `0` to the bottom at `max_offset`. Does nothing
    /// (beyond the pop) when no scroll area is open.
    pub fn end_scroll(&mut self) {
        self.canvas.pop_clip();
        let Some(frame) = self.scroll_stack.pop() else {
            return;
        };
        let area = frame.area;
        if area.max_offset <= 0.0 {
            return;
        }
        let vp = area.rect;
        if vp[2] <= 0.0 || vp[3] <= 0.0 {
            return;
        }
        let theme = self.theme;
        let track = [
            vp[0] + vp[2] - SCROLLBAR_WIDTH,
            vp[1],
            SCROLLBAR_WIDTH,
            vp[3],
        ];
        self.canvas.rect(track, theme.panel);
        let thumb_height =
            (vp[3] * (vp[3] / frame.content_height)).clamp(8.0_f32.min(vp[3]), vp[3]);
        let travel = vp[3] - thumb_height;
        let progress = (area.offset / area.max_offset).clamp(0.0, 1.0);
        let thumb = [
            track[0],
            vp[1] + travel * progress,
            SCROLLBAR_WIDTH,
            thumb_height,
        ];
        self.canvas.rect(thumb, theme.text_dim);
    }

    /// Records an interactive widget in the current frame registry.
    fn register(&mut self, id: u64, rect: [f32; 4], enabled: bool) {
        let clip = self.canvas.current_clip();
        self.building.push(WidgetEntry {
            id,
            rect,
            clip,
            enabled,
        });
    }

    /// Focus flags for a widget this frame.
    fn focus_flags(&self, id: u64) -> (bool, bool) {
        let focused = self.focus == Some(id);
        (focused, focused && self.focus_before != self.focus)
    }

    /// Whether the pointer lies inside both `rect` and the current clip.
    fn pointer_hits(&self, rect: [f32; 4]) -> bool {
        let pos = self.input.pointer_pos;
        rect_contains(rect, pos) && rect_contains(self.canvas.current_clip(), pos)
    }

    /// Shared press/click handling for buttons, checkboxes and text inputs.
    ///
    /// Cancels the press candidate when the pointer leaves while pressed, so a
    /// release outside cannot click. "Inside" means inside both the widget
    /// rectangle and the active clip.
    fn button_like(&mut self, id: u64, rect: [f32; 4], enabled: bool) -> (bool, bool, bool) {
        let inside = self.pointer_hits(rect);
        let hovered = enabled && self.hover == Some(id);
        if enabled && self.active == Some(id) && self.input.pointer_down && !inside {
            self.active = None;
        }
        let pressed = enabled && self.active == Some(id) && self.input.pointer_down && inside;
        let mut clicked = false;
        if enabled && self.release_pending == Some(id) {
            self.release_pending = None;
            clicked = inside;
        }
        (hovered, pressed, clicked)
    }

    /// Whether any activation key (`Enter` or `Space`) arrived this frame.
    fn any_activation(&self) -> bool {
        self.input.key_events.iter().any(|key| is_activation(*key))
    }

    /// Response for helpers that never respond to input beyond hover feedback.
    fn passive_response(&self, rect: [f32; 4]) -> Response {
        Response {
            hovered: self.enabled && self.pointer_hits(rect),
            enabled: self.enabled,
            ..Response::none()
        }
    }

    /// Draws a one-pixel focus ring just outside `rect`.
    fn draw_focus_ring(&mut self, rect: [f32; 4]) {
        let theme = self.theme;
        self.canvas.outline(
            [rect[0] - 2.0, rect[1] - 2.0, rect[2] + 4.0, rect[3] + 4.0],
            theme.focus,
        );
    }

    /// Moves focus to the next or previous enabled widget in registry order.
    fn move_focus(&mut self, backwards: bool) {
        let mut order: Vec<u64> = Vec::new();
        for entry in &self.last {
            if entry.enabled && !order.contains(&entry.id) {
                order.push(entry.id);
            }
        }
        if order.is_empty() {
            self.focus = None;
            return;
        }
        let current = self
            .focus
            .and_then(|focus| order.iter().position(|&id| id == focus));
        let next = match (current, backwards) {
            (Some(index), false) => (index + 1) % order.len(),
            (Some(index), true) => (index + order.len() - 1) % order.len(),
            (None, false) => 0,
            (None, true) => order.len() - 1,
        };
        self.focus = Some(order[next]);
    }
}

/// Converts a Unicode scalar (`char`) index into a byte index in `text`.
///
/// Indices at or beyond the character count map to `text.len()`.
fn char_to_byte(text: &str, char_index: usize) -> usize {
    text.char_indices()
        .nth(char_index)
        .map_or(text.len(), |(byte, _)| byte)
}

/// Clipboard/selection command derived from one key event.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum TextCommand {
    SelectAll,
    Copy,
    Cut,
    Paste,
    Char(char),
    Backspace,
    Delete,
    Left,
    Right,
    Home,
    End,
    Up,
    Down,
    Enter,
    Ignore,
}

/// Maps a key event plus the frame's Control snapshot to a text command.
///
/// With `ctrl_down`, the letters `a`, `c`, `x` and `v` (either case) become
/// clipboard/selection commands and every other character is ignored (so
/// Control shortcuts never insert letters into a text widget).
fn text_command(event: UiKey, ctrl_down: bool) -> TextCommand {
    match event {
        UiKey::SelectAll => TextCommand::SelectAll,
        UiKey::Copy => TextCommand::Copy,
        UiKey::Cut => TextCommand::Cut,
        UiKey::Paste => TextCommand::Paste,
        UiKey::Char(ch) if ctrl_down => match ch.to_ascii_lowercase() {
            'a' => TextCommand::SelectAll,
            'c' => TextCommand::Copy,
            'x' => TextCommand::Cut,
            'v' => TextCommand::Paste,
            _ => TextCommand::Ignore,
        },
        UiKey::Char('\n') => TextCommand::Enter,
        UiKey::Char(ch) => TextCommand::Char(ch),
        UiKey::Backspace => TextCommand::Backspace,
        UiKey::Delete => TextCommand::Delete,
        UiKey::Left => TextCommand::Left,
        UiKey::Right => TextCommand::Right,
        UiKey::Home => TextCommand::Home,
        UiKey::End => TextCommand::End,
        UiKey::Up => TextCommand::Up,
        UiKey::Down => TextCommand::Down,
        UiKey::Enter => TextCommand::Enter,
        UiKey::Tab | UiKey::BackTab | UiKey::Escape => TextCommand::Ignore,
    }
}

/// Normalized selection range `(start, end)` (`start <= end`) clamped to `len`.
fn selection_range(anchor: usize, cursor: usize, len: usize) -> (usize, usize) {
    let anchor = anchor.min(len);
    let cursor = cursor.min(len);
    if anchor <= cursor {
        (anchor, cursor)
    } else {
        (cursor, anchor)
    }
}

/// Character slice `start..end` (clamped) of `text`.
fn slice_chars(text: &str, start: usize, end: usize) -> String {
    text.chars()
        .skip(start)
        .take(end.saturating_sub(start))
        .collect()
}

/// Deletes the character range `start..end` from `value` and updates `len`.
///
/// Both indices are clamped to `len`; empty or inverted ranges are a no-op.
fn delete_range(value: &mut String, len: &mut usize, start: usize, end: usize) {
    let start = start.min(*len);
    let end = end.min(*len);
    if start >= end {
        return;
    }
    let byte_start = char_to_byte(value, start);
    let byte_end = char_to_byte(value, end);
    value.replace_range(byte_start..byte_end, "");
    *len -= end - start;
}

/// Inserts `text` at the caret, first replacing the selection, respecting
/// `max_chars` (`0` unlimited) by truncating at a `char` boundary.
///
/// Does nothing when no character fits or `text` is empty; otherwise moves
/// the caret past the inserted text, collapses the selection there and sets
/// `changed`.
#[allow(clippy::too_many_arguments)]
fn insert_text(
    value: &mut String,
    len: &mut usize,
    cursor: &mut usize,
    anchor: &mut usize,
    changed: &mut bool,
    max_chars: usize,
    text: &str,
) {
    let (start, end) = selection_range(*anchor, *cursor, *len);
    let selected = end - start;
    let available = if max_chars == 0 {
        usize::MAX
    } else {
        max_chars.saturating_sub(*len - selected)
    };
    if available == 0 || text.is_empty() {
        return;
    }
    let taken: String = text.chars().take(available).collect();
    if taken.is_empty() {
        return;
    }
    let inserted = taken.chars().count();
    if selected > 0 {
        delete_range(value, len, start, end);
    }
    let byte = char_to_byte(value, start);
    value.insert_str(byte, &taken);
    *len += inserted;
    *cursor = start + inserted;
    *anchor = *cursor;
    *changed = true;
}

/// Sanitizes pasted clipboard text.
///
/// Multi-line widgets normalize CRLF and lone CR to `\n` and drop other
/// control characters; single-line widgets drop CR, LF and other control
/// characters. Printable characters (including Unicode) are kept as-is.
fn sanitize_paste(text: &str, multiline: bool) -> String {
    let mut out = String::new();
    if multiline {
        let mut iter = text.chars().peekable();
        while let Some(ch) = iter.next() {
            match ch {
                '\r' => {
                    if iter.peek() != Some(&'\n') {
                        out.push('\n');
                    }
                }
                '\n' => out.push('\n'),
                other if !other.is_control() => out.push(other),
                _ => {}
            }
        }
    } else {
        for ch in text.chars() {
            if ch != '\r' && ch != '\n' && !ch.is_control() {
                out.push(ch);
            }
        }
    }
    out
}

/// Translucent selection highlight color derived from the theme accent.
fn selection_color(theme: &Theme) -> [f32; 4] {
    let accent = theme.accent;
    [
        accent[0],
        accent[1],
        accent[2],
        (accent[3] * 0.35).clamp(0.0, 1.0),
    ]
}

/// Index of the boundary in `boundary_x` nearest to `x`.
///
/// Ties pick the smaller index; a non-finite `x` maps to boundary `0`.
fn nearest_boundary(boundary_x: &[f32], x: f32) -> usize {
    let mut best = 0usize;
    let mut best_distance = f32::INFINITY;
    for (index, &boundary) in boundary_x.iter().enumerate() {
        let distance = (boundary - x).abs();
        if distance < best_distance {
            best_distance = distance;
            best = index;
        }
    }
    best
}

/// Merges the visual boxes of selected display characters into contiguous
/// `(left, right)` spans, ordered left to right.
fn selection_spans(layout: &LineLayout, selected: &[bool]) -> Vec<(f32, f32)> {
    let mut spans: Vec<(f32, f32)> = Vec::new();
    for (index, &is_selected) in selected.iter().enumerate() {
        if !is_selected {
            continue;
        }
        let Some(&(left, right)) = layout.char_box.get(index) else {
            continue;
        };
        if right - left <= 1e-4 {
            continue;
        }
        spans.push((left, right));
    }
    spans.sort_by(|a, b| a.0.partial_cmp(&b.0).unwrap_or(std::cmp::Ordering::Equal));
    let mut merged: Vec<(f32, f32)> = Vec::new();
    for (left, right) in spans {
        if let Some(last) = merged.last_mut()
            && left <= last.1 + 0.01
        {
            if right > last.1 {
                last.1 = right;
            }
            continue;
        }
        merged.push((left, right));
    }
    merged
}

/// Maps a committed character index to its display index when a preedit of
/// length `preedit_len` is inserted at `preedit_at`.
fn committed_char_to_display(index: usize, preedit_at: usize, preedit_len: usize) -> usize {
    if index < preedit_at {
        index
    } else {
        index + preedit_len
    }
}

/// Maps a display boundary index back to the committed boundary index when a
/// preedit of length `preedit_len` is inserted at `preedit_at`. Boundaries
/// inside the preedit map to `preedit_at`.
fn display_to_committed(boundary: usize, preedit_at: usize, preedit_len: usize) -> usize {
    if boundary <= preedit_at {
        boundary
    } else if boundary >= preedit_at + preedit_len {
        boundary - preedit_len
    } else {
        preedit_at
    }
}

/// Single-line widgets lay out `\n` and `\r` as spaces, like `shape_line`.
fn clean_line_char(ch: char) -> char {
    if ch == '\n' || ch == '\r' { ' ' } else { ch }
}

/// Display characters of a single-line value with `preedit` inserted at
/// `cursor` (tag `1` for preedit, `0` for committed characters).
fn single_line_display_chars(value: &str, cursor: usize, preedit: &str) -> Vec<LayoutChar> {
    let mut out = Vec::new();
    let cursor = cursor.min(value.chars().count());
    let mut inserted = false;
    for (index, ch) in value.chars().enumerate() {
        if index == cursor {
            for p in preedit.chars() {
                out.push(LayoutChar {
                    ch: clean_line_char(p),
                    tag: 1,
                });
            }
            inserted = true;
        }
        out.push(LayoutChar {
            ch: clean_line_char(ch),
            tag: 0,
        });
    }
    if !inserted {
        for p in preedit.chars() {
            out.push(LayoutChar {
                ch: clean_line_char(p),
                tag: 1,
            });
        }
    }
    out
}

/// One visual row of a text area.
struct AreaRow {
    /// First character index of the row in the whole value.
    doc_start: usize,
    /// Character index one past the row in the whole value (no `\n`).
    doc_end: usize,
    /// Base direction of the logical line (first strong character).
    base: BidiDirection,
    /// Committed-text layout of the row (display chars = committed chars).
    layout: LineLayout,
}

/// Visual row layout of one text area value.
struct AreaLayout {
    rows: Vec<AreaRow>,
    line_height: f32,
    px: f32,
}

impl AreaLayout {
    /// Visual row containing `cursor`.
    ///
    /// A caret at a boundary between two soft-wrapped rows belongs to the
    /// later row; a caret at the end of a logical line stays on its last row.
    fn cursor_row(&self, cursor: usize) -> usize {
        let mut index = 0usize;
        for (row_index, row) in self.rows.iter().enumerate() {
            if row.doc_start <= cursor {
                index = row_index;
            } else {
                break;
            }
        }
        index
    }
}

/// Greedily splits the logical-order atoms of one logical line into visual
/// row character ranges `(start, end)` covering every character exactly once.
///
/// Rows break before the atom that would overflow the width, preferring a
/// break right after the last space that fits; a single atom wider than the
/// whole width keeps its own row. `max_width` that is non-finite or not
/// greater than zero means no wrapping.
fn wrap_editor_atoms(
    atoms: &[crate::unicode::font::TextAtom],
    max_width: f32,
) -> Vec<(usize, usize)> {
    let count = atoms.len();
    if count == 0 {
        return vec![(0, 0)];
    }
    let limit = if max_width.is_finite() && max_width > 0.0 {
        max_width
    } else {
        f32::INFINITY
    };
    let mut rows = Vec::new();
    let mut start = 0usize;
    while start < count {
        let mut end = start;
        let mut width = 0.0f32;
        while end < count {
            let advance = atoms[end].width;
            if end > start && width + advance > limit + 1e-4 {
                break;
            }
            width += advance;
            end += 1;
        }
        if end < count
            && let Some(position) = (start..end).rev().find(|&index| atoms[index].ch == ' ')
        {
            let cut = position + 1;
            if cut > start {
                rows.push((start, cut));
                start = cut;
                continue;
            }
        }
        rows.push((start, end));
        start = end;
    }
    rows
}

/// Builds the visual row layout of a multi-line value for `px` and max row
/// width `max_width`.
///
/// The value is split into logical lines at `\n`; each logical line is shaped
/// with the simplified bidi and font-fallback engine, soft-wrapped to
/// `max_width` without modifying the logical text, and every visual row is
/// laid out (committed chars only) for drawing and hit testing.
fn build_area_layout(
    engine: &Engine,
    value: &str,
    px: f32,
    max_width: f32,
) -> Result<AreaLayout, FontError> {
    let px_q = Engine::quantize_px(px)?;
    let (_, _, line_height) = engine.line_box(px_q);
    let chars: Vec<char> = value.chars().collect();
    let mut rows = Vec::new();
    let mut line_start = 0usize;
    loop {
        let line_end = chars[line_start..]
            .iter()
            .position(|&ch| ch == '\n')
            .map_or(chars.len(), |offset| line_start + offset);
        let line_chars = &chars[line_start..line_end];
        let base = bidi::base_direction_chars(line_chars.iter().copied());
        let styled: Vec<(char, TextStyle)> = line_chars
            .iter()
            .map(|&ch| (ch, TextStyle::default()))
            .collect();
        let mut plainer = |_: &TextStyle| 1.0f32;
        let atoms = engine.build_paragraph_atoms(&styled, 0.0, Some(px_q), &mut plainer)?;
        for (start, end) in wrap_editor_atoms(&atoms, max_width) {
            let row_text: String = line_chars[start..end].iter().collect();
            let layout_chars: Vec<LayoutChar> = row_text
                .chars()
                .map(|ch| LayoutChar { ch, tag: 0 })
                .collect();
            let layout = engine.layout_styled_line(&layout_chars, px, base)?;
            rows.push(AreaRow {
                doc_start: line_start + start,
                doc_end: line_start + end,
                base,
                layout,
            });
        }
        if line_end >= chars.len() {
            break;
        }
        line_start = line_end + 1;
    }
    Ok(AreaLayout {
        rows,
        line_height,
        px,
    })
}

/// Character index in the whole value nearest to `pos` inside a text area.
///
/// The pointer y selects a visual row (clamped to the first/last row when
/// above/below the rows, accounting for `scroll_y`); the pointer x picks the
/// nearest visual character boundary on that row.
fn area_hit_test(layout: &AreaLayout, inner: [f32; 4], scroll_y: f32, pos: [f32; 2]) -> usize {
    let line_height = layout.line_height;
    let content_y = pos[1] - inner[1] + scroll_y;
    let row_index = if line_height > 0.0 && content_y > 0.0 {
        ((content_y / line_height).floor() as usize).min(layout.rows.len().saturating_sub(1))
    } else {
        0
    };
    let Some(row) = layout.rows.get(row_index) else {
        return 0;
    };
    let local = nearest_boundary(&row.layout.boundary_x, pos[0] - inner[0]);
    row.doc_start + local.min(row.layout.char_count)
}

/// Target character index for moving `cursor` one visual row up or down:
/// the nearest boundary on the adjacent row to the caret's current visual x.
/// Returns `None` on the first row for `up` and on the last row for down.
fn area_vertical_target(layout: &AreaLayout, cursor: usize, up: bool) -> Option<usize> {
    let row_index = layout.cursor_row(cursor);
    let row = layout.rows.get(row_index)?;
    let local = cursor
        .saturating_sub(row.doc_start)
        .min(row.layout.char_count);
    let x = row.layout.boundary_x.get(local).copied().unwrap_or(0.0);
    let target_index = if up {
        row_index.checked_sub(1)?
    } else {
        row_index + 1
    };
    let target = layout.rows.get(target_index)?;
    let local_target = nearest_boundary(&target.layout.boundary_x, x);
    Some(target.doc_start + local_target.min(target.layout.char_count))
}

/// Start and end character indices of the logical line containing `cursor`.
fn line_bounds(value: &str, cursor: usize, len: usize) -> (usize, usize) {
    let cursor = cursor.min(len);
    let mut start = 0usize;
    let mut end = len;
    for (index, ch) in value.chars().enumerate() {
        if ch == '\n' {
            if index < cursor {
                start = index + 1;
            } else {
                end = index;
                break;
            }
        }
    }
    (start, end)
}

impl Ui {
    /// Applies IME commits and key events of the current frame to a text
    /// widget's value, maintaining `cursor`, `anchor` (character indices),
    /// `changed`, clipboard writes and the document length.
    ///
    /// Shared by [`Ui::text_input_engine`] (single line, `multiline = false`)
    /// and [`Ui::text_area_engine`] (`multiline = true`). When `editing` is
    /// `false` (read-only) only selection, navigation, copy and select-all
    /// are processed.
    #[allow(clippy::too_many_arguments)]
    fn process_text_events(
        &mut self,
        value: &mut String,
        max_chars: usize,
        multiline: bool,
        editing: bool,
        engine: &Engine,
        px: f32,
        max_width: f32,
        cursor: &mut usize,
        anchor: &mut usize,
        changed: &mut bool,
    ) -> Result<(), FontError> {
        let shift = self.input.shift_down;
        let ctrl = self.input.ctrl_down;
        let mut len = value.chars().count();
        *cursor = (*cursor).min(len);
        *anchor = (*anchor).min(len);

        if editing {
            let commits = self.input.ime_commit.clone();
            for commit in commits {
                insert_text(value, &mut len, cursor, anchor, changed, max_chars, &commit);
            }
        }
        let clipboard = self.input.clipboard.clone();
        let keys = self.input.key_events.clone();
        for event in keys {
            let command = text_command(event, ctrl);
            match command {
                TextCommand::SelectAll => {
                    *anchor = 0;
                    *cursor = len;
                }
                TextCommand::Copy => {
                    let (start, end) = selection_range(*anchor, *cursor, len);
                    if start < end {
                        self.clipboard_writes.push(slice_chars(value, start, end));
                    }
                }
                TextCommand::Cut => {
                    if editing {
                        let (start, end) = selection_range(*anchor, *cursor, len);
                        if start < end {
                            self.clipboard_writes.push(slice_chars(value, start, end));
                            delete_range(value, &mut len, start, end);
                            *cursor = start;
                            *anchor = start;
                            *changed = true;
                        }
                    }
                }
                TextCommand::Paste => {
                    if editing {
                        let pasted = sanitize_paste(&clipboard, multiline);
                        if !pasted.is_empty() {
                            insert_text(
                                value, &mut len, cursor, anchor, changed, max_chars, &pasted,
                            );
                        }
                    }
                }
                TextCommand::Char(character) => {
                    if editing && !character.is_control() {
                        insert_text(
                            value,
                            &mut len,
                            cursor,
                            anchor,
                            changed,
                            max_chars,
                            &character.to_string(),
                        );
                    }
                }
                TextCommand::Enter => {
                    if editing && multiline {
                        insert_text(value, &mut len, cursor, anchor, changed, max_chars, "\n");
                    }
                }
                TextCommand::Backspace => {
                    if editing {
                        let (start, end) = selection_range(*anchor, *cursor, len);
                        if start < end {
                            delete_range(value, &mut len, start, end);
                            *cursor = start;
                            *anchor = start;
                            *changed = true;
                        } else if *cursor > 0 {
                            let target = *cursor - 1;
                            delete_range(value, &mut len, target, *cursor);
                            *cursor = target;
                            *anchor = target;
                            *changed = true;
                        }
                    }
                }
                TextCommand::Delete => {
                    if editing {
                        let (start, end) = selection_range(*anchor, *cursor, len);
                        if start < end {
                            delete_range(value, &mut len, start, end);
                            *cursor = start;
                            *anchor = start;
                            *changed = true;
                        } else if *cursor < len {
                            delete_range(value, &mut len, *cursor, *cursor + 1);
                            *anchor = *cursor;
                            *changed = true;
                        }
                    }
                }
                TextCommand::Left => {
                    let (start, end) = selection_range(*anchor, *cursor, len);
                    if shift {
                        *cursor = cursor.saturating_sub(1);
                    } else if start < end {
                        *cursor = start;
                        *anchor = start;
                    } else {
                        *cursor = cursor.saturating_sub(1);
                        *anchor = *cursor;
                    }
                }
                TextCommand::Right => {
                    let (start, end) = selection_range(*anchor, *cursor, len);
                    if shift {
                        *cursor = (*cursor + 1).min(len);
                    } else if start < end {
                        *cursor = end;
                        *anchor = end;
                    } else {
                        *cursor = (*cursor + 1).min(len);
                        *anchor = *cursor;
                    }
                }
                TextCommand::Home => {
                    let target = if multiline {
                        line_bounds(value, *cursor, len).0
                    } else {
                        0
                    };
                    *cursor = target;
                    if !shift {
                        *anchor = target;
                    }
                }
                TextCommand::End => {
                    let target = if multiline {
                        line_bounds(value, *cursor, len).1
                    } else {
                        len
                    };
                    *cursor = target;
                    if !shift {
                        *anchor = target;
                    }
                }
                TextCommand::Up | TextCommand::Down => {
                    if multiline {
                        let layout = build_area_layout(engine, value, px, max_width)?;
                        let up = matches!(command, TextCommand::Up);
                        if let Some(target) = area_vertical_target(&layout, *cursor, up) {
                            *cursor = target.min(len);
                            if !shift {
                                *anchor = *cursor;
                            }
                        }
                    }
                }
                TextCommand::Ignore => {}
            }
        }
        *cursor = (*cursor).min(len);
        *anchor = (*anchor).min(len);
        Ok(())
    }
}
