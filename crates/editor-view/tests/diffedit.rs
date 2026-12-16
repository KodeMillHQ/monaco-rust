//! The diff view as an editor: typing on the modified side, selection and copy
//! on both, reverting hunks.

use editor_syntax::Lang;
use editor_view::raster;
use editor_view::{DiffMode, DiffView, InputEvent, Key, Mods, MouseButton, ViewEvent};
use std::path::PathBuf;

const ORIG: &str = "alpha\nbeta\ngamma\ndelta\nepsilon\nzeta\neta\ntheta\n";
const MODI: &str = "alpha\nBETA\ngamma\ndelta\ninserted\nepsilon\neta\ntheta\nextra tail\n";

fn view(a: &str, b: &str) -> DiffView {
    let mut v = DiffView::new(a, b, 1.0, 900.0, 400.0);
    v.set_language(Some(Lang::Rust));
    v
}

fn key(v: &mut DiffView, k: Key, m: Mods) {
    v.handle(InputEvent::Key { key: k, mods: m });
}

fn type_text(v: &mut DiffView, s: &str) {
    v.handle(InputEvent::Text(s.to_string()));
}

/// Pixel of the middle of the text of display row `row` in the given pane.
fn point(v: &DiffView, row: usize, modified_side: bool) -> (f32, f32) {
    let lh = v.glyphs.metrics().line_height;
    let header = (lh * 1.6).round();
    let x = if modified_side { 650.0 } else { 250.0 };
    (x, header + row as f32 * lh + lh / 2.0 - v.scroll_y())
}

fn click(v: &mut DiffView, x: f32, y: f32) {
    v.handle(InputEvent::MouseDown { x, y, button: MouseButton::Left, mods: Mods::NONE });
    v.handle(InputEvent::MouseUp { x, y, button: MouseButton::Left });
}

#[test]
fn read_only_by_default() {
    let mut v = view(ORIG, MODI);
    assert!(!v.is_editable());
    type_text(&mut v, "zzz");
    assert_eq!(v.modified_text(), MODI);
    // arrows still scroll as before
    let before = v.scroll_y();
    key(&mut v, Key::Down, Mods::NONE);
    assert!(v.scroll_y() >= before);
}

#[test]
fn typing_updates_the_text_and_the_diff() {
    let mut v = view("a\nb\nc\n", "a\nb\nc\n");
    assert_eq!(v.hunk_count(), 0);
    v.set_editable(true);
    type_text(&mut v, "X");
    assert_eq!(v.modified_text(), "Xa\nb\nc\n");
    assert_eq!(v.hunk_count(), 1);
    assert!(v.drain_events().contains(&ViewEvent::TextChanged));
    // undo brings the diff back to clean
    key(&mut v, Key::Char('z'), Mods::CTRL);
    assert_eq!(v.modified_text(), "a\nb\nc\n");
    assert_eq!(v.hunk_count(), 0);
    key(&mut v, Key::Char('z'), Mods::CTRL_SHIFT);
    assert_eq!(v.modified_text(), "Xa\nb\nc\n");
}

#[test]
fn enter_backspace_and_navigation_edit_the_modified_side() {
    let mut v = view("one\ntwo\n", "one\ntwo\n");
    v.set_editable(true);
    key(&mut v, Key::Down, Mods::NONE); // caret moves (no scrolling) once editable
    key(&mut v, Key::End, Mods::NONE);
    key(&mut v, Key::Enter, Mods::NONE);
    type_text(&mut v, "three");
    assert_eq!(v.modified_text(), "one\ntwo\nthree\n");
    for _ in 0..5 {
        key(&mut v, Key::Backspace, Mods::NONE);
    }
    assert_eq!(v.modified_text(), "one\ntwo\n\n");
    assert_eq!(v.hunk_count(), 1);
}

#[test]
fn clicking_a_row_places_the_caret_there() {
    let mut v = view(ORIG, MODI);
    v.set_editable(true);
    let (x, y) = point(&v, 2, true); // "gamma" row
    click(&mut v, x, y);
    key(&mut v, Key::Home, Mods::NONE);
    key(&mut v, Key::Home, Mods::NONE); // smart home toggles; make sure we're at column 0
    type_text(&mut v, "#");
    assert!(v.modified_text().contains("#gamma"), "{}", v.modified_text());
}

#[test]
fn the_original_side_can_be_selected_and_copied_but_not_edited() {
    let mut v = view(ORIG, MODI);
    v.set_editable(true);
    let (x, y) = point(&v, 0, false);
    click(&mut v, x, y);
    key(&mut v, Key::Char('a'), Mods::CTRL);
    key(&mut v, Key::Char('c'), Mods::CTRL);
    let ev = v.drain_events();
    assert!(ev.contains(&ViewEvent::SetClipboard(ORIG.to_string())), "{ev:?}");
    assert_eq!(v.selected_text(), ORIG);
    type_text(&mut v, "nope");
    key(&mut v, Key::Backspace, Mods::NONE);
    assert_eq!(v.original_text(), ORIG);
    assert_eq!(v.modified_text(), MODI);
}

#[test]
fn drag_selects_within_a_pane() {
    let mut v = view(ORIG, MODI);
    v.set_editable(true);
    let (x, y) = point(&v, 0, true);
    let (x2, y2) = point(&v, 1, true);
    v.handle(InputEvent::MouseDown { x, y, button: MouseButton::Left, mods: Mods::NONE });
    v.handle(InputEvent::MouseMove { x: x2, y: y2, mods: Mods::NONE });
    v.handle(InputEvent::MouseUp { x: x2, y: y2, button: MouseButton::Left });
    assert!(!v.selected_text().is_empty());
}

#[test]
fn paste_and_cut_go_through_events() {
    let mut v = view("a\n", "a\n");
    v.set_editable(true);
    key(&mut v, Key::Char('v'), Mods::CTRL);
    assert!(v.drain_events().contains(&ViewEvent::RequestPaste));
    v.paste("hello ");
    assert_eq!(v.modified_text(), "hello a\n");
    key(&mut v, Key::Char('a'), Mods::CTRL);
    key(&mut v, Key::Char('x'), Mods::CTRL);
    assert!(v.drain_events().contains(&ViewEvent::SetClipboard("hello a\n".into())));
    assert_eq!(v.modified_text(), "");
}

#[test]
fn ctrl_s_asks_the_host_to_save() {
    let mut v = view("a\n", "b\n");
    v.set_editable(true);
    key(&mut v, Key::Char('s'), Mods::CTRL);
    assert!(v.drain_events().contains(&ViewEvent::Save));
}

#[test]
fn reverting_every_hunk_restores_the_original() {
    let cases = [
        (ORIG, MODI),
        ("a\nb\nc", "a\nB\nc\nd"),               // no trailing newline, append at end
        ("a\nb\nc\n", "a\nc\n"),                 // pure deletion in the middle
        ("a\nb\nc\n", ""),                       // everything deleted
        ("", "x\ny\n"),                          // everything added
        ("a\nb\nc\nd\n", "a\nb\nc"),             // tail deleted, last line loses its break
        ("x\n", "y\nx\ny\n"),
    ];
    for (a, b) in cases {
        let mut v = view(a, b);
        v.set_editable(true);
        let mut guard = 0;
        while v.hunk_count() > 0 {
            let before = v.modified_text().to_string();
            v.revert_hunk(0);
            guard += 1;
            assert!(guard < 20, "stuck reverting {a:?} -> {b:?}");
            assert_ne!(v.modified_text(), before, "revert changed nothing for {a:?} -> {b:?}");
        }
        assert_eq!(v.modified_text().trim_end_matches('\n'), a.trim_end_matches('\n'), "{a:?} -> {b:?}");
    }
}

#[test]
fn revert_is_a_no_op_when_not_editable() {
    let mut v = view(ORIG, MODI);
    v.revert_hunk(0);
    assert_eq!(v.modified_text(), MODI);
}

#[test]
fn collapsed_diff_keeps_the_edited_region_open() {
    let a: String = (0..60).map(|i| format!("line {i}\n")).collect();
    let b = a.replace("line 30\n", "line 30 changed\n");
    let mut v = view(&a, &b);
    v.set_collapse_unchanged(true);
    v.set_editable(true);
    let rows = v.row_count();
    assert!(rows < 20, "collapsed rows {rows}");
    type_text(&mut v, "x"); // caret is at the very top (an unchanged, folded run start)
    assert_eq!(v.hunk_count(), 2);
    assert!(v.modified_text().starts_with("xline 0"));
}

#[test]
fn inline_mode_edits_the_modified_lines() {
    let mut v = view("a\nb\n", "a\nb\n");
    v.set_mode(DiffMode::Inline);
    v.set_editable(true);
    type_text(&mut v, "Z");
    assert_eq!(v.modified_text(), "Za\nb\n");
}

#[test]
fn editable_diff_screenshot() {
    let mut v = view(ORIG, MODI);
    v.set_editable(true);
    let (x, y) = point(&v, 1, true);
    click(&mut v, x, y);
    key(&mut v, Key::End, Mods::SHIFT);
    let frame = v.paint();
    let img = raster::render(&frame, &mut v.glyphs);
    let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../target/shots");
    std::fs::create_dir_all(&dir).unwrap();
    img.save_png(&dir.join("diff_editable.png")).unwrap();
}
