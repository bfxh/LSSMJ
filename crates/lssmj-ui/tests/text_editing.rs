//! Headless integration tests for text selection and clipboard, multi-line
//! text areas, simplified bidi layout and multi-font families sharing one
//! atlas page.
//!
//! Tests that need a real font load a system font (none is bundled with the
//! crate) and return early with an explicit message when no candidate file is
//! available, so the suite still passes on machines without those fonts.

use lssmj_ui::{
    BidiDirection, FontFace, FontFamily, GlyphVertex, Response, RichText, ShapedLine, Theme, Ui,
    UiCanvas, UiInput, UiKey, UiVertex, layout_bidi_runs,
};

/// System CJK fonts tried in order; the first one that parses and covers the
/// required characters is used.
const CJK_CANDIDATES: &[&str] = &[
    "C:/Windows/Fonts/simhei.ttf",
    "C:/Windows/Fonts/NotoSansSC-VF.ttf",
    "C:/Windows/Fonts/msyh.ttc",
    "/usr/share/fonts/opentype/noto/NotoSansCJK-Regular.ttc",
    "/usr/share/fonts/truetype/wqy/wqy-zenhei.ttc",
    "/System/Library/Fonts/PingFang.ttc",
];

/// System Latin fonts that may lack CJK glyphs, tried in order.
const LATIN_CANDIDATES: &[&str] = &[
    "C:/Windows/Fonts/arial.ttf",
    "C:/Windows/Fonts/tahoma.ttf",
    "C:/Windows/Fonts/times.ttf",
    "/usr/share/fonts/truetype/dejavu/DejaVuSans.ttf",
    "/usr/share/fonts/truetype/liberation/LiberationSans-Regular.ttf",
    "/usr/share/fonts/truetype/freefont/FreeSans.ttf",
    "/System/Library/Fonts/Supplemental/Arial.ttf",
];

fn font_bytes_with(candidates: &[&str], required: &[char]) -> Option<Vec<u8>> {
    for path in candidates {
        let Ok(bytes) = std::fs::read(path) else {
            continue;
        };
        let Ok(face) = FontFace::from_bytes(bytes.clone(), 0) else {
            continue;
        };
        if required.iter().all(|&ch| face.has_glyph(ch)) {
            return Some(bytes);
        }
    }
    None
}

fn test_font_bytes() -> Option<Vec<u8>> {
    font_bytes_with(CJK_CANDIDATES, &['你', '好'])
}

fn test_font() -> Option<FontFace> {
    let Some(bytes) = test_font_bytes() else {
        eprintln!("skipping font editing test: no usable system CJK font found");
        return None;
    };
    FontFace::from_bytes(bytes, 0).ok()
}

/// Font that covers Hebrew, Arabic and Arabic-Indic digits (for bidi tests).
fn rtl_font() -> Option<FontFace> {
    let Some(bytes) = font_bytes_with(LATIN_CANDIDATES, &['א', 'ב', 'ג', 'م', '١']) else {
        eprintln!("skipping bidi rendering test: no usable system RTL font found");
        return None;
    };
    FontFace::from_bytes(bytes, 0).ok()
}

/// A Latin-only primary font plus a CJK fallback font that covers `你`/`好`
/// while the primary does not.
fn fallback_pair() -> Option<(Vec<u8>, Vec<u8>)> {
    for latin in LATIN_CANDIDATES {
        let Ok(primary) = std::fs::read(latin) else {
            continue;
        };
        let Ok(face) = FontFace::from_bytes(primary.clone(), 0) else {
            continue;
        };
        if !face.has_glyph('A') || face.has_glyph('你') || face.has_glyph('好') {
            continue;
        }
        for cjk in CJK_CANDIDATES {
            let Ok(fallback) = std::fs::read(cjk) else {
                continue;
            };
            if let Ok(fallback_face) = FontFace::from_bytes(fallback.clone(), 0)
                && fallback_face.has_glyph('你')
                && fallback_face.has_glyph('好')
            {
                return Some((primary, fallback));
            }
        }
        break;
    }
    eprintln!("skipping font family test: no Latin primary + CJK fallback font pair found");
    None
}

const THEME: Theme = Theme::DARK;
const WIDTH: u32 = 320;
const HEIGHT: u32 = 200;
const PX: f32 = 16.0;
/// `1.25 * PX`.
const LINE_HEIGHT: f32 = 20.0;
/// Single-line field: inner rect `[26, 26, 168, 12]`, line box top `22`.
const FIELD: [f32; 4] = [20.0, 20.0, 180.0, 24.0];
const INNER_X: f32 = 26.0;
const FIELD_TEXT_Y: f32 = 22.0;
/// Narrow single-line field for scrolling: inner width `78`.
const NARROW: [f32; 4] = [20.0, 20.0, 90.0, 24.0];
const NARROW_INNER_W: f32 = 78.0;
/// Text area: inner rect `[26, 26, 138, 60]` (exactly 3 rows of 20 px).
const AREA: [f32; 4] = [20.0, 20.0, 150.0, 72.0];
const AREA_INNER: [f32; 4] = [26.0, 26.0, 138.0, 60.0];

fn approx(a: f32, b: f32, tolerance: f32) -> bool {
    (a - b).abs() <= tolerance
}

fn idle() -> UiInput {
    UiInput::new()
}

fn key(key: UiKey) -> UiInput {
    let mut input = UiInput::new();
    input.push_key(key);
    input
}

fn shift_key(key: UiKey) -> UiInput {
    let mut input = UiInput::new();
    input.shift_down = true;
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

fn ctrl_char(character: char) -> UiInput {
    let mut input = UiInput::new();
    input.ctrl_down = true;
    input.push_char(character);
    input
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

fn drag(pos: [f32; 2]) -> UiInput {
    let mut input = UiInput::new();
    input.at(pos);
    input.pointer_down = true;
    input
}

fn shift_press(pos: [f32; 2]) -> UiInput {
    let mut input = press(pos);
    input.shift_down = true;
    input
}

fn shift_release(pos: [f32; 2]) -> UiInput {
    let mut input = release(pos);
    input.shift_down = true;
    input
}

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

fn quads_with_color(ui: &Ui, color: [f32; 4]) -> Vec<[f32; 4]> {
    flat_quads(ui.vertices())
        .into_iter()
        .filter(|(_, quad_color)| *quad_color == color)
        .map(|(bounds, _)| bounds)
        .collect()
}

fn accent_rects(ui: &Ui) -> Vec<[f32; 4]> {
    quads_with_color(ui, THEME.accent)
}

fn selection_color() -> [f32; 4] {
    [
        THEME.accent[0],
        THEME.accent[1],
        THEME.accent[2],
        (THEME.accent[3] * 0.35).clamp(0.0, 1.0),
    ]
}

fn selection_rects(ui: &Ui) -> Vec<[f32; 4]> {
    flat_quads(ui.vertices())
        .into_iter()
        .filter(|(_, color)| {
            color[0] == THEME.accent[0]
                && color[1] == THEME.accent[1]
                && color[2] == THEME.accent[2]
                && color[3] > 0.0
                && color[3] < THEME.accent[3]
        })
        .map(|(bounds, _)| bounds)
        .collect()
}

/// The single tall accent flat quad (the caret) of a focused text widget.
fn single_caret(ui: &Ui) -> [f32; 4] {
    let tall: Vec<[f32; 4]> = accent_rects(ui)
        .into_iter()
        .filter(|rect| rect[3] - rect[1] > LINE_HEIGHT * 0.5)
        .collect();
    assert_eq!(tall.len(), 1, "expected exactly one caret, got {tall:?}");
    tall[0]
}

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

fn glyph_quads(ui: &Ui) -> Vec<[f32; 4]> {
    glyph_bounds(ui.canvas().glyph_vertices())
}

fn glyph_rects_with_color(ui: &Ui, color: [f32; 4]) -> Vec<[f32; 4]> {
    ui.canvas()
        .glyph_vertices()
        .as_chunks::<6>()
        .0
        .iter()
        .filter(|quad| quad[0].color == color)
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

/// Cumulative pen positions after each glyph of a left-to-right line, with a
/// leading `0.0` (one entry per character boundary).
fn cumulative_offsets(line: &ShapedLine) -> Vec<f32> {
    let mut offsets = vec![0.0f32];
    let mut pen = 0.0f32;
    for glyph in &line.glyphs {
        pen += glyph.x_advance;
        offsets.push(pen);
    }
    offsets
}

fn frame_single(ui: &mut Ui, font: &mut FontFace, input: UiInput, value: &mut String) -> Response {
    ui.begin(WIDTH, HEIGHT, input, THEME);
    ui.text_input_with_font("field", FIELD, value, 0, font, PX)
        .expect("font text input draws")
}

fn focus_single(ui: &mut Ui, font: &mut FontFace, value: &mut String) {
    ui.begin(WIDTH, HEIGHT, idle(), THEME);
    ui.text_input_with_font("field", FIELD, value, 0, font, PX)
        .unwrap();
    ui.begin(WIDTH, HEIGHT, key(UiKey::Tab), THEME);
    let response = ui
        .text_input_with_font("field", FIELD, value, 0, font, PX)
        .unwrap();
    assert!(response.focused && response.just_focused);
}

fn frame_area(
    ui: &mut Ui,
    font: &mut FontFace,
    input: UiInput,
    value: &mut String,
    max_chars: usize,
) -> Response {
    ui.begin(WIDTH, HEIGHT, input, THEME);
    ui.text_area_with_font("area", AREA, value, max_chars, font, PX)
        .expect("text area draws")
}

fn focus_area(ui: &mut Ui, font: &mut FontFace, value: &mut String) {
    ui.begin(WIDTH, HEIGHT, idle(), THEME);
    ui.text_area_with_font("area", AREA, value, 0, font, PX)
        .unwrap();
    ui.begin(WIDTH, HEIGHT, key(UiKey::Tab), THEME);
    let response = ui
        .text_area_with_font("area", AREA, value, 0, font, PX)
        .unwrap();
    assert!(response.focused && response.just_focused);
}

// ---------------------------------------------------------------------------
// 1. Selection and clipboard
// ---------------------------------------------------------------------------

#[test]
fn input_modifier_and_clipboard_fields_survive_clear() {
    let mut input = UiInput::new();
    assert!(!input.shift_down);
    assert!(!input.ctrl_down);
    assert!(input.clipboard.is_empty());

    input.shift_down = true;
    input.ctrl_down = true;
    input.clipboard = "clipboard".to_owned();
    input.press([4.0, 5.0]);
    input.push_key(UiKey::SelectAll);
    input.push_key(UiKey::Copy);
    input.push_key(UiKey::Cut);
    input.push_key(UiKey::Paste);
    input.push_ime_commit("x");
    input.push_preedit("p");
    input.clear();

    // Held-key snapshots and the host clipboard snapshot survive clear().
    assert!(input.shift_down);
    assert!(input.ctrl_down);
    assert_eq!(input.clipboard, "clipboard");
    // One-frame fields are reset.
    assert!(input.key_events.is_empty());
    assert!(input.ime_preedit.is_empty());
    assert!(input.ime_commit.is_empty());
    assert!(!input.pointer_pressed && !input.pointer_released);
    assert_eq!(input.pointer_pos, [4.0, 5.0]);
    assert!(input.pointer_down);

    // The new key variants are ordinary UiKey values usable with push_key.
    let mut keys = UiInput::new();
    for event in [UiKey::SelectAll, UiKey::Copy, UiKey::Cut, UiKey::Paste] {
        keys.push_key(event);
    }
    assert_eq!(
        keys.key_events,
        [UiKey::SelectAll, UiKey::Copy, UiKey::Cut, UiKey::Paste]
    );
}

#[test]
fn shift_selection_typing_and_deletion_semantics() {
    let Some(mut font) = test_font() else {
        return;
    };
    let mut ui = Ui::new(WIDTH, HEIGHT, THEME);
    let mut text = String::from("abcd");
    focus_single(&mut ui, &mut font, &mut text);
    let line = font.shape_line("abcd", PX).unwrap();
    let offsets = cumulative_offsets(&line);

    // Home collapses and moves the caret to the start.
    let response = frame_single(&mut ui, &mut font, key(UiKey::Home), &mut text);
    assert!(!response.changed);
    assert_eq!(ui.text_selection("field"), None);
    assert!(approx(single_caret(&ui)[0], INNER_X, 1e-3));

    // Shift+Right twice selects "ab"; moving the selection is not an edit.
    let response = frame_single(&mut ui, &mut font, shift_key(UiKey::Right), &mut text);
    assert!(!response.changed);
    let response = frame_single(&mut ui, &mut font, shift_key(UiKey::Right), &mut text);
    assert!(!response.changed);
    assert_eq!(text, "abcd");
    assert_eq!(ui.text_selection("field"), Some((0, 2)));
    let caret = single_caret(&ui);
    assert!(approx(caret[0], INNER_X + offsets[2], 1e-3), "{caret:?}");

    // Shift+End extends the selection to the end.
    frame_single(&mut ui, &mut font, shift_key(UiKey::End), &mut text);
    assert_eq!(ui.text_selection("field"), Some((0, 4)));

    // Typing replaces the selection.
    let response = frame_single(&mut ui, &mut font, chars("X"), &mut text);
    assert!(response.changed);
    assert_eq!(text, "X");
    assert_eq!(ui.text_selection("field"), None);

    // Caller replaces the value; stored caret clamps to a valid boundary.
    text = String::from("abcd");
    let response = frame_single(&mut ui, &mut font, idle(), &mut text);
    assert!(!response.changed);
    assert_eq!(ui.text_selection("field"), None);

    // Shift+Right selects "b" (caret starts at 1 after clamping), typing
    // replaces it.
    frame_single(&mut ui, &mut font, shift_key(UiKey::Right), &mut text);
    assert_eq!(ui.text_selection("field"), Some((1, 2)));
    let response = frame_single(&mut ui, &mut font, chars("X"), &mut text);
    assert!(response.changed);
    assert_eq!(text, "aXcd");
    assert_eq!(ui.text_selection("field"), None);

    // Backspace deletes the selected range only (no extra character).
    frame_single(&mut ui, &mut font, key(UiKey::Home), &mut text);
    frame_single(&mut ui, &mut font, shift_key(UiKey::Right), &mut text);
    frame_single(&mut ui, &mut font, shift_key(UiKey::Right), &mut text);
    assert_eq!(ui.text_selection("field"), Some((0, 2)));
    let response = frame_single(&mut ui, &mut font, key(UiKey::Backspace), &mut text);
    assert!(response.changed);
    assert_eq!(text, "cd");
    assert_eq!(ui.text_selection("field"), None);
    let caret = single_caret(&ui);
    assert!(approx(caret[0], INNER_X, 1e-3), "{caret:?}");

    // Without a selection Backspace/Delete keep their original behavior.
    let response = frame_single(&mut ui, &mut font, key(UiKey::Backspace), &mut text);
    assert!(!response.changed);
    assert_eq!(text, "cd");
    let response = frame_single(&mut ui, &mut font, key(UiKey::Delete), &mut text);
    assert!(response.changed);
    assert_eq!(text, "d");
    let response = frame_single(&mut ui, &mut font, key(UiKey::Delete), &mut text);
    assert!(response.changed);
    assert_eq!(text, "");
    let response = frame_single(&mut ui, &mut font, key(UiKey::Delete), &mut text);
    assert!(!response.changed);
    assert_eq!(text, "");

    // Delete removes a selection.
    text = String::from("abcd");
    frame_single(&mut ui, &mut font, idle(), &mut text);
    frame_single(&mut ui, &mut font, key(UiKey::Home), &mut text);
    frame_single(&mut ui, &mut font, shift_key(UiKey::Right), &mut text);
    frame_single(&mut ui, &mut font, shift_key(UiKey::Right), &mut text);
    assert_eq!(ui.text_selection("field"), Some((0, 2)));
    let response = frame_single(&mut ui, &mut font, key(UiKey::Delete), &mut text);
    assert!(response.changed);
    assert_eq!(text, "cd");
    assert_eq!(ui.text_selection("field"), None);

    // Collapsing a selection without Shift: Left/Right go to its edges.
    text = String::from("abcd");
    frame_single(&mut ui, &mut font, idle(), &mut text);
    frame_single(&mut ui, &mut font, key(UiKey::Home), &mut text);
    frame_single(&mut ui, &mut font, shift_key(UiKey::End), &mut text);
    assert_eq!(ui.text_selection("field"), Some((0, 4)));
    let response = frame_single(&mut ui, &mut font, key(UiKey::Left), &mut text);
    assert!(!response.changed);
    assert_eq!(ui.text_selection("field"), None);
    let caret = single_caret(&ui);
    assert!(approx(caret[0], INNER_X, 1e-3), "{caret:?}");
    frame_single(&mut ui, &mut font, shift_key(UiKey::End), &mut text);
    assert_eq!(ui.text_selection("field"), Some((0, 4)));
    frame_single(&mut ui, &mut font, key(UiKey::Right), &mut text);
    assert_eq!(ui.text_selection("field"), None);
    let line = font.shape_line("abcd", PX).unwrap();
    let end_x = INNER_X + cumulative_offsets(&line)[4];
    let caret = single_caret(&ui);
    assert!(approx(caret[0], end_x, 1e-3), "{caret:?}");
}

#[test]
fn select_all_copy_cut_and_paste_via_keys_and_ctrl_chars() {
    let Some(mut font) = test_font() else {
        return;
    };
    let mut ui = Ui::new(WIDTH, HEIGHT, THEME);
    let mut text = String::from("abcd");
    focus_single(&mut ui, &mut font, &mut text);

    // Explicit SelectAll/Copy keys.
    let response = frame_single(&mut ui, &mut font, key(UiKey::SelectAll), &mut text);
    assert!(!response.changed);
    assert_eq!(ui.text_selection("field"), Some((0, 4)));
    let response = frame_single(&mut ui, &mut font, key(UiKey::Copy), &mut text);
    assert!(!response.changed);
    assert_eq!(text, "abcd");
    assert_eq!(ui.take_clipboard_writes(), vec!["abcd".to_owned()]);
    assert!(ui.take_clipboard_writes().is_empty());
    // Copying keeps the selection.
    assert_eq!(ui.text_selection("field"), Some((0, 4)));

    // Ctrl+A / Ctrl+C via case-insensitive Char while ctrl_down is set.
    let response = frame_single(&mut ui, &mut font, ctrl_char('A'), &mut text);
    assert!(!response.changed);
    assert_eq!(text, "abcd", "ctrl+A must not insert 'A'");
    assert_eq!(ui.text_selection("field"), Some((0, 4)));
    let response = frame_single(&mut ui, &mut font, ctrl_char('c'), &mut text);
    assert!(!response.changed);
    assert_eq!(ui.take_clipboard_writes(), vec!["abcd".to_owned()]);
    let response = frame_single(&mut ui, &mut font, ctrl_char('z'), &mut text);
    assert!(!response.changed);
    assert_eq!(text, "abcd", "other ctrl+char combos are ignored");

    // Ctrl+X cuts the selection into the clipboard write queue.
    let response = frame_single(&mut ui, &mut font, ctrl_char('X'), &mut text);
    assert!(response.changed);
    assert_eq!(text, "");
    assert_eq!(ui.text_selection("field"), None);
    assert_eq!(ui.take_clipboard_writes(), vec!["abcd".to_owned()]);

    // Ctrl+V pastes the host clipboard snapshot at the caret.
    let mut paste = UiInput::new();
    paste.clipboard = "中a".to_owned();
    paste.ctrl_down = true;
    paste.push_char('v');
    let response = frame_single(&mut ui, &mut font, paste, &mut text);
    assert!(response.changed);
    assert_eq!(text, "中a");
    assert_eq!(ui.text_selection("field"), None);

    // UiKey::Paste replaces the selection with the clipboard content.
    text = String::from("abcd");
    frame_single(&mut ui, &mut font, idle(), &mut text);
    frame_single(&mut ui, &mut font, key(UiKey::Home), &mut text);
    frame_single(&mut ui, &mut font, shift_key(UiKey::Right), &mut text);
    frame_single(&mut ui, &mut font, shift_key(UiKey::Right), &mut text);
    assert_eq!(ui.text_selection("field"), Some((0, 2)));
    let mut paste = UiInput::new();
    paste.clipboard = "XY".to_owned();
    paste.push_key(UiKey::Paste);
    let response = frame_single(&mut ui, &mut font, paste, &mut text);
    assert!(response.changed);
    assert_eq!(text, "XYcd");
    assert_eq!(ui.text_selection("field"), None);
    // Caret is right after the pasted text.
    let line = font.shape_line("XYcd", PX).unwrap();
    let caret = single_caret(&ui);
    assert!(
        approx(caret[0], INNER_X + cumulative_offsets(&line)[2], 1e-3),
        "{caret:?}"
    );

    // Ctrl+V via uppercase Char replaces a selection too.
    frame_single(&mut ui, &mut font, key(UiKey::SelectAll), &mut text);
    let mut paste = UiInput::new();
    paste.clipboard = "q".to_owned();
    paste.ctrl_down = true;
    paste.push_char('V');
    let response = frame_single(&mut ui, &mut font, paste, &mut text);
    assert!(response.changed);
    assert_eq!(text, "q");

    // Single-line paste drops CR/LF and other control characters.
    let mut paste = UiInput::new();
    paste.clipboard = "a\r\nb\nc\u{0007}".to_owned();
    paste.push_key(UiKey::Paste);
    let response = frame_single(&mut ui, &mut font, paste, &mut text);
    assert!(response.changed);
    assert_eq!(text, "qabc");

    // Pasting an empty clipboard is a no-op and keeps the selection.
    frame_single(&mut ui, &mut font, key(UiKey::SelectAll), &mut text);
    let response = frame_single(&mut ui, &mut font, key(UiKey::Paste), &mut text);
    assert!(!response.changed);
    assert_eq!(text, "qabc");
    assert_eq!(ui.text_selection("field"), Some((0, 4)));
}

#[test]
fn clipboard_writes_queue_multiple_copies_and_no_selection_is_noop() {
    let Some(mut font) = test_font() else {
        return;
    };
    let mut ui = Ui::new(WIDTH, HEIGHT, THEME);
    let mut text = String::from("abc");
    focus_single(&mut ui, &mut font, &mut text);

    // No selection: Copy/Cut do nothing.
    let response = frame_single(&mut ui, &mut font, key(UiKey::Copy), &mut text);
    assert!(!response.changed);
    let response = frame_single(&mut ui, &mut font, key(UiKey::Cut), &mut text);
    assert!(!response.changed);
    assert_eq!(text, "abc");
    assert!(ui.take_clipboard_writes().is_empty());

    // Two copy commands in one frame queue two writes in order.
    frame_single(&mut ui, &mut font, key(UiKey::SelectAll), &mut text);
    let mut two = UiInput::new();
    two.push_key(UiKey::Copy);
    two.push_key(UiKey::Copy);
    let response = frame_single(&mut ui, &mut font, two, &mut text);
    assert!(!response.changed);
    assert_eq!(text, "abc");
    assert_eq!(
        ui.take_clipboard_writes(),
        vec!["abc".to_owned(), "abc".to_owned()]
    );
    // The queue is not cleared by begin and survives until taken.
    frame_single(&mut ui, &mut font, key(UiKey::Copy), &mut text);
    frame_single(&mut ui, &mut font, idle(), &mut text);
    assert_eq!(ui.take_clipboard_writes(), vec!["abc".to_owned()]);
    assert!(ui.take_clipboard_writes().is_empty());
}

#[test]
fn mouse_click_drag_and_shift_click_selection() {
    let Some(mut font) = test_font() else {
        return;
    };
    let mut ui = Ui::new(WIDTH, HEIGHT, THEME);
    let mut text = String::from("abcdef");
    ui.begin(WIDTH, HEIGHT, idle(), THEME);
    ui.text_input_with_font("field", FIELD, &mut text, 0, &mut font, PX)
        .unwrap();

    let line = font.shape_line("abcdef", PX).unwrap();
    let offsets = cumulative_offsets(&line);
    let y = FIELD[1] + FIELD[3] * 0.5;
    let at = |index: usize| [INNER_X + offsets[index], y];

    // Click at boundary 2 focuses and places the caret there.
    ui.begin(WIDTH, HEIGHT, press(at(2)), THEME);
    let response = ui
        .text_input_with_font("field", FIELD, &mut text, 0, &mut font, PX)
        .unwrap();
    assert!(response.focused && response.pressed && !response.changed);
    assert_eq!(ui.text_selection("field"), None);
    let caret = single_caret(&ui);
    assert!(approx(caret[0], INNER_X + offsets[2], 1e-3), "{caret:?}");
    ui.begin(WIDTH, HEIGHT, release(at(2)), THEME);
    let response = ui
        .text_input_with_font("field", FIELD, &mut text, 0, &mut font, PX)
        .unwrap();
    assert!(response.clicked && response.focused && !response.changed);
    assert_eq!(text, "abcdef");

    // Press at 1 and drag to 4 selects characters 1..4 ("bcd").
    ui.begin(WIDTH, HEIGHT, press(at(1)), THEME);
    ui.text_input_with_font("field", FIELD, &mut text, 0, &mut font, PX)
        .unwrap();
    ui.begin(WIDTH, HEIGHT, drag(at(4)), THEME);
    let response = ui
        .text_input_with_font("field", FIELD, &mut text, 0, &mut font, PX)
        .unwrap();
    assert!(!response.changed);
    assert_eq!(ui.text_selection("field"), Some((1, 4)));
    let caret = single_caret(&ui);
    assert!(approx(caret[0], INNER_X + offsets[4], 1e-3), "{caret:?}");
    assert_eq!(selection_rects(&ui).len(), 1);
    ui.begin(WIDTH, HEIGHT, release(at(4)), THEME);
    ui.text_input_with_font("field", FIELD, &mut text, 0, &mut font, PX)
        .unwrap();
    assert_eq!(ui.text_selection("field"), Some((1, 4)));

    // Shift+click at 5 extends from the existing anchor 1 to 5.
    ui.begin(WIDTH, HEIGHT, shift_press(at(5)), THEME);
    ui.text_input_with_font("field", FIELD, &mut text, 0, &mut font, PX)
        .unwrap();
    assert_eq!(ui.text_selection("field"), Some((1, 5)));
    ui.begin(WIDTH, HEIGHT, shift_release(at(5)), THEME);
    ui.text_input_with_font("field", FIELD, &mut text, 0, &mut font, PX)
        .unwrap();
    assert_eq!(ui.text_selection("field"), Some((1, 5)));

    // A plain click collapses the selection and moves the caret.
    ui.begin(WIDTH, HEIGHT, press(at(0)), THEME);
    ui.text_input_with_font("field", FIELD, &mut text, 0, &mut font, PX)
        .unwrap();
    assert_eq!(ui.text_selection("field"), None);
    let caret = single_caret(&ui);
    assert!(approx(caret[0], INNER_X, 1e-3), "{caret:?}");
    ui.begin(WIDTH, HEIGHT, release(at(0)), THEME);
    ui.text_input_with_font("field", FIELD, &mut text, 0, &mut font, PX)
        .unwrap();
    assert_eq!(ui.text_selection("field"), None);
}

#[test]
fn drag_selection_clamps_outside_and_scrolls_caret_into_view() {
    let Some(mut font) = test_font() else {
        return;
    };
    let eight = "一二三四五六七八九十";
    let mut ui = Ui::new(WIDTH, HEIGHT, THEME);
    let mut text = String::new();
    ui.begin(WIDTH, HEIGHT, idle(), THEME);
    ui.text_input_with_font("field", NARROW, &mut text, 0, &mut font, PX)
        .unwrap();
    let y = NARROW[1] + NARROW[3] * 0.5;
    // Press inside the left padding focuses and starts a drag at cursor 0.
    ui.begin(WIDTH, HEIGHT, press([NARROW[0] + 1.0, y]), THEME);
    let response = ui
        .text_input_with_font("field", NARROW, &mut text, 0, &mut font, PX)
        .unwrap();
    assert!(response.focused && response.pressed);
    ui.begin(WIDTH, HEIGHT, release([NARROW[0] + 1.0, y]), THEME);
    ui.text_input_with_font("field", NARROW, &mut text, 0, &mut font, PX)
        .unwrap();
    // Type the text; the caret sits at the end, scrolled into view.
    let response = frame_narrow(&mut ui, &mut font, chars(eight), &mut text);
    assert!(response.changed);
    assert_eq!(text, eight);

    // Scroll back to the start so the press inside the left padding maps to
    // logical boundary 0.
    frame_narrow(&mut ui, &mut font, key(UiKey::Home), &mut text);
    let caret = single_caret(&ui);
    assert!(approx(caret[0], INNER_X, 1e-3), "{caret:?}");

    // Drag from boundary 0 to far outside the right edge: selects everything
    // and scrolls so the caret stays visible.
    let press_start = [NARROW[0] + 1.0, y];
    ui.begin(WIDTH, HEIGHT, press(press_start), THEME);
    ui.text_input_with_font("field", NARROW, &mut text, 0, &mut font, PX)
        .unwrap();
    ui.begin(WIDTH, HEIGHT, drag([300.0, y]), THEME);
    let response = ui
        .text_input_with_font("field", NARROW, &mut text, 0, &mut font, PX)
        .unwrap();
    assert!(!response.changed);
    assert_eq!(ui.text_selection("field"), Some((0, 10)));
    let clip = [INNER_X, NARROW[1], NARROW_INNER_W, NARROW[3]];
    let caret = single_caret(&ui);
    assert!(
        caret[0] >= clip[0] - 1e-3 && caret[2] <= clip[0] + clip[2] + 1e-3,
        "caret scrolled into view: {caret:?}"
    );
    for quad in glyph_quads(&ui) {
        assert!(
            quad[0] >= clip[0] - 1e-3
                && quad[2] <= clip[0] + clip[2] + 1e-3
                && quad[1] >= clip[1] - 1e-3
                && quad[3] <= clip[1] + clip[3] + 1e-3,
            "glyph {quad:?} escapes clip {clip:?}"
        );
    }
    // Drag far outside the left edge: the caret clamps to 0, the selection
    // collapses, and the scroll offset returns to the start.
    ui.begin(WIDTH, HEIGHT, drag([-200.0, y]), THEME);
    ui.text_input_with_font("field", NARROW, &mut text, 0, &mut font, PX)
        .unwrap();
    assert_eq!(ui.text_selection("field"), None);
    let caret = single_caret(&ui);
    assert!(approx(caret[0], clip[0], 1e-3), "{caret:?}");
    ui.begin(WIDTH, HEIGHT, release([-200.0, y]), THEME);
    ui.text_input_with_font("field", NARROW, &mut text, 0, &mut font, PX)
        .unwrap();
    assert_eq!(ui.text_selection("field"), None);
}

fn frame_narrow(ui: &mut Ui, font: &mut FontFace, input: UiInput, value: &mut String) -> Response {
    ui.begin(WIDTH, HEIGHT, input, THEME);
    ui.text_input_with_font("field", NARROW, value, 0, font, PX)
        .expect("narrow field draws")
}

#[test]
fn read_only_allows_selection_and_copy_but_rejects_edits() {
    let Some(mut font) = test_font() else {
        return;
    };
    let mut ui = Ui::new(WIDTH, HEIGHT, THEME);
    let mut text = String::from("abcd");
    focus_single(&mut ui, &mut font, &mut text);

    let draw_ro = |ui: &mut Ui, font: &mut FontFace, input: UiInput, value: &mut String| {
        ui.begin(WIDTH, HEIGHT, input, THEME);
        ui.with_read_only(true, |ui| {
            ui.text_input_with_font("field", FIELD, value, 0, font, PX)
        })
        .expect("read-only field draws")
    };

    // Selection and copy work in read-only mode.
    let response = draw_ro(&mut ui, &mut font, key(UiKey::SelectAll), &mut text);
    assert!(!response.changed && response.enabled && response.focused);
    assert_eq!(ui.text_selection("field"), Some((0, 4)));
    let response = draw_ro(&mut ui, &mut font, key(UiKey::Copy), &mut text);
    assert!(!response.changed);
    assert_eq!(ui.take_clipboard_writes(), vec!["abcd".to_owned()]);

    // Typing, IME, Backspace, Delete, Cut and Paste are all rejected.
    let response = draw_ro(&mut ui, &mut font, chars("x"), &mut text);
    assert!(!response.changed);
    let mut ime = UiInput::new();
    ime.push_ime_commit("中");
    ime.push_preedit("你");
    let response = draw_ro(&mut ui, &mut font, ime, &mut text);
    assert!(!response.changed);
    let response = draw_ro(&mut ui, &mut font, key(UiKey::Backspace), &mut text);
    assert!(!response.changed);
    let response = draw_ro(&mut ui, &mut font, key(UiKey::Delete), &mut text);
    assert!(!response.changed);
    let response = draw_ro(&mut ui, &mut font, ctrl_char('x'), &mut text);
    assert!(!response.changed);
    let mut paste = UiInput::new();
    paste.clipboard = "Z".to_owned();
    paste.push_key(UiKey::Paste);
    let response = draw_ro(&mut ui, &mut font, paste, &mut text);
    assert!(!response.changed);
    assert_eq!(text, "abcd");
    assert!(ui.take_clipboard_writes().is_empty());
    assert_eq!(ui.text_selection("field"), Some((0, 4)));

    // Navigation and Shift-selection still work.
    let response = draw_ro(&mut ui, &mut font, key(UiKey::Home), &mut text);
    assert!(!response.changed);
    assert_eq!(ui.text_selection("field"), None);
    let response = draw_ro(&mut ui, &mut font, shift_key(UiKey::Right), &mut text);
    assert!(!response.changed);
    assert_eq!(ui.text_selection("field"), Some((0, 1)));
    let response = draw_ro(&mut ui, &mut font, key(UiKey::Copy), &mut text);
    assert!(!response.changed);
    assert_eq!(ui.take_clipboard_writes(), vec!["a".to_owned()]);

    // Leaving read-only mode restores editing; the selection is replaced.
    let response = frame_single(&mut ui, &mut font, chars("Z"), &mut text);
    assert!(response.changed && response.enabled);
    assert_eq!(text, "Zbcd");
    assert_eq!(ui.text_selection("field"), None);
}

#[test]
fn disabled_widget_ignores_selection_copy_and_edits() {
    let Some(mut font) = test_font() else {
        return;
    };
    let mut ui = Ui::new(WIDTH, HEIGHT, THEME);
    let mut text = String::from("abcd");
    ui.begin(WIDTH, HEIGHT, idle(), THEME);
    ui.text_input_with_font("field", FIELD, &mut text, 0, &mut font, PX)
        .unwrap();

    let mut input = UiInput::new();
    input.push_key(UiKey::SelectAll);
    input.push_key(UiKey::Copy);
    input.push_key(UiKey::Backspace);
    input.push_char('x');
    ui.begin(WIDTH, HEIGHT, input, THEME);
    let response = ui
        .with_enabled(false, |ui| {
            ui.text_input_with_font("field", FIELD, &mut text, 0, &mut font, PX)
        })
        .unwrap();
    assert!(!response.enabled && !response.focused && !response.changed);
    assert!(!response.hovered);
    assert_eq!(text, "abcd");
    assert!(ui.take_clipboard_writes().is_empty());
    assert!(selection_rects(&ui).is_empty());
    assert!(accent_rects(&ui).is_empty());

    // Tab under a disabled scope does not focus the field.
    ui.begin(WIDTH, HEIGHT, key(UiKey::Tab), THEME);
    let response = ui
        .with_enabled(false, |ui| {
            ui.text_input_with_font("field", FIELD, &mut text, 0, &mut font, PX)
        })
        .unwrap();
    assert!(!response.focused && !response.enabled);
    assert!(!ui.has_text_focus());
}

#[test]
fn ime_commit_replaces_selection_and_preedit_is_display_only() {
    let Some(mut font) = test_font() else {
        return;
    };
    let mut ui = Ui::new(WIDTH, HEIGHT, THEME);
    let mut text = String::new();
    focus_single(&mut ui, &mut font, &mut text);
    let response = frame_single(&mut ui, &mut font, chars("abcd"), &mut text);
    assert!(response.changed);
    frame_single(&mut ui, &mut font, key(UiKey::Home), &mut text);
    frame_single(&mut ui, &mut font, shift_key(UiKey::Right), &mut text);
    frame_single(&mut ui, &mut font, shift_key(UiKey::Right), &mut text);
    assert_eq!(ui.text_selection("field"), Some((0, 2)));

    // Two commits in one frame replace the selection then append after it;
    // the preedit snapshot is drawn at the new caret but is not in the value.
    let mut input = UiInput::new();
    input.push_preedit("你");
    input.push_ime_commit("中");
    input.push_ime_commit("文");
    let response = frame_single(&mut ui, &mut font, input, &mut text);
    assert!(response.changed);
    assert_eq!(text, "中文cd");
    assert_eq!(ui.text_selection("field"), None);
    // Preedit underline + caret are the two accent flat quads; preedit glyphs
    // are accent textured glyphs.
    let accent = accent_rects(&ui);
    assert_eq!(accent.len(), 2, "{accent:?}");
    assert!(accent.iter().any(|rect| rect[3] - rect[1] <= 10.0));
    assert!(
        ui.canvas()
            .glyph_vertices()
            .iter()
            .any(|vertex| vertex.color == THEME.accent)
    );

    // Preedit alone never changes the value.
    let mut input = UiInput::new();
    input.push_preedit("好");
    let response = frame_single(&mut ui, &mut font, input, &mut text);
    assert!(!response.changed);
    assert_eq!(text, "中文cd");
    let caret = single_caret(&ui);
    assert!(approx(caret[1], FIELD_TEXT_Y, 1e-3), "{caret:?}");

    // Commits count against max_chars after the selection is removed.
    text = String::from("abcd");
    frame_single(&mut ui, &mut font, idle(), &mut text);
    frame_single(&mut ui, &mut font, key(UiKey::Home), &mut text);
    frame_single(&mut ui, &mut font, shift_key(UiKey::Right), &mut text);
    frame_single(&mut ui, &mut font, shift_key(UiKey::Right), &mut text);
    assert_eq!(ui.text_selection("field"), Some((0, 2)));
    let mut commit = UiInput::new();
    commit.push_ime_commit("甲乙丙");
    ui.begin(WIDTH, HEIGHT, commit, THEME);
    let response = ui
        .text_input_with_font("field", FIELD, &mut text, 4, &mut font, PX)
        .unwrap();
    assert!(response.changed);
    // Removing the two selected characters left room for two committed ones.
    assert_eq!(text, "甲乙cd");
    assert_eq!(text.chars().count(), 4);
}

#[test]
fn selection_highlight_uses_translucent_accent_and_keeps_caret_at_end() {
    let Some(mut font) = test_font() else {
        return;
    };
    let mut ui = Ui::new(WIDTH, HEIGHT, THEME);
    let mut text = String::new();
    focus_single(&mut ui, &mut font, &mut text);
    // Empty focused field: only the caret is accent-colored, no selection.
    assert_eq!(accent_rects(&ui).len(), 1);
    assert!(selection_rects(&ui).is_empty());

    frame_single(&mut ui, &mut font, chars("abcd"), &mut text);
    let line = font.shape_line("abcd", PX).unwrap();
    let offsets = cumulative_offsets(&line);
    frame_single(&mut ui, &mut font, key(UiKey::Home), &mut text);
    frame_single(&mut ui, &mut font, shift_key(UiKey::Right), &mut text);
    frame_single(&mut ui, &mut font, shift_key(UiKey::Right), &mut text);
    assert_eq!(ui.text_selection("field"), Some((0, 2)));

    // One merged highlight rectangle covering "ab" in translucent accent.
    let selection = selection_rects(&ui);
    assert_eq!(selection.len(), 1, "{selection:?}");
    let rect = selection[0];
    assert!(approx(rect[0], INNER_X, 1e-3), "{rect:?}");
    assert!(approx(rect[2], INNER_X + offsets[2], 1e-3), "{rect:?}");
    assert!(approx(rect[1], FIELD_TEXT_Y, 1e-3), "{rect:?}");
    assert!(approx(rect[3] - rect[1], LINE_HEIGHT, 1e-3), "{rect:?}");
    let expected_color = selection_color();
    assert!(expected_color[3] < THEME.accent[3]);
    assert!(
        flat_quads(ui.vertices())
            .iter()
            .any(|(_, color)| *color == expected_color)
    );

    // The caret stays at the selection end (cursor) and is still the only
    // accent-colored flat quad.
    let caret = single_caret(&ui);
    assert!(approx(caret[0], INNER_X + offsets[2], 1e-3), "{caret:?}");
    assert_eq!(accent_rects(&ui).len(), 1);

    // Ctrl+A selects everything; the caret moves to the end of the text.
    frame_single(&mut ui, &mut font, ctrl_char('a'), &mut text);
    assert_eq!(ui.text_selection("field"), Some((0, 4)));
    let selection = selection_rects(&ui);
    assert_eq!(selection.len(), 1, "{selection:?}");
    assert!(approx(selection[0][0], INNER_X, 1e-3));
    assert!(approx(selection[0][2], INNER_X + offsets[4], 1e-3));
    let caret = single_caret(&ui);
    assert!(approx(caret[0], INNER_X + offsets[4], 1e-3), "{caret:?}");
}

// ---------------------------------------------------------------------------
// 2. Multi-line text area
// ---------------------------------------------------------------------------

#[test]
fn text_area_enter_backspace_and_delete_across_lines() {
    let Some(mut font) = test_font() else {
        return;
    };
    let mut ui = Ui::new(WIDTH, HEIGHT, THEME);
    let mut text = String::new();
    focus_area(&mut ui, &mut font, &mut text);

    let response = frame_area(&mut ui, &mut font, chars("ab"), &mut text, 0);
    assert!(response.changed);
    assert_eq!(text, "ab");
    let response = frame_area(&mut ui, &mut font, key(UiKey::Enter), &mut text, 0);
    assert!(response.changed);
    assert_eq!(text, "ab\n");
    let response = frame_area(&mut ui, &mut font, chars("cd"), &mut text, 0);
    assert!(response.changed);
    assert_eq!(text, "ab\ncd");

    // Backspace removes characters, then the newline joining the lines.
    let response = frame_area(&mut ui, &mut font, key(UiKey::Backspace), &mut text, 0);
    assert!(response.changed);
    assert_eq!(text, "ab\nc");
    let response = frame_area(&mut ui, &mut font, key(UiKey::Backspace), &mut text, 0);
    assert!(response.changed);
    assert_eq!(text, "ab\n");
    let response = frame_area(&mut ui, &mut font, key(UiKey::Backspace), &mut text, 0);
    assert!(response.changed);
    assert_eq!(text, "ab");
    let line = font.shape_line("ab", PX).unwrap();
    let caret = single_caret(&ui);
    assert!(
        approx(caret[0], AREA_INNER[0] + cumulative_offsets(&line)[2], 1e-3),
        "{caret:?}"
    );
    assert!(approx(caret[1], AREA_INNER[1], 1e-3), "{caret:?}");

    // Delete at the start removes the first character and reports changed.
    frame_area(&mut ui, &mut font, key(UiKey::Home), &mut text, 0);
    let response = frame_area(&mut ui, &mut font, key(UiKey::Delete), &mut text, 0);
    assert!(response.changed);
    assert_eq!(text, "b");
    let response = frame_area(&mut ui, &mut font, key(UiKey::Delete), &mut text, 0);
    assert!(response.changed);
    assert_eq!(text, "");
    let response = frame_area(&mut ui, &mut font, key(UiKey::Delete), &mut text, 0);
    assert!(!response.changed);
    let response = frame_area(&mut ui, &mut font, key(UiKey::Backspace), &mut text, 0);
    assert!(!response.changed);

    // Delete at the end of a line removes the newline and joins the next line.
    text = String::from("ab\ncd");
    frame_area(&mut ui, &mut font, idle(), &mut text, 0);
    let response = frame_area(&mut ui, &mut font, key(UiKey::End), &mut text, 0);
    assert!(!response.changed);
    let response = frame_area(&mut ui, &mut font, key(UiKey::Delete), &mut text, 0);
    assert!(response.changed);
    assert_eq!(text, "abcd");
    let line = font.shape_line("abcd", PX).unwrap();
    let caret = single_caret(&ui);
    assert!(
        approx(caret[0], AREA_INNER[0] + cumulative_offsets(&line)[2], 1e-3),
        "{caret:?}"
    );

    // Backspace at a line start removes the preceding newline.
    text = String::from("ab\ncd");
    frame_area(&mut ui, &mut font, idle(), &mut text, 0);
    // Move the caret to the end of the new value, then Home moves to the
    // start of line 2 (index 3).
    frame_area(&mut ui, &mut font, key(UiKey::SelectAll), &mut text, 0);
    frame_area(&mut ui, &mut font, key(UiKey::Right), &mut text, 0);
    frame_area(&mut ui, &mut font, key(UiKey::Home), &mut text, 0);
    let response = frame_area(&mut ui, &mut font, key(UiKey::Backspace), &mut text, 0);
    assert!(response.changed);
    assert_eq!(text, "abcd");
    // Enter ignores control characters not sent as Enter; '\n' as Char also
    // inserts a line break.
    let response = frame_area(&mut ui, &mut font, key(UiKey::End), &mut text, 0);
    assert!(!response.changed);
    let response = frame_area(&mut ui, &mut font, chars("\n"), &mut text, 0);
    assert!(response.changed);
    assert_eq!(text, "abcd\n");
    let response = frame_area(&mut ui, &mut font, key(UiKey::Enter), &mut text, 0);
    assert!(response.changed);
    assert_eq!(text, "abcd\n\n");
}

#[test]
fn text_area_soft_wraps_display_without_inserting_newlines() {
    let Some(mut font) = test_font() else {
        return;
    };
    let glyph = font.shape_line("一", PX).unwrap();
    let advance = glyph.glyphs[0].x_advance;
    let per_row = (AREA_INNER[2] / advance).floor() as usize;
    if per_row < 1 || per_row + 2 > 10 {
        eprintln!("skipping soft wrap test: unexpected CJK advance {advance}");
        return;
    }
    let total = per_row + 2;
    let source: String = "一二三四五六七八九十".chars().take(total).collect();

    let mut ui = Ui::new(WIDTH, HEIGHT, THEME);
    let mut text = String::new();
    focus_area(&mut ui, &mut font, &mut text);
    let response = frame_area(&mut ui, &mut font, chars(&source), &mut text, 0);
    assert!(response.changed);
    assert_eq!(text, source);
    assert!(!text.contains('\n'), "soft wrap must not edit the value");
    assert_eq!(text.chars().count(), total);

    // The logical text is displayed on two visual rows.
    let quads = glyph_quads(&ui);
    assert_eq!(quads.len(), total, "one quad per CJK glyph: {quads:?}");
    let row_boundary_y = AREA_INNER[1] + LINE_HEIGHT * 0.75;
    let row0 = quads.iter().filter(|quad| quad[1] < row_boundary_y).count();
    let row1 = quads.len() - row0;
    assert_eq!(row0, per_row, "first row holds {per_row} glyphs: {quads:?}");
    assert_eq!(row1, total - per_row);
    for quad in &quads {
        assert!(
            quad[0] >= AREA_INNER[0] - 1e-3
                && quad[2] <= AREA_INNER[0] + AREA_INNER[2] + 1e-3
                && quad[1] >= AREA_INNER[1] - 1e-3
                && quad[3] <= AREA_INNER[1] + AREA_INNER[3] + 1e-3,
            "{quad:?}"
        );
    }

    // Caret is on the second visual row after the wrapped tail.
    let caret = single_caret(&ui);
    assert!(
        approx(caret[1], AREA_INNER[1] + LINE_HEIGHT, 1e-2),
        "{caret:?}"
    );
    let tail = (total - per_row) as f32;
    assert!(
        approx(caret[0], AREA_INNER[0] + tail * advance, 0.1),
        "{caret:?}"
    );

    // Up moves to the first row, keeping the visual column where possible.
    let response = frame_area(&mut ui, &mut font, key(UiKey::Up), &mut text, 0);
    assert!(!response.changed);
    let caret = single_caret(&ui);
    assert!(approx(caret[1], AREA_INNER[1], 1e-2), "{caret:?}");
    // Up on the first row is a no-op; Down returns to the second row.
    let response = frame_area(&mut ui, &mut font, key(UiKey::Up), &mut text, 0);
    assert!(!response.changed);
    assert!(approx(single_caret(&ui)[1], AREA_INNER[1], 1e-2));
    let response = frame_area(&mut ui, &mut font, key(UiKey::Down), &mut text, 0);
    assert!(!response.changed);
    assert!(
        approx(single_caret(&ui)[1], AREA_INNER[1] + LINE_HEIGHT, 1e-2),
        "{:?}",
        single_caret(&ui)
    );
}

#[test]
fn text_area_up_down_keep_column_and_extend_selection() {
    let Some(mut font) = test_font() else {
        return;
    };
    let mut ui = Ui::new(WIDTH, HEIGHT, THEME);
    let mut text = String::from("一二三四五\n六七八九十");
    let advance = font.shape_line("一", PX).unwrap().glyphs[0].x_advance;
    focus_area(&mut ui, &mut font, &mut text);

    // Caret starts at the end of line 2 (second row).
    let caret = single_caret(&ui);
    assert!(
        approx(caret[1], AREA_INNER[1] + LINE_HEIGHT, 1e-2),
        "{caret:?}"
    );

    // Up keeps the visual column: end of line 1 -> index 5.
    let response = frame_area(&mut ui, &mut font, key(UiKey::Up), &mut text, 0);
    assert!(!response.changed);
    let caret = single_caret(&ui);
    assert!(approx(caret[1], AREA_INNER[1], 1e-2), "{caret:?}");
    assert!(
        approx(caret[0], AREA_INNER[0] + 5.0 * advance, 0.5),
        "{caret:?}"
    );

    // Typing inserts at that logical position (before the newline).
    let response = frame_area(&mut ui, &mut font, chars("X"), &mut text, 0);
    assert!(response.changed);
    assert_eq!(text, "一二三四五X\n六七八九十");
    assert_eq!(ui.text_selection("area"), None);

    // Down moves back to row 2; the column (past the end of the shorter line)
    // clamps to the end of line 2.
    let response = frame_area(&mut ui, &mut font, key(UiKey::Down), &mut text, 0);
    assert!(!response.changed);
    let response = frame_area(&mut ui, &mut font, chars("X"), &mut text, 0);
    assert!(response.changed);
    assert_eq!(text, "一二三四五X\n六七八九十X");

    // Shift+Up selects from the anchor at the end of line 2 to the same
    // visual column on line 1 (after the 'X' at index 6).
    let response = frame_area(&mut ui, &mut font, shift_key(UiKey::Up), &mut text, 0);
    assert!(!response.changed);
    assert_eq!(ui.text_selection("area"), Some((6, 13)));
    let caret = single_caret(&ui);
    assert!(approx(caret[1], AREA_INNER[1], 1e-2), "{caret:?}");
    assert!(
        caret[0] > AREA_INNER[0] + 5.0 * advance,
        "caret after 'X' on row 1: {caret:?}"
    );

    // Typing replaces the cross-line selection with a single character.
    let response = frame_area(&mut ui, &mut font, chars("Z"), &mut text, 0);
    assert!(response.changed);
    assert_eq!(text, "一二三四五XZ");
    assert_eq!(ui.text_selection("area"), None);
}

#[test]
fn text_area_home_end_cross_line_selection_and_multiline_clipboard() {
    let Some(mut font) = test_font() else {
        return;
    };
    let mut ui = Ui::new(WIDTH, HEIGHT, THEME);
    let mut text = String::from("ab\ncd\nef");
    focus_area(&mut ui, &mut font, &mut text);

    // End/Home operate on the caret's logical line.
    let response = frame_area(&mut ui, &mut font, key(UiKey::End), &mut text, 0);
    assert!(!response.changed);
    let response = frame_area(&mut ui, &mut font, key(UiKey::Home), &mut text, 0);
    assert!(!response.changed);
    let response = frame_area(&mut ui, &mut font, shift_key(UiKey::End), &mut text, 0);
    assert!(!response.changed);
    assert_eq!(ui.text_selection("area"), Some((6, 8)));

    // Copy pushes the selected logical text (no change, keeps selection).
    let response = frame_area(&mut ui, &mut font, key(UiKey::Copy), &mut text, 0);
    assert!(!response.changed);
    assert_eq!(ui.take_clipboard_writes(), vec!["ef".to_owned()]);
    assert_eq!(ui.text_selection("area"), Some((6, 8)));

    // Cut removes the selection and queues the same text.
    let response = frame_area(&mut ui, &mut font, ctrl_char('x'), &mut text, 0);
    assert!(response.changed);
    assert_eq!(text, "ab\ncd\n");
    assert_eq!(ui.take_clipboard_writes(), vec!["ef".to_owned()]);
    assert_eq!(ui.text_selection("area"), None);

    // Select-all + copy includes newlines.
    frame_area(&mut ui, &mut font, key(UiKey::SelectAll), &mut text, 0);
    assert_eq!(ui.text_selection("area"), Some((0, 6)));
    let response = frame_area(&mut ui, &mut font, key(UiKey::Copy), &mut text, 0);
    assert!(!response.changed);
    assert_eq!(ui.take_clipboard_writes(), vec!["ab\ncd\n".to_owned()]);

    // Paste replaces the whole selection; CRLF is normalized to LF.
    let mut paste = UiInput::new();
    paste.clipboard = "xy\r\nz".to_owned();
    paste.push_key(UiKey::Paste);
    let response = frame_area(&mut ui, &mut font, paste, &mut text, 0);
    assert!(response.changed);
    assert_eq!(text, "xy\nz");
    assert_eq!(ui.text_selection("area"), None);

    // Cutting a multi-line selection writes the exact multi-line text.
    frame_area(&mut ui, &mut font, key(UiKey::SelectAll), &mut text, 0);
    let response = frame_area(&mut ui, &mut font, key(UiKey::Cut), &mut text, 0);
    assert!(response.changed);
    assert_eq!(text, "");
    assert_eq!(ui.take_clipboard_writes(), vec!["xy\nz".to_owned()]);

    // Pasting multi-line text preserves line breaks.
    let mut paste = UiInput::new();
    paste.clipboard = "one\r\ntwo\rthree".to_owned();
    paste.push_key(UiKey::Paste);
    let response = frame_area(&mut ui, &mut font, paste, &mut text, 0);
    assert!(response.changed);
    assert_eq!(text, "one\ntwo\nthree");
    let response = frame_area(&mut ui, &mut font, key(UiKey::SelectAll), &mut text, 4);
    assert!(!response.changed);
}

#[test]
fn text_area_ime_preedit_on_caret_row_and_commit_replaces_selection() {
    let Some(mut font) = test_font() else {
        return;
    };
    let mut ui = Ui::new(WIDTH, HEIGHT, THEME);
    let mut text = String::from("ab\ncd");
    focus_area(&mut ui, &mut font, &mut text);

    // Select "cd" on line 2.
    frame_area(&mut ui, &mut font, key(UiKey::Home), &mut text, 0);
    frame_area(&mut ui, &mut font, shift_key(UiKey::End), &mut text, 0);
    assert_eq!(ui.text_selection("area"), Some((3, 5)));

    // A preedit plus commit: the commit replaces the selection; the preedit
    // is display-only and never enters the value.
    let mut input = UiInput::new();
    input.push_preedit("你");
    input.push_ime_commit("中文");
    let response = frame_area(&mut ui, &mut font, input, &mut text, 0);
    assert!(response.changed);
    assert_eq!(text, "ab\n中文");
    assert_eq!(ui.text_selection("area"), None);

    // Preedit alone: value unchanged, drawn on the caret row (row 1).
    let mut input = UiInput::new();
    input.push_preedit("好");
    let response = frame_area(&mut ui, &mut font, input, &mut text, 0);
    assert!(!response.changed);
    assert_eq!(text, "ab\n中文");
    let accent_flat = accent_rects(&ui);
    assert_eq!(
        accent_flat.len(),
        2,
        "caret + preedit underline: {accent_flat:?}"
    );
    let caret = single_caret(&ui);
    assert!(
        approx(caret[1], AREA_INNER[1] + LINE_HEIGHT, 1e-2),
        "{caret:?}"
    );
    assert!(
        accent_flat
            .iter()
            .any(|rect| rect[3] - rect[1] <= 10.0 && rect[1] >= AREA_INNER[1] + LINE_HEIGHT - 1.0),
        "{accent_flat:?}"
    );
    let accent_glyphs = glyph_rects_with_color(&ui, THEME.accent);
    assert!(!accent_glyphs.is_empty(), "preedit glyph is accent colored");
    for quad in &accent_glyphs {
        assert!(
            quad[1] >= AREA_INNER[1] + LINE_HEIGHT - 1.0
                && quad[3] <= AREA_INNER[1] + 2.0 * LINE_HEIGHT + 1e-2,
            "preedit glyph on row 1: {quad:?}"
        );
    }

    // Preedit on an empty trailing line: drawn on that row; committing
    // inserts the text there.
    text = String::from("ab\n");
    frame_area(&mut ui, &mut font, idle(), &mut text, 0);
    let mut input = UiInput::new();
    input.push_preedit("好");
    let response = frame_area(&mut ui, &mut font, input, &mut text, 0);
    assert!(!response.changed);
    assert_eq!(text, "ab\n");
    let accent_glyphs = glyph_rects_with_color(&ui, THEME.accent);
    assert!(!accent_glyphs.is_empty());
    for quad in &accent_glyphs {
        assert!(quad[1] >= AREA_INNER[1] + LINE_HEIGHT - 1.0, "{quad:?}");
    }
    let mut commit = UiInput::new();
    commit.push_ime_commit("你");
    let response = frame_area(&mut ui, &mut font, commit, &mut text, 0);
    assert!(response.changed);
    assert_eq!(text, "ab\n你");
}

#[test]
fn text_area_vertical_scroll_follows_caret_and_clips_rows() {
    let Some(mut font) = test_font() else {
        return;
    };
    let mut ui = Ui::new(WIDTH, HEIGHT, THEME);
    let mut text = String::from("L0\nL1\nL2\nL3\nL4");
    focus_area(&mut ui, &mut font, &mut text);

    // Five rows of 20 px in a 60 px viewport: caret on row 4 forces a 40 px
    // scroll offset so rows 2, 3 and 4 are visible.
    let caret = single_caret(&ui);
    assert!(
        approx(caret[1], AREA_INNER[1] + 4.0 * LINE_HEIGHT - 40.0, 1e-2),
        "{caret:?}"
    );
    let quads = glyph_quads(&ui);
    assert_eq!(
        quads.len(),
        3 * 2,
        "three visible rows of two chars: {quads:?}"
    );
    for quad in &quads {
        assert!(
            quad[1] >= AREA_INNER[1] - 1e-3
                && quad[3] <= AREA_INNER[1] + AREA_INNER[3] + 1e-3
                && quad[0] >= AREA_INNER[0] - 1e-3
                && quad[2] <= AREA_INNER[0] + AREA_INNER[2] + 1e-3,
            "glyph clipped to inner rect: {quad:?}"
        );
    }
    let visible_rows = |quads: &[[f32; 4]], scroll: f32| -> Vec<i64> {
        let mut rows: Vec<i64> = quads
            .iter()
            .map(|quad| {
                (((quad[1] + quad[3]) * 0.5 - AREA_INNER[1] + scroll) / LINE_HEIGHT).floor() as i64
            })
            .collect();
        rows.sort_unstable();
        rows.dedup();
        rows
    };
    assert_eq!(visible_rows(&quads, 40.0), vec![2, 3, 4]);

    // Moving up to the first row scrolls back to the top.
    for _ in 0..4 {
        let response = frame_area(&mut ui, &mut font, key(UiKey::Up), &mut text, 0);
        assert!(!response.changed);
    }
    assert_eq!(text, "L0\nL1\nL2\nL3\nL4");
    let caret = single_caret(&ui);
    assert!(approx(caret[1], AREA_INNER[1], 1e-2), "{caret:?}");
    let quads = glyph_quads(&ui);
    assert_eq!(quads.len(), 3 * 2, "{quads:?}");
    assert_eq!(visible_rows(&quads, 0.0), vec![0, 1, 2]);
}

#[test]
fn text_area_max_chars_read_only_and_disabled() {
    let Some(mut font) = test_font() else {
        return;
    };
    let mut ui = Ui::new(WIDTH, HEIGHT, THEME);
    let mut text = String::new();
    focus_area(&mut ui, &mut font, &mut text);

    // max_chars counts newlines too.
    assert!(frame_area(&mut ui, &mut font, chars("ab"), &mut text, 3).changed);
    let response = frame_area(&mut ui, &mut font, key(UiKey::Enter), &mut text, 3);
    assert!(response.changed);
    assert_eq!(text, "ab\n");
    let response = frame_area(&mut ui, &mut font, chars("c"), &mut text, 3);
    assert!(!response.changed);
    assert_eq!(text, "ab\n");
    let response = frame_area(&mut ui, &mut font, key(UiKey::Backspace), &mut text, 3);
    assert!(response.changed);
    assert_eq!(text, "ab");
    // Paste is truncated at a char boundary after replacing the selection.
    frame_area(&mut ui, &mut font, key(UiKey::SelectAll), &mut text, 3);
    let mut paste = UiInput::new();
    paste.clipboard = "12345".to_owned();
    paste.push_key(UiKey::Paste);
    let response = frame_area(&mut ui, &mut font, paste, &mut text, 3);
    assert!(response.changed);
    assert_eq!(text, "123");
    let response = frame_area(&mut ui, &mut font, key(UiKey::Enter), &mut text, 3);
    assert!(!response.changed);
    assert_eq!(text, "123");

    // Read-only: selection, navigation and copy work; all edits are rejected.
    text = String::from("ab\ncd");
    frame_area(&mut ui, &mut font, idle(), &mut text, 0);
    let draw_ro = |ui: &mut Ui, font: &mut FontFace, input: UiInput, value: &mut String| {
        ui.begin(WIDTH, HEIGHT, input, THEME);
        ui.with_read_only(true, |ui| {
            ui.text_area_with_font("area", AREA, value, 0, font, PX)
        })
        .expect("read-only area draws")
    };
    draw_ro(&mut ui, &mut font, key(UiKey::SelectAll), &mut text);
    assert_eq!(ui.text_selection("area"), Some((0, 5)));
    let response = draw_ro(&mut ui, &mut font, key(UiKey::Copy), &mut text);
    assert!(!response.changed);
    assert_eq!(ui.take_clipboard_writes(), vec!["ab\ncd".to_owned()]);
    let mut paste = UiInput::new();
    paste.clipboard = "Z".to_owned();
    paste.push_key(UiKey::Paste);
    for input in [
        chars("x"),
        key(UiKey::Enter),
        key(UiKey::Backspace),
        key(UiKey::Delete),
        key(UiKey::Cut),
        paste,
    ] {
        let response = draw_ro(&mut ui, &mut font, input, &mut text);
        assert!(!response.changed && response.enabled);
        assert_eq!(text, "ab\ncd");
    }
    assert!(ui.take_clipboard_writes().is_empty());
    // Home collapses to the start of the caret's line (line 2), Shift+End
    // selects the line's text and it can be copied.
    draw_ro(&mut ui, &mut font, key(UiKey::Home), &mut text);
    assert_eq!(ui.text_selection("area"), None);
    draw_ro(&mut ui, &mut font, shift_key(UiKey::End), &mut text);
    assert_eq!(ui.text_selection("area"), Some((3, 5)));
    draw_ro(&mut ui, &mut font, key(UiKey::Copy), &mut text);
    assert_eq!(ui.take_clipboard_writes(), vec!["cd".to_owned()]);

    // Disabled: no edits, no clipboard writes, no accent geometry. Focus is
    // dropped on the next frame once the registry no longer has an enabled
    // entry for the area.
    let mut input = UiInput::new();
    input.push_key(UiKey::SelectAll);
    input.push_key(UiKey::Copy);
    input.push_char('x');
    ui.begin(WIDTH, HEIGHT, input, THEME);
    let response = ui
        .with_enabled(false, |ui| {
            ui.text_area_with_font("area", AREA, &mut text, 0, &mut font, PX)
        })
        .unwrap();
    assert!(!response.enabled && !response.changed);
    assert_eq!(text, "ab\ncd");
    assert!(ui.take_clipboard_writes().is_empty());
    assert!(accent_rects(&ui).is_empty());
    assert!(selection_rects(&ui).is_empty());
    ui.begin(WIDTH, HEIGHT, idle(), THEME);
    let response = ui
        .with_enabled(false, |ui| {
            ui.text_area_with_font("area", AREA, &mut text, 0, &mut font, PX)
        })
        .unwrap();
    assert!(!response.enabled && !response.focused && !response.changed);
    assert!(!ui.has_text_focus());
}

// ---------------------------------------------------------------------------
// 3. Simplified bidi layout
// ---------------------------------------------------------------------------

fn run_texts(text: &str) -> Vec<(String, BidiDirection)> {
    layout_bidi_runs(text)
        .into_iter()
        .map(|run| (text[run.range.clone()].to_owned(), run.direction))
        .collect()
}

#[test]
fn bidi_runs_pure_ltr_and_rtl_strings() {
    assert_eq!(
        run_texts("abc"),
        vec![("abc".to_owned(), BidiDirection::Ltr)]
    );
    assert_eq!(
        run_texts("123 456"),
        vec![("123 456".to_owned(), BidiDirection::Ltr)]
    );
    assert_eq!(
        run_texts("abc 123"),
        vec![("abc 123".to_owned(), BidiDirection::Ltr)]
    );
    assert_eq!(
        run_texts("אבג"),
        vec![("אבג".to_owned(), BidiDirection::Rtl)]
    );
    assert_eq!(
        run_texts("مرحبا"),
        vec![("مرحبا".to_owned(), BidiDirection::Rtl)]
    );
    assert_eq!(lssmj_ui::bidi_base_direction("abc אבג"), BidiDirection::Ltr);
    assert_eq!(lssmj_ui::bidi_base_direction("אבג abc"), BidiDirection::Rtl);
    // Numbers are not strong characters: base falls back to the first letter.
    assert_eq!(lssmj_ui::bidi_base_direction("123"), BidiDirection::Ltr);
    assert_eq!(lssmj_ui::bidi_base_direction("123 אבג"), BidiDirection::Rtl);
    // Empty text has no runs and an LTR base direction.
    assert!(layout_bidi_runs("").is_empty());
    assert_eq!(lssmj_ui::bidi_base_direction(""), BidiDirection::Ltr);
}

#[test]
fn bidi_runs_mixed_ltr_rtl_ltr_and_neutral_resolution() {
    let text = "abc אבג def";
    assert_eq!(
        run_texts(text),
        vec![
            ("abc ".to_owned(), BidiDirection::Ltr),
            ("אבג".to_owned(), BidiDirection::Rtl),
            (" def".to_owned(), BidiDirection::Ltr),
        ]
    );
    let runs = layout_bidi_runs(text);
    // Runs partition the string on UTF-8 character boundaries.
    let mut covered: Vec<std::ops::Range<usize>> =
        runs.iter().map(|run| run.range.clone()).collect();
    covered.sort_by_key(|range| range.start);
    assert_eq!(covered.first().unwrap().start, 0);
    assert_eq!(covered.last().unwrap().end, text.len());
    for pair in covered.windows(2) {
        assert_eq!(pair[0].end, pair[1].start);
        assert!(text.is_char_boundary(pair[0].end));
    }

    // Punctuation and spaces between equal strong directions join that run.
    assert_eq!(
        run_texts("abc, def"),
        vec![("abc, def".to_owned(), BidiDirection::Ltr)]
    );
    assert_eq!(
        run_texts("אבג, דהו"),
        vec![("אבג, דהו".to_owned(), BidiDirection::Rtl)]
    );
    // A neutral between opposite directions takes the LTR base direction.
    assert_eq!(
        run_texts("abc - אבג"),
        vec![
            ("abc - ".to_owned(), BidiDirection::Ltr),
            ("אבג".to_owned(), BidiDirection::Rtl),
        ]
    );
    // Digits inside left-to-right text stay part of the LTR run.
    assert_eq!(
        run_texts("abc 123 def"),
        vec![("abc 123 def".to_owned(), BidiDirection::Ltr)]
    );
}

#[test]
fn bidi_runs_rtl_base_with_latin_numbers_and_arabic_digits() {
    // RTL base: runs are reversed into visual left-to-right order.
    let text = "אבג abc";
    assert_eq!(
        run_texts(text),
        vec![
            ("abc".to_owned(), BidiDirection::Ltr),
            ("אבג ".to_owned(), BidiDirection::Rtl),
        ]
    );

    // RTL base with Latin digits: the number stays LTR, keeps its digit order
    // and is placed to the left of the RTL text.
    let digits = "אבג 123";
    let runs = layout_bidi_runs(digits);
    assert_eq!(
        run_texts(digits),
        vec![
            ("123".to_owned(), BidiDirection::Ltr),
            ("אבג ".to_owned(), BidiDirection::Rtl),
        ]
    );
    assert_eq!(&digits[runs[0].range.clone()], "123");
    assert_eq!(
        runs[0].range.clone().collect::<Vec<usize>>(),
        (runs[0].range.start..runs[0].range.end).collect::<Vec<usize>>()
    );

    // Arabic-Indic digits (U+0660..=U+0669) are numbers, not RTL letters:
    // they form an LTR run and keep their logical order.
    let arabic = "رقم ١٢٣";
    assert_eq!(lssmj_ui::bidi_base_direction(arabic), BidiDirection::Rtl);
    let runs = layout_bidi_runs(arabic);
    assert_eq!(
        run_texts(arabic),
        vec![
            ("١٢٣".to_owned(), BidiDirection::Ltr),
            ("رقم ".to_owned(), BidiDirection::Rtl),
        ]
    );
    assert_eq!(&arabic[runs[0].range.clone()], "١٢٣");

    // "א 123 abc" in an RTL paragraph: the Latin run and the number stay
    // left-to-right; the space between the number and Latin text joins them,
    // while the space after א joins the RTL run.
    let mixed_rtl = "א 123 abc";
    assert_eq!(lssmj_ui::bidi_base_direction(mixed_rtl), BidiDirection::Rtl);
    assert_eq!(
        run_texts(mixed_rtl),
        vec![
            ("123 abc".to_owned(), BidiDirection::Ltr),
            ("א ".to_owned(), BidiDirection::Rtl),
        ]
    );

    // Digits only: no strong character, so the base is LTR and the whole
    // string is one LTR run.
    assert_eq!(
        run_texts("١٢٣ 456"),
        vec![("١٢٣ 456".to_owned(), BidiDirection::Ltr)]
    );
}

#[test]
fn bidi_shaping_orders_rtl_glyphs_visually_and_renders_on_canvas() {
    let Some(mut font) = rtl_font() else {
        return;
    };
    let alef = font.shape_line("א", PX).unwrap().glyphs[0].glyph_id;
    let bet = font.shape_line("ב", PX).unwrap().glyphs[0].glyph_id;
    let gimel = font.shape_line("ג", PX).unwrap().glyphs[0].glyph_id;
    assert!(alef != 0 && bet != 0 && gimel != 0);

    // Pure RTL line: glyphs are returned in visual left-to-right order, so
    // the logical first character (alef) comes last.
    let rtl = font.shape_line("אבג", PX).unwrap();
    assert_eq!(rtl.glyphs.len(), 3);
    assert_eq!(rtl.missing_glyphs, 0);
    let ids: Vec<u16> = rtl.glyphs.iter().map(|glyph| glyph.glyph_id).collect();
    assert_eq!(ids, vec![gimel, bet, alef]);
    assert!(rtl.width > 0.0);
    assert!(rtl.glyphs.iter().all(|glyph| glyph.x_advance > 0.0));

    // Mixed LTR + RTL + LTR keeps run positions and reverses only the RTL
    // run's glyphs internally.
    let mixed = font.shape_line("abc אבג def", PX).unwrap();
    let a = font.shape_line("a", PX).unwrap().glyphs[0].glyph_id;
    let b = font.shape_line("b", PX).unwrap().glyphs[0].glyph_id;
    let c = font.shape_line("c", PX).unwrap().glyphs[0].glyph_id;
    let d = font.shape_line("d", PX).unwrap().glyphs[0].glyph_id;
    let e = font.shape_line("e", PX).unwrap().glyphs[0].glyph_id;
    let f = font.shape_line("f", PX).unwrap().glyphs[0].glyph_id;
    let mixed_ids: Vec<u16> = mixed.glyphs.iter().map(|glyph| glyph.glyph_id).collect();
    assert_eq!(mixed_ids.len(), 11);
    assert_eq!(&mixed_ids[0..3], &[a, b, c]);
    assert_eq!(&mixed_ids[4..7], &[gimel, bet, alef]);
    assert_eq!(&mixed_ids[8..11], &[d, e, f]);

    // RTL base: Latin run moves to the left of the reversed RTL run.
    let rtl_base = font.shape_line("אבג abc", PX).unwrap();
    let rtl_ids: Vec<u16> = rtl_base.glyphs.iter().map(|glyph| glyph.glyph_id).collect();
    assert_eq!(rtl_ids.len(), 7);
    assert_eq!(&rtl_ids[0..3], &[a, b, c]);
    assert_eq!(&rtl_ids[4..7], &[gimel, bet, alef]);

    // Canvas unicode_text draws RTL text on the one glyph layer using the
    // shaped visual order.
    let color = [0.9, 0.8, 0.7, 1.0];
    let mut canvas = UiCanvas::new(200, 80);
    let size = canvas
        .unicode_text(10.0, 10.0, PX, color, "אבג", &mut font)
        .unwrap();
    assert!(approx(size[0], rtl.width, 1e-3));
    let quads = glyph_bounds(canvas.glyph_vertices());
    assert_eq!(quads.len(), 3);
    assert!(canvas.vertices().is_empty());
    for quad in &quads {
        assert!(quad[0] >= 10.0 - 1e-3 && quad[2] <= 10.0 + rtl.width + 1e-3);
    }

    // Wrapped rendering of a mixed paragraph keeps all glyph quads inside one
    // line and emits the one glyph layer.
    let mut wrapped_canvas = UiCanvas::new(400, 100);
    let height = wrapped_canvas
        .unicode_text_wrapped(10.0, 10.0, 380.0, PX, color, "abc אבג def", &mut font)
        .unwrap();
    assert!(approx(height, LINE_HEIGHT, 1e-3));
    let wrapped_quads = glyph_bounds(wrapped_canvas.glyph_vertices());
    assert_eq!(wrapped_quads.len(), 9, "3 Latin + 3 Hebrew + 3 Latin");
    assert_eq!(wrapped_canvas.glyph_vertices().len(), 9 * 6);
    // Quads are emitted in visual left-to-right order.
    let mut previous = f32::NEG_INFINITY;
    for quad in &wrapped_quads {
        assert!(
            quad[0] >= previous - 1e-2,
            "non-monotonic visual order: {wrapped_quads:?}"
        );
        previous = quad[0];
    }
}

#[test]
fn bidi_text_input_caret_click_and_editing_use_logical_indices() {
    let Some(mut font) = rtl_font() else {
        return;
    };
    let mut ui = Ui::new(WIDTH, HEIGHT, THEME);
    let mut text = String::new();
    focus_single(&mut ui, &mut font, &mut text);

    // Typing Hebrew stores logical order and shows the caret at the end of
    // the RTL run, which is its left edge on screen.
    let response = frame_single(&mut ui, &mut font, chars("אבג"), &mut text);
    assert!(response.changed);
    assert_eq!(text, "אבג");
    let line = font.shape_line("אבג", PX).unwrap();
    let caret = single_caret(&ui);
    assert!(approx(caret[0], INNER_X, 1e-3), "{caret:?}");
    assert!(approx(caret[1], FIELD_TEXT_Y, 1e-3), "{caret:?}");

    // Home moves the logical caret to 0, which is the right edge of the run.
    let response = frame_single(&mut ui, &mut font, key(UiKey::Home), &mut text);
    assert!(!response.changed);
    let caret = single_caret(&ui);
    assert!(approx(caret[0], INNER_X + line.width, 1e-3), "{caret:?}");

    // Right moves to logical index 1; its visual boundary is the left edge of
    // the first logical character's box (the last visual glyph).
    let response = frame_single(&mut ui, &mut font, key(UiKey::Right), &mut text);
    assert!(!response.changed);
    let caret = single_caret(&ui);
    let expected = INNER_X + line.width - line.glyphs[2].x_advance;
    assert!(approx(caret[0], expected, 1e-2), "{caret:?}");

    // Left back to 0, then insert ד at the logical start.
    frame_single(&mut ui, &mut font, key(UiKey::Left), &mut text);
    let response = frame_single(&mut ui, &mut font, chars("ד"), &mut text);
    assert!(response.changed);
    assert_eq!(text, "דאבג");
    // Backspace deletes the newly inserted logical character at index 0.
    let response = frame_single(&mut ui, &mut font, key(UiKey::Backspace), &mut text);
    assert!(response.changed);
    assert_eq!(text, "אבג");

    // Ctrl+A + Ctrl+C copies the logical string, not the visual glyph order.
    frame_single(&mut ui, &mut font, key(UiKey::SelectAll), &mut text);
    assert_eq!(ui.text_selection("field"), Some((0, 3)));
    let response = frame_single(&mut ui, &mut font, key(UiKey::Copy), &mut text);
    assert!(!response.changed);
    assert_eq!(ui.take_clipboard_writes(), vec!["אבג".to_owned()]);
    // Selection highlight of a pure RTL run is one contiguous span covering
    // the whole run.
    let selection = selection_rects(&ui);
    assert_eq!(selection.len(), 1, "{selection:?}");
    assert!(approx(selection[0][0], INNER_X, 1e-2), "{selection:?}");
    assert!(
        approx(selection[0][2], INNER_X + line.width, 1e-2),
        "{selection:?}"
    );

    // Mixed LTR base "abc אבג": clicking near the right edge of the text
    // lands at logical boundary 4 (the start of the RTL run).
    text = String::from("abc אבג");
    frame_single(&mut ui, &mut font, idle(), &mut text);
    let mixed = font.shape_line("abc אבג", PX).unwrap();
    let y = FIELD[1] + FIELD[3] * 0.5;
    let click_pos = [INNER_X + mixed.width - 0.5, y];
    ui.begin(WIDTH, HEIGHT, press(click_pos), THEME);
    ui.text_input_with_font("field", FIELD, &mut text, 0, &mut font, PX)
        .unwrap();
    ui.begin(WIDTH, HEIGHT, release(click_pos), THEME);
    ui.text_input_with_font("field", FIELD, &mut text, 0, &mut font, PX)
        .unwrap();
    // Typing inserts at the logical boundary between the space and א.
    let response = frame_single(&mut ui, &mut font, chars("X"), &mut text);
    assert!(response.changed);
    assert_eq!(text, "abc Xאבג");

    // Shift+Left selects the logical character before the caret ('X').
    frame_single(&mut ui, &mut font, shift_key(UiKey::Left), &mut text);
    assert_eq!(ui.text_selection("field"), Some((4, 5)));
    frame_single(&mut ui, &mut font, key(UiKey::Copy), &mut text);
    assert_eq!(ui.take_clipboard_writes(), vec!["X".to_owned()]);
}

#[test]
fn bidi_text_area_caret_click_and_selection_use_logical_indices() {
    let Some(mut font) = rtl_font() else {
        return;
    };
    let mut ui = Ui::new(WIDTH, HEIGHT, THEME);
    let mut text = String::new();
    focus_area(&mut ui, &mut font, &mut text);
    let response = frame_area(&mut ui, &mut font, chars("אבג"), &mut text, 0);
    assert!(response.changed);
    assert_eq!(text, "אבג");
    let line = font.shape_line("אבג", PX).unwrap();
    // Caret at the logical end is at the left edge of the RTL row.
    let caret = single_caret(&ui);
    assert!(approx(caret[0], AREA_INNER[0], 1e-3), "{caret:?}");
    assert!(approx(caret[1], AREA_INNER[1], 1e-3), "{caret:?}");
    // Home goes to the logical start: right edge of the RTL row.
    frame_area(&mut ui, &mut font, key(UiKey::Home), &mut text, 0);
    let caret = single_caret(&ui);
    assert!(
        approx(caret[0], AREA_INNER[0] + line.width, 1e-3),
        "{caret:?}"
    );
    // Typing inserts at the logical start.
    let response = frame_area(&mut ui, &mut font, chars("ד"), &mut text, 0);
    assert!(response.changed);
    assert_eq!(text, "דאבג");
    // Backspace deletes the logical character before the caret (ד).
    let response = frame_area(&mut ui, &mut font, key(UiKey::Backspace), &mut text, 0);
    assert!(response.changed);
    assert_eq!(text, "אבג");

    // Multi-line: a Hebrew second line keeps its own RTL direction and row.
    text = String::from("abc\nאבג");
    frame_area(&mut ui, &mut font, idle(), &mut text, 0);
    // Move the caret to the end of the new value (SelectAll + Right), then
    // Home moves to the start of line 2 (index 4).
    frame_area(&mut ui, &mut font, key(UiKey::SelectAll), &mut text, 0);
    frame_area(&mut ui, &mut font, key(UiKey::Right), &mut text, 0);
    frame_area(&mut ui, &mut font, key(UiKey::Home), &mut text, 0);
    let caret = single_caret(&ui);
    assert!(
        approx(caret[1], AREA_INNER[1] + LINE_HEIGHT, 1e-2),
        "{caret:?}"
    );
    assert!(
        approx(caret[0], AREA_INNER[0] + line.width, 1e-2),
        "{caret:?}"
    );
    // Shift+End selects the whole logical second line.
    frame_area(&mut ui, &mut font, shift_key(UiKey::End), &mut text, 0);
    assert_eq!(ui.text_selection("area"), Some((4, 7)));
    frame_area(&mut ui, &mut font, key(UiKey::Copy), &mut text, 0);
    assert_eq!(ui.take_clipboard_writes(), vec!["אבג".to_owned()]);
    // Cut removes the logical selection and keeps the first line.
    let response = frame_area(&mut ui, &mut font, key(UiKey::Cut), &mut text, 0);
    assert!(response.changed);
    assert_eq!(text, "abc\n");
}

#[test]
fn bidi_rich_text_and_wrapped_layout_reorder_lines_by_base_direction() {
    let Some(mut font) = rtl_font() else {
        return;
    };
    let red = [0.9, 0.1, 0.1, 1.0];
    let green = [0.1, 0.8, 0.2, 1.0];
    let blue = [0.1, 0.2, 0.9, 1.0];

    // LTR base paragraph: red "abc ", green "אבג", blue " def" appear left to
    // right in run order.
    let ltr_rich = RichText::new()
        .plain("abc ", red, 1.0)
        .plain("אבג", green, 1.0)
        .plain(" def", blue, 1.0);
    let mut ui = Ui::new(WIDTH, HEIGHT, THEME);
    ui.begin(WIDTH, HEIGHT, idle(), THEME);
    let response = ui
        .rich_text_with_font([5.0, 5.0, 300.0, 60.0], &ltr_rich, false, PX, &mut font)
        .unwrap();
    assert!(response.enabled);
    let red_quads = glyph_rects_with_color(&ui, red);
    let green_quads = glyph_rects_with_color(&ui, green);
    let blue_quads = glyph_rects_with_color(&ui, blue);
    assert_eq!(
        (red_quads.len(), green_quads.len(), blue_quads.len()),
        (3, 3, 3)
    );
    let max_right =
        |quads: &[[f32; 4]]| quads.iter().map(|q| q[2]).fold(f32::NEG_INFINITY, f32::max);
    let min_left = |quads: &[[f32; 4]]| quads.iter().map(|q| q[0]).fold(f32::INFINITY, f32::min);
    assert!(
        max_right(&red_quads) < min_left(&green_quads),
        "{red_quads:?} vs {green_quads:?}"
    );
    assert!(
        max_right(&green_quads) < min_left(&blue_quads),
        "{green_quads:?} vs {blue_quads:?}"
    );

    // RTL base paragraph "אבג abc": the Latin run moves to the left of the
    // RTL run even though it is logically last.
    let rtl_rich = RichText::new()
        .plain("אבג ", green, 1.0)
        .plain("abc", blue, 1.0);
    ui.begin(WIDTH, HEIGHT, idle(), THEME);
    ui.rich_text_with_font([5.0, 5.0, 300.0, 60.0], &rtl_rich, false, PX, &mut font)
        .unwrap();
    let green_quads = glyph_rects_with_color(&ui, green);
    let blue_quads = glyph_rects_with_color(&ui, blue);
    assert_eq!((green_quads.len(), blue_quads.len()), (3, 3));
    assert!(
        max_right(&blue_quads) < min_left(&green_quads),
        "LTR run must sit left of the RTL run: {blue_quads:?} vs {green_quads:?}"
    );

    // Wrapped layout splits paragraphs on logical text and reorders each
    // line; wrapping a RTL message keeps all glyphs and lines bounded.
    let lines = font.layout_wrapped("אבג דהו זחט", 40.0, PX).unwrap();
    assert!(lines.len() >= 2, "{lines:?}");
    for line in &lines {
        assert!(line.width <= 40.0 + 1e-3, "{line:?}");
        assert!(!line.glyphs.is_empty());
    }
    let measured = font.measure_wrapped("אבג דהו זחט", 40.0, PX).unwrap();
    assert!(approx(measured[1], lines.len() as f32 * LINE_HEIGHT, 1e-3));
}

// ---------------------------------------------------------------------------
// 4. Multi-font fallback and shared single atlas
// ---------------------------------------------------------------------------

#[test]
fn font_family_prefers_primary_and_falls_back_per_character() {
    let Some((primary_bytes, fallback_bytes)) = fallback_pair() else {
        return;
    };
    let mut solo = FontFace::from_bytes(primary_bytes.clone(), 0).unwrap();
    let solo_missing = solo.shape_line("A你", PX).unwrap();
    assert_eq!(solo_missing.missing_glyphs, 1, "primary lacks CJK");
    let solo_a = solo.shape_line("A", PX).unwrap().glyphs[0];

    let primary = FontFace::from_bytes(primary_bytes, 0).unwrap();
    let fallback = FontFace::from_bytes(fallback_bytes, 0).unwrap();
    let mut family = FontFamily::from_faces(primary, [fallback]);
    assert_eq!(family.face_count(), 2);
    assert_eq!(
        family.face_for_char('A'),
        0,
        "primary wins for shared chars"
    );
    assert_eq!(family.face_for_char('你'), 1, "fallback covers CJK");
    assert!(family.has_glyph('A') && family.has_glyph('你'));
    assert!(!family.has_glyph('\u{E000}'));

    let mixed = family.shape_line("A你", PX).unwrap();
    assert_eq!(mixed.glyphs.len(), 2);
    assert_eq!(
        mixed.missing_glyphs, 0,
        "fallback removes the missing glyph"
    );
    assert_eq!(mixed.glyphs[0].glyph_id, solo_a.glyph_id);
    assert_eq!(mixed.glyphs[0].uv, solo_a.uv);
    assert!(mixed.glyphs[1].glyph_id != 0);
    assert!(mixed.glyphs[1].size[0] > 0.0 && mixed.glyphs[1].size[1] > 0.0);
    assert!(mixed.width > solo_missing.width);
    assert!(approx(
        mixed.width,
        mixed
            .glyphs
            .iter()
            .map(|glyph| glyph.x_advance)
            .sum::<f32>(),
        1e-3
    ));
    assert_eq!(family.glyph_cache_len(), 2, "A and 你 are cached once each");

    // Fallback face also covers characters the primary has, but the primary
    // still wins for them; the fallback only supplies missing ones.
    let mixed2 = family.shape_line("A中A", PX).unwrap();
    assert_eq!(mixed2.missing_glyphs, 0);
    assert_eq!(mixed2.glyphs.len(), 3);
    assert_eq!(mixed2.glyphs[0].glyph_id, solo_a.glyph_id);
    assert_eq!(mixed2.glyphs[2].glyph_id, solo_a.glyph_id);
}

#[test]
fn font_family_shares_one_atlas_page_and_one_glyph_layer() {
    let Some((primary_bytes, fallback_bytes)) = fallback_pair() else {
        return;
    };
    // The fallback has a smaller page; the family uses the primary's page and
    // routes every fallback glyph into that single shared page.
    let primary = FontFace::from_bytes_with_page_size(primary_bytes.clone(), 0, 512).unwrap();
    let fallback = FontFace::from_bytes_with_page_size(fallback_bytes, 0, 256).unwrap();
    let mut family = FontFamily::from_faces(primary, [fallback]);
    assert_eq!(family.page_size(), 512);
    assert_eq!(family.face_count(), 2);

    let line = family.shape_line("A你", PX).unwrap();
    assert_eq!(line.missing_glyphs, 0);
    let atlas = family.glyph_atlas();
    assert_eq!((atlas.width, atlas.height), (512, 512));
    assert_eq!(atlas.pixels.len(), 512 * 512);
    assert!(atlas.version > 0);
    assert_eq!(family.glyph_cache_len(), 2, "both faces share one cache");

    // Both glyph slots are cached in the shared atlas with distinct,
    // non-overlapping UV rectangles and non-zero coverage in the page.
    let primary_id = line.glyphs[0].glyph_id;
    let fallback_id = line.glyphs[1].glyph_id;
    let primary_slot = family
        .glyph_slot_in(0, primary_id, PX)
        .expect("primary slot");
    let fallback_slot = family
        .glyph_slot_in(1, fallback_id, PX)
        .expect("fallback slot");
    assert_eq!(primary_slot.uv, line.glyphs[0].uv);
    assert_eq!(fallback_slot.uv, line.glyphs[1].uv);
    assert_ne!(primary_slot.uv, fallback_slot.uv);
    for slot in [primary_slot, fallback_slot] {
        assert!(slot.uv.iter().all(|value| (0.0..=1.0).contains(value)));
        assert!(slot.size[0] > 0.0 && slot.size[1] > 0.0);
        let u0 = (slot.uv[0] * 512.0).round() as usize;
        let v0 = (slot.uv[1] * 512.0).round() as usize;
        let u1 = (slot.uv[2] * 512.0).round() as usize;
        let v1 = (slot.uv[3] * 512.0).round() as usize;
        let mut covered = false;
        for v in v0..v1.min(512) {
            for u in u0..u1.min(512) {
                if atlas.pixels[v * 512 + u] > 0 {
                    covered = true;
                }
            }
        }
        assert!(
            covered,
            "coverage must exist in the shared page inside the slot"
        );
    }

    // The canvas emits the mixed text on its single glyph layer sampling the
    // shared 512 page snapshot.
    let mut canvas = UiCanvas::new(200, 80);
    let color = [1.0, 1.0, 1.0, 1.0];
    let size = canvas
        .unicode_text_with_family(5.0, 10.0, PX, color, "A你", &mut family)
        .unwrap();
    assert!(approx(size[0], line.width, 1e-3));
    assert!(canvas.vertices().is_empty(), "no second flat renderer");
    assert_eq!(canvas.glyph_vertices().len(), 2 * 6);
    let page = canvas.atlas_page().expect("shared atlas synced");
    assert_eq!((page.width, page.height), (512, 512));
    assert_eq!(page.version, family.atlas_version());
    assert_eq!(page.r8, family.glyph_atlas().pixels);
    // Both glyph quads sample the shared page and sit at their shaped pen
    // positions.
    let quads = glyph_bounds(canvas.glyph_vertices());
    assert_eq!(quads.len(), 2);
    let mut pen = 5.0f32;
    for (quad, glyph) in quads.iter().zip(line.glyphs.iter()) {
        let expected_left = pen + glyph.x_offset + glyph.left;
        assert!(
            approx(quad[0], expected_left, 1e-2),
            "{quad:?} vs {glyph:?}"
        );
        assert!(
            approx(quad[2] - quad[0], glyph.size[0], 1e-2),
            "{quad:?} vs {glyph:?}"
        );
        assert!(
            approx(
                quad[1],
                10.0 + line.ascent - glyph.y_offset - glyph.top,
                1e-2
            ),
            "{quad:?} vs {glyph:?}"
        );
        pen += glyph.x_advance;
    }
}

#[test]
fn font_family_missing_char_uses_deterministic_primary_tofu() {
    let Some((primary_bytes, fallback_bytes)) = fallback_pair() else {
        return;
    };
    let mut solo = FontFace::from_bytes_with_page_size(primary_bytes.clone(), 0, 512).unwrap();
    let solo_line = solo.shape_line("A\u{E000}", PX).unwrap();
    assert_eq!(solo_line.missing_glyphs, 1);
    assert_eq!(solo_line.glyphs[1].glyph_id, 0);

    let primary = FontFace::from_bytes_with_page_size(primary_bytes, 0, 512).unwrap();
    let fallback = FontFace::from_bytes_with_page_size(fallback_bytes, 0, 512).unwrap();
    let mut family = FontFamily::from_faces(primary, [fallback]);
    let first = family.shape_line("A\u{E000}", PX).unwrap();
    assert_eq!(first.missing_glyphs, 1, "neither face has U+E000");
    assert_eq!(first.glyphs[1].glyph_id, 0, "replacement is .notdef");
    assert_eq!(
        first.glyphs[1].uv, solo_line.glyphs[1].uv,
        "primary tofu slot"
    );
    let second = family.shape_line("A\u{E000}", PX).unwrap();
    assert_eq!(first, second, "missing-glyph layout is deterministic");
    let cache_len = family.glyph_cache_len();
    let version = family.atlas_version();
    let _ = family.shape_line("A\u{E000}\u{E000}", PX).unwrap();
    assert_eq!(family.glyph_cache_len(), cache_len, "tofu reused");
    assert_eq!(family.atlas_version(), version);
}

#[test]
fn font_family_wraps_measures_and_draws_mixed_languages() {
    let Some((primary_bytes, fallback_bytes)) = fallback_pair() else {
        return;
    };
    let primary = FontFace::from_bytes(primary_bytes, 0).unwrap();
    let fallback = FontFace::from_bytes(fallback_bytes, 0).unwrap();
    let mut family = FontFamily::from_faces(primary, [fallback]);
    let text = "Hello 你好世界 A1 B2";
    let lines = family.layout_wrapped(text, 80.0, PX).unwrap();
    assert!(lines.len() >= 2, "{lines:?}");
    for line in &lines {
        assert!(line.width <= 80.0 + 1e-3, "{line:?}");
        assert_eq!(line.missing_glyphs, 0);
        assert!(approx(line.line_height, LINE_HEIGHT, 1e-3));
    }
    let measured = family.measure_wrapped(text, 80.0, PX).unwrap();
    let widest = lines.iter().map(|line| line.width).fold(0.0, f32::max);
    assert!(approx(measured[0], widest, 1e-3), "{measured:?}");
    assert!(approx(measured[1], lines.len() as f32 * LINE_HEIGHT, 1e-3));
    // Newlines still break paragraphs.
    let paragraphs = family.layout_wrapped("A你\n好B", 10_000.0, PX).unwrap();
    assert_eq!(paragraphs.len(), 2);
    assert_eq!(paragraphs[0].glyphs.len(), 2);
    assert_eq!(paragraphs[1].glyphs.len(), 2);

    // Wrapped family rendering emits every glyph on the one glyph layer.
    let mut canvas = UiCanvas::new(300, 300);
    let color = [0.8, 0.9, 1.0, 1.0];
    let height = canvas
        .unicode_text_wrapped_with_family(10.0, 10.0, 80.0, PX, color, text, &mut family)
        .unwrap();
    assert!(approx(height, lines.len() as f32 * LINE_HEIGHT, 1e-3));
    let expected_quads: usize = lines
        .iter()
        .map(|line| {
            line.glyphs
                .iter()
                .filter(|glyph| glyph.size[0] > 0.0 && glyph.size[1] > 0.0)
                .count()
        })
        .sum();
    assert_eq!(canvas.glyph_vertices().len(), expected_quads * 6);
    assert!(canvas.vertices().is_empty());
    let page = canvas.atlas_page().unwrap();
    assert_eq!(page.version, family.atlas_version());
    assert_eq!(page.r8, family.glyph_atlas().pixels);
}

#[test]
fn font_family_single_face_matches_font_face_behavior() {
    let Some(bytes) = test_font_bytes() else {
        return;
    };
    let text = "Mixed 中文 text, 123.";
    let mut single = FontFace::from_bytes(bytes.clone(), 0).unwrap();
    let mut family = FontFamily::new(FontFace::from_bytes(bytes, 0).unwrap());
    assert_eq!(family.face_count(), 1);
    assert_eq!(family.face_for_char('你'), 0);
    assert!(family.has_glyph('你'));

    for (sample, px) in [(text, 18.0), ("你好，晶体！", 24.0)] {
        let a = single.shape_line(sample, px).unwrap();
        let b = family.shape_line(sample, px).unwrap();
        assert_eq!(a, b, "single-face family matches FontFace shaping");
        let wa = single.layout_wrapped(sample, 70.0, px).unwrap();
        let wb = family.layout_wrapped(sample, 70.0, px).unwrap();
        assert_eq!(wa, wb);
        assert_eq!(
            single.measure_wrapped(sample, 70.0, px).unwrap(),
            family.measure_wrapped(sample, 70.0, px).unwrap()
        );
    }
    let atlas_a = single.glyph_atlas();
    let atlas_b = family.glyph_atlas();
    assert_eq!(atlas_a.version, atlas_b.version);
    assert_eq!(atlas_a.pixels, atlas_b.pixels);
    assert_eq!(single.glyph_cache_len(), family.glyph_cache_len());
    assert_eq!(
        single.line_height(PX).unwrap(),
        family.line_height(PX).unwrap()
    );

    // Adding a fallback changes nothing for characters the primary covers.
    let Some((primary_bytes, fallback_bytes)) = fallback_pair() else {
        return;
    };
    let mut primary_only = FontFace::from_bytes(primary_bytes.clone(), 0).unwrap();
    let mut with_fallback = FontFamily::from_faces(
        FontFace::from_bytes(primary_bytes, 0).unwrap(),
        [FontFace::from_bytes(fallback_bytes, 0).unwrap()],
    );
    assert_eq!(
        primary_only.shape_line("Latin 123", PX).unwrap(),
        with_fallback.shape_line("Latin 123", PX).unwrap()
    );
}

#[test]
fn ui_family_widgets_edit_and_render_mixed_languages() {
    let Some((primary_bytes, fallback_bytes)) = fallback_pair() else {
        return;
    };
    let mut family = FontFamily::from_faces(
        FontFace::from_bytes(primary_bytes, 0).unwrap(),
        [FontFace::from_bytes(fallback_bytes, 0).unwrap()],
    );
    let mut ui = Ui::new(WIDTH, HEIGHT, THEME);
    let mut text = String::new();
    ui.begin(WIDTH, HEIGHT, idle(), THEME);
    ui.text_input_with_family("field", FIELD, &mut text, 0, &mut family, PX)
        .unwrap();
    ui.begin(WIDTH, HEIGHT, key(UiKey::Tab), THEME);
    let response = ui
        .text_input_with_family("field", FIELD, &mut text, 0, &mut family, PX)
        .unwrap();
    assert!(response.focused);
    ui.begin(WIDTH, HEIGHT, chars("A你b"), THEME);
    let response = ui
        .text_input_with_family("field", FIELD, &mut text, 0, &mut family, PX)
        .unwrap();
    assert!(response.changed);
    assert_eq!(text, "A你b");
    assert_eq!(glyph_quads(&ui).len(), 3, "A (primary), 你 (fallback), b");
    let page = ui.canvas().atlas_page().unwrap();
    assert_eq!(page.width, family.page_size());
    assert_eq!(page.version, family.atlas_version());
    assert_eq!(page.r8, family.glyph_atlas().pixels);

    // Text area with the family: multi-line editing and rendering.
    let mut area_text = String::new();
    ui.begin(WIDTH, HEIGHT, idle(), THEME);
    ui.text_area_with_family("area", AREA, &mut area_text, 0, &mut family, PX)
        .unwrap();
    ui.begin(WIDTH, HEIGHT, key(UiKey::Tab), THEME);
    let response = ui
        .text_area_with_family("area", AREA, &mut area_text, 0, &mut family, PX)
        .unwrap();
    assert!(response.focused);
    ui.begin(WIDTH, HEIGHT, chars("A你"), THEME);
    ui.text_area_with_family("area", AREA, &mut area_text, 0, &mut family, PX)
        .unwrap();
    ui.begin(WIDTH, HEIGHT, key(UiKey::Enter), THEME);
    ui.text_area_with_family("area", AREA, &mut area_text, 0, &mut family, PX)
        .unwrap();
    ui.begin(WIDTH, HEIGHT, chars("好B"), THEME);
    let response = ui
        .text_area_with_family("area", AREA, &mut area_text, 0, &mut family, PX)
        .unwrap();
    assert!(response.changed);
    assert_eq!(area_text, "A你\n好B");
    let quads = glyph_quads(&ui);
    assert_eq!(quads.len(), 4, "A, 你, 好, B on two rows");
    // Two rows of glyphs within the area's inner rect.
    let top_row = quads
        .iter()
        .filter(|quad| quad[1] < AREA_INNER[1] + LINE_HEIGHT * 0.75)
        .count();
    assert_eq!(top_row, 2);
    let page = ui.canvas().atlas_page().unwrap();
    assert_eq!(page.width, family.page_size());
    assert_eq!(page.r8, family.glyph_atlas().pixels);
}

#[test]
fn ui_label_and_rich_text_with_family_render_mixed_text() {
    let Some((primary_bytes, fallback_bytes)) = fallback_pair() else {
        return;
    };
    let mut family = FontFamily::from_faces(
        FontFace::from_bytes(primary_bytes, 0).unwrap(),
        [FontFace::from_bytes(fallback_bytes, 0).unwrap()],
    );
    let color = [0.95, 0.9, 0.8, 1.0];
    let mut ui = Ui::new(WIDTH, HEIGHT, THEME);
    ui.begin(WIDTH, HEIGHT, idle(), THEME);
    let rect = [10.0, 10.0, 160.0, 40.0];
    let response = ui
        .unicode_label_with_family(rect, "A你B", PX, color, &mut family)
        .expect("family label draws");
    assert!(response.enabled && !response.clicked);
    assert!(ui.canvas().vertices().is_empty());
    assert_eq!(ui.canvas().glyph_vertices().len(), 3 * 6);
    for vertex in ui.canvas().glyph_vertices() {
        assert_eq!(vertex.color, color);
        assert!(vertex.pos[0] >= rect[0] && vertex.pos[0] <= rect[0] + rect[2]);
        assert!(vertex.pos[1] >= rect[1] && vertex.pos[1] <= rect[1] + rect[3]);
    }
    assert_eq!(ui.canvas().atlas_page().unwrap().width, family.page_size());

    let green = [0.2, 0.9, 0.4, 1.0];
    let rich = RichText::new()
        .plain("A", color, 1.0)
        .plain("你", green, 1.0);
    ui.begin(WIDTH, HEIGHT, idle(), THEME);
    let response = ui
        .rich_text_with_family([10.0, 10.0, 160.0, 60.0], &rich, false, PX, &mut family)
        .expect("family rich text draws");
    assert!(response.enabled);
    assert!(ui.canvas().vertices().is_empty());
    let full_color = glyph_rects_with_color(&ui, color);
    let green_quads = glyph_rects_with_color(&ui, green);
    assert_eq!((full_color.len(), green_quads.len()), (1, 1));
    let center = |rect: &[f32; 4]| (rect[0] + rect[2]) * 0.5;
    assert!(
        center(&full_color[0]) < center(&green_quads[0]),
        "LTR 'A' precedes the CJK fallback glyph"
    );
    assert_eq!(
        ui.canvas().atlas_page().unwrap().version,
        family.atlas_version()
    );
}
