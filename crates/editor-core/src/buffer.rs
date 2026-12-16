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

/// A row and a byte column, the coordinates tree-sitter uses.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Point {
    pub row: usize,
    pub col: usize,
}

/// One edit in byte terms, ready to hand to an incremental parser.
///
/// A list of these is in *application order*: each entry is valid for the text
/// as it is after the entries before it, so they can be fed to a parser one
/// after another.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ByteEdit {
    pub start_byte: usize,
    pub old_end_byte: usize,
    pub new_end_byte: usize,
    pub start_point: Point,
    pub old_end_point: Point,
    pub new_end_point: Point,
}

/// Result of applying a set of edits.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Applied {
    /// The normalized edits that were applied (old coordinates).
    pub edits: Vec<Edit>,
    /// Edits that undo this change (coordinates of the new text).
    pub inverse: Vec<Edit>,
    /// The same change in byte terms, in application order.
    pub byte_edits: Vec<ByteEdit>,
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

    /// Chars from `offset` to the end of the text.
    pub fn chars_forward(&self, offset: usize) -> impl Iterator<Item = char> + '_ {
        self.rope.chars_at(offset.min(self.len_chars()))
    }

    /// Chars before `offset`, nearest first, back to the start of the text.
    pub fn chars_backward(&self, offset: usize) -> impl Iterator<Item = char> + '_ {
        let mut it = self.rope.chars_at(offset.min(self.len_chars()));
        it.reverse();
        it
    }

    /// Char column on `line` whose display column is closest to `visual`.
    pub fn col_for_visual(&self, line: usize, visual: usize, tab_size: usize) -> usize {
        let start = self.line_start(line);
        let end = self.line_end(line);
        let mut vis = 0;
        for (col, c) in self.rope.slice(start..end).chars().enumerate() {
            let w = match c {
                '\t' => tab_size - vis % tab_size,
                c => c.width().unwrap_or(0),
            };
            if vis + w > visual {
                return if (visual - vis) * 2 >= w && w > 0 { col + 1 } else { col };
            }
            vis += w;
        }
        end - start
    }

    // ---- bytes (for parsers) ----------------------------------------------

    pub fn len_bytes(&self) -> usize {
        self.rope.len_bytes()
    }

    pub fn char_to_byte(&self, offset: usize) -> usize {
        self.rope.char_to_byte(offset.min(self.len_chars()))
    }

    pub fn byte_to_char(&self, byte: usize) -> usize {
        self.rope.byte_to_char(byte.min(self.len_bytes()))
    }

    /// Row and byte column of a byte offset.
    pub fn byte_to_point(&self, byte: usize) -> Point {
        let byte = byte.min(self.len_bytes());
        let row = self.rope.byte_to_line(byte);
        Point { row, col: byte - self.rope.line_to_byte(row) }
    }

    /// The chunk of text containing `byte`, and the byte offset it starts at.
    /// Past the end it returns an empty chunk. Meant for parser read callbacks.
    pub fn chunk_at_byte(&self, byte: usize) -> (&str, usize) {
        if byte >= self.len_bytes() {
            return ("", self.len_bytes());
        }
        let (chunk, start, _, _) = self.rope.chunk_at_byte(byte);
        (chunk, start)
    }

    fn byte_edit_for(&self, e: &Edit) -> ByteEdit {
        let start_byte = self.char_to_byte(e.start);
        let old_end_byte = self.char_to_byte(e.end);
        let start_point = self.byte_to_point(start_byte);
        let old_end_point = self.byte_to_point(old_end_byte);
        let new_end_byte = start_byte + e.text.len();
        let breaks = count_breaks(&e.text);
        let new_end_point = if breaks == 0 {
            Point { row: start_point.row, col: start_point.col + e.text.len() }
        } else {
            let tail = e.text.rsplit(['\n', '\r']).next().unwrap_or("");
            Point { row: start_point.row + breaks, col: tail.len() }
        };
        ByteEdit { start_byte, old_end_byte, new_end_byte, start_point, old_end_point, new_end_point }
    }

    // ---- changing ----------------------------------------------------------

    /// Apply edits (old coordinates, any order, non-overlapping). Either all of
    /// them are applied or none.
    pub fn apply(&mut self, edits: Vec<Edit>) -> Result<Applied, EditError> {
        let edits = normalize(edits, self.len_chars())?;
        if edits.is_empty() {
            return Ok(Applied { edits, inverse: Vec::new(), byte_edits: Vec::new() });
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
        let mut byte_edits = Vec::with_capacity(edits.len());
        for e in edits.iter().rev() {
            byte_edits.push(self.byte_edit_for(e));
            if e.end > e.start {
                self.rope.remove(e.start..e.end);
            }
            if !e.text.is_empty() {
                self.rope.insert(e.start, &e.text);
            }
        }
        self.version += 1;
        Ok(Applied { edits, inverse, byte_edits })
    }
}

/// Number of line breaks in `text` (CRLF counts once).
fn count_breaks(text: &str) -> usize {
    let mut n = 0;
    let mut prev = '\0';
    for c in text.chars() {
        if c == '\n' && prev != '\r' || c == '\r' {
            n += 1;
        }
        prev = c;
    }
    n
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn byte_edits_are_in_application_order_and_sequentially_valid() {
        let mut b = Buffer::new("aé\nxyz");
        let ap = b.apply(vec![Edit::replace(1, 2, "12\n3"), Edit::insert(5, "Q")]).unwrap();
        // Applied back to front: the insert at char 5 (byte 6) first.
        assert_eq!(ap.byte_edits[0].start_byte, 5 + 1);
        assert_eq!(ap.byte_edits[0].start_point, Point { row: 1, col: 2 });
        // Then the replace of "é" (2 bytes) by "12\n3".
        let e = ap.byte_edits[1];
        assert_eq!((e.start_byte, e.old_end_byte, e.new_end_byte), (1, 3, 5));
        assert_eq!(e.new_end_point, Point { row: 1, col: 1 });
        assert_eq!(b.to_string_lossless(), "a12\n3\nxyQz");
    }

    #[test]
    fn visual_to_col_round_trips_and_rounds_inside_tabs() {
        let b = Buffer::new("\tab\n日本x");
        assert_eq!(b.col_for_visual(0, 0, 4), 0);
        assert_eq!(b.col_for_visual(0, 1, 4), 0);
        assert_eq!(b.col_for_visual(0, 2, 4), 1);
        assert_eq!(b.col_for_visual(0, 5, 4), 2);
        assert_eq!(b.col_for_visual(0, 99, 4), 3);
        assert_eq!(b.col_for_visual(1, 2, 4), 1);
        assert_eq!(b.col_for_visual(1, 1, 4), 1);
    }

    #[test]
    fn char_iterators_walk_both_ways() {
        let b = Buffer::new("héllo");
        assert_eq!(b.chars_forward(1).collect::<String>(), "éllo");
        assert_eq!(b.chars_backward(3).collect::<String>(), "léh");
        assert_eq!(b.chars_backward(0).count(), 0);
    }

    #[test]
    fn chunks_cover_the_text() {
        let b = Buffer::new(&"héllo\n".repeat(2000));
        let mut at = 0;
        let mut out = String::new();
        while at < b.len_bytes() {
            let (chunk, start) = b.chunk_at_byte(at);
            out.push_str(&chunk[at - start..]);
            at = start + chunk.len();
        }
        assert_eq!(out, b.to_string_lossless());
        assert_eq!(b.chunk_at_byte(b.len_bytes()).0, "");
        assert_eq!(b.byte_to_char(b.char_to_byte(7)), 7);
    }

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
