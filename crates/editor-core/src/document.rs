//! A document: text, selections and linear undo/redo history together.

use crate::buffer::{Buffer, ByteEdit};
use crate::edit::{Edit, EditError};
use crate::selection::SelectionSet;

/// What kind of change an edit is. Consecutive edits of a mergeable kind, made
/// while the selections have not been moved in between, undo as one step.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EditKind {
    /// Characters typed by the user.
    Typing,
    /// Backspace / delete of single chars.
    Deleting,
    /// Anything else: always its own undo step.
    Other,
}

impl EditKind {
    fn mergeable(self) -> bool {
        matches!(self, EditKind::Typing | EditKind::Deleting)
    }
}

/// One undo step. `steps[k]` undoes the k-th change made in this step;
/// they are applied last to first.
#[derive(Clone, Debug)]
struct Entry {
    steps: Vec<Vec<Edit>>,
    sel_before: SelectionSet,
    sel_after: SelectionSet,
    kind: EditKind,
    closed: bool,
}

/// A change made to the text, for listeners (parser, language server).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ChangeRecord {
    /// Buffer version after the change.
    pub version: u64,
    /// Edits in the coordinates of the text before the change.
    pub edits: Vec<Edit>,
    /// The same change in bytes, in application order.
    pub byte_edits: Vec<ByteEdit>,
}

#[derive(Clone, Debug)]
pub struct Document {
    changes: Vec<ChangeRecord>,
    buffer: Buffer,
    selections: SelectionSet,
    undo: Vec<Entry>,
    redo: Vec<Entry>,
    saved_version: Option<u64>,
}

impl Document {
    pub fn new(text: &str) -> Self {
        let buffer = Buffer::new(text);
        let saved_version = Some(buffer.version());
        Self {
            changes: Vec::new(),
            buffer,
            selections: SelectionSet::default(),
            undo: Vec::new(),
            redo: Vec::new(),
            saved_version,
        }
    }

    pub fn buffer(&self) -> &Buffer {
        &self.buffer
    }

    /// Changes made since the last call, oldest first. Listeners call this
    /// after each batch of edits to stay in sync with the text.
    pub fn take_changes(&mut self) -> Vec<ChangeRecord> {
        std::mem::take(&mut self.changes)
    }

    fn record(&mut self, applied: &crate::buffer::Applied) {
        if !applied.edits.is_empty() {
            self.changes.push(ChangeRecord {
                version: self.buffer.version(),
                edits: applied.edits.clone(),
                byte_edits: applied.byte_edits.clone(),
            });
        }
    }

    pub fn selections(&self) -> &SelectionSet {
        &self.selections
    }

    /// Replace the selections (cursor movement). They are clamped to the text
    /// and the current typing run, if any, ends.
    pub fn set_selections(&mut self, sels: SelectionSet) {
        self.selections = sels.clamped(self.buffer.len_chars());
    }

    pub fn can_undo(&self) -> bool {
        !self.undo.is_empty()
    }

    pub fn can_redo(&self) -> bool {
        !self.redo.is_empty()
    }

    /// True when the text differs from what was last marked saved.
    pub fn is_dirty(&self) -> bool {
        self.saved_version != Some(self.buffer.version())
    }

    pub fn mark_saved(&mut self) {
        self.saved_version = Some(self.buffer.version());
    }

    /// End the current undo step so the next edit starts a new one.
    pub fn break_undo_group(&mut self) {
        if let Some(top) = self.undo.last_mut() {
            top.closed = true;
        }
    }

    /// Apply `edits`. Afterwards the selections are `selections_after`, or, if
    /// that is `None`, the old selections moved along with the text.
    pub fn apply(
        &mut self,
        edits: Vec<Edit>,
        selections_after: Option<SelectionSet>,
        kind: EditKind,
    ) -> Result<(), EditError> {
        let applied = self.buffer.apply(edits)?;
        self.record(&applied);
        if applied.edits.is_empty() {
            if let Some(s) = selections_after {
                self.set_selections(s);
            }
            return Ok(());
        }

        let sel_before = self.selections.clone();
        let sel_after = match selections_after {
            Some(s) => s,
            None => sel_before.mapped_through(&applied.edits),
        }
        .clamped(self.buffer.len_chars());

        self.redo.clear();
        match self.undo.last_mut() {
            Some(top) if kind.mergeable() && !top.closed && top.kind == kind && top.sel_after == sel_before => {
                top.steps.push(applied.inverse);
                top.sel_after = sel_after.clone();
            }
            _ => self.undo.push(Entry {
                steps: vec![applied.inverse],
                sel_before,
                sel_after: sel_after.clone(),
                kind,
                closed: !kind.mergeable(),
            }),
        }
        self.selections = sel_after;
        Ok(())
    }

    /// Apply `edits` as part of the most recent undo step, so one undo takes
    /// both back (mirrored snippet placeholders use this). With no step to
    /// join it behaves like [`Document::apply`] with [`EditKind::Other`].
    pub fn apply_joined(&mut self, edits: Vec<Edit>, selections_after: Option<SelectionSet>) -> Result<(), EditError> {
        if self.undo.is_empty() {
            return self.apply(edits, selections_after, EditKind::Other);
        }
        let applied = self.buffer.apply(edits)?;
        self.record(&applied);
        if applied.edits.is_empty() {
            if let Some(s) = selections_after {
                self.set_selections(s);
            }
            return Ok(());
        }
        let sel_after = match selections_after {
            Some(s) => s,
            None => self.selections.mapped_through(&applied.edits),
        }
        .clamped(self.buffer.len_chars());
        self.redo.clear();
        if let Some(top) = self.undo.last_mut() {
            top.steps.push(applied.inverse);
            top.sel_after = sel_after.clone();
        }
        self.selections = sel_after;
        Ok(())
    }

    /// Undo the last step. Returns false when there is nothing to undo.
    pub fn undo(&mut self) -> bool {
        match self.undo.pop() {
            Some(entry) => {
                let reverted = self.revert(entry);
                self.redo.push(reverted);
                true
            }
            None => false,
        }
    }

    /// Redo the last undone step. Returns false when there is nothing to redo.
    pub fn redo(&mut self) -> bool {
        match self.redo.pop() {
            Some(entry) => {
                let reverted = self.revert(entry);
                self.undo.push(reverted);
                true
            }
            None => false,
        }
    }

    /// Run an entry backwards and return the entry that reverses that.
    fn revert(&mut self, entry: Entry) -> Entry {
        let mut inverse_steps = Vec::with_capacity(entry.steps.len());
        for step in entry.steps.into_iter().rev() {
            // Steps came from this buffer's own history, so they always fit.
            let applied = self.buffer.apply(step).expect("undo history out of sync with the text");
            self.record(&applied);
            inverse_steps.push(applied.inverse);
        }
        self.selections = entry.sel_before.clamped(self.buffer.len_chars());
        Entry {
            steps: inverse_steps,
            sel_before: entry.sel_after,
            sel_after: entry.sel_before,
            kind: EditKind::Other,
            closed: true,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::selection::Selection;

    fn caret_at(doc: &mut Document, at: usize) {
        doc.set_selections(SelectionSet::single(Selection::caret(at)));
    }

    fn type_char(doc: &mut Document, c: char) {
        let at = doc.selections().primary().head;
        doc.apply(vec![Edit::insert(at, c.to_string())], None, EditKind::Typing).unwrap();
    }

    #[test]
    fn joined_edits_undo_together_with_the_step_they_follow() {
        let mut d = Document::new("a  b");
        caret_at(&mut d, 1);
        type_char(&mut d, 'X');
        // a mirror edit elsewhere joins the typing step
        d.apply_joined(vec![Edit::insert(5, "X".to_string())], None).unwrap();
        assert_eq!(d.buffer().to_string_lossless(), "aX  bX");
        // and typing goes on merging into the same step
        type_char(&mut d, 'Y');
        assert!(d.undo());
        assert_eq!(d.buffer().to_string_lossless(), "a  b");
        assert!(!d.undo());
        assert!(d.redo());
        assert_eq!(d.buffer().to_string_lossless(), "aXY  bX");
    }

    #[test]
    fn typing_run_undoes_as_one_step_and_restores_caret() {
        let mut d = Document::new("");
        for c in "hello".chars() {
            type_char(&mut d, c);
        }
        assert_eq!(d.buffer().to_string_lossless(), "hello");
        assert_eq!(d.selections().primary().head, 5);
        assert!(d.undo());
        assert_eq!(d.buffer().to_string_lossless(), "");
        assert_eq!(d.selections().primary().head, 0);
        assert!(!d.undo());
    }

    #[test]
    fn moving_the_caret_splits_typing_runs() {
        let mut d = Document::new("");
        type_char(&mut d, 'a');
        type_char(&mut d, 'b');
        caret_at(&mut d, 0);
        type_char(&mut d, 'x');
        assert_eq!(d.buffer().to_string_lossless(), "xab");
        d.undo();
        assert_eq!(d.buffer().to_string_lossless(), "ab");
        d.undo();
        assert_eq!(d.buffer().to_string_lossless(), "");
    }

    #[test]
    fn other_edits_are_their_own_step_and_typing_after_them_does_not_merge_back() {
        let mut d = Document::new("abc");
        d.apply(vec![Edit::delete(0, 1)], Some(SelectionSet::single(Selection::caret(0))), EditKind::Other).unwrap();
        type_char(&mut d, 'z');
        d.undo();
        assert_eq!(d.buffer().to_string_lossless(), "bc");
        d.undo();
        assert_eq!(d.buffer().to_string_lossless(), "abc");
    }

    #[test]
    fn break_undo_group_ends_a_run() {
        let mut d = Document::new("");
        type_char(&mut d, 'a');
        d.break_undo_group();
        type_char(&mut d, 'b');
        d.undo();
        assert_eq!(d.buffer().to_string_lossless(), "a");
    }

    #[test]
    fn redo_restores_text_and_selections_and_new_edit_clears_it() {
        let mut d = Document::new("one two");
        let sels = SelectionSet::single(Selection::new(0, 3));
        d.set_selections(sels.clone());
        d.apply(vec![Edit::replace(0, 3, "1")], Some(SelectionSet::single(Selection::caret(1))), EditKind::Other)
            .unwrap();
        assert_eq!(d.buffer().to_string_lossless(), "1 two");
        d.undo();
        assert_eq!(d.buffer().to_string_lossless(), "one two");
        assert_eq!(d.selections(), &sels);
        assert!(d.redo());
        assert_eq!(d.buffer().to_string_lossless(), "1 two");
        assert_eq!(d.selections().primary().head, 1);
        d.undo();
        d.apply(vec![Edit::insert(0, ">")], None, EditKind::Other).unwrap();
        assert!(!d.can_redo());
    }

    #[test]
    fn undo_redo_undo_is_stable() {
        let mut d = Document::new("");
        for c in "abc".chars() {
            type_char(&mut d, c);
        }
        for _ in 0..3 {
            d.undo();
            assert_eq!(d.buffer().to_string_lossless(), "");
            d.redo();
            assert_eq!(d.buffer().to_string_lossless(), "abc");
            assert_eq!(d.selections().primary().head, 3);
        }
    }

    #[test]
    fn multi_cursor_edit_is_one_step() {
        let mut d = Document::new("a\nb\nc");
        d.set_selections(SelectionSet::new(
            vec![Selection::caret(1), Selection::caret(3), Selection::caret(5)],
            0,
        ));
        d.apply(
            vec![Edit::insert(1, "!"), Edit::insert(3, "!"), Edit::insert(5, "!")],
            None,
            EditKind::Typing,
        )
        .unwrap();
        assert_eq!(d.buffer().to_string_lossless(), "a!\nb!\nc!");
        let heads: Vec<_> = d.selections().iter().map(|s| s.head).collect();
        assert_eq!(heads, vec![2, 5, 8]);
        d.undo();
        assert_eq!(d.buffer().to_string_lossless(), "a\nb\nc");
        let heads: Vec<_> = d.selections().iter().map(|s| s.head).collect();
        assert_eq!(heads, vec![1, 3, 5]);
    }

    #[test]
    fn dirty_tracking_follows_undo() {
        let mut d = Document::new("x");
        assert!(!d.is_dirty());
        type_char(&mut d, 'y');
        assert!(d.is_dirty());
        d.mark_saved();
        assert!(!d.is_dirty());
        d.undo();
        assert!(d.is_dirty());
    }

    #[test]
    fn changes_are_recorded_once_including_undo() {
        let mut d = Document::new("ab");
        d.apply(vec![Edit::insert(1, "x")], None, EditKind::Other).unwrap();
        d.undo();
        let ch = d.take_changes();
        assert_eq!(ch.len(), 2);
        assert_eq!(ch[0].edits, vec![Edit::insert(1, "x")]);
        assert_eq!(ch[1].edits, vec![Edit::delete(1, 2)]);
        assert!(d.take_changes().is_empty());
    }

    #[test]
    fn bad_edit_changes_nothing() {
        let mut d = Document::new("abc");
        assert!(d.apply(vec![Edit::delete(2, 10)], None, EditKind::Other).is_err());
        assert_eq!(d.buffer().to_string_lossless(), "abc");
        assert!(!d.can_undo());
    }
}
