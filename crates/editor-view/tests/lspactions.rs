//! The host-facing side of the language-server actions: events out, results in.

use editor_syntax::Lang;
use editor_view::raster;
use editor_view::{EditorView, InputEvent, Key, Mods, PeekData, PickerData, ViewEvent, ViewSymbol};
use std::path::PathBuf;

const SRC: &str = "fn alpha() {\n    let value = 1;\n    beta(value);\n}\n\nfn beta(x: i32) -> i32 {\n    x + 1\n}\n";

fn view() -> EditorView {
    let mut v = EditorView::new(SRC, 1.0, 900.0, 500.0);
    v.set_language(Some(Lang::Rust));
    v.options.cursor_blink = false;
    v.features.rename = true;
    v.features.references = true;
    v.features.code_actions = true;
    v.features.format = true;
    v.features.symbols = true;
    v.features.definition = true;
    v
}

fn key(v: &mut EditorView, k: Key, m: Mods) {
    v.handle(InputEvent::Key { key: k, mods: m });
}

fn put(v: &mut EditorView, off: usize) {
    use editor_core::{Selection, SelectionSet};
    v.editor.set_selections(SelectionSet::single(Selection::caret(off)));
}

fn events(v: &mut EditorView) -> Vec<ViewEvent> {
    v.drain_events()
}

#[test]
fn rename_prompt_prefills_the_word_and_submits_the_new_name() {
    let mut v = view();
    let off = SRC.find("value").unwrap() + 2;
    put(&mut v, off);
    key(&mut v, Key::F(2), Mods::NONE);
    assert!(v.picker.is_some());
    assert_eq!(v.picker.as_ref().unwrap().field.text(), "value");
    // replace the prefilled name
    key(&mut v, Key::Char('a'), Mods::CTRL);
    v.handle(InputEvent::Text("amount".into()));
    key(&mut v, Key::Enter, Mods::NONE);
    assert!(v.picker.is_none());
    let ev = events(&mut v);
    assert!(ev.contains(&ViewEvent::RequestRename { offset: off, new_name: "amount".into() }), "{ev:?}");
}

#[test]
fn rename_escape_cancels_and_off_symbol_explains() {
    let mut v = view();
    put(&mut v, SRC.find("value").unwrap());
    key(&mut v, Key::F(2), Mods::NONE);
    key(&mut v, Key::Escape, Mods::NONE);
    assert!(events(&mut v).iter().all(|e| !matches!(e, ViewEvent::RequestRename { .. })));
    put(&mut v, SRC.find("{\n    let").unwrap() + 1); // between tokens, not on a word
    v.features.rename = false;
    key(&mut v, Key::F(2), Mods::NONE);
    assert!(v.hover.as_ref().is_some_and(|h| h.text.contains("language server")));
}

#[test]
fn shortcuts_emit_the_matching_requests() {
    let mut v = view();
    let off = SRC.find("beta(value)").unwrap();
    put(&mut v, off);
    key(&mut v, Key::F(12), Mods::SHIFT);
    key(&mut v, Key::F(12), Mods::ALT);
    key(&mut v, Key::Char('.'), Mods::CTRL);
    key(&mut v, Key::Char('f'), Mods::ALT_SHIFT);
    let ev = events(&mut v);
    assert!(ev.contains(&ViewEvent::RequestReferences { offset: off }));
    assert!(ev.contains(&ViewEvent::RequestPeek { offset: off }));
    assert!(ev.contains(&ViewEvent::RequestCodeActions { start: off, end: off }));
    assert!(ev.contains(&ViewEvent::RequestFormat { range: None }));
    // a selection formats just that range
    key(&mut v, Key::Right, Mods::SHIFT);
    key(&mut v, Key::Right, Mods::SHIFT);
    key(&mut v, Key::Char('f'), Mods::ALT_SHIFT);
    assert!(events(&mut v).contains(&ViewEvent::RequestFormat { range: Some((off, off + 2)) }));
}

#[test]
fn actions_say_so_when_the_server_cannot() {
    let mut v = EditorView::new(SRC, 1.0, 900.0, 500.0);
    for (k, m) in [(Key::F(12), Mods::SHIFT), (Key::Char('.'), Mods::CTRL), (Key::F(12), Mods::ALT)] {
        key(&mut v, k, m);
        assert!(v.hover.is_some(), "{k:?}");
        v.hover = None;
    }
    assert!(events(&mut v).is_empty());
}

#[test]
fn server_edits_apply_as_one_undo_step() {
    let mut v = view();
    let a = SRC.find("value").unwrap();
    let b = SRC.rfind("value").unwrap();
    assert!(v.apply_text_edits(vec![(b, b + 5, "amount".into()), (a, a + 5, "amount".into())]));
    let t = v.editor.text();
    assert!(t.contains("let amount = 1;") && t.contains("beta(amount);"), "{t}");
    key(&mut v, Key::Char('z'), Mods::CTRL);
    assert_eq!(v.editor.text(), SRC, "one undo reverts both edits");
    // overlapping edits are refused
    assert!(!v.apply_text_edits(vec![(0, 10, "x".into()), (5, 12, "y".into())]));
    assert_eq!(v.editor.text(), SRC);
    v.options.read_only = true;
    assert!(!v.apply_text_edits(vec![(0, 1, "x".into())]));
}

#[test]
fn symbols_open_a_picker_that_jumps() {
    let mut v = view();
    key(&mut v, Key::Char('o'), Mods::CTRL_SHIFT);
    assert!(events(&mut v).contains(&ViewEvent::RequestSymbols));
    let beta = SRC.find("fn beta").unwrap();
    v.show_symbols(vec![
        ViewSymbol { name: "alpha".into(), kind: "function".into(), start: 0, end: beta - 2, depth: 0 },
        ViewSymbol { name: "beta".into(), kind: "function".into(), start: beta, end: SRC.len(), depth: 0 },
    ]);
    let p = v.picker.as_ref().expect("picker");
    assert_eq!(p.items.len(), 2);
    assert_eq!(p.items[1].data, PickerData::Offset(beta));
    // typing filters, Enter jumps
    v.handle(InputEvent::Text("bet".into()));
    key(&mut v, Key::Enter, Mods::NONE);
    assert_eq!(v.editor.selections().primary().head, beta);
}

#[test]
fn peek_shows_code_and_enter_asks_the_host_to_open_it() {
    let mut v = view();
    put(&mut v, SRC.find("beta(value)").unwrap());
    v.show_peek(PeekData { title: "src/lib.rs — beta".into(), text: "fn beta(x: i32) -> i32 {\n    x + 1\n}".into(), first_line: 5, focus: 0, lang: Some(Lang::Rust) });
    let frame = v.paint();
    let img = raster::render(&frame, &mut v.glyphs);
    let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../target/shots");
    std::fs::create_dir_all(&dir).unwrap();
    img.save_png(&dir.join("lsp_peek.png")).unwrap();
    key(&mut v, Key::Enter, Mods::NONE);
    assert!(v.peek.is_none());
    assert!(events(&mut v).contains(&ViewEvent::PeekOpen));
    v.show_peek(PeekData { title: "x".into(), text: "a".into(), first_line: 0, focus: 0, lang: None });
    key(&mut v, Key::Escape, Mods::NONE);
    assert!(v.peek.is_none());
}
