//! The text storage: a rope with line/column helpers and grapheme navigation.

use crate::edit::{Edit, EditError, normalize};
use ropey::Rope;
use std::ops::Range;
use unicode_segmentation::UnicodeSegmentation;
use unicode_width::UnicodeWidthChar;

/// A zero-based line and a zero-based column counted in chars.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Position {
    pub line: usize,
    pub col: usize,
}

impl Position {
    pub const fn new(line: usize, col: usize) -> Self {
        Self { line, col }
    }
}

/// Line ending style of a document.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Eol {
    Lf,
    CrLf,
    Cr,
}

impl Eol {
    pub fn as_str(self) -> &'static str {
        match self {
            Eol::Lf => "\n",
            Eol::CrLf => "\r\n",
            Eol::Cr => "\r",
        }
    }

    /// The style used by most line breaks in `text`; `Lf` when there are none.
    pub fn detect(text: &str) -> Eol {
        let (mut lf, mut crlf, mut cr) = (0usize, 0usize, 0usize);
        let mut it = text.chars().peekable();
        while let Some(c) = it.next() {
            match c {
                '\r' => {
                    if it.peek() == Some(&'\n') {
                        it.next();
                        crlf += 1;
                    } else {
                        cr += 1;
                    }
                }
                '\n' => lf += 1,
                _ => {}
            }
        }
        if crlf > lf && crlf >= cr {
            Eol::CrLf
        } else if cr > lf && cr > crlf {
            Eol::Cr
        } else {
            Eol::Lf
        }
    }
}

/// Result of applying a set of edits.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Applied {
    /// The normalized edits that were applied (old coordinates).
    pub edits: Vec<Edit>,
    /// Edits that undo this change (coordinates of the new text).
    pub inverse: Vec<Edit>,
}

/// Text plus a version counter that grows with every change.
#[derive(Clone, Debug, Default)]
pub struct Buffer {
    rope: Rope,
    version: u64,
}

impl Buffer {
    pub fn new(text: &str) -> Self {
        Self { rope: Rope::from_str(text), version: 0 }
    }

    pub fn version(&self) -> u64 {
        self.version
    }

    pub fn len_chars(&self) -> usize {
        self.rope.len_chars()
    }

    pub fn is_empty(&self) -> bool {
        self.rope.len_chars() == 0
    }

    /// Number of lines. A trailing line break starts a new, empty line.
    pub fn len_lines(&self) -> usize {
        self.rope.len_lines()
    }

    pub fn to_string_lossless(&self) -> String {
        self.rope.to_string()
    }

    pub fn eol(&self) -> Eol {
        // Looking at the first few KB is enough to know the file's style.
        let n = self.rope.len_chars().min(8192);
        Eol::detect(&self.rope.slice(..n).to_string())
    }

    pub fn char_at(&self, offset: usize) -> Option<char> {
        (offset < self.len_chars()).then(|| self.rope.char(offset))
    }

    pub fn slice_to_string(&self, range: Range<usize>) -> String {
        self.rope.slice(range).to_string()
    }

    // ---- lines -------------------------------------------------------------

    /// Offset of the first char of `line` (clamped to the last line).
    pub fn line_start(&self, line: usize) -> usize {
        self.rope.line_to_char(line.min(self.len_lines() - 1))
    }

    /// Offset just before the line break of `line` (or the end of the text).
    pub fn line_end(&self, line: usize) -> usize {
        let line = line.min(self.len_lines() - 1);
        let start = self.rope.line_to_char(line);
        let slice = self.rope.line(line);
        let mut n = slice.len_chars();
        while n > 0 && matches!(slice.char(n - 1), '\n' | '\r') {
            n -= 1;
        }
        start + n
    }

    /// Offset just after the line break of `line` (start of the next line).
    pub fn line_end_with_break(&self, line: usize) -> usize {
        let line = line.min(self.len_lines() - 1);
        self.rope.line_to_char(line) + self.rope.line(line).len_chars()
    }

    /// Chars on `line`, not counting the line break.
    pub fn line_len(&self, line: usize) -> usize {
        self.line_end(line) - self.line_start(line)
    }

    /// Text of `line` without its line break.
    pub fn line_text(&self, line: usize) -> String {
        self.slice_to_string(self.line_start(line)..self.line_end(line))
    }

    pub fn offset_to_position(&self, offset: usize) -> Position {
        let offset = offset.min(self.len_chars());
        let line = self.rope.char_to_line(offset);
        Position { line, col: offset - self.rope.line_to_char(line) }
    }

    /// Offset for a position; line and column are clamped into the text.
    pub fn position_to_offset(&self, pos: Position) -> usize {
        let line = pos.line.min(self.len_lines() - 1);
        self.line_start(line) + pos.col.min(self.line_len(line))
    }

    /// Display column of char column `col` on `line`: tabs advance to the next
    /// multiple of `tab_size`, wide chars count 2, combining marks 0.
    pub fn visual_column(&self, line: usize, col: usize, tab_size: usize) -> usize {
        let start = self.line_start(line);
        let end = (start + col).min(self.line_end(line));
        let mut vis = 0;
        for c in self.rope.slice(start..end).chars() {
            vis += match c {
                '\t' => tab_size - vis % tab_size,
                c => c.width().unwrap_or(0),
            };
        }
        vis
    }

    // ---- graphemes ---------------------------------------------------------

    /// Window of text around `offset` used to find grapheme boundaries without
    /// scanning a whole (possibly huge) line. Returns (window start, text).
    fn grapheme_window(&self, offset: usize) -> (usize, String) {
        const MARGIN: usize = 256;
        let line = self.rope.char_to_line(offset.min(self.len_chars()));
        let line_start = self.line_start(line);
        let line_end = self.line_end_with_break(line);
        let start = line_start.max(offset.saturating_sub(MARGIN));
        let end = line_end.min(offset + MARGIN);
        (start, self.slice_to_string(start..end))
    }

    /// Start of the grapheme cluster that ends at or before `offset`.
    pub fn prev_grapheme_boundary(&self, offset: usize) -> usize {
        if offset == 0 {
            return 0;
        }
        let offset = offset.min(self.len_chars());
        let (base, text) = self.grapheme_window(offset - 1);
        let mut pos = base;
        let mut last = base;
        for g in text.graphemes(true) {
            let next = pos + g.chars().count();
            if next >= offset {
                return pos;
            }
            last = pos;
            pos = next;
        }
        last.min(offset - 1)
    }

    /// End of the grapheme cluster that starts at or after `offset`.
    pub fn next_grapheme_boundary(&self, offset: usize) -> usize {
        let len = self.len_chars();
        if offset >= len {
            return len;
        }
        let (base, text) = self.grapheme_window(offset);
        let mut pos = base;
        for g in text.graphemes(true) {
            let next = pos + g.chars().count();
            if next > offset {
                return next;
            }
            pos = next;
        }
        (offset + 1).min(len)
    }

    // ---- changing ----------------------------------------------------------

    /// Apply edits (old coordinates, any order, non-overlapping). Either all of
    /// them are applied or none.
    pub fn apply(&mut self, edits: Vec<Edit>) -> Result<Applied, EditError> {
        let edits = normalize(edits, self.len_chars())?;
        if edits.is_empty() {
            return Ok(Applied { edits, inverse: Vec::new() });
        }

        // Inverse edits are described in the new text's coordinates.
        let mut inverse = Vec::with_capacity(edits.len());
        let mut delta: isize = 0;
        for e in &edits {
            let new_start = (e.start as isize + delta) as usize;
            inverse.push(Edit {
                start: new_start,
                end: new_start + e.inserted_chars(),
                text: self.slice_to_string(e.start..e.end),
            });
            delta += e.inserted_chars() as isize - e.removed_chars() as isize;
        }

        // Back to front, so earlier offsets stay valid while we edit.
        for e in edits.iter().rev() {
            if e.end > e.start {
                self.rope.remove(e.start..e.end);
            }
            if !e.text.is_empty() {
                self.rope.insert(e.start, &e.text);
            }
        }
        self.version += 1;
        Ok(Applied { edits, inverse })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lines_and_positions() {
        let b = Buffer::new("ab\ncde\n\nf");
        assert_eq!(b.len_lines(), 4);
        assert_eq!((b.line_start(1), b.line_end(1)), (3, 6));
        assert_eq!(b.line_text(2), "");
        assert_eq!(b.offset_to_position(4), Position::new(1, 1));
        assert_eq!(b.position_to_offset(Position::new(1, 99)), 6);
        assert_eq!(b.position_to_offset(Position::new(99, 0)), b.line_start(3));
    }

    #[test]
    fn trailing_break_makes_empty_last_line() {
        let b = Buffer::new("a\n");
        assert_eq!(b.len_lines(), 2);
        assert_eq!(b.line_text(1), "");
        assert_eq!(b.line_end_with_break(0), 2);
    }

    #[test]
    fn crlf_and_cr_are_one_break_each() {
        let b = Buffer::new("a\r\nb\rc");
        assert_eq!(b.len_lines(), 3);
        assert_eq!(b.line_text(0), "a");
        assert_eq!(b.line_text(1), "b");
        assert_eq!(b.line_text(2), "c");
        assert_eq!(b.line_len(0), 1);
    }

    #[test]
    fn other_unicode_breaks_are_not_line_breaks() {
        let b = Buffer::new("a\u{000B}b\u{2028}c\u{0085}d");
        assert_eq!(b.len_lines(), 1);
    }

    #[test]
    fn eol_detection() {
        assert_eq!(Eol::detect("a\r\nb\r\nc\n"), Eol::CrLf);
        assert_eq!(Eol::detect("a\nb\r\nc\n"), Eol::Lf);
        assert_eq!(Eol::detect("a\rb\rc"), Eol::Cr);
        assert_eq!(Eol::detect("none"), Eol::Lf);
        assert_eq!(Buffer::new("x\r\ny\r\n").eol(), Eol::CrLf);
    }

    #[test]
    fn visual_column_handles_tabs_and_wide_chars() {
        let b = Buffer::new("\tab\n日本x");
        assert_eq!(b.visual_column(0, 1, 4), 4);
        assert_eq!(b.visual_column(0, 3, 4), 6);
        assert_eq!(b.visual_column(1, 2, 4), 4);
        assert_eq!(b.visual_column(1, 3, 4), 5);
        let b = Buffer::new("ab\tc");
        assert_eq!(b.visual_column(0, 3, 4), 4);
    }

    #[test]
    fn grapheme_navigation() {
        // e + combining acute, a family emoji (ZWJ sequence), plain x
        let text = "e\u{0301}\u{1F468}\u{200D}\u{1F469}\u{200D}\u{1F467}x";
        let b = Buffer::new(text);
        let total = b.len_chars();
        assert_eq!(b.next_grapheme_boundary(0), 2);
        assert_eq!(b.next_grapheme_boundary(2), total - 1);
        assert_eq!(b.next_grapheme_boundary(total - 1), total);
        assert_eq!(b.next_grapheme_boundary(total), total);
        assert_eq!(b.prev_grapheme_boundary(total), total - 1);
        assert_eq!(b.prev_grapheme_boundary(total - 1), 2);
        assert_eq!(b.prev_grapheme_boundary(2), 0);
        assert_eq!(b.prev_grapheme_boundary(0), 0);
    }

    #[test]
    fn crlf_is_one_grapheme() {
        let b = Buffer::new("a\r\nb");
        assert_eq!(b.next_grapheme_boundary(1), 3);
        assert_eq!(b.prev_grapheme_boundary(3), 1);
    }

    #[test]
    fn apply_and_inverse_round_trip() {
        let mut b = Buffer::new("hello world");
        let applied = b
            .apply(vec![Edit::replace(0, 5, "HEY"), Edit::insert(11, "!"), Edit::delete(5, 6)])
            .unwrap();
        assert_eq!(b.to_string_lossless(), "HEYworld!");
        assert_eq!(b.version(), 1);
        b.apply(applied.inverse).unwrap();
        assert_eq!(b.to_string_lossless(), "hello world");
    }

    #[test]
    fn apply_is_all_or_nothing() {
        let mut b = Buffer::new("abc");
        assert!(b.apply(vec![Edit::insert(0, "x"), Edit::delete(2, 9)]).is_err());
        assert_eq!(b.to_string_lossless(), "abc");
        assert_eq!(b.version(), 0);
    }

    #[test]
    fn multibyte_edits_use_char_offsets() {
        let mut b = Buffer::new("日本語");
        b.apply(vec![Edit::replace(1, 2, "x")]).unwrap();
        assert_eq!(b.to_string_lossless(), "日x語");
    }
}
