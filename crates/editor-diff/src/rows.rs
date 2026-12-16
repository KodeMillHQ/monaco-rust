//! Row models for rendering a [`Diff`]: side-by-side, inline, and folding.
//!
//! Hunks are walked in order; between hunks both sides advance in lock step
//! (equal lines). Inside a hunk the two sides are paired 1:1 as far as both
//! have lines (`Changed` in side-by-side), and the longer side's remainder is
//! padded with `None` on the other side (`Removed` / `Added`).

use std::ops::Range;

use crate::Diff;

/// Classification of a [`SideRow`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RowKind {
    /// Same text on both sides (`left` and `right` are both `Some`).
    Equal,
    /// Only on the modified side (`left` is `None`).
    Added,
    /// Only on the original side (`right` is `None`).
    Removed,
    /// Paired lines that differ (both sides `Some`).
    Changed,
}

/// One aligned row of a side-by-side view. `left` is an original line index,
/// `right` a modified line index (both 0-based).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SideRow {
    pub left: Option<usize>,
    pub right: Option<usize>,
    pub kind: RowKind,
}

/// Classification of an [`InlineRow`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InlineKind {
    /// Unchanged line; `line` is the **modified** line index.
    Context,
    /// Deleted line; `line` is the **original** line index.
    Removed,
    /// Inserted line; `line` is the **modified** line index.
    Added,
}

/// One row of an inline (unified) view.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct InlineRow {
    pub kind: InlineKind,
    /// Original line for `Removed`, modified line for `Context` and `Added`.
    pub line: usize,
}

/// Rows that [`fold_unchanged`] can classify as change / no change.
pub trait FoldRow {
    /// `true` if the row is part of a change (never folded).
    fn is_change(&self) -> bool;
}

impl FoldRow for SideRow {
    fn is_change(&self) -> bool {
        self.kind != RowKind::Equal
    }
}

impl FoldRow for InlineRow {
    fn is_change(&self) -> bool {
        self.kind != InlineKind::Context
    }
}

/// Builds aligned side-by-side rows. `original_line_count` /
/// `modified_line_count` are the line counts of the diffed texts (see
/// [`crate::line_count`]); they only determine the trailing equal rows.
///
/// Every original line index appears exactly once in `left`, every modified
/// line index exactly once in `right`, both in increasing order.
pub fn side_by_side_rows(
    diff: &Diff,
    original_line_count: usize,
    modified_line_count: usize,
) -> Vec<SideRow> {
    let mut rows = Vec::with_capacity(original_line_count.max(modified_line_count));
    let (mut o, mut m) = (0usize, 0usize);
    let equal = |rows: &mut Vec<SideRow>, o: &mut usize, m: &mut usize, n: usize| {
        for _ in 0..n {
            rows.push(SideRow { left: Some(*o), right: Some(*m), kind: RowKind::Equal });
            *o += 1;
            *m += 1;
        }
    };
    for h in &diff.hunks {
        let n = h
            .original
            .start
            .saturating_sub(o)
            .min(h.modified.start.saturating_sub(m));
        equal(&mut rows, &mut o, &mut m, n);
        let (ol, ml) = (h.original.len(), h.modified.len());
        for k in 0..ol.max(ml) {
            let left = (k < ol).then(|| h.original.start + k);
            let right = (k < ml).then(|| h.modified.start + k);
            let kind = match (left, right) {
                (Some(_), Some(_)) => RowKind::Changed,
                (Some(_), None) => RowKind::Removed,
                _ => RowKind::Added,
            };
            rows.push(SideRow { left, right, kind });
        }
        o = h.original.end;
        m = h.modified.end;
    }
    let n = original_line_count
        .saturating_sub(o)
        .min(modified_line_count.saturating_sub(m));
    equal(&mut rows, &mut o, &mut m, n);
    rows
}

/// Builds unified-style rows: unchanged lines as `Context` (modified line
/// index), then for each hunk all `Removed` rows (original indices) followed by
/// all `Added` rows (modified indices).
///
/// Every original line appears once as `Context`-equivalent or `Removed`, and
/// every modified line once as `Context` or `Added`.
pub fn inline_rows(
    diff: &Diff,
    original_line_count: usize,
    modified_line_count: usize,
) -> Vec<InlineRow> {
    let mut rows = Vec::with_capacity(original_line_count.max(modified_line_count));
    let (mut o, mut m) = (0usize, 0usize);
    for h in &diff.hunks {
        let n = h
            .original
            .start
            .saturating_sub(o)
            .min(h.modified.start.saturating_sub(m));
        rows.extend((0..n).map(|k| InlineRow { kind: InlineKind::Context, line: m + k }));
        rows.extend(h.original.clone().map(|line| InlineRow { kind: InlineKind::Removed, line }));
        rows.extend(h.modified.clone().map(|line| InlineRow { kind: InlineKind::Added, line }));
        o = h.original.end;
        m = h.modified.end;
    }
    let n = original_line_count
        .saturating_sub(o)
        .min(modified_line_count.saturating_sub(m));
    rows.extend((0..n).map(|k| InlineRow { kind: InlineKind::Context, line: m + k }));
    rows
}

/// Returns the row-index ranges of unchanged stretches a UI may collapse.
///
/// An unchanged stretch is a maximal run of non-change rows. It is collapsible
/// only if it is **longer than `2 * context + 1`** rows. `context` rows are
/// kept visible next to each adjacent change: a stretch between two changes
/// keeps `context` rows at both ends; a stretch at the start (or end) of the
/// rows keeps `context` rows only on the side touching a change. The returned
/// ranges (indices into `rows`, end-exclusive, ascending, disjoint) are the
/// hidden rows, each at least 2 rows long. If there is no change at all there
/// is nothing to anchor context on and nothing is folded.
pub fn fold_unchanged<R: FoldRow>(rows: &[R], context: usize) -> Vec<Range<usize>> {
    let n = rows.len();
    let mut out = Vec::new();
    if !rows.iter().any(FoldRow::is_change) {
        return out;
    }
    let threshold = context.saturating_mul(2).saturating_add(1);
    let mut i = 0;
    while i < n {
        if rows[i].is_change() {
            i += 1;
            continue;
        }
        let s = i;
        while i < n && !rows[i].is_change() {
            i += 1;
        }
        let e = i;
        if e - s > threshold {
            let from = if s == 0 { 0 } else { s + context };
            let to = if e == n { n } else { e - context };
            if to > from {
                out.push(from..to);
            }
        }
    }
    out
}
