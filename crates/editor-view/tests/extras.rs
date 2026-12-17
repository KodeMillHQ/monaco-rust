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

// ---- context menu -----------------------------------------------------------------------

fn right_click(v: &mut EditorView, x: f32, y: f32) {
    v.handle(InputEvent::MouseDown { x, y, button: MouseButton::Right, mods: Mods::NONE });
}

fn item_rect(v: &EditorView, label: &str) -> editor_view::Rect {
    let (_, rows) = v.menu_rects().expect("menu open");
    let i = v.menu.as_ref().unwrap().items.iter().position(|m| m.label == label).unwrap();
    rows[i]
}

#[test]
fn right_click_opens_a_menu_and_moves_the_caret_there() {
    let mut v = view("alpha beta\ngamma\n");
    let g = v.geometry();
    right_click(&mut v, g.text.x + 100.0, g.text.y + 2.0);
    let m = v.menu.as_ref().expect("menu opens");
    for want in ["Go to Definition", "Rename Symbol", "Cut", "Copy", "Paste", "Select All", "Command Palette"] {
        assert!(m.items.iter().any(|i| i.label == want), "missing {want}");
    }
    assert_eq!(m.items.iter().find(|i| i.label == "Cut").unwrap().keys, "Ctrl+X");
    assert!(v.editor.selections().primary().head > 0, "caret moved under the pointer");
    // no language server: its entries are present but disabled
    assert!(!m.items.iter().find(|i| i.label == "Go to Definition").unwrap().enabled);
    shot(&mut v, "extras_context_menu");
}

#[test]
fn clicking_a_menu_item_runs_it_and_closes_the_menu() {
    let mut v = view("alpha beta\n");
    let g = v.geometry();
    right_click(&mut v, g.text.x + 40.0, g.text.y + 2.0);
    let r = item_rect(&v, "Select All");
    v.handle(InputEvent::MouseDown { x: r.x + 10.0, y: r.y + r.h / 2.0, button: MouseButton::Left, mods: Mods::NONE });
    assert!(v.menu.is_none());
    let s = v.editor.selections().primary();
    assert_eq!((s.start(), s.end()), (0, 11));
}

#[test]
fn paste_from_the_menu_asks_the_host_for_the_clipboard() {
    let mut v = view("x\n");
    let g = v.geometry();
    right_click(&mut v, g.text.x + 4.0, g.text.y + 2.0);
    let r = item_rect(&v, "Paste");
    v.handle(InputEvent::MouseDown { x: r.x + 10.0, y: r.y + 3.0, button: MouseButton::Left, mods: Mods::NONE });
    assert!(v.drain_events().iter().any(|e| matches!(e, editor_view::ViewEvent::RequestPaste)));
}

#[test]
fn menu_keys_navigate_and_escape_closes() {
    let mut v = view("alpha\n");
    let g = v.geometry();
    right_click(&mut v, g.text.x + 4.0, g.text.y + 2.0);
    key(&mut v, Key::Down, Mods::NONE);
    let first = v.menu.as_ref().unwrap().current().unwrap().label;
    assert_eq!(first, "Command Palette", "disabled language rows are skipped");
    key(&mut v, Key::Escape, Mods::NONE);
    assert!(v.menu.is_none());
    // Enter runs the highlighted entry
    right_click(&mut v, g.text.x + 4.0, g.text.y + 2.0);
    key(&mut v, Key::Up, Mods::NONE); // wraps to the last usable row: Select All
    key(&mut v, Key::Enter, Mods::NONE);
    assert!(v.menu.is_none());
    assert_eq!(v.editor.selections().primary().end(), 6);
}

#[test]
fn clicking_outside_or_scrolling_dismisses_the_menu() {
    let mut v = view("alpha\n");
    let g = v.geometry();
    right_click(&mut v, g.text.x + 4.0, g.text.y + 2.0);
    v.handle(InputEvent::MouseDown { x: 700.0, y: 400.0, button: MouseButton::Left, mods: Mods::NONE });
    assert!(v.menu.is_none());
    assert_eq!(v.editor.selections().primary().head, 6, "the click still reached the editor (end of the text)");
    right_click(&mut v, g.text.x + 4.0, g.text.y + 2.0);
    v.handle(InputEvent::Wheel { dx: 0.0, dy: 3.0, mods: Mods::NONE });
    assert!(v.menu.is_none());
}

#[test]
fn the_menu_stays_inside_the_window_and_read_only_disables_edits() {
    let mut v = view("alpha\n");
    v.options.read_only = true;
    let g = v.geometry();
    right_click(&mut v, g.text.right() - 2.0, g.text.bottom() - 2.0);
    let (panel, _) = v.menu_rects().unwrap();
    assert!(panel.right() <= 900.0 && panel.bottom() <= 500.0 && panel.x >= 0.0 && panel.y >= 0.0, "{panel:?}");
    let m = v.menu.as_ref().unwrap();
    assert!(!m.items.iter().find(|i| i.label == "Cut").unwrap().enabled);
    assert!(!m.items.iter().find(|i| i.label == "Paste").unwrap().enabled);
    assert!(m.items.iter().find(|i| i.label == "Copy").unwrap().enabled);
}

#[test]
fn language_actions_enable_with_server_features() {
    let mut v = view("alpha\n");
    v.features.definition = true;
    v.features.rename = true;
    let g = v.geometry();
    right_click(&mut v, g.text.x + 4.0, g.text.y + 2.0);
    let m = v.menu.as_ref().unwrap();
    assert!(m.items.iter().find(|i| i.label == "Go to Definition").unwrap().enabled);
    assert!(m.items.iter().find(|i| i.label == "Rename Symbol").unwrap().enabled);
    assert!(!m.items.iter().find(|i| i.label == "Format Document").unwrap().enabled);
}

// ---- drag and drop of text ------------------------------------------------------------------

fn cell_x(v: &EditorView, col: usize) -> f32 {
    let g = v.geometry();
    v.xy_of_offset(col).0 + g.cell_w * 0.5
}

fn mouse(v: &mut EditorView, ev: &str, x: f32, y: f32, ctrl: bool) {
    let mods = Mods { ctrl, ..Mods::NONE };
    v.handle(match ev {
        "down" => InputEvent::MouseDown { x, y, button: MouseButton::Left, mods: Mods::NONE },
        "move" => InputEvent::MouseMove { x, y, mods },
        _ => InputEvent::MouseUp { x, y, button: MouseButton::Left },
    });
}

#[test]
fn dragging_selected_text_moves_it() {
    let mut v = view("one two three\n");
    select(&mut v, 4, 7); // "two"
    let y = v.geometry().text.y + 2.0;
    let (from, to) = (cell_x(&v, 5), cell_x(&v, 13));
    mouse(&mut v, "down", from, y, false);
    mouse(&mut v, "move", from + 30.0, y, false);
    mouse(&mut v, "move", to, y, false);
    assert_eq!(v.drop_target(), Some(13), "the drop marker follows the pointer");
    shot(&mut v, "extras_drag");
    mouse(&mut v, "up", to, y, false);
    assert_eq!(v.editor.text(), "one  threetwo\n");
    let s = v.editor.selections().primary();
    assert_eq!((s.start(), s.end()), (10, 13), "the moved text stays selected");
    // one undo step
    key(&mut v, Key::Char('z'), Mods::CTRL);
    assert_eq!(v.editor.text(), "one two three\n");
}

#[test]
fn dragging_backwards_moves_it_before() {
    let mut v = view("one two three\n");
    select(&mut v, 8, 13); // "three"
    let y = v.geometry().text.y + 2.0;
    let (from, to) = (cell_x(&v, 10), cell_x(&v, 0));
    mouse(&mut v, "down", from, y, false);
    mouse(&mut v, "move", to + 20.0, y, false);
    let half = g_half(&v);
    mouse(&mut v, "move", to - half, y, false);
    mouse(&mut v, "up", to, y, false);
    assert_eq!(v.editor.text(), "threeone two \n");
    let s = v.editor.selections().primary();
    assert_eq!((s.start(), s.end()), (0, 5));
}

fn g_half(v: &EditorView) -> f32 {
    v.geometry().cell_w * 0.5
}

#[test]
fn holding_ctrl_copies_instead() {
    let mut v = view("ab cd\n");
    select(&mut v, 0, 2);
    let y = v.geometry().text.y + 2.0;
    let (from, to) = (cell_x(&v, 0), cell_x(&v, 5));
    mouse(&mut v, "down", from, y, false);
    mouse(&mut v, "move", from + 40.0, y, true);
    mouse(&mut v, "move", to, y, true);
    mouse(&mut v, "up", to, y, true);
    assert_eq!(v.editor.text(), "ab cdab\n");
    let s = v.editor.selections().primary();
    assert_eq!((s.start(), s.end()), (5, 7));
}

#[test]
fn a_plain_click_inside_a_selection_just_places_the_caret() {
    let mut v = view("one two three\n");
    select(&mut v, 4, 7);
    let y = v.geometry().text.y + 2.0;
    let x = cell_x(&v, 5) - 3.0; // left half of the cell: caret goes before the char
    mouse(&mut v, "down", x, y, false);
    mouse(&mut v, "up", x, y, false);
    assert!(v.editor.selections().primary().is_empty());
    assert_eq!(v.editor.text(), "one two three\n");
    assert_eq!(v.editor.selections().primary().head, 5, "caret lands where the pointer was");
}

#[test]
fn dropping_inside_the_dragged_text_changes_nothing() {
    let mut v = view("one two three\n");
    select(&mut v, 4, 7);
    let y = v.geometry().text.y + 2.0;
    let (from, to) = (cell_x(&v, 4), cell_x(&v, 6));
    mouse(&mut v, "down", from, y, false);
    mouse(&mut v, "move", from + 20.0, y, false);
    mouse(&mut v, "move", to, y, false);
    mouse(&mut v, "up", to, y, false);
    assert_eq!(v.editor.text(), "one two three\n");
}

#[test]
fn read_only_views_do_not_start_a_drag_and_pressing_off_the_selection_still_selects() {
    let mut v = view("one two three\n");
    v.options.read_only = true;
    select(&mut v, 4, 7);
    let y = v.geometry().text.y + 2.0;
    let (from, to) = (cell_x(&v, 5), cell_x(&v, 13));
    mouse(&mut v, "down", from, y, false);
    mouse(&mut v, "move", to, y, false);
    mouse(&mut v, "up", to, y, false);
    assert_eq!(v.editor.text(), "one two three\n");
    // editable: pressing outside the selection starts a normal selection drag
    let mut v = view("one two three\n");
    select(&mut v, 4, 7);
    let (a, b) = (cell_x(&v, 8), cell_x(&v, 10));
    mouse(&mut v, "down", a, y, false);
    mouse(&mut v, "move", b, y, false);
    mouse(&mut v, "up", b, y, false);
    let s = v.editor.selections().primary();
    assert_eq!(v.editor.text(), "one two three\n");
    assert!(s.start() >= 8 && s.end() <= 11 && !s.is_empty(), "{s:?}");
}

// ---- snippets ---------------------------------------------------------------------------------

fn plain(text: &str) -> EditorView {
    let mut v = view(text);
    v.set_snippets(Vec::new());
    v
}

fn sel_text(v: &EditorView) -> String {
    let s = v.editor.selections().primary();
    v.editor.buffer().slice_to_string(s.start()..s.end())
}

#[test]
fn a_snippet_inserts_and_walks_its_tab_stops() {
    let mut v = plain("");
    v.insert_snippet("fn ${1:name}(${2:args}) {\n\t$0\n}");
    assert_eq!(v.editor.text(), "fn name(args) {\n    \n}");
    assert!(v.snippet_active());
    assert_eq!(sel_text(&v), "name", "first stop is selected");
    text(&mut v, "run");
    assert_eq!(v.editor.text(), "fn run(args) {\n    \n}");
    key(&mut v, Key::Tab, Mods::NONE);
    assert_eq!(sel_text(&v), "args");
    key(&mut v, Key::Tab, Mods::SHIFT);
    assert_eq!(sel_text(&v), "run", "Shift+Tab goes back");
    key(&mut v, Key::Tab, Mods::NONE);
    key(&mut v, Key::Tab, Mods::NONE);
    // the last stop ends the session with the caret on the body line
    assert!(!v.snippet_active());
    let head = v.editor.selections().primary().head;
    assert_eq!(v.editor.buffer().offset_to_position(head).line, 1);
    text(&mut v, "todo()");
    assert_eq!(v.editor.text(), "fn run(args) {\n    todo()\n}");
}

#[test]
fn mirrors_follow_what_is_typed_and_undo_as_one_step() {
    let mut v = plain("");
    v.insert_snippet("for (let ${1:i} = 0; $1 < n; $1++) {}");
    assert_eq!(v.editor.text(), "for (let i = 0; i < n; i++) {}");
    text(&mut v, "k");
    assert_eq!(v.editor.text(), "for (let k = 0; k < n; k++) {}");
    text(&mut v, "j");
    assert_eq!(v.editor.text(), "for (let kj = 0; kj < n; kj++) {}");
    key(&mut v, Key::Backspace, Mods::NONE);
    key(&mut v, Key::Backspace, Mods::NONE);
    assert_eq!(v.editor.text(), "for (let  = 0;  < n; ++) {}");
    text(&mut v, "q");
    assert_eq!(v.editor.text(), "for (let q = 0; q < n; q++) {}");
    key(&mut v, Key::Char('z'), Mods::CTRL);
    assert_eq!(v.editor.text(), "for (let  = 0;  < n; ++) {}", "one undo takes the typed text and its mirrors back together");
}

#[test]
fn leaving_the_placeholder_or_pressing_escape_ends_the_session_and_tab_indents_again() {
    let mut v = plain("");
    v.insert_snippet("a ${1:x} b ${2:y}");
    key(&mut v, Key::Escape, Mods::NONE);
    assert!(!v.snippet_active());
    key(&mut v, Key::Tab, Mods::NONE);
    assert!(v.editor.text().contains("    "), "Tab inserts indentation: {:?}", v.editor.text());

    let mut v = plain("");
    v.insert_snippet("a ${1:x} b ${2:y}");
    key(&mut v, Key::End, Mods::NONE);
    assert!(!v.snippet_active(), "moving the caret out of the stop ends the session");
}

#[test]
fn snippets_pick_up_the_indent_of_their_line() {
    let mut v = plain("        ");
    key(&mut v, Key::End, Mods::NONE);
    v.insert_snippet("if ($1) {\n\t$0\n}");
    assert_eq!(v.editor.text(), "        if () {\n            \n        }");
}

#[test]
fn snippet_variables_use_the_file_and_selection() {
    let mut v = plain("hello");
    v.file_name = "main.rs".into();
    select(&mut v, 0, 5);
    v.insert_snippet("// ${TM_FILENAME}: ${TM_SELECTED_TEXT}");
    assert_eq!(v.editor.text(), "// main.rs: hello");
}

#[test]
fn a_typed_prefix_expands_with_tab() {
    let mut v = view("");
    assert!(!v.snippets_for_tests().is_empty(), "Rust gets a built-in set");
    v.options.builtin_snippets = true;
    for c in "test".chars() {
        text(&mut v, &c.to_string());
    }
    // the popup lists the snippet; dismiss it to use the plain Tab trigger
    key(&mut v, Key::Escape, Mods::NONE);
    key(&mut v, Key::Tab, Mods::NONE);
    assert_eq!(v.editor.text(), "#[test]\nfn name() {\n    \n}");
    assert_eq!(sel_text(&v), "name");
}

#[test]
fn the_completion_popup_offers_snippets_and_enter_expands_them() {
    let mut v = view("");
    text(&mut v, "m");
    assert!(v.completion.is_none(), "a single letter stays quiet");
    text(&mut v, "a");
    let p = v.completion.as_ref().expect("snippet popup");
    assert!(p.all.iter().any(|e| e.label == "main" && e.snippet));
    shot(&mut v, "extras_snippet_popup");
    // "ma" also matches the keyword `match`; one more letter leaves only the snippet
    text(&mut v, "i");
    assert_eq!(labels(&v), vec!["main"]);
    key(&mut v, Key::Enter, Mods::NONE);
    assert_eq!(v.editor.text(), "fn main() {\n    \n}");
    let head = v.editor.selections().primary().head;
    assert_eq!(v.editor.buffer().offset_to_position(head).line, 1, "caret lands on the body line ($0)");
    assert!(!v.snippet_active());
}

#[test]
fn server_snippets_in_the_popup_expand_too() {
    use editor_view::CompletionEntry;
    let mut v = plain("");
    text(&mut v, "p");
    v.set_completions(vec![CompletionEntry {
        label: "println!".into(),
        detail: String::new(),
        kind: 's',
        insert_text: "println!(\"${1:msg}\")$0".into(),
        filter_text: String::new(),
        sort_text: "a".into(),
        replace: None,
        snippet: true,
    }]);
    key(&mut v, Key::Enter, Mods::NONE);
    assert_eq!(v.editor.text(), "println!(\"msg\")");
    assert_eq!(sel_text(&v), "msg");
    shot(&mut v, "extras_snippet_stop");
}

#[test]
fn read_only_views_ignore_snippets() {
    let mut v = plain("x");
    v.options.read_only = true;
    v.insert_snippet("abc");
    assert_eq!(v.editor.text(), "x");
}

// ---- snippets stay out of prose -----------------------------------------------------------------

fn type_chars(v: &mut EditorView, s: &str) {
    for c in s.chars() {
        text(v, &c.to_string());
    }
}

#[test]
fn comments_and_strings_do_not_open_the_snippet_popup_so_enter_is_a_newline() {
    let mut v = view("");
    type_chars(&mut v, "// fix the flaky test");
    assert!(v.completion.is_none(), "no snippet popup inside a comment");
    key(&mut v, Key::Enter, Mods::NONE);
    assert_eq!(v.editor.text(), "// fix the flaky test\n");

    let mut v = view("let s = \"\";");
    v.editor.set_selections(SelectionSet::single(Selection::caret(9))); // between the quotes
    type_chars(&mut v, "main");
    assert_eq!(v.editor.text(), "let s = \"main\";");
    assert!(v.completion.is_none(), "none inside a string either");
}

#[test]
fn tab_after_a_prefix_inside_a_comment_just_indents() {
    let mut v = view("");
    type_chars(&mut v, "// test");
    key(&mut v, Key::Tab, Mods::NONE);
    // Tab moves to the next tab stop (column 8) instead of expanding the `test` snippet
    assert_eq!(v.editor.text(), "// test ", "the `test` snippet is not expanded in a comment");
    assert!(!v.snippet_active());
}

#[test]
fn server_completions_in_a_comment_do_not_get_snippets_mixed_in() {
    let mut v = view("// the te");
    key(&mut v, Key::End, Mods::NONE);
    v.set_completions(Vec::new());
    assert!(v.completion.is_none());
}

#[test]
fn code_outside_comments_still_gets_snippets_after_a_comment_line() {
    let mut v = view("// note\n");
    key(&mut v, Key::End, Mods::CTRL);
    type_chars(&mut v, "ma");
    assert!(v.completion.as_ref().is_some_and(|p| p.all.iter().any(|e| e.label == "main")));
}

// ---- bracket colours on large documents ----------------------------------------------------

fn big_doc() -> String {
    let mut s = String::from("fn f() { ((x)) }\n");
    for i in 0..2500 {
        s.push_str(&format!("let v{i} = {i};\n"));
    }
    s
}

#[test]
fn small_documents_rescan_brackets_on_every_edit() {
    let mut v = view("fn f() { ((x)) }\n");
    let th = v.theme.clone();
    key(&mut v, Key::Home, Mods::CTRL);
    text(&mut v, "(");
    assert!(v.brackets_exact());
    // the new '(' is colourised at once (it is unmatched, so flagged)
    let opens = glyph_colors(&mut v, '(');
    assert_eq!(opens[0], th.bracket_unmatched);
}

#[test]
fn large_documents_keep_the_levels_through_an_edit_and_rescan_when_typing_pauses() {
    use std::time::{Duration, Instant};
    let mut v = view(&big_doc());
    let th = v.theme.clone();
    let before = glyph_colors(&mut v, '(');
    assert_eq!(before[0], th.bracket_colors[0]);
    assert!(v.brackets_exact(), "the first scan of a document is immediate");

    let t0 = Instant::now();
    v.tick(t0);
    key(&mut v, Key::Home, Mods::CTRL);
    text(&mut v, "z"); // shifts every bracket on the line by one column
    assert!(!v.brackets_exact(), "no full scan on the keystroke");
    // the colours moved with their brackets
    let after = glyph_colors(&mut v, '(');
    assert_eq!(after[..3], before[..3], "levels follow the text across the edit");

    // before the pause nothing is rescanned
    assert!(v.tick(t0 + Duration::from_millis(50)), "the host is asked to keep ticking");
    assert!(!v.brackets_exact());
    assert!(!v.take_repaint());
    // after it the scan runs and a repaint is requested once
    v.tick(t0 + Duration::from_millis(400));
    assert!(v.brackets_exact());
    assert!(v.take_repaint());
    assert!(!v.take_repaint());
}

#[test]
fn typing_keeps_postponing_the_rescan_of_a_large_document() {
    use std::time::{Duration, Instant};
    let mut v = view(&big_doc());
    let t0 = Instant::now();
    v.tick(t0);
    key(&mut v, Key::Home, Mods::CTRL);
    text(&mut v, "a");
    v.tick(t0 + Duration::from_millis(100));
    text(&mut v, "b");
    v.tick(t0 + Duration::from_millis(200)); // 100 ms after the last edit: still waiting
    assert!(!v.brackets_exact());
    v.tick(t0 + Duration::from_millis(600));
    assert!(v.brackets_exact());
}

// ---- cost of the whole-document passes on a large file -----------------------------------------

/// Not a pass/fail check of speed on every run: `cargo test --release -p editor-view --test extras
/// -- --ignored --nocapture keystroke_cost` prints what one keystroke costs on a ~20k-line file.
#[test]
#[ignore]
fn keystroke_cost_on_a_large_file() {
    use std::time::Instant;
    fn collect(dir: &std::path::Path, out: &mut String, limit: usize) {
        let Ok(rd) = std::fs::read_dir(dir) else { return };
        for e in rd.flatten() {
            let p = e.path();
            if out.lines().count() > limit {
                return;
            }
            if p.is_dir() {
                if p.file_name().is_some_and(|n| n != "target" && n != ".git") {
                    collect(&p, out, limit);
                }
            } else if p.extension().is_some_and(|x| x == "rs") {
                if let Ok(t) = std::fs::read_to_string(&p) {
                    out.push_str(&t);
                }
            }
        }
    }
    let mut src = String::new();
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    while src.lines().count() < 20_000 {
        collect(&root.join("crates"), &mut src, 25_000);
        if src.is_empty() {
            return;
        }
        let again = src.clone();
        if src.lines().count() < 20_000 {
            src.push_str(&again);
        }
    }
    let lines = src.lines().count();
    for (label, on) in [("bracket colours ON ", true), ("bracket colours OFF", false)] {
        let mut v = EditorView::new(&src, 1.0, 900.0, 500.0);
        v.set_language(Some(Lang::Rust));
        v.options.bracket_colors = on;
        let mid = v.editor.buffer().line_start(lines / 2);
        v.editor.set_selections(SelectionSet::single(Selection::caret(mid)));
        let _ = v.paint();
        let n = 20;
        let t = Instant::now();
        for _ in 0..n {
            text(&mut v, "x");
            let _ = v.paint();
        }
        let per = t.elapsed() / n;
        println!("{label}: {lines} lines, keystroke + repaint = {per:?}");
    }
}

// ---- word-based completion (no language server) ---------------------------------------------------

#[test]
fn typing_offers_the_words_already_in_the_document() {
    let mut v = plain("let foobar_count = 1;\nlet foo_baz = 2;\nlet other = 3;\n");
    v.editor.set_selections(SelectionSet::single(Selection::caret(v.editor.buffer().len_chars())));
    type_chars(&mut v, "foo");
    let p = v.completion.as_ref().expect("popup");
    let labels: Vec<&str> = p.shown.iter().map(|&i| p.all[i].label.as_str()).collect();
    assert!(labels.contains(&"foobar_count") && labels.contains(&"foo_baz"), "{labels:?}");
    assert!(!labels.contains(&"other"), "{labels:?}");
    assert!(!labels.contains(&"foo"), "the word being typed is not offered to itself");
    shot(&mut v, "extras_word_completion");
    key(&mut v, Key::Enter, Mods::NONE);
    assert!(v.editor.text().ends_with("foobar_count") || v.editor.text().ends_with("foo_baz"), "{:?}", v.editor.text());
}

#[test]
fn word_completion_matches_case_insensitively_and_stays_out_of_comments() {
    let mut v = plain("HttpClient\n");
    v.editor.set_selections(SelectionSet::single(Selection::caret(11)));
    type_chars(&mut v, "htt");
    assert!(v.completion.as_ref().is_some_and(|p| p.all.iter().any(|e| e.label == "HttpClient")));

    let mut v = plain("HttpClient\n// htt");
    key(&mut v, Key::End, Mods::CTRL);
    type_chars(&mut v, "p");
    assert!(v.completion.is_none(), "no popup inside a comment");
}

#[test]
fn short_words_and_single_letters_stay_quiet() {
    let mut v = plain("a ab abc\n");
    key(&mut v, Key::End, Mods::CTRL);
    type_chars(&mut v, "a");
    assert!(v.completion.is_none());
    type_chars(&mut v, "b");
    // the language's own two-letter keywords (`as`, `fn`, `in`) are fine; document words need 3 letters
    assert!(v.completion.as_ref().is_none_or(|p| p.all.iter().filter(|e| e.kind == 't').all(|e| e.label.chars().count() >= 3)));
}

// ---- Ctrl+Space and member lists with no language server -----------------------------------------

fn js(text: &str) -> EditorView {
    let mut v = plain(text);
    v.set_language(Some(Lang::JavaScript));
    key(&mut v, Key::End, Mods::CTRL);
    v
}

fn labels(v: &EditorView) -> Vec<String> {
    let p = v.completion.as_ref().expect("popup");
    p.shown.iter().map(|&i| p.all[i].label.clone()).collect()
}

#[test]
fn typing_a_dot_after_console_lists_its_members_with_signatures() {
    let mut v = js("console");
    text(&mut v, ".");
    let l = labels(&v);
    for want in ["log", "error", "warn", "info", "table", "group", "time"] {
        assert!(l.iter().any(|x| x == want), "{want} in {l:?}");
    }
    let p = v.completion.as_ref().unwrap();
    let log = &p.all[p.shown.iter().copied().find(|&i| p.all[i].label == "log").unwrap()];
    assert_eq!((log.kind, log.detail.as_str()), ('m', "(...data: any[]): void"));
    shot(&mut v, "extras_console_members");
    // typing narrows the list, Enter inserts the member
    type_chars(&mut v, "er");
    assert_eq!(labels(&v)[0], "error");
    key(&mut v, Key::Enter, Mods::NONE);
    assert_eq!(v.editor.text(), "console.error");
}

#[test]
fn a_dot_after_an_unknown_name_stays_quiet() {
    let mut v = js("myObject");
    text(&mut v, ".");
    assert!(v.completion.is_none());
    let mut v = js("1");
    text(&mut v, ".");
    assert!(v.completion.is_none());
}

#[test]
fn ctrl_space_lists_keywords_globals_and_document_words_at_an_empty_prefix() {
    let mut v = js("const myHelperValue = 1;\n");
    key(&mut v, Key::Char(' '), Mods::CTRL);
    let l = labels(&v);
    for want in ["console", "Math", "function", "return", "setTimeout", "myHelperValue"] {
        assert!(l.iter().any(|x| x == want), "{want} missing");
    }
    // document words come after the language's own names
    let pos = |w: &str| l.iter().position(|x| x == w).unwrap();
    assert!(pos("console") < pos("myHelperValue"));
    shot(&mut v, "extras_ctrl_space");
    key(&mut v, Key::Escape, Mods::NONE);
    assert!(v.completion.is_none());
}

#[test]
fn ctrl_space_after_a_prefix_filters_and_after_a_dot_shows_members() {
    let mut v = js("con");
    key(&mut v, Key::Char(' '), Mods::CTRL);
    assert!(labels(&v).iter().any(|x| x == "console"));
    assert!(labels(&v).iter().all(|x| x != "Math"));
    key(&mut v, Key::Escape, Mods::NONE);

    let mut v = js("Math.");
    key(&mut v, Key::Char(' '), Mods::CTRL);
    let l = labels(&v);
    assert!(l.iter().any(|x| x == "floor") && l.iter().any(|x| x == "PI"));
    assert!(l.iter().all(|x| x != "console"), "members only after a dot");
}

#[test]
fn ctrl_space_works_inside_comments_even_though_typing_does_not_pop_up() {
    let mut v = js("// con");
    key(&mut v, Key::Char(' '), Mods::CTRL);
    assert!(v.completion.is_some());
}

#[test]
fn rust_gets_path_members_after_double_colon_and_macros() {
    let mut v = view("");
    v.set_snippets(Vec::new());
    type_chars(&mut v, "std::");
    assert!(labels(&v).iter().any(|x| x == "collections"));
    key(&mut v, Key::Escape, Mods::NONE);
    type_chars(&mut v, "\nprint");
    assert!(labels(&v).iter().any(|x| x == "println!"));
}

#[test]
fn a_language_server_keeps_ctrl_space_for_itself() {
    let mut v = js("con");
    v.features.completion = true;
    v.drain_events();
    key(&mut v, Key::Char(' '), Mods::CTRL);
    assert!(v.completion.is_none());
    assert!(v.drain_events().iter().any(|e| matches!(e, editor_view::ViewEvent::RequestCompletion { trigger: None, .. })));
}

// ---- syntax colours reach the screen for every language ------------------------------------------

#[test]
fn every_language_is_painted_in_several_theme_colours() {
    let samples: [(Lang, &str); 10] = [
        (Lang::JavaScript, "// greet\nconst user = { name: \"Ada\", age: 36 };\nfunction greet(p) {\n  return `hi ${p.name}`;\n}\n"),
        (Lang::TypeScript, "// greet\ninterface User { name: string; age: number }\nexport function greet(p: User): string {\n  return \"hi \" + p.name;\n}\n"),
        (Lang::Json, "{\n  \"name\": \"demo\",\n  \"version\": 3,\n  \"private\": true,\n  \"tags\": [\"a\", \"b\"]\n}\n"),
        (Lang::Yaml, "# service\nname: demo\nreplicas: 3\nenabled: true\nitems:\n  - \"one\"\n  - two\n"),
        (Lang::Dockerfile, "# build image\nFROM rust:1.80 AS build\nWORKDIR /app\nENV MODE=\"release\"\nRUN cargo build --release\n"),
        (Lang::Java, "// entry\npublic class Main {\n    private int count = 3;\n    public static void main(String[] args) {\n        System.out.println(\"hi\");\n    }\n}\n"),
        (Lang::Kotlin, "// entry\npackage demo\nclass Main(val name: String) {\n    fun greet(n: Int): String {\n        return if (n > 1) \"hi $name\" else null.toString()\n    }\n}\n"),
        (Lang::CSharp, "// entry\nusing System;\npublic class Main {\n    private int count = 3;\n    public static void Run(string[] args) {\n        Console.WriteLine(\"hi\");\n    }\n}\n"),
        (Lang::Terraform, "# web server\nresource \"aws_instance\" \"web\" {\n  ami   = var.ami\n  count = 3\n  on    = true\n  name  = \"x-${var.name}\"\n}\n"),
        (Lang::Dart, "// entry\nimport 'dart:io';\nclass Main {\n  final int count = 3;\n  void run(String name) {\n    print('hi $name');\n  }\n}\n"),
    ];
    for (lang, text) in samples {
        let mut v = plain(text);
        v.set_language(Some(lang));
        let frame = v.paint();
        let colors: std::collections::HashSet<String> = frame
            .layers
            .iter()
            .flat_map(|l| l.items.iter())
            .filter_map(|it| match it {
                editor_view::Item::Glyph { color, y, .. } if *y > 5.0 && *y < 200.0 => Some(format!("{color:?}")),
                _ => None,
            })
            .collect();
        assert!(colors.len() >= 5, "{lang:?}: only {} distinct text colours on screen", colors.len());
        shot(&mut v, &format!("lang_{}", lang.id()));
    }
}

#[test]
fn the_host_note_is_drawn_in_the_status_bar() {
    let mut v = view("fn main() {}\n");
    let glyphs = |v: &mut EditorView| -> String {
        let f = v.paint();
        f.layers.iter().flat_map(|l| &l.items).filter_map(|i| if let editor_view::Item::Glyph { ch, .. } = i { Some(*ch) } else { None }).collect()
    };
    assert!(!glyphs(&mut v).contains("branch-x"));
    v.status_note = "branch-x".into();
    assert!(glyphs(&mut v).contains("branch-x"));
}

#[test]
fn a_long_host_note_is_cut_before_it_reaches_the_right_hand_status_items() {
    let mut v = view("fn main() {}\n");
    let status_y = |v: &mut EditorView| v.geometry().status.map(|r| (r.y, r.bottom())).unwrap();
    let row = |v: &mut EditorView| -> Vec<(f32, char)> {
        let (top, bottom) = status_y(v);
        let f = v.paint();
        f.layers.iter().flat_map(|l| &l.items).filter_map(|i| if let editor_view::Item::Glyph { x, y, ch, .. } = i { (*y >= top && *y < bottom).then_some((*x, *ch)) } else { None }).collect()
    };
    v.status_note = "a-very-long-note ".repeat(30);
    let glyphs = row(&mut v);
    let right_start = glyphs.iter().filter(|(_, c)| *c == 'U').map(|(x, _)| *x).fold(f32::MAX, f32::min); // "UTF-8"
    let spaces_start = glyphs.iter().filter(|(_, c)| *c == 'S').map(|(x, _)| *x).fold(f32::MAX, f32::min); // "Spaces"
    assert!(spaces_start < f32::MAX && right_start < f32::MAX, "the right-hand items are drawn");
    let note_end = glyphs.iter().filter(|(x, _)| *x < spaces_start - 1.0).map(|(x, _)| *x).fold(0.0, f32::max);
    assert!(note_end + 8.0 <= spaces_start, "the note ends at {note_end}, the items start at {spaces_start}");
    assert!(glyphs.iter().any(|(_, c)| *c == '…'), "a cut note ends with an ellipsis");
    // a short note is untouched
    v.status_note = "branch-x".into();
    let s: String = row(&mut v).iter().map(|(_, c)| *c).collect();
    assert!(s.contains("branch-x") && !s.contains('…'));
    // no room at all: the note is left out, the items stay
    let mut narrow = EditorView::new("x\n", 1.0, 260.0, 300.0);
    narrow.status_note = "something long".into();
    let s: String = row(&mut narrow).iter().map(|(_, c)| *c).collect();
    assert!(s.contains("UTF-8"), "{s}");
}

#[test]
fn a_host_prompt_answers_with_the_typed_text_and_escape_stays_silent() {
    let mut v = view("x\n");
    v.open_prompt("Folder to open", "/tmp/");
    text(&mut v, "abc");
    key(&mut v, Key::Enter, Mods::NONE);
    let evs = v.drain_events();
    assert!(evs.iter().any(|e| matches!(e, editor_view::ViewEvent::PromptSubmitted(t) if t == "/tmp/abc")), "{evs:?}");
    v.open_prompt("Folder to open", "");
    text(&mut v, "zzz");
    key(&mut v, Key::Escape, Mods::NONE);
    assert!(v.drain_events().iter().all(|e| !matches!(e, editor_view::ViewEvent::PromptSubmitted(_))));
    // a later Enter in the editor must not resurrect the prompt
    key(&mut v, Key::Enter, Mods::NONE);
    assert!(v.drain_events().iter().all(|e| !matches!(e, editor_view::ViewEvent::PromptSubmitted(_))));
}

#[test]
fn the_host_can_draw_change_bars_in_the_gutter() {
    use editor_view::{Item, LineMark, LineMarkKind, Rect};
    let mut v = view("one\ntwo\nthree\nfour\n");
    let g = v.geometry();
    let bar_color = |v: &mut EditorView, color: editor_view::Color| -> Vec<Rect> {
        let g = v.geometry();
        let f = v.paint();
        f.layers.iter().flat_map(|l| &l.items).filter_map(|i| match i { Item::Rect { rect, color: c } if *c == color && rect.x > g.gutter.right() - 12.0 && rect.right() <= g.gutter.right() => Some(*rect), _ => None }).collect()
    };
    let th = v.theme.clone();
    assert!(bar_color(&mut v, th.mark_added).is_empty() && bar_color(&mut v, th.mark_modified).is_empty());
    v.set_line_marks(vec![LineMark { line: 1, kind: LineMarkKind::Added }, LineMark { line: 2, kind: LineMarkKind::Modified }, LineMark { line: 3, kind: LineMarkKind::Deleted }]);
    let added = bar_color(&mut v, th.mark_added);
    let modified = bar_color(&mut v, th.mark_modified);
    let deleted = bar_color(&mut v, th.mark_deleted);
    assert_eq!((added.len(), modified.len(), deleted.len()), (1, 1, 1));
    assert_eq!(added[0].h, g.line_h, "an added line has a full-height bar");
    assert!(deleted[0].h < g.line_h / 2.0, "a deletion is a short mark");
    assert!(added[0].y < modified[0].y && modified[0].y < deleted[0].y, "bars follow their lines");
    assert!(added[0].right() <= g.gutter.right() && added[0].x >= g.gutter.x + g.gutter.w - 12.0, "inside the gutter, next to the text");
    v.set_line_marks(Vec::new());
    assert!(bar_color(&mut v, th.mark_added).is_empty());
}

#[test]
fn a_host_can_tint_the_whole_status_bar_and_the_theme_colour_returns_with_none() {
    let mut v = view("fn main() {}\n");
    let status = |v: &mut EditorView| v.geometry().status.unwrap();
    let bar_colour = |v: &mut EditorView| -> Option<editor_view::Color> {
        let r = status(v);
        let f = v.paint();
        // the status bar's own background: the rect that covers the whole bar
        f.layers.iter().flat_map(|l| &l.items).find_map(|i| match i {
            editor_view::Item::Rect { rect, color } if (rect.x - r.x).abs() < 0.5 && (rect.y - r.y).abs() < 0.5 && (rect.w - r.w).abs() < 0.5 && (rect.h - r.h).abs() < 0.5 => Some(*color),
            _ => None,
        })
    };
    let theme = v.theme.status_bg;
    assert_eq!(bar_colour(&mut v), Some(theme), "no tint: the theme's colour");
    let red = editor_view::Color::hex(0xb3261e);
    v.status_tint = Some(red);
    assert_eq!(bar_colour(&mut v), Some(red));
    // the text stays drawn on it
    let f = v.paint();
    let r = status(&mut v);
    assert!(f.layers.iter().flat_map(|l| &l.items).any(|i| matches!(i, editor_view::Item::Glyph { y, ch: 'U', .. } if *y >= r.y && *y < r.bottom())), "the items are still drawn");
    v.status_tint = None;
    assert_eq!(bar_colour(&mut v), Some(theme));
}
