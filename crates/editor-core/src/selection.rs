//! Selections and the set of them that makes up multi-cursor editing.

use crate::edit::{Assoc, Edit, map_offset};

/// One selection. `anchor` is where it started, `head` is the moving end that
/// the caret is drawn at. A caret is a selection with `anchor == head`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Selection {
    pub anchor: usize,
    pub head: usize,
    /// Column (in display cells) the caret wants to return to when moving
    /// vertically through shorter lines. `None` until a vertical move sets it.
    pub goal_col: Option<usize>,
}

impl Selection {
    pub const fn new(anchor: usize, head: usize) -> Self {
        Self { anchor, head, goal_col: None }
    }

    pub const fn caret(at: usize) -> Self {
        Self::new(at, at)
    }

    pub fn start(&self) -> usize {
        self.anchor.min(self.head)
    }

    pub fn end(&self) -> usize {
        self.anchor.max(self.head)
    }

    pub fn is_empty(&self) -> bool {
        self.anchor == self.head
    }

    pub fn len(&self) -> usize {
        self.end() - self.start()
    }

    pub fn is_reversed(&self) -> bool {
        self.head < self.anchor
    }

    pub fn contains(&self, offset: usize) -> bool {
        self.start() <= offset && offset <= self.end()
    }

    pub fn with_head(self, head: usize) -> Self {
        Self { head, ..self }
    }

    pub fn collapsed(self) -> Self {
        Self::caret(self.head)
    }
}

/// One or more selections, kept sorted, non-overlapping, and with a primary.
///
/// Never empty: there is always at least one caret.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SelectionSet {
    sels: Vec<Selection>,
    primary: usize,
}

impl Default for SelectionSet {
    fn default() -> Self {
        Self::single(Selection::caret(0))
    }
}

impl SelectionSet {
    pub fn single(sel: Selection) -> Self {
        Self { sels: vec![sel], primary: 0 }
    }

    /// Build from any list of selections; sorts and merges them. An empty list
    /// gives a caret at 0. `primary` indexes into `sels` as given.
    pub fn new(sels: Vec<Selection>, primary: usize) -> Self {
        if sels.is_empty() {
            return Self::default();
        }
        let primary = primary.min(sels.len() - 1);
        let mut tagged: Vec<(Selection, bool)> =
            sels.into_iter().enumerate().map(|(i, s)| (s, i == primary)).collect();
        tagged.sort_by_key(|(s, _)| (s.start(), s.end()));

        let mut out: Vec<Selection> = Vec::with_capacity(tagged.len());
        let mut primary_idx = 0;
        for (s, is_primary) in tagged {
            match out.last_mut() {
                Some(last) if overlaps(last, &s) => {
                    *last = merge(last, &s);
                }
                _ => out.push(s),
            }
            if is_primary {
                primary_idx = out.len() - 1;
            }
        }
        Self { sels: out, primary: primary_idx }
    }

    pub fn as_slice(&self) -> &[Selection] {
        &self.sels
    }

    pub fn len(&self) -> usize {
        self.sels.len()
    }

    /// Always false; a set holds at least one selection.
    pub fn is_empty(&self) -> bool {
        false
    }

    pub fn primary_index(&self) -> usize {
        self.primary
    }

    pub fn primary(&self) -> &Selection {
        &self.sels[self.primary]
    }

    pub fn iter(&self) -> impl Iterator<Item = &Selection> {
        self.sels.iter()
    }

    pub fn is_multi(&self) -> bool {
        self.sels.len() > 1
    }

    /// Keep only the primary selection (Escape with several carets).
    pub fn only_primary(&self) -> Self {
        Self::single(*self.primary())
    }

    /// Add a selection; it becomes the primary one (like Ctrl+Alt+Down).
    pub fn with_added(&self, sel: Selection) -> Self {
        let mut v = self.sels.clone();
        v.push(sel);
        let last = v.len() - 1;
        Self::new(v, last)
    }

    /// Apply `f` to every selection, keeping which one is primary.
    pub fn map(&self, mut f: impl FnMut(&Selection) -> Selection) -> Self {
        Self::new(self.sels.iter().map(&mut f).collect(), self.primary)
    }

    /// Move selections along with text changes. `edits` are sorted and in the
    /// coordinates of the text before the change.
    pub fn mapped_through(&self, edits: &[Edit]) -> Self {
        self.map(|s| {
            if s.is_empty() {
                let p = map_offset(edits, s.head, Assoc::After);
                Selection { anchor: p, head: p, goal_col: None }
            } else {
                // A selection keeps its content: text typed right at either
                // edge stays outside of it.
                let (lo, hi) = (map_offset(edits, s.start(), Assoc::After), map_offset(edits, s.end(), Assoc::Before));
                let lo = lo.min(hi);
                if s.is_reversed() {
                    Selection { anchor: hi, head: lo, goal_col: None }
                } else {
                    Selection { anchor: lo, head: hi, goal_col: None }
                }
            }
        })
    }

    /// Like `mapped_through`, but for edits made *to* the selected lines (indent,
    /// comment): text inserted at the start of a range ends up inside it, text
    /// inserted at its end stays outside, and carets move after inserted text.
    pub fn mapped_through_keep_edges(&self, edits: &[Edit]) -> Self {
        self.map(|s| {
            let (lo, hi) = if s.is_empty() {
                let p = map_offset(edits, s.head, Assoc::After);
                (p, p)
            } else {
                (map_offset(edits, s.start(), Assoc::Before), map_offset(edits, s.end(), Assoc::Before))
            };
            if s.is_reversed() { Selection::new(hi, lo) } else { Selection::new(lo, hi) }
        })
    }

    /// Clamp every selection into `0..=len`.
    pub fn clamped(&self, len: usize) -> Self {
        self.map(|s| Selection { anchor: s.anchor.min(len), head: s.head.min(len), goal_col: s.goal_col })
    }
}

/// Selections merge when they share text, or when a caret sits on an edge of
/// another selection or on another caret.
fn overlaps(a: &Selection, b: &Selection) -> bool {
    b.start() < a.end() || (b.start() == a.end() && (a.is_empty() || b.is_empty()))
}

fn merge(a: &Selection, b: &Selection) -> Selection {
    let (start, end) = (a.start().min(b.start()), a.end().max(b.end()));
    // Keep the direction of the selection that has content.
    let reversed = if !a.is_empty() { a.is_reversed() } else { b.is_reversed() };
    if reversed { Selection::new(end, start) } else { Selection::new(start, end) }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn set(v: &[(usize, usize)], primary: usize) -> SelectionSet {
        SelectionSet::new(v.iter().map(|&(a, h)| Selection::new(a, h)).collect(), primary)
    }

    #[test]
    fn sorts_and_keeps_primary() {
        let s = set(&[(10, 10), (2, 2), (5, 5)], 0);
        let heads: Vec<_> = s.iter().map(|x| x.head).collect();
        assert_eq!(heads, vec![2, 5, 10]);
        assert_eq!(s.primary().head, 10);
    }

    #[test]
    fn merges_overlapping_and_duplicate_carets() {
        let s = set(&[(0, 5), (3, 8), (20, 20), (20, 20)], 1);
        assert_eq!(s.as_slice(), &[Selection::new(0, 8), Selection::caret(20)]);
        assert_eq!(s.primary_index(), 0);
    }

    #[test]
    fn caret_on_edge_of_selection_merges_but_touching_ranges_do_not() {
        assert_eq!(set(&[(0, 4), (4, 4)], 0).len(), 1);
        assert_eq!(set(&[(0, 4), (4, 8)], 0).len(), 2);
    }

    #[test]
    fn merge_keeps_direction_of_non_empty() {
        let s = set(&[(8, 3), (5, 5)], 0);
        assert_eq!(s.as_slice(), &[Selection::new(8, 3)]);
    }

    #[test]
    fn empty_input_gives_a_caret() {
        assert_eq!(SelectionSet::new(vec![], 0), SelectionSet::default());
    }

    #[test]
    fn mapping_moves_carets_after_inserts() {
        let s = set(&[(2, 2), (6, 6)], 0);
        let m = s.mapped_through(&[Edit::insert(2, "ab"), Edit::insert(6, "ab")]);
        assert_eq!(m.as_slice(), &[Selection::caret(4), Selection::caret(10)]);
    }

    #[test]
    fn mapping_keeps_text_typed_at_edges_outside_a_selection() {
        let s = set(&[(3, 6)], 0);
        let m = s.mapped_through(&[Edit::insert(3, "xx"), Edit::insert(6, "yy")]);
        assert_eq!(m.as_slice(), &[Selection::new(5, 8)]);
    }

    #[test]
    fn mapping_preserves_reversed_direction() {
        let s = set(&[(6, 3)], 0);
        let m = s.mapped_through(&[Edit::insert(0, "ab")]);
        assert_eq!(m.as_slice(), &[Selection::new(8, 5)]);
    }

    #[test]
    fn with_added_makes_new_selection_primary() {
        let s = set(&[(1, 1)], 0).with_added(Selection::caret(9));
        assert_eq!(s.primary().head, 9);
        assert_eq!(s.len(), 2);
        assert_eq!(s.only_primary().len(), 1);
    }
}
