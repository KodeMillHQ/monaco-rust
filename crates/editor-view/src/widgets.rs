//! State and key handling of the overlay widgets: single-line text field,
//! find/replace, command palette / quick picker, completion list and hover.
//! Painting lives in `paint`.

use crate::input::{Action, Key, Mods, fuzzy};
use editor_core::{Command, Editor, FindOptions, FindSession, Motion, Selection, SelectionSet};

/// A one-line text input built on the core editor.
pub struct TextField {
    pub ed: Editor,
    /// First visible column (in cells), kept so the caret stays in view.
    pub scroll_cells: usize,
}

/// What a text field did with a key.
#[derive(Debug, PartialEq, Eq)]
pub enum FieldKey {
    /// Not a field key; let the caller try something else.
    Ignored,
    Handled,
    /// Handled, and the text changed.
    Changed,
    /// Enter was pressed (with shift state).
    Enter { shift: bool },
    Escape,
    Tab { shift: bool },
    /// Copy/cut produced clipboard text.
    Clipboard(String),
    RequestPaste,
}

impl TextField {
    pub fn new(text: &str) -> Self {
        let mut ed = Editor::new(text);
        ed.config.auto_close = false;
        ed.config.auto_indent = false;
        let end = ed.buffer().len_chars();
        ed.set_selections(SelectionSet::single(Selection::caret(end)));
        Self { ed, scroll_cells: 0 }
    }

    pub fn text(&self) -> String {
        self.ed.text()
    }

    pub fn set_text(&mut self, text: &str) {
        let one_line = text.replace(['\n', '\r'], " ");
        let n = self.ed.buffer().len_chars();
        self.ed.execute(Command::SelectAll);
        if n > 0 || !one_line.is_empty() {
            self.ed.execute(Command::Paste(one_line));
        }
    }

    pub fn select_all(&mut self) {
        self.ed.execute(Command::SelectAll);
    }

    pub fn caret(&self) -> usize {
        self.ed.selections().primary().head
    }

    pub fn insert_text(&mut self, s: &str) -> bool {
        let s = s.replace(['\n', '\r'], " ");
        if s.is_empty() {
            return false;
        }
        self.ed.execute(Command::Paste(s)).changed
    }

    pub fn key(&mut self, key: Key, mods: Mods) -> FieldKey {
        use Command::*;
        let mv = |m, select| Command::Move { motion: m, select };
        let cmd = match (key, mods.ctrl, mods.alt) {
            (Key::Left, false, false) => mv(Motion::Left, mods.shift),
            (Key::Right, false, false) => mv(Motion::Right, mods.shift),
            (Key::Left, true, false) => mv(Motion::WordLeft, mods.shift),
            (Key::Right, true, false) => mv(Motion::WordRight, mods.shift),
            (Key::Home, _, false) => mv(Motion::LineStartSmart, mods.shift),
            (Key::End, _, false) => mv(Motion::LineEnd, mods.shift),
            (Key::Backspace, false, false) => DeleteBackward,
            (Key::Backspace, true, false) => DeleteWordBackward,
            (Key::Delete, false, false) => DeleteForward,
            (Key::Delete, true, false) => DeleteWordForward,
            (Key::Char('a'), true, false) => SelectAll,
            (Key::Char('z'), true, false) if !mods.shift => Undo,
            (Key::Char('z'), true, false) | (Key::Char('y'), true, false) => Redo,
            (Key::Char('c'), true, false) => return self.clip(Copy),
            (Key::Char('x'), true, false) => return self.clip(Cut),
            (Key::Char('v'), true, false) => return FieldKey::RequestPaste,
            (Key::Enter, false, false) => return FieldKey::Enter { shift: mods.shift },
            (Key::Escape, false, false) => return FieldKey::Escape,
            (Key::Tab, false, false) => return FieldKey::Tab { shift: mods.shift },
            _ => return FieldKey::Ignored,
        };
        if self.ed.execute(cmd).changed { FieldKey::Changed } else { FieldKey::Handled }
    }

    fn clip(&mut self, c: Command) -> FieldKey {
        let out = self.ed.execute(c);
        match out.clipboard {
            Some(t) if !t.is_empty() => FieldKey::Clipboard(t.trim_end_matches('\n').to_string()),
            _ => FieldKey::Handled,
        }
    }

    /// Keep the caret inside `visible_cells` columns.
    pub fn follow_caret(&mut self, visible_cells: usize) {
        let caret = self.caret();
        let vis = visible_cells.max(2);
        if caret < self.scroll_cells {
            self.scroll_cells = caret;
        } else if caret >= self.scroll_cells + vis - 1 {
            self.scroll_cells = caret + 2 - vis;
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FindFocus {
    Find,
    Replace,
}

pub struct FindWidget {
    pub find: TextField,
    pub replace: TextField,
    pub show_replace: bool,
    pub focus: FindFocus,
    pub session: FindSession,
    /// Last navigated match index, for the "3 of 12" label.
    pub current: Option<usize>,
}

impl FindWidget {
    pub fn new(query: &str, show_replace: bool) -> Self {
        let mut w = Self {
            find: TextField::new(query),
            replace: TextField::new(""),
            show_replace,
            focus: FindFocus::Find,
            session: FindSession::default(),
            current: None,
        };
        w.find.select_all();
        w.session.set_query(query);
        w
    }

    pub fn field_mut(&mut self) -> &mut TextField {
        match self.focus {
            FindFocus::Find => &mut self.find,
            FindFocus::Replace => &mut self.replace,
        }
    }

    pub fn options(&self) -> FindOptions {
        self.session.options
    }

    pub fn toggle_case(&mut self) {
        let mut o = self.session.options;
        o.case_sensitive = !o.case_sensitive;
        self.session.set_options(o);
    }

    pub fn toggle_word(&mut self) {
        let mut o = self.session.options;
        o.whole_word = !o.whole_word;
        self.session.set_options(o);
    }

    pub fn toggle_regex(&mut self) {
        let mut o = self.session.options;
        o.regex = !o.regex;
        self.session.set_options(o);
    }

    /// The label to show next to the field: "3 of 12", "No results", or an error.
    pub fn status(&self, caret: usize) -> String {
        if let Some(e) = self.session.error() {
            return e.to_string();
        }
        let n = self.session.matches().len();
        if self.session.query.is_empty() {
            return String::new();
        }
        if n == 0 {
            return "No results".into();
        }
        let idx = self.current.or_else(|| self.session.matches().iter().position(|m| m.start >= caret)).unwrap_or(0) + 1;
        let cap = if n >= editor_core::find::MAX_MATCHES { "+" } else { "" };
        format!("{} of {}{}", idx.min(n), n, cap)
    }
}

/// Where a picker row leads.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PickerData {
    Run(Action),
    Line(usize),
    Custom(usize),
    /// Jump to this char offset of the document.
    Offset(usize),
}

#[derive(Clone, Debug)]
pub struct PickerItem {
    pub label: String,
    /// Right-aligned hint (a key binding, a path).
    pub detail: String,
    pub data: PickerData,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PickerMode {
    Commands,
    GotoLine,
    /// Items supplied by the host (quick open, symbols).
    Custom,
    /// A single-line prompt (rename): Enter submits the text.
    Input,
}

pub struct Picker {
    pub mode: PickerMode,
    pub prompt: String,
    pub field: TextField,
    pub items: Vec<PickerItem>,
    /// (index into `items`, matched label positions), best first.
    pub filtered: Vec<(usize, Vec<usize>)>,
    pub selected: usize,
    pub scroll: usize,
    /// For GotoLine: hint text under the input.
    pub hint: String,
}

pub enum PickerOutcome {
    None,
    Close,
    Choose(PickerData),
    /// Go-to-line text confirmed.
    Goto(String),
    /// An input prompt was confirmed.
    Submit(String),
    Clipboard(String),
    RequestPaste,
}

impl Picker {
    pub fn new(mode: PickerMode, prompt: &str, items: Vec<PickerItem>) -> Self {
        let mut p = Self {
            mode,
            prompt: prompt.to_string(),
            field: TextField::new(""),
            items,
            filtered: Vec::new(),
            selected: 0,
            scroll: 0,
            hint: String::new(),
        };
        p.refilter();
        p
    }

    pub fn refilter(&mut self) {
        let q = self.field.text();
        let q = q.trim_start_matches('>').trim();
        let mut v: Vec<(i32, usize, Vec<usize>)> =
            self.items.iter().enumerate().filter_map(|(i, it)| fuzzy(q, &it.label).map(|(s, p)| (s, i, p))).collect();
        if !q.is_empty() {
            v.sort_by(|a, b| b.0.cmp(&a.0).then(a.1.cmp(&b.1)));
        }
        self.filtered = v.into_iter().map(|(_, i, p)| (i, p)).collect();
        self.selected = 0;
        self.scroll = 0;
    }

    pub fn move_selection(&mut self, delta: isize, visible_rows: usize) {
        let n = self.filtered.len();
        if n == 0 {
            return;
        }
        self.selected = ((self.selected as isize + delta).rem_euclid(n as isize)) as usize;
        if self.selected < self.scroll {
            self.scroll = self.selected;
        } else if self.selected >= self.scroll + visible_rows {
            self.scroll = self.selected + 1 - visible_rows;
        }
    }

    pub fn key(&mut self, key: Key, mods: Mods, visible_rows: usize) -> PickerOutcome {
        match (key, mods.ctrl) {
            (Key::Up, _) => self.move_selection(-1, visible_rows),
            (Key::Down, _) => self.move_selection(1, visible_rows),
            (Key::PageUp, _) => self.move_selection(-(visible_rows as isize), visible_rows),
            (Key::PageDown, _) => self.move_selection(visible_rows as isize, visible_rows),
            (Key::Escape, _) => return PickerOutcome::Close,
            (Key::Enter, _) => {
                return match self.mode {
                    PickerMode::GotoLine => PickerOutcome::Goto(self.field.text()),
                    PickerMode::Input => PickerOutcome::Submit(self.field.text()),
                    _ => match self.filtered.get(self.selected) {
                        Some((i, _)) => PickerOutcome::Choose(self.items[*i].data.clone()),
                        None => PickerOutcome::None,
                    },
                };
            }
            _ => match self.field.key(key, mods) {
                FieldKey::Changed => self.refilter(),
                FieldKey::Clipboard(t) => return PickerOutcome::Clipboard(t),
                FieldKey::RequestPaste => return PickerOutcome::RequestPaste,
                _ => {}
            },
        }
        PickerOutcome::None
    }

    pub fn text_input(&mut self, s: &str) {
        if self.field.insert_text(s) {
            self.refilter();
        }
    }
}

/// One entry of the completion list, in the editor's own terms.
#[derive(Clone, Debug, PartialEq)]
pub struct CompletionEntry {
    pub label: String,
    pub detail: String,
    /// One letter shown as the kind icon.
    pub kind: char,
    pub insert_text: String,
    pub filter_text: String,
    pub sort_text: String,
    /// Replace this char range instead of the word before the caret.
    pub replace: Option<(usize, usize)>,
    /// `insert_text` is a snippet template (`$1`, `${2:default}`, `$0`).
    pub snippet: bool,
}

pub struct CompletionPopup {
    /// Start of the word being completed.
    pub anchor: usize,
    pub all: Vec<CompletionEntry>,
    pub shown: Vec<usize>,
    pub selected: usize,
    pub scroll: usize,
}

impl CompletionPopup {
    pub fn new(anchor: usize, all: Vec<CompletionEntry>) -> Self {
        let mut p = Self { anchor, all, shown: Vec::new(), selected: 0, scroll: 0 };
        p.filter("");
        p
    }

    pub fn filter(&mut self, typed: &str) {
        let mut v: Vec<(i32, usize)> = self
            .all
            .iter()
            .enumerate()
            .filter_map(|(i, e)| {
                let text = if e.filter_text.is_empty() { &e.label } else { &e.filter_text };
                fuzzy(typed, text).map(|(s, _)| (s, i))
            })
            .collect();
        v.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| self.all[a.1].sort_text.cmp(&self.all[b.1].sort_text)).then(a.1.cmp(&b.1)));
        self.shown = v.into_iter().map(|(_, i)| i).collect();
        self.selected = 0;
        self.scroll = 0;
    }

    pub fn current(&self) -> Option<&CompletionEntry> {
        self.shown.get(self.selected).map(|&i| &self.all[i])
    }

    pub fn move_selection(&mut self, delta: isize, visible: usize) {
        let n = self.shown.len();
        if n == 0 {
            return;
        }
        self.selected = ((self.selected as isize + delta).rem_euclid(n as isize)) as usize;
        if self.selected < self.scroll {
            self.scroll = self.selected;
        } else if self.selected >= self.scroll + visible {
            self.scroll = self.selected + 1 - visible;
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Severity {
    Hint,
    Info,
    Warning,
    Error,
}

/// A problem to underline. Offsets are char offsets and move with edits.
#[derive(Clone, Debug, PartialEq)]
pub struct ViewDiagnostic {
    pub start: usize,
    pub end: usize,
    pub severity: Severity,
    pub message: String,
    pub source: String,
}

/// How a line differs from some other version of the file (the host decides which: git, a snapshot ...).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LineMarkKind {
    Added,
    Modified,
    /// Lines were removed just before this line.
    Deleted,
}

/// A change bar for one line (0-based) in the gutter.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LineMark {
    pub line: usize,
    pub kind: LineMarkKind,
}

/// A symbol of the document (outline entry), in char offsets.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ViewSymbol {
    pub name: String,
    /// Kind label shown on the right ("function", "struct", ...).
    pub kind: String,
    pub start: usize,
    pub end: usize,
    /// Nesting depth (0 = top level).
    pub depth: usize,
}

/// Text for the peek panel: a few lines around a definition or reference.
#[derive(Clone, Debug)]
pub struct PeekData {
    pub title: String,
    /// The lines to show.
    pub text: String,
    /// Line number (0-based) of the first line of `text` in its file.
    pub first_line: usize,
    /// Index within `text` of the line to emphasise.
    pub focus: usize,
    pub lang: Option<editor_syntax::Lang>,
}

/// Text in a small floating box next to a position.
#[derive(Clone, Debug, PartialEq)]
pub struct HoverBox {
    pub text: String,
    /// Char offset the hover belongs to (it closes when the mouse leaves its word).
    pub offset: usize,
}

#[derive(Clone, Debug, PartialEq)]
pub struct SignatureInfoView {
    pub label: String,
    /// Char range within `label` of the active parameter.
    pub active: Option<(usize, usize)>,
    pub documentation: String,
    pub index: usize,
    pub count: usize,
}

#[cfg(test)]
mod tests {
    use super::*;

    fn items() -> Vec<PickerItem> {
        ["Move Line Up", "Move Line Down", "Find", "Fold All", "Go to Line"]
            .iter()
            .enumerate()
            .map(|(i, l)| PickerItem { label: l.to_string(), detail: String::new(), data: PickerData::Custom(i) })
            .collect()
    }

    #[test]
    fn text_field_edits_and_keeps_one_line() {
        let mut f = TextField::new("abc");
        assert_eq!(f.caret(), 3);
        assert_eq!(f.key(Key::Backspace, Mods::NONE), FieldKey::Changed);
        assert!(f.insert_text("x\ny"));
        assert_eq!(f.text(), "abx y");
        assert_eq!(f.key(Key::Left, Mods::NONE), FieldKey::Handled);
        assert_eq!(f.key(Key::Enter, Mods::NONE), FieldKey::Enter { shift: false });
        assert_eq!(f.key(Key::Char('q'), Mods::ALT), FieldKey::Ignored);
        f.set_text("new\ntext");
        assert_eq!(f.text(), "new text");
        assert_eq!(f.key(Key::Char('a'), Mods::CTRL), FieldKey::Handled);
        assert_eq!(f.key(Key::Char('c'), Mods::CTRL), FieldKey::Clipboard("new text".into()));
    }

    #[test]
    fn text_field_scroll_follows_caret() {
        let mut f = TextField::new("0123456789abcdefghij");
        f.follow_caret(8);
        assert!(f.scroll_cells > 0 && f.caret() < f.scroll_cells + 8);
        f.key(Key::Home, Mods::NONE);
        f.follow_caret(8);
        assert_eq!(f.scroll_cells, 0);
    }

    #[test]
    fn picker_filters_ranks_and_chooses() {
        let mut p = Picker::new(PickerMode::Custom, "x", items());
        assert_eq!(p.filtered.len(), 5);
        p.text_input("mld");
        assert_eq!(p.filtered.len(), 1);
        assert!(matches!(p.key(Key::Enter, Mods::NONE, 5), PickerOutcome::Choose(PickerData::Custom(1))));
        let mut p = Picker::new(PickerMode::Custom, "x", items());
        p.key(Key::Down, Mods::NONE, 5);
        assert_eq!(p.selected, 1);
        p.key(Key::Up, Mods::NONE, 5);
        p.key(Key::Up, Mods::NONE, 5);
        assert_eq!(p.selected, 4);
        assert!(matches!(p.key(Key::Escape, Mods::NONE, 5), PickerOutcome::Close));
    }

    #[test]
    fn picker_scrolls_to_selection() {
        let mut p = Picker::new(PickerMode::Custom, "x", items());
        for _ in 0..4 {
            p.key(Key::Down, Mods::NONE, 2);
        }
        assert_eq!(p.selected, 4);
        assert_eq!(p.scroll, 3);
    }

    #[test]
    fn goto_mode_returns_the_typed_text() {
        let mut p = Picker::new(PickerMode::GotoLine, "Go to line", vec![]);
        p.text_input("12:3");
        match p.key(Key::Enter, Mods::NONE, 5) {
            PickerOutcome::Goto(t) => assert_eq!(t, "12:3"),
            _ => panic!(),
        }
    }

    #[test]
    fn completion_filters_by_typed_prefix_and_sorts() {
        let e = |l: &str, s: &str| CompletionEntry {
            label: l.into(),
            detail: String::new(),
            kind: 'f',
            insert_text: l.into(),
            filter_text: String::new(),
            sort_text: s.into(),
            replace: None,
            snippet: false,
        };
        let mut c = CompletionPopup::new(0, vec![e("println", "2"), e("print", "1"), e("format", "3")]);
        assert_eq!(c.shown.len(), 3);
        c.filter("pri");
        assert_eq!(c.shown.len(), 2);
        assert_eq!(c.current().unwrap().label, "print");
        c.filter("zzz");
        assert!(c.current().is_none());
    }

    #[test]
    fn find_widget_status_labels() {
        let mut w = FindWidget::new("a", false);
        let b = editor_core::Buffer::new("a b a");
        w.session.refresh(&b);
        assert_eq!(w.status(0), "1 of 2");
        w.session.set_query("zz");
        w.session.refresh(&b);
        assert_eq!(w.status(0), "No results");
        w.session.set_query("");
        w.session.refresh(&b);
        assert_eq!(w.status(0), "");
        w.toggle_regex();
        w.session.set_query("(");
        w.session.refresh(&b);
        assert!(!w.status(0).is_empty() && w.status(0) != "No results");
    }
}

/// The open peek panel (built from `PeekData`).
pub struct PeekBox {
    pub title: String,
    pub buf: editor_core::Buffer,
    pub hl: editor_syntax::Highlighter,
    pub first_line: usize,
    pub focus: usize,
}

// ---- context menu ---------------------------------------------------------------------------

/// What a context-menu row does.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum MenuCmd {
    Separator,
    Act(Action),
    /// Paste asks the host for the clipboard text.
    Paste,
}

#[derive(Clone, Debug)]
pub struct MenuItem {
    pub label: &'static str,
    /// Right-aligned key binding, e.g. `Ctrl+X`.
    pub keys: String,
    pub cmd: MenuCmd,
    pub enabled: bool,
}

impl MenuItem {
    pub fn is_separator(&self) -> bool {
        self.cmd == MenuCmd::Separator
    }
}

/// The right-click menu.
#[derive(Clone, Debug)]
pub struct ContextMenu {
    pub items: Vec<MenuItem>,
    /// Where it was opened (window pixels); the painted position is clamped to the window.
    pub x: f32,
    pub y: f32,
    pub selected: Option<usize>,
}

impl ContextMenu {
    fn usable(&self, i: usize) -> bool {
        self.items.get(i).is_some_and(|m| m.enabled && !m.is_separator())
    }

    /// Move the highlight to the next (`+1`) or previous (`-1`) usable row, wrapping.
    pub fn step(&mut self, dir: isize) {
        let n = self.items.len() as isize;
        if n == 0 {
            return;
        }
        let mut i = match self.selected {
            Some(i) => i as isize,
            None if dir > 0 => -1,
            None => n,
        };
        for _ in 0..n {
            i = (i + dir).rem_euclid(n);
            if self.usable(i as usize) {
                self.selected = Some(i as usize);
                return;
            }
        }
    }

    pub fn hover(&mut self, i: Option<usize>) {
        if let Some(i) = i.filter(|&i| self.usable(i)) {
            self.selected = Some(i);
        }
    }

    pub fn current(&self) -> Option<&MenuItem> {
        self.selected.filter(|&i| self.usable(i)).map(|i| &self.items[i])
    }
}

#[cfg(test)]
mod menu_tests {
    use super::*;

    fn item(label: &'static str, enabled: bool) -> MenuItem {
        MenuItem { label, keys: String::new(), cmd: MenuCmd::Paste, enabled }
    }

    fn sep() -> MenuItem {
        MenuItem { label: "", keys: String::new(), cmd: MenuCmd::Separator, enabled: true }
    }

    #[test]
    fn stepping_skips_separators_and_disabled_rows_and_wraps() {
        let mut m = ContextMenu { items: vec![item("a", true), sep(), item("b", false), item("c", true)], x: 0.0, y: 0.0, selected: None };
        m.step(1);
        assert_eq!(m.selected, Some(0));
        m.step(1);
        assert_eq!(m.selected, Some(3));
        m.step(1);
        assert_eq!(m.selected, Some(0), "wraps");
        m.step(-1);
        assert_eq!(m.selected, Some(3));
    }

    #[test]
    fn hover_ignores_unusable_rows() {
        let mut m = ContextMenu { items: vec![item("a", true), sep(), item("b", false)], x: 0.0, y: 0.0, selected: Some(0) };
        m.hover(Some(1));
        m.hover(Some(2));
        assert_eq!(m.selected, Some(0));
        assert_eq!(m.current().map(|i| i.label), Some("a"));
    }
}
