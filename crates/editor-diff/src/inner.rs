//! Word-level diff of a pair of lines.
//!
//! Tokens are: runs of word characters (alphanumeric or `_`), runs of
//! whitespace, and every other character on its own. Two changes that are
//! separated only by an unchanged whitespace token are merged into one so the
//! highlight does not flicker between words. Columns are `char` columns.

use std::ops::Range;

use similar::{Algorithm, DiffTag, capture_diff_slices};

use crate::{InnerChange, LineCharRange};

/// Lines longer than this many chars (either side) get no inner changes.
pub(crate) const MAX_INNER_LINE_CHARS: usize = 5_000;

struct Token<'a> {
    text: &'a str,
    start: usize,
    end: usize,
}

#[derive(PartialEq, Clone, Copy)]
enum Class {
    Word,
    Space,
    Other,
}

fn classify(c: char) -> Class {
    if c.is_alphanumeric() || c == '_' {
        Class::Word
    } else if c.is_whitespace() {
        Class::Space
    } else {
        Class::Other
    }
}

/// Tokenises `s`; token columns start at `base_col`. Returns the tokens and the
/// column just past the last char.
fn tokenize(s: &str, base_col: usize) -> (Vec<Token<'_>>, usize) {
    let mut tokens: Vec<Token<'_>> = Vec::new();
    let mut col = base_col;
    let mut cur: Option<(usize, usize, Class)> = None; // (byte start, col start, class)
    for (byte, c) in s.char_indices() {
        let class = classify(c);
        match cur {
            Some((_, _, k)) if k == class && class != Class::Other => {}
            _ => {
                if let Some((b, c0, _)) = cur {
                    tokens.push(Token { text: &s[b..byte], start: c0, end: col });
                }
                cur = Some((byte, col, class));
            }
        }
        col += 1;
    }
    if let Some((b, c0, _)) = cur {
        tokens.push(Token { text: &s[b..], start: c0, end: col });
    }
    (tokens, col)
}

fn is_blank(tokens: &[Token<'_>]) -> bool {
    tokens
        .iter()
        .all(|t| t.text.chars().all(char::is_whitespace))
}

fn cols(tokens: &[Token<'_>], r: &Range<usize>, line_end: usize) -> (usize, usize) {
    if r.start < r.end {
        (tokens[r.start].start, tokens[r.end - 1].end)
    } else {
        let at = tokens.get(r.start).map_or(line_end, |t| t.start);
        (at, at)
    }
}

/// Appends the inner changes between `orig` (line `orig_line`) and `modif`
/// (line `mod_line`) to `out`.
pub(crate) fn diff_line_pair(
    orig: &str,
    orig_line: usize,
    modif: &str,
    mod_line: usize,
    ignore_trim_whitespace: bool,
    out: &mut Vec<InnerChange>,
) {
    if orig.chars().count() > MAX_INNER_LINE_CHARS || modif.chars().count() > MAX_INNER_LINE_CHARS {
        return;
    }
    let (a_text, a_base) = trimmed(orig, ignore_trim_whitespace);
    let (b_text, b_base) = trimmed(modif, ignore_trim_whitespace);
    let (ta, a_end) = tokenize(a_text, a_base);
    let (tb, b_end) = tokenize(b_text, b_base);
    let sa: Vec<&str> = ta.iter().map(|t| t.text).collect();
    let sb: Vec<&str> = tb.iter().map(|t| t.text).collect();

    // Collect changed token ranges, merging touching ones.
    let mut changes: Vec<(Range<usize>, Range<usize>)> = Vec::new();
    for op in capture_diff_slices(Algorithm::Myers, &sa, &sb) {
        let (tag, a, b) = op.as_tag_tuple();
        if tag == DiffTag::Equal {
            continue;
        }
        match changes.last_mut() {
            Some((la, lb)) if la.end == a.start && lb.end == b.start => {
                la.end = a.end;
                lb.end = b.end;
            }
            _ => changes.push((a, b)),
        }
    }
    // Merge changes separated only by unchanged whitespace.
    let mut merged: Vec<(Range<usize>, Range<usize>)> = Vec::new();
    for (a, b) in changes {
        match merged.last_mut() {
            Some((la, lb)) if is_blank(&ta[la.end..a.start]) => {
                la.end = a.end;
                lb.end = b.end;
            }
            _ => merged.push((a, b)),
        }
    }
    for (a, b) in merged {
        let (os, oe) = cols(&ta, &a, a_end);
        let (ms, me) = cols(&tb, &b, b_end);
        out.push(InnerChange {
            original: LineCharRange { line: orig_line, start_col: os, end_col: oe },
            modified: LineCharRange { line: mod_line, start_col: ms, end_col: me },
        });
    }
}

/// The part of `line` that is compared, and its starting char column.
fn trimmed(line: &str, trim: bool) -> (&str, usize) {
    if !trim {
        return (line, 0);
    }
    let t = line.trim_start();
    let lead = line[..line.len() - t.len()].chars().count();
    (t.trim_end(), lead)
}
