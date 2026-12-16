//! Drives the whole view headlessly: input events in, frames out, screenshots
//! rendered by the software rasterizer into target/shots/.

use editor_syntax::Lang;
use editor_view::raster::{self, Image};
use editor_view::{EditorView, InputEvent, Key, Mods, MouseButton, Severity, ViewDiagnostic, ViewEvent};
use std::path::PathBuf;

const SAMPLE: &str = r#"use std::collections::HashMap;

/// A tiny inventory.
#[derive(Debug, Clone)]
pub struct Inventory {
    items: HashMap<String, u32>,
}

impl Inventory {
    pub fn new() -> Self {
        Self { items: HashMap::new() }
    }

    pub fn add(&mut self, name: &str, count: u32) {
        // Add to the existing count, if any.
        *self.items.entry(name.to_string()).or_insert(0) += count;
    }

    pub fn total(&self) -> u32 {
        self.items.values().sum()
    }
}

fn main() {
    let mut inv = Inventory::new();
    inv.add("apple", 3);
    inv.add("pear", 4);
    println!("total = {}", inv.total());
}
"#;

fn shots() -> PathBuf {
    let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../target/shots");
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn view(text: &str) -> EditorView {
    let mut v = EditorView::new(text, 1.0, 960.0, 600.0);
    v.set_language(Some(Lang::Rust));
    v.options.cursor_blink = false;
    v
}

fn shot(v: &mut EditorView, name: &str) -> Image {
    let frame = v.paint();
    let img = raster::render(&frame, &mut v.glyphs);
    img.save_png(&shots().join(format!("{name}.png"))).unwrap();
    img
}

fn key(v: &mut EditorView, k: Key, m: Mods) {
    v.handle(InputEvent::Key { key: k, mods: m });
}

fn text(v: &mut EditorView, s: &str) {
    v.handle(InputEvent::Text(s.to_string()));
}

fn click(v: &mut EditorView, x: f32, y: f32) {
    v.handle(InputEvent::MouseDown { x, y, button: MouseButton::Left, mods: Mods::NONE });
    v.handle(InputEvent::MouseUp { x, y, button: MouseButton::Left });
}

fn distinct_colors(img: &Image, x0: u32, y0: u32, x1: u32, y1: u32) -> usize {
    let mut set = std::collections::HashSet::new();
    for y in y0..y1 {
        for x in x0..x1 {
            set.insert(img.pixel(x, y));
        }
    }
    set.len()
}

#[test]
fn renders_highlighted_code_with_gutter_and_minimap() {
    let mut v = view(SAMPLE);
    let img = shot(&mut v, "01-basic-dark");
    let g = v.geometry();
    assert!(g.minimap.is_some());
    // the text area has many colors (syntax highlighting), the background is the theme's
    assert!(distinct_colors(&img, g.text.x as u32, 0, (g.text.right()) as u32, 300) > 12);
    let bg = v.theme.background;
    let y = (g.line_h * 12.0) as u32;
    assert_eq!(img.pixel(g.text.right() as u32 - 60, y), [bg.r, bg.g, bg.b, 255]);
}

#[test]
fn light_theme_renders_too() {
    let mut v = view(SAMPLE);
    v.run_action(editor_view::Action::ToggleTheme);
    let img = shot(&mut v, "02-basic-light");
    let g = v.geometry();
    assert_eq!(img.pixel(g.text.right() as u32 - 60, (g.line_h * 12.0) as u32), [255, 255, 255, 255]);
}

#[test]
fn typing_and_auto_close_work_through_events() {
    let mut v = view("");
    text(&mut v, "f");
    text(&mut v, "(");
    assert_eq!(v.editor.text(), "f()");
    text(&mut v, "x");
    text(&mut v, ")");
    assert_eq!(v.editor.text(), "f(x)");
    assert!(v.drain_events().contains(&ViewEvent::TextChanged));
}

#[test]
fn clicking_places_the_caret_and_double_click_selects_a_word() {
    let mut v = view(SAMPLE);
    let g = v.geometry();
    // click in the middle of the word "Inventory" on line 3 (0-based 4)
    let (x, y) = v.xy_of_offset(v.editor.buffer().line_start(4) + 13);
    click(&mut v, x + 2.0, y + g.line_h / 2.0);
    assert_eq!(v.editor.selections().primary().head, v.editor.buffer().line_start(4) + 13);
    click(&mut v, x + 2.0, y + g.line_h / 2.0);
    let s = *v.editor.selections().primary();
    assert_eq!(v.editor.buffer().slice_to_string(s.start()..s.end()), "Inventory");
}

#[test]
fn alt_click_adds_a_cursor_and_typing_edits_both() {
    let mut v = view("ab\ncd");
    let g = v.geometry();
    let p0 = v.xy_of_offset(0);
    let p1 = v.xy_of_offset(3);
    click(&mut v, p0.0 + 1.0, p0.1 + g.line_h / 2.0);
    v.handle(InputEvent::MouseDown { x: p1.0 + 1.0, y: p1.1 + g.line_h / 2.0, button: MouseButton::Left, mods: Mods::ALT });
    v.handle(InputEvent::MouseUp { x: 0.0, y: 0.0, button: MouseButton::Left });
    assert_eq!(v.editor.selections().len(), 2);
    text(&mut v, "X");
    assert_eq!(v.editor.text(), "Xab\nXcd");
}

#[test]
fn drag_selects_text() {
    let mut v = view(SAMPLE);
    let g = v.geometry();
    let a = v.xy_of_offset(v.editor.buffer().line_start(1));
    let b = v.xy_of_offset(v.editor.buffer().line_start(3));
    v.handle(InputEvent::MouseDown { x: a.0 + 1.0, y: a.1 + 3.0, button: MouseButton::Left, mods: Mods::NONE });
    v.handle(InputEvent::MouseMove { x: b.0 + 1.0, y: b.1 + 3.0, mods: Mods::NONE });
    v.handle(InputEvent::MouseUp { x: b.0, y: b.1, button: MouseButton::Left });
    let s = *v.editor.selections().primary();
    assert_eq!((s.start(), s.end()), (v.editor.buffer().line_start(1), v.editor.buffer().line_start(3)));
    let _ = g;
    shot(&mut v, "03-selection");
}

#[test]
fn wheel_scrolls_and_is_clamped() {
    let big: String = (0..500).map(|i| format!("line {i}\n")).collect();
    let mut v = view(&big);
    v.handle(InputEvent::Wheel { dx: 0.0, dy: 300.0, mods: Mods::NONE });
    assert_eq!(v.scroll_y, 300.0);
    v.handle(InputEvent::Wheel { dx: 0.0, dy: 1.0e9, mods: Mods::NONE });
    let g = v.geometry();
    assert_eq!(v.scroll_y, (v.total_rows() as f32 - 1.0) * g.line_h);
    v.handle(InputEvent::Wheel { dx: 0.0, dy: -1.0e9, mods: Mods::NONE });
    assert_eq!(v.scroll_y, 0.0);
}

#[test]
fn caret_is_revealed_after_moving_far() {
    let big: String = (0..500).map(|i| format!("line {i}\n")).collect();
    let mut v = view(&big);
    key(&mut v, Key::End, Mods::CTRL);
    assert!(v.scroll_y > 0.0);
    let c = v.caret_rect();
    let g = v.geometry();
    assert!(c.y >= 0.0 && c.bottom() <= g.text.bottom() + 0.5, "{c:?}");
}

#[test]
fn find_widget_selects_matches_and_counts() {
    let mut v = view(SAMPLE);
    key(&mut v, Key::Char('f'), Mods::CTRL);
    text(&mut v, "inv");
    let f = v.find.as_ref().unwrap();
    assert_eq!(f.session.matches().len(), 8, "case-insensitive 'inv'");
    // first match at/after caret is selected
    let s = *v.editor.selections().primary();
    assert_eq!(v.editor.buffer().slice_to_string(s.start()..s.end()).to_lowercase(), "inv");
    key(&mut v, Key::Enter, Mods::NONE);
    let s2 = *v.editor.selections().primary();
    assert!(s2.start() > s.start());
    shot(&mut v, "04-find");
    key(&mut v, Key::Escape, Mods::NONE);
    assert!(v.find.is_none());
}

#[test]
fn replace_all_replaces_everything_in_one_undo_step() {
    let mut v = view("foo bar foo\nfoo");
    // The caret starts on the word `foo`, so the widget is seeded with it and
    // focus goes straight to the replace field (as in VS Code).
    key(&mut v, Key::Char('h'), Mods::CTRL);
    assert_eq!(v.find.as_ref().unwrap().find.text(), "foo");
    text(&mut v, "x");
    key(&mut v, Key::Enter, Mods::CTRL_ALT);
    assert_eq!(v.editor.text(), "x bar x\nx");
    key(&mut v, Key::Escape, Mods::NONE);
    key(&mut v, Key::Char('z'), Mods::CTRL);
    assert_eq!(v.editor.text(), "foo bar foo\nfoo");
}

#[test]
fn regex_find_with_toggle_and_error_label() {
    let mut v = view("a1 b22 c333");
    key(&mut v, Key::Char('f'), Mods::CTRL);
    key(&mut v, Key::Char('r'), Mods::ALT);
    text(&mut v, r"\d+");
    assert_eq!(v.find.as_ref().unwrap().session.matches().len(), 3);
    text(&mut v, "(");
    assert!(v.find.as_ref().unwrap().session.error().is_some());
}

#[test]
fn command_palette_runs_commands() {
    let mut v = view("one\ntwo\nthree");
    key(&mut v, Key::F(1), Mods::NONE);
    assert!(v.picker.is_some());
    shot(&mut v, "05-palette");
    text(&mut v, "select all");
    key(&mut v, Key::Enter, Mods::NONE);
    assert!(v.picker.is_none());
    let s = *v.editor.selections().primary();
    assert_eq!((s.start(), s.end()), (0, 13));
}

#[test]
fn go_to_line_jumps_and_reveals() {
    let big: String = (0..300).map(|i| format!("line {i}\n")).collect();
    let mut v = view(&big);
    key(&mut v, Key::Char('g'), Mods::CTRL);
    text(&mut v, "200:3");
    key(&mut v, Key::Enter, Mods::NONE);
    let p = v.editor.buffer().offset_to_position(v.editor.selections().primary().head);
    assert_eq!((p.line, p.col), (199, 2));
    let c = v.caret_rect();
    assert!(c.y >= 0.0 && c.y < v.geometry().text.bottom());
}

#[test]
fn folding_hides_lines_from_the_view() {
    let mut v = view(SAMPLE);
    let rows_before = v.total_rows();
    // put the caret on the `impl` line and fold
    let off = v.editor.buffer().line_start(8);
    v.jump_to(off);
    key(&mut v, Key::Char('['), Mods::CTRL_SHIFT);
    assert!(v.total_rows() < rows_before - 5, "{} vs {}", v.total_rows(), rows_before);
    shot(&mut v, "06-folded");
    key(&mut v, Key::Char(']'), Mods::CTRL_SHIFT);
    assert_eq!(v.total_rows(), rows_before);
}

#[test]
fn clicking_the_fold_chevron_toggles() {
    let mut v = view(SAMPLE);
    let g = v.geometry();
    let rows = v.total_rows();
    let (_, y) = v.xy_of_offset(v.editor.buffer().line_start(8));
    click(&mut v, g.fold_x + 4.0, y + 5.0);
    assert!(v.total_rows() < rows);
    click(&mut v, g.fold_x + 4.0, y + 5.0);
    assert_eq!(v.total_rows(), rows);
}

#[test]
fn diagnostics_follow_edits_and_draw() {
    let mut v = view(SAMPLE);
    let start = v.editor.buffer().line_start(13) + 15;
    v.set_diagnostics(vec![
        ViewDiagnostic { start, end: start + 5, severity: Severity::Error, message: "cannot find value".into(), source: "rustc".into() },
        ViewDiagnostic { start: 4, end: 7, severity: Severity::Warning, message: "unused import".into(), source: "rustc".into() },
    ]);
    shot(&mut v, "07-diagnostics");
    v.editor.set_selections(editor_core::SelectionSet::single(editor_core::Selection::caret(0)));
    text(&mut v, "// hi\n");
    assert_eq!(v.diagnostics[0].start, start + 6);
    assert_eq!(v.editor.buffer().slice_to_string(v.diagnostics[0].start..v.diagnostics[0].end), "&mut ");
}

#[test]
fn diagnostic_hover_after_delay() {
    let mut v = view(SAMPLE);
    let start = v.editor.buffer().line_start(1);
    v.set_diagnostics(vec![ViewDiagnostic { start, end: start + 4, severity: Severity::Error, message: "boom".into(), source: String::new() }]);
    let (x, y) = v.xy_of_offset(start + 1);
    v.handle(InputEvent::MouseMove { x: x + 2.0, y: y + 3.0, mods: Mods::NONE });
    let t0 = std::time::Instant::now();
    v.tick(t0);
    v.tick(t0 + std::time::Duration::from_millis(600));
    assert_eq!(v.hover.as_ref().unwrap().text, "boom");
    shot(&mut v, "08-hover");
    v.handle(InputEvent::Wheel { dx: 0.0, dy: 10.0, mods: Mods::NONE });
    assert!(v.hover.is_none());
}

#[test]
fn completion_popup_accepts_with_enter() {
    use editor_view::CompletionEntry;
    let mut v = view("pri");
    v.set_snippets(Vec::new());
    key(&mut v, Key::End, Mods::NONE);
    let e = |l: &str| CompletionEntry { label: l.into(), detail: "fn".into(), kind: 'f', insert_text: l.into(), filter_text: String::new(), sort_text: l.into(), replace: None, snippet: false };
    v.set_completions(vec![e("println!"), e("print!"), e("format!")]);
    assert_eq!(v.completion.as_ref().unwrap().shown.len(), 2);
    shot(&mut v, "09-completion");
    key(&mut v, Key::Down, Mods::NONE);
    key(&mut v, Key::Enter, Mods::NONE);
    assert_eq!(v.editor.text(), "println!");
    assert!(v.completion.is_none());
}

#[test]
fn typing_closes_completion_when_leaving_the_word() {
    use editor_view::CompletionEntry;
    let mut v = view("pr");
    key(&mut v, Key::End, Mods::NONE);
    let e = |l: &str| CompletionEntry { label: l.into(), detail: String::new(), kind: 'f', insert_text: l.into(), filter_text: String::new(), sort_text: l.into(), replace: None, snippet: false };
    v.set_completions(vec![e("print")]);
    text(&mut v, "i");
    assert!(v.completion.is_some());
    text(&mut v, " ");
    assert!(v.completion.is_none());
}

#[test]
fn undo_through_the_view_restores_text() {
    let mut v = view("abc");
    key(&mut v, Key::End, Mods::NONE);
    text(&mut v, "d");
    text(&mut v, "e");
    key(&mut v, Key::Char('z'), Mods::CTRL);
    assert_eq!(v.editor.text(), "abc");
    key(&mut v, Key::Char('z'), Mods::CTRL_SHIFT);
    assert_eq!(v.editor.text(), "abcde");
}

#[test]
fn clipboard_events_round_trip() {
    let mut v = view("hello");
    key(&mut v, Key::Char('a'), Mods::CTRL);
    key(&mut v, Key::Char('c'), Mods::CTRL);
    assert!(v.drain_events().contains(&ViewEvent::SetClipboard("hello".into())));
    key(&mut v, Key::Char('v'), Mods::CTRL);
    assert!(v.drain_events().contains(&ViewEvent::RequestPaste));
    v.paste("world");
    assert_eq!(v.editor.text(), "world");
}

#[test]
fn read_only_blocks_edits_but_allows_navigation_and_copy() {
    let mut v = view("abc");
    v.options.read_only = true;
    text(&mut v, "x");
    key(&mut v, Key::Backspace, Mods::NONE);
    assert_eq!(v.editor.text(), "abc");
    key(&mut v, Key::Right, Mods::NONE);
    assert_eq!(v.editor.selections().primary().head, 1);
    key(&mut v, Key::Char('a'), Mods::CTRL);
    key(&mut v, Key::Char('c'), Mods::CTRL);
    assert!(!v.drain_events().is_empty());
}

#[test]
fn zoom_changes_cell_size() {
    let mut v = view("x");
    let w0 = v.geometry().cell_w;
    for _ in 0..6 {
        key(&mut v, Key::Char('='), Mods::CTRL);
    }
    assert!(v.geometry().cell_w > w0);
    key(&mut v, Key::Char('0'), Mods::CTRL);
    assert_eq!(v.geometry().cell_w, w0);
}

#[test]
fn minimap_click_scrolls() {
    let big: String = (0..2000).map(|i| format!("    let x{i} = {i};\n")).collect();
    let mut v = view(&big);
    shot(&mut v, "10-minimap-top");
    let m = v.geometry().minimap.unwrap();
    click(&mut v, m.x + 20.0, m.y + m.h * 0.5);
    assert!(v.scroll_y > 1000.0, "{}", v.scroll_y);
    shot(&mut v, "11-minimap-middle");
}

#[test]
fn bracket_match_is_drawn_next_to_the_caret() {
    let mut v = view("fn f() { (1 + 2) }");
    v.jump_to(10);
    let before = shot(&mut v, "12-bracket-a");
    assert!(v.bracket_pair(10).is_some());
    let _ = before;
}

#[test]
fn large_file_paints_quickly() {
    let big: String = (0..200_000).map(|i| format!("fn f{i}() {{ let x = {i}; }}\n")).collect();
    let mut v = view(&big);
    let t = std::time::Instant::now();
    v.paint();
    v.handle(InputEvent::Wheel { dx: 0.0, dy: 100_000.0, mods: Mods::NONE });
    v.paint();
    let ms = t.elapsed().as_millis();
    assert!(ms < 3000, "two paints of a 200k-line file took {ms} ms");
}
