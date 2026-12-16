//! Right-to-left text in the view: where carets, clicks, selections and
//! glyphs end up.

use editor_core::{Selection, SelectionSet};
use editor_view::raster;
use editor_view::{Color, EditorView, InputEvent, Item, Key, Mods, MouseButton};
use std::path::PathBuf;

fn view(text: &str) -> EditorView {
    let mut v = EditorView::new(text, 1.0, 900.0, 300.0);
    v.options.cursor_blink = false;
    v
}

fn select(v: &mut EditorView, a: usize, b: usize) {
    v.editor.set_selections(SelectionSet::single(Selection::new(a, b)));
}

/// Glyphs of the first text row as `(x, char)`, left to right.
fn row_glyphs(v: &mut EditorView) -> Vec<(f32, char)> {
    let y0 = v.geometry().text.y;
    let frame = v.paint();
    let mut out: Vec<(f32, char)> = frame
        .layers
        .iter()
        .flat_map(|l| l.items.iter())
        .filter_map(|it| match it {
            Item::Glyph { x, y, ch, .. } if (*y - y0).abs() < 1.0 && *x > v.geometry().text.x => Some((*x, *ch)),
            _ => None,
        })
        .collect();
    out.sort_by(|a, b| a.0.total_cmp(&b.0));
    out
}

fn selection_rects(v: &mut EditorView) -> Vec<(f32, f32)> {
    let y0 = v.geometry().text.y;
    let col: Color = v.theme.selection;
    let frame = v.paint();
    let mut out: Vec<(f32, f32)> = frame
        .layers
        .iter()
        .flat_map(|l| l.items.iter())
        .filter_map(|it| match it {
            Item::Rect { rect, color } if *color == col && (rect.y - y0).abs() < 1.0 && rect.h < 40.0 => Some((rect.x, rect.x + rect.w)),
            _ => None,
        })
        .collect();
    out.sort_by(|a, b| a.0.total_cmp(&b.0));
    out
}

#[test]
fn a_hebrew_word_is_drawn_right_to_left() {
    let mut v = view("שלום");
    let g = row_glyphs(&mut v);
    let chars: String = g.iter().map(|x| x.1).collect();
    // from the left: ם ו ל ש
    assert_eq!(chars, "םולש");
}

#[test]
fn arabic_letters_are_drawn_in_their_joined_forms() {
    let mut v = view("مرحبا");
    let chars: Vec<char> = row_glyphs(&mut v).into_iter().map(|x| x.1).collect();
    // right to left the word reads meem(initial) reh(final) hah(initial) beh(medial) alef(final)
    assert_eq!(chars, ['\u{FE8E}', '\u{FE92}', '\u{FEA3}', '\u{FEAE}', '\u{FEE3}']);
}

#[test]
fn english_around_hebrew_keeps_its_order() {
    let mut v = view("ab שלום cd");
    let chars: String = row_glyphs(&mut v).into_iter().map(|x| x.1).collect();
    assert_eq!(chars, "abםולשcd");
}

#[test]
fn caret_and_click_agree_in_mixed_text() {
    let mut v = view("ab שלום cd");
    let g = v.geometry();
    let y = g.text.y + 2.0;
    let n = v.editor.buffer().len_chars();
    for off in 0..=n {
        let (x, _) = v.xy_of_offset(off);
        v.handle(InputEvent::MouseDown { x: x + 0.5, y, button: MouseButton::Left, mods: Mods::NONE });
        v.handle(InputEvent::MouseUp { x, y, button: MouseButton::Left });
        // at a run boundary two logical positions share one screen position: either is right
        let head = v.editor.selections().primary().head;
        assert_eq!(v.xy_of_offset(head).0, x, "click at the caret position of offset {off} landed at offset {head}");
        if head != off {
            assert!([3, 7].contains(&off) && [3, 7].contains(&head), "only the run boundary is ambiguous: {off} vs {head}");
        }
    }
}

#[test]
fn the_caret_before_the_first_hebrew_letter_is_on_its_right_edge() {
    let v = view("שלום");
    let g = v.geometry();
    let (x0, _) = v.xy_of_offset(0);
    let (x4, _) = v.xy_of_offset(4);
    // offset 0 (before the first letter) is the right end of the word, offset 4 (after the last) the left end
    assert_eq!(x0, g.text.x + g.text_pad + 4.0 * g.cell_w);
    assert_eq!(x4, g.text.x + g.text_pad);
}

#[test]
fn a_selection_inside_a_run_is_one_block_and_across_runs_two() {
    let mut v = view("ab שלום cd");
    let g = v.geometry();
    let x0 = g.text.x + g.text_pad;
    let cw = g.cell_w;
    select(&mut v, 3, 7); // the whole hebrew word
    let r = selection_rects(&mut v);
    assert_eq!(r.len(), 1, "{r:?}");
    assert!((r[0].0 - (x0 + 3.0 * cw)).abs() < 0.6 && (r[0].1 - (x0 + 7.0 * cw)).abs() < 0.6);
    select(&mut v, 1, 4); // 'b', the space and the first hebrew letter
    let r = selection_rects(&mut v);
    assert_eq!(r.len(), 2, "{r:?}");
    let shot = |v: &mut EditorView, name: &str| {
        let frame = v.paint();
        let img = raster::render(&frame, &mut v.glyphs);
        let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../target/shots");
        std::fs::create_dir_all(&dir).unwrap();
        img.save_png(&dir.join(format!("{name}.png"))).unwrap();
    };
    shot(&mut v, "bidi_selection");
}

#[test]
fn typing_in_a_right_to_left_line_edits_logically() {
    let mut v = view("שלום");
    v.editor.set_selections(SelectionSet::single(Selection::caret(4)));
    v.handle(InputEvent::Text("!".into()));
    assert_eq!(v.editor.text(), "שלום!");
    v.handle(InputEvent::Key { key: Key::Left, mods: Mods::NONE });
    assert_eq!(v.editor.selections().primary().head, 4, "arrow keys move logically");
}

#[test]
fn wrapped_lines_and_bidi_off_keep_logical_order() {
    let mut v = view("שלום");
    v.options.bidi = false;
    let chars: String = row_glyphs(&mut v).into_iter().map(|x| x.1).collect();
    assert_eq!(chars, "שלום");

    let long = "שלום ".repeat(40);
    let mut v = view(&long);
    v.options.word_wrap = true;
    v.set_size(300.0, 300.0);
    assert!(v.bidi_line(0).is_none(), "a wrapped line is shown in logical order");
}

#[test]
fn left_to_right_lines_are_untouched() {
    let mut v = view("fn main() {}");
    assert!(v.bidi_line(0).is_none());
    let chars: String = row_glyphs(&mut v).into_iter().map(|x| x.1).collect();
    assert_eq!(chars, "fnmain(){}");
}

#[test]
fn a_rendered_line_of_mixed_scripts() {
    let mut v = view("let name = \"مرحبا بالعالم\"; // שלום עולם (hello)\n");
    v.set_language(Some(editor_syntax::Lang::Rust));
    let frame = v.paint();
    let img = raster::render(&frame, &mut v.glyphs);
    let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../target/shots");
    std::fs::create_dir_all(&dir).unwrap();
    img.save_png(&dir.join("bidi_mixed.png")).unwrap();
}

// ---- ligatures --------------------------------------------------------------------------------

use editor_view::GlyphCache;

fn ligature_font() -> Option<Vec<u8>> {
    std::fs::read(std::env::var_os("KODEMILL_TEST_LIGATURE_FONT")?).ok()
}

fn glyph_chars(v: &mut EditorView) -> Vec<char> {
    row_glyphs(v).into_iter().map(|x| x.1).collect()
}

const LIG_LINE: &str = "if a != b -> c == d => e >= f && g www\n";

#[test]
fn ligatures_are_off_by_default_and_change_nothing_without_a_ligature_font() {
    let mut v = view(LIG_LINE);
    assert!(!v.options.ligatures);
    let plain = glyph_chars(&mut v);
    v.options.ligatures = true;
    // the system default font may or may not have ligatures; with ligatures on, every drawn
    // char is either the original or a virtual glyph standing in for a run of them
    let on = glyph_chars(&mut v);
    assert!(on.iter().all(|c| plain.contains(c) || *c as u32 >= 0x10_0000), "{on:?}");
    v.options.ligatures = false;
    assert_eq!(glyph_chars(&mut v), plain);
}

#[test]
fn a_ligature_font_draws_virtual_glyphs_for_symbol_runs() {
    let Some(font) = ligature_font() else {
        eprintln!("KODEMILL_TEST_LIGATURE_FONT not set: skipped");
        return;
    };
    let mut v = view(LIG_LINE);
    let size = v.glyphs.metrics().font_size;
    v.glyphs = GlyphCache::with_fonts(Some("Fira Code"), size, vec![font]);
    let plain = glyph_chars(&mut v);
    assert!(plain.iter().all(|c| (*c as u32) < 0x10_0000));

    v.options.ligatures = true;
    let lig = glyph_chars(&mut v);
    let virtuals = lig.iter().filter(|c| **c as u32 >= 0x10_0000).count();
    assert!(virtuals >= 6, "expected glyphs for != -> == => >= && www, got {virtuals}: {lig:?}");
    // the letters around the symbol runs are still plain
    assert!(lig.contains(&'i') && lig.contains(&'f') && lig.contains(&'a'));

    // the grid does not move: caret positions are the same with and without ligatures
    let before = v.xy_of_offset(12);
    v.options.ligatures = false;
    assert_eq!(v.xy_of_offset(12), before);
    v.options.ligatures = true;

    // look at it: the same line with and without ligatures
    let shot = |v: &mut EditorView, name: &str| {
        let frame = v.paint();
        let img = raster::render(&frame, &mut v.glyphs);
        let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../target/shots");
        std::fs::create_dir_all(&dir).unwrap();
        img.save_png(&dir.join(format!("{name}.png"))).unwrap();
    };
    shot(&mut v, "lig_on");
    v.options.ligatures = false;
    shot(&mut v, "lig_off");
}

#[test]
fn editing_a_ligature_run_replans_it() {
    let Some(font) = ligature_font() else {
        return;
    };
    let mut v = view("a -> b\n");
    let size = v.glyphs.metrics().font_size;
    v.glyphs = GlyphCache::with_fonts(Some("Fira Code"), size, vec![font]);
    v.options.ligatures = true;
    let before = glyph_chars(&mut v);
    assert!(before.iter().any(|c| *c as u32 >= 0x10_0000));
    // break the arrow: "a - > b"
    v.editor.set_selections(SelectionSet::single(Selection::caret(3)));
    v.handle(InputEvent::Text(" ".into()));
    let after = glyph_chars(&mut v);
    assert!(after.iter().all(|c| (*c as u32) < 0x10_0000), "a space splits the run: {after:?}");
}
