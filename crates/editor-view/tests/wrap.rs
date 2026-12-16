//! Soft wrap through the whole view: layout, caret movement, hit-testing,
//! folding, editing, painting.

use editor_core::{Selection, SelectionSet};
use editor_syntax::Lang;
use editor_view::raster::{self, Image};
use editor_view::{EditorView, InputEvent, Key, Mods};
use std::path::PathBuf;

const LONG: &str = "the quick brown fox jumps over the lazy dog and keeps running through the forest until the sun goes down behind the hills";

fn doc() -> String {
    format!("fn short() {{}}\n    // {LONG}\n{LONG}\nlast line\n")
}

fn shots() -> PathBuf {
    let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../target/shots");
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn wrapped(text: &str, w: f32) -> EditorView {
    let mut v = EditorView::new(text, 1.0, w, 500.0);
    v.set_language(Some(Lang::Rust));
    v.options.cursor_blink = false;
    v.options.minimap = false;
    v.options.word_wrap = true;
    v.handle(InputEvent::Resize { width: w, height: 500.0 });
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

fn caret(v: &EditorView) -> usize {
    v.editor.selections().primary().head
}

fn put_caret(v: &mut EditorView, offset: usize) {
    v.editor.set_selections(SelectionSet::single(Selection::caret(offset)));
}

#[test]
fn long_lines_take_several_rows_and_there_is_no_horizontal_scroll() {
    let mut v = wrapped(&doc(), 600.0);
    assert!(v.wrap_active());
    let lines = v.editor.buffer().len_lines();
    assert!(v.total_rows() > lines + 2, "rows {} lines {}", v.total_rows(), lines);
    let g = v.geometry();
    assert!(g.hbar.is_none(), "wrapped text never needs a horizontal bar");
    // every wrapped row fits in the text area
    let segs = v.line_segs(2);
    assert!(segs.len() >= 2);
    for s in &segs {
        assert!(s.indent + (s.end_col - s.start_col) <= ((g.text.w - g.text_pad) / g.cell_w) as usize);
    }
    // continuation rows of the indented comment keep its indent
    let c = v.line_segs(1);
    assert_eq!(c[0].indent, 0);
    assert_eq!(c[1].indent, 4);
    shot(&mut v, "wrap_basic");
}

#[test]
fn toggle_word_wrap_with_alt_z() {
    let mut v = EditorView::new(&doc(), 1.0, 600.0, 500.0);
    v.options.minimap = false;
    let plain = v.total_rows();
    assert!(!v.wrap_active());
    key(&mut v, Key::Char('z'), Mods::ALT);
    assert!(v.wrap_active());
    assert!(v.total_rows() > plain);
    key(&mut v, Key::Char('z'), Mods::ALT);
    assert_eq!(v.total_rows(), plain);
}

#[test]
fn every_offset_round_trips_through_pixels() {
    let mut v = wrapped(&doc(), 600.0);
    let n = v.editor.buffer().len_chars();
    for off in 0..=n {
        let (x, y) = v.xy_of_offset(off);
        // scroll so the row is on screen
        put_caret(&mut v, off);
        v.reveal_caret();
        let (x2, y2) = v.xy_of_offset(off);
        let _ = (x, y);
        assert_eq!(v.offset_at(x2 + 1.0, y2 + 1.0), off, "offset {off}");
    }
}

#[test]
fn up_and_down_move_by_display_row() {
    let mut v = wrapped(&doc(), 600.0);
    let line2 = v.editor.buffer().line_start(2);
    put_caret(&mut v, line2 + 5);
    let (r0, _) = v.row_of_offset(caret(&v));
    key(&mut v, Key::Down, Mods::NONE);
    let (r1, _) = v.row_of_offset(caret(&v));
    assert_eq!(r1, r0 + 1);
    // still on the same buffer line: this is the wrapped continuation
    assert_eq!(v.editor.buffer().offset_to_position(caret(&v)).line, 2);
    key(&mut v, Key::Up, Mods::NONE);
    assert_eq!(caret(&v), line2 + 5, "goal column survives the round trip");
    // Down through every row of the line, then into the next line
    let mut last = r0;
    for _ in 0..v.line_segs(2).len() {
        key(&mut v, Key::Down, Mods::NONE);
        let (r, _) = v.row_of_offset(caret(&v));
        assert_eq!(r, last + 1);
        last = r;
    }
    assert_eq!(v.editor.buffer().offset_to_position(caret(&v)).line, 3);
}

#[test]
fn up_at_the_first_row_and_down_at_the_last_go_to_the_document_edges() {
    let mut v = wrapped(&doc(), 600.0);
    put_caret(&mut v, 3);
    key(&mut v, Key::Up, Mods::NONE);
    assert_eq!(caret(&v), 0);
    let end = v.editor.buffer().len_chars();
    put_caret(&mut v, end);
    key(&mut v, Key::Down, Mods::NONE);
    assert_eq!(caret(&v), end);
}

#[test]
fn home_and_end_work_on_the_display_row() {
    let mut v = wrapped(&doc(), 600.0);
    let segs = v.line_segs(2);
    let ls = v.editor.buffer().line_start(2);
    let mid = ls + segs[1].start_col + 3;
    put_caret(&mut v, mid);
    key(&mut v, Key::Home, Mods::NONE);
    assert_eq!(caret(&v), ls + segs[1].start_col, "Home goes to the start of the row");
    key(&mut v, Key::End, Mods::NONE);
    let (row_after, _) = v.row_of_offset(caret(&v));
    let (row_mid, _) = v.row_of_offset(mid);
    assert_eq!(row_after, row_mid, "End stays on the row");
    // End on the last row is the end of the line
    let last = segs.last().unwrap();
    put_caret(&mut v, ls + last.start_col + 1);
    key(&mut v, Key::End, Mods::NONE);
    assert_eq!(caret(&v), v.editor.buffer().line_end(2));
}

#[test]
fn shift_down_selects_across_rows_and_paints_every_row() {
    let mut v = wrapped(&doc(), 600.0);
    let ls = v.editor.buffer().line_start(2);
    put_caret(&mut v, ls);
    key(&mut v, Key::Down, Mods::SHIFT);
    key(&mut v, Key::Down, Mods::SHIFT);
    assert!(!v.editor.selections().primary().is_empty());
    let img = shot(&mut v, "wrap_selection");
    let g = v.geometry();
    let sel = v.theme.selection;
    let want = [sel.r, sel.g, sel.b];
    // rows 0 and 1 of the line are fully selected; sample just inside the first cell
    let (_, y0) = v.xy_of_offset(ls);
    for i in 0..2 {
        let y = (y0 + i as f32 * g.line_h + g.line_h - 2.0) as u32;
        let p = img.pixel((g.text.x + g.text_pad + 2.0) as u32, y);
        assert_eq!([p[0], p[1], p[2]], want, "row {i} not painted as selected");
    }
}

#[test]
fn folding_and_wrapping_agree_on_rows() {
    let src = format!("fn a() {{\n    let x = \"{LONG}\";\n    let y = 1;\n}}\nfn b() {{\n    z;\n}}\n");
    let mut v = wrapped(&src, 500.0);
    let before = v.total_rows();
    put_caret(&mut v, 3);
    key(&mut v, Key::Char('['), Mods::CTRL_SHIFT); // fold at caret
    let after = v.total_rows();
    assert!(after < before, "folding removes rows ({before} -> {after})");
    for r in 0..after {
        let (line, _) = v.row_line_seg(r);
        assert!(!v.folds.is_hidden(line), "row {r} shows hidden line {line}");
    }
    assert_eq!(v.line_row(4), v.line_row(0) + 2, "line `fn b` follows the folded header");
    key(&mut v, Key::Char(']'), Mods::CTRL_SHIFT);
    assert_eq!(v.total_rows(), before);
}

#[test]
fn editing_and_resizing_relayout() {
    let mut v = wrapped(&doc(), 600.0);
    let rows = v.total_rows();
    let end0 = v.editor.buffer().line_end(0);
    put_caret(&mut v, end0);
    v.handle(InputEvent::Text(format!(" // {LONG} {LONG}")));
    assert!(v.total_rows() > rows);
    key(&mut v, Key::Char('z'), Mods::CTRL);
    assert_eq!(v.total_rows(), rows, "undo restores the layout");
    let narrow = {
        v.handle(InputEvent::Resize { width: 350.0, height: 500.0 });
        v.total_rows()
    };
    assert!(narrow > rows);
    v.handle(InputEvent::Resize { width: 900.0, height: 500.0 });
    assert!(v.total_rows() < narrow);
}

#[test]
fn clicking_a_continuation_row_puts_the_caret_there() {
    let mut v = wrapped(&doc(), 600.0);
    let segs = v.line_segs(2);
    let ls = v.editor.buffer().line_start(2);
    let target = ls + segs[1].start_col + 4;
    let (x, y) = v.xy_of_offset(target);
    v.handle(InputEvent::MouseDown { x: x + 1.0, y: y + 1.0, button: editor_view::MouseButton::Left, mods: Mods::NONE });
    assert_eq!(caret(&v), target);
}

#[test]
fn tabs_and_wide_characters_wrap_by_cells() {
    let src = format!("\t\t{}\n日本語日本語日本語日本語日本語日本語日本語日本語日本語日本語日本語日本語\n", "word ".repeat(30));
    let mut v = wrapped(&src, 420.0);
    let g = v.geometry();
    let cols = ((g.text.w - g.text_pad) / g.cell_w) as usize;
    for line in 0..2 {
        for s in v.line_segs(line) {
            assert!(s.indent <= cols / 2);
        }
    }
    assert!(v.line_segs(1).len() >= 2);
    let n = v.editor.buffer().len_chars();
    for off in (0..=n).step_by(3) {
        put_caret(&mut v, off);
        v.reveal_caret();
        let (x, y) = v.xy_of_offset(off);
        assert_eq!(v.offset_at(x + 1.0, y + 1.0), off, "offset {off}");
    }
    shot(&mut v, "wrap_tabs_wide");
}

#[test]
fn huge_documents_fall_back_to_no_wrap() {
    let text = "x\n".repeat(250_000);
    let mut v = EditorView::new(&text, 1.0, 600.0, 400.0);
    v.options.word_wrap = true;
    v.handle(InputEvent::Resize { width: 600.0, height: 400.0 });
    assert!(!v.wrap_active());
    assert_eq!(v.total_rows(), 250_001);
}
