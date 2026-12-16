//! Code folding by indentation, with the mapping between buffer lines and the
//! rows that are actually shown.

use editor_core::Buffer;

/// A foldable region: `start` stays visible, `start+1..=end` is what hides.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FoldRange {
    pub start: usize,
    pub end: usize,
}

/// Fold regions from indentation: a line starts a region when the following
/// non-blank lines are indented deeper; the region ends at the last non-blank
/// line before indentation returns to the starting level.
pub fn compute_folds(buf: &Buffer, tab_size: usize) -> Vec<FoldRange> {
    let mut out = Vec::new();
    let mut stack: Vec<(usize, usize)> = Vec::new(); // (start line, indent)
    let mut last_non_blank: Option<usize> = None;
    for line in 0..buf.len_lines() {
        let text = buf.line_text(line);
        let Some(indent) = indent_width(&text, tab_size) else { continue };
        while let Some(&(start, ind)) = stack.last() {
            if ind < indent {
                break;
            }
            stack.pop();
            if let Some(end) = last_non_blank.filter(|&e| e > start) {
                out.push(FoldRange { start, end });
            }
        }
        stack.push((line, indent));
        last_non_blank = Some(line);
    }
    while let Some((start, _)) = stack.pop() {
        if let Some(end) = last_non_blank.filter(|&e| e > start) {
            out.push(FoldRange { start, end });
        }
    }
    out.sort_by_key(|r| (r.start, std::cmp::Reverse(r.end)));
    out
}

/// Display width of the leading blanks, or `None` for a blank line.
fn indent_width(text: &str, tab: usize) -> Option<usize> {
    let mut w = 0;
    for c in text.chars() {
        match c {
            ' ' => w += 1,
            '\t' => w += tab - w % tab,
            _ => return Some(w),
        }
    }
    None
}

/// Which regions are folded and the line/row mapping that follows from it.
#[derive(Clone, Debug, Default)]
pub struct FoldState {
    ranges: Vec<FoldRange>,
    /// Start lines of folded ranges.
    collapsed: Vec<usize>,
    /// Hidden line spans (start+1..=end), sorted and non-overlapping.
    hidden: Vec<(usize, usize)>,
    /// Bumped whenever the hidden spans are rebuilt, so caches can tell.
    rev: u64,
}

impl FoldState {
    /// Changes whenever the set of hidden lines may have changed.
    pub fn revision(&self) -> u64 {
        self.rev
    }

    pub fn ranges(&self) -> &[FoldRange] {
        &self.ranges
    }

    pub fn collapsed_starts(&self) -> &[usize] {
        &self.collapsed
    }

    /// Replace the available regions (after the text changed). Folded starts
    /// that are no longer a region are dropped.
    pub fn set_ranges(&mut self, ranges: Vec<FoldRange>) {
        self.ranges = ranges;
        let ranges = &self.ranges;
        self.collapsed.retain(|s| ranges.iter().any(|r| r.start == *s));
        self.rebuild();
    }

    pub fn set_collapsed(&mut self, starts: Vec<usize>) {
        self.collapsed = starts;
        let ranges = &self.ranges;
        self.collapsed.retain(|s| ranges.iter().any(|r| r.start == *s));
        self.collapsed.sort_unstable();
        self.collapsed.dedup();
        self.rebuild();
    }

    fn rebuild(&mut self) {
        self.rev += 1;
        self.hidden.clear();
        let mut covered_to = 0usize;
        for &s in &self.collapsed {
            let Some(r) = self.ranges.iter().filter(|r| r.start == s).max_by_key(|r| r.end) else { continue };
            if r.end < covered_to && !self.hidden.is_empty() {
                continue;
            }
            let from = (r.start + 1).max(covered_to);
            if from <= r.end {
                self.hidden.push((from, r.end));
                covered_to = r.end + 1;
            }
        }
    }

    pub fn is_collapsed(&self, start: usize) -> bool {
        self.collapsed.contains(&start)
    }

    pub fn region_starting_at(&self, line: usize) -> Option<FoldRange> {
        self.ranges.iter().filter(|r| r.start == line).max_by_key(|r| r.end).copied()
    }

    pub fn toggle(&mut self, line: usize) {
        let mut c = self.collapsed.clone();
        if let Some(i) = c.iter().position(|&s| s == line) {
            c.remove(i);
        } else {
            c.push(line);
        }
        self.set_collapsed(c);
    }

    pub fn fold_all(&mut self) {
        let starts = self.ranges.iter().map(|r| r.start).collect();
        self.set_collapsed(starts);
    }

    pub fn unfold_all(&mut self) {
        self.set_collapsed(Vec::new());
    }

    /// Innermost region containing `line` (including its start line).
    pub fn innermost_at(&self, line: usize) -> Option<FoldRange> {
        self.ranges.iter().filter(|r| r.start <= line && line <= r.end).min_by_key(|r| r.end - r.start).copied()
    }

    /// Unfold every folded region that hides `line`. Returns true if any did.
    pub fn reveal(&mut self, line: usize) -> bool {
        if !self.is_hidden(line) {
            return false;
        }
        let keep: Vec<usize> = self
            .collapsed
            .iter()
            .copied()
            .filter(|&s| !self.ranges.iter().any(|r| r.start == s && r.start < line && line <= r.end))
            .collect();
        self.set_collapsed(keep);
        true
    }

    pub fn is_hidden(&self, line: usize) -> bool {
        let i = self.hidden.partition_point(|&(_, e)| e < line);
        self.hidden.get(i).is_some_and(|&(s, e)| s <= line && line <= e)
    }

    pub fn hidden_total(&self) -> usize {
        self.hidden.iter().map(|&(s, e)| e - s + 1).sum()
    }

    /// Number of rows shown for a document of `lines` lines.
    pub fn row_count(&self, lines: usize) -> usize {
        lines.saturating_sub(self.hidden_total())
    }

    /// The buffer line shown on `row`.
    pub fn row_to_line(&self, row: usize) -> usize {
        let mut line = row;
        for &(s, e) in &self.hidden {
            if s <= line {
                line += e - s + 1;
            } else {
                break;
            }
        }
        line
    }

    /// The row showing `line` (a hidden line maps to its fold header's row).
    pub fn line_to_row(&self, line: usize) -> usize {
        let mut hidden_before = 0;
        for &(s, e) in &self.hidden {
            if e < line {
                hidden_before += e - s + 1;
            } else if s <= line {
                return s - 1 - hidden_before;
            } else {
                break;
            }
        }
        line - hidden_before
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SRC: &str = "fn a() {\n    if x {\n        y;\n\n        z;\n    }\n    w;\n}\nfn b() {\n    q;\n}";

    #[test]
    fn indentation_regions_nest_and_skip_trailing_blanks() {
        let f = compute_folds(&Buffer::new(SRC), 4);
        let pairs: Vec<_> = f.iter().map(|r| (r.start, r.end)).collect();
        // the closing brace line stays visible
        assert_eq!(pairs, vec![(0, 6), (1, 4), (8, 9)]);
        // blank-line handling: region ends at last non-blank line
        let f = compute_folds(&Buffer::new("a\n  b\n\n\nc"), 4);
        assert_eq!(f, vec![FoldRange { start: 0, end: 1 }]);
    }

    #[test]
    fn single_lines_and_flat_text_have_no_regions() {
        assert!(compute_folds(&Buffer::new("a\nb\nc"), 4).is_empty());
        assert!(compute_folds(&Buffer::new(""), 4).is_empty());
    }

    #[test]
    fn tabs_count_as_indent() {
        let f = compute_folds(&Buffer::new("a\n\tb\n\t\tc\nd"), 4);
        assert_eq!(f.iter().map(|r| (r.start, r.end)).collect::<Vec<_>>(), vec![(0, 2), (1, 2)]);
    }

    fn state() -> FoldState {
        let mut s = FoldState::default();
        s.set_ranges(compute_folds(&Buffer::new(SRC), 4));
        s
    }

    #[test]
    fn folding_hides_lines_and_maps_rows() {
        let mut s = state();
        assert_eq!(s.row_count(11), 11);
        s.toggle(1);
        assert!(s.is_hidden(2) && s.is_hidden(4) && !s.is_hidden(5));
        assert_eq!(s.row_count(11), 8);
        assert_eq!(s.row_to_line(1), 1);
        assert_eq!(s.row_to_line(2), 5);
        assert_eq!(s.row_to_line(6), 9);
        assert_eq!(s.line_to_row(5), 2);
        assert_eq!(s.line_to_row(3), 1);
        assert_eq!(s.line_to_row(10), 7);
    }

    #[test]
    fn nested_folds_do_not_double_count() {
        let mut s = state();
        s.toggle(1);
        s.toggle(0);
        assert_eq!(s.hidden_total(), 6);
        assert_eq!(s.row_count(11), 5);
        assert_eq!(s.row_to_line(1), 7);
        for row in 0..5 {
            assert_eq!(s.line_to_row(s.row_to_line(row)), row);
        }
    }

    #[test]
    fn reveal_unfolds_what_hides_a_line() {
        let mut s = state();
        s.fold_all();
        assert!(s.reveal(3));
        assert!(!s.is_hidden(3));
        assert!(!s.reveal(3));
        assert!(s.is_collapsed(8));
    }

    #[test]
    fn stale_collapsed_starts_are_dropped_when_ranges_change() {
        let mut s = state();
        s.toggle(8);
        s.set_ranges(compute_folds(&Buffer::new("a\nb"), 4));
        assert!(s.collapsed_starts().is_empty());
        assert_eq!(s.row_count(2), 2);
    }
}
