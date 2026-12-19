//! Headless tests for [`Ui::text_input_with_font`]: Unicode caret editing,
//! IME commit/preedit, glyph-layer rendering and clipping, horizontal
//! scrolling, focus/disabled behavior and determinism.
//!
//! Tests that need a real font load a system CJK font (none is bundled with the
//! crate) and return early with an explicit message when no candidate file is
//! available, so the suite still passes on machines without those fonts.

use lssmj_ui::{FontError, FontFace, GlyphVertex, Response, Theme, Ui, UiInput, UiKey, UiVertex};

/// System fonts tried in order; the first one that parses is used.
const FONT_CANDIDATES: &[&str] = &[
    "C:/Windows/Fonts/simhei.ttf",
    "C:/Windows/Fonts/NotoSansSC-VF.ttf",
    "C:/Windows/Fonts/msyh.ttc",
    "/usr/share/fonts/opentype/noto/NotoSansCJK-Regular.ttc",
    "/usr/share/fonts/truetype/wqy/wqy-zenhei.ttc",
    "/System/Library/Fonts/PingFang.ttc",
];

fn test_font_bytes() -> Option<Vec<u8>> {
    for path in FONT_CANDIDATES {
        if let Ok(bytes) = std::fs::read(path)
            && FontFace::from_bytes(bytes.clone(), 0).is_ok()
        {
            return Some(bytes);
        }
    }
    None
}

fn test_font() -> Option<FontFace> {
    let Some(bytes) = test_font_bytes() else {
        eprintln!("skipping font text input test: no usable system CJK font found");
        return None;
    };
    FontFace::from_bytes(bytes, 0).ok()
}

const WIDTH: u32 = 240;
const HEIGHT: u32 = 120;
const THEME: Theme = Theme::DARK;
/// Default field: inner rect is `[26, 26, 128, 12]`, text clip is
/// `[26, 20, 128, 24]` (inner x range, full field height).
const FIELD: [f32; 4] = [20.0, 20.0, 140.0, 24.0];
/// Narrow field for scrolling: inner width is 78, text clip `[26, 20, 78, 24]`.
const NARROW: [f32; 4] = [20.0, 20.0, 90.0, 24.0];
const PX: f32 = 16.0;
/// `FIELD.x + THEME.padding`.
const INNER_X: f32 = 26.0;
/// `FIELD.width - 2 * THEME.padding`.
const INNER_W: f32 = 128.0;
/// `1.25 * PX`.
const LINE_HEIGHT: f32 = 20.0;
/// `(PX * 0.08).max(1.0)`.
const CARET_W: f32 = 1.28;
/// `FIELD.y + (FIELD.height - LINE_HEIGHT) * 0.5`.
const TEXT_Y: f32 = 22.0;

fn approx(a: f32, b: f32, tolerance: f32) -> bool {
    (a - b).abs() <= tolerance
}

fn idle() -> UiInput {
    UiInput::new()
}

fn press(pos: [f32; 2]) -> UiInput {
    let mut input = UiInput::new();
    input.press(pos);
    input
}

fn release(pos: [f32; 2]) -> UiInput {
    let mut input = UiInput::new();
    input.release(pos);
    input
}

fn key(key: UiKey) -> UiInput {
    let mut input = UiInput::new();
    input.push_key(key);
    input
}

fn chars(text: &str) -> UiInput {
    let mut input = UiInput::new();
    for ch in text.chars() {
        input.push_char(ch);
    }
    input
}

/// Bounding boxes `[min_x, min_y, max_x, max_y]` of every flat quad, paired
/// with the quad color.
fn flat_quads(vertices: &[UiVertex]) -> Vec<([f32; 4], [f32; 4])> {
    assert_eq!(vertices.len() % 6, 0, "flat vertices come in quads");
    vertices
        .as_chunks::<6>()
        .0
        .iter()
        .map(|quad| {
            let mut b = [
                f32::INFINITY,
                f32::INFINITY,
                f32::NEG_INFINITY,
                f32::NEG_INFINITY,
            ];
            for vertex in quad {
                b[0] = b[0].min(vertex.pos[0]);
                b[1] = b[1].min(vertex.pos[1]);
                b[2] = b[2].max(vertex.pos[0]);
                b[3] = b[3].max(vertex.pos[1]);
            }
            (b, quad[0].color)
        })
        .collect()
}

/// Bounding boxes of the accent-colored flat quads (caret and preedit
/// underline are the only accent flat geometry of the font text input).
fn accent_quads(ui: &Ui) -> Vec<[f32; 4]> {
    flat_quads(ui.vertices())
        .into_iter()
        .filter(|(_, color)| *color == THEME.accent)
        .map(|(bounds, _)| bounds)
        .collect()
}

/// The single accent flat quad of a focused field without preedit: the caret.
fn caret_rect(ui: &Ui) -> [f32; 4] {
    let accent = accent_quads(ui);
    assert_eq!(
        accent.len(),
        1,
        "without preedit only the caret is accent-colored: {accent:?}"
    );
    accent[0]
}

/// Splits the two accent flat quads (tall caret, thin underline) and returns
/// `(caret, underline)`.
fn caret_and_underline(ui: &Ui) -> ([f32; 4], [f32; 4]) {
    let accent = accent_quads(ui);
    let caret: Vec<[f32; 4]> = accent
        .iter()
        .copied()
        .filter(|b| b[3] - b[1] > 10.0)
        .collect();
    let underline: Vec<[f32; 4]> = accent
        .iter()
        .copied()
        .filter(|b| b[3] - b[1] <= 10.0)
        .collect();
    assert_eq!(accent.len(), 2, "caret + underline expected: {accent:?}");
    assert_eq!(caret.len(), 1, "{accent:?}");
    assert_eq!(underline.len(), 1, "{accent:?}");
    (caret[0], underline[0])
}

/// Bounding boxes `[min_x, min_y, max_x, max_y]` of the glyph quads.
fn glyph_bounds(vertices: &[GlyphVertex]) -> Vec<[f32; 4]> {
    assert_eq!(vertices.len() % 6, 0, "glyph vertices come in quads");
    vertices
        .as_chunks::<6>()
        .0
        .iter()
        .map(|quad| {
            let mut b = [
                f32::INFINITY,
                f32::INFINITY,
                f32::NEG_INFINITY,
                f32::NEG_INFINITY,
            ];
            for vertex in quad {
                b[0] = b[0].min(vertex.pos[0]);
                b[1] = b[1].min(vertex.pos[1]);
                b[2] = b[2].max(vertex.pos[0]);
                b[3] = b[3].max(vertex.pos[1]);
            }
            b
        })
        .collect()
}

/// Every glyph quad lies inside `clip` `[x, y, width, height]`.
fn assert_clipped_to(ui: &Ui, clip: [f32; 4]) {
    let eps = 1e-3;
    for q in glyph_bounds(ui.canvas().glyph_vertices()) {
        assert!(
            q[0] >= clip[0] - eps
                && q[1] >= clip[1] - eps
                && q[2] <= clip[0] + clip[2] + eps
                && q[3] <= clip[1] + clip[3] + eps,
            "glyph quad {q:?} escapes clip {clip:?}"
        );
    }
}

fn text_width(font: &mut FontFace, text: &str) -> f32 {
    font.shape_line(text, PX).unwrap().width
}

fn prefix(text: &str, count: usize) -> String {
    text.chars().take(count).collect()
}

fn draw_frame(
    ui: &mut Ui,
    font: &mut FontFace,
    rect: [f32; 4],
    input: UiInput,
    text: &mut String,
    max_chars: usize,
) -> Response {
    ui.begin(WIDTH, HEIGHT, input, THEME);
    ui.text_input_with_font("field", rect, text, max_chars, font, PX)
        .expect("font text input draws")
}

fn frame(
    ui: &mut Ui,
    font: &mut FontFace,
    input: UiInput,
    text: &mut String,
    max_chars: usize,
) -> Response {
    draw_frame(ui, font, FIELD, input, text, max_chars)
}

/// Registers the field on one frame and focuses it with `Tab` on the next,
/// which leaves the caret at its persisted position (the end for a new field).
fn focus_with_tab(
    ui: &mut Ui,
    font: &mut FontFace,
    rect: [f32; 4],
    value: &mut String,
    max_chars: usize,
) {
    ui.begin(WIDTH, HEIGHT, idle(), THEME);
    ui.text_input_with_font("field", rect, value, max_chars, font, PX)
        .unwrap();
    ui.begin(WIDTH, HEIGHT, key(UiKey::Tab), THEME);
    let response = ui
        .text_input_with_font("field", rect, value, max_chars, font, PX)
        .unwrap();
    assert!(response.focused && response.just_focused);
}

/// Presses and releases inside `pos`, expecting a click on the focused field.
fn click(
    ui: &mut Ui,
    font: &mut FontFace,
    rect: [f32; 4],
    pos: [f32; 2],
    text: &mut String,
    max_chars: usize,
) -> Response {
    ui.begin(WIDTH, HEIGHT, press(pos), THEME);
    let pressed = ui
        .text_input_with_font("field", rect, text, max_chars, font, PX)
        .unwrap();
    assert!(pressed.focused && pressed.pressed);
    ui.begin(WIDTH, HEIGHT, release(pos), THEME);
    let released = ui
        .text_input_with_font("field", rect, text, max_chars, font, PX)
        .unwrap();
    assert!(released.clicked && released.focused);
    released
}

#[test]
fn types_mixed_unicode_and_ascii_and_edits_at_caret() {
    let Some(mut font) = test_font() else {
        return;
    };
    let mut ui = Ui::new(WIDTH, HEIGHT, THEME);
    let mut text = String::new();
    focus_with_tab(&mut ui, &mut font, FIELD, &mut text, 0);
    assert!(ui.has_text_focus() && ui.text_input_focused("field"));
    assert_eq!(text, "");

    // Mixed ASCII + Chinese characters from UiKey::Char in a single frame.
    let response = frame(&mut ui, &mut font, chars("a中b"), &mut text, 0);
    assert!(response.changed && response.focused && response.enabled);
    assert_eq!(text, "a中b");
    assert_clipped_to(&ui, [INNER_X, FIELD[1], INNER_W, FIELD[3]]);
    assert!(ui.canvas().has_glyphs());
    assert!(ui.canvas().atlas_page().is_some());
    // Pure glyph-layer drawing: flat layer holds only fill, border, caret and
    // focus ring (10 quads), no 8x8 bitmap glyph rectangles.
    assert_eq!(ui.vertices().len(), 60);

    // Caret after the shaped advance of the committed text.
    let caret = caret_rect(&ui);
    let expected_x = INNER_X + text_width(&mut font, "a中b");
    assert!(approx(caret[0], expected_x, 1e-3), "{caret:?}");
    assert!(approx(caret[1], TEXT_Y, 1e-3), "{caret:?}");
    assert!(approx(caret[2] - caret[0], CARET_W, 1e-3), "{caret:?}");
    assert!(approx(caret[3] - caret[1], LINE_HEIGHT, 1e-3), "{caret:?}");

    // Left twice: caret between 'a' and '中' (char index 1).
    frame(&mut ui, &mut font, key(UiKey::Left), &mut text, 0);
    frame(&mut ui, &mut font, key(UiKey::Left), &mut text, 0);
    let caret = caret_rect(&ui);
    assert!(
        approx(caret[0], INNER_X + text_width(&mut font, "a"), 1e-3),
        "{caret:?}"
    );

    // Insert 'X' in the middle: "aX中b".
    let response = frame(&mut ui, &mut font, chars("X"), &mut text, 0);
    assert!(response.changed);
    assert_eq!(text, "aX中b");
    let caret = caret_rect(&ui);
    assert!(
        approx(caret[0], INNER_X + text_width(&mut font, "aX"), 1e-3),
        "{caret:?}"
    );

    // Home jumps to the start and clamps Left; insert Chinese at the start.
    let response = frame(&mut ui, &mut font, key(UiKey::Home), &mut text, 0);
    assert!(!response.changed);
    assert!(approx(caret_rect(&ui)[0], INNER_X, 1e-3));
    let response = frame(&mut ui, &mut font, key(UiKey::Left), &mut text, 0);
    assert!(!response.changed);
    assert!(approx(caret_rect(&ui)[0], INNER_X, 1e-3));
    let response = frame(&mut ui, &mut font, chars("你"), &mut text, 0);
    assert!(response.changed);
    assert_eq!(text, "你aX中b");
    let caret = caret_rect(&ui);
    assert!(
        approx(caret[0], INNER_X + text_width(&mut font, "你"), 1e-3),
        "{caret:?}"
    );

    // End jumps to the end and clamps Right.
    frame(&mut ui, &mut font, key(UiKey::End), &mut text, 0);
    let end_caret = caret_rect(&ui);
    let end_x = INNER_X + text_width(&mut font, "你aX中b");
    assert!(approx(end_caret[0], end_x, 1e-3), "{end_caret:?}");
    let response = frame(&mut ui, &mut font, key(UiKey::Right), &mut text, 0);
    assert!(!response.changed);
    assert!(approx(caret_rect(&ui)[0], end_x, 1e-3));

    // Backspace removes the character before the caret ('b').
    let response = frame(&mut ui, &mut font, key(UiKey::Backspace), &mut text, 0);
    assert!(response.changed);
    assert_eq!(text, "你aX中");

    // Left then Delete removes the character after the caret ('中').
    frame(&mut ui, &mut font, key(UiKey::Left), &mut text, 0);
    let response = frame(&mut ui, &mut font, key(UiKey::Delete), &mut text, 0);
    assert!(response.changed);
    assert_eq!(text, "你aX");

    // Delete at the end and Backspace at the start are no-ops.
    frame(&mut ui, &mut font, key(UiKey::End), &mut text, 0);
    let response = frame(&mut ui, &mut font, key(UiKey::Delete), &mut text, 0);
    assert!(!response.changed);
    assert_eq!(text, "你aX");
    frame(&mut ui, &mut font, key(UiKey::Home), &mut text, 0);
    let response = frame(&mut ui, &mut font, key(UiKey::Backspace), &mut text, 0);
    assert!(!response.changed);
    assert_eq!(text, "你aX");

    // Non-ASCII printable characters are accepted; control characters are not.
    let response = frame(&mut ui, &mut font, chars("é\t\n"), &mut text, 0);
    assert!(response.changed);
    assert_eq!(text, "é你aX");
}

#[test]
fn max_chars_counts_unicode_scalars() {
    let Some(mut font) = test_font() else {
        return;
    };
    let mut ui = Ui::new(WIDTH, HEIGHT, THEME);
    let mut text = String::new();
    focus_with_tab(&mut ui, &mut font, FIELD, &mut text, 4);

    assert!(frame(&mut ui, &mut font, chars("a你b"), &mut text, 4).changed);
    assert!(frame(&mut ui, &mut font, chars("文"), &mut text, 4).changed);
    assert_eq!(text, "a你b文");

    // Full: keys, IME commits and middle inserts are all rejected.
    assert!(!frame(&mut ui, &mut font, chars("x"), &mut text, 4).changed);
    let mut commit = idle();
    commit.push_ime_commit("好");
    assert!(!frame(&mut ui, &mut font, commit, &mut text, 4).changed);
    frame(&mut ui, &mut font, key(UiKey::Home), &mut text, 0);
    assert!(!frame(&mut ui, &mut font, chars("x"), &mut text, 4).changed);
    assert_eq!(text, "a你b文");

    // Delete in the middle frees one scalar; a longer commit is truncated at a
    // char boundary and the caret ends after the inserted character.
    frame(&mut ui, &mut font, key(UiKey::Right), &mut text, 4);
    assert!(frame(&mut ui, &mut font, key(UiKey::Delete), &mut text, 4).changed);
    assert_eq!(text, "ab文");
    let mut commit = idle();
    commit.push_ime_commit("甲乙丙");
    assert!(frame(&mut ui, &mut font, commit, &mut text, 4).changed);
    assert_eq!(text, "a甲b文");
    assert_eq!(text.chars().count(), 4);
    let caret = caret_rect(&ui);
    assert!(
        approx(caret[0], INNER_X + text_width(&mut font, "a甲"), 1e-3),
        "{caret:?}"
    );

    // Several commits in one frame stop exactly at the limit.
    frame(&mut ui, &mut font, key(UiKey::Home), &mut text, 4);
    assert!(frame(&mut ui, &mut font, key(UiKey::Delete), &mut text, 4).changed);
    assert_eq!(text, "甲b文");
    let mut commit = idle();
    commit.push_ime_commit("子丑");
    commit.push_ime_commit("寅");
    assert!(frame(&mut ui, &mut font, commit, &mut text, 4).changed);
    assert_eq!(text, "子甲b文");
    assert_eq!(text.chars().count(), 4);
}

#[test]
fn ime_commit_inserts_at_caret_and_preedit_is_display_only() {
    let Some(mut font) = test_font() else {
        return;
    };
    let mut ui = Ui::new(WIDTH, HEIGHT, THEME);
    let mut text = String::from("AB");
    focus_with_tab(&mut ui, &mut font, FIELD, &mut text, 0);

    // A new field starts with the caret at the end; Left puts it between A and B.
    let caret = caret_rect(&ui);
    assert!(
        approx(caret[0], INNER_X + text_width(&mut font, "AB"), 1e-3),
        "{caret:?}"
    );
    frame(&mut ui, &mut font, key(UiKey::Left), &mut text, 0);

    // Two IME commits in one frame are inserted at the caret, in order.
    let mut input = idle();
    input.push_ime_commit("中");
    input.push_ime_commit("文a");
    let response = frame(&mut ui, &mut font, input, &mut text, 0);
    assert!(response.changed && response.focused);
    assert_eq!(text, "A中文aB");
    let caret = caret_rect(&ui);
    assert!(
        approx(caret[0], INNER_X + text_width(&mut font, "A中文a"), 1e-3),
        "caret after the inserted characters: {caret:?}"
    );
    assert_clipped_to(&ui, [INNER_X, FIELD[1], INNER_W, FIELD[3]]);

    // Preedit snapshot at the caret: display-only.
    let before_glyphs = ui.canvas().glyph_vertices().to_vec();
    let before_caret = caret;
    let before_w = text_width(&mut font, "A中文a");
    let mut input = idle();
    input.push_preedit("你好");
    let response = frame(&mut ui, &mut font, input, &mut text, 0);
    assert!(response.focused && !response.changed);
    assert_eq!(text, "A中文aB", "preedit must not change the value");

    // The glyph layer changed and now carries accent-colored preedit glyphs.
    let after_glyphs = ui.canvas().glyph_vertices().to_vec();
    assert_ne!(after_glyphs, before_glyphs);
    assert!(after_glyphs.iter().any(|v| v.color == THEME.accent));
    assert!(after_glyphs.iter().any(|v| v.color == THEME.text));
    assert_clipped_to(&ui, [INNER_X, FIELD[1], INNER_W, FIELD[3]]);

    // Accent flat geometry: preedit underline at the caret position plus the
    // caret after the preedit.
    let preedit_w = text_width(&mut font, "你好");
    let (caret, underline) = caret_and_underline(&ui);
    assert!(
        approx(caret[0], INNER_X + before_w + preedit_w, 1e-3),
        "caret after preedit: {caret:?}"
    );
    assert!(
        approx(caret[0] - before_caret[0], preedit_w, 1e-3),
        "preedit shifts the caret by its width"
    );
    assert!(
        approx(underline[0], INNER_X + before_w, 1e-3),
        "{underline:?}"
    );
    assert!(
        approx(underline[2] - underline[0], preedit_w, 1e-3),
        "{underline:?}"
    );
    assert!(
        approx(underline[3] - underline[1], CARET_W, 1e-3),
        "{underline:?}"
    );
    assert!(
        approx(underline[3], TEXT_Y + LINE_HEIGHT, 1e-3),
        "{underline:?}"
    );

    // Committing while the preedit was shown inserts at the caret and clears it.
    let mut input = idle();
    input.push_ime_commit("好");
    let response = frame(&mut ui, &mut font, input, &mut text, 0);
    assert!(response.changed);
    assert_eq!(text, "A中文a好B");
    let caret = caret_rect(&ui);
    assert!(
        approx(caret[0], INNER_X + text_width(&mut font, "A中文a好"), 1e-3),
        "{caret:?}"
    );
    assert!(
        ui.canvas()
            .glyph_vertices()
            .iter()
            .all(|v| v.color != THEME.accent),
        "no preedit glyphs remain after the commit"
    );

    // Backspace edits the committed value even while a new preedit is shown;
    // the preedit stays display-only at the caret.
    let mut input = idle();
    input.push_preedit("吗");
    input.push_key(UiKey::Backspace);
    let response = frame(&mut ui, &mut font, input, &mut text, 0);
    assert!(response.changed && response.focused);
    assert_eq!(text, "A中文aB");
    let (caret, _) = caret_and_underline(&ui);
    let expected = INNER_X + text_width(&mut font, "A中文a") + text_width(&mut font, "吗");
    assert!(approx(caret[0], expected, 1e-3), "{caret:?}");
}

#[test]
fn click_places_caret_at_nearest_boundary() {
    let Some(mut font) = test_font() else {
        return;
    };
    let mut ui = Ui::new(WIDTH, HEIGHT, THEME);
    let mut text = String::from("ab中cd");
    // First frame registers the widget; the first click both focuses and
    // positions the caret.
    ui.begin(WIDTH, HEIGHT, idle(), THEME);
    ui.text_input_with_font("field", FIELD, &mut text, 0, &mut font, PX)
        .unwrap();

    let boundaries: Vec<f32> = (0..=text.chars().count())
        .map(|i| text_width(&mut font, &prefix(&text, i)))
        .collect();
    let y = FIELD[1] + FIELD[3] * 0.5;
    let click_x = |x: f32| [INNER_X + x, y];

    // Press inside the left padding clamps to boundary 0 and focuses via click.
    let response = click(&mut ui, &mut font, FIELD, [FIELD[0] + 1.0, y], &mut text, 0);
    assert!(response.focused && response.clicked && !response.changed);
    assert!(ui.has_text_focus() && ui.text_input_focused("field"));
    let caret = caret_rect(&ui);
    assert!(approx(caret[0], INNER_X, 1e-3), "{caret:?}");

    // Just right of boundary 1 -> cursor 1.
    let target = boundaries[1] + 0.25 * (boundaries[2] - boundaries[1]);
    click(&mut ui, &mut font, FIELD, click_x(target), &mut text, 0);
    let caret = caret_rect(&ui);
    assert!(approx(caret[0], INNER_X + boundaries[1], 1e-3), "{caret:?}");

    // Closer to boundary 2 -> cursor 2.
    let target = boundaries[1] + 0.75 * (boundaries[2] - boundaries[1]);
    click(&mut ui, &mut font, FIELD, click_x(target), &mut text, 0);
    let caret = caret_rect(&ui);
    assert!(approx(caret[0], INNER_X + boundaries[2], 1e-3), "{caret:?}");

    // Typing inserts at the clicked position: "abX中cd".
    let response = frame(&mut ui, &mut font, chars("X"), &mut text, 0);
    assert!(response.changed);
    assert_eq!(text, "abX中cd");
    let caret = caret_rect(&ui);
    assert!(
        approx(caret[0], INNER_X + text_width(&mut font, "abX"), 1e-3),
        "{caret:?}"
    );

    // Clicking in the empty space right of the text maps to the end.
    click(
        &mut ui,
        &mut font,
        FIELD,
        click_x(INNER_W - 4.0),
        &mut text,
        0,
    );
    let caret = caret_rect(&ui);
    assert!(
        approx(caret[0], INNER_X + text_width(&mut font, "abX中cd"), 1e-3),
        "{caret:?}"
    );
    let response = frame(&mut ui, &mut font, chars("!"), &mut text, 0);
    assert!(response.changed);
    assert_eq!(text, "abX中cd!");
}

#[test]
fn scrolls_horizontally_to_keep_caret_visible_and_clips() {
    let Some(mut font) = test_font() else {
        return;
    };
    let mut ui = Ui::new(WIDTH, HEIGHT, THEME);
    let mut text = String::new();
    focus_with_tab(&mut ui, &mut font, NARROW, &mut text, 0);

    let inner_w = 78.0;
    let clip = [INNER_X, NARROW[1], inner_w, NARROW[3]];
    let eight = "一二三四五六七八";
    let response = draw_frame(&mut ui, &mut font, NARROW, chars(eight), &mut text, 0);
    assert!(response.changed);
    assert_eq!(text, eight);

    // The glyph layer is non-empty, clipped to the inner window, and some
    // glyphs are cut at the left edge (or dropped entirely) by the scrolling.
    assert!(ui.canvas().has_glyphs());
    assert_clipped_to(&ui, clip);
    let glyphs = glyph_bounds(ui.canvas().glyph_vertices());
    assert!(!glyphs.is_empty());
    assert!(
        glyphs.iter().any(|q| approx(q[0], clip[0], 1e-3)),
        "a glyph is clipped at the left edge: {glyphs:?}"
    );
    assert!(
        ui.canvas().glyph_vertices().len() < 8 * 6,
        "off-window glyphs are not emitted"
    );

    // The whole caret is visible at the right edge of the inner rect.
    let full = text_width(&mut font, eight);
    let scroll_end = (full + CARET_W - inner_w).max(0.0);
    assert!(scroll_end > 0.0);
    let caret = caret_rect(&ui);
    assert!(
        caret[0] >= clip[0] - 1e-3 && caret[2] <= clip[0] + inner_w + 1e-3,
        "{caret:?}"
    );
    assert!(
        approx(caret[2], clip[0] + inner_w, 1e-2),
        "caret right edge at the inner right edge: {caret:?}"
    );
    assert!(
        approx(caret[0], clip[0] + inner_w - CARET_W, 1e-2),
        "{caret:?}"
    );

    // Home scrolls back to the start; the first glyph sits at the left edge.
    draw_frame(&mut ui, &mut font, NARROW, key(UiKey::Home), &mut text, 0);
    let caret = caret_rect(&ui);
    assert!(approx(caret[0], clip[0], 1e-3), "{caret:?}");
    assert_clipped_to(&ui, clip);
    let glyphs = glyph_bounds(ui.canvas().glyph_vertices());
    assert!(
        glyphs
            .iter()
            .any(|q| q[0] >= clip[0] - 1e-3 && q[0] < clip[0] + 16.0),
        "first glyph visible at the start: {glyphs:?}"
    );

    // End scrolls to show the caret at the right edge of the inner rect.
    draw_frame(&mut ui, &mut font, NARROW, key(UiKey::End), &mut text, 0);
    let caret = caret_rect(&ui);
    assert!(approx(caret[2], clip[0] + inner_w, 1e-2), "{caret:?}");

    // Moving Right near the middle scrolls just enough to keep the caret at the
    // right edge; the offset persists across idle frames.
    draw_frame(&mut ui, &mut font, NARROW, key(UiKey::Home), &mut text, 0);
    for _ in 0..4 {
        draw_frame(&mut ui, &mut font, NARROW, key(UiKey::Right), &mut text, 0);
    }
    let prefix4 = text_width(&mut font, &prefix(&text, 4));
    let prefix5 = text_width(&mut font, &prefix(&text, 5));
    let scroll4 = (prefix4 + CARET_W - inner_w).max(0.0);
    let scroll5 = (prefix5 + CARET_W - inner_w).max(0.0);
    assert!(scroll4 < 1e-3, "cursor 4 still fits without scrolling");
    assert!(scroll5 > 1.0, "cursor 5 needs scrolling");
    let caret4 = caret_rect(&ui);
    assert!(
        approx(caret4[0], clip[0] + prefix4 - scroll4, 1e-2),
        "{caret4:?}"
    );
    draw_frame(&mut ui, &mut font, NARROW, key(UiKey::Right), &mut text, 0);
    let caret5 = caret_rect(&ui);
    assert!(
        approx(caret5[0], clip[0] + prefix5 - scroll5, 1e-2),
        "{caret5:?}"
    );
    assert!(approx(caret5[2], clip[0] + inner_w, 1e-2), "{caret5:?}");
    assert!(caret5[0] >= clip[0] - 1e-3, "{caret5:?}");
    assert_clipped_to(&ui, clip);
    draw_frame(&mut ui, &mut font, NARROW, idle(), &mut text, 0);
    let caret_idle = caret_rect(&ui);
    assert!(approx(caret_idle[0], caret5[0], 1e-3), "{caret_idle:?}");
    assert!(approx(caret_idle[2], caret5[2], 1e-3), "{caret_idle:?}");

    // The caller replaces the value with shorter text: caret and scroll clamp.
    text = String::from("短");
    let response = draw_frame(&mut ui, &mut font, NARROW, idle(), &mut text, 0);
    assert!(!response.changed && response.focused);
    let caret = caret_rect(&ui);
    assert!(
        approx(caret[0], clip[0] + text_width(&mut font, "短"), 1e-3),
        "scroll clamps back for short text: {caret:?}"
    );
    assert!(caret[2] <= clip[0] + inner_w + 1e-3, "{caret:?}");
}

#[test]
fn focus_lost_disabled_and_blur_ignore_ime_and_keep_cursor() {
    let Some(mut font) = test_font() else {
        return;
    };
    let mut ui = Ui::new(WIDTH, HEIGHT, THEME);
    let mut text = String::new();

    // Disabled from the start: Tab skips the field, IME and keys are ignored,
    // no caret/preedit is drawn and an empty field emits no glyphs.
    ui.begin(WIDTH, HEIGHT, idle(), THEME);
    let response = ui
        .with_enabled(false, |ui| {
            ui.text_input_with_font("field", FIELD, &mut text, 0, &mut font, PX)
        })
        .unwrap();
    assert!(!response.enabled && !response.focused && !response.changed && !response.hovered);

    ui.begin(WIDTH, HEIGHT, key(UiKey::Tab), THEME);
    let response = ui
        .with_enabled(false, |ui| {
            ui.text_input_with_font("field", FIELD, &mut text, 0, &mut font, PX)
        })
        .unwrap();
    assert!(!response.enabled && !response.focused);

    let mut input = idle();
    input.push_ime_commit("禁");
    input.push_preedit("你");
    input.push_char('a');
    ui.begin(WIDTH, HEIGHT, input, THEME);
    let response = ui
        .with_enabled(false, |ui| {
            ui.text_input_with_font("field", FIELD, &mut text, 0, &mut font, PX)
        })
        .unwrap();
    assert!(!response.enabled && !response.changed && !response.focused);
    assert_eq!(text, "");
    assert!(!ui.has_text_focus() && !ui.text_input_focused("field"));
    assert!(!ui.canvas().has_glyphs());
    assert!(accent_quads(&ui).is_empty());

    // Focus via Tab, type a CJK character, then lose focus: the frame's IME
    // commits, keys and preedit are ignored, the value and caret are kept.
    focus_with_tab(&mut ui, &mut font, FIELD, &mut text, 0);
    frame(&mut ui, &mut font, chars("中"), &mut text, 0);
    assert_eq!(text, "中");
    let mut lost = idle();
    lost.focus_lost = true;
    lost.push_ime_commit("丢");
    lost.push_preedit("失");
    lost.push_char('x');
    lost.push_key(UiKey::Backspace);
    ui.begin(WIDTH, HEIGHT, lost, THEME);
    let response = ui
        .text_input_with_font("field", FIELD, &mut text, 0, &mut font, PX)
        .unwrap();
    assert!(!response.focused && !response.changed);
    assert_eq!(text, "中");
    assert!(!ui.has_text_focus() && !ui.text_input_focused("field"));
    assert!(
        accent_quads(&ui).is_empty(),
        "no caret or preedit after focus_lost"
    );
    assert!(ui.canvas().has_glyphs(), "committed text is still drawn");

    // Refocus via Tab: the stored caret (end of "中") persisted, so typing
    // inserts at the end.
    ui.begin(WIDTH, HEIGHT, key(UiKey::Tab), THEME);
    let response = ui
        .text_input_with_font("field", FIELD, &mut text, 0, &mut font, PX)
        .unwrap();
    assert!(response.focused);
    frame(&mut ui, &mut font, chars("文"), &mut text, 0);
    assert_eq!(text, "中文");

    // Clicking blank space blurs; commits, keys and preedit are ignored while
    // blurred and no accent geometry is drawn.
    let blank = [220.0, 100.0];
    ui.begin(WIDTH, HEIGHT, press(blank), THEME);
    ui.text_input_with_font("field", FIELD, &mut text, 0, &mut font, PX)
        .unwrap();
    ui.begin(WIDTH, HEIGHT, release(blank), THEME);
    let response = ui
        .text_input_with_font("field", FIELD, &mut text, 0, &mut font, PX)
        .unwrap();
    assert!(!response.focused && !response.changed && !response.clicked);
    assert!(!ui.has_text_focus());
    let mut input = idle();
    input.push_ime_commit("不");
    input.push_preedit("收");
    input.push_char('y');
    let response = frame(&mut ui, &mut font, input, &mut text, 0);
    assert!(!response.focused && !response.changed);
    assert_eq!(text, "中文");
    assert!(accent_quads(&ui).is_empty());
    assert!(
        ui.canvas()
            .glyph_vertices()
            .iter()
            .all(|v| v.color != THEME.accent),
        "preedit is not drawn while blurred"
    );

    // Move the caret to the start, blur, refocus via Tab: the caret at index 0
    // persisted across blur, so typing inserts at the start.
    focus_with_tab(&mut ui, &mut font, FIELD, &mut text, 0);
    frame(&mut ui, &mut font, key(UiKey::Home), &mut text, 0);
    ui.begin(WIDTH, HEIGHT, press(blank), THEME);
    ui.text_input_with_font("field", FIELD, &mut text, 0, &mut font, PX)
        .unwrap();
    ui.begin(WIDTH, HEIGHT, release(blank), THEME);
    ui.text_input_with_font("field", FIELD, &mut text, 0, &mut font, PX)
        .unwrap();
    ui.begin(WIDTH, HEIGHT, key(UiKey::Tab), THEME);
    let response = ui
        .text_input_with_font("field", FIELD, &mut text, 0, &mut font, PX)
        .unwrap();
    assert!(response.focused);
    frame(&mut ui, &mut font, chars("新"), &mut text, 0);
    assert_eq!(text, "新中文");
}

#[test]
fn shares_focus_registry_with_buttons_and_keeps_enter_tab_behavior() {
    let Some(mut font) = test_font() else {
        return;
    };
    let button_rect = [20.0, 70.0, 80.0, 24.0];
    let mut ui = Ui::new(WIDTH, HEIGHT, THEME);
    let mut text = String::new();

    // Frame 1 registers both widgets.
    ui.begin(WIDTH, HEIGHT, idle(), THEME);
    ui.text_input_with_font("field", FIELD, &mut text, 0, &mut font, PX)
        .unwrap();
    ui.button("go", button_rect, "GO");

    // Tab focuses the font input first (registration order).
    ui.begin(WIDTH, HEIGHT, key(UiKey::Tab), THEME);
    let field = ui
        .text_input_with_font("field", FIELD, &mut text, 0, &mut font, PX)
        .unwrap();
    let go = ui.button("go", button_rect, "GO");
    assert!(field.focused && !go.focused);
    assert!(ui.has_focus() && ui.has_text_focus());
    assert!(ui.text_input_focused("field") && !ui.text_input_focused("go"));

    // Enter on the focused font input neither activates nor edits it.
    ui.begin(WIDTH, HEIGHT, key(UiKey::Enter), THEME);
    let field = ui
        .text_input_with_font("field", FIELD, &mut text, 0, &mut font, PX)
        .unwrap();
    let go = ui.button("go", button_rect, "GO");
    assert!(field.focused && !field.clicked && !field.changed);
    assert!(!go.clicked);
    assert_eq!(text, "");

    // Tab moves focus to the button; Enter still activates the button.
    ui.begin(WIDTH, HEIGHT, key(UiKey::Tab), THEME);
    let field = ui
        .text_input_with_font("field", FIELD, &mut text, 0, &mut font, PX)
        .unwrap();
    let go = ui.button("go", button_rect, "GO");
    assert!(!field.focused && go.focused);
    assert!(ui.has_focus() && !ui.has_text_focus());
    assert!(!ui.text_input_focused("field"));

    ui.begin(WIDTH, HEIGHT, key(UiKey::Enter), THEME);
    let field = ui
        .text_input_with_font("field", FIELD, &mut text, 0, &mut font, PX)
        .unwrap();
    let go = ui.button("go", button_rect, "GO");
    assert!(!field.focused && go.clicked && go.focused);
    assert!(!ui.has_text_focus());

    // Tab wraps back to the font input.
    ui.begin(WIDTH, HEIGHT, key(UiKey::Tab), THEME);
    let field = ui
        .text_input_with_font("field", FIELD, &mut text, 0, &mut font, PX)
        .unwrap();
    let go = ui.button("go", button_rect, "GO");
    assert!(field.focused && !go.focused);
    assert!(ui.has_text_focus() && ui.text_input_focused("field"));
}

#[test]
fn pure_ascii_uses_the_glyph_layer_and_flat_layer_has_only_chrome() {
    let Some(mut font) = test_font() else {
        return;
    };
    let mut ui = Ui::new(WIDTH, HEIGHT, THEME);
    let mut text = String::new();
    focus_with_tab(&mut ui, &mut font, FIELD, &mut text, 0);

    // Empty focused field: fill + outline + caret + focus ring = 10 flat quads.
    let response = frame(&mut ui, &mut font, idle(), &mut text, 0);
    assert!(response.focused);
    assert_eq!(ui.vertices().len(), 60);
    assert!(!ui.canvas().has_glyphs());
    assert_eq!(accent_quads(&ui).len(), 1);

    // Pure ASCII text still goes through FontFace shaping and the glyph layer.
    let response = frame(&mut ui, &mut font, chars("AB"), &mut text, 0);
    assert!(response.changed);
    assert_eq!(text, "AB");
    assert_eq!(
        ui.vertices().len(),
        60,
        "no 8x8 bitmap glyph rectangles are emitted"
    );
    assert!(ui.canvas().has_glyphs());
    assert!(ui.canvas().atlas_page().is_some());

    let quads = glyph_bounds(ui.canvas().glyph_vertices());
    assert_eq!(quads.len(), 2, "A and B are two textured glyph quads");
    for q in &quads {
        assert!(
            q[0] >= INNER_X - 1e-3 && q[2] <= INNER_X + INNER_W + 1e-3,
            "{q:?}"
        );
        assert!(
            q[1] >= FIELD[1] - 1e-3 && q[3] <= FIELD[1] + FIELD[3] + 1e-3,
            "{q:?}"
        );
    }
    // Glyph bitmaps sit at the shaped pen positions.
    let line = font.shape_line("AB", PX).unwrap();
    assert!(
        approx(quads[0][0], INNER_X + line.glyphs[0].left, 1e-2),
        "{quads:?}"
    );
    let b_x = INNER_X + line.glyphs[0].x_advance + line.glyphs[1].left;
    assert!(approx(quads[1][0], b_x, 1e-2), "{quads:?}");

    // set_caret_visible(false) hides only the caret: fill + outline + focus ring.
    ui.set_caret_visible(false);
    frame(&mut ui, &mut font, idle(), &mut text, 0);
    assert!(accent_quads(&ui).is_empty());
    assert_eq!(ui.vertices().len(), 54);
    assert!(ui.canvas().has_glyphs());
    ui.set_caret_visible(true);
    frame(&mut ui, &mut font, idle(), &mut text, 0);
    assert_eq!(accent_quads(&ui).len(), 1);
}

#[test]
fn invalid_px_and_font_errors_leave_the_canvas_untouched() {
    let Some(mut font) = test_font() else {
        return;
    };
    let mut ui = Ui::new(WIDTH, HEIGHT, THEME);
    let mut text = String::from("AB");

    // Invalid pixel sizes fail before registration, drawing or editing.
    ui.begin(WIDTH, HEIGHT, idle(), THEME);
    let error = ui
        .text_input_with_font("field", FIELD, &mut text, 0, &mut font, 0.0)
        .unwrap_err();
    assert_eq!(error, FontError::InvalidPx(0.0));
    assert_eq!(text, "AB");
    assert!(ui.canvas().is_empty());

    // The widget was not registered, so Tab has nothing to focus.
    ui.begin(WIDTH, HEIGHT, key(UiKey::Tab), THEME);
    let error = ui
        .text_input_with_font("field", FIELD, &mut text, 0, &mut font, f32::NAN)
        .unwrap_err();
    assert!(matches!(error, FontError::InvalidPx(_)));
    assert_eq!(text, "AB");
    assert!(ui.canvas().is_empty());
    assert!(!ui.has_focus() && !ui.has_text_focus());

    // A glyph cache that fills up propagates the shaping error and emits no
    // geometry for the failing call; edits already applied stay in the value.
    let Some(bytes) = test_font_bytes() else {
        return;
    };
    let mut tiny = FontFace::from_bytes(bytes, 0).unwrap();
    tiny.set_cache_capacity(1);
    let mut ui = Ui::new(WIDTH, HEIGHT, THEME);
    let mut text = String::new();
    focus_with_tab(&mut ui, &mut tiny, FIELD, &mut text, 0);
    let response = frame(&mut ui, &mut tiny, chars("A"), &mut text, 0);
    assert!(response.changed);
    assert_eq!(text, "A");
    assert!(ui.canvas().has_glyphs());
    ui.begin(WIDTH, HEIGHT, chars("B"), THEME);
    let error = ui
        .text_input_with_font("field", FIELD, &mut text, 0, &mut tiny, PX)
        .unwrap_err();
    assert_eq!(error, FontError::GlyphCacheFull { capacity: 1 });
    assert!(ui.canvas().is_empty(), "nothing is drawn on a font error");
    assert_eq!(
        text, "AB",
        "the edit of the failing call stays in the value"
    );
}

#[test]
fn rendering_is_deterministic_across_fresh_fonts_and_uis() {
    let Some(bytes) = test_font_bytes() else {
        eprintln!("skipping font text input test: no usable system CJK font found");
        return;
    };
    type FrameOutput = (Vec<UiVertex>, Vec<GlyphVertex>, u64, Vec<u8>, String);
    let run = || -> FrameOutput {
        let mut font = FontFace::from_bytes(bytes.clone(), 0).unwrap();
        let mut ui = Ui::new(WIDTH, HEIGHT, THEME);
        let mut text = String::new();
        focus_with_tab(&mut ui, &mut font, FIELD, &mut text, 0);
        frame(&mut ui, &mut font, chars("A中b"), &mut text, 0);
        frame(&mut ui, &mut font, key(UiKey::Left), &mut text, 0);
        let mut input = idle();
        input.push_ime_commit("文");
        input.push_char('!');
        frame(&mut ui, &mut font, input, &mut text, 0);
        let mut input = idle();
        input.push_preedit("好");
        input.push_key(UiKey::Left);
        let response = frame(&mut ui, &mut font, input, &mut text, 0);
        assert!(response.focused && !response.changed);
        assert_eq!(text, "A中文!b");
        assert!(ui.canvas().has_glyphs());
        let page = ui.canvas().atlas_page().expect("glyph atlas page").clone();
        assert_eq!(page.width, 1024);
        assert_eq!(page.height, 1024);
        assert_eq!(page.r8.len(), 1024 * 1024);
        assert!(page.version > 0);
        (
            ui.vertices().to_vec(),
            ui.canvas().glyph_vertices().to_vec(),
            page.version,
            page.r8,
            text,
        )
    };
    let first = run();
    let second = run();
    assert_eq!(first.0, second.0, "flat vertices are deterministic");
    assert_eq!(first.1, second.1, "glyph vertices are deterministic");
    assert_eq!(first.2, second.2, "atlas version is deterministic");
    assert_eq!(first.3, second.3, "atlas pixels are deterministic");
    assert_eq!(first.4, second.4);
    assert!(!first.1.is_empty());
}

#[test]
fn caret_and_scroll_state_are_per_field_id() {
    let Some(mut font) = test_font() else {
        return;
    };
    let rect_a = [20.0, 20.0, 90.0, 24.0];
    let rect_b = [20.0, 60.0, 90.0, 24.0];
    let mut ui = Ui::new(WIDTH, HEIGHT, THEME);
    let mut a = String::new();
    let mut b = String::new();
    let draw_both =
        |ui: &mut Ui, font: &mut FontFace, input: UiInput, a: &mut String, b: &mut String| {
            ui.begin(WIDTH, HEIGHT, input, THEME);
            let ra = ui
                .text_input_with_font("a", rect_a, a, 0, font, PX)
                .unwrap();
            let rb = ui
                .text_input_with_font("b", rect_b, b, 0, font, PX)
                .unwrap();
            (ra, rb)
        };

    // Frame 1 registers both fields.
    draw_both(&mut ui, &mut font, idle(), &mut a, &mut b);

    // Click into A (left padding -> caret 0), type six CJK characters so A's
    // inner width (78) overflows and the caret is scrolled to its right edge.
    let press_a = [rect_a[0] + 1.0, rect_a[1] + rect_a[3] * 0.5];
    ui.begin(WIDTH, HEIGHT, press(press_a), THEME);
    let ra = ui
        .text_input_with_font("a", rect_a, &mut a, 0, &mut font, PX)
        .unwrap();
    let rb = ui
        .text_input_with_font("b", rect_b, &mut b, 0, &mut font, PX)
        .unwrap();
    assert!(ra.focused && ra.pressed && !rb.focused);
    ui.begin(WIDTH, HEIGHT, release(press_a), THEME);
    let ra = ui
        .text_input_with_font("a", rect_a, &mut a, 0, &mut font, PX)
        .unwrap();
    ui.text_input_with_font("b", rect_b, &mut b, 0, &mut font, PX)
        .unwrap();
    assert!(ra.clicked && ra.focused);
    let six = "一二三四五六";
    draw_both(&mut ui, &mut font, chars(six), &mut a, &mut b);
    assert_eq!(a, six);
    let clip_a = [INNER_X, rect_a[1], 78.0, rect_a[3]];
    let caret_a = caret_rect(&ui);
    assert!(approx(caret_a[2], clip_a[0] + 78.0, 1e-2), "{caret_a:?}");
    assert_clipped_to(&ui, clip_a);

    // Click into B: A loses focus (no caret), B has its own caret at the start.
    let press_b = [rect_b[0] + 1.0, rect_b[1] + rect_b[3] * 0.5];
    ui.begin(WIDTH, HEIGHT, press(press_b), THEME);
    ui.text_input_with_font("a", rect_a, &mut a, 0, &mut font, PX)
        .unwrap();
    let rb = ui
        .text_input_with_font("b", rect_b, &mut b, 0, &mut font, PX)
        .unwrap();
    assert!(rb.focused && rb.pressed);
    ui.begin(WIDTH, HEIGHT, release(press_b), THEME);
    ui.text_input_with_font("a", rect_a, &mut a, 0, &mut font, PX)
        .unwrap();
    let rb = ui
        .text_input_with_font("b", rect_b, &mut b, 0, &mut font, PX)
        .unwrap();
    assert!(rb.clicked && rb.focused);
    draw_both(&mut ui, &mut font, chars("ab"), &mut a, &mut b);
    assert_eq!(b, "ab");
    let caret_b = caret_rect(&ui);
    assert!(
        approx(caret_b[0], INNER_X + text_width(&mut font, "ab"), 1e-3),
        "{caret_b:?}"
    );

    // Tab wraps from B to A: A's own caret and scroll offset persisted, so its
    // caret is again at the right edge of A's window.
    let (ra, rb) = draw_both(&mut ui, &mut font, key(UiKey::Tab), &mut a, &mut b);
    assert!(ra.focused && !rb.focused);
    let caret_a = caret_rect(&ui);
    assert!(approx(caret_a[2], clip_a[0] + 78.0, 1e-2), "{caret_a:?}");
    assert!(
        caret_a[1] >= rect_a[1] - 1e-3 && caret_a[3] <= rect_a[1] + rect_a[3] + 1e-3,
        "{caret_a:?}"
    );
    draw_both(&mut ui, &mut font, chars("七"), &mut a, &mut b);
    assert_eq!(a, "一二三四五六七");
    assert_eq!(b, "ab");

    // Tab to B: B's caret persisted at its end, and A is untouched.
    let (ra, rb) = draw_both(&mut ui, &mut font, key(UiKey::Tab), &mut a, &mut b);
    assert!(!ra.focused && rb.focused);
    let caret_b = caret_rect(&ui);
    assert!(
        approx(caret_b[0], INNER_X + text_width(&mut font, "ab"), 1e-3),
        "{caret_b:?}"
    );
    draw_both(&mut ui, &mut font, chars("c"), &mut a, &mut b);
    assert_eq!(b, "abc");
    assert_eq!(a, "一二三四五六七");
}

#[test]
fn legacy_text_input_ignores_new_navigation_keys_and_keeps_ascii_behavior() {
    // Does not need a font: the bitmap text input is unchanged.
    let rect = [20.0, 20.0, 140.0, 24.0];
    let mut ui = Ui::new(240, 120, THEME);
    let mut text = String::new();
    let draw = |ui: &mut Ui, input: UiInput, text: &mut String| {
        ui.begin(240, 120, input, THEME);
        ui.text_input("field", rect, text, 0)
    };
    draw(&mut ui, idle(), &mut text);
    draw(&mut ui, key(UiKey::Tab), &mut text);
    assert!(draw(&mut ui, chars("AB"), &mut text).changed);
    assert_eq!(text, "AB");

    // Home / End / Delete / Left / Right are ignored and do not move an
    // insertion point: the bitmap input still appends at the end.
    for navigation in [
        UiKey::Home,
        UiKey::Left,
        UiKey::Delete,
        UiKey::Right,
        UiKey::End,
    ] {
        let response = draw(&mut ui, key(navigation), &mut text);
        assert!(
            !response.changed,
            "{navigation:?} must be ignored by the bitmap text_input"
        );
        assert_eq!(text, "AB");
    }
    assert!(draw(&mut ui, chars("C"), &mut text).changed);
    assert_eq!(text, "ABC");
    // Non-ASCII Char values are still ignored; IME commits still append.
    assert!(!draw(&mut ui, chars("中"), &mut text).changed);
    assert_eq!(text, "ABC");
    let mut commit = idle();
    commit.push_ime_commit("你");
    assert!(draw(&mut ui, commit, &mut text).changed);
    assert_eq!(text, "ABC你");
    // Backspace still removes the last committed character.
    assert!(draw(&mut ui, key(UiKey::Backspace), &mut text).changed);
    assert_eq!(text, "ABC");
}
