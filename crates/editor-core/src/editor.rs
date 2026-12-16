//! The editing facade: a `Document` plus the commands a user can run on it.
//!
//! Every command works on all selections at once, and the result of one
//! command is one undo step (typing runs aside).

use crate::buffer::Buffer;
use crate::document::{Document, EditKind};
use crate::edit::Edit;
use crate::motion::{self, Motion, first_non_blank, indent_of, is_word_char, word_at};
use crate::selection::{Selection, SelectionSet};

/// Language-dependent behaviour the editor needs.
#[derive(Clone, Debug)]
pub struct LanguageConfig {
    pub line_comment: Option<String>,
    pub block_comment: Option<(String, String)>,
    /// Brackets and quotes that are closed automatically when typed.
    pub auto_close: Vec<(char, char)>,
    /// A line ending in one of these increases the indent of the next line.
    pub indent_after: Vec<char>,
}

impl Default for LanguageConfig {
    fn default() -> Self {
        Self {
            line_comment: None,
            block_comment: None,
            auto_close: vec![('(', ')'), ('[', ']'), ('{', '}'), ('"', '"'), ('\'', '\''), ('`', '`')],
            indent_after: vec!['{', '(', '['],
        }
    }
}

#[derive(Clone, Debug)]
pub struct EditorConfig {
    pub tab_size: usize,
    pub insert_spaces: bool,
    pub auto_close: bool,
    pub auto_indent: bool,
    pub language: LanguageConfig,
}

impl Default for EditorConfig {
    fn default() -> Self {
        Self { tab_size: 4, insert_spaces: true, auto_close: true, auto_indent: true, language: LanguageConfig::default() }
    }
}

impl EditorConfig {
    pub fn indent_unit(&self) -> String {
        if self.insert_spaces { " ".repeat(self.tab_size) } else { "\t".to_string() }
    }
}

/// Everything the user can ask the editor to do.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Command {
    Move { motion: Motion, select: bool },
    SelectAll,
    SelectLine,
    /// Typed text (a single char gets auto-close/overtype treatment).
    Type(String),
    Paste(String),
    Copy,
    Cut,
    Newline,
    DeleteBackward,
    DeleteForward,
    DeleteWordBackward,
    DeleteWordForward,
    DeleteLine,
    Indent,
    Outdent,
    MoveLinesUp,
    MoveLinesDown,
    CopyLinesUp,
    CopyLinesDown,
    InsertLineAbove,
    InsertLineBelow,
    JoinLines,
    ToggleLineComment,
    ToggleBlockComment,
    Uppercase,
    Lowercase,
    SortLinesAscending,
    SortLinesDescending,
    TrimTrailingWhitespace,
    AddCursorAbove,
    AddCursorBelow,
    AddNextOccurrence,
    SelectAllOccurrences,
    CursorsAtLineEnds,
    CollapseCursors,
    Undo,
    Redo,
}

/// What running a command produced besides changing the document.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Output {
    /// Text for the system clipboard (Copy / Cut).
    pub clipboard: Option<String>,
    /// The document text changed.
    pub changed: bool,
}

pub struct Editor {
    pub doc: Document,
    pub config: EditorConfig,
    /// Text of the last whole-line copy (copy with nothing selected). Pasting
    /// exactly that text with no selection inserts it above the caret's line.
    whole_line_copy: Option<String>,
}

impl Editor {
    pub fn new(text: &str) -> Self {
        Self { doc: Document::new(text), config: EditorConfig::default(), whole_line_copy: None }
    }

    pub fn buffer(&self) -> &Buffer {
        self.doc.buffer()
    }

    pub fn text(&self) -> String {
        self.doc.buffer().to_string_lossless()
    }

    pub fn selections(&self) -> &SelectionSet {
        self.doc.selections()
    }

    pub fn set_selections(&mut self, s: SelectionSet) {
        self.doc.set_selections(s);
    }

    pub fn execute(&mut self, cmd: Command) -> Output {
        let version = self.doc.buffer().version();
        let mut out = Output::default();
        match cmd {
            Command::Move { motion, select } => self.do_move(motion, select),
            Command::SelectAll => {
                let n = self.buffer().len_chars();
                self.set_selections(SelectionSet::single(Selection::new(0, n)));
            }
            Command::SelectLine => self.select_line(),
            Command::Type(s) => self.type_text(&s),
            Command::Paste(s) => self.paste(&s),
            Command::Copy => out.clipboard = Some(self.copy_text()),
            Command::Cut => {
                out.clipboard = Some(self.copy_text());
                self.cut();
            }
            Command::Newline => self.newline(),
            Command::DeleteBackward => self.delete_backward(),
            Command::DeleteForward => self.delete_forward(),
            Command::DeleteWordBackward => self.delete_by_motion(Motion::WordLeft),
            Command::DeleteWordForward => self.delete_by_motion(Motion::WordRight),
            Command::DeleteLine => self.delete_lines(),
            Command::Indent => self.indent(),
            Command::Outdent => self.outdent(),
            Command::MoveLinesUp => self.move_lines(true),
            Command::MoveLinesDown => self.move_lines(false),
            Command::CopyLinesUp => self.copy_lines(true),
            Command::CopyLinesDown => self.copy_lines(false),
            Command::InsertLineAbove => self.insert_line(true),
            Command::InsertLineBelow => self.insert_line(false),
            Command::JoinLines => self.join_lines(),
            Command::ToggleLineComment => self.toggle_line_comment(),
            Command::ToggleBlockComment => self.toggle_block_comment(),
            Command::Uppercase => self.transform_case(true),
            Command::Lowercase => self.transform_case(false),
            Command::SortLinesAscending => self.sort_lines(false),
            Command::SortLinesDescending => self.sort_lines(true),
            Command::TrimTrailingWhitespace => self.trim_trailing_whitespace(),
            Command::AddCursorAbove => self.add_cursor(true),
            Command::AddCursorBelow => self.add_cursor(false),
            Command::AddNextOccurrence => self.add_next_occurrence(),
            Command::SelectAllOccurrences => self.select_all_occurrences(),
            Command::CursorsAtLineEnds => self.cursors_at_line_ends(),
            Command::CollapseCursors => {
                let one = if self.selections().is_multi() {
                    self.selections().only_primary()
                } else {
                    self.selections().map(|s| s.collapsed())
                };
                self.set_selections(one);
            }
            Command::Undo => {
                self.doc.undo();
            }
            Command::Redo => {
                self.doc.redo();
            }
        }
        out.changed = self.doc.buffer().version() != version;
        out
    }

    // ---- plumbing ----------------------------------------------------------

    /// Run `f` for every selection (ascending). `f` returns the edits for that
    /// selection (old coordinates) and the selection as it should be once only
    /// those edits have been applied. The results are combined into one change.
    fn per_selection(
        &mut self,
        kind: EditKind,
        mut f: impl FnMut(&Buffer, &Selection) -> (Vec<Edit>, Selection),
    ) {
        let sels = self.selections().clone();
        let mut edits = Vec::new();
        let mut out = Vec::with_capacity(sels.len());
        let mut delta: isize = 0;
        for s in sels.iter() {
            let (own, after) = f(self.buffer(), s);
            let net: isize = own.iter().map(|e| e.inserted_chars() as isize - e.removed_chars() as isize).sum();
            out.push(Selection {
                anchor: (after.anchor as isize + delta) as usize,
                head: (after.head as isize + delta) as usize,
                goal_col: after.goal_col,
            });
            delta += net;
            edits.extend(own);
        }
        let new_sels = SelectionSet::new(out, sels.primary_index());
        // A failure here means a command built overlapping edits: a bug, and
        // the document is left untouched.
        let _ = self.doc.apply(edits, Some(new_sels), kind);
    }

    /// Lines (first, last) covered by the selections, overlapping or touching
    /// blocks merged. A range that ends at column 0 of a line does not include
    /// that line, unless it is empty.
    fn line_blocks(&self) -> Vec<(usize, usize)> {
        let buf = self.buffer();
        let mut blocks: Vec<(usize, usize)> = Vec::new();
        for s in self.selections().iter() {
            let first = buf.offset_to_position(s.start()).line;
            let mut last = buf.offset_to_position(s.end()).line;
            if !s.is_empty() && last > first && s.end() == buf.line_start(last) {
                last -= 1;
            }
            match blocks.last_mut() {
                Some(b) if first <= b.1 + 1 => b.1 = b.1.max(last),
                _ => blocks.push((first, last)),
            }
        }
        blocks
    }

    fn eol(&self) -> &'static str {
        self.buffer().eol().as_str()
    }

    // ---- movement and selection --------------------------------------------

    fn do_move(&mut self, m: Motion, select: bool) {
        let tab = self.config.tab_size;
        let buf = self.doc.buffer();
        let new = self.doc.selections().map(|s| motion::move_selection(buf, s, m, select, tab));
        self.doc.set_selections(new);
    }

    fn select_line(&mut self) {
        let buf = self.doc.buffer();
        let new = self.doc.selections().map(|s| {
            let first = buf.offset_to_position(s.start()).line;
            let last = buf.offset_to_position(s.end()).line;
            let start = buf.line_start(first);
            let full_lines = s.start() == start && s.end() == buf.line_end_with_break(last) && !s.is_empty();
            let last = if full_lines { last + 1 } else { last };
            Selection::new(start, buf.line_end_with_break(last.min(buf.len_lines() - 1)))
        });
        self.doc.set_selections(new);
    }

    fn add_cursor(&mut self, up: bool) {
        let tab = self.config.tab_size;
        let buf = self.doc.buffer();
        let sels = self.selections().clone();
        let mut all: Vec<Selection> = sels.as_slice().to_vec();
        let mut primary = sels.primary_index();
        for (i, s) in sels.iter().enumerate() {
            let pos = buf.offset_to_position(s.head);
            let target = if up { pos.line.checked_sub(1) } else { (pos.line + 1 < buf.len_lines()).then_some(pos.line + 1) };
            let Some(line) = target else { continue };
            let goal = s.goal_col.unwrap_or_else(|| buf.visual_column(pos.line, pos.col, tab));
            let at = buf.line_start(line) + buf.col_for_visual(line, goal, tab);
            all.push(Selection { anchor: at, head: at, goal_col: Some(goal) });
            if i == sels.primary_index() {
                primary = all.len() - 1;
            }
        }
        self.doc.set_selections(SelectionSet::new(all, primary));
    }

    fn cursors_at_line_ends(&mut self) {
        let buf = self.doc.buffer();
        let mut out = Vec::new();
        for s in self.selections().iter() {
            let first = buf.offset_to_position(s.start()).line;
            let mut last = buf.offset_to_position(s.end()).line;
            if last > first && s.end() == buf.line_start(last) {
                last -= 1;
            }
            for line in first..=last {
                out.push(Selection::caret(buf.line_end(line)));
            }
        }
        let primary = out.len().saturating_sub(1);
        self.doc.set_selections(SelectionSet::new(out, primary));
    }

    fn selected_or_word(&self) -> Option<(usize, usize)> {
        let p = self.selections().primary();
        if !p.is_empty() {
            return Some((p.start(), p.end()));
        }
        word_at(self.buffer(), p.head)
    }

    fn add_next_occurrence(&mut self) {
        let p = *self.selections().primary();
        if p.is_empty() {
            if let Some((s, e)) = word_at(self.buffer(), p.head) {
                self.set_selections(self.selections().map(|x| if x == &p { Selection::new(s, e) } else { *x }));
            }
            return;
        }
        let text = self.text();
        let chars: Vec<char> = text.chars().collect();
        let needle: Vec<char> = chars[p.start()..p.end()].to_vec();
        let n = needle.len();
        let taken: Vec<(usize, usize)> = self.selections().iter().map(|s| (s.start(), s.end())).collect();
        let find_from = |from: usize, to: usize| -> Option<usize> {
            (from..to.saturating_sub(n.saturating_sub(1)))
                .find(|&i| i + n <= chars.len() && chars[i..i + n] == needle[..] && !taken.contains(&(i, i + n)))
        };
        let hit = find_from(p.end(), chars.len()).or_else(|| find_from(0, p.start()));
        if let Some(i) = hit {
            self.set_selections(self.selections().with_added(Selection::new(i, i + n)));
        }
    }

    fn select_all_occurrences(&mut self) {
        let Some((s, e)) = self.selected_or_word() else { return };
        let chars: Vec<char> = self.text().chars().collect();
        let needle = chars[s..e].to_vec();
        let n = needle.len();
        let mut hits = Vec::new();
        let mut primary = 0;
        let mut i = 0;
        while i + n <= chars.len() {
            if chars[i..i + n] == needle[..] {
                if i == s {
                    primary = hits.len();
                }
                hits.push(Selection::new(i, i + n));
                i += n;
            } else {
                i += 1;
            }
        }
        if !hits.is_empty() {
            self.set_selections(SelectionSet::new(hits, primary));
        }
    }

    // ---- typing --------------------------------------------------------------

    fn type_text(&mut self, text: &str) {
        let mut it = text.chars();
        let single = match (it.next(), it.next()) {
            (Some(c), None) => Some(c),
            _ => None,
        };
        if text.is_empty() {
            return;
        }
        let cfg = self.config.clone();
        let eol = self.eol();
        let text = normalize_eol(text, eol);
        if let (Some(c), true) = (single, cfg.auto_close) {
            let pairs = &cfg.language.auto_close;
            self.per_selection(EditKind::Typing, |buf, s| {
                let next = buf.char_at(s.end());
                let prev = s.start().checked_sub(1).and_then(|i| buf.char_at(i));
                let is_quote = pairs.iter().any(|&(o, cl)| o == cl && o == c);
                // Surround a selection with the pair.
                if !s.is_empty() {
                    if let Some(&(o, cl)) = pairs.iter().find(|&&(o, _)| o == c) {
                        let inner = buf.slice_to_string(s.start()..s.end());
                        let n = inner.chars().count();
                        let edit = Edit::replace(s.start(), s.end(), format!("{o}{inner}{cl}"));
                        let (a, h) = (s.start() + 1, s.start() + 1 + n);
                        let sel = if s.is_reversed() { Selection::new(h, a) } else { Selection::new(a, h) };
                        return (vec![edit], sel);
                    }
                }
                // Type over a closing char that is already there.
                let closes = pairs.iter().any(|&(_, cl)| cl == c);
                if s.is_empty() && closes && next == Some(c) && !(is_quote && prev.is_some_and(is_word_char)) {
                    return (vec![], Selection::caret(s.head + 1));
                }
                // Open a pair.
                if let Some(&(o, cl)) = pairs.iter().find(|&&(o, _)| o == c) {
                    let next_ok = next.is_none_or(|n| n.is_whitespace() || pairs.iter().any(|&(_, x)| x == n) || ";,.".contains(n));
                    let quote_ok = !is_quote || !prev.is_some_and(|p| is_word_char(p) || p == c);
                    if s.is_empty() && next_ok && quote_ok {
                        return (vec![Edit::insert(s.head, format!("{o}{cl}"))], Selection::caret(s.head + 1));
                    }
                }
                (vec![Edit::replace(s.start(), s.end(), c.to_string())], Selection::caret(s.start() + 1))
            });
            return;
        }
        let n = text.chars().count();
        let kind = if single.is_some() { EditKind::Typing } else { EditKind::Other };
        self.per_selection(kind, |_, s| (vec![Edit::replace(s.start(), s.end(), text.clone())], Selection::caret(s.start() + n)));
    }

    fn newline(&mut self) {
        let cfg = self.config.clone();
        let eol = self.eol();
        let unit = cfg.indent_unit();
        self.per_selection(EditKind::Other, |buf, s| {
            let start = s.start();
            let line = buf.offset_to_position(start).line;
            let (insert, caret_back) = if cfg.auto_indent {
                // Indent of the current line, limited to what is left of the caret.
                let full = indent_of(buf, line);
                let upto = start - buf.line_start(line);
                let indent: String = full.chars().take(upto).collect();
                let before = buf.chars_backward(start).take_while(|c| *c != '\n' && *c != '\r').find(|c| *c != ' ' && *c != '\t');
                let next = buf.char_at(s.end());
                let opens = before.is_some_and(|b| cfg.language.indent_after.contains(&b));
                let closes_pair = match (before, next) {
                    (Some(b), Some(n)) => cfg.language.auto_close.iter().any(|&(o, c)| o == b && c == n && o != c),
                    _ => false,
                };
                if opens && closes_pair {
                    let mid = format!("{eol}{indent}{unit}");
                    let tail = format!("{eol}{indent}");
                    let caret_back = tail.chars().count();
                    (format!("{mid}{tail}"), caret_back)
                } else if opens {
                    (format!("{eol}{indent}{unit}"), 0)
                } else {
                    (format!("{eol}{indent}"), 0)
                }
            } else {
                (eol.to_string(), 0)
            };
            let n = insert.chars().count();
            (vec![Edit::replace(start, s.end(), insert)], Selection::caret(start + n - caret_back))
        });
    }

    // ---- deleting --------------------------------------------------------------

    fn delete_selected(&mut self, kind: EditKind) {
        self.per_selection(kind, |_, s| {
            if s.is_empty() {
                (vec![], *s)
            } else {
                (vec![Edit::delete(s.start(), s.end())], Selection::caret(s.start()))
            }
        });
    }

    fn delete_backward(&mut self) {
        let cfg = self.config.clone();
        let tab = cfg.tab_size;
        let buf = self.doc.buffer();
        let new = self.doc.selections().map(|s| {
            if !s.is_empty() || s.head == 0 {
                return *s;
            }
            let pos = buf.offset_to_position(s.head);
            let before = buf.slice_to_string(buf.line_start(pos.line)..s.head);
            // In leading spaces, step back to the previous tab stop.
            if cfg.insert_spaces && !before.is_empty() && before.chars().all(|c| c == ' ') {
                let back = match before.len() % tab {
                    0 => tab,
                    r => r,
                };
                return Selection::new(s.head, s.head - back.min(before.len()));
            }
            // Between an empty pair: remove both.
            if let (Some(p), Some(n)) = (buf.char_at(s.head - 1), buf.char_at(s.head)) {
                if cfg.auto_close && cfg.language.auto_close.iter().any(|&(o, c)| o == p && c == n) {
                    return Selection::new(s.head + 1, s.head - 1);
                }
            }
            Selection::new(s.head, buf.prev_grapheme_boundary(s.head))
        });
        self.doc.set_selections(new);
        self.delete_selected(EditKind::Deleting);
    }

    fn delete_forward(&mut self) {
        let buf = self.doc.buffer();
        let new = self.doc.selections().map(|s| if s.is_empty() { Selection::new(s.head, buf.next_grapheme_boundary(s.head)) } else { *s });
        self.doc.set_selections(new);
        self.delete_selected(EditKind::Deleting);
    }

    fn delete_by_motion(&mut self, m: Motion) {
        let tab = self.config.tab_size;
        let buf = self.doc.buffer();
        let new = self.doc.selections().map(|s| {
            if s.is_empty() {
                let to = motion::move_selection(buf, s, m, false, tab).head;
                Selection::new(s.head, to)
            } else {
                *s
            }
        });
        self.doc.set_selections(new);
        self.delete_selected(EditKind::Other);
    }

    fn delete_lines(&mut self) {
        let tab = self.config.tab_size;
        let blocks = self.line_blocks();
        let buf = self.buffer();
        let last_line = buf.len_lines() - 1;
        // The caret ends on the line that takes the deleted block's place, at
        // the display column it had before (as far as that line reaches).
        let cols: Vec<usize> = self
            .selections()
            .iter()
            .map(|s| {
                let p = buf.offset_to_position(s.head);
                buf.visual_column(p.line, p.col, tab)
            })
            .collect();
        let mut edits = Vec::new();
        for &(a, b) in &blocks {
            let (mut start, end) = (buf.line_start(a), buf.line_end_with_break(b));
            // Deleting the last line also removes the break before it.
            if b == last_line && a > 0 {
                start = buf.line_end(a - 1);
            }
            edits.push(Edit::delete(start, end.max(start)));
        }
        let landed: Vec<usize> = self
            .selections()
            .mapped_through(&edits)
            .iter()
            .map(|s| s.head)
            .collect();
        let _ = self.doc.apply(edits, Some(SelectionSet::new(landed.iter().map(|&o| Selection::caret(o)).collect(), 0)), EditKind::Other);
        let buf = self.doc.buffer();
        let same = self.selections().len() == cols.len();
        let fixed = {
            let mut i = 0;
            self.selections().map(|s| {
                let line = buf.offset_to_position(s.head).line;
                let col = if same { cols[i] } else { cols[0] };
                i += 1;
                Selection::caret(buf.line_start(line) + buf.col_for_visual(line, col, tab))
            })
        };
        self.doc.set_selections(fixed);
    }

    // ---- indentation -------------------------------------------------------------

    fn indent(&mut self) {
        let multi_line = self.selections().iter().any(|s| {
            let b = self.buffer();
            !s.is_empty() && b.offset_to_position(s.start()).line != b.offset_to_position(s.end()).line
        });
        if multi_line {
            let unit = self.config.indent_unit();
            self.edit_line_starts(|_, _| Some(Edit::insert(0, unit.clone())), true);
            return;
        }
        let (tab, spaces) = (self.config.tab_size, self.config.insert_spaces);
        self.per_selection(EditKind::Other, |buf, s| {
            let pos = buf.offset_to_position(s.start());
            let text = if spaces {
                let vis = buf.visual_column(pos.line, pos.col, tab);
                " ".repeat(tab - vis % tab)
            } else {
                "\t".to_string()
            };
            let n = text.chars().count();
            (vec![Edit::replace(s.start(), s.end(), text)], Selection::caret(s.start() + n))
        });
    }

    fn outdent(&mut self) {
        let tab = self.config.tab_size;
        self.edit_line_starts(
            |buf, line| {
                let start = buf.line_start(line);
                let lead: Vec<char> = buf.chars_forward(start).take(tab).collect();
                let n = match lead.first() {
                    Some('\t') => 1,
                    _ => lead.iter().take_while(|&&c| c == ' ').count(),
                };
                (n > 0).then(|| Edit::delete(start, start + n))
            },
            false,
        );
    }

    /// Apply a per-line edit to every line of every block. `f` returns an edit
    /// either relative to the line start (when `relative`, offset 0 = line
    /// start) or in absolute offsets. Selections follow the text.
    fn edit_line_starts(&mut self, mut f: impl FnMut(&Buffer, usize) -> Option<Edit>, relative: bool) {
        let blocks = self.line_blocks();
        let buf = self.buffer();
        let mut edits = Vec::new();
        for (a, b) in blocks {
            for line in a..=b {
                if let Some(mut e) = f(buf, line) {
                    if relative {
                        let base = buf.line_start(line);
                        // Blank lines are left alone when indenting a block.
                        if buf.line_len(line) == 0 && b > a {
                            continue;
                        }
                        e.start += base;
                        e.end += base;
                    }
                    edits.push(e);
                }
            }
        }
        let new = self.selections().mapped_through_keep_edges(&edits);
        let _ = self.doc.apply(edits, Some(new), EditKind::Other);
    }

    // ---- line operations ------------------------------------------------------------

    fn move_lines(&mut self, up: bool) {
        let blocks = self.line_blocks();
        let buf = self.buffer();
        let eol = self.eol();
        let last = buf.len_lines() - 1;
        let mut edits = Vec::new();
        // (block start offset, block end offset, shift applied to its selections)
        let mut shifts: Vec<(usize, usize, isize)> = Vec::new();
        for (a, b) in blocks {
            let block_start = buf.line_start(a);
            let block_end = buf.line_end(b);
            let block_text = buf.slice_to_string(block_start..block_end);
            if up {
                if a == 0 {
                    continue;
                }
                let prev_start = buf.line_start(a - 1);
                let prev_text = buf.line_text(a - 1);
                let new = format!("{block_text}{eol}{prev_text}");
                edits.push(Edit::replace(prev_start, block_end, new));
                let shift = -((prev_text.chars().count() + eol.chars().count()) as isize);
                shifts.push((block_start, block_end, shift));
            } else {
                if b == last {
                    continue;
                }
                let next_text = buf.line_text(b + 1);
                let region_end = buf.line_end(b + 1);
                let new = format!("{next_text}{eol}{block_text}");
                edits.push(Edit::replace(block_start, region_end, new));
                let shift = (next_text.chars().count() + eol.chars().count()) as isize;
                shifts.push((block_start, block_end, shift));
            }
        }
        if edits.is_empty() {
            return;
        }
        let new = self.selections().map(|s| {
            let shift = shifts.iter().find(|&&(a, b, _)| s.start() >= a && s.end() <= b.max(a)).map_or(0, |x| x.2);
            Selection { anchor: (s.anchor as isize + shift) as usize, head: (s.head as isize + shift) as usize, goal_col: s.goal_col }
        });
        let _ = self.doc.apply(edits, Some(new), EditKind::Other);
    }

    fn copy_lines(&mut self, up: bool) {
        let blocks = self.line_blocks();
        let buf = self.buffer();
        let eol = self.eol();
        let last = buf.len_lines() - 1;
        let mut edits = Vec::new();
        let mut shifts: Vec<(usize, usize, usize)> = Vec::new();
        for (a, b) in blocks {
            let block_start = buf.line_start(a);
            let block_end = buf.line_end(b);
            let text = buf.slice_to_string(block_start..block_end);
            let n = text.chars().count() + eol.len();
            if up {
                edits.push(Edit::insert(block_start, format!("{text}{eol}")));
                shifts.push((block_start, block_end, 0));
            } else if b == last {
                edits.push(Edit::insert(block_end, format!("{eol}{text}")));
                shifts.push((block_start, block_end, n));
            } else {
                edits.push(Edit::insert(buf.line_end_with_break(b), format!("{text}{eol}")));
                shifts.push((block_start, block_end, n));
            }
        }
        // Selections stay on the copy: for "up" the copy sits where the
        // originals were, for "down" they move below.
        let before = self.selections().clone();
        let new = if up {
            // Offsets stay put, which is now the upper copy.
            before.clone()
        } else {
            before.map(|s| {
                let shift = shifts.iter().find(|&&(a, b, _)| s.start() >= a && s.end() <= b.max(a)).map_or(0, |x| x.2);
                Selection { anchor: s.anchor + shift, head: s.head + shift, goal_col: s.goal_col }
            })
        };
        let _ = self.doc.apply(edits, Some(new), EditKind::Other);
    }

    fn insert_line(&mut self, above: bool) {
        let cfg = self.config.clone();
        let eol = self.eol();
        let unit = cfg.indent_unit();
        self.per_selection(EditKind::Other, |buf, s| {
            let line = buf.offset_to_position(if above { s.start() } else { s.end() }).line;
            let mut indent = if cfg.auto_indent { indent_of(buf, line) } else { String::new() };
            if !above && cfg.auto_indent {
                let t = buf.line_text(line);
                if t.trim_end().chars().last().is_some_and(|c| cfg.language.indent_after.contains(&c)) {
                    indent.push_str(&unit);
                }
            }
            let n = indent.chars().count();
            if above {
                let at = buf.line_start(line);
                (vec![Edit::insert(at, format!("{indent}{eol}"))], Selection::caret(at + n))
            } else {
                let at = buf.line_end(line);
                (vec![Edit::insert(at, format!("{eol}{indent}"))], Selection::caret(at + eol.len() + n))
            }
        });
    }

    fn join_lines(&mut self) {
        let buf = self.doc.buffer();
        let last = buf.len_lines() - 1;
        let mut edits = Vec::new();
        let mut carets = Vec::new();
        let mut delta: isize = 0;
        for (a, b) in self.line_blocks() {
            let b = if a == b { b + 1 } else { b };
            if b > last {
                continue;
            }
            for line in a..b {
                let end = buf.line_end(line);
                let next_first = first_non_blank(buf, line + 1);
                let left_empty = buf.line_len(line) == 0;
                let right_empty = next_first == buf.line_end(line + 1);
                let left_ends_space = buf.char_at(end.wrapping_sub(1)).is_some_and(|c| c == ' ' || c == '\t') && !left_empty;
                let sep = if left_empty || right_empty || left_ends_space { "" } else { " " };
                edits.push(Edit::replace(end, next_first, sep));
                let removed = next_first - end;
                carets.push((end as isize + delta) as usize);
                delta += sep.len() as isize - removed as isize;
            }
        }
        if edits.is_empty() {
            return;
        }
        let new = SelectionSet::new(carets.into_iter().map(Selection::caret).collect(), 0);
        let _ = self.doc.apply(edits, Some(new), EditKind::Other);
    }

    fn toggle_line_comment(&mut self) {
        let Some(token) = self.config.language.line_comment.clone() else { return };
        let blocks = self.line_blocks();
        let buf = self.buffer();
        let lines: Vec<usize> = blocks.iter().flat_map(|&(a, b)| a..=b).collect();
        let non_empty: Vec<usize> = lines.iter().copied().filter(|&l| first_non_blank(buf, l) < buf.line_end(l)).collect();
        let targets = if non_empty.is_empty() { &lines } else { &non_empty };
        let commented = |l: usize| {
            let at = first_non_blank(buf, l);
            buf.slice_to_string(at..buf.line_end(l)).starts_with(&token)
        };
        let all_commented = targets.iter().all(|&l| commented(l));
        let mut edits = Vec::new();
        if all_commented {
            for &l in targets {
                let at = first_non_blank(buf, l);
                let after = at + token.chars().count();
                let extra = usize::from(buf.char_at(after) == Some(' '));
                edits.push(Edit::delete(at, after + extra));
            }
        } else {
            let col = targets
                .iter()
                .map(|&l| buf.visual_column(l, first_non_blank(buf, l) - buf.line_start(l), self.config.tab_size))
                .min()
                .unwrap_or(0);
            for &l in targets {
                let line_start = buf.line_start(l);
                let at = line_start + buf.col_for_visual(l, col, self.config.tab_size).min(buf.line_len(l));
                edits.push(Edit::insert(at, format!("{token} ")));
            }
        }
        let new = self.selections().mapped_through_keep_edges(&edits);
        let _ = self.doc.apply(edits, Some(new), EditKind::Other);
    }

    fn toggle_block_comment(&mut self) {
        let Some((open, close)) = self.config.language.block_comment.clone() else { return };
        let (o, c) = (open.chars().count(), close.chars().count());
        self.per_selection(EditKind::Other, |buf, s| {
            let (start, end) = if s.is_empty() {
                let line = buf.offset_to_position(s.head).line;
                (first_non_blank(buf, line), buf.line_end(line))
            } else {
                (s.start(), s.end())
            };
            let text = buf.slice_to_string(start..end);
            if text.starts_with(&open) && text.ends_with(&close) && text.chars().count() >= o + c {
                let inner = text.chars().skip(o).take(text.chars().count() - o - c).collect::<String>();
                let n = inner.chars().count();
                (vec![Edit::replace(start, end, inner)], Selection::new(start, start + n))
            } else {
                let n = text.chars().count() + o + c;
                (vec![Edit::replace(start, end, format!("{open}{text}{close}"))], Selection::new(start, start + n))
            }
        });
    }

    fn transform_case(&mut self, upper: bool) {
        let ranges: Vec<(usize, usize)> = self
            .selections()
            .iter()
            .map(|s| if s.is_empty() { word_at(self.buffer(), s.head).unwrap_or((s.head, s.head)) } else { (s.start(), s.end()) })
            .collect();
        let buf = self.buffer();
        let mut edits = Vec::new();
        for (a, b) in ranges {
            if a == b {
                continue;
            }
            let t = buf.slice_to_string(a..b);
            let new = if upper { t.to_uppercase() } else { t.to_lowercase() };
            if new != t {
                edits.push(Edit::replace(a, b, new));
            }
        }
        // Case mapping can change length (ß -> SS); only then do selections move.
        let same_len = edits.iter().all(|e| e.inserted_chars() == e.removed_chars());
        let new = if same_len { self.selections().clone() } else { self.selections().mapped_through_keep_edges(&edits) };
        let _ = self.doc.apply(edits, Some(new), EditKind::Other);
    }

    fn sort_lines(&mut self, descending: bool) {
        let buf = self.buffer();
        let mut edits = Vec::new();
        let mut blocks = self.line_blocks();
        // A single caret or one-line selection sorts the whole document.
        if blocks.iter().all(|&(a, b)| a == b) {
            blocks = vec![(0, buf.len_lines() - 1)];
        }
        for (a, b) in blocks {
            let (start, end) = (buf.line_start(a), buf.line_end(b));
            let mut lines: Vec<String> = (a..=b).map(|l| buf.line_text(l)).collect();
            lines.sort();
            if descending {
                lines.reverse();
            }
            let new = lines.join(self.eol());
            if new != buf.slice_to_string(start..end) {
                edits.push(Edit::replace(start, end, new));
            }
        }
        let new = self.selections().map(|s| Selection::caret(s.start()));
        let _ = self.doc.apply(edits, Some(new), EditKind::Other);
    }

    fn trim_trailing_whitespace(&mut self) {
        let buf = self.buffer();
        let mut edits = Vec::new();
        for line in 0..buf.len_lines() {
            let end = buf.line_end(line);
            let n = buf.chars_backward(end).take(buf.line_len(line)).take_while(|&c| c == ' ' || c == '\t').count();
            if n > 0 {
                edits.push(Edit::delete(end - n, end));
            }
        }
        let new = self.selections().mapped_through_keep_edges(&edits);
        let _ = self.doc.apply(edits, Some(new), EditKind::Other);
    }

    // ---- clipboard ---------------------------------------------------------------------

    fn copy_text(&mut self) -> String {
        let eol = self.eol();
        let buf = self.buffer();
        let whole_lines = self.selections().iter().all(|s| s.is_empty());
        let text = if whole_lines {
            let mut seen = Vec::new();
            let mut out = String::new();
            for s in self.selections().iter() {
                let line = buf.offset_to_position(s.head).line;
                if seen.contains(&line) {
                    continue;
                }
                seen.push(line);
                out.push_str(&buf.line_text(line));
                out.push_str(eol);
            }
            out
        } else {
            let parts: Vec<String> =
                self.selections().iter().filter(|s| !s.is_empty()).map(|s| buf.slice_to_string(s.start()..s.end())).collect();
            parts.join(eol)
        };
        self.whole_line_copy = whole_lines.then(|| text.clone());
        text
    }

    fn cut(&mut self) {
        if self.selections().iter().all(|s| s.is_empty()) {
            self.delete_lines();
        } else {
            self.delete_selected(EditKind::Other);
        }
    }

    fn paste(&mut self, text: &str) {
        let text = normalize_eol(text, self.eol());
        let carets_only = self.selections().iter().all(|s| s.is_empty());
        if carets_only && self.whole_line_copy.as_deref() == Some(text.as_str()) {
            let copy = text.clone();
            self.per_selection(EditKind::Other, |buf, s| {
                let at = buf.line_start(buf.offset_to_position(s.head).line);
                let n = copy.chars().count();
                // The caret keeps its column on its (moved) line.
                (vec![Edit::insert(at, copy.clone())], Selection::caret(s.head + n))
            });
            return;
        }
        let eol = self.eol();
        let n_sel = self.selections().len();
        let parts: Vec<&str> = text.split(eol).collect();
        if n_sel > 1 && parts.len() == n_sel {
            let mut i = 0;
            self.per_selection(EditKind::Other, |_, s| {
                let part = parts[i].to_string();
                i += 1;
                let n = part.chars().count();
                (vec![Edit::replace(s.start(), s.end(), part)], Selection::caret(s.start() + n))
            });
            return;
        }
        let n = text.chars().count();
        self.per_selection(EditKind::Other, |_, s| (vec![Edit::replace(s.start(), s.end(), text.clone())], Selection::caret(s.start() + n)));
    }
}

/// Convert any line breaks in `text` to `eol`.
fn normalize_eol(text: &str, eol: &str) -> String {
    if !text.contains(['\n', '\r']) {
        return text.to_string();
    }
    let mut out = String::with_capacity(text.len());
    let mut it = text.chars().peekable();
    while let Some(c) = it.next() {
        match c {
            '\r' => {
                if it.peek() == Some(&'\n') {
                    it.next();
                }
                out.push_str(eol);
            }
            '\n' => out.push_str(eol),
            c => out.push(c),
        }
    }
    out
}
