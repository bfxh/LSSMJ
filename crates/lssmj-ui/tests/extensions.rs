//! Headless tests for clipping, wrapped/rich text, scroll areas and IME input.

use lssmj_ui::{
    Response, RichText, ScrollArea, Span, TextStyle, Theme, Ui, UiCanvas, UiInput, UiKey,
};

const THEME: Theme = Theme::DARK;
const VIEW: [f32; 4] = [20.0, 20.0, 100.0, 60.0];

fn idle() -> UiInput {
    UiInput::new()
}

fn pointer_at(pos: [f32; 2]) -> UiInput {
    let mut input = UiInput::new();
    input.at(pos);
    input
}

fn pointer_press(pos: [f32; 2]) -> UiInput {
    let mut input = UiInput::new();
    input.press(pos);
    input
}

fn pointer_release(pos: [f32; 2]) -> UiInput {
    let mut input = UiInput::new();
    input.release(pos);
    input
}

fn key_input(key: UiKey) -> UiInput {
    let mut input = UiInput::new();
    input.push_key(key);
    input
}

fn bounds(vertices: &[lssmj_ui::UiVertex]) -> [f32; 4] {
    let min_x = vertices
        .iter()
        .map(|v| v.pos[0])
        .fold(f32::INFINITY, f32::min);
    let min_y = vertices
        .iter()
        .map(|v| v.pos[1])
        .fold(f32::INFINITY, f32::min);
    let max_x = vertices
        .iter()
        .map(|v| v.pos[0])
        .fold(f32::NEG_INFINITY, f32::max);
    let max_y = vertices
        .iter()
        .map(|v| v.pos[1])
        .fold(f32::NEG_INFINITY, f32::max);
    [min_x, min_y, max_x, max_y]
}

// ---------------------------------------------------------------------------
// 1. Clip stack
// ---------------------------------------------------------------------------

#[test]
fn clip_stack_intersects_nests_and_restores() {
    let mut canvas = UiCanvas::new(100, 100);
    assert_eq!(canvas.current_clip(), [0.0, 0.0, 100.0, 100.0]);

    canvas.push_clip([10.0, 10.0, 50.0, 50.0]);
    assert_eq!(canvas.current_clip(), [10.0, 10.0, 50.0, 50.0]);
    canvas.push_clip([40.0, 20.0, 100.0, 100.0]);
    // Nested clips intersect with each other and with the viewport:
    // x 40..60 (20 wide), y 20..100 clipped by 10..60 -> y 20..60 (40 tall).
    assert_eq!(canvas.current_clip(), [40.0, 20.0, 20.0, 40.0]);

    canvas.rect([0.0, 0.0, 200.0, 200.0], [1.0; 4]);
    assert_eq!(canvas.vertices().len(), 6);
    assert_eq!(bounds(canvas.vertices()), [40.0, 20.0, 60.0, 60.0]);

    // A rect partly inside the clip keeps only the intersection.
    canvas.clear();
    canvas.push_clip([10.0, 10.0, 50.0, 50.0]);
    canvas.rect([0.0, 40.0, 30.0, 100.0], [1.0; 4]);
    assert_eq!(bounds(canvas.vertices()), [10.0, 40.0, 30.0, 60.0]);

    // Popping restores the previous clip.
    canvas.clear();
    canvas.push_clip([10.0, 10.0, 50.0, 50.0]);
    canvas.push_clip([40.0, 20.0, 100.0, 100.0]);
    canvas.pop_clip();
    assert_eq!(canvas.current_clip(), [10.0, 10.0, 50.0, 50.0]);
    canvas.pop_clip();
    assert_eq!(canvas.current_clip(), [0.0, 0.0, 100.0, 100.0]);
    // Popping an empty stack is a no-op and never panics.
    canvas.pop_clip();
    canvas.pop_clip();
    assert_eq!(canvas.current_clip(), [0.0, 0.0, 100.0, 100.0]);
    canvas.rect([0.0, 0.0, 10.0, 10.0], [1.0; 4]);
    assert_eq!(bounds(canvas.vertices()), [0.0, 0.0, 10.0, 10.0]);
}

#[test]
fn clip_empty_intersection_and_text_clipping() {
    let mut canvas = UiCanvas::new(100, 100);
    canvas.push_clip([0.0, 0.0, 20.0, 20.0]);
    canvas.push_clip([50.0, 50.0, 20.0, 20.0]);
    let empty = canvas.current_clip();
    assert_eq!((empty[2], empty[3]), (0.0, 0.0));
    canvas.rect([0.0, 0.0, 100.0, 100.0], [1.0; 4]);
    assert!(canvas.is_empty());
    canvas.pop_clip();
    assert_eq!(canvas.current_clip(), [0.0, 0.0, 20.0, 20.0]);

    // Text glyph pixels are clipped to the current clip.
    canvas.push_clip([0.0, 0.0, 20.0, 5.0]);
    canvas.text(0.0, 0.0, 1.0, [1.0; 4], "ABCDEFGH");
    assert!(!canvas.vertices().is_empty());
    for vertex in canvas.vertices() {
        assert!(vertex.pos[0] >= 0.0 && vertex.pos[0] <= 20.0);
        assert!(vertex.pos[1] >= 0.0 && vertex.pos[1] <= 5.0);
    }
    // The full string spans 64 px; clipping removes the tail.
    let clipped_count = canvas.vertices().len();
    canvas.pop_clip();
    canvas.clear();
    canvas.text(0.0, 0.0, 1.0, [1.0; 4], "ABCDEFGH");
    assert!(clipped_count < canvas.vertices().len());

    // Text fully outside the clip emits nothing.
    canvas.clear();
    canvas.push_clip([0.0, 0.0, 10.0, 10.0]);
    canvas.text(50.0, 50.0, 1.0, [1.0; 4], "HELLO");
    assert!(canvas.is_empty());

    // clear() and resize() reset the clip stack.
    canvas.clear();
    assert_eq!(canvas.current_clip(), [0.0, 0.0, 100.0, 100.0]);
    canvas.push_clip([5.0, 5.0, 10.0, 10.0]);
    canvas.resize(80, 70);
    assert_eq!(canvas.current_clip(), [0.0, 0.0, 80.0, 70.0]);
}

#[test]
fn viewport_clip_matches_legacy_drawing_bit_for_bit() {
    let mut plain = UiCanvas::new(120, 80);
    let mut explicit = UiCanvas::new(120, 80);
    explicit.push_clip([0.0, 0.0, 120.0, 80.0]);
    for canvas in [&mut plain, &mut explicit] {
        canvas.rect([-10.0, -5.0, 40.0, 20.0], [1.0, 0.0, 0.0, 1.0]);
        canvas.outline([100.0, 60.0, 30.0, 30.0], [0.0, 1.0, 0.0, 1.0]);
        canvas.text(10.0, 10.0, 1.5, [0.0, 0.0, 1.0, 1.0], "HELLO 123");
        canvas.text_centered(60.0, 30.0, 2.0, [1.0; 4], "WIDE");
        canvas.crosshair(110.0, 70.0, 20.0, 3.0, [1.0; 4]);
        canvas.rect([50.5, 20.25, 33.3, 17.75], [0.2, 0.3, 0.4, 0.5]);
    }
    assert_eq!(plain.vertices(), explicit.vertices());
    // Every vertex is still inside the viewport.
    let [min_x, min_y, max_x, max_y] = bounds(plain.vertices());
    assert!(min_x >= 0.0 && min_y >= 0.0 && max_x <= 120.0 && max_y <= 80.0);
}

// ---------------------------------------------------------------------------
// 2. Wrapped text and rich text
// ---------------------------------------------------------------------------

#[test]
fn text_wrapped_breaks_at_spaces_and_long_words() {
    assert_eq!(UiCanvas::text_wrapped_size("", 80.0, 1.0), [0.0, 0.0]);
    // HELLO (5 cells) does not fit with WORLD on a 5-cell line.
    assert_eq!(
        UiCanvas::text_wrapped_size("HELLO WORLD", 40.0, 1.0),
        [40.0, 16.0]
    );
    // At 11 cells everything fits on one line, including the space.
    assert_eq!(
        UiCanvas::text_wrapped_size("HELLO WORLD", 88.0, 1.0),
        [88.0, 8.0]
    );
    // HI (16) + space (8) + THERE (40) > 40: breaks at the space.
    assert_eq!(
        UiCanvas::text_wrapped_size("HI THERE", 40.0, 1.0),
        [40.0, 16.0]
    );
    // Trailing spaces are dropped and do not widen the line.
    assert_eq!(UiCanvas::text_wrapped_size("AB  ", 80.0, 1.0), [16.0, 8.0]);
    // A word wider than the line breaks per character: ABC / DEF / G.
    assert_eq!(
        UiCanvas::text_wrapped_size("ABCDEFG", 24.0, 1.0),
        [24.0, 24.0]
    );
    // Scale 2: cells are 16 px; AB (32) + space (16) + CD (32) > 64.
    assert_eq!(
        UiCanvas::text_wrapped_size("AB CD", 64.0, 2.0),
        [32.0, 32.0]
    );
    assert_eq!(
        UiCanvas::text_wrapped_size("AB CD", 80.0, 2.0),
        [80.0, 16.0]
    );

    let mut canvas = UiCanvas::new(200, 100);
    let height = canvas.text_wrapped(4.0, 6.0, 40.0, 1.0, [1.0; 4], "HELLO WORLD");
    assert_eq!(height, 16.0);
    assert!(!canvas.is_empty());
    let [min_x, min_y, max_x, max_y] = bounds(canvas.vertices());
    assert!(min_x >= 4.0 && max_x <= 44.0);
    assert!(min_y >= 6.0 && max_y <= 22.0);

    // A long word is drawn on three 8-px lines.
    let mut long = UiCanvas::new(200, 100);
    assert_eq!(
        long.text_wrapped(0.0, 0.0, 24.0, 1.0, [1.0; 4], "ABCDEFG"),
        24.0
    );
    let [min_x, min_y, max_x, max_y] = bounds(long.vertices());
    // Glyph pixels stay inside their 8x8 cells.
    assert!(min_x >= 0.0 && min_y == 0.0);
    assert!(max_x > 16.0 && max_x <= 24.0);
    assert!(max_y > 16.0 && max_y <= 24.0);
}

#[test]
fn text_wrapped_handles_cjk_empty_lines_and_zero_width() {
    // CJK has no spaces: each character is breakable.
    assert_eq!(
        UiCanvas::text_wrapped_size("你好世界", 16.0, 1.0),
        [16.0, 16.0]
    );
    assert_eq!(
        UiCanvas::text_wrapped_size("你好世界", 24.0, 1.0),
        [24.0, 16.0]
    );
    assert_eq!(
        UiCanvas::text_wrapped_size("你好世界", 32.0, 1.0),
        [32.0, 8.0]
    );
    // Hard newlines and empty lines each occupy a full line.
    assert_eq!(
        UiCanvas::text_wrapped_size("A\n\nB", 80.0, 1.0),
        [8.0, 24.0]
    );
    assert_eq!(UiCanvas::text_wrapped_size("A\n", 80.0, 1.0), [8.0, 16.0]);
    assert_eq!(UiCanvas::text_wrapped_size("\n", 80.0, 1.0), [0.0, 16.0]);
    assert_eq!(
        UiCanvas::text_wrapped_size("A\n\nB", 80.0, 2.0),
        [16.0, 48.0]
    );

    // Non-positive width is safe: nothing is drawn and zero size is reported.
    assert_eq!(UiCanvas::text_wrapped_size("HELLO", 0.0, 1.0), [0.0, 0.0]);
    assert_eq!(UiCanvas::text_wrapped_size("HELLO", -5.0, 1.0), [0.0, 0.0]);
    let mut canvas = UiCanvas::new(100, 100);
    assert_eq!(
        canvas.text_wrapped(0.0, 0.0, 0.0, 1.0, [1.0; 4], "HELLO"),
        0.0
    );
    assert_eq!(
        canvas.text_wrapped(0.0, 0.0, -10.0, 1.0, [1.0; 4], "HELLO"),
        0.0
    );
    assert_eq!(canvas.text_wrapped(0.0, 0.0, 30.0, 1.0, [1.0; 4], ""), 0.0);
    assert!(canvas.is_empty());

    // Drawing CJK wraps per character; unsupported glyphs fall back to '?'.
    let mut cjk = UiCanvas::new(100, 100);
    assert_eq!(
        cjk.text_wrapped(0.0, 0.0, 16.0, 1.0, [1.0; 4], "你好世界"),
        16.0
    );
    assert!(!cjk.is_empty());
    let [min_x, min_y, max_x, max_y] = bounds(cjk.vertices());
    assert!(min_x >= 0.0 && min_y >= 0.0);
    assert!(max_x > 8.0 && max_x <= 16.0);
    // Both wrapped lines have glyph pixels: one band above and one below y = 8.
    assert!(max_y > 8.0 && max_y <= 16.0);
    assert!(cjk.vertices().iter().any(|v| v.pos[1] < 8.0));
    assert!(cjk.vertices().iter().any(|v| v.pos[1] >= 8.0));

    // Empty lines still advance the pen when drawing.
    let mut lines = UiCanvas::new(100, 100);
    assert_eq!(
        lines.text_wrapped(0.0, 0.0, 80.0, 1.0, [1.0; 4], "A\n\nB"),
        24.0
    );
    let [_, min_y, _, max_y] = bounds(lines.vertices());
    assert!(min_y == 0.0 && max_y > 16.0 && max_y <= 24.0);
}

#[test]
fn rich_text_styles_and_constructors() {
    let default = TextStyle::default();
    assert_eq!(default.color, [1.0; 4]);
    assert_eq!(default.scale, 1.0);
    assert!(!default.underline);
    assert!(!default.strikethrough);
    assert_eq!(default.background, None);

    let rich = RichText::new();
    assert!(rich.is_empty());
    assert_eq!(rich.spans(), &[]);

    let red = [1.0, 0.0, 0.0, 1.0];
    let blue = [0.0, 0.0, 1.0, 1.0];
    let styled = TextStyle {
        color: blue,
        scale: 2.0,
        underline: true,
        strikethrough: true,
        background: Some([0.0, 1.0, 0.0, 1.0]),
    };
    let rich = RichText::new().plain("A", red, 1.0).span("B", styled);
    assert!(!rich.is_empty());
    assert_eq!(rich.spans().len(), 2);
    assert_eq!(
        rich.spans()[0],
        Span::new(
            "A",
            TextStyle {
                color: red,
                scale: 1.0,
                ..TextStyle::default()
            }
        )
    );
    assert_eq!(rich.spans()[1], Span::new("B", styled));
    // Empty spans only: still empty.
    assert!(
        RichText::new()
            .span("", styled)
            .plain("", red, 1.0)
            .is_empty()
    );
}

#[test]
fn rich_text_lays_out_mixed_color_and_scale() {
    let red = [1.0, 0.0, 0.0, 1.0];
    let blue = [0.0, 0.0, 1.0, 1.0];
    let rich = RichText::new().plain("AB", red, 1.0).span(
        "CD",
        TextStyle {
            color: blue,
            scale: 2.0,
            ..TextStyle::default()
        },
    );
    let mut canvas = UiCanvas::new(200, 100);
    // 8 + 8 + 16 + 16 = 48 wide, tallest cell 16 high, both top-aligned.
    let size = canvas.rich_text(10.0, 20.0, 0.0, false, &rich);
    assert_eq!(size, [48.0, 16.0]);

    let red_vertices: Vec<_> = canvas
        .vertices()
        .iter()
        .filter(|v| v.color == red)
        .copied()
        .collect();
    let blue_vertices: Vec<_> = canvas
        .vertices()
        .iter()
        .filter(|v| v.color == blue)
        .copied()
        .collect();
    assert!(!red_vertices.is_empty() && !blue_vertices.is_empty());
    let [r_min_x, r_min_y, r_max_x, r_max_y] = bounds(&red_vertices);
    let [b_min_x, b_min_y, b_max_x, b_max_y] = bounds(&blue_vertices);
    // Red text occupies the first 16 px (glyph columns stay inside 10..26).
    assert!(r_min_x >= 10.0 && r_max_x <= 26.0);
    assert!(r_min_y >= 20.0 && r_max_y <= 28.0);
    // Blue scale-2 text starts after it and is twice as tall.
    assert!(b_min_x >= 26.0 && b_max_x <= 58.0);
    assert!(b_min_y >= 20.0 && b_max_y > 28.0 && b_max_y <= 36.0);
}

#[test]
fn rich_text_draws_background_before_text_and_decorations_after() {
    let yellow = [1.0, 1.0, 0.0, 1.0];
    let green = [0.0, 1.0, 0.0, 1.0];
    let style = TextStyle {
        color: yellow,
        scale: 1.0,
        underline: true,
        strikethrough: false,
        background: Some(green),
    };
    let rich = RichText::new().span("A", style);
    let mut canvas = UiCanvas::new(50, 50);
    let size = canvas.rich_text(4.0, 6.0, 0.0, false, &rich);
    assert_eq!(size, [8.0, 8.0]);

    let vertices = canvas.vertices();
    assert!(vertices.len() > 12);
    // Background quad first: full 8x8 glyph cell, drawn before any text.
    for vertex in &vertices[..6] {
        assert_eq!(vertex.color, green);
    }
    assert_eq!(bounds(&vertices[..6]), [4.0, 6.0, 12.0, 14.0]);
    // Glyphs follow in the text color.
    let glyphs = &vertices[6..vertices.len() - 6];
    assert!(!glyphs.is_empty());
    assert!(glyphs.iter().all(|v| v.color == yellow));
    // Underline quad last: bottom row of the cell, full cell width.
    let underline = &vertices[vertices.len() - 6..];
    assert!(underline.iter().all(|v| v.color == yellow));
    assert_eq!(bounds(underline), [4.0, 13.0, 12.0, 14.0]);

    // Strikethrough quad last: through the vertical middle (6 + 4 - 0.5 .. +1).
    let strike_style = TextStyle {
        strikethrough: true,
        underline: false,
        ..style
    };
    let mut strike = UiCanvas::new(50, 50);
    let rich_strike = RichText::new().span("A", strike_style);
    assert_eq!(
        strike.rich_text(4.0, 6.0, 0.0, false, &rich_strike),
        [8.0, 8.0]
    );
    let vertices = strike.vertices();
    assert_eq!(bounds(&vertices[..6]), [4.0, 6.0, 12.0, 14.0]);
    assert_eq!(
        bounds(&vertices[vertices.len() - 6..]),
        [4.0, 9.5, 12.0, 10.5]
    );

    // Scale 2 doubles cells and decoration thickness.
    let big_style = TextStyle {
        scale: 2.0,
        underline: true,
        background: None,
        ..TextStyle::default()
    };
    let mut big = UiCanvas::new(60, 60);
    let rich_big = RichText::new().span("A", big_style);
    assert_eq!(big.rich_text(0.0, 0.0, 0.0, false, &rich_big), [16.0, 16.0]);
    let vertices = big.vertices();
    assert_eq!(
        bounds(&vertices[vertices.len() - 6..]),
        [0.0, 14.0, 16.0, 16.0]
    );
}

#[test]
fn rich_text_wraps_breaks_cjk_and_handles_empty_input() {
    // Mixed scale word "AABB" = 16+16+8+8 = 48 > 40: breaks per character
    // into "AAB" (40 wide, 16 tall) and "B" (8 wide, 8 tall) -> 24 tall.
    let mixed = RichText::new()
        .plain("AA", [1.0; 4], 2.0)
        .plain("BB", [0.5; 4], 1.0);
    let mut canvas = UiCanvas::new(200, 100);
    let size = canvas.rich_text(0.0, 0.0, 40.0, true, &mixed);
    assert_eq!(size, [40.0, 24.0]);
    let [min_x, min_y, max_x, max_y] = bounds(canvas.vertices());
    assert!(min_x >= 0.0 && max_x <= 40.0 && min_y >= 0.0 && max_y <= 24.0);
    // The first "B" (scale 1) still fits on line 1 ("AAB" = 40 px); the second
    // "B" wraps to line 2, which starts at y = 16 and is only 8 px tall.
    let small: Vec<_> = canvas
        .vertices()
        .iter()
        .filter(|v| v.color == [0.5; 4])
        .copied()
        .collect();
    assert!(!small.is_empty());
    assert!(small.iter().any(|v| v.pos[1] < 16.0));
    assert!(small.iter().any(|v| v.pos[1] >= 16.0 && v.pos[1] < 24.0));
    // Without wrap the same text is one line: 48 wide, 16 tall.
    let mut nowrap = UiCanvas::new(200, 100);
    assert_eq!(
        nowrap.rich_text(0.0, 0.0, 40.0, false, &mixed),
        [48.0, 16.0]
    );

    // Preferred break at spaces.
    let sentence = RichText::new().plain("HELLO WORLD", [1.0; 4], 1.0);
    let mut wrapped = UiCanvas::new(200, 100);
    assert_eq!(
        wrapped.rich_text(2.0, 3.0, 40.0, true, &sentence),
        [40.0, 16.0]
    );
    let [min_x, min_y, max_x, max_y] = bounds(wrapped.vertices());
    assert!(min_x >= 2.0 && max_x <= 42.0 && min_y >= 3.0 && max_y <= 19.0);
    let mut wide = UiCanvas::new(200, 100);
    assert_eq!(
        wide.rich_text(2.0, 3.0, 40.0, false, &sentence),
        [88.0, 8.0]
    );

    // CJK breaks per character: 你好 / 世界 at a 16 px line width.
    let cjk = RichText::new().plain("你好世界", [1.0; 4], 1.0);
    let mut cjk_canvas = UiCanvas::new(100, 100);
    assert_eq!(
        cjk_canvas.rich_text(0.0, 0.0, 16.0, true, &cjk),
        [16.0, 16.0]
    );

    // Newline and an empty line; the empty line takes the previous scale.
    let lines = RichText::new().plain("A\n\nB", [1.0; 4], 2.0);
    let mut line_canvas = UiCanvas::new(100, 100);
    assert_eq!(
        line_canvas.rich_text(0.0, 0.0, 100.0, true, &lines),
        [16.0, 48.0]
    );
    // Trailing spaces are dropped.
    let spaced = RichText::new().plain("AB   ", [1.0; 4], 1.0);
    let mut space_canvas = UiCanvas::new(100, 100);
    assert_eq!(
        space_canvas.rich_text(0.0, 0.0, 100.0, false, &spaced),
        [16.0, 8.0]
    );

    // Empty rich text, or wrap with non-positive width: nothing drawn.
    let mut empty_canvas = UiCanvas::new(50, 50);
    assert_eq!(
        empty_canvas.rich_text(0.0, 0.0, 50.0, true, &RichText::new()),
        [0.0, 0.0]
    );
    assert_eq!(
        empty_canvas.rich_text(0.0, 0.0, 0.0, true, &sentence),
        [0.0, 0.0]
    );
    assert_eq!(
        empty_canvas.rich_text(0.0, 0.0, -3.0, true, &sentence),
        [0.0, 0.0]
    );
    assert!(empty_canvas.is_empty());
    // With wrap disabled a non-positive max_width is ignored.
    assert_eq!(
        empty_canvas.rich_text(0.0, 0.0, 0.0, false, &sentence),
        [88.0, 8.0]
    );
}

#[test]
fn rich_text_respects_the_current_clip() {
    let rich = RichText::new().plain("HELLO", [1.0; 4], 1.0);
    let mut clipped = UiCanvas::new(100, 100);
    clipped.push_clip([0.0, 0.0, 20.0, 10.0]);
    // Layout size is unaffected by clipping; drawn vertices are clipped.
    assert_eq!(
        clipped.rich_text(0.0, 0.0, 100.0, false, &rich),
        [40.0, 8.0]
    );
    assert!(!clipped.vertices().is_empty());
    for vertex in clipped.vertices() {
        assert!(vertex.pos[0] >= 0.0 && vertex.pos[0] <= 20.0);
        assert!(vertex.pos[1] >= 0.0 && vertex.pos[1] <= 10.0);
    }
}

#[test]
fn ui_rich_text_draws_inside_rect_and_clips() {
    let rect = [10.0, 10.0, 40.0, 16.0];
    let rich = RichText::new().plain("HELLO WORLD", [1.0; 4], 1.0);
    let mut ui = Ui::new(200, 100, THEME);

    ui.begin(200, 100, idle(), THEME);
    let response = ui.rich_text(rect, &rich, true);
    assert!(!response.hovered && !response.clicked && response.enabled);
    assert!(!ui.canvas().is_empty());
    for vertex in ui.vertices() {
        assert!(vertex.pos[0] >= 10.0 && vertex.pos[0] <= 50.0);
        assert!(vertex.pos[1] >= 10.0 && vertex.pos[1] <= 26.0);
    }
    // Wrapped text fills both 8-px lines of the 16-px rect.
    let [_, min_y, _, max_y] = bounds(ui.vertices());
    assert!(min_y >= 10.0 && max_y > 18.0 && max_y <= 26.0);

    // Unwrapped text wider than the rect is clipped to the rect.
    ui.begin(200, 100, pointer_at([20.0, 20.0]), THEME);
    let response = ui.rich_text(rect, &rich, false);
    assert!(response.hovered);
    assert!(!ui.vertices().is_empty());
    for vertex in ui.vertices() {
        assert!(vertex.pos[0] >= 10.0 && vertex.pos[0] <= 50.0);
        assert!(vertex.pos[1] >= 10.0 && vertex.pos[1] <= 26.0);
    }
}

// ---------------------------------------------------------------------------
// 3. IME input fields
// ---------------------------------------------------------------------------

#[test]
fn input_ime_fields_helpers_and_clear() {
    let mut input = UiInput::new();
    assert!(input.ime_preedit.is_empty());
    assert!(input.ime_commit.is_empty());
    assert_eq!(input, UiInput::default());

    input.push_preedit("ni");
    input.push_preedit("nihao");
    // push_preedit replaces the snapshot.
    assert_eq!(input.ime_preedit, "nihao");
    input.push_ime_commit("你");
    input.push_ime_commit("好");
    assert_eq!(input.ime_commit, vec!["你".to_string(), "好".to_string()]);

    let mut same = UiInput::new();
    same.push_preedit("nihao");
    same.push_ime_commit("你");
    same.push_ime_commit("好");
    assert_eq!(input, same);
    assert_ne!(input, UiInput::new());

    input.press([5.0, 6.0]);
    input.scroll(1.5);
    input.push_char('a');
    input.clear();
    assert_eq!(input.pointer_pos, [5.0, 6.0]);
    assert!(input.pointer_down);
    assert!(!input.pointer_pressed && !input.pointer_released);
    assert_eq!(input.wheel, 0.0);
    assert!(input.key_events.is_empty());
    assert!(input.ime_preedit.is_empty());
    assert!(input.ime_commit.is_empty());
    assert!(!input.focus_lost);
}

// ---------------------------------------------------------------------------
// 4. IME text input
// ---------------------------------------------------------------------------

const FIELD: [f32; 4] = [20.0, 20.0, 140.0, 24.0];

fn focus_text_input(ui: &mut Ui, id: &str, rect: [f32; 4], value: &mut String, max_chars: usize) {
    ui.begin(240, 120, idle(), THEME);
    ui.text_input(id, rect, value, max_chars);
    let center = [rect[0] + 4.0, rect[1] + rect[3] * 0.5];
    ui.begin(240, 120, pointer_press(center), THEME);
    ui.text_input(id, rect, value, max_chars);
    ui.begin(240, 120, pointer_release(center), THEME);
    let released = ui.text_input(id, rect, value, max_chars);
    assert!(released.focused && released.clicked);
}

#[test]
fn text_input_appends_ime_commits_in_order() {
    let mut ui = Ui::new(240, 120, THEME);
    let mut text = String::new();
    focus_text_input(&mut ui, "field", FIELD, &mut text, 0);
    assert!(ui.has_text_focus());
    assert!(ui.text_input_focused("field"));
    assert!(!ui.text_input_focused("other"));

    let mut input = UiInput::new();
    input.push_ime_commit("ni");
    input.push_ime_commit("hao");
    ui.begin(240, 120, input, THEME);
    let response = ui.text_input("field", FIELD, &mut text, 0);
    assert!(response.changed && response.focused);
    assert_eq!(text, "nihao");
    assert!(ui.has_text_focus() && ui.text_input_focused("field"));

    // Nothing new next frame: no change, value kept.
    ui.begin(240, 120, idle(), THEME);
    assert!(!ui.text_input("field", FIELD, &mut text, 0).changed);
    assert_eq!(text, "nihao");

    // Multiple commits in one frame keep their order and mix ASCII and Unicode.
    let mut input = UiInput::new();
    input.push_ime_commit("你");
    input.push_ime_commit("a好");
    ui.begin(240, 120, input, THEME);
    assert!(ui.text_input("field", FIELD, &mut text, 0).changed);
    assert_eq!(text, "nihao你a好");
    assert_eq!(text.chars().count(), 8);

    // Key characters and IME commits in the same frame: commits first.
    let mut input = UiInput::new();
    input.push_ime_commit("文");
    input.push_char('!');
    ui.begin(240, 120, input, THEME);
    assert!(ui.text_input("field", FIELD, &mut text, 0).changed);
    assert_eq!(text, "nihao你a好文!");
}

#[test]
fn text_input_ime_commit_respects_max_chars_and_keeps_unicode() {
    let mut ui = Ui::new(240, 120, THEME);
    let mut text = String::new();
    focus_text_input(&mut ui, "field", FIELD, &mut text, 3);

    // A single commit longer than the limit is truncated on a char boundary.
    let mut input = UiInput::new();
    input.push_ime_commit("a中文字");
    ui.begin(240, 120, input, THEME);
    assert!(ui.text_input("field", FIELD, &mut text, 3).changed);
    assert_eq!(text, "a中文");
    assert_eq!(text.chars().count(), 3);

    // Further commits are dropped once the limit is reached.
    let mut input = UiInput::new();
    input.push_ime_commit("x");
    input.push_ime_commit("yz");
    ui.begin(240, 120, input, THEME);
    assert!(!ui.text_input("field", FIELD, &mut text, 3).changed);
    assert_eq!(text, "a中文");

    // Backspace removes one full Unicode scalar value.
    ui.begin(240, 120, key_input(UiKey::Backspace), THEME);
    assert!(ui.text_input("field", FIELD, &mut text, 3).changed);
    assert_eq!(text, "a中");

    // Two commits in one frame stop exactly at the limit.
    let mut input = UiInput::new();
    input.push_ime_commit("文");
    input.push_ime_commit("x字");
    ui.begin(240, 120, input, THEME);
    assert!(ui.text_input("field", FIELD, &mut text, 3).changed);
    assert_eq!(text, "a中文");

    // Unicode committed text renders (falling back to '?' glyphs) without panic.
    assert!(!ui.vertices().is_empty());
}

#[test]
fn text_input_ime_preedit_is_display_only() {
    let mut ui = Ui::new(240, 120, THEME);
    let mut text = String::from("AB");
    focus_text_input(&mut ui, "field", FIELD, &mut text, 0);

    // Baseline without preedit: caret after "AB" at inner.x (26) + 2*8 = 42.
    ui.begin(240, 120, idle(), THEME);
    let response = ui.text_input("field", FIELD, &mut text, 0);
    assert!(response.focused && !response.changed);
    let baseline = ui.vertices().to_vec();
    let accent = THEME.accent;
    assert!(
        baseline
            .iter()
            .any(|v| v.color == accent && v.pos == [42.0, 28.0])
    );

    // Preedit "你" is shown after the text in accent color with an underline,
    // is never written into the value, and moves the caret behind it.
    let mut input = UiInput::new();
    input.push_preedit("你");
    ui.begin(240, 120, input, THEME);
    let response = ui.text_input("field", FIELD, &mut text, 0);
    assert!(response.focused && !response.changed);
    assert_eq!(text, "AB");
    let with_preedit = ui.vertices().to_vec();
    assert_ne!(with_preedit, baseline);
    // Caret moved from x=42 to x=50 (26 + 3 chars * 8).
    assert!(
        with_preedit
            .iter()
            .any(|v| v.color == accent && v.pos == [50.0, 28.0])
    );
    assert!(
        !with_preedit
            .iter()
            .any(|v| v.color == accent && v.pos == [42.0, 28.0])
    );
    // Underline of the 8-px preedit cell: [42, 35] with 1 px thickness.
    assert!(
        with_preedit
            .iter()
            .any(|v| v.color == accent && v.pos == [42.0, 35.0])
    );
    // Preedit glyph pixels are drawn in accent above the underline.
    let glyph_pixels = with_preedit
        .iter()
        .filter(|v| v.color == accent && v.pos[0] >= 42.0 && v.pos[0] < 50.0 && v.pos[1] < 35.0)
        .count();
    assert!(glyph_pixels > 0);

    // Mixed ASCII + Unicode preedit stays display-only as well.
    let mut input = UiInput::new();
    input.push_preedit("ni好");
    ui.begin(240, 120, input, THEME);
    let response = ui.text_input("field", FIELD, &mut text, 0);
    assert!(!response.changed);
    assert_eq!(text, "AB");
    // Caret after AB + 3 preedit chars: 26 + 5*8 = 66.
    assert!(
        ui.vertices()
            .iter()
            .any(|v| v.color == accent && v.pos == [66.0, 28.0])
    );

    // Unfocused: the preedit snapshot is not drawn or applied.
    ui.clear_focus();
    let mut input = UiInput::new();
    input.push_preedit("你");
    input.push_ime_commit("X");
    ui.begin(240, 120, input, THEME);
    let response = ui.text_input("field", FIELD, &mut text, 0);
    assert!(!response.focused && !response.changed);
    assert_eq!(text, "AB");
    assert!(!ui.has_text_focus());
}

#[test]
fn text_input_backspace_with_preedit_focus_lost_and_clear() {
    let mut ui = Ui::new(240, 120, THEME);
    let mut text = String::from("AB");
    focus_text_input(&mut ui, "field", FIELD, &mut text, 0);

    // Backspace still deletes the last committed character while a preedit is shown.
    let mut input = UiInput::new();
    input.push_preedit("你");
    input.push_key(UiKey::Backspace);
    ui.begin(240, 120, input, THEME);
    let backspace = ui.text_input("field", FIELD, &mut text, 0);
    assert!(backspace.changed && backspace.focused);
    assert_eq!(text, "A");

    // focus_lost drops focus and ignores the frame's IME events.
    let mut lost = UiInput::new();
    lost.focus_lost = true;
    lost.push_ime_commit("x");
    lost.push_preedit("hao");
    ui.begin(240, 120, lost, THEME);
    let lost_response = ui.text_input("field", FIELD, &mut text, 0);
    assert!(!lost_response.focused && !lost_response.changed);
    assert_eq!(text, "A");
    assert!(!ui.has_text_focus() && !ui.text_input_focused("field"));

    // Refocus, then clear() drops the one-frame IME events so nothing is
    // re-appended on the next frame.
    focus_text_input(&mut ui, "field", FIELD, &mut text, 0);
    let mut input = UiInput::new();
    input.push_ime_commit("你");
    input.push_preedit("ni");
    ui.begin(240, 120, input.clone(), THEME);
    assert!(ui.text_input("field", FIELD, &mut text, 0).changed);
    assert_eq!(text, "A你");
    input.clear();
    ui.begin(240, 120, input, THEME);
    let after_clear = ui.text_input("field", FIELD, &mut text, 0);
    assert!(!after_clear.changed && after_clear.focused);
    assert_eq!(text, "A你");
    // With the cleared preedit the only accent geometry left is the caret
    // after the two committed glyphs: [42, 28] with width 1.5 and height 8.
    let accent = THEME.accent;
    let accent_vertices: Vec<_> = ui
        .vertices()
        .iter()
        .filter(|v| v.color == accent)
        .copied()
        .collect();
    assert_eq!(bounds(&accent_vertices), [42.0, 28.0, 43.5, 36.0]);
}

#[test]
fn text_input_focus_helpers_track_focus() {
    let button_rect = [20.0, 60.0, 80.0, 24.0];
    let mut ui = Ui::new(240, 160, THEME);
    let mut text = String::new();

    ui.begin(240, 160, idle(), THEME);
    ui.text_input("field", FIELD, &mut text, 0);
    ui.button("go", button_rect, "GO");
    assert!(!ui.has_focus() && !ui.has_text_focus());

    // Tab focuses the text input first (registration order). Both widgets are
    // drawn every frame so the next frame's registry sees both.
    ui.begin(240, 160, key_input(UiKey::Tab), THEME);
    let field = ui.text_input("field", FIELD, &mut text, 0);
    let go = ui.button("go", button_rect, "GO");
    assert!(field.focused && !go.focused);
    assert!(ui.has_focus() && ui.has_text_focus());
    assert!(ui.text_input_focused("field") && !ui.text_input_focused("go"));
    assert!(!ui.vertices().is_empty());

    // Tab again moves focus to the button: no text focus any more.
    ui.begin(240, 160, key_input(UiKey::Tab), THEME);
    let field = ui.text_input("field", FIELD, &mut text, 0);
    let go = ui.button("go", button_rect, "GO");
    assert!(!field.focused && go.focused);
    assert!(ui.has_focus() && !ui.has_text_focus());
    assert!(!ui.text_input_focused("field") && !ui.text_input_focused("go"));

    // BackTab returns focus to the text input; clear_focus drops it at once.
    ui.begin(240, 160, key_input(UiKey::BackTab), THEME);
    let field = ui.text_input("field", FIELD, &mut text, 0);
    ui.button("go", button_rect, "GO");
    assert!(field.focused);
    assert!(ui.has_text_focus());
    ui.clear_focus();
    assert!(!ui.has_text_focus() && !ui.has_focus());

    // A fresh frame without focus reports no text focus.
    ui.begin(240, 160, idle(), THEME);
    assert!(!ui.text_input("field", FIELD, &mut text, 0).focused);
    assert!(!ui.has_text_focus());
    assert!(!ui.text_input_focused("field"));
}

// ---------------------------------------------------------------------------
// 5. Ui clip stack and scroll areas
// ---------------------------------------------------------------------------

#[test]
fn ui_clip_stack_clips_hit_testing_and_drawing() {
    let mut ui = Ui::new(200, 120, THEME);

    // Nested push / pop / empty pop on the context.
    ui.begin(200, 120, idle(), THEME);
    assert_eq!(ui.current_clip(), [0.0, 0.0, 200.0, 120.0]);
    ui.push_clip([10.0, 10.0, 50.0, 50.0]);
    ui.push_clip([40.0, 20.0, 100.0, 100.0]);
    assert_eq!(ui.current_clip(), [40.0, 20.0, 20.0, 40.0]);
    ui.pop_clip();
    ui.pop_clip();
    ui.pop_clip();
    assert_eq!(ui.current_clip(), [0.0, 0.0, 200.0, 120.0]);

    let widget = [20.0, 20.0, 100.0, 30.0];
    let clip = [20.0, 20.0, 40.0, 30.0];
    let draw_clipped = |ui: &mut Ui, input: UiInput| -> Response {
        ui.begin(200, 120, input, THEME);
        ui.push_clip(clip);
        let response = ui.button("clipped", widget, "CLIP");
        ui.pop_clip();
        response
    };

    draw_clipped(&mut ui, idle());
    // Pointer inside the widget rect but outside the active clip: no hover, no press.
    let response = draw_clipped(&mut ui, pointer_at([90.0, 30.0]));
    assert!(!response.hovered);
    let response = draw_clipped(&mut ui, pointer_press([90.0, 30.0]));
    assert!(!response.hovered && !response.pressed && !response.focused);
    assert!(!ui.has_focus());
    // Pointer inside both the widget and the clip: hover, press, release click.
    let response = draw_clipped(&mut ui, pointer_at([30.0, 30.0]));
    assert!(response.hovered);
    let response = draw_clipped(&mut ui, pointer_press([30.0, 30.0]));
    assert!(response.hovered && response.pressed && response.focused);
    let response = draw_clipped(&mut ui, pointer_release([30.0, 30.0]));
    assert!(response.clicked);
    // Drawing (button, focus ring) stays inside the pushed clip.
    for vertex in ui.vertices() {
        assert!(vertex.pos[0] >= 20.0 && vertex.pos[0] <= 60.0);
        assert!(vertex.pos[1] >= 20.0 && vertex.pos[1] <= 50.0);
    }
}

fn draw_scroll(
    ui: &mut Ui,
    input: UiInput,
    content_height: f32,
) -> (ScrollArea, Response, Response) {
    ui.begin(240, 180, input, THEME);
    let area = ui.begin_scroll("list", VIEW, content_height);
    let top = ui.button("top", area.rect(0.0, 20.0), "TOP");
    let bottom = ui.button("bottom", area.rect(120.0, 20.0), "BOT");
    ui.end_scroll();
    (area, top, bottom)
}

fn wheel_frame(ui: &mut Ui, pointer: [f32; 2], wheel: f32, content_height: f32) -> ScrollArea {
    let mut input = UiInput::new();
    input.at(pointer);
    input.scroll(wheel);
    ui.begin(240, 180, input, THEME);
    let area = ui.begin_scroll("list", VIEW, content_height);
    ui.end_scroll();
    area
}

#[test]
fn scroll_wheel_scrolls_clamps_and_persists() {
    let mut ui = Ui::new(240, 180, THEME);
    // Offset starts at 0; max = 160 - 60 = 100.
    let area = wheel_frame(&mut ui, [30.0, 30.0], 0.0, 160.0);
    assert_eq!(
        area.id,
        wheel_frame(&mut Ui::new(240, 180, THEME), [30.0, 30.0], 0.0, 160.0).id
    );
    assert_eq!((area.offset, area.max_offset), (0.0, 100.0));
    assert_eq!(area.rect, [20.0, 20.0, 100.0, 60.0]);
    assert_eq!(area.content_rect, [20.0, 20.0, 94.0, 160.0]);
    assert_eq!(area.rect(40.0, 20.0), [20.0, 60.0, 94.0, 20.0]);

    // wheel -2 (down): offset += 2 * 24.
    let area = wheel_frame(&mut ui, [30.0, 30.0], -2.0, 160.0);
    assert_eq!(area.offset, 48.0);
    assert_eq!(area.content_rect, [20.0, -28.0, 94.0, 160.0]);
    assert_eq!(area.rect(40.0, 20.0), [20.0, 12.0, 94.0, 20.0]);

    // wheel +1 (up): offset -= 24.
    let area = wheel_frame(&mut ui, [30.0, 30.0], 1.0, 160.0);
    assert_eq!(area.offset, 24.0);
    // Clamp at the top.
    let area = wheel_frame(&mut ui, [30.0, 30.0], 10.0, 160.0);
    assert_eq!(area.offset, 0.0);
    // Clamp at the bottom (0 + 10 * 24 = 240 -> 100).
    let area = wheel_frame(&mut ui, [30.0, 30.0], -10.0, 160.0);
    assert_eq!(area.offset, 100.0);
    assert_eq!(area.rect(0.0, 20.0)[1], -80.0);
    // wheel +1 moves back up by 24.
    let area = wheel_frame(&mut ui, [30.0, 30.0], 1.0, 160.0);
    assert_eq!(area.offset, 76.0);

    // Offsets persist across frames that do not open the area (their wheel is
    // not applied); a stray end_scroll on an empty stack only pops the clip.
    let mut input = UiInput::new();
    input.at([30.0, 30.0]);
    input.scroll(-5.0);
    ui.begin(240, 180, input, THEME);
    ui.end_scroll();
    let area = wheel_frame(&mut ui, [30.0, 30.0], 0.0, 160.0);
    assert_eq!(area.offset, 76.0);

    // Pointer outside the viewport: the wheel is ignored.
    let area = wheel_frame(&mut ui, [200.0, 150.0], -3.0, 160.0);
    assert_eq!(area.offset, 76.0);

    // Content shrinking clamps the stored offset; fitting content has no
    // scrollbar strip and full viewport width.
    let area = wheel_frame(&mut ui, [30.0, 30.0], 0.0, 80.0);
    assert_eq!((area.offset, area.max_offset), (20.0, 20.0));
    let area = wheel_frame(&mut ui, [30.0, 30.0], 0.0, 50.0);
    assert_eq!((area.offset, area.max_offset), (0.0, 0.0));
    assert_eq!(area.content_rect, [20.0, 20.0, 100.0, 50.0]);
    assert_eq!(area.rect(10.0, 5.0), [20.0, 30.0, 100.0, 5.0]);
    // Wheel does nothing when there is nothing to scroll.
    let area = wheel_frame(&mut ui, [30.0, 30.0], -5.0, 50.0);
    assert_eq!(area.offset, 0.0);
}

#[test]
fn scroll_draws_scrollbar_only_when_content_overflows() {
    let mut ui = Ui::new(240, 180, THEME);
    ui.begin(240, 180, idle(), THEME);
    ui.begin_scroll("list", VIEW, 160.0);
    let before = ui.vertices().len();
    ui.end_scroll();
    // Track quad + thumb quad are appended after the clip is popped.
    assert_eq!(ui.vertices().len() - before, 12);
    let track = &ui.vertices()[before..before + 6];
    let thumb = &ui.vertices()[before + 6..];
    assert!(track.iter().all(|v| v.color == THEME.panel));
    assert!(thumb.iter().all(|v| v.color == THEME.text_dim));
    // Track: right 6 px strip of the viewport [20, 20, 100, 60].
    assert_eq!(bounds(track), [114.0, 20.0, 120.0, 80.0]);
    // Thumb: 60 * 60 / 160 = 22.5 px tall, at the top for offset 0.
    assert_eq!(bounds(thumb), [114.0, 20.0, 120.0, 42.5]);

    // After scrolling to the bottom the thumb slides to the bottom of the track.
    let mut input = UiInput::new();
    input.at([30.0, 30.0]);
    input.scroll(-10.0);
    ui.begin(240, 180, input, THEME);
    ui.begin_scroll("list", VIEW, 160.0);
    let before = ui.vertices().len();
    ui.end_scroll();
    let thumb = &ui.vertices()[before + 6..];
    assert_eq!(bounds(thumb), [114.0, 57.5, 120.0, 80.0]);

    // Mid offset moves the thumb partway along the 37.5 px travel:
    // wheel +2 from the bottom (100) gives 100 - 48 = 52.
    let mut input = UiInput::new();
    input.at([30.0, 30.0]);
    input.scroll(2.0);
    ui.begin(240, 180, input, THEME);
    let area = ui.begin_scroll("list", VIEW, 160.0);
    assert_eq!(area.offset, 52.0);
    let before = ui.vertices().len();
    ui.end_scroll();
    let thumb = &ui.vertices()[before + 6..];
    let [_, thumb_top, _, thumb_bottom] = bounds(thumb);
    assert_eq!(thumb_bottom - thumb_top, 22.5);
    assert!(thumb_top > 20.0 && thumb_top < 57.5);

    // Content that fits: end_scroll adds nothing.
    ui.begin(240, 180, idle(), THEME);
    ui.begin_scroll("short", VIEW, 40.0);
    let before = ui.vertices().len();
    ui.end_scroll();
    assert_eq!(ui.vertices().len(), before);
}

#[test]
fn scroll_clips_widgets_and_blocks_hover_and_click_outside_viewport() {
    // Drawing inside the scroll area is clipped to the viewport.
    let mut paint = Ui::new(240, 180, THEME);
    paint.begin(240, 180, idle(), THEME);
    let area = paint.begin_scroll("paint", VIEW, 160.0);
    paint.button("top", area.rect(0.0, 20.0), "TOP");
    paint.button("bottom", area.rect(100.0, 20.0), "BOT");
    assert!(!paint.vertices().is_empty());
    for vertex in paint.vertices() {
        assert!(vertex.pos[0] >= 20.0 && vertex.pos[0] <= 120.0);
        assert!(vertex.pos[1] >= 20.0 && vertex.pos[1] <= 80.0);
    }
    // The completely clipped "bottom" button emitted no vertices at offset 0:
    // the pre-end_scroll vertex count equals drawing only the top button.
    let before_end = paint.vertices().len();
    paint.end_scroll();
    // end_scroll appended the scrollbar (track + thumb = 12 vertices).
    assert_eq!(paint.vertices().len() - before_end, 12);
    let mut only_top = Ui::new(240, 180, THEME);
    only_top.begin(240, 180, idle(), THEME);
    let area = only_top.begin_scroll("paint", VIEW, 160.0);
    only_top.button("top", area.rect(0.0, 20.0), "TOP");
    let top_only_len = only_top.vertices().len();
    only_top.end_scroll();
    assert_eq!(before_end, top_only_len);

    // Hit testing: "top" is on screen (20..40), "bottom" is clipped out (120..140).
    let mut ui = Ui::new(240, 180, THEME);
    draw_scroll(&mut ui, idle(), 160.0);

    // Pointer over the clipped "bottom" rect (20, 140, 94, 20): neither hovered
    // nor pressable because it lies outside the viewport clip.
    let (_, top, bottom) = draw_scroll(&mut ui, pointer_at([30.0, 150.0]), 160.0);
    assert!(!top.hovered && !bottom.hovered);
    let (_, _, bottom) = draw_scroll(&mut ui, pointer_press([30.0, 150.0]), 160.0);
    assert!(!bottom.hovered && !bottom.pressed && !bottom.focused);
    assert!(!ui.has_focus());
    let (_, _, bottom) = draw_scroll(&mut ui, pointer_release([30.0, 150.0]), 160.0);
    assert!(!bottom.clicked);

    // Pointer over the visible "top" button: hover, press, click all work.
    let (_, top, bottom) = draw_scroll(&mut ui, pointer_at([30.0, 30.0]), 160.0);
    assert!(top.hovered && !bottom.hovered);
    let (_, top, _) = draw_scroll(&mut ui, pointer_press([30.0, 30.0]), 160.0);
    assert!(top.pressed && top.focused);
    let (_, top, _) = draw_scroll(&mut ui, pointer_release([30.0, 30.0]), 160.0);
    assert!(top.clicked);

    // Scroll to the bottom (wheel over the viewport): "bottom" (content y 120)
    // moves to 40..60 and becomes hoverable, "top" moves to -80..-60 (clipped).
    let mut input = UiInput::new();
    input.at([60.0, 30.0]);
    input.scroll(-10.0);
    let (area, _, _) = draw_scroll(&mut ui, input, 160.0);
    assert_eq!(area.offset, 100.0);
    let (_, top, bottom) = draw_scroll(&mut ui, pointer_at([30.0, 50.0]), 160.0);
    assert!(!top.hovered && bottom.hovered);
    let (_, _, bottom) = draw_scroll(&mut ui, pointer_press([30.0, 50.0]), 160.0);
    assert!(bottom.pressed && bottom.focused);
    let (_, _, bottom) = draw_scroll(&mut ui, pointer_release([30.0, 50.0]), 160.0);
    assert!(bottom.clicked);
    // At offset 100, y = 25 lies above the visible "bottom" (40..60) and below
    // the clipped "top" (-80..-60): nothing hovers there.
    let (_, top, bottom) = draw_scroll(&mut ui, pointer_at([30.0, 25.0]), 160.0);
    assert!(!top.hovered && !bottom.hovered);
}

#[test]
fn scroll_keeps_keyboard_focus_when_focused_widget_scrolls_out() {
    let mut ui = Ui::new(240, 180, THEME);
    draw_scroll(&mut ui, idle(), 160.0);

    // Tab focuses "top".
    let (_, top, _) = draw_scroll(&mut ui, key_input(UiKey::Tab), 160.0);
    assert!(top.focused && top.just_focused);

    // Scroll to the bottom: "top" moves out of the viewport to y = -80..-60.
    let mut input = UiInput::new();
    input.at([60.0, 30.0]);
    input.scroll(-10.0);
    let (area, top, _) = draw_scroll(&mut ui, input, 160.0);
    assert_eq!(area.offset, 100.0);
    assert_eq!(area.rect(0.0, 20.0)[1], -80.0);
    assert!(top.focused);

    // Next frame: still focused, all vertices stay inside the viewport, and
    // Enter still activates the offscreen widget.
    let (_, top, _) = draw_scroll(&mut ui, idle(), 160.0);
    assert!(top.focused && !top.hovered);
    for vertex in ui.vertices() {
        assert!(vertex.pos[0] >= 20.0 && vertex.pos[0] <= 120.0);
        assert!(vertex.pos[1] >= 20.0 && vertex.pos[1] <= 80.0);
    }
    let (_, top, _) = draw_scroll(&mut ui, key_input(UiKey::Enter), 160.0);
    assert!(top.focused && top.clicked);

    // Tab still visits clipped widgets: from "top" it moves to the offscreen "bottom".
    let mut input = UiInput::new();
    input.at([60.0, 30.0]);
    input.scroll(-10.0);
    draw_scroll(&mut ui, input, 160.0);
    let (_, top, bottom) = draw_scroll(&mut ui, key_input(UiKey::Tab), 160.0);
    assert!(!top.focused && bottom.focused);
    assert!(!bottom.hovered);
}

#[test]
fn scroll_wheel_ownership_is_first_consumer_in_draw_order() {
    // Case A: begin_scroll before the slider -> the scroll area consumes the wheel.
    let mut ui = Ui::new(240, 180, THEME);
    let mut value = 50.0_f32;
    let draw_a = |ui: &mut Ui, input: UiInput, value: &mut f32| -> (ScrollArea, Response) {
        ui.begin(240, 180, input, THEME);
        let area = ui.begin_scroll("list", VIEW, 160.0);
        let response = ui.slider("vol", area.rect(10.0, 20.0), value, 0.0, 100.0, "");
        ui.end_scroll();
        (area, response)
    };
    draw_a(&mut ui, idle(), &mut value);
    let mut wheel = UiInput::new();
    wheel.at([50.0, 40.0]);
    wheel.scroll(-1.0);
    let (area, response) = draw_a(&mut ui, wheel, &mut value);
    assert!(response.hovered);
    assert!(!response.changed);
    assert_eq!(value, 50.0);
    assert_eq!(area.offset, 24.0);

    // Wheel over the viewport away from the slider scrolls; slider unchanged.
    let mut away = UiInput::new();
    away.at([100.0, 70.0]);
    away.scroll(-1.0);
    let (area, response) = draw_a(&mut ui, away, &mut value);
    assert!(!response.hovered && !response.changed);
    assert_eq!(value, 50.0);
    assert_eq!(area.offset, 48.0);

    // Case B: slider drawn before begin_scroll -> the slider consumes the wheel
    // and the scroll area opened afterwards does not also scroll.
    let mut ui = Ui::new(240, 180, THEME);
    let mut value = 50.0_f32;
    let draw_b = |ui: &mut Ui, input: UiInput, value: &mut f32| -> (ScrollArea, Response) {
        ui.begin(240, 180, input, THEME);
        let response = ui.slider("vol", [20.0, 30.0, 94.0, 20.0], value, 0.0, 100.0, "");
        let area = ui.begin_scroll("list", VIEW, 160.0);
        ui.end_scroll();
        (area, response)
    };
    draw_b(&mut ui, idle(), &mut value);
    let mut wheel = UiInput::new();
    wheel.at([50.0, 40.0]);
    wheel.scroll(-1.0);
    let (area, response) = draw_b(&mut ui, wheel, &mut value);
    assert!(response.hovered && response.changed);
    assert_eq!(value, 49.0);
    assert_eq!(area.offset, 0.0);

    // A wheel event outside any scroll viewport still reaches a hovered slider.
    let mut wheel = UiInput::new();
    wheel.at([50.0, 40.0]);
    wheel.scroll(-1.0);
    let (area, response) = draw_b(&mut ui, wheel, &mut value);
    assert!(response.changed);
    assert_eq!(value, 48.0);
    assert_eq!(area.offset, 0.0);
}

#[test]
fn scroll_sequential_areas_are_independent() {
    let left = [10.0, 10.0, 80.0, 50.0];
    let right = [120.0, 10.0, 80.0, 50.0];
    let mut ui = Ui::new(240, 120, THEME);

    let mut input = UiInput::new();
    input.at([30.0, 30.0]);
    input.scroll(-1.0);
    ui.begin(240, 120, input, THEME);
    let a = ui.begin_scroll("left", left, 150.0);
    ui.end_scroll();
    let b = ui.begin_scroll("right", right, 150.0);
    ui.end_scroll();
    assert_eq!((a.offset, a.max_offset), (24.0, 100.0));
    assert_eq!((b.offset, b.max_offset), (0.0, 100.0));

    // Next frame the wheel is over the right area only.
    let mut input = UiInput::new();
    input.at([150.0, 30.0]);
    input.scroll(-2.0);
    ui.begin(240, 120, input, THEME);
    let a = ui.begin_scroll("left", left, 150.0);
    ui.end_scroll();
    let b = ui.begin_scroll("right", right, 150.0);
    ui.end_scroll();
    assert_eq!(a.offset, 24.0);
    assert_eq!(b.offset, 48.0);
}
