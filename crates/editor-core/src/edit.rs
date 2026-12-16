//! Text edits and the arithmetic for moving offsets across them.
//!
//! All offsets are *char* offsets (Unicode scalar values) into the buffer.
//! A set of edits is always expressed in the coordinates of the text *before*
//! any of them is applied.

use std::fmt;

/// Replace the chars in `start..end` with `text`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Edit {
    pub start: usize,
    pub end: usize,
    pub text: String,
}

impl Edit {
    pub fn replace(start: usize, end: usize, text: impl Into<String>) -> Self {
        Self { start, end, text: text.into() }
    }

    pub fn insert(at: usize, text: impl Into<String>) -> Self {
        Self::replace(at, at, text)
    }

    pub fn delete(start: usize, end: usize) -> Self {
        Self::replace(start, end, "")
    }

    /// Number of chars this edit inserts.
    pub fn inserted_chars(&self) -> usize {
        self.text.chars().count()
    }

    /// Number of chars this edit removes.
    pub fn removed_chars(&self) -> usize {
        self.end - self.start
    }

    pub fn is_noop(&self) -> bool {
        self.start == self.end && self.text.is_empty()
    }
}

/// Why a set of edits was refused.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum EditError {
    /// `start > end`, or an end past the end of the text.
    OutOfRange { start: usize, end: usize, len: usize },
    /// Two edits cover overlapping ranges.
    Overlap { first_end: usize, second_start: usize },
}

impl fmt::Display for EditError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            EditError::OutOfRange { start, end, len } => {
                write!(f, "edit {start}..{end} is outside the text (len {len})")
            }
            EditError::Overlap { first_end, second_start } => {
                write!(f, "edits overlap: one ends at {first_end}, the next starts at {second_start}")
            }
        }
    }
}

impl std::error::Error for EditError {}

/// Sort edits by position (stable, so two inserts at the same point keep their
/// given order) and check they do not overlap and fit in a text of `len` chars.
pub fn normalize(mut edits: Vec<Edit>, len: usize) -> Result<Vec<Edit>, EditError> {
    edits.retain(|e| !e.is_noop());
    for e in &edits {
        if e.start > e.end || e.end > len {
            return Err(EditError::OutOfRange { start: e.start, end: e.end, len });
        }
    }
    edits.sort_by_key(|e| (e.start, e.end));
    for pair in edits.windows(2) {
        if pair[1].start < pair[0].end {
            return Err(EditError::Overlap { first_end: pair[0].end, second_start: pair[1].start });
        }
    }
    Ok(edits)
}

/// Which side a position sticks to when text is inserted exactly at it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Assoc {
    /// Stay before the inserted text.
    Before,
    /// Move to after the inserted text.
    After,
}

/// Where `offset` lands once `edits` (sorted, non-overlapping, in old
/// coordinates) have been applied.
///
/// * Before an edit: unchanged. After an edit: shifted by its size change.
/// * At the start of a replaced range: stays before the new text.
///   At its end: lands after the new text.
/// * Strictly inside a replaced range: collapses per `assoc`.
/// * At a pure insertion point: per `assoc`.
pub fn map_offset(edits: &[Edit], offset: usize, assoc: Assoc) -> usize {
    let mut delta: isize = 0;
    for e in edits {
        let ins = e.inserted_chars() as isize;
        let del = e.removed_chars() as isize;
        if e.start == e.end {
            // pure insertion
            if offset < e.start {
                break;
            }
            if offset == e.start && assoc == Assoc::Before {
                break;
            }
            delta += ins;
        } else if offset <= e.start {
            break;
        } else if offset >= e.end {
            delta += ins - del;
        } else {
            let base = e.start as isize + delta;
            let mapped = match assoc {
                Assoc::Before => base,
                Assoc::After => base + ins,
            };
            return mapped as usize;
        }
    }
    (offset as isize + delta) as usize
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalize_sorts_and_drops_noops() {
        let out = normalize(vec![Edit::insert(5, "b"), Edit::insert(2, "a"), Edit::insert(3, "")], 10).unwrap();
        assert_eq!(out, vec![Edit::insert(2, "a"), Edit::insert(5, "b")]);
    }

    #[test]
    fn normalize_keeps_order_of_inserts_at_same_point() {
        let out = normalize(vec![Edit::insert(1, "x"), Edit::insert(1, "y")], 4).unwrap();
        assert_eq!(out[0].text, "x");
        assert_eq!(out[1].text, "y");
    }

    #[test]
    fn normalize_rejects_overlap_and_range() {
        assert!(matches!(
            normalize(vec![Edit::delete(0, 5), Edit::delete(3, 6)], 10),
            Err(EditError::Overlap { .. })
        ));
        assert!(matches!(normalize(vec![Edit::delete(0, 11)], 10), Err(EditError::OutOfRange { .. })));
        assert!(matches!(normalize(vec![Edit::replace(4, 2, "")], 10), Err(EditError::OutOfRange { .. })));
    }

    #[test]
    fn touching_edits_are_allowed() {
        assert!(normalize(vec![Edit::delete(0, 3), Edit::delete(3, 5)], 10).is_ok());
    }

    #[test]
    fn map_across_insert_and_delete() {
        let edits = [Edit::insert(2, "abc"), Edit::delete(6, 8)];
        assert_eq!(map_offset(&edits, 1, Assoc::After), 1);
        assert_eq!(map_offset(&edits, 4, Assoc::After), 7);
        assert_eq!(map_offset(&edits, 9, Assoc::After), 10);
    }

    #[test]
    fn map_at_insert_point_follows_assoc() {
        let edits = [Edit::insert(2, "abc")];
        assert_eq!(map_offset(&edits, 2, Assoc::Before), 2);
        assert_eq!(map_offset(&edits, 2, Assoc::After), 5);
    }

    #[test]
    fn map_inside_and_at_edges_of_replacement() {
        let edits = [Edit::replace(2, 6, "xy")];
        assert_eq!(map_offset(&edits, 2, Assoc::After), 2);
        assert_eq!(map_offset(&edits, 6, Assoc::Before), 4);
        assert_eq!(map_offset(&edits, 4, Assoc::Before), 2);
        assert_eq!(map_offset(&edits, 4, Assoc::After), 4);
    }

    #[test]
    fn map_counts_chars_not_bytes() {
        let edits = [Edit::insert(0, "héllo")];
        assert_eq!(map_offset(&edits, 3, Assoc::After), 8);
    }
}
