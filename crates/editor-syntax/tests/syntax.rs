//! Behaviour tests of the public API: spans per language, incremental
//! reparsing, brackets, language tables and speed.

use editor_core::{Buffer, ByteEdit, Document, Edit, EditKind};
use editor_syntax::{CommentTokens, Highlighter, Lang, Span, TokenKind};
use std::path::Path;
use std::time::Instant;
use TokenKind::*;

// ---- helpers ---------------------------------------------------------------

fn highlighter(lang: Lang, text: &str) -> (Buffer, Highlighter) {
    let buf = Buffer::new(text);
    let mut h = Highlighter::new(lang);
    h.reparse(&buf, &[]);
    (buf, h)
}

fn all_spans(h: &Highlighter, buf: &Buffer) -> Vec<Vec<Span>> {
    h.spans_for_lines(buf, 0, buf.len_lines())
}

/// Spans of one line as `(start_col, end_col, kind)`.
fn line(lang: Lang, text: &str, line: usize) -> Vec<(usize, usize, TokenKind)> {
    let (buf, h) = highlighter(lang, text);
    let spans = all_spans(&h, &buf);
    spans[line].iter().map(|s| (s.start_col, s.end_col, s.kind)).collect()
}

#[track_caller]
fn assert_has(got: &[(usize, usize, TokenKind)], want: &[(usize, usize, TokenKind)]) {
    for w in want {
        assert!(got.contains(w), "missing {w:?} in {got:?}");
    }
}

fn flatten(changes: &[editor_core::ChangeRecord]) -> Vec<ByteEdit> {
    changes.iter().flat_map(|c| c.byte_edits.iter().copied()).collect()
}

/// Feed the pending changes of `doc` to `h`, then compare with a fresh parse.
#[track_caller]
fn sync_and_compare(doc: &mut Document, h: &mut Highlighter, lang: Lang, what: &str) {
    let edits = flatten(&doc.take_changes());
    h.reparse(doc.buffer(), &edits);
    let buf = doc.buffer();
    let mut fresh = Highlighter::new(lang);
    fresh.reparse(buf, &[]);
    assert_eq!(
        all_spans(h, buf),
        all_spans(&fresh, buf),
        "spans differ from a fresh parse after {what}; text:\n{}",
        buf.to_string_lossless()
    );
    assert_eq!(h.has_errors(), fresh.has_errors(), "has_errors differs after {what}");
}

fn doc_and_highlighter(lang: Lang, text: &str) -> (Document, Highlighter) {
    let mut doc = Document::new(text);
    let mut h = Highlighter::new(lang);
    h.reparse(doc.buffer(), &[]);
    doc.take_changes();
    (doc, h)
}

// ---- spans per language ----------------------------------------------------

#[test]
fn rust_spans_use_char_columns() {
    // `é` is two bytes: byte columns and char columns differ from col 7 on.
    let src = "let ééé = \"s\"; // c\nlet n = 42;\nfoo(n);\nfn f(self, y: i32) {}\n#[derive(Debug)]\nprintln!(\"x\");";
    let (buf, h) = highlighter(Lang::Rust, src);
    let s = all_spans(&h, &buf);
    let l = |i: usize| s[i].iter().map(|s| (s.start_col, s.end_col, s.kind)).collect::<Vec<_>>();
    assert_has(&l(0), &[(0, 3, Keyword), (10, 13, String), (15, 19, Comment)]);
    assert_has(&l(1), &[(0, 3, Keyword), (8, 10, Number)]);
    assert_has(&l(2), &[(0, 3, Function)]);
    assert_has(&l(3), &[(0, 2, Keyword), (3, 4, Function), (5, 9, Keyword), (11, 12, Parameter), (14, 17, Type)]);
    assert_has(&l(4), &[(2, 8, Attribute), (9, 14, Type)]);
    assert_has(&l(5), &[(0, 8, Macro), (9, 12, String)]);
    assert!(!h.has_errors());
}

#[test]
fn rust_escapes_and_multiline_tokens_are_split_per_line() {
    let src = "let s = \"a\\nb\";\n/* one\n two\n three */ fn x() {}\nlet t = \"p\nq\";";
    let (buf, h) = highlighter(Lang::Rust, src);
    let s = all_spans(&h, &buf);
    let l = |i: usize| s[i].iter().map(|s| (s.start_col, s.end_col, s.kind)).collect::<Vec<_>>();
    assert_has(&l(0), &[(8, 10, String), (10, 12, Escape), (12, 14, String)]);
    assert_eq!(l(1), vec![(0, 6, Comment)]);
    assert_eq!(l(2), vec![(0, 4, Comment)]);
    assert_has(&l(3), &[(0, 9, Comment), (10, 12, Keyword)]);
    assert_eq!(l(4)[1..], [(8, 10, String)]);
    assert_eq!(l(5)[0], (0, 2, String));
    // Sorted and non-overlapping on every line.
    for spans in &s {
        for w in spans.windows(2) {
            assert!(w[0].end_col <= w[1].start_col, "{spans:?}");
        }
    }
}

#[test]
fn json_spans() {
    let l = line(Lang::Json, "{\"é\": [1, true, null, \"x\"]}", 0);
    assert_has(&l, &[(1, 4, String), (7, 8, Number), (10, 14, Constant), (16, 20, Constant), (22, 25, String)]);
}

#[test]
fn javascript_spans() {
    let src = "// héllo\nconst f = (a) => `t${a}`; class A extends B { m() { return this.x + 1 } }\nfoo(\"é\", 1.5);";
    let (buf, h) = highlighter(Lang::JavaScript, src);
    let s = all_spans(&h, &buf);
    let l = |i: usize| s[i].iter().map(|s| (s.start_col, s.end_col, s.kind)).collect::<Vec<_>>();
    assert_eq!(l(0), vec![(0, 8, Comment)]);
    assert_has(&l(1), &[(0, 5, Keyword), (6, 7, Function), (17, 19, String), (26, 31, Keyword), (32, 33, Type)]);
    assert_has(&l(2), &[(0, 3, Function), (4, 7, String), (9, 12, Number)]);
}

#[test]
fn typescript_and_tsx_spans() {
    let src = "interface I { a: string }\nfunction f(x: number): void { return 1 }";
    let (buf, h) = highlighter(Lang::TypeScript, src);
    let s = all_spans(&h, &buf);
    let l = |i: usize| s[i].iter().map(|s| (s.start_col, s.end_col, s.kind)).collect::<Vec<_>>();
    assert_has(&l(0), &[(0, 9, Keyword), (10, 11, Type), (17, 23, Type)]);
    assert_has(&l(1), &[(0, 8, Keyword), (9, 10, Function), (11, 12, Parameter), (14, 20, Type)]);
    assert!(!h.has_errors());

    let l = line(Lang::Tsx, "const a = <div className=\"x\">{b}</div>;", 0);
    assert_has(&l, &[(0, 5, Keyword), (11, 14, Tag), (15, 24, Attribute), (25, 28, String)]);
}

#[test]
fn python_spans_and_multiline_docstring() {
    let src = "# é c\ndef foo(a, b=1):\n    \"\"\"doc\n    more\"\"\"\n    return 'é' + x\n";
    let (buf, h) = highlighter(Lang::Python, src);
    let s = all_spans(&h, &buf);
    let l = |i: usize| s[i].iter().map(|s| (s.start_col, s.end_col, s.kind)).collect::<Vec<_>>();
    assert_eq!(l(0), vec![(0, 5, Comment)]);
    assert_has(&l(1), &[(0, 3, Keyword), (4, 7, Function), (13, 14, Number)]);
    assert_eq!(l(2), vec![(4, 10, String)]);
    assert_eq!(l(3), vec![(0, 11, String)]);
    assert_has(&l(4), &[(4, 10, Keyword), (11, 14, String)]);
}

#[test]
fn toml_spans() {
    let src = "# c\n[package]\nname = \"é\"\nn = 12\nok = true";
    let (buf, h) = highlighter(Lang::Toml, src);
    let s = all_spans(&h, &buf);
    let l = |i: usize| s[i].iter().map(|s| (s.start_col, s.end_col, s.kind)).collect::<Vec<_>>();
    assert_eq!(l(0), vec![(0, 3, Comment)]);
    assert_has(&l(1), &[(1, 8, Property)]);
    assert_eq!(l(2), vec![(0, 4, Property), (5, 6, Operator), (7, 10, String)]);
    assert_has(&l(3), &[(4, 6, Number)]);
    assert_has(&l(4), &[(5, 9, Constant)]);
}

#[test]
fn css_spans() {
    let src = "/* é */\n.a > b { margin: 10px; }\n@media (min-width: 1px) { a { x: y } }";
    let (buf, h) = highlighter(Lang::Css, src);
    let s = all_spans(&h, &buf);
    let l = |i: usize| s[i].iter().map(|s| (s.start_col, s.end_col, s.kind)).collect::<Vec<_>>();
    assert_eq!(l(0), vec![(0, 7, Comment)]);
    assert_has(&l(1), &[(1, 2, Property), (3, 4, Operator), (5, 6, Tag), (9, 15, Property), (17, 19, Number)]);
    assert_has(&l(2), &[(0, 6, Keyword)]);
}

#[test]
fn html_spans_and_multiline_comment() {
    let src = "<!-- é\n c -->\n<div class=\"a\">é</div>";
    let (buf, h) = highlighter(Lang::Html, src);
    let s = all_spans(&h, &buf);
    let l = |i: usize| s[i].iter().map(|s| (s.start_col, s.end_col, s.kind)).collect::<Vec<_>>();
    assert_eq!(l(0), vec![(0, 6, Comment)]);
    assert_eq!(l(1), vec![(0, 6, Comment)]);
    assert_has(&l(2), &[(1, 4, Tag), (5, 10, Attribute), (12, 13, String), (18, 21, Tag)]);
}

#[test]
fn bash_spans() {
    let src = "# é\nif [ -f x ]; then echo \"hi\" ; fi\nfoo() { ls -l; }";
    let (buf, h) = highlighter(Lang::Bash, src);
    let s = all_spans(&h, &buf);
    let l = |i: usize| s[i].iter().map(|s| (s.start_col, s.end_col, s.kind)).collect::<Vec<_>>();
    assert_eq!(l(0), vec![(0, 3, Comment)]);
    assert_has(&l(1), &[(0, 2, Keyword), (13, 17, Keyword), (18, 22, Function), (23, 27, String), (30, 32, Keyword)]);
    assert_has(&l(2), &[(0, 3, Function)]);
}

#[test]
fn go_spans_and_raw_string_split() {
    let src = "package main\n// é\nfunc main() { fmt.Println(\"a\", `raw\nline`) }\n";
    let (buf, h) = highlighter(Lang::Go, src);
    let s = all_spans(&h, &buf);
    let l = |i: usize| s[i].iter().map(|s| (s.start_col, s.end_col, s.kind)).collect::<Vec<_>>();
    assert_has(&l(0), &[(0, 7, Keyword)]);
    assert_eq!(l(1), vec![(0, 4, Comment)]);
    assert_has(&l(2), &[(0, 4, Keyword), (5, 9, Function), (18, 25, Function), (26, 29, String), (31, 35, String)]);
    assert_eq!(l(3)[0], (0, 5, String));
    assert!(!h.has_errors());
}

#[test]
fn c_spans_and_multiline_comment() {
    let src = "#include <stdio.h>\n/* é\n d */\nint main(void) { return 0x1F; }\n";
    let (buf, h) = highlighter(Lang::C, src);
    let s = all_spans(&h, &buf);
    let l = |i: usize| s[i].iter().map(|s| (s.start_col, s.end_col, s.kind)).collect::<Vec<_>>();
    assert_has(&l(0), &[(0, 8, Keyword), (9, 18, String)]);
    assert_eq!(l(1), vec![(0, 4, Comment)]);
    assert_eq!(l(2), vec![(0, 5, Comment)]);
    assert_has(&l(3), &[(0, 3, Type), (4, 8, Function), (17, 23, Keyword), (24, 28, Number)]);
}

#[test]
fn multibyte_char_before_a_token_on_the_same_line_in_every_language() {
    // Each `é` is 2 bytes, so a byte column would be off by one per `é`.
    let cases: [(Lang, &str, (usize, usize, TokenKind)); 7] = [
        (Lang::TypeScript, "let é: string = 1;", (7, 13, Type)),
        (Lang::Python, "x = 'é' + 'é'", (8, 9, Operator)),
        (Lang::Toml, "s = \"é\" # x", (8, 11, Comment)),
        (Lang::Css, "/* é */ a { }", (8, 9, Tag)),
        (Lang::Bash, "echo \"é\" # c", (9, 12, Comment)),
        (Lang::Go, "var s = \"é\" // c", (12, 16, Comment)),
        (Lang::C, "char *s = \"é\"; int n = 1;", (15, 18, Type)),
    ];
    for (lang, text, want) in cases {
        assert_has(&line(lang, text, 0), &[want]);
    }
    let l = line(Lang::Tsx, "const é = <b>é</b>; // x", 0);
    assert_has(&l, &[(20, 24, Comment)]);
}

#[test]
fn every_language_builds_and_parses_without_errors() {
    let samples = [
        (Lang::Rust, "fn main() {}\n"),
        (Lang::Json, "{\"a\": [1]}"),
        (Lang::JavaScript, "let a = 1;\n"),
        (Lang::TypeScript, "let a: number = 1;\n"),
        (Lang::Tsx, "let a = <b/>;\n"),
        (Lang::Python, "x = 1\n"),
        (Lang::Toml, "a = 1\n"),
        (Lang::Css, "a { b: c }\n"),
        (Lang::Html, "<p>x</p>\n"),
        (Lang::Bash, "echo hi\n"),
        (Lang::Go, "package main\n"),
        (Lang::C, "int x;\n"),
        (Lang::Yaml, "a: 1\n"),
        (Lang::Dockerfile, "FROM x\n"),
        (Lang::Java, "class A {}\n"),
        (Lang::Kotlin, "fun main() {}\n"),
        (Lang::CSharp, "class A {}\n"),
        (Lang::Terraform, "a = 1\n"),
        (Lang::Dart, "void main() {}\n"),
    ];
    assert_eq!(samples.len(), Lang::ALL.len());
    for (lang, text) in samples {
        let (buf, h) = highlighter(lang, text);
        assert_eq!(h.lang(), Some(lang), "{lang:?} has no usable grammar/query");
        assert!(!h.has_errors(), "{lang:?}");
        assert!(all_spans(&h, &buf).iter().any(|l| !l.is_empty()), "{lang:?} produced no spans");
    }
}

// ---- windows and the plain fallback ----------------------------------------

#[test]
fn window_matches_full_and_starts_inside_a_block_comment() {
    let src = "fn a() {}\n/* x\ny\nz */\nfn b() {}\nlet s = \"q\";";
    let (buf, h) = highlighter(Lang::Rust, src);
    let full = all_spans(&h, &buf);
    for first in 0..buf.len_lines() {
        for last in first..=buf.len_lines() {
            assert_eq!(h.spans_for_lines(&buf, first, last), full[first..last], "{first}..{last}");
        }
    }
    // The window opens in the middle of the comment.
    assert_eq!(h.spans_for_lines(&buf, 2, 3), vec![vec![Span::new(0, 1, Comment)]]);
    // Clamped and empty windows.
    assert_eq!(h.spans_for_lines(&buf, 4, 999).len(), buf.len_lines() - 4);
    assert!(h.spans_for_lines(&buf, 3, 3).is_empty());
    assert!(h.spans_for_lines(&buf, 5, 2).is_empty());
}

#[test]
fn plain_highlighter_has_no_spans_and_no_brackets() {
    let buf = Buffer::new("fn (a) {\n}\n");
    let mut h = Highlighter::plain();
    h.reparse(&buf, &[]);
    h.reparse_full(&buf);
    assert_eq!(h.lang(), None);
    assert_eq!(h.spans_for_lines(&buf, 0, 3), vec![vec![], vec![], vec![]]);
    assert!(!h.has_errors());
    assert_eq!(h.bracket_match(&buf, 3), None);
    assert_eq!(h.node_kind_at(&buf, 0), None);
}

#[test]
fn unparsed_highlighter_is_empty_and_errors_are_reported() {
    let buf = Buffer::new("fn (");
    let h = Highlighter::new(Lang::Rust);
    assert_eq!(h.spans_for_lines(&buf, 0, 1), vec![vec![]]);
    let (_, h) = highlighter(Lang::Rust, "fn (");
    assert!(h.has_errors());
    let (_, h) = highlighter(Lang::Rust, "fn a() {}");
    assert!(!h.has_errors());
}

#[test]
fn node_kinds() {
    let (buf, h) = highlighter(Lang::Rust, "let s = \"ab\";");
    assert_eq!(h.node_kind_at(&buf, 10), Some("string_content"));
    assert_eq!(h.node_kind_at(&buf, 0), Some("let"));
    assert_eq!(h.named_node_kind_at(&buf, 0), Some("let_declaration"));
    assert_eq!(h.named_node_kind_at(&buf, 4), Some("identifier"));
}

#[test]
fn empty_buffer_is_fine() {
    let (buf, h) = highlighter(Lang::Rust, "");
    assert_eq!(h.spans_for_lines(&buf, 0, 5), vec![vec![]]);
    assert!(!h.has_errors());
}

#[test]
fn crlf_lines_are_not_shifted() {
    let (buf, h) = highlighter(Lang::Rust, "let a = 1; // x\r\nlet b = \"é\";\r\n");
    let s = all_spans(&h, &buf);
    assert!(s[0].contains(&Span::new(11, 15, Comment)), "{:?}", s[0]);
    assert!(s[1].contains(&Span::new(8, 11, String)), "{:?}", s[1]);
}

// ---- incremental reparse ---------------------------------------------------

const RUST_SRC: &str = "// héllo\nfn main() {\n    let ñ = \"ab\";\n    foo(1, 2);\n    /* c */\n}\n";

#[test]
fn incremental_after_typing_deleting_pasting_and_undo() {
    let (mut doc, mut h) = doc_and_highlighter(Lang::Rust, RUST_SRC);
    let text = |d: &Document| d.buffer().to_string_lossless();

    // Type a new statement char by char (the parse is broken in between).
    let at = doc.buffer().line_start(3);
    for (i, c) in "bar(é);".chars().enumerate() {
        doc.apply(vec![Edit::insert(at + i, c.to_string())], None, EditKind::Typing).unwrap();
        sync_and_compare(&mut doc, &mut h, Lang::Rust, "typing");
    }
    // Open a string that swallows the rest, then close it.
    let q = doc.buffer().line_start(3) + 4;
    doc.apply(vec![Edit::insert(q, "\"")], None, EditKind::Typing).unwrap();
    sync_and_compare(&mut doc, &mut h, Lang::Rust, "opening a string");
    doc.apply(vec![Edit::insert(q + 1, "\"")], None, EditKind::Typing).unwrap();
    sync_and_compare(&mut doc, &mut h, Lang::Rust, "closing a string");
    // Backspace a few chars.
    for _ in 0..3 {
        let end = doc.buffer().line_end(3);
        doc.apply(vec![Edit::delete(end - 1, end)], None, EditKind::Deleting).unwrap();
        sync_and_compare(&mut doc, &mut h, Lang::Rust, "deleting");
    }
    // Paste multi-line text in the middle of a line, then delete it again.
    let mid = doc.buffer().line_start(2) + 8;
    let paste = "x + 1;\n    if é {\n        /* p\n    q */ 1\n    } else {";
    doc.apply(vec![Edit::insert(mid, paste)], None, EditKind::Other).unwrap();
    sync_and_compare(&mut doc, &mut h, Lang::Rust, "multi-line paste");
    let del = doc.buffer().line_start(1)..doc.buffer().line_start(4) + 3;
    doc.apply(vec![Edit::delete(del.start, del.end)], None, EditKind::Other).unwrap();
    sync_and_compare(&mut doc, &mut h, Lang::Rust, "multi-line delete");
    // Several edits in one step (multi-cursor), in either order.
    let n = doc.buffer().len_chars();
    doc.apply(vec![Edit::insert(n, "\n// end"), Edit::insert(0, "// top\n"), Edit::replace(3, 6, "Z")], None, EditKind::Other)
        .unwrap();
    sync_and_compare(&mut doc, &mut h, Lang::Rust, "multi-edit");

    // Undo everything back to the start, then redo it all.
    let end_text = text(&doc);
    while doc.undo() {
        sync_and_compare(&mut doc, &mut h, Lang::Rust, "undo");
    }
    assert_eq!(text(&doc), RUST_SRC);
    while doc.redo() {
        sync_and_compare(&mut doc, &mut h, Lang::Rust, "redo");
    }
    assert_eq!(text(&doc), end_text);
}

#[test]
fn incremental_matches_fresh_in_other_languages() {
    let cases = [
        (Lang::Python, "def f(a):\n    return 'é' + a\n\nclass C:\n    pass\n"),
        (Lang::JavaScript, "const f = (a) => `x${a}é`;\nclass A { m() { return 1 } }\n"),
        (Lang::Json, "{\"a\": [1, 2, {\"b\": \"é\"}], \"c\": null}"),
        (Lang::Css, "a { color: red; }\n/* é */\nb > c { margin: 1px }\n"),
        (Lang::Html, "<div class=\"a\">é<p>x</p></div>\n"),
        (Lang::Toml, "[a]\nb = \"é\"\nc = [1, 2]\n"),
    ];
    for (lang, src) in cases {
        let (mut doc, mut h) = doc_and_highlighter(lang, src);
        let len = doc.buffer().len_chars();
        for (i, ins) in ["x", "\n", "é", "\"", "(", "}", "/*", "{\n", "# ", "ab cd"].iter().enumerate() {
            let at = (i * 7 + 3) % (len + i);
            let at = at.min(doc.buffer().len_chars());
            doc.apply(vec![Edit::insert(at, *ins)], None, EditKind::Other).unwrap();
            sync_and_compare(&mut doc, &mut h, lang, &format!("{lang:?} insert {ins:?}"));
        }
        while doc.undo() {
            sync_and_compare(&mut doc, &mut h, lang, &format!("{lang:?} undo"));
        }
        assert_eq!(doc.buffer().to_string_lossless(), src);
    }
}

#[test]
fn incremental_random_edits_match_fresh_parse() {
    let (mut doc, mut h) = doc_and_highlighter(Lang::Rust, RUST_SRC);
    let pieces = ["fn ", "x", "(", ")", "{", "}", "\"", "'", "/*", "*/", "//", "\n", "é", " ", "1", ";", "let a = 2;\n", "ñ"];
    let mut seed: u64 = 0x2545_F491_4F6C_DD1D;
    let mut rnd = |n: usize| {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        (seed % n.max(1) as u64) as usize
    };
    for step in 0..150 {
        let len = doc.buffer().len_chars();
        match rnd(5) {
            0 | 1 => {
                let at = rnd(len + 1);
                let p = pieces[rnd(pieces.len())];
                doc.apply(vec![Edit::insert(at, p)], None, EditKind::Other).unwrap();
            }
            2 => {
                let a = rnd(len + 1);
                let b = (a + rnd(6)).min(len);
                doc.apply(vec![Edit::delete(a, b)], None, EditKind::Other).unwrap();
            }
            3 => {
                doc.undo();
            }
            _ => {
                doc.redo();
            }
        }
        sync_and_compare(&mut doc, &mut h, Lang::Rust, &format!("random step {step}"));
    }
}

#[test]
fn unknown_edits_use_reparse_full_and_mismatched_edits_recover() {
    let (mut buf, mut h) = highlighter(Lang::Rust, RUST_SRC);
    buf.apply(vec![Edit::insert(0, "let x = \"é\";\n")]).unwrap();
    h.reparse_full(&buf);
    let mut fresh = Highlighter::new(Lang::Rust);
    fresh.reparse(&buf, &[]);
    assert_eq!(all_spans(&h, &buf), all_spans(&fresh, &buf));

    // Edits that were never reported: the length check catches it.
    buf.apply(vec![Edit::insert(0, "// forgotten\n")]).unwrap();
    h.reparse(&buf, &[]);
    let mut fresh = Highlighter::new(Lang::Rust);
    fresh.reparse(&buf, &[]);
    assert_eq!(all_spans(&h, &buf), all_spans(&fresh, &buf));
    assert_eq!(h.spans_for_lines(&buf, 0, 1)[0], vec![Span::new(0, 12, Comment)]);
}

// ---- brackets ---------------------------------------------------------------

fn off(text: &str, needle: &str) -> usize {
    text[..text.find(needle).expect("needle")].chars().count()
}

#[test]
fn bracket_match_rust_ignores_strings_comments_and_chars() {
    let src = "fn é() { let s = \"(}\"; let c = '('; foo(bar[1]); } // )\n";
    let (buf, h) = highlighter(Lang::Rust, src);
    let open = off(src, "(");
    let close = off(src, ")");
    assert_eq!(h.bracket_match(&buf, open), Some((open, close)));
    assert_eq!(h.bracket_match(&buf, close), Some((open, close)));
    let (lb, rb) = (off(src, "{"), off(src, "} //"));
    assert_eq!(h.bracket_match(&buf, lb), Some((lb, rb)));
    assert_eq!(h.bracket_match(&buf, rb), Some((lb, rb)));
    let (sq, sq_end) = (off(src, "[1"), off(src, "]"));
    assert_eq!(h.bracket_match(&buf, sq), Some((sq, sq_end)));
    // Inside the string, the char literal and the trailing comment: ignored.
    for needle in ["(}", "}\""] {
        assert_eq!(h.bracket_match(&buf, off(src, needle)), None, "{needle}");
    }
    assert_eq!(h.bracket_match(&buf, off(src, "'('") + 1), None);
    assert_eq!(h.bracket_match(&buf, off(src, "// )") + 3), None);
    // Not a bracket, or out of range.
    assert_eq!(h.bracket_match(&buf, 0), None);
    assert_eq!(h.bracket_match(&buf, 10_000), None);
}

#[test]
fn bracket_match_nested_unbalanced_and_other_languages() {
    let src = "f(a(b), (c))";
    let (buf, h) = highlighter(Lang::Python, src);
    assert_eq!(h.bracket_match(&buf, 1), Some((1, 11)));
    assert_eq!(h.bracket_match(&buf, 3), Some((3, 5)));
    assert_eq!(h.bracket_match(&buf, 8), Some((8, 10)));
    assert_eq!(h.bracket_match(&buf, 10), Some((8, 10)));

    // Unbalanced: nothing to pair with.
    let (buf, h) = highlighter(Lang::Rust, "fn a() { let x = (1;\n");
    assert_eq!(h.bracket_match(&buf, off("fn a() { let x = (1;\n", "(1")), None);

    let src = "{\"k\": \"}\", \"a\": [1, {\"b\": 2}]}";
    let (buf, h) = highlighter(Lang::Json, src);
    assert_eq!(h.bracket_match(&buf, 0), Some((0, src.chars().count() - 1)));
    assert_eq!(h.bracket_match(&buf, off(src, "}\"")), None);
    let (a, b) = (off(src, "[1"), off(src, "]}"));
    assert_eq!(h.bracket_match(&buf, a), Some((a, b)));

    let src = "int main() { char c = ')'; return (1); }\n";
    let (buf, h) = highlighter(Lang::C, src);
    assert_eq!(h.bracket_match(&buf, 8), Some((8, 9)));
    assert_eq!(h.bracket_match(&buf, off(src, "')'") + 1), None);

    let src = "echo \"(\" $(ls)\n";
    let (buf, h) = highlighter(Lang::Bash, src);
    assert_eq!(h.bracket_match(&buf, off(src, "\"(") + 1), None);

    let src = "<div>x</div>";
    let (buf, h) = highlighter(Lang::Html, src);
    assert_eq!(h.bracket_match(&buf, 0), Some((0, 4)));
}

#[test]
fn bracket_match_follows_edits() {
    let (mut doc, mut h) = doc_and_highlighter(Lang::Rust, "fn a() { 1 }\n");
    doc.apply(vec![Edit::insert(0, "// é\n")], None, EditKind::Other).unwrap();
    let edits = flatten(&doc.take_changes());
    h.reparse(doc.buffer(), &edits);
    let src = doc.buffer().to_string_lossless();
    let (o, c) = (off(&src, "{"), off(&src, "}"));
    assert_eq!(h.bracket_match(doc.buffer(), o), Some((o, c)));
}

// ---- language tables --------------------------------------------------------

#[test]
fn from_path_mappings() {
    let p = |s: &str| Lang::from_path(Path::new(s));
    assert_eq!(p("src/main.rs"), Some(Lang::Rust));
    assert_eq!(p("a/b/data.JSON"), Some(Lang::Json));
    assert_eq!(p("x.jsonc"), Some(Lang::Json));
    assert_eq!(p("x.js"), Some(Lang::JavaScript));
    assert_eq!(p("x.mjs"), Some(Lang::JavaScript));
    assert_eq!(p("x.jsx"), Some(Lang::JavaScript));
    assert_eq!(p("x.ts"), Some(Lang::TypeScript));
    assert_eq!(p("types.d.ts"), Some(Lang::TypeScript));
    assert_eq!(p("x.tsx"), Some(Lang::Tsx));
    assert_eq!(p("x.py"), Some(Lang::Python));
    assert_eq!(p("Cargo.toml"), Some(Lang::Toml));
    assert_eq!(p("Cargo.lock"), Some(Lang::Toml));
    assert_eq!(p("x.css"), Some(Lang::Css));
    assert_eq!(p("index.html"), Some(Lang::Html));
    assert_eq!(p("x.htm"), Some(Lang::Html));
    assert_eq!(p("run.sh"), Some(Lang::Bash));
    assert_eq!(p("/home/u/.bashrc"), Some(Lang::Bash));
    assert_eq!(p("main.go"), Some(Lang::Go));
    assert_eq!(p("x.c"), Some(Lang::C));
    assert_eq!(p("x.h"), Some(Lang::C));
    assert_eq!(p("README"), None);
    assert_eq!(p("x.unknown"), None);
    assert_eq!(p(""), None);
}

#[test]
fn from_name_ids_and_aliases() {
    for lang in Lang::ALL {
        assert_eq!(Lang::from_name(lang.id()), Some(lang), "{lang:?}");
    }
    assert_eq!(Lang::from_name("rs"), Some(Lang::Rust));
    assert_eq!(Lang::from_name("Rust"), Some(Lang::Rust));
    assert_eq!(Lang::from_name("py"), Some(Lang::Python));
    assert_eq!(Lang::from_name("js"), Some(Lang::JavaScript));
    assert_eq!(Lang::from_name("ts"), Some(Lang::TypeScript));
    assert_eq!(Lang::from_name("typescriptreact"), Some(Lang::Tsx));
    assert_eq!(Lang::from_name("shellscript"), Some(Lang::Bash));
    assert_eq!(Lang::from_name("sh"), Some(Lang::Bash));
    assert_eq!(Lang::from_name("golang"), Some(Lang::Go));
    assert_eq!(Lang::from_name("cobol"), None);
    assert_eq!(Lang::Rust.id(), "rust");
    assert_eq!(Lang::Tsx.id(), "typescriptreact");
    assert_eq!(Lang::Bash.id(), "shellscript");
}

#[test]
fn language_hints() {
    assert_eq!(Lang::Rust.comment_tokens(), CommentTokens { line: Some("//"), block: Some(("/*", "*/")) });
    assert_eq!(Lang::Python.comment_tokens(), CommentTokens { line: Some("#"), block: None });
    assert_eq!(Lang::Css.comment_tokens(), CommentTokens { line: None, block: Some(("/*", "*/")) });
    assert_eq!(Lang::Html.comment_tokens().block, Some(("<!--", "-->")));
    assert_eq!(Lang::Json.comment_tokens(), CommentTokens { line: None, block: None });
    for lang in Lang::ALL {
        let pairs = lang.bracket_pairs();
        assert!(!pairs.is_empty(), "{lang:?}");
        if lang != Lang::Html {
            assert!(pairs.contains(&('{', '}')), "{lang:?}");
        }
    }
    assert!(Lang::Rust.auto_close_pairs().contains(&('"', '"')));
    assert!(!Lang::Rust.auto_close_pairs().contains(&('\'', '\'')), "lifetimes");
    assert!(Lang::JavaScript.auto_close_pairs().contains(&('`', '`')));
    assert!(Lang::Python.indent_after().contains(&':'));
    assert!(Lang::Rust.indent_after().contains(&'{'));
    assert!(!Lang::Rust.indent_after().contains(&':'));
    assert!(Lang::Json.indent_after().contains(&'['));
}

#[test]
fn capture_names_map_to_kinds() {
    let k = TokenKind::from_capture;
    assert_eq!(k("keyword.control"), Keyword);
    assert_eq!(k("string.special"), String);
    assert_eq!(k("string.special.key"), Property);
    assert_eq!(k("string.escape"), Escape);
    assert_eq!(k("function.method"), Function);
    assert_eq!(k("function.macro"), Macro);
    assert_eq!(k("type.builtin"), Type);
    assert_eq!(k("constant.builtin"), Constant);
    assert_eq!(k("variable.parameter"), Parameter);
    assert_eq!(k("variable"), Variable);
    assert_eq!(k("punctuation.bracket"), Punctuation);
    assert_eq!(k("tag"), Tag);
    assert_eq!(k("property"), Property);
    assert_eq!(k("comment.documentation"), Comment);
    assert_eq!(k("totally.unknown"), Default);
}

// ---- speed ------------------------------------------------------------------

#[test]
fn large_file_parses_and_windows_and_edits_are_cheap() {
    let mut text = std::string::String::with_capacity(12_000_000);
    for i in 0..40_000 {
        text.push_str(&format!(
            "fn f{i}(a: u32) -> u32 {{\n    let s = \"é{i}\";\n    a + {i} // c\n}}\n\n"
        ));
    }
    let lines = text.matches('\n').count() + 1;
    assert!(lines >= 200_000, "{lines}");
    let mut doc = Document::new(&text);
    drop(text);

    let mut h = Highlighter::new(Lang::Rust); // compiles the query: not timed
    let t = Instant::now();
    h.reparse(doc.buffer(), &[]);
    let full = t.elapsed();
    assert!(!h.has_errors());

    let t = Instant::now();
    let spans = h.spans_for_lines(doc.buffer(), 100_000, 100_060);
    let window = t.elapsed();
    assert_eq!(spans.len(), 60);
    assert!(spans.iter().filter(|l| !l.is_empty()).count() >= 40);

    // One typed char in the middle of the file.
    let mid = doc.buffer().line_start(100_001) + 4;
    doc.apply(vec![Edit::insert(mid, "x")], None, EditKind::Typing).unwrap();
    let edits = flatten(&doc.take_changes());
    let t = Instant::now();
    h.reparse(doc.buffer(), &edits);
    let incremental = t.elapsed();
    let spans2 = h.spans_for_lines(doc.buffer(), 100_000, 100_060);
    assert_eq!(spans2.len(), 60);

    eprintln!("full {full:?}, window {window:?}, incremental {incremental:?}");
    assert!(window.as_secs_f64() < 1.0, "window {window:?}");
    assert!(full.as_secs_f64() < 60.0, "full {full:?}");
    assert!(incremental.as_secs_f64() < 1.0, "incremental {incremental:?}");
    assert!(incremental * 4 < full, "incremental {incremental:?} vs full {full:?}");
}
