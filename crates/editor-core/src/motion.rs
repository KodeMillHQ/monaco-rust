//! Caret movement and word/bracket helpers. Pure functions over a `Buffer`.

use crate::buffer::Buffer;
use crate::selection::Selection;

/// Where a caret can move.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Motion {
    Left,
    Right,
    /// Up by this many lines (1 for the arrow key, a page for PageUp).
    Up(usize),
    Down(usize),
    WordLeft,
    WordRight,
    /// First non-blank char; pressed again, column 0.
    LineStartSmart,
    LineEnd,
    DocStart,
    DocEnd,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum CharClass {
    Space,
    Word,
    Other,
}

fn class_of(c: char) -> CharClass {
    if c == ' ' || c == '\t' {
        CharClass::Space
    } else if c.is_alphanumeric() || c == '_' {
        CharClass::Word
    } else {
        CharClass::Other
    }
}

pub fn is_word_char(c: char) -> bool {
    class_of(c) == CharClass::Word
}

/// Start of the previous word: skips blanks, then one run of the same class.
/// At the start of a line it goes to the end of the previous line.
pub fn word_left(buf: &Buffer, offset: usize) -> usize {
    let line_start = buf.line_start(buf.offset_to_position(offset).line);
    if offset == line_start {
        return offset.saturating_sub(if offset > 0 { prev_break_len(buf, offset) } else { 0 });
    }
    let mut pos = offset;
    let mut run: Option<CharClass> = None;
    for c in buf.chars_backward(offset) {
        let k = class_of(c);
        match run {
            None if k == CharClass::Space => {}
            None => run = Some(k),
            Some(r) if r == k => {}
            Some(_) => break,
        }
        if pos == line_start {
            break;
        }
        pos -= 1;
    }
    pos
}

/// End of the next word. At the end of a line it goes to the next line start.
pub fn word_right(buf: &Buffer, offset: usize) -> usize {
    let line = buf.offset_to_position(offset).line;
    let line_end = buf.line_end(line);
    if offset >= line_end {
        return buf.line_end_with_break(line).max(offset).min(buf.len_chars());
    }
    let mut pos = offset;
    let mut run: Option<CharClass> = None;
    for c in buf.chars_forward(offset) {
        if pos >= line_end {
            break;
        }
        let k = class_of(c);
        match run {
            None if k == CharClass::Space => {}
            None => run = Some(k),
            Some(r) if r == k => {}
            Some(_) => break,
        }
        pos += 1;
    }
    pos
}

fn prev_break_len(buf: &Buffer, offset: usize) -> usize {
    let mut it = buf.chars_backward(offset);
    match it.next() {
        Some('\n') if it.next() == Some('\r') => 2,
        _ => 1,
    }
}

/// The word (run of word chars) touching `offset`, if any.
pub fn word_at(buf: &Buffer, offset: usize) -> Option<(usize, usize)> {
    let after = buf.char_at(offset).is_some_and(is_word_char);
    let before = offset > 0 && buf.char_at(offset - 1).is_some_and(is_word_char);
    if !after && !before {
        return None;
    }
    let start = offset - buf.chars_backward(offset).take_while(|&c| is_word_char(c)).count();
    let end = offset + buf.chars_forward(offset).take_while(|&c| is_word_char(c)).count();
    Some((start, end))
}

/// Offset of the first non-blank char on `line` (or the line end if blank).
pub fn first_non_blank(buf: &Buffer, line: usize) -> usize {
    let start = buf.line_start(line);
    let n = buf.chars_forward(start).take(buf.line_len(line)).take_while(|&c| c == ' ' || c == '\t').count();
    start + n
}

/// Leading blanks of `line`.
pub fn indent_of(buf: &Buffer, line: usize) -> String {
    let start = buf.line_start(line);
    buf.slice_to_string(start..first_non_blank(buf, line))
}

/// Move one selection. With `extend` the anchor stays; otherwise it collapses
/// to a caret (and a plain Left/Right on a range collapses to its edge).
pub fn move_selection(buf: &Buffer, sel: &Selection, motion: Motion, extend: bool, tab_size: usize) -> Selection {
    let head = sel.head.min(buf.len_chars());
    let finish = |new_head: usize, goal: Option<usize>| -> Selection {
        let mut s = if extend { sel.with_head(new_head) } else { Selection::caret(new_head) };
        s.goal_col = goal;
        s
    };
    match motion {
        Motion::Left => {
            if !extend && !sel.is_empty() {
                return Selection::caret(sel.start());
            }
            finish(buf.prev_grapheme_boundary(head), None)
        }
        Motion::Right => {
            if !extend && !sel.is_empty() {
                return Selection::caret(sel.end());
            }
            finish(buf.next_grapheme_boundary(head), None)
        }
        Motion::Up(n) | Motion::Down(n) => {
            let pos = buf.offset_to_position(head);
            let goal = sel.goal_col.unwrap_or_else(|| buf.visual_column(pos.line, pos.col, tab_size));
            let up = matches!(motion, Motion::Up(_));
            let last = buf.len_lines() - 1;
            let new_head = if up && pos.line == 0 {
                0
            } else if !up && pos.line >= last {
                buf.line_end(last)
            } else {
                let line = if up { pos.line.saturating_sub(n) } else { (pos.line + n).min(last) };
                buf.line_start(line) + buf.col_for_visual(line, goal, tab_size)
            };
            finish(new_head, Some(goal))
        }
        Motion::WordLeft => finish(word_left(buf, head), None),
        Motion::WordRight => finish(word_right(buf, head), None),
        Motion::LineStartSmart => {
            let line = buf.offset_to_position(head).line;
            let first = first_non_blank(buf, line);
            finish(if head == first { buf.line_start(line) } else { first }, None)
        }
        Motion::LineEnd => finish(buf.line_end(buf.offset_to_position(head).line), None),
        Motion::DocStart => finish(0, None),
        Motion::DocEnd => finish(buf.len_chars(), None),
    }
}

/// Matching bracket for a bracket next to `offset` (the char after, or else
/// the char before). Returns `(bracket_offset, partner_offset)`. A plain
/// depth-counting scan, bounded by `max_scan` chars. It does not know about
/// strings and comments; the syntax crate offers a tree-aware version.
pub fn find_matching_bracket(
    buf: &Buffer,
    offset: usize,
    pairs: &[(char, char)],
    max_scan: usize,
) -> Option<(usize, usize)> {
    let candidates = [Some(offset), offset.checked_sub(1)];
    for at in candidates.into_iter().flatten() {
        let Some(c) = buf.char_at(at) else { continue };
        if let Some(&(open, close)) = pairs.iter().find(|(o, _)| *o == c) {
            let mut depth = 0usize;
            for (i, ch) in buf.chars_forward(at).take(max_scan).enumerate() {
                if ch == open {
                    depth += 1;
                } else if ch == close {
                    depth -= 1;
                    if depth == 0 {
                        return Some((at, at + i));
                    }
                }
            }
        } else if let Some(&(open, close)) = pairs.iter().find(|(_, cl)| *cl == c) {
            let mut depth = 0usize;
            for (i, ch) in buf.chars_backward(at + 1).take(max_scan).enumerate() {
                if ch == close {
                    depth += 1;
                } else if ch == open {
                    depth -= 1;
                    if depth == 0 {
                        return Some((at, at - i));
                    }
                }
            }
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mv(text: &str, at: usize, m: Motion, extend: bool) -> Selection {
        move_selection(&Buffer::new(text), &Selection::caret(at), m, extend, 4)
    }

    #[test]
    fn left_right_step_over_graphemes_and_collapse_ranges() {
        let b = Buffer::new("e\u{301}x");
        assert_eq!(move_selection(&b, &Selection::caret(0), Motion::Right, false, 4).head, 2);
        assert_eq!(move_selection(&b, &Selection::caret(2), Motion::Left, false, 4).head, 0);
        let r = Selection::new(1, 3);
        assert_eq!(move_selection(&b, &r, Motion::Left, false, 4), Selection::caret(1));
        assert_eq!(move_selection(&b, &r, Motion::Right, false, 4), Selection::caret(3));
        assert_eq!(move_selection(&b, &r, Motion::Right, true, 4).head, 3);
    }

    #[test]
    fn extend_keeps_anchor() {
        let s = mv("hello", 2, Motion::Right, true);
        assert_eq!((s.anchor, s.head), (2, 3));
    }

    #[test]
    fn vertical_motion_keeps_goal_column_through_short_lines() {
        let b = Buffer::new("abcdef\nab\nabcdef");
        let s = move_selection(&b, &Selection::caret(5), Motion::Down(1), false, 4);
        assert_eq!(s.head, 9);
        let s = move_selection(&b, &s, Motion::Down(1), false, 4);
        assert_eq!(buf_pos(&b, s.head), (2, 5));
        let s = move_selection(&b, &s, Motion::Up(2), false, 4);
        assert_eq!(buf_pos(&b, s.head), (0, 5));
    }

    fn buf_pos(b: &Buffer, off: usize) -> (usize, usize) {
        let p = b.offset_to_position(off);
        (p.line, p.col)
    }

    #[test]
    fn vertical_motion_at_document_edges() {
        let b = Buffer::new("ab\ncd");
        assert_eq!(move_selection(&b, &Selection::caret(1), Motion::Up(1), false, 4).head, 0);
        assert_eq!(move_selection(&b, &Selection::caret(3), Motion::Down(1), false, 4).head, 5);
    }

    #[test]
    fn vertical_motion_uses_display_columns_for_tabs() {
        let b = Buffer::new("\tx\nabcdefgh");
        // caret after the tab = display column 4 => column 4 on the next line
        let s = move_selection(&b, &Selection::caret(1), Motion::Down(1), false, 4);
        assert_eq!(buf_pos(&b, s.head), (1, 4));
    }

    #[test]
    fn word_motion_groups_by_class() {
        let t = "foo.bar  baz_1 + x";
        assert_eq!(word_right(&Buffer::new(t), 0), 3);
        assert_eq!(word_right(&Buffer::new(t), 3), 4);
        assert_eq!(word_right(&Buffer::new(t), 4), 7);
        assert_eq!(word_right(&Buffer::new(t), 7), 14);
        assert_eq!(word_left(&Buffer::new(t), 14), 9);
        assert_eq!(word_left(&Buffer::new(t), 9), 4);
        assert_eq!(word_left(&Buffer::new(t), 4), 3);
        assert_eq!(word_left(&Buffer::new(t), 3), 0);
    }

    #[test]
    fn word_motion_crosses_lines() {
        let b = Buffer::new("ab\ncd");
        assert_eq!(word_right(&b, 2), 3);
        assert_eq!(word_left(&b, 3), 2);
        let b = Buffer::new("ab\r\ncd");
        assert_eq!(word_left(&b, 4), 2);
        assert_eq!(word_right(&b, 2), 4);
    }

    #[test]
    fn smart_home_toggles() {
        let b = Buffer::new("    foo");
        let m = |at| move_selection(&b, &Selection::caret(at), Motion::LineStartSmart, false, 4).head;
        assert_eq!(m(7), 4);
        assert_eq!(m(4), 0);
        assert_eq!(m(0), 4);
        assert_eq!(move_selection(&Buffer::new("x"), &Selection::caret(1), Motion::LineStartSmart, false, 4).head, 0);
    }

    #[test]
    fn word_at_finds_touching_word() {
        let b = Buffer::new("foo bar");
        assert_eq!(word_at(&b, 1), Some((0, 3)));
        assert_eq!(word_at(&b, 3), Some((0, 3)));
        assert_eq!(word_at(&b, 4), Some((4, 7)));
        assert_eq!(word_at(&Buffer::new("a  b"), 2), None);
    }

    #[test]
    fn bracket_matching_both_directions_and_nesting() {
        let pairs = [('(', ')'), ('{', '}')];
        let b = Buffer::new("f(a(b)c){}");
        assert_eq!(find_matching_bracket(&b, 1, &pairs, 1000), Some((1, 7)));
        assert_eq!(find_matching_bracket(&b, 7, &pairs, 1000), Some((7, 1)));
        assert_eq!(find_matching_bracket(&b, 8, &pairs, 1000), Some((8, 9)));
        assert_eq!(find_matching_bracket(&b, 3, &pairs, 1000), Some((3, 5)));
        assert_eq!(find_matching_bracket(&b, 0, &pairs, 1000), None);
        assert_eq!(find_matching_bracket(&Buffer::new("(("), 0, &pairs, 1000), None);
        assert_eq!(find_matching_bracket(&b, 1, &pairs, 3), None);
    }
}
