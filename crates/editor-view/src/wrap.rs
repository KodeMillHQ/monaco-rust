//! Soft wrap: how buffer lines split into display rows.
//!
//! The editor is a monospace cell grid, so wrapping is a function of visual
//! columns only. [`break_points`] decides where one line splits; [`WrapMap`]
//! holds the result for the whole document together with the fold state, so
//! every "row ⇄ line" question in the view goes through one place.

use std::collections::HashMap;

use editor_core::Buffer;
use unicode_width::UnicodeWidthChar;

use crate::fold::FoldState;

/// One display row of a buffer line.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Seg {
    /// First char column shown on this row.
    pub start_col: usize,
    /// One past the last char column shown on this row.
    pub end_col: usize,
    /// Visual column (tabs expanded, from the line start) of `start_col`.
    pub start_vis: usize,
    /// Cells of continuation indent drawn before the text (0 on the first row).
    pub indent: usize,
}

/// Visual width of `ch` when it starts at visual column `vis`.
pub fn cell_width(ch: char, vis: usize, tab: usize) -> usize {
    if ch == '\t' { tab - vis % tab } else { ch.width().unwrap_or(0) }
}

fn is_break_after(c: char) -> bool {
    c.is_whitespace() || matches!(c, '-' | ',' | ';' | ')' | ']' | '}' | '/' | '|' | '&' | '?' | '!' | ':')
}

/// Where a line splits. Each entry is `(char column, visual column)` of the
/// start of a continuation row; an unwrapped line gives an empty list.
///
/// Rows break after whitespace or punctuation when that leaves a reasonably
/// full row, and in the middle of a word otherwise. Continuation rows are
/// indented like the line itself (capped at half the width), so `cols` is the
/// room for the first row and `cols - indent` for the rest.
pub fn break_points(text: &str, tab: usize, cols: usize) -> Vec<(usize, usize)> {
    let tab = tab.max(1);
    if cols < 4 {
        return Vec::new();
    }
    let chars: Vec<char> = text.chars().collect();
    // visual column at the start of every char, plus the end
    let mut pos = Vec::with_capacity(chars.len() + 1);
    let mut v = 0usize;
    for &c in &chars {
        pos.push(v);
        v += cell_width(c, v, tab);
    }
    pos.push(v);
    if v <= cols {
        return Vec::new();
    }
    let lead = chars.iter().position(|c| !matches!(c, ' ' | '\t')).unwrap_or(chars.len());
    let indent = pos[lead].min(cols / 2);
    let mut out = Vec::new();
    let mut start = 0usize;
    while start < chars.len() {
        let room = if start == 0 { cols } else { cols - indent };
        let base = pos[start];
        // first char that does not fit
        let mut end = start;
        while end < chars.len() && pos[end + 1] - base <= room {
            end += 1;
        }
        if end >= chars.len() {
            break;
        }
        if end == start {
            end = start + 1; // a char wider than the row still makes progress
        } else {
            // prefer a break after whitespace/punctuation in the last 2/3 of the row
            let min_fill = room / 3;
            if let Some(j) = (start + 1..=end).rev().find(|&j| is_break_after(chars[j - 1]) && pos[j] - base >= min_fill) {
                if j > start {
                    end = j;
                }
            }
        }
        out.push((end, pos[end]));
        start = end;
    }
    out
}

/// Row layout of the whole document: wrapping and folding together.
#[derive(Clone, Debug, Default)]
pub struct WrapMap {
    cols: usize,
    tab: usize,
    version: u64,
    fold_rev: u64,
    /// Continuation starts for lines that wrap.
    breaks: HashMap<usize, Vec<(usize, usize)>>,
    /// First row of each line, plus a final entry with the row count.
    /// Hidden (folded) lines have no rows of their own.
    first_row: Vec<usize>,
    valid: bool,
}

impl WrapMap {
    /// Does this map still describe the given state?
    pub fn is_current(&self, version: u64, fold_rev: u64, cols: usize, tab: usize) -> bool {
        self.valid && self.version == version && self.fold_rev == fold_rev && self.cols == cols && self.tab == tab
    }

    pub fn build(buf: &Buffer, folds: &FoldState, cols: usize, tab: usize) -> Self {
        let lines = buf.len_lines();
        let mut breaks = HashMap::new();
        let mut first_row = Vec::with_capacity(lines + 1);
        let mut row = 0usize;
        let tabw = tab.max(1);
        for line in 0..lines {
            first_row.push(row);
            if folds.is_hidden(line) {
                continue;
            }
            // chars * widest cell can't reach the row width: skip reading the text
            if buf.line_len(line) * tabw.max(2) > cols {
                let b = break_points(&buf.line_text(line), tab, cols);
                if !b.is_empty() {
                    row += b.len();
                    breaks.insert(line, b);
                }
            }
            row += 1;
        }
        first_row.push(row);
        Self { cols, tab, version: buf.version(), fold_rev: folds.revision(), breaks, first_row, valid: true }
    }

    pub fn cols(&self) -> usize {
        self.cols
    }

    pub fn row_count(&self) -> usize {
        self.first_row.last().copied().unwrap_or(0)
    }

    /// The `(line, segment)` shown on `row`.
    pub fn row_to_line_seg(&self, row: usize) -> (usize, usize) {
        let lines = self.first_row.len().saturating_sub(1);
        if lines == 0 {
            return (0, 0);
        }
        let row = row.min(self.row_count().saturating_sub(1));
        let line = self.first_row.partition_point(|&r| r <= row).saturating_sub(1).min(lines - 1);
        (line, row - self.first_row[line])
    }

    /// First row of `line`.
    pub fn line_first_row(&self, line: usize) -> usize {
        self.first_row[line.min(self.first_row.len() - 1)]
    }

    /// Number of rows `line` occupies (0 when folded away).
    pub fn rows_of(&self, line: usize) -> usize {
        match self.first_row.get(line + 1) {
            Some(&next) => next - self.first_row[line],
            None => 1,
        }
    }

    /// Segments of `line`; `len` is its length in chars.
    pub fn segs(&self, buf: &Buffer, line: usize) -> Vec<Seg> {
        let len = buf.line_len(line);
        let Some(b) = self.breaks.get(&line) else {
            return vec![Seg { start_col: 0, end_col: len, start_vis: 0, indent: 0 }];
        };
        let indent = self.indent_of(buf, line);
        let mut out = Vec::with_capacity(b.len() + 1);
        let mut prev = (0usize, 0usize);
        for (i, &(col, vis)) in b.iter().enumerate() {
            out.push(Seg { start_col: prev.0, end_col: col, start_vis: prev.1, indent: if i == 0 { 0 } else { indent } });
            prev = (col, vis);
        }
        out.push(Seg { start_col: prev.0, end_col: len, start_vis: prev.1, indent });
        out
    }

    fn indent_of(&self, buf: &Buffer, line: usize) -> usize {
        let text = buf.line_text(line);
        let mut v = 0usize;
        for c in text.chars() {
            if c == ' ' || c == '\t' {
                v += cell_width(c, v, self.tab.max(1));
            } else {
                break;
            }
        }
        v.min(self.cols / 2)
    }

    /// Segment of `line` that holds char column `col` (the last one for the
    /// end of the line).
    pub fn seg_of_col(&self, line: usize, col: usize) -> usize {
        match self.breaks.get(&line) {
            Some(b) => b.partition_point(|&(c, _)| c <= col),
            None => 0,
        }
    }

    /// Does any line wrap?
    pub fn any_wrapped(&self) -> bool {
        !self.breaks.is_empty()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rows(text: &str, cols: usize) -> Vec<String> {
        let chars: Vec<char> = text.chars().collect();
        let b = break_points(text, 4, cols);
        let mut out = Vec::new();
        let mut prev = 0;
        for (c, _) in b {
            out.push(chars[prev..c].iter().collect());
            prev = c;
        }
        out.push(chars[prev..].iter().collect());
        out
    }

    #[test]
    fn short_lines_do_not_wrap() {
        assert!(break_points("hello world", 4, 20).is_empty());
        assert!(break_points("", 4, 20).is_empty());
    }

    #[test]
    fn breaks_after_spaces() {
        let r = rows("the quick brown fox jumps over", 16);
        assert_eq!(r, ["the quick brown ", "fox jumps over"]);
    }

    #[test]
    fn long_word_breaks_mid_word() {
        let r = rows("abcdefghijklmnopqrstuvwxyz", 10);
        assert_eq!(r.concat(), "abcdefghijklmnopqrstuvwxyz");
        assert!(r.iter().all(|s| s.chars().count() <= 10), "{r:?}");
        assert!(r.len() >= 3);
    }

    #[test]
    fn continuation_rows_respect_indent() {
        let text = format!("    {}", "x".repeat(60));
        let b = break_points(&text, 4, 20);
        // first row 20 cells, later rows 16 (indent 4)
        assert_eq!(b[0].0, 20);
        assert_eq!(b[1].0 - b[0].0, 16);
    }

    #[test]
    fn wide_chars_and_tabs_count_as_cells() {
        // 6 double-width chars = 12 cells; 10 per row -> 5 chars then 1
        let r = rows("日本語日本語", 10);
        assert_eq!(r, ["日本語日本", "語"]);
        let r = rows("\t\tab\tcd", 9); // tabs expand to 4+4, a=8, b=9 -> breaks
        assert!(r.len() >= 2, "{r:?}");
    }

    #[test]
    fn progress_is_guaranteed_when_a_char_is_wider_than_the_row() {
        let r = rows("日日日", 4);
        assert_eq!(r.concat(), "日日日");
        let r = rows("abcdef", 4);
        assert_eq!(r.concat(), "abcdef");
    }

    #[test]
    fn map_counts_rows_and_resolves_them() {
        let buf = Buffer::new("short\nthe quick brown fox jumps over the lazy dog\nend");
        let folds = FoldState::default();
        let m = WrapMap::build(&buf, &folds, 16, 4);
        assert!(m.row_count() > 3);
        assert_eq!(m.row_to_line_seg(0), (0, 0));
        assert_eq!(m.line_first_row(1), 1);
        let rows1 = m.rows_of(1);
        assert!(rows1 >= 3);
        assert_eq!(m.row_to_line_seg(1 + rows1 - 1), (1, rows1 - 1));
        assert_eq!(m.row_to_line_seg(1 + rows1), (2, 0));
        let segs = m.segs(&buf, 1);
        assert_eq!(segs.len(), rows1);
        assert_eq!(segs[0].start_col, 0);
        assert_eq!(segs.last().unwrap().end_col, buf.line_len(1));
        // contiguous coverage
        for w in segs.windows(2) {
            assert_eq!(w[0].end_col, w[1].start_col);
        }
        assert_eq!(m.seg_of_col(1, 0), 0);
        assert_eq!(m.seg_of_col(1, segs[1].start_col), 1);
        assert_eq!(m.seg_of_col(1, buf.line_len(1)), rows1 - 1);
    }
}
