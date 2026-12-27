//! Headless tests for the UI toolkit. No window, GPU or clock is involved.

use lssmj_ui::{
    Align, ColumnLayout, Response, RowLayout, Theme, Ui, UiCanvas, UiInput, UiKey, UiVertex,
};

const THEME: Theme = Theme::DARK;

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

fn pointer_drag(pos: [f32; 2]) -> UiInput {
    let mut input = UiInput::new();
    input.at(pos);
    input.pointer_down = true;
    input
}

fn key_input(key: UiKey) -> UiInput {
    let mut input = UiInput::new();
    input.push_key(key);
    input
}

fn char_input(character: char) -> UiInput {
    let mut input = UiInput::new();
    input.push_char(character);
    input
}

fn draw_three_buttons(ui: &mut Ui) -> (Response, Response, Response) {
    let a = ui.button("a", [20.0, 20.0, 80.0, 24.0], "A");
    let b = ui.button("b", [20.0, 60.0, 80.0, 24.0], "B");
    let c = ui.button("c", [20.0, 100.0, 80.0, 24.0], "C");
    (a, b, c)
}

fn draw_three_buttons_with_disabled_middle(ui: &mut Ui) -> (Response, Response, Response) {
    let a = ui.button("a", [20.0, 20.0, 80.0, 24.0], "A");
    let b = ui.with_enabled(false, |ui| ui.button("b", [20.0, 60.0, 80.0, 24.0], "B"));
    let c = ui.button("c", [20.0, 100.0, 80.0, 24.0], "C");
    (a, b, c)
}

#[test]
fn input_helpers_track_pointer_level_and_clear_edges() {
    let mut input = UiInput::new();
    assert_eq!(input.pointer_pos, [0.0, 0.0]);
    input.press([1.0, 2.0]);
    assert!(input.pointer_down && input.pointer_pressed && !input.pointer_released);
    input.clear();
    assert!(input.pointer_down);
    assert!(!input.pointer_pressed && !input.pointer_released);
    assert_eq!(input.pointer_pos, [1.0, 2.0]);
    input.scroll(2.0);
    input.push_key(UiKey::Tab);
    input.push_char('x');
    assert_eq!(input.wheel, 2.0);
    assert_eq!(input.key_events, [UiKey::Tab, UiKey::Char('x')]);
    input.release([3.0, 4.0]);
    assert!(!input.pointer_down && input.pointer_released);
    assert_eq!(input.pointer_pos, [3.0, 4.0]);
}

#[test]
fn column_layout_pads_gaps_and_stretches() {
    let theme = Theme {
        padding: 10.0,
        gap: 5.0,
        ..THEME
    };
    let mut layout = ColumnLayout::new([0.0, 0.0, 100.0, 200.0], &theme);
    assert_eq!(layout.next(20.0), [10.0, 10.0, 80.0, 20.0]);
    assert_eq!(layout.next(30.0), [10.0, 35.0, 80.0, 30.0]);
    assert_eq!(layout.next_stretch(), [10.0, 70.0, 80.0, 120.0]);
    assert_eq!(layout.remaining(), [10.0, 190.0, 80.0, 0.0]);
    assert_eq!(layout.next_stretch(), [10.0, 190.0, 80.0, 0.0]);
}

#[test]
fn row_layout_pads_gaps_and_stretches() {
    let theme = Theme {
        padding: 10.0,
        gap: 5.0,
        ..THEME
    };
    let mut layout = RowLayout::new([0.0, 0.0, 200.0, 100.0], &theme);
    assert_eq!(layout.next(50.0), [10.0, 10.0, 50.0, 80.0]);
    assert_eq!(layout.next(40.0), [65.0, 10.0, 40.0, 80.0]);
    assert_eq!(layout.next_stretch(), [110.0, 10.0, 80.0, 80.0]);
    assert_eq!(layout.remaining(), [190.0, 10.0, 0.0, 80.0]);
    assert_eq!(layout.next_stretch(), [190.0, 10.0, 0.0, 80.0]);
}

#[test]
fn button_hover_press_and_release_click() {
    let rect = [20.0, 20.0, 100.0, 30.0];
    let mut ui = Ui::new(200, 120, THEME);

    ui.begin(200, 120, idle(), THEME);
    let first = ui.button("play", rect, "PLAY");
    assert!(!first.hovered && !first.focused);

    ui.begin(200, 120, pointer_at([30.0, 30.0]), THEME);
    let hover = ui.button("play", rect, "PLAY");
    assert!(hover.hovered && !hover.pressed && !hover.clicked);

    ui.begin(200, 120, pointer_press([30.0, 30.0]), THEME);
    let press = ui.button("play", rect, "PLAY");
    assert!(press.hovered && press.pressed && !press.clicked);
    assert!(press.focused && press.just_focused && press.enabled);

    ui.begin(200, 120, pointer_release([30.0, 30.0]), THEME);
    let release = ui.button("play", rect, "PLAY");
    assert!(release.hovered && !release.pressed && release.clicked);
    assert!(release.focused && !release.just_focused);

    ui.begin(200, 120, idle(), THEME);
    let after = ui.button("play", rect, "PLAY");
    assert!(!after.hovered && !after.clicked && after.focused);
}

#[test]
fn button_press_outside_cancels_click() {
    let rect = [20.0, 20.0, 100.0, 30.0];
    let mut ui = Ui::new(200, 160, THEME);

    ui.begin(200, 160, idle(), THEME);
    ui.button("ok", rect, "OK");

    ui.begin(200, 160, pointer_press([40.0, 40.0]), THEME);
    assert!(ui.button("ok", rect, "OK").pressed);

    ui.begin(200, 160, pointer_drag([180.0, 150.0]), THEME);
    let outside = ui.button("ok", rect, "OK");
    assert!(!outside.pressed && !outside.clicked);

    ui.begin(200, 160, pointer_drag([40.0, 40.0]), THEME);
    assert!(!ui.button("ok", rect, "OK").pressed);

    ui.begin(200, 160, pointer_release([40.0, 40.0]), THEME);
    assert!(!ui.button("ok", rect, "OK").clicked);

    ui.begin(200, 160, pointer_press([40.0, 40.0]), THEME);
    assert!(ui.button("ok", rect, "OK").pressed);
    ui.begin(200, 160, pointer_release([40.0, 40.0]), THEME);
    assert!(ui.button("ok", rect, "OK").clicked);
}

#[test]
fn tab_focus_order_wraps_and_enter_or_space_activates() {
    let mut ui = Ui::new(320, 240, THEME);

    ui.begin(320, 240, idle(), THEME);
    draw_three_buttons(&mut ui);

    ui.begin(320, 240, key_input(UiKey::Tab), THEME);
    let (a, b, c) = draw_three_buttons(&mut ui);
    assert!(a.focused && a.just_focused);
    assert!(!b.focused && !c.focused);

    ui.begin(320, 240, key_input(UiKey::Tab), THEME);
    let (a, b, c) = draw_three_buttons(&mut ui);
    assert!(!a.focused && !a.just_focused);
    assert!(b.focused && b.just_focused);
    assert!(!c.focused);

    ui.begin(320, 240, key_input(UiKey::Enter), THEME);
    let (a, b, c) = draw_three_buttons(&mut ui);
    assert!(b.clicked && b.focused && !b.just_focused);
    assert!(!a.clicked && !c.clicked);

    ui.begin(320, 240, key_input(UiKey::Tab), THEME);
    let (_, _, c) = draw_three_buttons(&mut ui);
    assert!(c.focused);

    ui.begin(320, 240, key_input(UiKey::Tab), THEME);
    let (a, b, c) = draw_three_buttons(&mut ui);
    assert!(a.focused && !b.focused && !c.focused);

    ui.begin(320, 240, key_input(UiKey::BackTab), THEME);
    let (_, _, c) = draw_three_buttons(&mut ui);
    assert!(c.focused);

    ui.begin(320, 240, char_input(' '), THEME);
    let (_, _, c) = draw_three_buttons(&mut ui);
    assert!(c.clicked && c.focused);
}

#[test]
fn tab_without_widgets_keeps_no_focus() {
    let mut ui = Ui::new(120, 80, THEME);
    ui.begin(120, 80, key_input(UiKey::Tab), THEME);
    assert!(!ui.has_focus());
    ui.begin(120, 80, key_input(UiKey::BackTab), THEME);
    assert!(!ui.has_focus());
}

#[test]
fn focus_drops_when_no_widgets_remain() {
    let rect = [20.0, 20.0, 100.0, 30.0];
    let mut ui = Ui::new(200, 120, THEME);

    ui.begin(200, 120, idle(), THEME);
    ui.button("b", rect, "B");
    ui.begin(200, 120, key_input(UiKey::Tab), THEME);
    assert!(ui.button("b", rect, "B").focused);
    assert!(ui.has_focus());

    // One empty frame still observes the previous frame's registry.
    ui.begin(200, 120, idle(), THEME);
    // The following frame has no registered widget and drops focus.
    ui.begin(200, 120, idle(), THEME);
    assert!(!ui.has_focus());
}

#[test]
fn clicking_blank_space_clears_focus() {
    let rect = [20.0, 20.0, 100.0, 30.0];
    let mut ui = Ui::new(320, 240, THEME);

    ui.begin(320, 240, idle(), THEME);
    ui.button("go", rect, "GO");
    ui.begin(320, 240, pointer_press([30.0, 30.0]), THEME);
    let press = ui.button("go", rect, "GO");
    assert!(press.focused && ui.has_focus());
    ui.begin(320, 240, pointer_release([30.0, 30.0]), THEME);
    assert!(ui.button("go", rect, "GO").clicked);

    ui.begin(320, 240, pointer_press([280.0, 200.0]), THEME);
    let blank = ui.button("go", rect, "GO");
    assert!(!blank.focused && !blank.pressed);
    assert!(!ui.has_focus());
    ui.begin(320, 240, pointer_release([280.0, 200.0]), THEME);
    assert!(!ui.button("go", rect, "GO").clicked);
}

#[test]
fn checkbox_toggles_by_click_and_keyboard() {
    let rect = [20.0, 20.0, 120.0, 24.0];
    let mut ui = Ui::new(240, 120, THEME);
    let mut checked = false;

    ui.begin(240, 120, idle(), THEME);
    ui.checkbox("check", rect, &mut checked, "ON");
    assert!(!checked);

    ui.begin(240, 120, pointer_press([30.0, 30.0]), THEME);
    let press = ui.checkbox("check", rect, &mut checked, "ON");
    assert!(press.pressed && press.focused && !checked);

    ui.begin(240, 120, pointer_release([30.0, 30.0]), THEME);
    let released = ui.checkbox("check", rect, &mut checked, "ON");
    assert!(released.clicked && released.changed && checked);

    ui.begin(240, 120, idle(), THEME);
    let settled = ui.checkbox("check", rect, &mut checked, "ON");
    assert!(!settled.clicked && !settled.changed && checked);

    ui.begin(240, 120, key_input(UiKey::Enter), THEME);
    let toggled = ui.checkbox("check", rect, &mut checked, "ON");
    assert!(toggled.clicked && toggled.changed && !checked);

    ui.begin(240, 120, char_input(' '), THEME);
    let spaced = ui.checkbox("check", rect, &mut checked, "ON");
    assert!(spaced.clicked && spaced.changed && checked);

    ui.begin(240, 120, idle(), THEME);
    let alias = ui.toggle("check", rect, &mut checked, "ON");
    assert!(!alias.changed && checked);
    assert!(!alias.clicked);
}

#[test]
fn slider_drag_is_captured_clamped_and_clickable() {
    let rect = [20.0, 20.0, 100.0, 30.0];
    let mut ui = Ui::new(240, 120, THEME);
    let mut value = 0.0_f32;

    ui.begin(240, 120, idle(), THEME);
    ui.slider("vol", rect, &mut value, 0.0, 100.0, "");

    ui.begin(240, 120, pointer_press([70.0, 35.0]), THEME);
    let press = ui.slider("vol", rect, &mut value, 0.0, 100.0, "");
    assert!(press.pressed && press.changed && press.focused && press.hovered);
    assert_eq!(value, 50.0);

    ui.begin(240, 120, pointer_drag([140.0, 35.0]), THEME);
    let drag = ui.slider("vol", rect, &mut value, 0.0, 100.0, "");
    assert!(drag.pressed && drag.changed && !drag.hovered);
    assert_eq!(value, 100.0);

    ui.begin(240, 120, pointer_release([170.0, 35.0]), THEME);
    let release = ui.slider("vol", rect, &mut value, 0.0, 100.0, "");
    assert!(release.clicked && !release.pressed);
    assert_eq!(value, 100.0);
}

#[test]
fn slider_keyboard_step_wheel_and_external_clamp() {
    let rect = [20.0, 20.0, 100.0, 30.0];
    let mut ui = Ui::new(240, 120, THEME);
    let mut value = 50.0_f32;

    // Register and click to focus the slider.
    ui.begin(240, 120, idle(), THEME);
    ui.slider("vol", rect, &mut value, 0.0, 100.0, "");
    ui.begin(240, 120, pointer_press([70.0, 35.0]), THEME);
    ui.slider("vol", rect, &mut value, 0.0, 100.0, "");
    ui.begin(240, 120, pointer_release([70.0, 35.0]), THEME);
    ui.slider("vol", rect, &mut value, 0.0, 100.0, "");
    assert_eq!(value, 50.0);

    ui.begin(240, 120, key_input(UiKey::Left), THEME);
    let left = ui.slider("vol", rect, &mut value, 0.0, 100.0, "");
    assert!(left.changed && left.focused);
    assert_eq!(value, 49.0);

    ui.begin(240, 120, key_input(UiKey::Up), THEME);
    assert!(ui.slider("vol", rect, &mut value, 0.0, 100.0, "").changed);
    assert_eq!(value, 50.0);

    ui.begin(240, 120, key_input(UiKey::Right), THEME);
    let at_max = ui.slider("vol", rect, &mut value, 0.0, 100.0, "");
    assert_eq!(value, 51.0);
    assert!(at_max.changed);

    let mut wheel = UiInput::new();
    wheel.at([70.0, 35.0]);
    wheel.scroll(-1.0);
    ui.begin(240, 120, wheel, THEME);
    let scrolled = ui.slider("vol", rect, &mut value, 0.0, 100.0, "");
    assert!(scrolled.hovered && scrolled.changed);
    assert_eq!(value, 50.0);

    value = 250.0;
    ui.begin(240, 120, idle(), THEME);
    let clamped = ui.slider("vol", rect, &mut value, 0.0, 100.0, "");
    assert!(clamped.changed && clamped.enabled);
    assert_eq!(value, 100.0);
}

#[test]
fn progress_clamps_value_deterministically() {
    let rect = [10.0, 10.0, 80.0, 20.0];
    let mut over = Ui::new(100, 60, THEME);
    over.begin(100, 60, idle(), THEME);
    let response = over.progress(rect, 2.0, "HP");
    let mut full = Ui::new(100, 60, THEME);
    full.begin(100, 60, idle(), THEME);
    full.progress(rect, 1.0, "HP");
    assert!(response.enabled && !over.canvas().is_empty());
    assert_eq!(over.canvas().vertices(), full.canvas().vertices());

    let mut under = Ui::new(100, 60, THEME);
    under.begin(100, 60, idle(), THEME);
    under.progress(rect, -3.0, "HP");
    let mut empty = Ui::new(100, 60, THEME);
    empty.begin(100, 60, idle(), THEME);
    empty.progress(rect, 0.0, "HP");
    assert_eq!(under.canvas().vertices(), empty.canvas().vertices());
}

#[test]
fn text_input_types_backspaces_and_ignores_non_ascii() {
    let rect = [20.0, 20.0, 140.0, 24.0];
    let mut ui = Ui::new(200, 120, THEME);
    let mut text = String::new();

    ui.begin(200, 120, idle(), THEME);
    ui.text_input("field", rect, &mut text, 0);
    ui.begin(200, 120, pointer_press([30.0, 30.0]), THEME);
    let press = ui.text_input("field", rect, &mut text, 0);
    assert!(press.focused && press.pressed && text.is_empty());
    ui.begin(200, 120, pointer_release([30.0, 30.0]), THEME);
    let released = ui.text_input("field", rect, &mut text, 0);
    assert!(released.clicked && released.focused);

    ui.begin(200, 120, char_input('H'), THEME);
    let typed = ui.text_input("field", rect, &mut text, 0);
    assert!(typed.changed && typed.enabled);
    assert_eq!(text, "H");

    ui.begin(200, 120, char_input('i'), THEME);
    assert!(ui.text_input("field", rect, &mut text, 0).changed);
    assert_eq!(text, "Hi");

    ui.begin(200, 120, key_input(UiKey::Backspace), THEME);
    let backspace = ui.text_input("field", rect, &mut text, 0);
    assert!(backspace.changed);
    assert_eq!(text, "H");

    ui.begin(200, 120, char_input('é'), THEME);
    let unicode = ui.text_input("field", rect, &mut text, 0);
    assert!(!unicode.changed);
    assert_eq!(text, "H");

    ui.begin(200, 120, char_input('\n'), THEME);
    let control = ui.text_input("field", rect, &mut text, 0);
    assert!(!control.changed);
    assert_eq!(text, "H");

    ui.begin(200, 120, char_input(' '), THEME);
    assert!(ui.text_input("field", rect, &mut text, 0).changed);
    assert_eq!(text, "H ");

    ui.begin(200, 120, key_input(UiKey::Enter), THEME);
    let enter = ui.text_input("field", rect, &mut text, 0);
    assert!(!enter.changed && !enter.clicked);
    assert_eq!(text, "H ");

    ui.begin(200, 120, key_input(UiKey::Escape), THEME);
    let escape = ui.text_input("field", rect, &mut text, 0);
    assert!(escape.focused);
    assert_eq!(text, "H ");

    ui.clear_focus();
    ui.begin(200, 120, char_input('x'), THEME);
    let unfocused = ui.text_input("field", rect, &mut text, 0);
    assert!(!unfocused.focused && !unfocused.changed);
    assert_eq!(text, "H ");
}

#[test]
fn text_input_honors_max_chars() {
    let rect = [20.0, 20.0, 140.0, 24.0];
    let mut ui = Ui::new(200, 120, THEME);
    let mut text = String::new();

    ui.begin(200, 120, idle(), THEME);
    ui.text_input("field", rect, &mut text, 3);
    ui.begin(200, 120, key_input(UiKey::Tab), THEME);
    assert!(ui.text_input("field", rect, &mut text, 3).focused);

    ui.begin(200, 120, char_input('A'), THEME);
    assert!(ui.text_input("field", rect, &mut text, 3).changed);
    ui.begin(200, 120, char_input('B'), THEME);
    assert!(ui.text_input("field", rect, &mut text, 3).changed);
    ui.begin(200, 120, char_input('C'), THEME);
    assert!(ui.text_input("field", rect, &mut text, 3).changed);
    assert_eq!(text, "ABC");

    ui.begin(200, 120, char_input('D'), THEME);
    let blocked = ui.text_input("field", rect, &mut text, 3);
    assert!(!blocked.changed);
    assert_eq!(text, "ABC");

    ui.begin(200, 120, char_input('中'), THEME);
    assert!(!ui.text_input("field", rect, &mut text, 3).changed);
    assert_eq!(text, "ABC");

    ui.begin(200, 120, key_input(UiKey::Backspace), THEME);
    assert!(ui.text_input("field", rect, &mut text, 3).changed);
    assert_eq!(text, "AB");
}

#[test]
fn focus_lost_clears_focus_and_in_flight_press() {
    let rect = [20.0, 20.0, 100.0, 30.0];
    let mut ui = Ui::new(240, 160, THEME);

    ui.begin(240, 160, idle(), THEME);
    ui.button("b", rect, "B");
    ui.begin(240, 160, pointer_press([30.0, 30.0]), THEME);
    assert!(ui.button("b", rect, "B").focused);

    let mut lost = UiInput::new();
    lost.focus_lost = true;
    lost.pointer_down = true;
    ui.begin(240, 160, lost, THEME);
    let lost_response = ui.button("b", rect, "B");
    assert!(!lost_response.focused && !lost_response.pressed && !lost_response.clicked);
    assert!(!ui.has_focus());

    ui.begin(240, 160, pointer_release([30.0, 30.0]), THEME);
    assert!(!ui.button("b", rect, "B").clicked);

    ui.begin(240, 160, key_input(UiKey::Tab), THEME);
    assert!(ui.button("b", rect, "B").focused);
}

#[test]
fn disabled_widgets_ignore_input_and_focus_skips_them() {
    let a_rect = [20.0, 20.0, 80.0, 24.0];
    let mut ui = Ui::new(320, 240, THEME);

    ui.begin(320, 240, idle(), THEME);
    draw_three_buttons_with_disabled_middle(&mut ui);

    ui.begin(320, 240, key_input(UiKey::Tab), THEME);
    let (a, b, c) = draw_three_buttons_with_disabled_middle(&mut ui);
    assert!(a.focused);
    assert!(!b.focused && !c.focused);

    ui.begin(320, 240, key_input(UiKey::Tab), THEME);
    let (a, b, c) = draw_three_buttons_with_disabled_middle(&mut ui);
    assert!(!a.focused && !b.focused && c.focused);

    ui.begin(320, 240, pointer_at([30.0, 70.0]), THEME);
    let (_, b, _) = draw_three_buttons_with_disabled_middle(&mut ui);
    assert!(!b.hovered);

    ui.begin(320, 240, pointer_press([30.0, 70.0]), THEME);
    let (a, b, c) = draw_three_buttons_with_disabled_middle(&mut ui);
    assert!(!b.hovered && !b.pressed && !b.enabled);
    assert!(!c.focused);
    assert!(!a.pressed);
    assert!(!ui.has_focus());

    ui.begin(320, 240, pointer_release([30.0, 70.0]), THEME);
    let (_, b, _) = draw_three_buttons_with_disabled_middle(&mut ui);
    assert!(!b.clicked);

    ui.set_enabled(false);
    assert!(!ui.is_enabled());
    ui.begin(320, 240, idle(), THEME);
    let global = ui.button("a", a_rect, "A");
    assert!(!global.enabled && !global.hovered && !global.focused);
    ui.set_enabled(true);
    ui.begin(320, 240, idle(), THEME);
    assert!(ui.button("a", a_rect, "A").enabled);
}

#[test]
fn overlapping_widgets_hit_the_topmost() {
    let rect = [20.0, 20.0, 100.0, 30.0];
    let mut ui = Ui::new(240, 120, THEME);

    ui.begin(240, 120, idle(), THEME);
    ui.button("lower", rect, "LOW");
    ui.button("upper", rect, "UP");

    ui.begin(240, 120, pointer_at([30.0, 30.0]), THEME);
    let lower = ui.button("lower", rect, "LOW");
    let upper = ui.button("upper", rect, "UP");
    assert!(!lower.hovered && upper.hovered);

    ui.begin(240, 120, pointer_press([30.0, 30.0]), THEME);
    let lower = ui.button("lower", rect, "LOW");
    let upper = ui.button("upper", rect, "UP");
    assert!(!lower.pressed && upper.pressed);
    assert!(!lower.focused && upper.focused);

    ui.begin(240, 120, pointer_release([30.0, 30.0]), THEME);
    let lower = ui.button("lower", rect, "LOW");
    let upper = ui.button("upper", rect, "UP");
    assert!(!lower.clicked && upper.clicked);
}

#[test]
fn canvas_api_is_unchanged_and_ui_draws() {
    let mut canvas = UiCanvas::new(80, 60);
    canvas.rect([5.0, 5.0, 20.0, 10.0], [1.0, 0.0, 0.0, 1.0]);
    canvas.outline([5.0, 20.0, 30.0, 10.0], [0.0, 1.0, 0.0, 1.0]);
    canvas.text(5.0, 35.0, 1.0, [0.0, 0.0, 1.0, 1.0], "OK");
    canvas.crosshair(40.0, 30.0, 5.0, 1.0, [1.0; 4]);
    assert!(!canvas.is_empty());
    assert_eq!(canvas.text_size("AB", 2.0), [32.0, 16.0]);
    assert_eq!(canvas.width(), 80.0);
    assert_eq!(canvas.height(), 60.0);
    for vertex in canvas.vertices() {
        assert!(vertex.pos[0] >= 0.0 && vertex.pos[0] <= 80.0);
        assert!(vertex.pos[1] >= 0.0 && vertex.pos[1] <= 60.0);
    }

    let mut ui = Ui::new(80, 60, THEME);
    ui.begin(80, 60, idle(), THEME);
    ui.panel([0.0, 0.0, 80.0, 60.0]);
    ui.label([4.0, 4.0, 60.0, 10.0], "HUD");
    assert!(!ui.canvas().is_empty());
    assert_eq!(ui.vertices().len(), ui.canvas().vertices().len());
    for vertex in ui.vertices() {
        assert!(vertex.pos[0] >= 0.0 && vertex.pos[0] <= 80.0);
        assert!(vertex.pos[1] >= 0.0 && vertex.pos[1] <= 60.0);
    }
}

fn render_showcase(ui: &mut Ui) -> Vec<UiVertex> {
    let mut toggled = false;
    let mut slider = 30.0_f32;
    let mut text = String::from("AB");
    ui.begin(200, 220, idle(), THEME);
    ui.panel([10.0, 10.0, 180.0, 200.0]);
    ui.label_aligned([18.0, 18.0, 160.0, 12.0], "TITLE", 1.0, Align::Right);
    ui.button("go", [18.0, 36.0, 100.0, 24.0], "GO");
    ui.checkbox("check", [18.0, 68.0, 120.0, 20.0], &mut toggled, "ON");
    ui.slider(
        "slide",
        [18.0, 96.0, 140.0, 20.0],
        &mut slider,
        0.0,
        100.0,
        "",
    );
    ui.progress([18.0, 124.0, 140.0, 14.0], 0.5, "HP");
    ui.text_input("name", [18.0, 146.0, 140.0, 20.0], &mut text, 8);
    ui.canvas().vertices().to_vec()
}

#[test]
fn drawing_is_deterministic_for_the_same_state() {
    let mut first = Ui::new(200, 220, THEME);
    let mut second = Ui::new(200, 220, THEME);
    let a = render_showcase(&mut first);
    let b = render_showcase(&mut second);
    assert!(!a.is_empty());
    assert_eq!(a, b);

    let c = render_showcase(&mut first);
    assert_eq!(a, c);
}

#[test]
fn first_frame_registry_lag_is_one_frame() {
    let rect = [20.0, 20.0, 100.0, 30.0];
    let mut ui = Ui::new(200, 120, THEME);

    // Pressing on the very first frame cannot hit a widget yet.
    ui.begin(200, 120, pointer_press([30.0, 30.0]), THEME);
    let first = ui.button("b", rect, "B");
    assert!(!first.hovered && !first.pressed && !ui.has_focus());

    // The release cannot click either because no press was captured.
    ui.begin(200, 120, pointer_release([30.0, 30.0]), THEME);
    let late = ui.button("b", rect, "B");
    assert!(!late.clicked && !late.focused);

    // From the next press on, the widget is interactive.
    ui.begin(200, 120, pointer_press([30.0, 30.0]), THEME);
    let second = ui.button("b", rect, "B");
    assert!(second.hovered && second.pressed && second.focused);

    ui.begin(200, 120, pointer_release([30.0, 30.0]), THEME);
    assert!(ui.button("b", rect, "B").clicked);
}
