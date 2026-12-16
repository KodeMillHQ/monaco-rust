use std::time::Instant;

use editor_diff::*;

fn d(a: &str, b: &str) -> Diff {
    diff(a, b, &DiffOptions::default())
}

fn lcr(line: usize, start_col: usize, end_col: usize) -> LineCharRange {
    LineCharRange { line, start_col, end_col }
}

fn ic(o: LineCharRange, m: LineCharRange) -> InnerChange {
    InnerChange { original: o, modified: m }
}

/// Checks the row invariants for a diff of `a` vs `b`.
fn check_rows(a: &str, b: &str, opts: &DiffOptions) {
    let df = diff(a, b, opts);
    let (na, nb) = (line_count(a), line_count(b));

    // Hunks: ordered, disjoint, separated by >= 1 equal line, in bounds.
    let (mut po, mut pm) = (0usize, 0usize);
    for (i, h) in df.hunks.iter().enumerate() {
        assert!(h.original.start <= h.original.end && h.modified.start <= h.modified.end);
        assert!(!(h.original.is_empty() && h.modified.is_empty()));
        if i > 0 {
            assert!(h.original.start > po && h.modified.start > pm, "hunks must be separated");
        }
        assert_eq!(h.original.start - po.min(h.original.start), h.modified.start - pm.min(h.modified.start));
        po = h.original.end;
        pm = h.modified.end;
        assert!(po <= na && pm <= nb);
    }

    let rows = side_by_side_rows(&df, na, nb);
    let lefts: Vec<usize> = rows.iter().filter_map(|r| r.left).collect();
    let rights: Vec<usize> = rows.iter().filter_map(|r| r.right).collect();
    assert_eq!(lefts, (0..na).collect::<Vec<_>>(), "each original line exactly once");
    assert_eq!(rights, (0..nb).collect::<Vec<_>>(), "each modified line exactly once");
    for r in &rows {
        match r.kind {
            RowKind::Equal | RowKind::Changed => assert!(r.left.is_some() && r.right.is_some()),
            RowKind::Added => assert!(r.left.is_none() && r.right.is_some()),
            RowKind::Removed => assert!(r.left.is_some() && r.right.is_none()),
        }
    }

    let inl = inline_rows(&df, na, nb);
    let orig_seen = inl.iter().filter(|r| r.kind != InlineKind::Added).count();
    let mod_lines: Vec<usize> = inl
        .iter()
        .filter(|r| r.kind != InlineKind::Removed)
        .map(|r| r.line)
        .collect();
    let rem_lines: Vec<usize> = inl
        .iter()
        .filter(|r| r.kind == InlineKind::Removed)
        .map(|r| r.line)
        .collect();
    assert_eq!(orig_seen, na);
    assert_eq!(mod_lines, (0..nb).collect::<Vec<_>>());
    let expect_removed: Vec<usize> = df.hunks.iter().flat_map(|h| h.original.clone()).collect();
    assert_eq!(rem_lines, expect_removed);
}

#[test]
fn identical_texts_have_no_hunks() {
    assert!(d("a\nb\nc\n", "a\nb\nc\n").hunks.is_empty());
    assert!(d("", "").is_empty());
    assert!(d("same", "same").is_empty());
}

#[test]
fn pure_insertion() {
    let df = d("a\nb\nc\n", "a\nX\nY\nb\nc\n");
    assert_eq!(df.hunks.len(), 1);
    let h = &df.hunks[0];
    assert_eq!(h.original, 1..1);
    assert_eq!(h.modified, 1..3);
    assert!(h.inner.is_empty());
}

#[test]
fn pure_deletion() {
    let df = d("a\nX\nb\nc\n", "a\nb\nc\n");
    assert_eq!(df.hunks.len(), 1);
    assert_eq!(df.hunks[0].original, 1..2);
    assert_eq!(df.hunks[0].modified, 1..1);
    assert!(df.hunks[0].inner.is_empty());
}

#[test]
fn insertion_at_start_and_end() {
    let df = d("b\n", "a\nb\nc\n");
    let r: Vec<_> = df.hunks.iter().map(|h| (h.original.clone(), h.modified.clone())).collect();
    assert_eq!(r, vec![(0..0, 0..1), (1..1, 2..3)]);
}

#[test]
fn replace_with_word_level_inner_changes() {
    let df = d("let x = foo(bar);\n", "let x = foo(baz);\n");
    assert_eq!(df.hunks.len(), 1);
    let h = &df.hunks[0];
    assert_eq!((h.original.clone(), h.modified.clone()), (0..1, 0..1));
    assert_eq!(h.inner, vec![ic(lcr(0, 12, 15), lcr(0, 12, 15))]);
}

#[test]
fn inner_insertion_and_deletion_have_empty_side() {
    let df = d("foo(a)\n", "foo(a, b)\n");
    assert_eq!(df.hunks[0].inner, vec![ic(lcr(0, 5, 5), lcr(0, 5, 8))]);
    let df = d("foo(a, b)\n", "foo(a)\n");
    assert_eq!(df.hunks[0].inner, vec![ic(lcr(0, 5, 8), lcr(0, 5, 5))]);
}

#[test]
fn inner_changes_use_char_columns_for_multibyte_text() {
    // "héllo wörld": h0 é1 l2 l3 o4 ' '5 w6 ö7 r8 l9 d10
    let df = d("héllo wörld\n", "héllo wörlds\n");
    assert_eq!(df.hunks[0].inner, vec![ic(lcr(0, 6, 11), lcr(0, 6, 12))]);

    let df = d("héllo wörld\n", "hello wörld\n");
    assert_eq!(df.hunks[0].inner, vec![ic(lcr(0, 0, 5), lcr(0, 0, 5))]);

    // A multibyte prefix must shift columns by chars, not bytes.
    let df = d("é = 1\n", "é = 12\n");
    assert_eq!(df.hunks[0].inner, vec![ic(lcr(0, 4, 5), lcr(0, 4, 6))]);

    // h0..o4 _5 w6..d10 _11 emoji12 _13 end14..17; emoji is one char, 4 bytes.
    let df = d("héllo wörld 😀 end\n", "héllo wörld 😀 fin\n");
    assert_eq!(df.hunks[0].inner, vec![ic(lcr(0, 14, 17), lcr(0, 14, 17))]);
}

#[test]
fn block_replacement_pairs_lines_one_to_one() {
    let a = "keep\none two\nthree four\nfive six\nkeep2\n";
    let b = "keep\none 2\nthree 4\nfive 6\nkeep2\n";
    let df = d(a, b);
    assert_eq!(df.hunks.len(), 1);
    let h = &df.hunks[0];
    assert_eq!((h.original.clone(), h.modified.clone()), (1..4, 1..4));
    assert_eq!(
        h.inner,
        vec![
            ic(lcr(1, 4, 7), lcr(1, 4, 5)),
            ic(lcr(2, 6, 10), lcr(2, 6, 7)),
            ic(lcr(3, 5, 8), lcr(3, 5, 6)),
        ]
    );
}

#[test]
fn unequal_block_sizes_pair_only_common_prefix_of_lines() {
    let df = d("a\nx 1\ny 2\nb\n", "a\nx 9\ny 8\nz 7\nb\n");
    let h = &df.hunks[0];
    assert_eq!((h.original.clone(), h.modified.clone()), (1..3, 1..4));
    assert_eq!(h.inner.len(), 2);
    assert_eq!(h.inner[0], ic(lcr(1, 2, 3), lcr(1, 2, 3)));
    assert_eq!(h.inner[1], ic(lcr(2, 2, 3), lcr(2, 2, 3)));
}

#[test]
fn changes_separated_by_whitespace_only_are_merged() {
    // foo->qux, ' ' equal, bar->baz  => one change over "foo bar".
    let df = d("foo bar\n", "qux baz\n");
    assert_eq!(df.hunks[0].inner, vec![ic(lcr(0, 0, 7), lcr(0, 0, 7))]);
    // Separated by punctuation: stay separate.
    let df = d("foo(bar)\n", "qux(baz)\n");
    assert_eq!(
        df.hunks[0].inner,
        vec![ic(lcr(0, 0, 3), lcr(0, 0, 3)), ic(lcr(0, 4, 7), lcr(0, 4, 7))]
    );
}

#[test]
fn crlf_and_lf_are_equal() {
    assert!(d("a\r\nb\r\nc\r\n", "a\nb\nc\n").is_empty());
    assert!(d("a\r\nb", "a\nb\n").is_empty());
    let df = d("a\r\nb\r\nc\r\n", "a\nX\nc\n");
    assert_eq!(df.hunks.len(), 1);
    assert_eq!(df.hunks[0].original, 1..2);
    // Mixed endings in one file.
    assert!(d("a\r\nb\nc\r\n", "a\nb\r\nc\n").is_empty());
}

#[test]
fn missing_trailing_newline() {
    assert_eq!(split_lines("a\nb"), vec!["a", "b"]);
    assert_eq!(split_lines("a\nb\n"), vec!["a", "b"]);
    assert_eq!(split_lines("a\n\n"), vec!["a", ""]);
    assert_eq!(split_lines("\n"), vec![""]);
    assert_eq!(split_lines(""), Vec::<&str>::new());
    for t in ["", "a", "a\n", "\n", "a\n\n", "a\r\nb", "a\nb\n", "\n\n\n"] {
        assert_eq!(line_count(t), split_lines(t).len(), "{t:?}");
    }
    assert!(d("a\nb", "a\nb\n").is_empty());
    let df = d("a\nb", "a\nc");
    assert_eq!(df.hunks.len(), 1);
    assert_eq!(df.hunks[0].original, 1..2);
    assert_eq!(df.hunks[0].inner, vec![ic(lcr(1, 0, 1), lcr(1, 0, 1))]);
    // A trailing blank line is a real line.
    let df = d("a\n", "a\n\n");
    assert_eq!(df.hunks[0].original, 1..1);
    assert_eq!(df.hunks[0].modified, 1..2);
}

#[test]
fn empty_versus_non_empty() {
    let df = d("", "a\nb\n");
    assert_eq!(df.hunks.len(), 1);
    assert_eq!((df.hunks[0].original.clone(), df.hunks[0].modified.clone()), (0..0, 0..2));
    let df = d("a\nb\n", "");
    assert_eq!((df.hunks[0].original.clone(), df.hunks[0].modified.clone()), (0..2, 0..0));
    // A single empty line is not the empty text.
    let df = d("", "\n");
    assert_eq!((df.hunks[0].original.clone(), df.hunks[0].modified.clone()), (0..0, 0..1));
    check_rows("", "a\nb\n", &DiffOptions::default());
    check_rows("a\nb\n", "", &DiffOptions::default());
    check_rows("", "", &DiffOptions::default());
}

#[test]
fn side_by_side_rows_shape() {
    let a = "a\nb\nc\nd\n";
    let b = "a\nB\nC\nX\nd\n";
    let df = d(a, b);
    let rows = side_by_side_rows(&df, line_count(a), line_count(b));
    let k: Vec<_> = rows.iter().map(|r| (r.left, r.right, r.kind)).collect();
    assert_eq!(
        k,
        vec![
            (Some(0), Some(0), RowKind::Equal),
            (Some(1), Some(1), RowKind::Changed),
            (Some(2), Some(2), RowKind::Changed),
            (None, Some(3), RowKind::Added),
            (Some(3), Some(4), RowKind::Equal),
        ]
    );
    let rows = side_by_side_rows(&d(b, a), line_count(b), line_count(a));
    assert_eq!(rows[3], SideRow { left: Some(3), right: None, kind: RowKind::Removed });
}

#[test]
fn inline_rows_shape() {
    let a = "a\nb\nc\nd\n";
    let b = "a\nB\nC\nX\nd\n";
    let df = d(a, b);
    let rows = inline_rows(&df, 4, 5);
    let k: Vec<_> = rows.iter().map(|r| (r.kind, r.line)).collect();
    assert_eq!(
        k,
        vec![
            (InlineKind::Context, 0),
            (InlineKind::Removed, 1),
            (InlineKind::Removed, 2),
            (InlineKind::Added, 1),
            (InlineKind::Added, 2),
            (InlineKind::Added, 3),
            (InlineKind::Context, 4),
        ]
    );
}

/// Tiny deterministic generator (no rand dependency).
fn lcg(seed: &mut u64) -> u64 {
    *seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
    *seed >> 33
}

fn random_text(seed: &mut u64, lines: usize, alphabet: u64) -> String {
    let mut s = String::new();
    for _ in 0..lines {
        let v = lcg(seed) % alphabet;
        s.push_str(&format!("line {v}\n"));
    }
    if lcg(seed) % 3 == 0 {
        s.pop();
    }
    s
}

#[test]
fn row_invariants_hold_for_many_inputs() {
    let mut seed = 42;
    let ignore = DiffOptions { ignore_trim_whitespace: true, ..DiffOptions::default() };
    for _ in 0..300 {
        let la = (lcg(&mut seed) % 30) as usize;
        let lb = (lcg(&mut seed) % 30) as usize;
        let alphabet = 2 + lcg(&mut seed) % 10;
        let a = random_text(&mut seed, la, alphabet);
        let b = random_text(&mut seed, lb, alphabet);
        check_rows(&a, &b, &DiffOptions::default());
        check_rows(&a, &b, &ignore);
        check_rows(&a, &b, &DiffOptions { max_lines: 3, ..DiffOptions::default() });
    }
}

#[test]
fn diff_is_a_valid_edit_script() {
    // Applying the hunks to the original must give the modified lines.
    let mut seed = 7;
    for _ in 0..200 {
        let la = (lcg(&mut seed) % 40) as usize;
        let lb = (lcg(&mut seed) % 40) as usize;
        let a = random_text(&mut seed, la, 6);
        let b = random_text(&mut seed, lb, 6);
        let (al, bl) = (split_lines(&a), split_lines(&b));
        let df = d(&a, &b);
        let mut out: Vec<&str> = Vec::new();
        let mut o = 0;
        for h in &df.hunks {
            out.extend_from_slice(&al[o..h.original.start]);
            out.extend_from_slice(&bl[h.modified.clone()]);
            o = h.original.end;
        }
        out.extend_from_slice(&al[o..]);
        assert_eq!(out, bl);
    }
}

fn nav_diff() -> Diff {
    // hunks (modified): 2..3 (replace), 5..5 (pure deletion at 5), 8..10 (insert)
    let a = "0\n1\nx\n3\n4\ndel\n5\n6\n7\n";
    let b = "0\n1\nX\n3\n4\n5\n6\nn1\nn2\n7\n";
    let df = d(a, b);
    assert_eq!(df.hunks.len(), 3, "{df:?}");
    assert_eq!(df.hunks[0].modified, 2..3);
    assert_eq!(df.hunks[1].modified, 5..5);
    assert_eq!(df.hunks[2].modified, 7..9);
    df
}

#[test]
fn hunk_navigation() {
    let df = nav_diff();
    assert_eq!(df.hunk_at_modified_line(0), None);
    assert_eq!(df.hunk_at_modified_line(2), Some(0));
    assert_eq!(df.hunk_at_modified_line(3), None);
    assert_eq!(df.hunk_at_modified_line(5), Some(1)); // pure deletion covers its line
    assert_eq!(df.hunk_at_modified_line(6), None);
    assert_eq!(df.hunk_at_modified_line(7), Some(2));
    assert_eq!(df.hunk_at_modified_line(8), Some(2));
    assert_eq!(df.hunk_at_modified_line(9), None);
    assert_eq!(df.hunk_at_modified_line(1000), None);

    assert_eq!(df.next_hunk(0), Some(0));
    assert_eq!(df.next_hunk(2), Some(1)); // inside hunk 0 -> next one
    assert_eq!(df.next_hunk(4), Some(1));
    assert_eq!(df.next_hunk(5), Some(2));
    assert_eq!(df.next_hunk(7), None);
    assert_eq!(df.next_hunk(100), None);

    assert_eq!(df.prev_hunk(0), None);
    assert_eq!(df.prev_hunk(2), None); // inside the first hunk
    assert_eq!(df.prev_hunk(3), Some(0));
    assert_eq!(df.prev_hunk(5), Some(0)); // inside hunk 1
    assert_eq!(df.prev_hunk(6), Some(1));
    assert_eq!(df.prev_hunk(8), Some(1)); // inside hunk 2
    assert_eq!(df.prev_hunk(100), Some(2));

    let none = d("a\n", "a\n");
    assert_eq!(none.next_hunk(0), None);
    assert_eq!(none.prev_hunk(5), None);
    assert_eq!(none.hunk_at_modified_line(0), None);

    // Walking forward with F7 visits every hunk once in order.
    let mut seen = vec![];
    let mut cur = 0;
    while let Some(i) = df.next_hunk(cur) {
        seen.push(i);
        cur = df.hunks[i].modified.start;
    }
    assert_eq!(seen, vec![0, 1, 2]);
}

#[test]
fn ignore_trim_whitespace() {
    let a = "fn a() {\n    x();\n}\n";
    let b = "fn a() {\n\tx();  \n}\n";
    assert_eq!(d(a, b).hunks.len(), 1);
    let opts = DiffOptions { ignore_trim_whitespace: true, ..DiffOptions::default() };
    assert!(diff(a, b, &opts).is_empty());

    // Real change keeps working, and inner columns ignore edge whitespace
    // but stay absolute (leading whitespace is still counted in columns).
    let b2 = "fn a() {\n\ty();  \n}\n";
    let df = diff(a, b2, &opts);
    assert_eq!(df.hunks.len(), 1);
    assert_eq!(df.hunks[0].original, 1..2);
    assert_eq!(df.hunks[0].inner, vec![ic(lcr(1, 4, 5), lcr(1, 1, 2))]);

    // Whitespace-only lines are equal to empty lines when ignoring.
    assert!(diff("a\n   \nb\n", "a\n\nb\n", &opts).is_empty());
}

#[test]
fn max_lines_fallback_is_one_block() {
    let a: String = (0..100).map(|i| format!("l{i}\n")).collect();
    let mut b = a.clone();
    b = b.replace("l10\n", "X\n").replace("l80\n", "Y\n");
    let opts = DiffOptions { max_lines: 50, ..DiffOptions::default() };
    let df = diff(&a, &b, &opts);
    assert_eq!(df.hunks.len(), 1);
    assert_eq!(df.hunks[0].original, 10..81);
    assert_eq!(df.hunks[0].modified, 10..81);
    assert!(df.hunks[0].inner.is_empty());
    assert!(diff(&a, &a, &opts).is_empty());
    check_rows(&a, &b, &opts);
    assert_eq!(DiffOptions::default().max_lines, 50_000);
    assert!(!DiffOptions::default().ignore_trim_whitespace);
}

#[test]
fn twenty_thousand_lines_is_fast() {
    let a: String = (0..20_000).map(|i| format!("let value_{i} = compute({i});\n")).collect();
    let mut b = String::new();
    for i in 0..20_000 {
        match i % 500 {
            7 => b.push_str(&format!("let value_{i} = compute({});\n", i + 1)),
            250 => {} // deletion (merges with the insertion below)
            251 => {
                b.push_str("// inserted\n");
                b.push_str(&format!("let value_{i} = compute({i});\n"));
            }
            _ => b.push_str(&format!("let value_{i} = compute({i});\n")),
        }
    }
    let t = Instant::now();
    let df = d(&a, &b);
    let rows = side_by_side_rows(&df, line_count(&a), line_count(&b));
    let inl = inline_rows(&df, line_count(&a), line_count(&b));
    let folds = fold_unchanged(&rows, 3);
    let el = t.elapsed();
    assert!(el.as_millis() < 1500, "took {el:?}");
    // Per 500 lines: one modification, plus deletion+insertion merged into one hunk.
    assert_eq!(df.hunks.len(), 80);
    assert!(!rows.is_empty() && !inl.is_empty() && !folds.is_empty());
}

#[test]
fn twenty_thousand_completely_different_lines_finish() {
    let a: String = (0..20_000).map(|i| format!("a{i}\n")).collect();
    let b: String = (0..20_000).map(|i| format!("b{i}\n")).collect();
    let t = Instant::now();
    let df = d(&a, &b);
    let el = t.elapsed();
    assert!(el.as_secs() < 5, "took {el:?}");
    assert_eq!(df.hunks.len(), 1);
    assert_eq!(df.hunks[0].original, 0..20_000);
    check_rows(&a, &b, &DiffOptions::default());
}

#[derive(Clone, Copy)]
struct R(bool);
impl FoldRow for R {
    fn is_change(&self) -> bool {
        self.0
    }
}

fn pat(s: &str) -> Vec<R> {
    s.chars().map(|c| R(c == 'C')).collect()
}

#[test]
fn fold_unchanged_rules() {
    // 10 equal rows between two changes, context 2: keep 2+2, hide 6.
    assert_eq!(fold_unchanged(&pat("C..........C"), 2), vec![3..9]);
    // Exactly 2*context+1 = 5 equal rows: not collapsed.
    assert_eq!(fold_unchanged(&pat("C.....C"), 2), Vec::<std::ops::Range<usize>>::new());
    // 6 equal rows: collapsed (2 hidden).
    assert_eq!(fold_unchanged(&pat("C......C"), 2), vec![3..5]);
    // Leading and trailing stretches keep context only next to the change.
    assert_eq!(fold_unchanged(&pat("..........C.........."), 3), vec![0..7, 14..21]);
    // Short edge stretches are untouched.
    assert_eq!(fold_unchanged(&pat("..C.."), 3), Vec::<std::ops::Range<usize>>::new());
    // No changes at all: nothing is folded.
    assert!(fold_unchanged(&pat(".........."), 1).is_empty());
    assert!(fold_unchanged::<R>(&[], 1).is_empty());
    // context 0 hides the whole stretch if longer than 1.
    assert_eq!(fold_unchanged(&pat("C..C.C"), 0), vec![1..3]);
}

#[test]
fn fold_unchanged_on_real_rows() {
    let a: String = (0..100).map(|i| format!("l{i}\n")).collect();
    let b = a.replace("l50\n", "X\n");
    let df = d(&a, &b);
    let rows = side_by_side_rows(&df, 100, 100);
    assert_eq!(fold_unchanged(&rows, 3), vec![0..47, 54..100]);
    let inl = inline_rows(&df, 100, 100);
    // inline rows have one extra row (Removed + Added).
    assert_eq!(inl.len(), 101);
    assert_eq!(fold_unchanged(&inl, 3), vec![0..47, 55..101]);
}
