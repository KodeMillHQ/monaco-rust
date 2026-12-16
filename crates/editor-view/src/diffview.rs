//! A diff viewer/editor: side-by-side or inline, synchronized scrolling,
//! collapsible unchanged regions, next/previous change navigation. Text can be
//! selected and copied on both sides; the modified side is editable on request
//! and every hunk can be reverted to the original.

use crate::frame::{Color, Frame, Rect};
use crate::glyphs::GlyphCache;
use crate::input::{Action, InputEvent, Key, Mods, MouseButton, action_table, lookup};
use crate::view::ViewEvent;
use crate::paint::{fit, spans_runs, text_cells, Canvas};
use crate::theme::Theme;
use editor_core::{Buffer, Command, Edit, EditKind, Editor, Selection, SelectionSet};
use editor_diff::{
    Diff, DiffOptions, FoldRow, InlineKind, RowKind, fold_unchanged, inline_rows, line_count, side_by_side_rows,
};
use editor_syntax::{Highlighter, Lang};
use std::collections::{HashMap, HashSet};
use unicode_width::UnicodeWidthChar;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DiffMode {
    SideBySide,
    Inline,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum DKind {
    Equal,
    Added,
    Removed,
    Changed,
    /// A collapsed run of unchanged rows.
    Folded,
}

/// One displayed row.
#[derive(Clone, Copy, Debug)]
struct DRow {
    kind: DKind,
    /// Original line shown on this row.
    left: Option<usize>,
    /// Modified line shown on this row.
    right: Option<usize>,
    hunk: Option<usize>,
    /// For `Folded`: hidden row count and where the run starts in the full list.
    hidden: usize,
    full_start: usize,
}

impl FoldRow for DRow {
    fn is_change(&self) -> bool {
        !matches!(self.kind, DKind::Equal | DKind::Folded)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Button {
    Side,
    Inline,
    Collapse,
    Prev,
    Next,
}

const TAB: usize = 4;
const CONTEXT: usize = 3;

pub struct DiffView {
    pub glyphs: GlyphCache,
    pub theme: Theme,
    scale: f32,
    font_pt: f32,
    width: f32,
    height: f32,
    ed_o: Editor,
    ed_m: Editor,
    original_text: String,
    modified_text: String,
    n_original: usize,
    n_modified: usize,
    hl_original: Highlighter,
    hl_modified: Highlighter,
    names: (String, String),
    diff: Diff,
    ignore_whitespace: bool,
    mode: DiffMode,
    collapse: bool,
    expanded: HashSet<usize>,
    rows: Vec<DRow>,
    hunk_first_row: Vec<usize>,
    inner_original: HashMap<usize, Vec<(usize, usize)>>,
    inner_modified: HashMap<usize, Vec<(usize, usize)>>,
    current: Option<usize>,
    max_cols: usize,
    scroll_x: f32,
    scroll_y: f32,
    mouse: Option<(f32, f32)>,
    dragging_bar: bool,
    pub show_header: bool,
    editable: bool,
    /// Does a pane hold the caret (arrow keys move it) rather than scroll?
    caret_on: bool,
    /// Which pane holds the caret: the original (left) or the modified side.
    active_original: bool,
    drag_anchor: Option<(bool, usize)>,
    /// Keep the unchanged run around this modified line open while editing.
    keep_open_line: Option<usize>,
    events: Vec<ViewEvent>,
}

struct Layout {
    header: Rect,
    body: Rect,
    vbar: Rect,
    cell_w: f32,
    line_h: f32,
}

/// Number-column width in cells for a document with `lines` lines.
fn digits(lines: usize) -> usize {
    lines.max(1).to_string().len().max(3)
}

impl DiffView {
    pub fn new(original: &str, modified: &str, scale: f32, width: f32, height: f32) -> Self {
        let font_pt = 14.0;
        let mut v = Self {
            glyphs: GlyphCache::new(None, (font_pt * scale).round()),
            theme: Theme::dark(),
            scale,
            font_pt,
            width,
            height,
            ed_o: Editor::new(original),
            ed_m: Editor::new(modified),
            original_text: original.to_string(),
            modified_text: modified.to_string(),
            n_original: line_count(original),
            n_modified: line_count(modified),
            hl_original: Highlighter::plain(),
            hl_modified: Highlighter::plain(),
            names: ("Original".into(), "Modified".into()),
            diff: Diff::default(),
            ignore_whitespace: false,
            mode: DiffMode::SideBySide,
            collapse: false,
            expanded: HashSet::new(),
            rows: Vec::new(),
            hunk_first_row: Vec::new(),
            inner_original: HashMap::new(),
            inner_modified: HashMap::new(),
            current: None,
            max_cols: 0,
            scroll_x: 0.0,
            scroll_y: 0.0,
            mouse: None,
            dragging_bar: false,
            show_header: true,
            editable: false,
            caret_on: false,
            active_original: false,
            drag_anchor: None,
            keep_open_line: None,
            events: Vec::new(),
        };
        v.max_cols = longest_line(v.ed_o.buffer()).max(longest_line(v.ed_m.buffer()));
        v.recompute();
        v
    }

    // ---- setup ---------------------------------------------------------------

    pub fn set_names(&mut self, original: &str, modified: &str) {
        self.names = (original.to_string(), modified.to_string());
    }

    pub fn set_language(&mut self, lang: Option<Lang>) {
        let make = |buf: &Buffer| {
            lang.map_or_else(Highlighter::plain, |l| {
                let mut h = Highlighter::new(l);
                h.reparse_full(buf);
                h
            })
        };
        self.hl_original = make(self.ed_o.buffer());
        self.hl_modified = make(self.ed_m.buffer());
    }

    pub fn set_theme(&mut self, theme: Theme) {
        self.theme = theme;
    }

    pub fn set_size(&mut self, width: f32, height: f32) {
        self.width = width;
        self.height = height;
        self.clamp();
    }

    pub fn set_scale(&mut self, scale: f32) {
        self.scale = scale;
        self.glyphs.set_font_size((self.font_pt * scale).round());
        self.clamp();
    }

    pub fn mode(&self) -> DiffMode {
        self.mode
    }

    pub fn set_mode(&mut self, mode: DiffMode) {
        if self.mode != mode {
            self.mode = mode;
            self.keep_open_line = None;
            self.expanded.clear();
            self.rebuild_rows();
            self.clamp();
        }
    }

    pub fn collapsing(&self) -> bool {
        self.collapse
    }

    /// Hide long runs of unchanged lines (keeping a few lines of context).
    pub fn set_collapse_unchanged(&mut self, on: bool) {
        if self.collapse != on {
            self.collapse = on;
            self.keep_open_line = None;
            self.expanded.clear();
            self.rebuild_rows();
            self.clamp();
        }
    }

    pub fn set_ignore_trim_whitespace(&mut self, on: bool) {
        if self.ignore_whitespace != on {
            self.ignore_whitespace = on;
            self.current = None;
            self.recompute();
            self.clamp();
        }
    }

    pub fn hunk_count(&self) -> usize {
        self.diff.hunks.len()
    }

    pub fn current_hunk(&self) -> Option<usize> {
        self.current
    }

    pub fn row_count(&self) -> usize {
        self.rows.len()
    }

    pub fn scroll_y(&self) -> f32 {
        self.scroll_y
    }

    // ---- editing ------------------------------------------------------------------

    /// Allow editing the modified side. The caret starts at the top of it.
    pub fn set_editable(&mut self, on: bool) {
        self.editable = on;
        self.caret_on = on;
        self.active_original = false;
        if !on {
            self.keep_open_line = None;
        }
    }

    pub fn is_editable(&self) -> bool {
        self.editable
    }

    /// Current text of the modified side.
    pub fn modified_text(&self) -> &str {
        &self.modified_text
    }

    pub fn original_text(&self) -> &str {
        &self.original_text
    }

    /// Requests for the host (clipboard, save, text changes).
    pub fn drain_events(&mut self) -> Vec<ViewEvent> {
        std::mem::take(&mut self.events)
    }

    /// Answer to `ViewEvent::RequestPaste`.
    pub fn paste(&mut self, text: &str) {
        if self.editable && !self.active_original {
            self.edit_modified(Command::Paste(text.to_string()));
        }
    }

    /// Text selected in the active pane (what Ctrl+C copies).
    pub fn selected_text(&self) -> String {
        let ed = if self.active_original { &self.ed_o } else { &self.ed_m };
        let s = ed.selections().primary();
        ed.buffer().slice_to_string(s.start()..s.end())
    }

    fn edit_modified(&mut self, cmd: Command) {
        let out = self.ed_m.execute(cmd);
        if let Some(t) = out.clipboard {
            self.events.push(ViewEvent::SetClipboard(t));
        }
        self.after_modified_change();
    }

    /// Bring text, highlighting, diff and rows up to date after an edit.
    fn after_modified_change(&mut self) {
        let changed = !self.ed_m.doc.take_changes().is_empty();
        if changed {
            self.modified_text = self.ed_m.text();
            self.n_modified = line_count(&self.modified_text);
            self.hl_modified.reparse_full(self.ed_m.buffer());
            self.max_cols = self.max_cols.max(longest_line(self.ed_m.buffer()));
            let caret_line = self.ed_m.buffer().offset_to_position(self.ed_m.selections().primary().head).line;
            self.keep_open_line = self.collapse.then_some(caret_line);
            self.current = None;
            self.recompute();
            self.events.push(ViewEvent::TextChanged);
        }
        self.reveal_caret();
    }

    /// Replace the modified lines of hunk `h` with the original ones.
    pub fn revert_hunk(&mut self, h: usize) {
        if !self.editable {
            return;
        }
        let Some(hunk) = self.diff.hunks.get(h).cloned() else { return };
        let o = self.ed_o.buffer();
        let m = self.ed_m.buffer();
        let lines_text = |b: &Buffer, r: &std::ops::Range<usize>| -> String {
            if r.is_empty() {
                return String::new();
            }
            b.slice_to_string(b.line_start(r.start)..b.line_end_with_break(r.end - 1))
        };
        let mut insert = lines_text(o, &hunk.original);
        let (start, mut end) = if hunk.modified.is_empty() {
            let at = if hunk.modified.start >= m.len_lines() { m.len_chars() } else { m.line_start(hunk.modified.start) };
            (at, at)
        } else {
            (m.line_start(hunk.modified.start), m.line_end_with_break(hunk.modified.end - 1))
        };
        // appending after a last line without a break needs one first
        let ends_without_break = m.len_chars() > 0 && m.char_at(m.len_chars() - 1) != Some('\n');
        if start == m.len_chars() && ends_without_break && !insert.is_empty() {
            insert = format!("\n{}", insert.trim_end_matches(['\n', '\r']));
        }
        if end > m.len_chars() {
            end = m.len_chars();
        }
        let sel = SelectionSet::single(Selection::caret(start + insert.chars().count().min(usize::MAX / 2)));
        let _ = self.ed_m.doc.apply(vec![Edit::replace(start, end, insert)], Some(sel), EditKind::Other);
        self.after_modified_change();
    }

    fn reveal_caret(&mut self) {
        if !self.caret_on {
            return;
        }
        let l = self.layout();
        let (ed, original) = if self.active_original { (&self.ed_o, true) } else { (&self.ed_m, false) };
        let buf = ed.buffer();
        let head = ed.selections().primary().head;
        let pos = buf.offset_to_position(head);
        let row = self.rows.iter().position(|r| {
            r.kind != DKind::Folded
                && if original { r.left == Some(pos.line) && (self.mode == DiffMode::SideBySide || r.kind == DKind::Removed || r.kind == DKind::Equal) } else { r.right == Some(pos.line) && !(self.mode == DiffMode::Inline && r.kind == DKind::Removed) }
        });
        if let Some(row) = row {
            let (top, bottom) = (row as f32 * l.line_h, (row + 1) as f32 * l.line_h);
            if top < self.scroll_y {
                self.scroll_y = top;
            } else if bottom > self.scroll_y + l.body.h {
                self.scroll_y = bottom - l.body.h;
            }
        }
        let vis = buf.visual_column(pos.line, pos.col, TAB) as f32 * l.cell_w;
        let room = self.text_pane_widths(&l).0 - (8.0 * self.scale).round();
        if vis < self.scroll_x {
            self.scroll_x = (vis - 3.0 * l.cell_w).max(0.0);
        } else if vis + l.cell_w > self.scroll_x + room {
            self.scroll_x = vis + 4.0 * l.cell_w - room;
        }
        self.clamp();
    }

    /// `(original pane?, gutter, text)` rectangles of the panes.
    fn text_rects(&self, l: &Layout) -> Vec<(Option<bool>, Rect, Rect)> {
        let (_, panes) = self.text_pane_widths(l);
        match self.mode {
            DiffMode::SideBySide => panes
                .iter()
                .enumerate()
                .map(|(i, pane)| {
                    let n = digits(if i == 0 { self.n_original } else { self.n_modified });
                    let g_w = self.gutter_w(l.cell_w, &[n]);
                    (Some(i == 0), Rect::new(pane.x, pane.y, g_w, pane.h), Rect::new(pane.x + g_w, pane.y, pane.w - g_w, pane.h))
                })
                .collect(),
            DiffMode::Inline => {
                let g_w = self.gutter_w(l.cell_w, &[digits(self.n_original), digits(self.n_modified)]) + l.cell_w * 2.0;
                let pane = panes[0];
                vec![(None, Rect::new(pane.x, pane.y, g_w, pane.h), Rect::new(pane.x + g_w, pane.y, pane.w - g_w, pane.h))]
            }
        }
    }

    /// `(is original, char offset)` under a pixel of the text area.
    fn hit(&self, l: &Layout, x: f32, y: f32) -> Option<(bool, usize)> {
        if !l.body.contains(x, y) {
            return None;
        }
        let row = ((y - l.body.y + self.scroll_y) / l.line_h).floor() as usize;
        let r = self.rows.get(row)?;
        if r.kind == DKind::Folded {
            return None;
        }
        let rects = self.text_rects(l);
        let (original, line, text) = match self.mode {
            DiffMode::SideBySide => {
                let original = x < rects[0].2.right() + 1.0 && x < rects[1].1.x;
                let line = if original { r.left } else { r.right }?;
                (original, line, rects[usize::from(!original)].2)
            }
            DiffMode::Inline => {
                let original = r.kind == DKind::Removed;
                (original, if original { r.left } else { r.right }?, rects[0].2)
            }
        };
        if x < text.x {
            return None;
        }
        let buf = if original { self.ed_o.buffer() } else { self.ed_m.buffer() };
        let vis = ((x - (text.x + (8.0 * self.scale).round() - self.scroll_x)) / l.cell_w + 0.5).floor().max(0.0) as usize;
        Some((original, buf.line_start(line) + buf.col_for_visual(line, vis, TAB)))
    }

    fn place_caret(&mut self, original: bool, offset: usize, extend: bool) {
        self.caret_on = true;
        self.active_original = original;
        let ed = if original { &mut self.ed_o } else { &mut self.ed_m };
        let sel = if extend { Selection::new(ed.selections().primary().anchor, offset) } else { Selection::caret(offset) };
        ed.set_selections(SelectionSet::single(sel));
    }

    /// Keys that act on the caret/selection. `None` = not handled here.
    fn edit_key(&mut self, key: Key, mods: Mods) -> Option<bool> {
        if !self.caret_on {
            return None;
        }
        if key == Key::Escape && mods == Mods::NONE && !self.editable {
            self.caret_on = false;
            return Some(true);
        }
        if mods == Mods::CTRL && key == Key::Char('v') {
            if self.editable && !self.active_original {
                self.events.push(ViewEvent::RequestPaste);
            }
            return Some(true);
        }
        if mods == Mods::CTRL && key == Key::Char('s') {
            if self.editable {
                self.events.push(ViewEvent::Save);
            }
            return Some(true);
        }
        let table = action_table(self.page_rows() as usize);
        let Some(Action::Edit(cmd)) = lookup(&table, key, mods) else { return None };
        let read_only_ok = matches!(cmd, Command::Move { .. } | Command::SelectAll | Command::SelectLine | Command::Copy);
        if self.active_original || !self.editable {
            if !read_only_ok {
                return Some(false);
            }
            let ed = if self.active_original { &mut self.ed_o } else { &mut self.ed_m };
            let out = ed.execute(cmd);
            if let Some(t) = out.clipboard {
                self.events.push(ViewEvent::SetClipboard(t));
            }
            self.reveal_caret();
        } else {
            self.edit_modified(cmd);
        }
        Some(true)
    }

    // ---- model -----------------------------------------------------------------

    fn recompute(&mut self) {
        let opts = DiffOptions { ignore_trim_whitespace: self.ignore_whitespace, ..DiffOptions::default() };
        self.diff = editor_diff::diff(&self.original_text, &self.modified_text, &opts);
        self.inner_original.clear();
        self.inner_modified.clear();
        for h in &self.diff.hunks {
            for c in &h.inner {
                self.inner_original.entry(c.original.line).or_default().push((c.original.start_col, c.original.end_col));
                self.inner_modified.entry(c.modified.line).or_default().push((c.modified.start_col, c.modified.end_col));
            }
        }
        self.expanded.clear();
        self.rebuild_rows();
    }

    fn hunk_of(&self, left: Option<usize>, right: Option<usize>) -> Option<usize> {
        let hs = &self.diff.hunks;
        if let Some(r) = right {
            let i = hs.partition_point(|h| h.modified.end <= r);
            if hs.get(i).is_some_and(|h| h.modified.contains(&r)) {
                return Some(i);
            }
        }
        if let Some(l) = left {
            let i = hs.partition_point(|h| h.original.end <= l);
            if hs.get(i).is_some_and(|h| h.original.contains(&l)) {
                return Some(i);
            }
        }
        None
    }

    fn rebuild_rows(&mut self) {
        let n_o = self.n_original;
        let n_m = self.n_modified;
        let mut full: Vec<DRow> = Vec::new();
        let row = |kind, left, right, hunk| DRow { kind, left, right, hunk, hidden: 0, full_start: 0 };
        match self.mode {
            DiffMode::SideBySide => {
                for r in side_by_side_rows(&self.diff, n_o, n_m) {
                    let kind = match r.kind {
                        RowKind::Equal => DKind::Equal,
                        RowKind::Added => DKind::Added,
                        RowKind::Removed => DKind::Removed,
                        RowKind::Changed => DKind::Changed,
                    };
                    let hunk = (kind != DKind::Equal).then(|| self.hunk_of(r.left, r.right)).flatten();
                    full.push(row(kind, r.left, r.right, hunk));
                }
            }
            DiffMode::Inline => {
                // Context rows only carry the modified index; recover the original one.
                let (mut o, mut m) = (0usize, 0usize);
                for r in inline_rows(&self.diff, n_o, n_m) {
                    match r.kind {
                        InlineKind::Context => {
                            let hunk = None;
                            full.push(row(DKind::Equal, Some(o), Some(r.line), hunk));
                            o += 1;
                            m = r.line + 1;
                        }
                        InlineKind::Removed => {
                            full.push(row(DKind::Removed, Some(r.line), None, self.hunk_of(Some(r.line), None)));
                            o = r.line + 1;
                        }
                        InlineKind::Added => {
                            full.push(row(DKind::Added, None, Some(r.line), self.hunk_of(None, Some(r.line))));
                            m = r.line + 1;
                        }
                    }
                }
                let _ = m;
            }
        }
        // collapse
        let mut ranges = if self.collapse { fold_unchanged(&full, CONTEXT) } else { Vec::new() };
        if let Some(line) = self.keep_open_line {
            // the run holding the caret stays open while it is being edited
            let hit = |r: &std::ops::Range<usize>| full[r.clone()].iter().any(|d| d.right.is_some_and(|m| m + 1 >= line && m <= line + 1));
            ranges.retain(|r| !hit(r));
        }
        let mut rows = Vec::with_capacity(full.len());
        let mut at = 0;
        for r in ranges {
            rows.extend_from_slice(&full[at..r.start]);
            if self.expanded.contains(&r.start) {
                rows.extend_from_slice(&full[r.clone()]);
            } else {
                rows.push(DRow { kind: DKind::Folded, left: None, right: None, hunk: None, hidden: r.len(), full_start: r.start });
            }
            at = r.end;
        }
        rows.extend_from_slice(&full[at..]);
        self.rows = rows;
        self.hunk_first_row = vec![usize::MAX; self.diff.hunks.len()];
        for (i, r) in self.rows.iter().enumerate() {
            if let Some(h) = r.hunk {
                if self.hunk_first_row[h] == usize::MAX {
                    self.hunk_first_row[h] = i;
                }
            }
        }
    }

    // ---- layout -----------------------------------------------------------------

    fn layout(&self) -> Layout {
        let m = self.glyphs.metrics();
        let header_h = if self.show_header { (m.line_height * 1.6).round() } else { 0.0 };
        let vbar_w = (12.0 * self.scale).round();
        Layout {
            header: Rect::new(0.0, 0.0, self.width, header_h),
            body: Rect::new(0.0, header_h, self.width - vbar_w, (self.height - header_h).max(1.0)),
            vbar: Rect::new(self.width - vbar_w, header_h, vbar_w, (self.height - header_h).max(1.0)),
            cell_w: m.cell_width,
            line_h: m.line_height,
        }
    }

    fn gutter_w(&self, cell_w: f32, number_cols: &[usize]) -> f32 {
        let s = self.scale;
        (10.0 * s).round() + number_cols.iter().map(|&d| d as f32 * cell_w + (8.0 * s).round()).sum::<f32>() + (6.0 * s).round()
    }

    fn max_scroll_y(&self, l: &Layout) -> f32 {
        (self.rows.len() as f32 - 1.0).max(0.0) * l.line_h
    }

    fn max_scroll_x(&self, l: &Layout) -> f32 {
        let pane_text_w = self.text_pane_widths(l).0;
        ((self.max_cols as f32 + 4.0) * l.cell_w + (8.0 * self.scale).round() - pane_text_w).max(0.0)
    }

    /// (text width of the narrowest text pane, panes).
    fn text_pane_widths(&self, l: &Layout) -> (f32, Vec<Rect>) {
        match self.mode {
            DiffMode::SideBySide => {
                let half = (l.body.w / 2.0).floor();
                let left = Rect::new(0.0, l.body.y, half, l.body.h);
                let right = Rect::new(half + 1.0, l.body.y, l.body.w - half - 1.0, l.body.h);
                let gl = self.gutter_w(l.cell_w, &[digits(self.n_original)]);
                let gr = self.gutter_w(l.cell_w, &[digits(self.n_modified)]);
                ((left.w - gl).min(right.w - gr).max(1.0), vec![left, right])
            }
            DiffMode::Inline => {
                let g = self.gutter_w(
                    l.cell_w,
                    &[digits(self.n_original), digits(self.n_modified)],
                ) + l.cell_w * 2.0;
                ((l.body.w - g).max(1.0), vec![l.body])
            }
        }
    }

    fn clamp(&mut self) {
        let l = self.layout();
        self.scroll_y = self.scroll_y.clamp(0.0, self.max_scroll_y(&l));
        self.scroll_x = self.scroll_x.clamp(0.0, self.max_scroll_x(&l));
    }

    fn page_rows(&self) -> f32 {
        let l = self.layout();
        ((l.body.h / l.line_h).floor() - 1.0).max(1.0)
    }

    // ---- navigation ---------------------------------------------------------------

    fn goto_hunk(&mut self, h: usize) {
        self.current = Some(h);
        let row = self.hunk_first_row[h];
        if row != usize::MAX {
            let l = self.layout();
            let target = (row as f32 - ((l.body.h / l.line_h) / 3.0).floor()).max(0.0) * l.line_h;
            self.scroll_y = target;
            self.clamp();
        }
    }

    /// Jump to the next change (F7), wrapping around.
    pub fn next_change(&mut self) {
        let n = self.diff.hunks.len();
        if n > 0 {
            self.goto_hunk(self.current.map_or(0, |c| (c + 1) % n));
        }
    }

    /// Jump to the previous change (Shift+F7), wrapping around.
    pub fn prev_change(&mut self) {
        let n = self.diff.hunks.len();
        if n > 0 {
            self.goto_hunk(self.current.map_or(n - 1, |c| (c + n - 1) % n));
        }
    }

    // ---- input -------------------------------------------------------------------

    /// Feed an input event; returns true if the view changed.
    pub fn handle(&mut self, ev: InputEvent) -> bool {
        let l = self.layout();
        match ev {
            InputEvent::Resize { width, height } => {
                self.set_size(width, height);
            }
            InputEvent::Wheel { dx, dy, mods } => {
                let (dx, dy) = if mods.shift && dx == 0.0 { (dy, 0.0) } else { (dx, dy) };
                self.scroll_y += dy;
                self.scroll_x += dx;
                self.clamp();
            }
            InputEvent::MouseMove { x, y, .. } => {
                self.mouse = Some((x, y));
                if self.dragging_bar {
                    self.scroll_to_bar(&l, y);
                }
                if let Some((pane, _)) = self.drag_anchor {
                    if let Some((original, off)) = self.hit(&l, x, y.clamp(l.body.y, l.body.bottom() - 1.0)) {
                        if original == pane {
                            self.place_caret(original, off, true);
                        }
                    }
                }
            }
            InputEvent::Text(t) => {
                if self.caret_on && self.editable && !self.active_original {
                    self.edit_modified(Command::Type(t));
                } else {
                    return false;
                }
            }
            InputEvent::MouseLeave => self.mouse = None,
            InputEvent::MouseUp { .. } => {
                self.dragging_bar = false;
                self.drag_anchor = None;
            }
            InputEvent::MouseDown { x, y, button: MouseButton::Left, .. } => self.click(&l, x, y),
            InputEvent::Key { key, mods } => return self.key(key, mods),
            _ => return false,
        }
        true
    }

    /// The hunk whose revert button sits under `x` on display row `row`.
    fn revert_hit(&self, l: &Layout, x: f32, row: usize) -> Option<usize> {
        let r = self.rows.get(row)?;
        let h = r.hunk?;
        if self.hunk_first_row.get(h) != Some(&row) {
            return None;
        }
        let (_, gutter, _) = self.text_rects(l).into_iter().nth(1)?;
        (x >= gutter.right() - l.cell_w * 2.0 && x < gutter.right()).then_some(h)
    }

    fn scroll_to_bar(&mut self, l: &Layout, y: f32) {
        let (track, thumb) = self.bar_metrics(l);
        let range = (track - thumb).max(1.0);
        let frac = ((y - l.vbar.y - thumb / 2.0) / range).clamp(0.0, 1.0);
        self.scroll_y = frac * self.max_scroll_y(l);
        self.clamp();
    }

    fn click(&mut self, l: &Layout, x: f32, y: f32) {
        if l.header.contains(x, y) {
            if let Some((b, _)) = self.header_buttons(l).into_iter().find(|(_, r)| r.contains(x, y)) {
                match b {
                    Button::Side => self.set_mode(DiffMode::SideBySide),
                    Button::Inline => self.set_mode(DiffMode::Inline),
                    Button::Collapse => self.set_collapse_unchanged(!self.collapse),
                    Button::Prev => self.prev_change(),
                    Button::Next => self.next_change(),
                }
            }
            return;
        }
        if l.vbar.contains(x, y) {
            self.dragging_bar = true;
            self.scroll_to_bar(l, y);
            return;
        }
        if l.body.contains(x, y) {
            let row = ((y - l.body.y + self.scroll_y) / l.line_h).floor() as usize;
            if self.editable && self.mode == DiffMode::SideBySide {
                if let Some(h) = self.revert_hit(l, x, row) {
                    self.revert_hunk(h);
                    return;
                }
            }
            if let Some((original, off)) = self.hit(l, x, y) {
                self.place_caret(original, off, false);
                self.drag_anchor = Some((original, off));
                return;
            }
            if let Some(r) = self.rows.get(row) {
                if r.kind == DKind::Folded {
                    let start = r.full_start;
                    self.expanded.insert(start);
                    self.rebuild_rows();
                    self.clamp();
                } else if let Some(h) = r.hunk {
                    self.current = Some(h);
                }
            }
        }
    }

    fn key(&mut self, key: Key, mods: Mods) -> bool {
        if let Some(done) = self.edit_key(key, mods) {
            return done;
        }
        let l = self.layout();
        match (key, mods) {
            (Key::F(7), Mods::NONE) => self.next_change(),
            (Key::F(7), Mods::SHIFT) => self.prev_change(),
            (Key::Up, Mods::NONE) => self.scroll_y -= l.line_h,
            (Key::Down, Mods::NONE) => self.scroll_y += l.line_h,
            (Key::Left, Mods::NONE) => self.scroll_x -= l.cell_w * 4.0,
            (Key::Right, Mods::NONE) => self.scroll_x += l.cell_w * 4.0,
            (Key::PageUp, Mods::NONE) => self.scroll_y -= self.page_rows() * l.line_h,
            (Key::PageDown, Mods::NONE) => self.scroll_y += self.page_rows() * l.line_h,
            (Key::Home, Mods::CTRL) => self.scroll_y = 0.0,
            (Key::End, Mods::CTRL) => self.scroll_y = self.max_scroll_y(&l),
            (Key::Char('='), Mods::CTRL) | (Key::Char('+'), Mods::CTRL) => self.zoom(1.0),
            (Key::Char('-'), Mods::CTRL) => self.zoom(-1.0),
            (Key::Char('0'), Mods::CTRL) => self.zoom(14.0 - self.font_pt),
            _ => return false,
        }
        self.clamp();
        true
    }

    fn zoom(&mut self, delta: f32) {
        self.font_pt = (self.font_pt + delta).clamp(6.0, 40.0);
        self.glyphs.set_font_size((self.font_pt * self.scale).round());
    }

    // ---- painting -----------------------------------------------------------------

    fn header_buttons(&self, l: &Layout) -> Vec<(Button, Rect)> {
        let cw = l.cell_w;
        let label = |b: Button| match b {
            Button::Side => "Split",
            Button::Inline => "Inline",
            Button::Collapse => "Collapse",
            Button::Prev => "↑",
            Button::Next => "↓",
        };
        let order = [Button::Side, Button::Inline, Button::Collapse, Button::Prev, Button::Next];
        let widths: Vec<f32> = order.iter().map(|&b| (text_cells(label(b)) as f32 + 2.0) * cw).collect();
        let count_w = 12.0 * cw;
        let gap = (4.0 * self.scale).round();
        let total: f32 = widths.iter().sum::<f32>() + count_w + gap * 5.0;
        let mut x = (l.header.w - total - (6.0 * self.scale).round()).max(0.0);
        let y = l.header.y + (3.0 * self.scale).round();
        let h = l.header.h - 2.0 * (3.0 * self.scale).round();
        let mut out = Vec::new();
        for (i, &b) in order.iter().enumerate() {
            if i == 3 {
                x += count_w + gap;
            }
            out.push((b, Rect::new(x, y, widths[i], h)));
            x += widths[i] + gap;
        }
        out
    }

    fn bar_metrics(&self, l: &Layout) -> (f32, f32) {
        let track = l.vbar.h;
        let content = self.rows.len().max(1) as f32 * l.line_h;
        let thumb = (track * (l.body.h / (content + l.body.h)).clamp(0.05, 1.0)).max(20.0 * self.scale).min(track);
        (track, thumb)
    }

    /// Render the current state.
    pub fn paint(&mut self) -> Frame {
        self.clamp();
        let l = self.layout();
        let mut cv = Canvas::new(l.cell_w);
        match self.mode {
            DiffMode::SideBySide => self.paint_side_by_side(&mut cv, &l),
            DiffMode::Inline => self.paint_inline(&mut cv, &l),
        }
        self.paint_bar(&mut cv, &l);
        if self.show_header {
            self.paint_header(&mut cv, &l);
        }
        Frame { width: self.width.round() as u32, height: self.height.round() as u32, clear: self.theme.background, layers: cv.finish() }
    }

    fn visible(&self, l: &Layout) -> (usize, usize) {
        let first = (self.scroll_y / l.line_h).floor() as usize;
        let last = (((self.scroll_y + l.body.h) / l.line_h).ceil() as usize).min(self.rows.len());
        (first.min(last), last)
    }

    fn row_y(&self, l: &Layout, i: usize) -> f32 {
        l.body.y + i as f32 * l.line_h - self.scroll_y
    }

    fn paint_side_by_side(&self, cv: &mut Canvas, l: &Layout) {
        let (_, panes) = self.text_pane_widths(l);
        let (a, b) = self.visible(l);
        for (side_idx, pane) in panes.iter().enumerate() {
            let original = side_idx == 0;
            let n = digits(if original { self.n_original } else { self.n_modified });
            let g_w = self.gutter_w(l.cell_w, &[n]);
            let gutter = Rect::new(pane.x, pane.y, g_w, pane.h);
            let text = Rect::new(pane.x + g_w, pane.y, pane.w - g_w, pane.h);
            let pick = move |r: &DRow| if original { r.left } else { r.right }.map(|line| (original, line));
            self.paint_text_layer(cv, l, text, a, b, pick, false);
            self.paint_gutter_layer(cv, l, gutter, a, b, &[n], Some(original));
        }
        cv.layer(None);
        cv.rect(Rect::new(panes[0].right(), l.body.y, 1.0, l.body.h), self.theme.widget_border);
    }

    fn paint_inline(&self, cv: &mut Canvas, l: &Layout) {
        let (_, panes) = self.text_pane_widths(l);
        let pane = panes[0];
        let (a, b) = self.visible(l);
        let dn = [digits(self.n_original), digits(self.n_modified)];
        let g_w = self.gutter_w(l.cell_w, &dn) + l.cell_w * 2.0;
        let gutter = Rect::new(pane.x, pane.y, g_w, pane.h);
        let text = Rect::new(pane.x + g_w, pane.y, pane.w - g_w, pane.h);
        let pick = |r: &DRow| match r.kind {
            DKind::Removed => r.left.map(|line| (true, line)),
            _ => r.right.map(|line| (false, line)),
        };
        self.paint_text_layer(cv, l, text, a, b, pick, true);
        self.paint_gutter_layer(cv, l, gutter, a, b, &dn, None);
    }

    /// Row background (full, word-level) for a pane. `original` is whether the row's
    /// text comes from the left side.
    fn row_colors(&self, r: &DRow, original: bool, inline: bool) -> Option<(Color, Color)> {
        let th = &self.theme;
        match (r.kind, original) {
            (DKind::Removed | DKind::Changed, true) => Some((th.diff_removed_bg, th.diff_removed_inner)),
            (DKind::Added | DKind::Changed, false) => Some((th.diff_added_bg, th.diff_added_inner)),
            (DKind::Removed | DKind::Added, _) if !inline => Some((th.diff_filler, th.diff_filler)),
            _ => None,
        }
    }

    /// Draw the text of rows `a..b`. `pick` says which side/line a row shows.
    fn paint_text_layer(&self, cv: &mut Canvas, l: &Layout, text: Rect, a: usize, b: usize, pick: impl Fn(&DRow) -> Option<(bool, usize)>, inline: bool) {
        let th = &self.theme;
        cv.layer(Some(text));
        let shown: Vec<Option<(bool, usize)>> = (a..b).map(|i| pick(&self.rows[i])).collect();
        let lines_of = |side: bool| -> Vec<usize> { shown.iter().flatten().filter(|(o, _)| *o == side).map(|(_, line)| *line).collect() };
        let spans_o = spans_runs(&self.hl_original, self.ed_o.buffer(), &lines_of(true));
        let spans_m = spans_runs(&self.hl_modified, self.ed_m.buffer(), &lines_of(false));
        let (mut io, mut im) = (0usize, 0usize);
        let x0 = text.x + (8.0 * self.scale).round() - self.scroll_x;
        for (n, i) in (a..b).enumerate() {
            let r = &self.rows[i];
            let y = self.row_y(l, i);
            if r.kind == DKind::Folded {
                self.paint_folded(cv, l, text, y, r);
                continue;
            }
            let Some((original, line)) = shown[n] else {
                // the other side has no line here: filler
                if let Some((bg, _)) = self.row_colors(r, !matches!(r.kind, DKind::Added), inline) {
                    cv.rect(Rect::new(text.x, y, text.w, l.line_h), bg);
                }
                continue;
            };
            let (buf, sp, map) = if original {
                io += 1;
                (self.ed_o.buffer(), &spans_o[io - 1], &self.inner_original)
            } else {
                im += 1;
                (self.ed_m.buffer(), &spans_m[im - 1], &self.inner_modified)
            };
            let colors = self.row_colors(r, original, inline);
            if let Some((bg, _)) = colors {
                cv.rect(Rect::new(text.x, y, text.w, l.line_h), bg);
            }
            let chars: Vec<char> = buf.line_text(line).chars().collect();
            let mut vis = Vec::with_capacity(chars.len() + 1);
            let mut c = 0usize;
            for &ch in &chars {
                vis.push(c);
                c += if ch == '\t' { TAB - c % TAB } else { ch.width().unwrap_or(0) };
            }
            vis.push(c);
            if let Some((_, inner)) = colors {
                for &(s, e) in map.get(&line).into_iter().flatten() {
                    let (s, e) = (s.min(chars.len()), e.min(chars.len()));
                    let w = ((vis[e] - vis[s]) as f32 * l.cell_w).max(2.0);
                    cv.rect(Rect::new(x0 + vis[s] as f32 * l.cell_w, y, w, l.line_h), inner);
                }
            }
            let ed = if original { &self.ed_o } else { &self.ed_m };
            let (ls, le) = (buf.line_start(line), buf.line_end(line));
            for sel in ed.selections().iter().filter(|s| !s.is_empty()) {
                if sel.end() <= ls || sel.start() > le {
                    continue;
                }
                let a = sel.start().max(ls) - ls;
                let b = sel.end().min(le) - ls;
                let mut w = (vis[b.min(chars.len())] - vis[a.min(chars.len())]) as f32 * l.cell_w;
                if sel.end() > le {
                    w += (l.cell_w * 0.6).round().max(2.0);
                }
                cv.rect(Rect::new(x0 + vis[a.min(chars.len())] as f32 * l.cell_w, y, w, l.line_h), th.selection);
            }
            let mut k = 0;
            for (col, &ch) in chars.iter().enumerate() {
                while k < sp.len() && sp[k].end_col <= col {
                    k += 1;
                }
                let x = x0 + vis[col] as f32 * l.cell_w;
                if x > text.right() {
                    break;
                }
                if !ch.is_whitespace() && x + l.cell_w >= text.x {
                    let color = match sp.get(k) {
                        Some(s) if s.start_col <= col => th.token_color(s.kind),
                        _ => th.foreground,
                    };
                    cv.glyph(x, y, ch, color);
                }
            }
            if self.caret_on && original == self.active_original {
                let head = ed.selections().primary().head;
                if head >= ls && head <= le {
                    let col = (head - ls).min(chars.len());
                    cv.rect(Rect::new(x0 + vis[col] as f32 * l.cell_w, y, (2.0 * self.scale).round().max(1.0), l.line_h), th.cursor);
                }
            }
        }
    }

    fn paint_folded(&self, cv: &mut Canvas, l: &Layout, text: Rect, y: f32, r: &DRow) {
        let th = &self.theme;
        cv.rect(Rect::new(text.x, y, text.w, l.line_h), th.diff_filler);
        let label = format!("⋯ {} unchanged line{}", r.hidden, if r.hidden == 1 { "" } else { "s" });
        let w = text_cells(&label) as f32 * l.cell_w;
        let x = (text.x + (text.w - w) / 2.0).max(text.x + 4.0);
        cv.text(x, y, &fit(&label, ((text.w / l.cell_w) as usize).max(4)), th.widget_dim);
    }

    /// Line numbers (and tint) for rows `a..b`. `side`: `Some(true)` = the original
    /// pane, `Some(false)` = the modified pane, `None` = the inline gutter.
    fn paint_gutter_layer(&self, cv: &mut Canvas, l: &Layout, gutter: Rect, a: usize, b: usize, number_cols: &[usize], side: Option<bool>) {
        let th = &self.theme;
        let s = self.scale;
        cv.layer(Some(gutter));
        cv.rect(gutter, th.gutter_bg);
        for i in a..b {
            let r = &self.rows[i];
            if r.kind == DKind::Folded {
                continue;
            }
            let y = self.row_y(l, i);
            let tint = match side {
                Some(original) => self.row_colors(r, original, false),
                None => self.row_colors(r, r.kind == DKind::Removed, true),
            };
            if let Some((bg, _)) = tint {
                cv.rect(Rect::new(gutter.x, y, gutter.w, l.line_h), bg);
            }
            if r.hunk.is_some() && r.hunk == self.current {
                cv.rect(Rect::new(gutter.x, y, (3.0 * s).round().max(2.0), l.line_h), th.accent);
            }
            let numbers: Vec<Option<usize>> = match side {
                Some(true) => vec![r.left],
                Some(false) => vec![r.right],
                None => vec![r.left.filter(|_| r.kind != DKind::Added), r.right.filter(|_| r.kind != DKind::Removed)],
            };
            let mut x = gutter.x + (10.0 * s).round();
            for (&d, n) in number_cols.iter().zip(numbers) {
                if let Some(n) = n {
                    let t = (n + 1).to_string();
                    cv.text(x + (d - t.len()) as f32 * l.cell_w, y, &t, th.line_number);
                }
                x += d as f32 * l.cell_w + (8.0 * s).round();
            }
            if side == Some(false) && self.editable && r.hunk.is_some_and(|h| self.hunk_first_row.get(h) == Some(&i)) {
                cv.glyph(gutter.right() - l.cell_w * 1.2, y, '↶', th.accent);
            }
            if side.is_none() {
                let mark = match r.kind {
                    DKind::Removed => Some(('-', th.error)),
                    DKind::Added => Some(('+', Color::hex(0x73c991))),
                    _ => None,
                };
                if let Some((ch, c)) = mark {
                    cv.glyph(gutter.right() - l.cell_w * 1.6, y, ch, c);
                }
            }
        }
    }

    fn paint_bar(&self, cv: &mut Canvas, l: &Layout) {
        let th = &self.theme;
        cv.layer(None);
        let (track, thumb) = self.bar_metrics(l);
        let max = self.max_scroll_y(l);
        let top = l.vbar.y + if max > 0.0 { self.scroll_y / max * (track - thumb) } else { 0.0 };
        let hover = self.mouse.is_some_and(|(x, y)| l.vbar.contains(x, y));
        let inset = (2.0 * self.scale).round();
        // change marks (overview)
        let total = self.rows.len().max(1) as f32;
        for (h, &row) in self.hunk_first_row.iter().enumerate() {
            if row == usize::MAX {
                continue;
            }
            let hunk = &self.diff.hunks[h];
            let color = if hunk.original.is_empty() {
                Color::hex(0x73c991)
            } else if hunk.modified.is_empty() {
                th.error
            } else {
                th.info
            };
            let y = l.vbar.y + row as f32 / total * track;
            cv.rect(Rect::new(l.vbar.x + l.vbar.w * 0.55, y, l.vbar.w * 0.45, (2.0 * self.scale).max(2.0)), color);
        }
        cv.rect(Rect::new(l.vbar.x + inset, top, l.vbar.w - 2.0 * inset, thumb), if hover || self.dragging_bar { th.scrollbar_hover } else { th.scrollbar });
    }

    fn paint_header(&self, cv: &mut Canvas, l: &Layout) {
        let th = &self.theme;
        cv.layer(None);
        cv.rect(l.header, th.widget_bg);
        cv.rect(Rect::new(0.0, l.header.bottom() - 1.0, l.header.w, 1.0), th.widget_border);
        let y = l.header.y + (l.header.h - l.line_h) / 2.0;
        let pad = (10.0 * self.scale).round();
        match self.mode {
            DiffMode::SideBySide => {
                let (_, panes) = self.text_pane_widths(l);
                cv.text(pad, y, &fit(&self.names.0, ((panes[0].w - 2.0 * pad) / l.cell_w) as usize), th.widget_fg);
                // the toolbar owns the right end of the header; the title gets what is left
                let toolbar_x = self.header_buttons(l).first().map_or(l.header.w, |(_, r)| r.x);
                let room = ((toolbar_x - panes[1].x - 2.0 * pad) / l.cell_w).floor();
                if room >= 8.0 {
                    cv.text(panes[1].x + pad, y, &fit(&self.names.1, room as usize), th.widget_fg);
                }
            }
            DiffMode::Inline => {
                let t = format!("{} ↔ {}", self.names.0, self.names.1);
                let toolbar_x = self.header_buttons(l).first().map_or(l.header.w, |(_, r)| r.x);
                cv.text(pad, y, &fit(&t, ((toolbar_x - 2.0 * pad) / l.cell_w).max(0.0) as usize), th.widget_fg);
            }
        }
        let mouse = self.mouse.unwrap_or((-1.0, -1.0));
        for (b, r) in self.header_buttons(l) {
            let active = match b {
                Button::Side => self.mode == DiffMode::SideBySide,
                Button::Inline => self.mode == DiffMode::Inline,
                Button::Collapse => self.collapse,
                _ => false,
            };
            if active {
                cv.rect(r, th.input_border_focus.with_alpha(110));
                cv.border(r, 1.0, th.input_border_focus);
            } else if r.contains(mouse.0, mouse.1) {
                cv.rect(r, th.list_hover_bg);
            }
            let label = match b {
                Button::Side => "Split",
                Button::Inline => "Inline",
                Button::Collapse => "Collapse",
                Button::Prev => "↑",
                Button::Next => "↓",
            };
            let w = text_cells(label) as f32 * l.cell_w;
            cv.text(r.x + (r.w - w) / 2.0, r.y + (r.h - l.line_h) / 2.0, label, th.widget_fg);
            if b == Button::Collapse {
                // the count sits between the collapse toggle and the arrows
                let n = self.diff.hunks.len();
                let t = match (n, self.current) {
                    (0, _) => "No changes".to_string(),
                    (n, Some(c)) => format!("{} of {n}", c + 1),
                    (n, None) => format!("{n} change{}", if n == 1 { "" } else { "s" }),
                };
                cv.text(r.right() + (6.0 * self.scale).round(), r.y + (r.h - l.line_h) / 2.0, &t, th.widget_dim);
            }
        }
    }
}

fn longest_line(b: &Buffer) -> usize {
    (0..b.len_lines().min(200_000)).map(|l| b.line_len(l)).max().unwrap_or(0)
}
