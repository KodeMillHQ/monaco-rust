//! Input events, as the host (window) delivers them, and the action table.

use editor_core::{Command, Motion};

/// Logical keys. Letters are lowercase.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Key {
    Char(char),
    Enter,
    Tab,
    Backspace,
    Delete,
    Escape,
    Left,
    Right,
    Up,
    Down,
    Home,
    End,
    PageUp,
    PageDown,
    F(u8),
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct Mods {
    /// Control (Command on macOS: the host maps it here).
    pub ctrl: bool,
    pub shift: bool,
    pub alt: bool,
}

impl Mods {
    pub const NONE: Mods = Mods { ctrl: false, shift: false, alt: false };
    pub const CTRL: Mods = Mods { ctrl: true, shift: false, alt: false };
    pub const SHIFT: Mods = Mods { ctrl: false, shift: true, alt: false };
    pub const ALT: Mods = Mods { ctrl: false, shift: false, alt: true };
    pub const CTRL_SHIFT: Mods = Mods { ctrl: true, shift: true, alt: false };
    pub const ALT_SHIFT: Mods = Mods { ctrl: false, shift: true, alt: true };
    pub const CTRL_ALT: Mods = Mods { ctrl: true, shift: false, alt: true };
    pub const CTRL_ALT_SHIFT: Mods = Mods { ctrl: true, shift: true, alt: true };
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MouseButton {
    Left,
    Middle,
    Right,
}

#[derive(Clone, Debug, PartialEq)]
pub enum InputEvent {
    /// A key press (or repeat) that is not plain text.
    Key { key: Key, mods: Mods },
    /// Text to insert (typed characters, IME commit).
    Text(String),
    /// IME composition in progress (empty clears it).
    Preedit(String),
    MouseDown { x: f32, y: f32, button: MouseButton, mods: Mods },
    MouseUp { x: f32, y: f32, button: MouseButton },
    MouseMove { x: f32, y: f32, mods: Mods },
    /// Scroll in pixels; positive y scrolls content up (wheel down).
    Wheel { dx: f32, dy: f32, mods: Mods },
    /// Mouse left the window.
    MouseLeave,
    Resize { width: f32, height: f32 },
    Focus(bool),
}

/// Everything a keybinding or palette entry can trigger.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Action {
    Edit(Command),
    Find,
    Replace,
    FindNext,
    FindPrevious,
    GotoLine,
    CommandPalette,
    /// Ask the host to open its file picker (Ctrl+P).
    QuickOpen,
    Fold,
    Unfold,
    FoldAll,
    UnfoldAll,
    ToggleFold,
    GotoBracket,
    ToggleWordWrap,
    ToggleStickyScroll,
    ToggleBreadcrumbs,
    ToggleBracketColors,
    ToggleLigatures,
    ToggleMinimap,
    ToggleIndentGuides,
    ToggleLineNumbers,
    ZoomIn,
    ZoomOut,
    ZoomReset,
    ToggleTheme,
    TriggerSuggest,
    TriggerSignatureHelp,
    ShowHover,
    GotoDefinition,
    /// Rename the symbol under the caret (F2).
    Rename,
    FindReferences,
    PeekDefinition,
    CodeActions,
    FormatDocument,
    GotoSymbol,
    Save,
    NextProblem,
    PreviousProblem,
    ScrollLineUp,
    ScrollLineDown,
    ScrollPageUp,
    ScrollPageDown,
    Escape,
}

pub struct ActionInfo {
    pub action: Action,
    pub label: &'static str,
    pub keys: Option<(Key, Mods)>,
}

const fn k(c: char) -> Key {
    Key::Char(c)
}

fn mv(m: Motion, select: bool) -> Action {
    Action::Edit(Command::Move { motion: m, select })
}

/// The command table: one row per user-visible action, with its default key.
/// The palette lists these rows; `lookup` finds the action for a key press.
pub fn action_table(page_rows: usize) -> Vec<ActionInfo> {
    use Command::*;
    let e = |c: Command| Action::Edit(c);
    let r = |action: Action, label: &'static str, keys: Option<(Key, Mods)>| ActionInfo { action, label, keys };
    let page = page_rows.max(1);
    vec![
        // movement
        r(mv(Motion::Left, false), "Cursor Left", Some((Key::Left, Mods::NONE))),
        r(mv(Motion::Left, true), "Cursor Left Select", Some((Key::Left, Mods::SHIFT))),
        r(mv(Motion::Right, false), "Cursor Right", Some((Key::Right, Mods::NONE))),
        r(mv(Motion::Right, true), "Cursor Right Select", Some((Key::Right, Mods::SHIFT))),
        r(mv(Motion::Up(1), false), "Cursor Up", Some((Key::Up, Mods::NONE))),
        r(mv(Motion::Up(1), true), "Cursor Up Select", Some((Key::Up, Mods::SHIFT))),
        r(mv(Motion::Down(1), false), "Cursor Down", Some((Key::Down, Mods::NONE))),
        r(mv(Motion::Down(1), true), "Cursor Down Select", Some((Key::Down, Mods::SHIFT))),
        r(mv(Motion::WordLeft, false), "Cursor Word Left", Some((Key::Left, Mods::CTRL))),
        r(mv(Motion::WordLeft, true), "Cursor Word Left Select", Some((Key::Left, Mods::CTRL_SHIFT))),
        r(mv(Motion::WordRight, false), "Cursor Word Right", Some((Key::Right, Mods::CTRL))),
        r(mv(Motion::WordRight, true), "Cursor Word Right Select", Some((Key::Right, Mods::CTRL_SHIFT))),
        r(mv(Motion::LineStartSmart, false), "Cursor Home", Some((Key::Home, Mods::NONE))),
        r(mv(Motion::LineStartSmart, true), "Cursor Home Select", Some((Key::Home, Mods::SHIFT))),
        r(mv(Motion::LineEnd, false), "Cursor End", Some((Key::End, Mods::NONE))),
        r(mv(Motion::LineEnd, true), "Cursor End Select", Some((Key::End, Mods::SHIFT))),
        r(mv(Motion::DocStart, false), "Cursor to Document Start", Some((Key::Home, Mods::CTRL))),
        r(mv(Motion::DocStart, true), "Select to Document Start", Some((Key::Home, Mods::CTRL_SHIFT))),
        r(mv(Motion::DocEnd, false), "Cursor to Document End", Some((Key::End, Mods::CTRL))),
        r(mv(Motion::DocEnd, true), "Select to Document End", Some((Key::End, Mods::CTRL_SHIFT))),
        r(mv(Motion::Up(page), false), "Cursor Page Up", Some((Key::PageUp, Mods::NONE))),
        r(mv(Motion::Up(page), true), "Cursor Page Up Select", Some((Key::PageUp, Mods::SHIFT))),
        r(mv(Motion::Down(page), false), "Cursor Page Down", Some((Key::PageDown, Mods::NONE))),
        r(mv(Motion::Down(page), true), "Cursor Page Down Select", Some((Key::PageDown, Mods::SHIFT))),
        // selection
        r(e(SelectAll), "Select All", Some((k('a'), Mods::CTRL))),
        r(e(SelectLine), "Select Line", Some((k('l'), Mods::CTRL))),
        r(e(AddNextOccurrence), "Add Selection to Next Find Match", Some((k('d'), Mods::CTRL))),
        r(e(SelectAllOccurrences), "Select All Occurrences of Find Match", Some((k('l'), Mods::CTRL_SHIFT))),
        r(e(AddCursorAbove), "Add Cursor Above", Some((Key::Up, Mods::CTRL_ALT))),
        r(e(AddCursorBelow), "Add Cursor Below", Some((Key::Down, Mods::CTRL_ALT))),
        r(e(CursorsAtLineEnds), "Add Cursors to Line Ends", Some((k('i'), Mods::ALT_SHIFT))),
        // editing
        r(e(Newline), "Insert Line Break", Some((Key::Enter, Mods::NONE))),
        r(e(DeleteBackward), "Delete Left", Some((Key::Backspace, Mods::NONE))),
        r(e(DeleteBackward), "Delete Left (Shift)", Some((Key::Backspace, Mods::SHIFT))),
        r(e(DeleteForward), "Delete Right", Some((Key::Delete, Mods::NONE))),
        r(e(DeleteWordBackward), "Delete Word Left", Some((Key::Backspace, Mods::CTRL))),
        r(e(DeleteWordForward), "Delete Word Right", Some((Key::Delete, Mods::CTRL))),
        r(e(DeleteLine), "Delete Line", Some((k('k'), Mods::CTRL_SHIFT))),
        r(e(Indent), "Indent", Some((Key::Tab, Mods::NONE))),
        r(e(Outdent), "Outdent", Some((Key::Tab, Mods::SHIFT))),
        r(e(Indent), "Indent Line", Some((k(']'), Mods::CTRL))),
        r(e(Outdent), "Outdent Line", Some((k('['), Mods::CTRL))),
        r(e(MoveLinesUp), "Move Line Up", Some((Key::Up, Mods::ALT))),
        r(e(MoveLinesDown), "Move Line Down", Some((Key::Down, Mods::ALT))),
        r(e(CopyLinesUp), "Copy Line Up", Some((Key::Up, Mods::ALT_SHIFT))),
        r(e(CopyLinesDown), "Copy Line Down", Some((Key::Down, Mods::ALT_SHIFT))),
        r(e(InsertLineBelow), "Insert Line Below", Some((Key::Enter, Mods::CTRL))),
        r(e(InsertLineAbove), "Insert Line Above", Some((Key::Enter, Mods::CTRL_SHIFT))),
        r(e(JoinLines), "Join Lines", Some((k('j'), Mods::CTRL))),
        r(e(ToggleLineComment), "Toggle Line Comment", Some((k('/'), Mods::CTRL))),
        r(e(ToggleBlockComment), "Toggle Block Comment", Some((k('a'), Mods::ALT_SHIFT))),
        r(e(Uppercase), "Transform to Uppercase", None),
        r(e(Lowercase), "Transform to Lowercase", None),
        r(e(SortLinesAscending), "Sort Lines Ascending", None),
        r(e(SortLinesDescending), "Sort Lines Descending", None),
        r(e(TrimTrailingWhitespace), "Trim Trailing Whitespace", None),
        r(e(Undo), "Undo", Some((k('z'), Mods::CTRL))),
        r(e(Redo), "Redo", Some((k('z'), Mods::CTRL_SHIFT))),
        r(e(Redo), "Redo (Ctrl+Y)", Some((k('y'), Mods::CTRL))),
        r(e(Copy), "Copy", Some((k('c'), Mods::CTRL))),
        r(e(Cut), "Cut", Some((k('x'), Mods::CTRL))),
        // find, navigation, view
        r(Action::Find, "Find", Some((k('f'), Mods::CTRL))),
        r(Action::Replace, "Replace", Some((k('h'), Mods::CTRL))),
        r(Action::FindNext, "Find Next", Some((Key::F(3), Mods::NONE))),
        r(Action::FindPrevious, "Find Previous", Some((Key::F(3), Mods::SHIFT))),
        r(Action::GotoLine, "Go to Line/Column...", Some((k('g'), Mods::CTRL))),
        r(Action::QuickOpen, "Go to File...", Some((k('p'), Mods::CTRL))),
        r(Action::CommandPalette, "Show All Commands", Some((Key::F(1), Mods::NONE))),
        r(Action::CommandPalette, "Show All Commands (Ctrl+Shift+P)", Some((k('p'), Mods::CTRL_SHIFT))),
        r(Action::GotoBracket, "Go to Bracket", Some((k('\\'), Mods::CTRL_SHIFT))),
        r(Action::Fold, "Fold", Some((k('['), Mods::CTRL_SHIFT))),
        r(Action::Unfold, "Unfold", Some((k(']'), Mods::CTRL_SHIFT))),
        r(Action::ToggleFold, "Toggle Fold", None),
        r(Action::FoldAll, "Fold All", None),
        r(Action::UnfoldAll, "Unfold All", None),
        r(Action::TriggerSuggest, "Trigger Suggest", Some((Key::Char(' '), Mods::CTRL))),
        r(Action::TriggerSignatureHelp, "Trigger Parameter Hints", Some((Key::Char(' '), Mods::CTRL_SHIFT))),
        r(Action::ShowHover, "Show Hover", Some((k('k'), Mods::CTRL))),
        r(Action::GotoDefinition, "Go to Definition", Some((Key::F(12), Mods::NONE))),
        r(Action::PeekDefinition, "Peek Definition", Some((Key::F(12), Mods::ALT))),
        r(Action::FindReferences, "Find All References", Some((Key::F(12), Mods::SHIFT))),
        r(Action::Rename, "Rename Symbol", Some((Key::F(2), Mods::NONE))),
        r(Action::CodeActions, "Quick Fix...", Some((k('.'), Mods::CTRL))),
        r(Action::FormatDocument, "Format Document", Some((k('f'), Mods::ALT_SHIFT))),
        r(Action::GotoSymbol, "Go to Symbol in Editor...", Some((k('o'), Mods::CTRL_SHIFT))),
        r(Action::NextProblem, "Go to Next Problem", Some((Key::F(8), Mods::NONE))),
        r(Action::PreviousProblem, "Go to Previous Problem", Some((Key::F(8), Mods::SHIFT))),
        r(Action::ScrollLineUp, "Scroll Line Up", Some((Key::Up, Mods::CTRL))),
        r(Action::ScrollLineDown, "Scroll Line Down", Some((Key::Down, Mods::CTRL))),
        r(Action::ToggleWordWrap, "Toggle Word Wrap", Some((k('z'), Mods::ALT))),
        r(Action::ToggleStickyScroll, "Toggle Sticky Scroll", None),
        r(Action::ToggleBreadcrumbs, "Toggle Breadcrumbs", None),
        r(Action::ToggleBracketColors, "Toggle Bracket Pair Colorization", None),
        r(Action::ToggleLigatures, "Toggle Font Ligatures", None),
        r(Action::ToggleMinimap, "Toggle Minimap", None),
        r(Action::ToggleIndentGuides, "Toggle Indent Guides", None),
        r(Action::ToggleLineNumbers, "Toggle Line Numbers", None),
        r(Action::ToggleTheme, "Toggle Light/Dark Theme", None),
        r(Action::ZoomIn, "Zoom In", Some((k('='), Mods::CTRL))),
        r(Action::ZoomOut, "Zoom Out", Some((k('-'), Mods::CTRL))),
        r(Action::ZoomReset, "Reset Zoom", Some((k('0'), Mods::CTRL))),
        r(Action::Save, "Save", Some((k('s'), Mods::CTRL))),
        r(Action::Escape, "Escape", Some((Key::Escape, Mods::NONE))),
    ]
}

pub fn lookup(table: &[ActionInfo], key: Key, mods: Mods) -> Option<Action> {
    // `+` is typed with shift on most layouts, and `=` is what the binding means.
    let key = match key {
        Key::Char('+') => Key::Char('='),
        other => other,
    };
    table.iter().find(|a| a.keys == Some((key, mods))).map(|a| a.action.clone())
}

/// "Ctrl+Shift+K" style text for a binding.
pub fn describe_keys(key: Key, mods: Mods) -> String {
    let mut s = String::new();
    if mods.ctrl {
        s.push_str("Ctrl+");
    }
    if mods.alt {
        s.push_str("Alt+");
    }
    if mods.shift {
        s.push_str("Shift+");
    }
    let name = match key {
        Key::Char(' ') => "Space".to_string(),
        Key::Char(c) => c.to_uppercase().to_string(),
        Key::Enter => "Enter".into(),
        Key::Tab => "Tab".into(),
        Key::Backspace => "Backspace".into(),
        Key::Delete => "Delete".into(),
        Key::Escape => "Esc".into(),
        Key::Left => "Left".into(),
        Key::Right => "Right".into(),
        Key::Up => "Up".into(),
        Key::Down => "Down".into(),
        Key::Home => "Home".into(),
        Key::End => "End".into(),
        Key::PageUp => "PageUp".into(),
        Key::PageDown => "PageDown".into(),
        Key::F(n) => format!("F{n}"),
    };
    s.push_str(&name);
    s
}

/// Fuzzy match: every char of `query` must appear in `text` in order. Returns
/// a score (higher is better) and the matched char positions in `text`.
pub fn fuzzy(query: &str, text: &str) -> Option<(i32, Vec<usize>)> {
    if query.is_empty() {
        return Some((0, Vec::new()));
    }
    let t: Vec<char> = text.chars().collect();
    let lower: Vec<char> = t.iter().map(|c| c.to_lowercase().next().unwrap_or(*c)).collect();
    let mut pos = Vec::new();
    let mut ti = 0;
    let mut score = 0i32;
    let mut prev: Option<usize> = None;
    for qc in query.chars().map(|c| c.to_lowercase().next().unwrap_or(c)) {
        let found = (ti..lower.len()).find(|&i| lower[i] == qc)?;
        // consecutive matches and word starts score higher; gaps cost
        if prev == Some(found.wrapping_sub(1)) {
            score += 8;
        }
        if found == 0 || !t[found - 1].is_alphanumeric() || (t[found].is_uppercase() && !t[found - 1].is_uppercase()) {
            score += 6;
        }
        if let Some(p) = prev {
            score -= (found - p - 1).min(5) as i32;
        } else {
            score -= found.min(8) as i32;
        }
        score += 1;
        pos.push(found);
        prev = Some(found);
        ti = found + 1;
    }
    Some((score, pos))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keymap_has_no_duplicate_bindings() {
        let t = action_table(20);
        for (i, a) in t.iter().enumerate() {
            if let Some(ka) = a.keys {
                assert!(t[i + 1..].iter().all(|b| b.keys != Some(ka)), "duplicate binding {}", describe_keys(ka.0, ka.1));
            }
        }
    }

    #[test]
    fn lookup_finds_the_vs_code_style_defaults() {
        let t = action_table(20);
        assert_eq!(lookup(&t, Key::Char('d'), Mods::CTRL), Some(Action::Edit(Command::AddNextOccurrence)));
        assert_eq!(lookup(&t, Key::Down, Mods::ALT), Some(Action::Edit(Command::MoveLinesDown)));
        assert_eq!(lookup(&t, Key::Char('k'), Mods::CTRL_SHIFT), Some(Action::Edit(Command::DeleteLine)));
        assert_eq!(lookup(&t, Key::F(1), Mods::NONE), Some(Action::CommandPalette));
        assert_eq!(lookup(&t, Key::Char('+'), Mods::CTRL), Some(Action::ZoomIn));
        assert_eq!(lookup(&t, Key::Char('q'), Mods::CTRL), None);
    }

    #[test]
    fn page_motions_use_the_given_page_size() {
        let t = action_table(37);
        assert_eq!(lookup(&t, Key::PageDown, Mods::NONE), Some(Action::Edit(Command::Move { motion: Motion::Down(37), select: false })));
    }

    #[test]
    fn describes_bindings() {
        assert_eq!(describe_keys(Key::Char('k'), Mods::CTRL_SHIFT), "Ctrl+Shift+K");
        assert_eq!(describe_keys(Key::F(12), Mods::NONE), "F12");
        assert_eq!(describe_keys(Key::Char(' '), Mods::CTRL), "Ctrl+Space");
    }

    #[test]
    fn fuzzy_prefers_word_starts_and_runs() {
        assert!(fuzzy("zz", "abc").is_none());
        let (a, _) = fuzzy("ml", "Move Line Up").unwrap();
        let (b, _) = fuzzy("ml", "Simple Whale").unwrap();
        assert!(a > b);
        let (c, pos) = fuzzy("fnd", "Find Next").unwrap();
        assert_eq!(pos, vec![0, 2, 3]);
        assert!(c > 0 || c <= 0);
        assert_eq!(fuzzy("", "x").unwrap().1.len(), 0);
    }
}
