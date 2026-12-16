//! Editing extras: find in selection, bracket colours, sticky scroll,
//! breadcrumbs, context menu, text drag and drop, snippets.

use editor_core::{Selection, SelectionSet};
use editor_syntax::Lang;
use editor_view::raster;
use editor_view::{EditorView, InputEvent, Key, Mods, MouseButton, ViewSymbol};
use std::path::PathBuf;

fn view(text: &str) -> EditorView {
    let mut v = EditorView::new(text, 1.0, 900.0, 500.0);
    v.set_language(Some(Lang::Rust));
    v.options.cursor_blink = false;
    v
}

fn key(v: &mut EditorView, k: Key, m: Mods) {
    v.handle(InputEvent::Key { key: k, mods: m });
}

fn text(v: &mut EditorView, s: &str) {
    v.handle(InputEvent::Text(s.to_string()));
}

fn select(v: &mut EditorView, a: usize, b: usize) {
    v.editor.set_selections(SelectionSet::single(Selection::new(a, b)));
}

fn match_count(v: &EditorView) -> usize {
    v.find.as_ref().map_or(0, |f| f.session.matches().len())
}

// ---- find in selection ------------------------------------------------------------

const FIND_SRC: &str = "foo 1\nfoo 2\nfoo 3\nfoo 4\n";

#[test]
fn find_in_selection_limits_matches_and_replace_all() {
    let mut v = view(FIND_SRC);
    select(&mut v, 6, 18); // lines 2 and 3 ("foo 2\nfoo 3\n")
    key(&mut v, Key::Char('h'), Mods::CTRL); // opens find+replace; multi-line selection becomes the scope
    assert!(v.find.as_ref().unwrap().session.scope.is_some(), "a multi-line selection scopes the search");
    text(&mut v, "foo");
    assert_eq!(match_count(&v), 2, "only the two lines inside the selection");
    // replace all stays inside the scope
    v.find.as_mut().unwrap().replace.set_text("bar");
    v.replace_all();
    assert_eq!(v.editor.text(), "foo 1\nbar 2\nbar 3\nfoo 4\n");
}

#[test]
fn alt_l_toggles_the_scope() {
    let mut v = view(FIND_SRC);
    key(&mut v, Key::Char('f'), Mods::CTRL);
    text(&mut v, "foo");
    assert_eq!(match_count(&v), 4);
    select(&mut v, 6, 11);
    v.focus = editor_view::view::Focus::Find;
    key(&mut v, Key::Char('l'), Mods::ALT);
    assert_eq!(match_count(&v), 1);
    key(&mut v, Key::Char('l'), Mods::ALT);
    assert_eq!(match_count(&v), 4, "toggling off lifts the restriction");
}

#[test]
fn the_scope_follows_edits() {
    let mut v = view(FIND_SRC);
    select(&mut v, 6, 18);
    key(&mut v, Key::Char('f'), Mods::CTRL);
    text(&mut v, "foo");
    // insert text above the scope: the scope shifts with it
    v.editor.set_selections(SelectionSet::single(Selection::caret(0)));
    v.focus = editor_view::view::Focus::Editor;
    text(&mut v, "xx\n");
    assert_eq!(match_count(&v), 2);
}

fn shot(v: &mut EditorView, name: &str) -> raster::Image {
    let frame = v.paint();
    let img = raster::render(&frame, &mut v.glyphs);
    let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../target/shots");
    std::fs::create_dir_all(&dir).unwrap();
    img.save_png(&dir.join(format!("{name}.png"))).unwrap();
    img
}

fn nested_source() -> String {
    let mut s = String::from("mod outer {\n    impl Thing {\n        pub fn work(&self) -> Vec<(u32, [u8; 2])> {\n");
    for i in 0..60 {
        s.push_str(&format!("            let v{i} = compute(({i}, [{i}, {i}]));\n"));
    }
    s.push_str("        }\n    }\n}\n\nfn after() {}\n");
    s
}

// ---- bracket colours ----------------------------------------------------------------

fn glyph_colors(v: &mut EditorView, ch: char) -> Vec<editor_view::Color> {
    let frame = v.paint();
    frame.layers.iter().flat_map(|l| l.items.iter()).filter_map(|it| match it {
        editor_view::Item::Glyph { ch: c, color, y, .. } if *c == ch && *y < 40.0 => Some(*color),
        _ => None,
    }).collect()
}

#[test]
fn nested_brackets_get_their_depth_colours() {
    let mut v = view("fn f() { ((x)) }\n");
    let th = v.theme.clone();
    // "fn f() { ((x)) }": '(' at depth 0 (params), then '{' depth 0, '(' depth 1, '(' depth 2
    let opens = glyph_colors(&mut v, '(');
    assert_eq!(opens, [th.bracket_colors[0], th.bracket_colors[1], th.bracket_colors[2]]);
    let closes = glyph_colors(&mut v, ')');
    assert_eq!(closes, [th.bracket_colors[0], th.bracket_colors[2], th.bracket_colors[1]], "partners share their opener's colour");
    shot(&mut v, "extras_brackets");
    // off: brackets use ordinary token colours again
    v.options.bracket_colors = false;
    v.set_language(Some(Lang::Rust));
    let plain = glyph_colors(&mut v, '(');
    assert!(plain.iter().all(|c| !th.bracket_colors.contains(c)), "{plain:?}");
}

#[test]
fn an_unmatched_bracket_is_flagged_red() {
    let mut v = view("fn f() { ) }\n");
    let th = v.theme.clone();
    assert_eq!(glyph_colors(&mut v, ')').last().copied(), Some(th.bracket_unmatched));
}

// ---- sticky scroll --------------------------------------------------------------------

#[test]
fn enclosing_scopes_pin_when_scrolled_past() {
    let mut v = view(&nested_source());
    assert!(v.sticky_lines().is_empty(), "nothing pinned at the top");
    let lh = v.geometry().line_h;
    v.scroll_y = 20.0 * lh;
    v.clamp_scroll();
    let pinned = v.sticky_lines();
    assert_eq!(pinned, [0, 1, 2], "mod, impl and fn headers");
    let img = shot(&mut v, "extras_sticky");
    // the pinned block covers the top rows: its background differs from the scrolled text
    let g = v.geometry();
    let bg = v.theme.background;
    assert_eq!(img.pixel(g.text.x as u32 + 400, 2), [bg.r, bg.g, bg.b, 255]);
    // far below the scope's end nothing is pinned
    v.scroll_y = 1.0e9;
    v.clamp_scroll();
    assert!(v.sticky_lines().iter().all(|&l| l != 2));
}

#[test]
fn clicking_a_pinned_header_jumps_to_it() {
    let mut v = view(&nested_source());
    let lh = v.geometry().line_h;
    v.scroll_y = 20.0 * lh;
    v.clamp_scroll();
    let g = v.geometry();
    // second pinned row = "impl Thing" (line 1)
    v.handle(InputEvent::MouseDown { x: g.text.x + 60.0, y: g.text.y + lh * 1.5, button: MouseButton::Left, mods: Mods::NONE });
    let line = v.editor.buffer().offset_to_position(v.editor.selections().primary().head).line;
    assert_eq!(line, 1);
}

#[test]
fn the_caret_is_never_hidden_under_pinned_lines() {
    let mut v = view(&nested_source());
    let lh = v.geometry().line_h;
    v.scroll_y = 30.0 * lh;
    v.clamp_scroll();
    let at = v.editor.buffer().line_start(31);
    select(&mut v, at, at);
    // moving up one line at a time must keep the caret row below the pinned block
    for _ in 0..12 {
        key(&mut v, Key::Up, Mods::NONE);
        let (_, y) = v.xy_of_offset(v.editor.selections().primary().head);
        let top = v.geometry().text.y + v.sticky_lines().len() as f32 * lh;
        assert!(y >= top - 0.5, "caret row at {y} hidden under pinned area ending at {top}");
    }
}

#[test]
fn sticky_scroll_can_be_turned_off() {
    let mut v = view(&nested_source());
    v.options.sticky_scroll = false;
    v.scroll_y = 20.0 * v.geometry().line_h;
    assert!(v.sticky_lines().is_empty());
}

// ---- breadcrumbs ------------------------------------------------------------------------

#[test]
fn breadcrumbs_follow_the_caret_through_scopes() {
    let mut v = view(&nested_source());
    v.options.breadcrumbs = true;
    v.file_name = "lib.rs".into();
    assert!(v.geometry().crumbs.is_some());
    let at = v.editor.buffer().line_start(10);
    select(&mut v, at, at);
    let labels: Vec<String> = v.crumbs().into_iter().map(|c| c.0).collect();
    assert_eq!(labels[0], "lib.rs");
    assert_eq!(&labels[1..], ["mod outer", "impl Thing", "pub fn work(&self) -> Vec<(u32, [u8; 2])…"]);
    // a language server's symbols take over
    v.set_symbols(vec![
        ViewSymbol { name: "outer".into(), kind: "module".into(), start: 0, end: 5000, depth: 0 },
        ViewSymbol { name: "work".into(), kind: "method".into(), start: 30, end: 4000, depth: 1 },
    ]);
    let at = v.editor.buffer().line_start(10);
    select(&mut v, at, at);
    let labels: Vec<String> = v.crumbs().into_iter().map(|c| c.0).collect();
    assert_eq!(labels, ["lib.rs", "outer", "work"]);
    shot(&mut v, "extras_breadcrumbs");
}

#[test]
fn clicking_a_breadcrumb_jumps_and_the_text_moves_below_the_bar() {
    let mut v = view(&nested_source());
    v.options.breadcrumbs = true;
    let g = v.geometry();
    let bar = g.crumbs.unwrap();
    assert!(g.text.y >= bar.h - 0.5 && g.gutter.y == g.text.y && g.vbar.y == g.text.y);
    let at = v.editor.buffer().line_start(10);
    select(&mut v, at, at);
    let (r, _, target) = v.crumb_rects(&v.geometry()).into_iter().nth(2).unwrap();
    assert!(target.is_some());
    v.handle(InputEvent::MouseDown { x: r.x + 2.0, y: bar.h / 2.0, button: MouseButton::Left, mods: Mods::NONE });
    assert_eq!(v.editor.buffer().offset_to_position(v.editor.selections().primary().head).line, 1, "impl Thing header");
    // row 0 of the text starts under the bar, not at the window top
    v.scroll_y = 0.0;
    let (_, y) = v.xy_of_offset(0);
    assert_eq!(y, g.text.y);
}
