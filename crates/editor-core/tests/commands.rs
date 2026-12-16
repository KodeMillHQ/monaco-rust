//! Behaviour tests for editor commands. Text uses markers: `|` caret,
//! `«abc»` selection (anchor first), `»abc«` reversed selection.

use editor_core::{Command, Editor, LanguageConfig, Motion, Selection, SelectionSet};

fn parse(s: &str) -> (String, SelectionSet) {
    let mut text = String::new();
    let mut sels = Vec::new();
    // (offset of the first marker, whether it was the head of a reversed range)
    let mut open: Option<(usize, bool)> = None;
    let mut n = 0;
    for c in s.chars() {
        match (c, open) {
            ('|', _) => sels.push(Selection::caret(n)),
            ('«', Some((head, true))) => {
                sels.push(Selection::new(n, head));
                open = None;
            }
            ('«', _) => open = Some((n, false)),
            ('»', Some((anchor, false))) => {
                sels.push(Selection::new(anchor, n));
                open = None;
            }
            ('»', _) => open = Some((n, true)),
            (c, _) => {
                text.push(c);
                n += 1;
            }
        }
    }
    (text, SelectionSet::new(sels, 0))
}

fn show(e: &Editor) -> String {
    let text: Vec<char> = e.text().chars().collect();
    let mut marks: Vec<(usize, char)> = Vec::new();
    for s in e.selections().iter() {
        if s.is_empty() {
            marks.push((s.head, '|'));
        } else if s.is_reversed() {
            marks.push((s.head, '»'));
            marks.push((s.anchor, '«'));
        } else {
            marks.push((s.anchor, '«'));
            marks.push((s.head, '»'));
        }
    }
    marks.sort_by_key(|m| m.0);
    let mut out = String::new();
    let mut mi = 0;
    for i in 0..=text.len() {
        while mi < marks.len() && marks[mi].0 == i {
            out.push(marks[mi].1);
            mi += 1;
        }
        if i < text.len() {
            out.push(text[i]);
        }
    }
    out
}

fn ed(s: &str) -> Editor {
    let (text, sels) = parse(s);
    let mut e = Editor::new(&text);
    e.set_selections(sels);
    e
}

fn run(s: &str, cmds: &[Command]) -> String {
    let mut e = ed(s);
    for c in cmds {
        e.execute(c.clone());
    }
    show(&e)
}

fn ty(s: &str) -> Command {
    Command::Type(s.to_string())
}

fn mv(m: Motion) -> Command {
    Command::Move { motion: m, select: false }
}

fn sel(m: Motion) -> Command {
    Command::Move { motion: m, select: true }
}

fn rust_like(e: &mut Editor) {
    e.config.language = LanguageConfig {
        line_comment: Some("//".into()),
        block_comment: Some(("/*".into(), "*/".into())),
        ..LanguageConfig::default()
    };
}

#[test]
fn typing_replaces_selection_and_moves_caret() {
    assert_eq!(run("a|b", &[ty("x")]), "ax|b");
    assert_eq!(run("a«bc»d", &[ty("x")]), "ax|d");
    assert_eq!(run("a|b\nc|d", &[ty("x")]), "ax|b\ncx|d");
}

#[test]
fn auto_close_pairs_and_type_over() {
    assert_eq!(run("|", &[ty("(")]), "(|)");
    assert_eq!(run("|", &[ty("("), ty(")")]), "()|");
    assert_eq!(run("|", &[ty("{"), ty("}")]), "{}|");
    assert_eq!(run("foo|bar", &[ty("(")]), "foo(|bar");
    assert_eq!(run("a| b", &[ty("[")]), "a[|] b");
}

#[test]
fn quotes_close_only_when_not_inside_a_word() {
    assert_eq!(run("|", &[ty("\"")]), "\"|\"");
    assert_eq!(run("|", &[ty("\""), ty("\"")]), "\"\"|");
    assert_eq!(run("don|", &[ty("'")]), "don'|");
    assert_eq!(run("x = |", &[ty("'")]), "x = '|'");
}

#[test]
fn typing_an_opener_over_a_selection_surrounds_it() {
    assert_eq!(run("«foo»", &[ty("(")]), "(«foo»)");
    assert_eq!(run("«foo»", &[ty("\"")]), "\"«foo»\"");
}

#[test]
fn backspace_removes_empty_pair_and_whole_graphemes() {
    assert_eq!(run("(|)", &[Command::DeleteBackward]), "|");
    assert_eq!(run("a|b", &[Command::DeleteBackward]), "|b");
    assert_eq!(run("e\u{301}|x", &[Command::DeleteBackward]), "|x");
    assert_eq!(run("|", &[Command::DeleteBackward]), "|");
    assert_eq!(run("a«bc»d", &[Command::DeleteBackward]), "a|d");
}

#[test]
fn backspace_in_leading_spaces_goes_to_previous_tab_stop() {
    assert_eq!(run("      |x", &[Command::DeleteBackward]), "    |x");
    assert_eq!(run("    |x", &[Command::DeleteBackward]), "|x");
    assert_eq!(run("  |x", &[Command::DeleteBackward]), "|x");
    assert_eq!(run("a   |x", &[Command::DeleteBackward]), "a  |x");
}

#[test]
fn delete_forward_and_words() {
    assert_eq!(run("a|bc", &[Command::DeleteForward]), "a|c");
    assert_eq!(run("foo| bar baz", &[Command::DeleteWordForward]), "foo| baz");
    assert_eq!(run("foo bar|", &[Command::DeleteWordBackward]), "foo |");
    assert_eq!(run("|", &[Command::DeleteForward]), "|");
}

#[test]
fn multi_cursor_delete_with_overlapping_ranges_merges() {
    assert_eq!(run("ab|c|d", &[Command::DeleteBackward]), "a|d");
    assert_eq!(run("one two| three|", &[Command::DeleteWordBackward]), "one | |");
}

#[test]
fn newline_keeps_indent_and_indents_after_openers() {
    assert_eq!(run("  foo|", &[Command::Newline]), "  foo\n  |");
    assert_eq!(run("fn x() {|", &[Command::Newline]), "fn x() {\n    |");
    assert_eq!(run("    if x {|", &[Command::Newline]), "    if x {\n        |");
}

#[test]
fn newline_between_a_pair_explodes_it() {
    assert_eq!(run("{|}", &[Command::Newline]), "{\n    |\n}");
    assert_eq!(run("  f(|)", &[Command::Newline]), "  f(\n      |\n  )");
}

#[test]
fn newline_splits_line_and_keeps_only_indent_left_of_caret() {
    assert_eq!(run("  ab|cd", &[Command::Newline]), "  ab\n  |cd");
    assert_eq!(run(" |  x", &[Command::Newline]), " \n |  x");
}

#[test]
fn newline_uses_the_documents_line_ending() {
    let mut e = Editor::new("a\r\nb");
    e.set_selections(SelectionSet::single(Selection::caret(1)));
    e.execute(Command::Newline);
    assert_eq!(e.text(), "a\r\n\r\nb");
}

#[test]
fn tab_inserts_to_next_stop_and_indents_blocks() {
    assert_eq!(run("|x", &[Command::Indent]), "    |x");
    assert_eq!(run("ab|x", &[Command::Indent]), "ab  |x");
    assert_eq!(run("«a\nb»", &[Command::Indent]), "«    a\n    b»");
    assert_eq!(run("«a\n\nb»", &[Command::Indent]), "«    a\n\n    b»");
}

#[test]
fn outdent_removes_one_level_and_tabs() {
    assert_eq!(run("«      a\n  b»", &[Command::Outdent]), "«  a\nb»");
    assert_eq!(run("|\tx", &[Command::Outdent]), "|x");
    assert_eq!(run("x|", &[Command::Outdent]), "x|");
}

#[test]
fn move_lines_up_and_down_carry_the_selection() {
    assert_eq!(run("a\nb|\nc", &[Command::MoveLinesUp]), "b|\na\nc");
    assert_eq!(run("a|\nb\nc", &[Command::MoveLinesDown]), "b\na|\nc");
    assert_eq!(run("«a\nb»\nc", &[Command::MoveLinesDown]), "c\n«a\nb»");
    assert_eq!(run("a|\nb", &[Command::MoveLinesUp]), "a|\nb");
    assert_eq!(run("a\nb|", &[Command::MoveLinesDown]), "a\nb|");
}

#[test]
fn move_lines_with_two_carets_on_separate_lines() {
    assert_eq!(run("a|\nb\nc|\nd", &[Command::MoveLinesDown]), "b\na|\nd\nc|");
}

#[test]
fn copy_lines_up_and_down() {
    assert_eq!(run("a|\nb", &[Command::CopyLinesDown]), "a\na|\nb");
    assert_eq!(run("a\nb|", &[Command::CopyLinesDown]), "a\nb\nb|");
    assert_eq!(run("a\nb|", &[Command::CopyLinesUp]), "a\nb|\nb");
}

#[test]
fn insert_line_above_and_below_with_indent() {
    assert_eq!(run("  a|", &[Command::InsertLineBelow]), "  a\n  |");
    assert_eq!(run("  a|", &[Command::InsertLineAbove]), "  |\n  a");
    assert_eq!(run("f {|", &[Command::InsertLineBelow]), "f {\n    |");
}

#[test]
fn delete_line_removes_whole_lines() {
    assert_eq!(run("a\nb|\nc", &[Command::DeleteLine]), "a\nc|");
    assert_eq!(run("a\nb|", &[Command::DeleteLine]), "a|");
    assert_eq!(run("|a", &[Command::DeleteLine]), "|");
    assert_eq!(run("a|\nb|\nc", &[Command::DeleteLine]), "c|");
}

#[test]
fn join_lines() {
    assert_eq!(run("a|\n   b", &[Command::JoinLines]), "a| b");
    assert_eq!(run("a|\nb\nc", &[Command::JoinLines]), "a| b\nc");
    assert_eq!(run("«a\nb\nc»", &[Command::JoinLines]), "a| b| c");
}

#[test]
fn toggle_line_comment_adds_removes_and_keeps_common_indent() {
    let mut e = ed("a|\n  b");
    rust_like(&mut e);
    e.execute(Command::ToggleLineComment);
    assert_eq!(show(&e), "// a|\n  b");
    e.execute(Command::ToggleLineComment);
    assert_eq!(show(&e), "a|\n  b");

    let mut e = ed("«  a\n\n    b»");
    rust_like(&mut e);
    e.execute(Command::ToggleLineComment);
    assert_eq!(e.text(), "  // a\n\n  //   b");
    e.execute(Command::ToggleLineComment);
    assert_eq!(e.text(), "  a\n\n    b");
}

#[test]
fn toggle_line_comment_without_a_token_does_nothing() {
    assert_eq!(run("a|", &[Command::ToggleLineComment]), "a|");
}

#[test]
fn toggle_block_comment() {
    let mut e = ed("«abc»");
    rust_like(&mut e);
    e.execute(Command::ToggleBlockComment);
    assert_eq!(e.text(), "/*abc*/");
    e.execute(Command::ToggleBlockComment);
    assert_eq!(e.text(), "abc");
}

#[test]
fn case_transforms() {
    assert_eq!(run("«abc» d", &[Command::Uppercase]), "«ABC» d");
    assert_eq!(run("foo|bar", &[Command::Uppercase]), "FOO|BAR");
    assert_eq!(run("«ABC»", &[Command::Lowercase]), "«abc»");
}

#[test]
fn sort_and_trim() {
    assert_eq!(run("«c\na\nb»", &[Command::SortLinesAscending]), "|a\nb\nc");
    assert_eq!(run("a  |\nb\t", &[Command::TrimTrailingWhitespace]), "a|\nb");
}

#[test]
fn add_cursors_above_and_below_keep_the_column() {
    assert_eq!(run("abc|\nde\nfgh", &[Command::AddCursorBelow]), "abc|\nde|\nfgh");
    assert_eq!(run("abc|\nde\nfgh", &[Command::AddCursorBelow, Command::AddCursorBelow]), "abc|\nde|\nfgh|");
    assert_eq!(run("a\nb|", &[Command::AddCursorAbove]), "a|\nb|");
}

#[test]
fn typing_with_multiple_cursors_edits_all() {
    assert_eq!(run("a|\nb|\nc|", &[ty("!")]), "a!|\nb!|\nc!|");
    let mut e = ed("a|\nb|");
    e.execute(ty("x"));
    e.execute(Command::Undo);
    assert_eq!(show(&e), "a|\nb|");
}

#[test]
fn add_next_occurrence_selects_word_then_adds_matches() {
    assert_eq!(run("foo| bar foo foo", &[Command::AddNextOccurrence]), "«foo» bar foo foo");
    let mut e = ed("«foo» bar foo foo");
    e.execute(Command::AddNextOccurrence);
    assert_eq!(show(&e), "«foo» bar «foo» foo");
    e.execute(Command::AddNextOccurrence);
    assert_eq!(show(&e), "«foo» bar «foo» «foo»");
    e.execute(Command::AddNextOccurrence);
    assert_eq!(show(&e), "«foo» bar «foo» «foo»");
    assert_eq!(e.selections().len(), 3);
}

#[test]
fn select_all_occurrences_and_edit_them() {
    let mut e = ed("a|b a ab");
    e.execute(Command::SelectAllOccurrences);
    e.execute(ty("X"));
    assert_eq!(e.text(), "X a X");
}

#[test]
fn escape_collapses_to_one_cursor_then_clears_selection() {
    let mut e = ed("a|\nb|");
    e.execute(Command::CollapseCursors);
    assert_eq!(e.selections().len(), 1);
    let mut e = ed("«ab»");
    e.execute(Command::CollapseCursors);
    assert_eq!(show(&e), "ab|");
}

#[test]
fn select_line_grows_by_line() {
    assert_eq!(run("a\nb|\nc", &[Command::SelectLine]), "a\n«b\n»c");
    assert_eq!(run("a\nb|\nc", &[Command::SelectLine, Command::SelectLine]), "a\n«b\nc»");
}

#[test]
fn copy_cut_paste_semantics() {
    let mut e = ed("a\nb|\nc");
    let out = e.execute(Command::Copy);
    assert_eq!(out.clipboard.as_deref(), Some("b\n"));
    // whole-line paste goes above the caret's line
    e.set_selections(SelectionSet::single(Selection::caret(0)));
    e.execute(Command::Paste("b\n".into()));
    assert_eq!(e.text(), "b\na\nb\nc");

    let mut e = ed("«ab»cd");
    let out = e.execute(Command::Cut);
    assert_eq!(out.clipboard.as_deref(), Some("ab"));
    assert_eq!(show(&e), "|cd");

    let mut e = ed("a\nb|\nc");
    let out = e.execute(Command::Cut);
    assert_eq!(out.clipboard.as_deref(), Some("b\n"));
    assert_eq!(e.text(), "a\nc");
}

#[test]
fn paste_distributes_lines_over_matching_cursors() {
    let mut e = ed("|\n|\n|");
    e.execute(Command::Paste("1\n2\n3".into()));
    assert_eq!(e.text(), "1\n2\n3");
    let mut e = ed("a|b|");
    e.execute(Command::Paste("x\ny\nz".into()));
    assert_eq!(e.text(), "ax\ny\nzbx\ny\nz");
}

#[test]
fn paste_converts_line_endings_to_the_documents() {
    let mut e = Editor::new("a\r\nb");
    e.set_selections(SelectionSet::single(Selection::caret(1)));
    e.execute(Command::Paste("x\ny".into()));
    assert_eq!(e.text(), "ax\r\ny\r\nb");
}

#[test]
fn selection_motion_commands() {
    assert_eq!(run("a|bc", &[sel(Motion::Right)]), "a«b»c");
    assert_eq!(run("ab|c", &[sel(Motion::Left)]), "a»b«c");
    assert_eq!(run("a|bc d", &[sel(Motion::WordRight)]), "a«bc» d");
    assert_eq!(run("a|b\ncd", &[sel(Motion::Down(1))]), "a«b\nc»d");
    assert_eq!(run("a|b", &[sel(Motion::LineEnd)]), "a«b»");
    assert_eq!(run("«ab»", &[mv(Motion::Left)]), "|ab");
    assert_eq!(run("a|b", &[Command::SelectAll]), "«ab»");
}

#[test]
fn undo_after_a_command_restores_text_and_selections() {
    let mut e = ed("a|\nb");
    e.execute(Command::MoveLinesDown);
    assert_eq!(show(&e), "b\na|");
    e.execute(Command::Undo);
    assert_eq!(show(&e), "a|\nb");
    e.execute(Command::Redo);
    assert_eq!(show(&e), "b\na|");
}

#[test]
fn typing_runs_undo_together_but_commands_do_not_merge() {
    let mut e = ed("|");
    for c in "abc".chars() {
        e.execute(ty(&c.to_string()));
    }
    e.execute(Command::Newline);
    e.execute(ty("d"));
    e.execute(Command::Undo);
    assert_eq!(e.text(), "abc\n");
    e.execute(Command::Undo);
    assert_eq!(e.text(), "abc");
    e.execute(Command::Undo);
    assert_eq!(e.text(), "");
}

#[test]
fn output_reports_changes() {
    let mut e = ed("a|");
    assert!(e.execute(ty("x")).changed);
    assert!(!e.execute(mv(Motion::Left)).changed);
    assert!(!e.execute(Command::Copy).changed);
}
