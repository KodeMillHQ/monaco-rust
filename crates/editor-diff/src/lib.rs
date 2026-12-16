//! Diff engine for the editor's diff view: line diff with word-level inner
//! changes, side-by-side / inline row models, folding and hunk navigation.
//!
//! # Conventions
//!
//! All line numbers are 0-based, all columns are **`char`** columns (not
//! bytes), all ranges are end-exclusive. The API works on `&str`.
//!
//! # Decisions
//!
//! * **Lines.** Split on `\n`; a `\r` before it is dropped, so CRLF and LF
//!   texts of the same content are equal. A final terminator does not create
//!   an extra line, hence a missing trailing newline is *not* a difference
//!   (`"a"` vs `"a\n"` has no hunks). See [`split_lines`] / [`line_count`].
//! * **Algorithm.** Common prefix/suffix lines are trimmed, the rest is diffed
//!   with Myers (via the `similar` crate) over interned line ids with a 1 s
//!   deadline, after which `similar` returns a coarser (still valid) diff.
//! * **Hunks.** Adjacent changes are one hunk. Hunks are separated by at least
//!   one equal line on both sides. An empty `original` (or `modified`) range
//!   is a pure insertion (deletion) positioned at that line.
//! * **Inner changes.** Only for hunks with lines on both sides. Line `k` of
//!   the original block is paired with line `k` of the modified block for
//!   `k < min(len_original, len_modified)`; surplus lines get no inner
//!   changes (the UI highlights them as whole lines). Pairs are diffed at word
//!   level (words, whitespace runs, single punctuation chars). Changes
//!   separated only by an unchanged whitespace token are merged. One side of
//!   an inner change may be an empty range (pure insertion/deletion of text).
//!   Lines over 5000 chars get no inner changes. Combining marks are not
//!   treated specially (a decomposed `e + U+0301` splits into two tokens).
//! * **`ignore_trim_whitespace`.** Lines compare equal if equal after trimming
//!   leading and trailing Unicode whitespace; inner diffs ignore the leading
//!   and trailing whitespace of each line too.
//! * **Large inputs.** If either side has more than `max_lines` lines, a cheap
//!   fallback is used: common prefix/suffix lines are trimmed and the middle
//!   becomes a single hunk without inner changes.
//! * **Navigation.** A hunk "covers" its modified lines; a pure deletion
//!   (empty modified range) covers the single modified line at its position
//!   (where a UI draws the deletion marker). See [`Diff::hunk_at_modified_line`],
//!   [`Diff::next_hunk`], [`Diff::prev_hunk`]; they do not wrap around.

mod inner;
mod rows;
mod text;

use std::collections::HashMap;
use std::ops::Range;
use std::time::{Duration, Instant};

use similar::{Algorithm, DiffTag, capture_diff_deadline};

pub use rows::{
    FoldRow, InlineKind, InlineRow, RowKind, SideRow, fold_unchanged, inline_rows,
    side_by_side_rows,
};
pub use text::{line_count, split_lines};

/// Time budget for the line-level Myers diff.
const LINE_DIFF_BUDGET: Duration = Duration::from_secs(1);

/// Options for [`diff`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DiffOptions {
    /// Compare lines after trimming leading/trailing whitespace.
    pub ignore_trim_whitespace: bool,
    /// Above this many lines (either side) use the cheap whole-block fallback.
    pub max_lines: usize,
}

impl Default for DiffOptions {
    fn default() -> Self {
        Self { ignore_trim_whitespace: false, max_lines: 50_000 }
    }
}

/// A span of chars on one line: `start_col..end_col` (may be empty).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LineCharRange {
    pub line: usize,
    pub start_col: usize,
    pub end_col: usize,
}

/// A word-level change inside a paired line.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct InnerChange {
    pub original: LineCharRange,
    pub modified: LineCharRange,
}

/// A maximal block of changed lines.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Hunk {
    /// Changed original lines (empty = pure insertion before that line).
    pub original: Range<usize>,
    /// Changed modified lines (empty = pure deletion at that line).
    pub modified: Range<usize>,
    /// Word-level changes (see the crate docs for when these exist).
    pub inner: Vec<InnerChange>,
}

impl Hunk {
    /// Modified lines this hunk covers for navigation: `modified`, or the one
    /// line at its position for a pure deletion.
    fn covered_modified(&self) -> Range<usize> {
        self.modified.start..self.modified.end.max(self.modified.start + 1)
    }
}

/// Result of [`diff`]: hunks in ascending order.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Diff {
    pub hunks: Vec<Hunk>,
}

impl Diff {
    /// `true` if the texts are equal (under the options used).
    pub fn is_empty(&self) -> bool {
        self.hunks.is_empty()
    }

    /// Index of the hunk covering modified line `line`, if any.
    pub fn hunk_at_modified_line(&self, line: usize) -> Option<usize> {
        let i = self
            .hunks
            .partition_point(|h| h.covered_modified().end <= line);
        self.hunks
            .get(i)
            .filter(|h| h.covered_modified().start <= line)
            .map(|_| i)
    }

    /// First hunk starting strictly after modified line `from` (F7).
    pub fn next_hunk(&self, from_modified_line: usize) -> Option<usize> {
        let i = self
            .hunks
            .partition_point(|h| h.modified.start <= from_modified_line);
        (i < self.hunks.len()).then_some(i)
    }

    /// Last hunk lying entirely before modified line `from` (Shift+F7). When
    /// `from` is inside a hunk this is the hunk before it.
    pub fn prev_hunk(&self, from_modified_line: usize) -> Option<usize> {
        let i = self
            .hunks
            .partition_point(|h| h.covered_modified().end <= from_modified_line);
        i.checked_sub(1)
    }
}

/// Diffs `original` against `modified`. See the crate docs for the rules.
pub fn diff(original: &str, modified: &str, opts: &DiffOptions) -> Diff {
    let a = split_lines(original);
    let b = split_lines(modified);
    let ka: Vec<&str> = a.iter().map(|l| text::line_key(l, opts.ignore_trim_whitespace)).collect();
    let kb: Vec<&str> = b.iter().map(|l| text::line_key(l, opts.ignore_trim_whitespace)).collect();

    let prefix = ka.iter().zip(&kb).take_while(|(x, y)| x == y).count();
    let max_suffix = ka.len().min(kb.len()) - prefix;
    let suffix = ka
        .iter()
        .rev()
        .zip(kb.iter().rev())
        .take(max_suffix)
        .take_while(|(x, y)| x == y)
        .count();
    let (ma, mb) = (prefix..ka.len() - suffix, prefix..kb.len() - suffix);
    if ma.is_empty() && mb.is_empty() {
        return Diff::default();
    }

    if a.len().max(b.len()) > opts.max_lines {
        return Diff { hunks: vec![Hunk { original: ma, modified: mb, inner: Vec::new() }] };
    }

    // Intern the middle section so the diff compares integers.
    let mut ids: HashMap<&str, u32> = HashMap::new();
    let ia: Vec<u32> = ka[ma.clone()].iter().map(|s| intern_key(&mut ids, s)).collect();
    let ib: Vec<u32> = kb[mb.clone()].iter().map(|s| intern_key(&mut ids, s)).collect();

    let deadline = Instant::now().checked_add(LINE_DIFF_BUDGET);
    let ops = capture_diff_deadline(
        Algorithm::Myers,
        &ia[..],
        0..ia.len(),
        &ib[..],
        0..ib.len(),
        deadline,
    );

    let mut ranges: Vec<(Range<usize>, Range<usize>)> = Vec::new();
    let mut open = false;
    for op in ops {
        let (tag, o, m) = op.as_tag_tuple();
        if tag == DiffTag::Equal {
            open = false;
            continue;
        }
        let (o, m) = (o.start + prefix..o.end + prefix, m.start + prefix..m.end + prefix);
        match ranges.last_mut() {
            Some((lo, lm)) if open => {
                lo.end = o.end;
                lm.end = m.end;
            }
            _ => ranges.push((o, m)),
        }
        open = true;
    }

    let hunks = ranges
        .into_iter()
        .map(|(original, modified)| {
            let mut inner = Vec::new();
            for k in 0..original.len().min(modified.len()) {
                let (ol, ml) = (original.start + k, modified.start + k);
                inner::diff_line_pair(a[ol], ol, b[ml], ml, opts.ignore_trim_whitespace, &mut inner);
            }
            Hunk { original, modified, inner }
        })
        .collect();
    Diff { hunks }
}

fn intern_key<'a>(ids: &mut HashMap<&'a str, u32>, s: &'a str) -> u32 {
    let next = ids.len() as u32;
    *ids.entry(s).or_insert(next)
}
