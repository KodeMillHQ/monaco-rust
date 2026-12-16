//! Right-to-left text on the character grid.
//!
//! A line that contains right-to-left characters is laid out with the
//! Unicode bidirectional algorithm: every character keeps its one cell, but
//! the cells are ordered visually. Arabic letters are drawn in their joined
//! (initial / medial / final) forms and brackets are mirrored inside
//! right-to-left runs. Lines without such characters never get here.

use unicode_bidi::{BidiInfo, Level};
use unicode_width::UnicodeWidthChar;

/// The visual layout of one line, per logical character.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LineBidi {
    /// Visual cell where each character starts.
    pub start: Vec<usize>,
    /// Cells each character covers (0 for combining marks).
    pub width: Vec<usize>,
    /// Embedding level; odd means the character runs right to left.
    pub level: Vec<u8>,
    /// What to draw for each character (joined forms, mirrored brackets).
    pub shown: Vec<char>,
    /// Cells the whole line covers.
    pub cells: usize,
}

impl LineBidi {
    fn rtl(&self, i: usize) -> bool {
        self.level[i] % 2 == 1
    }

    /// The cell edge (in cells from the line start) where a caret placed
    /// before character `col` sits; `col == len` is the end of the text.
    pub fn caret_cell(&self, col: usize) -> usize {
        let n = self.start.len();
        if n == 0 {
            return 0;
        }
        if col < n {
            let edge = if self.rtl(col) { self.start[col] + self.width[col] } else { self.start[col] };
            return edge;
        }
        let i = n - 1;
        if self.rtl(i) { self.start[i] } else { self.start[i] + self.width[i] }
    }

    /// The caret position (a char column, `0..=len`) nearest the visual
    /// position `x`, given in cells from the line start.
    pub fn col_at(&self, x: f32) -> usize {
        let n = self.start.len();
        let mut best = (f32::MAX, 0usize);
        // every caret position has a cell edge; pick the closest one
        for col in 0..=n {
            let d = (self.caret_cell(col) as f32 - x).abs();
            if d < best.0 {
                best = (d, col);
            }
        }
        best.1
    }

    /// Cell ranges `[from, to)` covered by the characters `a..b`, merged
    /// where they touch, left to right.
    pub fn ranges(&self, a: usize, b: usize) -> Vec<(usize, usize)> {
        let mut cells: Vec<(usize, usize)> = (a..b.min(self.start.len())).filter(|&i| self.width[i] > 0).map(|i| (self.start[i], self.start[i] + self.width[i])).collect();
        cells.sort_unstable();
        let mut out: Vec<(usize, usize)> = Vec::new();
        for (s, e) in cells {
            match out.last_mut() {
                Some(last) if s <= last.1 => last.1 = last.1.max(e),
                _ => out.push((s, e)),
            }
        }
        out
    }
}

/// Is `c` written right to left (Hebrew, Arabic, Syriac, Thaana, N'Ko…)?
pub fn is_rtl_char(c: char) -> bool {
    matches!(c as u32, 0x0590..=0x08FF | 0xFB1D..=0xFDFF | 0xFE70..=0xFEFF | 0x10800..=0x10FFF | 0x1E800..=0x1EFFF)
}

/// Lay out `text` (one line, no line break), or `None` when it has nothing
/// right to left in it.
pub fn analyze(text: &str, tab: usize) -> Option<LineBidi> {
    if !text.chars().any(is_rtl_char) {
        return None;
    }
    let info = BidiInfo::new(text, None);
    if !info.has_rtl() {
        return None;
    }
    let para = info.paragraphs.first()?;
    let levels: Vec<Level> = info.reordered_levels_per_char(para, para.range.clone());
    let chars: Vec<char> = text.chars().collect();
    if levels.len() != chars.len() {
        return None;
    }
    let level: Vec<u8> = levels.iter().map(|l| l.number()).collect();
    let order = visual_order(&level);

    // cells: walk the characters in visual order
    let mut start = vec![0usize; chars.len()];
    let mut width = vec![0usize; chars.len()];
    let mut cell = 0usize;
    for &i in &order {
        let w = if chars[i] == '\t' { tab - cell % tab } else { chars[i].width().unwrap_or(0) };
        width[i] = w;
        start[i] = cell;
        cell += w;
    }
    // marks (zero width) sit on the character before them, else the one after
    for i in 0..chars.len() {
        if width[i] == 0 {
            start[i] = (0..i).rev().find(|&j| width[j] > 0).or_else(|| (i + 1..chars.len()).find(|&j| width[j] > 0)).map_or(0, |j| start[j]);
        }
    }

    let joined = join_arabic(&chars);
    let shown = (0..chars.len()).map(|i| if level[i] % 2 == 1 { mirror(joined[i]) } else { joined[i] }).collect();
    Some(LineBidi { start, width, level, shown, cells: cell })
}

/// Rule L2: logical indices in display order.
pub fn visual_order(levels: &[u8]) -> Vec<usize> {
    let mut order: Vec<usize> = (0..levels.len()).collect();
    let Some(&max) = levels.iter().max() else { return order };
    let min_odd = levels.iter().copied().filter(|l| l % 2 == 1).min();
    let Some(min_odd) = min_odd else { return order };
    let mut lvl = max;
    while lvl >= min_odd {
        let mut i = 0;
        while i < order.len() {
            if levels[order[i]] >= lvl {
                let mut j = i;
                while j < order.len() && levels[order[j]] >= lvl {
                    j += 1;
                }
                order[i..j].reverse();
                i = j;
            } else {
                i += 1;
            }
        }
        if lvl == 0 {
            break;
        }
        lvl -= 1;
    }
    order
}

fn mirror(c: char) -> char {
    match c {
        '(' => ')',
        ')' => '(',
        '[' => ']',
        ']' => '[',
        '{' => '}',
        '}' => '{',
        '<' => '>',
        '>' => '<',
        '«' => '»',
        '»' => '«',
        _ => c,
    }
}

// ---- Arabic joining -------------------------------------------------------------------------

#[derive(Clone, Copy, PartialEq, Eq)]
enum Join {
    /// Joins on both sides.
    Dual,
    /// Joins only to the letter before it.
    Right,
    /// A mark: ignored when looking for neighbours.
    Transparent,
    None,
}

/// Presentation forms (Arabic Presentation Forms-B): isolated, final, and
/// for dual-joining letters also initial and medial.
fn forms(c: char) -> Option<(char, char, Option<(char, char)>)> {
    let c = c as u32;
    let f = |iso: u32, fin: u32| Some((char::from_u32(iso)?, char::from_u32(fin)?, None));
    let d = |iso: u32| Some((char::from_u32(iso)?, char::from_u32(iso + 1)?, Some((char::from_u32(iso + 2)?, char::from_u32(iso + 3)?))));
    match c {
        0x0622 => f(0xFE81, 0xFE82),
        0x0623 => f(0xFE83, 0xFE84),
        0x0624 => f(0xFE85, 0xFE86),
        0x0625 => f(0xFE87, 0xFE88),
        0x0626 => d(0xFE89),
        0x0627 => f(0xFE8D, 0xFE8E),
        0x0628 => d(0xFE8F),
        0x0629 => f(0xFE93, 0xFE94),
        0x062A => d(0xFE95),
        0x062B => d(0xFE99),
        0x062C => d(0xFE9D),
        0x062D => d(0xFEA1),
        0x062E => d(0xFEA5),
        0x062F => f(0xFEA9, 0xFEAA),
        0x0630 => f(0xFEAB, 0xFEAC),
        0x0631 => f(0xFEAD, 0xFEAE),
        0x0632 => f(0xFEAF, 0xFEB0),
        0x0633 => d(0xFEB1),
        0x0634 => d(0xFEB5),
        0x0635 => d(0xFEB9),
        0x0636 => d(0xFEBD),
        0x0637 => d(0xFEC1),
        0x0638 => d(0xFEC5),
        0x0639 => d(0xFEC9),
        0x063A => d(0xFECD),
        0x0641 => d(0xFED1),
        0x0642 => d(0xFED5),
        0x0643 => d(0xFED9),
        0x0644 => d(0xFEDD),
        0x0645 => d(0xFEE1),
        0x0646 => d(0xFEE5),
        0x0647 => d(0xFEE9),
        0x0648 => f(0xFEED, 0xFEEE),
        0x0649 => f(0xFEEF, 0xFEF0),
        0x064A => d(0xFEF1),
        _ => None,
    }
}

fn join_type(c: char) -> Join {
    match c as u32 {
        0x064B..=0x065F | 0x0670 | 0x06D6..=0x06DC | 0x06DF..=0x06E4 | 0x06E7 | 0x06E8 | 0x06EA..=0x06ED => Join::Transparent,
        0x0640 => Join::Dual, // tatweel
        _ => match forms(c) {
            Some((_, _, Some(_))) => Join::Dual,
            Some(_) => Join::Right,
            None => Join::None,
        },
    }
}

/// Choose the contextual form of every Arabic letter.
pub fn join_arabic(chars: &[char]) -> Vec<char> {
    let kinds: Vec<Join> = chars.iter().map(|&c| join_type(c)).collect();
    let prev_joins = |i: usize| -> bool {
        // the nearest non-transparent letter before `i` must connect forwards
        (0..i).rev().find(|&j| kinds[j] != Join::Transparent).is_some_and(|j| kinds[j] == Join::Dual)
    };
    let next_joins = |i: usize| -> bool {
        (i + 1..chars.len()).find(|&j| kinds[j] != Join::Transparent).is_some_and(|j| matches!(kinds[j], Join::Dual | Join::Right))
    };
    chars
        .iter()
        .enumerate()
        .map(|(i, &c)| {
            let Some((iso, fin, dual)) = forms(c) else { return c };
            let (p, n) = (prev_joins(i), next_joins(i));
            match (kinds[i], p, n) {
                (Join::Dual, true, true) => dual.map_or(c, |d| d.1),
                (Join::Dual, false, true) => dual.map_or(c, |d| d.0),
                (_, true, _) => fin,
                _ => iso,
            }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn left_to_right_text_is_not_analysed() {
        assert!(analyze("let x = 1;", 4).is_none());
        assert!(analyze("日本語 café", 4).is_none());
    }

    #[test]
    fn a_hebrew_word_is_displayed_reversed() {
        let b = analyze("שלום", 4).unwrap();
        // logical 0..4 end up in cells 3,2,1,0
        assert_eq!(b.start, [3, 2, 1, 0]);
        assert_eq!(b.cells, 4);
        assert!(b.level.iter().all(|&l| l == 1));
    }

    #[test]
    fn a_left_to_right_paragraph_keeps_latin_in_place_and_reverses_only_the_rtl_run() {
        let b = analyze("ab שלום cd", 4).unwrap();
        // a b ␠ [ש ל ו ם] ␠ c d : the hebrew run (logical 3..7) sits reversed in cells 3..7
        assert_eq!(&b.start[0..3], [0, 1, 2]);
        assert_eq!(&b.start[3..7], [6, 5, 4, 3]);
        assert_eq!(&b.start[7..], [7, 8, 9]);
    }

    #[test]
    fn a_right_to_left_paragraph_puts_the_latin_run_after_the_arabic_visually_on_the_left() {
        let b = analyze("שלום abc", 4).unwrap();
        // base direction is RTL: the latin word comes first in the display order from the left
        assert_eq!(&b.start[5..8], [0, 1, 2], "latin stays readable left to right");
        assert_eq!(b.start[0], 7, "first logical letter is rightmost");
    }

    #[test]
    fn brackets_mirror_inside_rtl_runs() {
        let b = analyze("(שלום)", 4).unwrap();
        // base direction RTL (first strong char is hebrew): both brackets are at an odd level
        assert_eq!(b.shown[0], ')');
        assert_eq!(b.shown[5], '(');
        let b = analyze("a (b) שלום", 4).unwrap();
        assert_eq!(b.shown[2], '(', "brackets in the left-to-right part stay");
    }

    #[test]
    fn caret_edges_follow_the_direction_of_each_character() {
        let b = analyze("ab שלום", 4).unwrap();
        // before 'a' (ltr, cell 0): left edge of cell 0
        assert_eq!(b.caret_cell(0), 0);
        // before the first hebrew letter (rtl char in cell 6): its right edge = 7
        assert_eq!(b.caret_cell(3), 7);
        // end of text after the last hebrew letter (cell 3): its left edge = 3
        assert_eq!(b.caret_cell(7), 3);
        // round trip: clicking at those edges gives the same positions
        for col in [0, 1, 3, 7] {
            assert_eq!(b.col_at(b.caret_cell(col) as f32), col);
        }
    }

    #[test]
    fn selection_ranges_are_visual_cell_runs() {
        let b = analyze("ab שלום", 4).unwrap();
        // selecting the hebrew word (logical 3..7) covers cells 3..7 as one block
        assert_eq!(b.ranges(3, 7), [(3, 7)]);
        // from 'b' through the space to the first hebrew letter: two separate blocks
        assert_eq!(b.ranges(1, 4), [(1, 3), (6, 7)]);
    }

    #[test]
    fn arabic_letters_take_their_joined_forms() {
        let s: Vec<char> = "مرحبا".chars().collect();
        let j = join_arabic(&s);
        // م initial, ر final(joins previous only; right-joining), ح initial, ب medial?, ا final
        assert_eq!(j[0], '\u{FEE3}', "meem initial");
        assert_eq!(j[1], '\u{FEAE}', "reh final");
        assert_eq!(j[2], '\u{FEA3}', "hah initial");
        assert_eq!(j[3], '\u{FE92}', "beh medial");
        assert_eq!(j[4], '\u{FE8E}', "alef final");
        // a lone letter is isolated; a non-joining neighbour stops the join
        assert_eq!(join_arabic(&['ب']), ['\u{FE8F}']);
        assert_eq!(join_arabic(&['ب', ' ', 'ب']), ['\u{FE8F}', ' ', '\u{FE8F}']);
        // marks do not break a join
        assert_eq!(join_arabic(&['ب', '\u{064E}', 'ب']), ['\u{FE91}', '\u{064E}', '\u{FE90}']);
    }

    #[test]
    fn marks_share_the_cell_of_their_base() {
        let b = analyze("بَب", 4).unwrap();
        assert_eq!(b.width, [1, 0, 1]);
        assert_eq!(b.start[1], b.start[0]);
    }

    #[test]
    fn visual_order_handles_nested_levels() {
        // en: 0 0 1 1 2 2 1 0 → the classic example
        assert_eq!(visual_order(&[0, 0, 1, 1, 2, 2, 1, 0]), [0, 1, 6, 4, 5, 3, 2, 7]);
        assert_eq!(visual_order(&[0, 0, 0]), [0, 1, 2]);
    }
}
