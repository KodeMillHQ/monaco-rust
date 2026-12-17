//! `EditorView`: the editor widget. Owns the document, scrolling, folding,
//! overlays and input handling; `paint` (in `paint.rs`) turns it into a `Frame`.

use crate::fold::{FoldState, compute_folds};
use crate::glyphs::GlyphCache;
use crate::input::{Action, InputEvent, Key, Mods, MouseButton, action_table, describe_keys, lookup};
use crate::theme::Theme;
use crate::widgets::*;
use crate::snippet::{self, Snippet, Stop};
use crate::wrap::{Seg, WrapMap};
use crate::frame::Rect;
use editor_core::{Assoc, Command, Edit, EditKind, Editor, FindOptions, Motion, Selection, SelectionSet, map_offset, parse_goto, word_at};
use editor_syntax::{Highlighter, Lang};
use std::time::{Duration, Instant};

/// Requests the host should act on after feeding events.
#[derive(Clone, Debug, PartialEq)]
pub enum ViewEvent {
    SetClipboard(String),
    /// The view wants the clipboard text: answer with `EditorView::paste`.
    RequestPaste,
    TextChanged,
    Save,
    RequestCompletion { offset: usize, trigger: Option<char> },
    RequestHover { offset: usize },
    RequestSignatureHelp { offset: usize },
    RequestDefinition { offset: usize },
    /// The rename prompt was confirmed.
    RequestRename { offset: usize, new_name: String },
    RequestReferences { offset: usize },
    /// Show the definition in a peek panel: answer with `EditorView::show_peek`.
    RequestPeek { offset: usize },
    /// Quick fixes for this range (the selection, or the caret twice).
    RequestCodeActions { start: usize, end: usize },
    /// Format the document, or just this range.
    RequestFormat { range: Option<(usize, usize)> },
    /// The outline was asked for: answer with `EditorView::show_symbols`.
    RequestSymbols,
    /// Enter in the peek panel: open the peeked location.
    PeekOpen,
    /// The user asked for the file picker: answer with `EditorView::open_picker`.
    RequestQuickOpen,
    /// A custom picker row was chosen (index given to `open_picker`).
    PickerChosen(usize),
    /// Enter in a prompt opened with `open_prompt`.
    PromptSubmitted(String),
}

#[derive(Clone, Debug)]
pub struct ViewOptions {
    pub minimap: bool,
    pub line_numbers: bool,
    pub folding: bool,
    pub indent_guides: bool,
    pub bracket_highlight: bool,
    /// Colour brackets by nesting depth.
    pub bracket_colors: bool,
    /// Pin the headers of the scopes scrolled past at the top of the text.
    pub sticky_scroll: bool,
    /// A path/symbol bar above the text.
    pub breadcrumbs: bool,
    /// Install a small snippet set per language (see `snippet::builtin`).
    pub builtin_snippets: bool,
    /// Lay out right-to-left text with the bidirectional algorithm.
    pub bidi: bool,
    /// Draw the ligatures of the font (`->`, `!=`, `www`…). Needs a font that has them.
    pub ligatures: bool,
    pub word_highlight: bool,
    pub status_bar: bool,
    pub read_only: bool,
    pub cursor_blink: bool,
    /// Wrap long lines at the width of the view instead of scrolling sideways.
    pub word_wrap: bool,
    pub font_pt: f32,
}

impl Default for ViewOptions {
    fn default() -> Self {
        Self {
            minimap: true,
            line_numbers: true,
            folding: true,
            indent_guides: true,
            bracket_highlight: true,
            bracket_colors: true,
            sticky_scroll: true,
            breadcrumbs: false,
            builtin_snippets: true,
            bidi: true,
            ligatures: false,
            word_highlight: true,
            status_bar: true,
            read_only: false,
            cursor_blink: true,
            word_wrap: false,
            font_pt: 14.0,
        }
    }
}

/// What the attached language server can do (set by the host).
#[derive(Clone, Debug, Default)]
pub struct LanguageFeatures {
    pub completion: bool,
    pub hover: bool,
    pub signature: bool,
    pub definition: bool,
    pub rename: bool,
    pub references: bool,
    pub code_actions: bool,
    pub format: bool,
    pub symbols: bool,
    pub completion_triggers: Vec<char>,
    pub signature_triggers: Vec<char>,
}

/// Bracket nesting levels (see `brackets`). On a large document an edit keeps
/// the old levels, moved along with the text, until typing pauses.
#[derive(Clone, Debug)]
pub(crate) struct BracketCache {
    pub version: u64,
    pub items: Vec<(usize, u8)>,
    pub exact: bool,
}

/// Documents up to this many lines are re-scanned for brackets on every edit.
const BRACKETS_SYNC_LINES: usize = 2_000;
/// Larger ones are re-scanned this long after the last edit.
const BRACKETS_IDLE: Duration = Duration::from_millis(150);

/// A snippet being filled in: its tab stops (document offsets) and the one being edited.
#[derive(Clone, Debug)]
pub(crate) struct SnippetSession {
    pub stops: Vec<Stop>,
    pub active: usize,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Focus {
    Editor,
    Find,
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Drag {
    None,
    Text { lo: usize, hi: usize, unit: Unit },
    /// Pressed on selected text: a click if released in place, a move/copy once dragged.
    Move { lo: usize, hi: usize, px: f32, py: f32, active: bool, drop: usize },
    Gutter { anchor_line: usize },
    Minimap,
    VBar { grab: f32 },
    HBar { grab: f32 },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Unit {
    Char,
    Word,
    Line,
}

/// Rectangles of the regions of the view, in pixels.
#[derive(Clone, Copy, Debug)]
pub struct Geometry {
    pub gutter: Rect,
    pub text: Rect,
    /// The breadcrumb bar above the text, when shown.
    pub crumbs: Option<Rect>,
    pub minimap: Option<Rect>,
    pub vbar: Rect,
    pub hbar: Option<Rect>,
    pub status: Option<Rect>,
    pub cell_w: f32,
    pub line_h: f32,
    /// x of column 0 of the text (before horizontal scroll).
    pub text_pad: f32,
    pub num_x: f32,
    pub num_w: f32,
    pub fold_x: f32,
}

pub struct EditorView {
    pub editor: Editor,
    pub glyphs: GlyphCache,
    pub theme: Theme,
    pub options: ViewOptions,
    pub scale: f32,
    pub width: f32,
    pub height: f32,
    pub scroll_x: f32,
    pub scroll_y: f32,
    pub highlighter: Highlighter,
    pub lang: Option<Lang>,
    pub folds: FoldState,
    pub(crate) fold_anchors: Vec<usize>,
    pub(crate) derived_version: Option<u64>,
    pub(crate) max_line_len: usize,
    /// Row layout while soft wrap is on (folds and wrapped lines together).
    pub(crate) wrap: Option<WrapMap>,
    /// Bracket levels of the whole document (see `brackets`), for one buffer version.
    pub(crate) bracket_cache: Option<BracketCache>,
    /// When the bracket levels of a large document are recomputed after edits.
    bracket_due: Option<Instant>,
    /// Something changed outside an input event (see `take_repaint`).
    repaint: bool,
    pub find: Option<FindWidget>,
    pub peek: Option<PeekBox>,
    /// What a confirmed input prompt is for.
    input_for: Option<usize>,
    host_prompt: bool,
    pub symbols: Vec<ViewSymbol>,
    pub(crate) find_memory: Option<(String, FindOptions)>,
    pub picker: Option<Picker>,
    /// The open right-click menu.
    pub menu: Option<ContextMenu>,
    /// Snippets that complete by prefix.
    pub(crate) snippets: Vec<Snippet>,
    /// Per `(line, column)` of the visible text: the ligature glyph to draw there, or `None` to draw nothing.
    pub(crate) lig_map: std::collections::HashMap<(usize, usize), Option<char>>,
    /// Bidi layout of lines with right-to-left text, for one buffer version and tab size.
    bidi_cache: std::cell::RefCell<((u64, usize), std::collections::HashMap<usize, Option<std::rc::Rc<crate::bidi::LineBidi>>>)>,
    pub(crate) snippet: Option<SnippetSession>,
    snippet_busy: bool,
    pub completion: Option<CompletionPopup>,
    pub hover: Option<HoverBox>,
    pub(crate) hover_pending: Option<(usize, Instant)>,
    pub(crate) hover_asked: Option<usize>,
    pub signature: Option<SignatureInfoView>,
    pub diagnostics: Vec<ViewDiagnostic>,
    /// Change bars in the gutter, set by the host. Lines are 0-based and do not move with edits: the host
    /// recomputes them when the text changes.
    pub line_marks: Vec<LineMark>,
    pub focus: Focus,
    pub window_focused: bool,
    pub features: LanguageFeatures,
    pub file_name: String,
    /// Text the host wants in the status bar, after the problem counts (a folder, a branch, a server state).
    pub status_note: String,
    /// A colour for the whole status bar instead of the theme's, so a host can make a state (a production target, say) hard to
    /// miss. `None` is the theme's colour.
    pub status_tint: Option<crate::frame::Color>,
    drag: Drag,
    drag_base: Option<SelectionSet>,
    /// Ctrl held during a text drag: copy instead of move.
    drag_copy: bool,
    pub(crate) last_click: Option<(Instant, f32, f32, u8)>,
    pub mouse: Option<(f32, f32)>,
    pub(crate) now: Instant,
    pub(crate) blink_epoch: Instant,
    pub preedit: String,
    pub(crate) events: Vec<ViewEvent>,
}

/// Soft wrap is not offered past this many lines (the row map is rebuilt per edit).
const MAX_WRAP_LINES: usize = 200_000;
const HOVER_DELAY: Duration = Duration::from_millis(450);
const DOUBLE_CLICK: Duration = Duration::from_millis(450);

impl EditorView {
    pub fn new(text: &str, scale: f32, width: f32, height: f32) -> Self {
        let options = ViewOptions::default();
        let glyphs = GlyphCache::new(None, (options.font_pt * scale).round());
        let now = Instant::now();
        let mut v = Self {
            editor: Editor::new(text),
            glyphs,
            theme: Theme::dark(),
            options,
            scale,
            width,
            height,
            scroll_x: 0.0,
            scroll_y: 0.0,
            highlighter: Highlighter::plain(),
            lang: None,
            folds: FoldState::default(),
            fold_anchors: Vec::new(),
            derived_version: None,
            max_line_len: 0,
            wrap: None,
            bracket_cache: None,
            bracket_due: None,
            repaint: false,
            find: None,
            peek: None,
            input_for: None,
            host_prompt: false,
            symbols: Vec::new(),
            find_memory: None,
            picker: None,
            menu: None,
            snippets: Vec::new(),
            lig_map: Default::default(),
            bidi_cache: Default::default(),
            snippet: None,
            snippet_busy: false,
            completion: None,
            hover: None,
            hover_pending: None,
            hover_asked: None,
            signature: None,
            diagnostics: Vec::new(),
            line_marks: Vec::new(),
            focus: Focus::Editor,
            window_focused: true,
            features: LanguageFeatures::default(),
            file_name: "untitled".into(),
            status_note: String::new(),
            status_tint: None,
            drag: Drag::None,
            drag_base: None,
            drag_copy: false,
            last_click: None,
            mouse: None,
            now,
            blink_epoch: now,
            preedit: String::new(),
            events: Vec::new(),
        };
        v.refresh_derived();
        v
    }

    // ---- setup ---------------------------------------------------------------

    pub fn set_language(&mut self, lang: Option<Lang>) {
        self.lang = lang;
        self.highlighter = lang.map_or_else(Highlighter::plain, Highlighter::new);
        self.highlighter.reparse_full(self.editor.buffer());
        self.bracket_cache = None;
        self.derived_version = None;
        if self.options.builtin_snippets {
            self.snippets = lang.map(snippet::builtin).unwrap_or_default();
        }
        let mut cfg = self.editor.config.language.clone();
        match lang {
            Some(l) => {
                let c = l.comment_tokens();
                cfg.line_comment = c.line.map(str::to_string);
                cfg.block_comment = c.block.map(|(a, b)| (a.to_string(), b.to_string()));
                cfg.auto_close = l.auto_close_pairs().to_vec();
                cfg.indent_after = l.indent_after().to_vec();
            }
            None => cfg = editor_core::LanguageConfig::default(),
        }
        self.editor.config.language = cfg;
        self.refresh_derived();
    }

    /// Replace the whole document (a new file).
    pub fn set_text(&mut self, text: &str, lang: Option<Lang>) {
        let tab = self.editor.config.clone();
        self.editor = Editor::new(text);
        self.editor.config = tab;
        self.diagnostics.clear();
        self.completion = None;
        self.hover = None;
        self.signature = None;
        self.fold_anchors.clear();
        self.folds = FoldState::default();
        self.derived_version = None;
        self.scroll_x = 0.0;
        self.scroll_y = 0.0;
        self.set_language(lang);
        self.refresh_derived();
    }

    pub fn set_theme(&mut self, t: Theme) {
        self.theme = t;
    }

    pub fn set_size(&mut self, width: f32, height: f32) {
        self.width = width;
        self.height = height;
        self.sync_layout();
        self.clamp_scroll();
    }

    pub fn set_scale(&mut self, scale: f32) {
        self.scale = scale;
        self.glyphs.set_font_size((self.options.font_pt * scale).round());
        self.sync_layout();
        self.clamp_scroll();
    }

    /// Use `family` (or the best installed monospace font) with `extra_fonts`
    /// (TTF/OTF file contents) added to the system fonts.
    pub fn set_fonts(&mut self, family: Option<&str>, extra_fonts: Vec<Vec<u8>>) {
        self.glyphs = GlyphCache::with_fonts(family, (self.options.font_pt * self.scale).round(), extra_fonts);
        self.derived_version = None;
        self.sync_layout();
        self.clamp_scroll();
    }

    /// A short message next to the caret (like a hover that needs no server).
    pub fn notify(&mut self, text: &str) {
        let offset = self.editor.selections().primary().head;
        self.hover = Some(HoverBox { text: text.to_string(), offset });
    }

    /// Replace `(start, end, text)` ranges as one undoable step (a server's
    /// edits: rename, format, quick fix). Returns false if they overlap or the
    /// view is read-only.
    pub fn apply_text_edits(&mut self, mut edits: Vec<(usize, usize, String)>) -> bool {
        if self.options.read_only || edits.is_empty() {
            return false;
        }
        let len = self.editor.buffer().len_chars();
        edits.sort_by_key(|e| (e.0, e.1));
        if edits.windows(2).any(|w| w[0].1 > w[1].0) {
            return false;
        }
        let list = edits.into_iter().map(|(a, b, t)| Edit::replace(a.min(len), b.min(len).max(a.min(len)), t)).collect();
        if self.editor.doc.apply(list, None, EditKind::Other).is_err() {
            return false;
        }
        self.after_edit_command();
        true
    }

    /// Set the outline used by Go to Symbol (and later breadcrumbs).
    pub fn set_symbols(&mut self, symbols: Vec<ViewSymbol>) {
        self.symbols = symbols;
    }

    /// Store the outline and open the symbol picker.
    pub fn show_symbols(&mut self, symbols: Vec<ViewSymbol>) {
        self.symbols = symbols;
        if self.symbols.is_empty() {
            self.notify("No symbols found.");
        } else {
            self.open_symbol_picker();
        }
    }

    fn open_symbol_picker(&mut self) {
        let items = self
            .symbols
            .iter()
            .map(|s| PickerItem {
                label: format!("{}{}", "  ".repeat(s.depth.min(6)), s.name),
                detail: s.kind.clone(),
                data: PickerData::Offset(s.start),
            })
            .collect();
        let mut p = Picker::new(PickerMode::Custom, "Go to symbol", items);
        // start on the symbol the caret is in
        let caret = self.editor.selections().primary().head;
        if let Some(i) = self.symbols.iter().rposition(|s| s.start <= caret && caret <= s.end) {
            p.selected = i;
            p.scroll = i.saturating_sub(4);
        }
        self.picker = Some(p);
    }

    /// Show a peek panel under the caret line.
    pub fn show_peek(&mut self, data: PeekData) {
        let buf = editor_core::Buffer::new(&data.text);
        let mut hl = data.lang.map_or_else(Highlighter::plain, Highlighter::new);
        hl.reparse_full(&buf);
        self.peek = Some(PeekBox { title: data.title, buf, hl, first_line: data.first_line, focus: data.focus });
    }

    pub fn drain_events(&mut self) -> Vec<ViewEvent> {
        std::mem::take(&mut self.events)
    }

    // ---- geometry --------------------------------------------------------------

    pub fn geometry(&self) -> Geometry {
        let m = self.glyphs.metrics();
        let s = self.scale;
        let status_h = if self.options.status_bar { (m.line_height * 1.25).round() } else { 0.0 };
        let body_h = self.height - status_h;
        let vbar_w = (12.0 * s).round();
        let minimap_w = if self.options.minimap && self.width > 420.0 * s { (110.0 * s).round() } else { 0.0 };
        let lines = self.editor.buffer().len_lines();
        let digits = lines.to_string().len().max(3) as f32;
        let margin = (10.0 * s).round();
        let num_w = if self.options.line_numbers { digits * m.cell_width } else { 0.0 };
        let fold_w = if self.options.folding { (16.0 * s).round() } else { 0.0 };
        let pad = (6.0 * s).round();
        let gutter_w = margin + num_w + fold_w + pad;
        let text_right = self.width - vbar_w - minimap_w;
        let text_pad = (8.0 * s).round();
        let overflow_x = self.content_width(m.cell_width, text_pad) > text_right - gutter_w;
        let hbar_h = if overflow_x { (10.0 * s).round() } else { 0.0 };
        let crumb_h = if self.options.breadcrumbs { (m.line_height * 1.3).round() } else { 0.0 };
        let text = Rect::new(gutter_w, crumb_h, (text_right - gutter_w).max(1.0), (body_h - hbar_h - crumb_h).max(1.0));
        Geometry {
            gutter: Rect::new(0.0, crumb_h, gutter_w, text.h),
            text,
            crumbs: (crumb_h > 0.0).then(|| Rect::new(0.0, 0.0, self.width, crumb_h)),
            minimap: (minimap_w > 0.0).then(|| Rect::new(text_right, crumb_h, minimap_w, (body_h - crumb_h).max(1.0))),
            vbar: Rect::new(self.width - vbar_w, crumb_h, vbar_w, (body_h - crumb_h).max(1.0)),
            hbar: overflow_x.then(|| Rect::new(gutter_w, body_h - hbar_h, text.w, hbar_h)),
            status: (status_h > 0.0).then(|| Rect::new(0.0, body_h, self.width, status_h)),
            cell_w: m.cell_width,
            line_h: m.line_height,
            text_pad,
            num_x: margin,
            num_w,
            fold_x: margin + num_w,
        }
    }

    fn content_width(&self, cell_w: f32, pad: f32) -> f32 {
        if self.wrap_active() {
            return 0.0;
        }
        (self.max_line_len as f32 + 4.0) * cell_w + pad
    }

    // ---- rows: folds and soft wrap ---------------------------------------------------

    /// Is soft wrap on (and possible for this document)?
    pub fn wrap_active(&self) -> bool {
        self.options.word_wrap && self.editor.buffer().len_lines() <= MAX_WRAP_LINES
    }

    /// Columns available to a wrapped row.
    fn wrap_cols(&self) -> usize {
        let g = self.geometry();
        (((g.text.w - g.text_pad) / g.cell_w).floor() as usize).saturating_sub(1).max(8)
    }

    /// Bring the row layout in line with the text, folds and width.
    pub(crate) fn sync_layout(&mut self) {
        if !self.wrap_active() {
            self.wrap = None;
            return;
        }
        let cols = self.wrap_cols();
        let tab = self.editor.config.tab_size;
        let buf = self.editor.buffer();
        let fresh = self.wrap.as_ref().is_some_and(|w| w.is_current(buf.version(), self.folds.revision(), cols, tab));
        if !fresh {
            self.wrap = Some(WrapMap::build(buf, &self.folds, cols, tab));
        }
    }

    pub fn total_rows(&self) -> usize {
        match &self.wrap {
            Some(w) if self.options.word_wrap => w.row_count(),
            _ => self.folds.row_count(self.editor.buffer().len_lines()),
        }
    }

    /// The `(line, segment)` shown on display row `row`.
    pub fn row_line_seg(&self, row: usize) -> (usize, usize) {
        let last = self.editor.buffer().len_lines().saturating_sub(1);
        match &self.wrap {
            Some(w) if self.options.word_wrap => {
                let (l, sg) = w.row_to_line_seg(row);
                (l.min(last), sg)
            }
            _ => (self.folds.row_to_line(row).min(last), 0),
        }
    }

    /// First display row of `line` (a folded-away line maps to its header).
    pub fn line_row(&self, line: usize) -> usize {
        match &self.wrap {
            Some(w) if self.options.word_wrap => {
                let line = if self.folds.is_hidden(line) { self.folds.row_to_line(self.folds.line_to_row(line)) } else { line };
                w.line_first_row(line)
            }
            _ => self.folds.line_to_row(line),
        }
    }

    /// Display rows of `line`: one segment unless soft wrap splits it.
    pub fn line_segs(&self, line: usize) -> Vec<Seg> {
        match &self.wrap {
            Some(w) if self.options.word_wrap => w.segs(self.editor.buffer(), line),
            _ => vec![Seg { start_col: 0, end_col: self.editor.buffer().line_len(line), start_vis: 0, indent: 0 }],
        }
    }

    /// Display row and segment holding `offset`.
    pub fn row_of_offset(&self, offset: usize) -> (usize, Seg) {
        let p = self.editor.buffer().offset_to_position(offset);
        let segs = self.line_segs(p.line);
        let i = match &self.wrap {
            Some(w) if self.options.word_wrap => w.seg_of_col(p.line, p.col).min(segs.len() - 1),
            _ => 0,
        };
        (self.line_row(p.line) + i, segs[i])
    }

    pub(crate) fn max_scroll_y(&self, g: &Geometry) -> f32 {
        let rows = self.total_rows() as f32;
        // Like most editors, let the last line scroll up to the top.
        (rows - 1.0).max(0.0) * g.line_h
    }

    pub(crate) fn max_scroll_x(&self, g: &Geometry) -> f32 {
        (self.content_width(g.cell_w, g.text_pad) - g.text.w).max(0.0)
    }

    pub fn clamp_scroll(&mut self) {
        let g = self.geometry();
        self.scroll_y = self.scroll_y.clamp(0.0, self.max_scroll_y(&g));
        self.scroll_x = self.scroll_x.clamp(0.0, self.max_scroll_x(&g));
    }

    pub fn page_rows(&self) -> usize {
        let g = self.geometry();
        ((g.text.h / g.line_h).floor() as usize).saturating_sub(1).max(1)
    }

    /// Row (in shown rows) under pixel `y`.
    pub fn row_at_y(&self, y: f32) -> usize {
        let g = self.geometry();
        let r = ((y - g.text.y + self.scroll_y) / g.line_h).floor().max(0.0) as usize;
        r.min(self.total_rows().saturating_sub(1))
    }

    /// Char offset nearest to the pixel position.
    /// The visual layout of `line` when it holds right-to-left text. Wrapped
    /// lines and views with `options.bidi` off keep their logical order.
    pub fn bidi_line(&self, line: usize) -> Option<std::rc::Rc<crate::bidi::LineBidi>> {
        if !self.options.bidi {
            return None;
        }
        let buf = self.editor.buffer();
        let tab = self.editor.config.tab_size;
        let found = {
            let mut c = self.bidi_cache.borrow_mut();
            if c.0 != (buf.version(), tab) {
                *c = ((buf.version(), tab), Default::default());
            }
            match c.1.get(&line) {
                Some(hit) => hit.clone(),
                None => {
                    let r = crate::bidi::analyze(&buf.line_text(line), tab).map(std::rc::Rc::new);
                    c.1.insert(line, r.clone());
                    r
                }
            }
        };
        found.filter(|_| self.line_segs(line).len() == 1)
    }

    /// Visual cell of the caret position before char column `col` of `line`.
    pub(crate) fn cell_of(&self, line: usize, col: usize) -> usize {
        match self.bidi_line(line) {
            Some(b) => b.caret_cell(col),
            None => self.editor.buffer().visual_column(line, col, self.editor.config.tab_size),
        }
    }

    pub fn offset_at(&self, x: f32, y: f32) -> usize {
        let g = self.geometry();
        let buf = self.editor.buffer();
        let (line, si) = self.row_line_seg(self.row_at_y(y));
        if let Some(b) = self.bidi_line(line) {
            let xc = (x - (g.text.x + g.text_pad - self.scroll_x)) / g.cell_w;
            return buf.line_start(line) + b.col_at(xc.max(0.0));
        }
        let segs = self.line_segs(line);
        let seg = segs[si.min(segs.len() - 1)];
        let cells = ((x - (g.text.x + g.text_pad - self.scroll_x)) / g.cell_w + 0.5).floor().max(0.0) as usize;
        let vis = seg.start_vis + cells.saturating_sub(seg.indent);
        let last_seg = si + 1 >= segs.len();
        // A caret at the end of a wrapped row would draw at the start of the next one.
        let hi = if last_seg { seg.end_col } else { seg.end_col.saturating_sub(1).max(seg.start_col) };
        let col = buf.col_for_visual(line, vis, self.editor.config.tab_size).clamp(seg.start_col, hi);
        buf.line_start(line) + col
    }

    /// Top-left pixel of the cell at `offset` (screen coordinates).
    pub fn xy_of_offset(&self, offset: usize) -> (f32, f32) {
        let g = self.geometry();
        let buf = self.editor.buffer();
        let p = buf.offset_to_position(offset);
        let vis = self.cell_of(p.line, p.col);
        let (row, seg) = self.row_of_offset(offset);
        let cells = seg.indent + vis.saturating_sub(seg.start_vis);
        (g.text.x + g.text_pad - self.scroll_x + cells as f32 * g.cell_w, g.text.y + row as f32 * g.line_h - self.scroll_y)
    }

    pub fn caret_rect(&self) -> Rect {
        let g = self.geometry();
        let (x, y) = self.xy_of_offset(self.editor.selections().primary().head);
        Rect::new(x, y, g.cell_w, g.line_h)
    }

    /// Scroll so the primary caret is visible.
    pub fn reveal_caret(&mut self) {
        let head = self.editor.selections().primary().head;
        self.reveal_offset(head);
    }

    // ---- scopes: sticky scroll and breadcrumbs ---------------------------------------

    /// Header lines pinned at the top of the text for the current scroll.
    pub fn sticky_lines(&self) -> Vec<usize> {
        if !self.options.sticky_scroll || self.scroll_y <= 0.0 {
            return Vec::new();
        }
        let g = self.geometry();
        let (top_line, _) = self.row_line_seg((self.scroll_y / g.line_h).floor() as usize);
        crate::scopes::sticky_chain(self.folds.ranges(), top_line, crate::scopes::MAX_STICKY)
    }

    /// The breadcrumb trail for the caret: file name, then the enclosing
    /// symbols (from the language server) or scope headers (from indentation).
    pub fn crumbs(&self) -> Vec<(String, Option<usize>)> {
        let buf = self.editor.buffer();
        let caret = self.editor.selections().primary().head;
        let mut out = vec![(self.file_name.clone(), None)];
        let inside: Vec<&ViewSymbol> = self.symbols.iter().filter(|s| s.start <= caret && caret <= s.end).collect();
        if !inside.is_empty() {
            // nested symbols, outermost first (a symbol inside another starts later and ends sooner)
            let mut chain: Vec<&ViewSymbol> = Vec::new();
            for s in inside {
                if chain.last().is_none_or(|p| s.start >= p.start && s.end <= p.end) {
                    chain.push(s);
                }
            }
            out.extend(chain.into_iter().map(|s| (s.name.clone(), Some(s.start))));
        } else {
            let line = buf.offset_to_position(caret).line;
            for l in crate::scopes::scope_chain(self.folds.ranges(), line) {
                out.push((crate::scopes::header_label(&buf.line_text(l)), Some(buf.line_start(l))));
            }
        }
        out
    }

    /// Rectangles of the breadcrumb items (with where each one jumps to).
    pub fn crumb_rects(&self, g: &Geometry) -> Vec<(Rect, String, Option<usize>)> {
        let Some(bar) = g.crumbs else { return Vec::new() };
        let mut x = bar.x + (10.0 * self.scale).round();
        let mut out = Vec::new();
        for (i, (label, target)) in self.crumbs().into_iter().enumerate() {
            if i > 0 {
                x += 3.0 * g.cell_w; // " › "
            }
            let w = label.chars().count() as f32 * g.cell_w;
            if x + w > bar.right() {
                break;
            }
            out.push((Rect::new(x, bar.y, w, bar.h), label, target));
            x += w;
        }
        out
    }

    pub fn reveal_offset(&mut self, offset: usize) {
        let line = self.editor.buffer().offset_to_position(offset).line;
        if self.folds.reveal(line) {
            self.sync_fold_anchors();
        }
        self.sync_layout();
        let g = self.geometry();
        let p = self.editor.buffer().offset_to_position(offset);
        let (row, seg) = self.row_of_offset(offset);
        let row = row as f32;
        let (top, bottom) = (row * g.line_h, (row + 1.0) * g.line_h);
        let pinned = self.sticky_lines().len() as f32 * g.line_h;
        if top < self.scroll_y + pinned {
            // scrolling up shrinks the pinned area; allow for one more line of it
            self.scroll_y = (top - pinned.max(g.line_h * self.sticky_lines().len().min(1) as f32)).max(0.0);
        } else if bottom > self.scroll_y + g.text.h {
            self.scroll_y = bottom - g.text.h;
        }
        if self.wrap_active() {
            self.scroll_x = 0.0;
            self.clamp_scroll();
            return;
        }
        let vis = (self.editor.buffer().visual_column(p.line, p.col, self.editor.config.tab_size) + seg.indent).saturating_sub(seg.start_vis) as f32;
        let x = vis * g.cell_w;
        let slack = 3.0 * g.cell_w;
        if x < self.scroll_x {
            self.scroll_x = (x - slack).max(0.0);
        } else if x + g.cell_w + g.text_pad > self.scroll_x + g.text.w {
            self.scroll_x = x + g.cell_w + g.text_pad + slack - g.text.w;
        }
        self.clamp_scroll();
    }

    // ---- derived state -------------------------------------------------------------

    fn refresh_derived(&mut self) {
        let buf = self.editor.buffer();
        if self.derived_version == Some(buf.version()) {
            return;
        }
        self.derived_version = Some(buf.version());
        let lines = buf.len_lines();
        self.refresh_brackets();
        let buf = self.editor.buffer();
        if lines <= 200_000 {
            self.max_line_len = (0..lines).map(|l| buf.line_len(l)).max().unwrap_or(0);
            let ranges = if self.options.folding || self.options.sticky_scroll || self.options.breadcrumbs { compute_folds(buf, self.editor.config.tab_size) } else { Vec::new() };
            self.folds.set_ranges(ranges);
            let collapsed: Vec<usize> = self
                .fold_anchors
                .iter()
                .filter_map(|&o| {
                    let p = buf.offset_to_position(o);
                    (buf.line_start(p.line) == o).then_some(p.line)
                })
                .collect();
            self.folds.set_collapsed(collapsed);
            self.sync_fold_anchors();
        } else {
            // Too big to scan: the width grows as long lines scroll into view.
            self.folds.set_ranges(Vec::new());
        }
        if let Some(f) = self.find.as_mut() {
            f.session.refresh(self.editor.buffer());
        }
        self.sync_layout();
    }

    /// For documents too large to scan, widen the content to the longest line
    /// that has been on screen so far.
    pub(crate) fn grow_max_line_len(&mut self) {
        let buf = self.editor.buffer();
        if buf.len_lines() <= 200_000 {
            return;
        }
        let g = self.geometry();
        let first = self.folds.row_to_line((self.scroll_y / g.line_h) as usize);
        let last = (first + (g.text.h / g.line_h) as usize + 2).min(buf.len_lines());
        let longest = (first..last).map(|l| buf.line_len(l)).max().unwrap_or(0);
        self.max_line_len = self.max_line_len.max(longest);
    }

    fn sync_fold_anchors(&mut self) {
        let buf = self.editor.buffer();
        self.fold_anchors = self.folds.collapsed_starts().iter().map(|&l| buf.line_start(l)).collect();
    }

    /// Bring parser, diagnostics, folds and popups up to date after the text
    /// or the selections changed.
    fn after_change(&mut self) {
        let changes = self.editor.doc.take_changes();
        if !changes.is_empty() {
            let byte_edits: Vec<_> = changes.iter().flat_map(|c| c.byte_edits.iter().copied()).collect();
            self.highlighter.reparse(self.editor.buffer(), &byte_edits);
            for c in &changes {
                for d in &mut self.diagnostics {
                    d.start = map_offset(&c.edits, d.start, Assoc::After);
                    d.end = map_offset(&c.edits, d.end, Assoc::Before).max(d.start);
                }
                for a in &mut self.fold_anchors {
                    *a = map_offset(&c.edits, *a, Assoc::Before);
                }
                if let Some(bc) = self.bracket_cache.as_mut().filter(|_| self.options.bracket_colors) {
                    // keep the levels on their brackets until the next scan
                    for (o, _) in &mut bc.items {
                        *o = map_offset(&c.edits, *o, Assoc::After);
                    }
                    bc.exact = false;
                }
                if let Some(s) = self.snippet.as_mut() {
                    let active = s.active;
                    for (i, stop) in s.stops.iter_mut().enumerate() {
                        for r in &mut stop.ranges {
                            r.0 = map_offset(&c.edits, r.0, if i == active { Assoc::Before } else { Assoc::After });
                            r.1 = map_offset(&c.edits, r.1, Assoc::After).max(r.0);
                        }
                    }
                }
                if let Some(sc) = self.find.as_mut().and_then(|f| f.session.scope.as_mut()) {
                    sc.start = map_offset(&c.edits, sc.start, Assoc::After);
                    sc.end = map_offset(&c.edits, sc.end, Assoc::Before).max(sc.start);
                }
            }
            self.hover = None;
            self.hover_pending = None;
            self.derived_version = None;
            self.events.push(ViewEvent::TextChanged);
        }
        self.snippet_sync();
        self.refresh_derived();
        self.sync_completion();
        self.blink_epoch = self.now;
    }

    fn sync_completion(&mut self) {
        let Some(p) = self.completion.as_mut() else { return };
        let buf = self.editor.buffer();
        let caret = self.editor.selections().primary().head;
        if caret < p.anchor || self.editor.selections().is_multi() {
            self.completion = None;
            return;
        }
        let typed = buf.slice_to_string(p.anchor..caret);
        if !typed.chars().all(editor_core::motion::is_word_char) {
            self.completion = None;
            return;
        }
        p.filter(&typed);
        if p.shown.is_empty() {
            self.completion = None;
        }
    }

    // ---- time --------------------------------------------------------------------------

    /// Advance the clock. Returns true if something needs repainting soon
    /// (blinking caret, pending hover).
    pub fn tick(&mut self, now: Instant) -> bool {
        self.now = now;
        if let Some((off, since)) = self.hover_pending {
            if now.duration_since(since) >= HOVER_DELAY {
                self.hover_pending = None;
                self.resolve_hover(off);
            }
        }
        if self.bracket_due.is_some_and(|due| now >= due) {
            self.bracket_due = None;
            self.recompute_brackets();
            self.repaint = true;
        }
        self.options.cursor_blink && self.window_focused || self.hover_pending.is_some() || self.bracket_due.is_some()
    }

    /// True once after the view changed by itself (a delayed bracket scan
    /// finished); the host should draw another frame.
    pub fn take_repaint(&mut self) -> bool {
        std::mem::take(&mut self.repaint)
    }

    /// Are the bracket colours from a scan of the current text? (False for a
    /// large document between an edit and the scan that follows when typing pauses.)
    pub fn brackets_exact(&self) -> bool {
        self.bracket_cache.as_ref().is_some_and(|c| c.exact && c.version == self.editor.buffer().version())
    }

    fn recompute_brackets(&mut self) {
        let buf = self.editor.buffer();
        self.bracket_cache = Some(BracketCache { version: buf.version(), items: crate::brackets::compute(buf, &self.highlighter), exact: true });
    }

    fn refresh_brackets(&mut self) {
        if !self.options.bracket_colors {
            self.bracket_cache = None;
            self.bracket_due = None;
            return;
        }
        let buf = self.editor.buffer();
        let version = buf.version();
        if self.bracket_cache.as_ref().is_some_and(|c| c.exact && c.version == version) {
            return;
        }
        if buf.len_lines() <= BRACKETS_SYNC_LINES || self.bracket_cache.is_none() {
            self.bracket_due = None;
            self.recompute_brackets();
        } else {
            // large document: keep the moved levels, scan when typing pauses
            if let Some(c) = self.bracket_cache.as_mut() {
                c.version = version;
                c.exact = false;
            }
            self.bracket_due = Some(self.now + BRACKETS_IDLE);
        }
    }

    /// Whether the minimap slider should be drawn (Monaco: on mouse-over or while dragging).
    pub(crate) fn minimap_slider_visible(&self, g: &Geometry) -> bool {
        matches!(self.drag, Drag::Minimap) || g.minimap.is_some_and(|m| self.mouse.is_some_and(|(x, y)| m.contains(x, y)))
    }

    pub fn cursor_visible(&self) -> bool {
        if !self.window_focused {
            return false;
        }
        if !self.options.cursor_blink {
            return true;
        }
        let ms = self.now.duration_since(self.blink_epoch).as_millis();
        (ms / 530) % 2 == 0
    }

    fn resolve_hover(&mut self, offset: usize) {
        let msgs: Vec<String> = self
            .diagnostics
            .iter()
            .filter(|d| d.start <= offset && offset < d.end.max(d.start + 1))
            .map(|d| if d.source.is_empty() { d.message.clone() } else { format!("{} [{}]", d.message, d.source) })
            .collect();
        if !msgs.is_empty() {
            self.hover = Some(HoverBox { text: msgs.join("\n"), offset });
        }
        if self.features.hover && self.hover_asked != Some(offset) && word_at(self.editor.buffer(), offset).is_some() {
            self.hover_asked = Some(offset);
            self.events.push(ViewEvent::RequestHover { offset });
        }
    }

    // ---- host answers --------------------------------------------------------------------

    pub fn set_diagnostics(&mut self, d: Vec<ViewDiagnostic>) {
        self.diagnostics = d;
    }

    /// Draw change bars in the gutter (see [`LineMark`]). Replaces the previous set.
    pub fn set_line_marks(&mut self, marks: Vec<LineMark>) {
        self.line_marks = marks;
    }

    pub fn set_hover_text(&mut self, offset: usize, text: Option<String>) {
        if self.hover_asked != Some(offset) {
            return;
        }
        match (text, self.hover.take()) {
            (Some(t), Some(mut h)) if h.offset == offset => {
                h.text = format!("{}\n\n{}", h.text, t);
                self.hover = Some(h);
            }
            (Some(t), _) if !t.trim().is_empty() => self.hover = Some(HoverBox { text: t, offset }),
            (_, prev) => self.hover = prev,
        }
    }

    pub fn set_completions(&mut self, mut items: Vec<CompletionEntry>) {
        let buf = self.editor.buffer();
        let caret = self.editor.selections().primary().head;
        let anchor = caret - buf.chars_backward(caret).take_while(|&c| editor_core::motion::is_word_char(c)).count();
        let typed = buf.slice_to_string(anchor..caret);
        if !typed.is_empty() && !self.in_prose(caret) {
            items.extend(self.snippets.iter().filter(|s| s.prefix.starts_with(&typed)).map(|s| CompletionEntry {
                label: s.prefix.clone(),
                detail: s.description.clone(),
                kind: 's',
                insert_text: s.body.clone(),
                filter_text: s.prefix.clone(),
                sort_text: format!("~{}", s.prefix),
                replace: None,
                snippet: true,
            }));
        }
        if items.is_empty() {
            self.completion = None;
            return;
        }
        let mut p = CompletionPopup::new(anchor, items);
        p.filter(&buf.slice_to_string(anchor..caret));
        self.completion = (!p.shown.is_empty()).then_some(p);
    }

    pub fn set_signature(&mut self, s: Option<SignatureInfoView>) {
        self.signature = s;
    }

    /// Open a one-line text prompt (a folder to open, a name to give). Enter answers with
    /// `ViewEvent::PromptSubmitted`; Escape closes it silently.
    pub fn open_prompt(&mut self, prompt: &str, initial: &str) {
        let mut p = Picker::new(PickerMode::Input, prompt, Vec::new());
        p.field.set_text(initial);
        self.picker = Some(p);
        self.host_prompt = true;
    }

    /// Open a host-supplied picker (quick open, symbols).
    pub fn open_picker(&mut self, prompt: &str, items: Vec<PickerItem>) {
        self.picker = Some(Picker::new(PickerMode::Custom, prompt, items));
    }

    /// Clipboard text arrived (answer to `ViewEvent::RequestPaste`).
    pub fn paste(&mut self, text: &str) {
        if let Some(p) = self.picker.as_mut() {
            p.text_input(text);
        } else if self.focus == Focus::Find && self.find.is_some() {
            self.find_text_input(text);
        } else if !self.options.read_only {
            self.editor.execute(Command::Paste(text.to_string()));
            self.after_edit_command();
        }
    }

    // ---- input ----------------------------------------------------------------------------

    /// Feed one event. Returns true if the view needs repainting.
    pub fn handle(&mut self, ev: InputEvent) -> bool {
        self.sync_layout();
        self.dispatch(ev);
        self.snippet_validate();
        self.sync_layout();
        true
    }

    fn dispatch(&mut self, ev: InputEvent) {
        match ev {
            InputEvent::Key { key, mods } => self.on_key(key, mods),
            InputEvent::Text(s) => self.on_text(&s),
            InputEvent::Preedit(s) => self.preedit = s,
            InputEvent::MouseDown { x, y, button, mods } => self.on_mouse_down(x, y, button, mods),
            InputEvent::MouseUp { x, y, .. } => self.on_mouse_up(x, y),
            InputEvent::MouseMove { x, y, mods } => self.on_mouse_move(x, y, mods),
            InputEvent::Wheel { dx, dy, mods } => self.on_wheel(dx, dy, mods),
            InputEvent::MouseLeave => {
                self.mouse = None;
                self.hover_pending = None;
            }
            InputEvent::Resize { width, height } => self.set_size(width, height),
            InputEvent::Focus(f) => {
                self.window_focused = f;
                self.blink_epoch = self.now;
            }
        }
    }

    fn on_text(&mut self, s: &str) {
        self.preedit.clear();
        if let Some(p) = self.picker.as_mut() {
            p.text_input(s);
            return;
        }
        if self.focus == Focus::Find && self.find.is_some() {
            self.find_text_input(s);
            return;
        }
        if self.options.read_only {
            return;
        }
        self.hover = None;
        self.editor.execute(Command::Type(s.to_string()));
        self.after_edit_command();
        let mut it = s.chars();
        if let (Some(c), None) = (it.next(), it.next()) {
            self.after_typed_char(c);
        }
    }

    fn after_typed_char(&mut self, c: char) {
        let caret = self.editor.selections().primary().head;
        if self.signature.is_some() && c == ')' {
            self.signature = None;
        }
        if self.features.signature && self.features.signature_triggers.contains(&c) {
            self.events.push(ViewEvent::RequestSignatureHelp { offset: caret });
        }
        // without a language server: what the editor knows of the language, the
        // words of the document, and snippets
        if self.completion.is_none() && !self.features.completion && !self.editor.selections().is_multi() && !self.in_prose(caret) {
            if editor_core::motion::is_word_char(c) {
                let n = self.editor.buffer().chars_backward(caret).take_while(|&c| editor_core::motion::is_word_char(c)).count();
                if n >= 2 {
                    let items = self.local_suggestions(caret - n, caret);
                    self.set_completions(items);
                }
            } else if c == '.' || c == ':' {
                // `console.` lists its members, but only where they are known
                if let Some(items) = self.member_entries(caret) {
                    self.set_completions(items);
                }
            }
        }
        if self.completion.is_none() && self.features.completion && !self.editor.selections().is_multi() {
            if self.features.completion_triggers.contains(&c) {
                self.events.push(ViewEvent::RequestCompletion { offset: caret, trigger: Some(c) });
            } else if editor_core::motion::is_word_char(c) {
                self.events.push(ViewEvent::RequestCompletion { offset: caret, trigger: None });
            }
        }
    }

    fn after_edit_command(&mut self) {
        self.after_change();
        self.reveal_caret();
    }

    fn on_key(&mut self, key: Key, mods: Mods) {
        self.preedit.clear();
        if self.menu.is_some() {
            match (key, mods) {
                (Key::Up, Mods::NONE) => self.menu.as_mut().unwrap().step(-1),
                (Key::Down, Mods::NONE) => self.menu.as_mut().unwrap().step(1),
                (Key::Enter, Mods::NONE) => self.menu_run_selected(),
                _ => self.menu = None,
            }
            return;
        }
        // Modal picker first.
        if self.picker.is_some() {
            self.picker_key(key, mods);
            return;
        }
        if self.focus == Focus::Find && self.find.is_some() && self.find_key(key, mods) {
            return;
        }
        if self.completion.is_some() {
            let visible = 8;
            match (key, mods) {
                (Key::Up, Mods::NONE) => {
                    self.completion.as_mut().unwrap().move_selection(-1, visible);
                    return;
                }
                (Key::Down, Mods::NONE) => {
                    self.completion.as_mut().unwrap().move_selection(1, visible);
                    return;
                }
                (Key::Enter, Mods::NONE) | (Key::Tab, Mods::NONE) => {
                    self.accept_completion();
                    return;
                }
                (Key::Escape, Mods::NONE) => {
                    self.completion = None;
                    return;
                }
                _ => {}
            }
        }
        if self.snippet.is_some() {
            match (key, mods) {
                (Key::Tab, Mods::NONE) => return self.snippet_step(1),
                (Key::Tab, Mods::SHIFT) => return self.snippet_step(-1),
                (Key::Escape, Mods::NONE) => {
                    self.snippet = None;
                    return;
                }
                _ => {}
            }
        }
        if key == Key::Tab && mods == Mods::NONE && self.try_expand_snippet_prefix() {
            return;
        }
        if self.peek.is_some() {
            match (key, mods) {
                (Key::Escape, Mods::NONE) => {
                    self.peek = None;
                    return;
                }
                (Key::Enter, Mods::NONE) => {
                    self.peek = None;
                    self.events.push(ViewEvent::PeekOpen);
                    return;
                }
                _ => {}
            }
        }
        if mods == Mods::CTRL && key == Key::Char('v') {
            if !self.options.read_only {
                self.events.push(ViewEvent::RequestPaste);
            }
            return;
        }
        let table = action_table(self.page_rows());
        if let Some(a) = lookup(&table, key, mods) {
            self.run_action(a);
        }
    }

    // ---- snippets -------------------------------------------------------------------------

    /// Is the character before `offset` inside a comment or a string? Snippets
    /// stay out of prose, the way editors keep quick suggestions out of it.
    fn in_prose(&self, offset: usize) -> bool {
        let buf = self.editor.buffer();
        let p = buf.offset_to_position(offset);
        let col = p.col.saturating_sub(1);
        let spans = self.highlighter.spans_for_lines(buf, p.line, p.line + 1);
        spans.first().is_some_and(|sp| sp.iter().any(|s| s.start_col <= col && col < s.end_col && matches!(s.kind, editor_syntax::TokenKind::String | editor_syntax::TokenKind::Comment)))
    }

    /// The name before the member separator that ends just before `anchor`
    /// (`console` in `console.|`, `std` in `std::|`).
    fn member_receiver(&self, anchor: usize) -> Option<String> {
        let buf = self.editor.buffer();
        let mut back = buf.chars_backward(anchor);
        let sep = match (back.next(), back.next()) {
            (Some('.'), _) => 1,
            (Some(':'), Some(':')) if self.lang == Some(Lang::Rust) => 2,
            _ => return None,
        };
        let mut name: Vec<char> = buf.chars_backward(anchor - sep).take_while(|&c| editor_core::motion::is_word_char(c)).collect();
        name.reverse();
        (!name.is_empty()).then(|| name.into_iter().collect())
    }

    fn known_entry(k: crate::knowledge::Known) -> CompletionEntry {
        CompletionEntry {
            label: k.name.to_string(),
            detail: k.detail.to_string(),
            kind: k.kind,
            insert_text: k.name.to_string(),
            filter_text: k.name.to_string(),
            sort_text: k.name.to_lowercase(),
            replace: None,
            snippet: false,
        }
    }

    /// The members of the well-known object before the separator at `anchor`, if it is one.
    fn member_entries(&self, anchor: usize) -> Option<Vec<CompletionEntry>> {
        let receiver = self.member_receiver(anchor)?;
        let known = crate::knowledge::members(self.lang?, &receiver)?;
        Some(known.into_iter().map(Self::known_entry).collect())
    }

    /// Suggestions for the word at `anchor..caret` when no language server
    /// answers: the members of a known object after `.`, otherwise the
    /// language's keywords and globals plus the words of the document.
    fn local_suggestions(&self, anchor: usize, caret: usize) -> Vec<CompletionEntry> {
        if let Some(members) = self.member_entries(anchor) {
            return members;
        }
        let mut items: Vec<CompletionEntry> = Vec::new();
        if self.member_receiver(anchor).is_none() {
            if let Some(lang) = self.lang {
                items.extend(crate::knowledge::globals(lang).into_iter().map(Self::known_entry));
            }
        }
        let known: std::collections::HashSet<String> = items.iter().map(|e| e.label.clone()).collect();
        let mut words = self.word_entries(anchor, caret);
        words.retain(|w| !known.contains(&w.label));
        for w in &mut words {
            w.sort_text = format!("~~{}", w.sort_text);
        }
        items.extend(words);
        items
    }

    /// Ctrl+Space with no language server: open the list on demand.
    fn open_local_suggest(&mut self) {
        if self.editor.selections().is_multi() {
            return;
        }
        let caret = self.editor.selections().primary().head;
        let n = self.editor.buffer().chars_backward(caret).take_while(|&c| editor_core::motion::is_word_char(c)).count();
        let items = self.local_suggestions(caret - n, caret);
        self.set_completions(items);
    }

    /// Suggestions made of the words already in the document, for the word
    /// being typed at `anchor..caret` (what an editor offers with no language server).
    fn word_entries(&self, anchor: usize, caret: usize) -> Vec<CompletionEntry> {
        const MAX_LINES: usize = 100_000;
        const MAX_WORDS: usize = 5_000;
        let buf = self.editor.buffer();
        let typed = buf.slice_to_string(anchor..caret);
        let typed_lc = typed.to_lowercase();
        let mut seen = std::collections::HashSet::new();
        let mut out = Vec::new();
        'lines: for line in 0..buf.len_lines().min(MAX_LINES) {
            let text = buf.line_text(line);
            let mut word = String::new();
            for c in text.chars().chain(std::iter::once(' ')) {
                if editor_core::motion::is_word_char(c) {
                    word.push(c);
                    continue;
                }
                if word.chars().count() >= 3 && word != typed && word.to_lowercase().starts_with(&typed_lc) && seen.insert(word.clone()) {
                    out.push(CompletionEntry {
                        label: word.clone(),
                        detail: String::new(),
                        kind: 't',
                        insert_text: word.clone(),
                        filter_text: word.clone(),
                        sort_text: word.to_lowercase(),
                        replace: None,
                        snippet: false,
                    });
                    if out.len() >= MAX_WORDS {
                        break 'lines;
                    }
                }
                word.clear();
            }
        }
        out
    }

    /// Replace the snippets that complete by prefix.
    pub fn set_snippets(&mut self, snippets: Vec<Snippet>) {
        self.snippets = snippets;
    }

    #[doc(hidden)]
    pub fn snippets_for_tests(&self) -> &[Snippet] {
        &self.snippets
    }

    /// Whether a snippet's tab stops are being filled in.
    pub fn snippet_active(&self) -> bool {
        self.snippet.is_some()
    }

    /// Insert a snippet template at the caret (replacing the selection) and
    /// start walking its tab stops with Tab / Shift+Tab.
    pub fn insert_snippet(&mut self, template: &str) {
        let sel = *self.editor.selections().primary();
        if self.editor.selections().is_multi() {
            // several cursors: plain text, no tab stops
            let text = snippet::expand(template, "", &snippet::Vars::default()).text;
            if !self.options.read_only {
                self.editor.execute(Command::Type(text));
                self.after_edit_command();
            }
            return;
        }
        self.insert_snippet_at(sel.start(), sel.end(), template);
    }

    /// Replace `start..end` with a snippet and enter its first tab stop.
    pub fn insert_snippet_at(&mut self, start: usize, end: usize, template: &str) {
        if self.options.read_only {
            return;
        }
        let buf = self.editor.buffer();
        let end = end.min(buf.len_chars());
        let start = start.min(end);
        let pos = buf.offset_to_position(start);
        let line = buf.line_text(pos.line);
        let indent: String = line.chars().take(pos.col).take_while(|c| *c == ' ' || *c == '\t').collect();
        let sel = *self.editor.selections().primary();
        let vars = snippet::Vars {
            file_name: self.file_name.clone(),
            selected: if sel.is_empty() { String::new() } else { buf.slice_to_string(sel.start()..sel.end()) },
            line: line.clone(),
            line_number: pos.line + 1,
        };
        let template = template.replace('\t', &self.editor.config.indent_unit());
        let exp = snippet::expand(&template, &indent, &vars);
        let len = exp.text.chars().count();
        self.snippet = None;
        let sel_after = SelectionSet::single(Selection::caret(start + len));
        self.editor.doc.break_undo_group();
        let _ = self.editor.doc.apply(vec![Edit::replace(start, end, exp.text)], Some(sel_after), EditKind::Other);
        self.editor.doc.break_undo_group();
        self.after_edit_command();
        let stops: Vec<Stop> = exp
            .stops
            .into_iter()
            .map(|s| Stop { index: s.index, ranges: s.ranges.into_iter().map(|(a, b)| (a + start, b + start)).collect() })
            .collect();
        // only the implicit final stop: nothing to walk through
        if stops.len() == 1 {
            let (a, b) = stops[0].ranges[0];
            self.editor.set_selections(SelectionSet::single(Selection::new(a, b)));
            return;
        }
        self.snippet = Some(SnippetSession { stops, active: 0 });
        self.snippet_select();
    }

    /// Expand the snippet whose prefix is the word before the caret.
    fn try_expand_snippet_prefix(&mut self) -> bool {
        if self.snippets.is_empty() || self.options.read_only || self.editor.selections().is_multi() {
            return false;
        }
        let sel = *self.editor.selections().primary();
        if !sel.is_empty() || self.in_prose(sel.head) {
            return false;
        }
        let buf = self.editor.buffer();
        let n = buf.chars_backward(sel.head).take_while(|&c| editor_core::motion::is_word_char(c)).count();
        if n == 0 {
            return false;
        }
        let word = buf.slice_to_string(sel.head - n..sel.head);
        let Some(body) = self.snippets.iter().find(|s| s.prefix == word).map(|s| s.body.clone()) else { return false };
        self.completion = None;
        self.insert_snippet_at(sel.head - n, sel.head, &body);
        true
    }

    /// Move to the next (`1`) or previous (`-1`) tab stop.
    fn snippet_step(&mut self, dir: isize) {
        let Some(s) = self.snippet.as_mut() else { return };
        let next = s.active as isize + dir;
        if next < 0 {
            self.snippet_select();
            return;
        }
        if next as usize >= s.stops.len() {
            self.snippet = None;
            return;
        }
        s.active = next as usize;
        self.snippet_select();
    }

    /// Select the active stop. The final stop ends the session.
    fn snippet_select(&mut self) {
        let Some(s) = self.snippet.as_ref() else { return };
        let (a, b) = s.stops[s.active].ranges[0];
        let last = s.active + 1 == s.stops.len();
        self.editor.set_selections(SelectionSet::single(Selection::new(a, b)));
        if last {
            self.snippet = None;
        }
        self.completion = None;
        self.reveal_caret();
        self.blink_epoch = self.now;
    }

    /// End the session when the caret has left the stop being edited.
    fn snippet_validate(&mut self) {
        let Some(s) = self.snippet.as_ref() else { return };
        let sels = self.editor.selections();
        let ok = !sels.is_multi() && {
            let p = sels.primary();
            s.stops[s.active].ranges.iter().any(|&(a, b)| a <= p.start() && p.end() <= b)
        };
        if !ok {
            self.snippet = None;
        }
    }

    /// Make every mirror of the stop being edited show what was typed in it.
    fn snippet_sync(&mut self) {
        if self.snippet_busy {
            return;
        }
        let Some(s) = self.snippet.as_ref() else { return };
        let ranges = &s.stops[s.active].ranges;
        if ranges.len() < 2 {
            return;
        }
        let caret = self.editor.selections().primary().head;
        let primary = ranges.iter().position(|&(a, b)| a <= caret && caret <= b).unwrap_or(0);
        let buf = self.editor.buffer();
        let len = buf.len_chars();
        if ranges.iter().any(|&(_, b)| b > len) {
            return;
        }
        let (pa, pb) = ranges[primary];
        let text = buf.slice_to_string(pa..pb);
        let mut edits: Vec<Edit> = ranges
            .iter()
            .enumerate()
            .filter(|&(i, &(a, b))| i != primary && buf.slice_to_string(a..b) != text)
            .map(|(_, &(a, b))| Edit::replace(a, b, text.clone()))
            .collect();
        if edits.is_empty() {
            return;
        }
        edits.sort_by_key(|e| e.start);
        let keep = self.editor.selections().mapped_through(&edits);
        self.snippet_busy = true;
        let _ = self.editor.doc.apply_joined(edits, Some(keep));
        self.after_change();
        self.snippet_busy = false;
    }

    // ---- context menu -----------------------------------------------------------------------

    /// Open the right-click menu at a window position.
    pub fn open_context_menu(&mut self, x: f32, y: f32) {
        let table = action_table(self.page_rows());
        let keys_of = |a: &Action| table.iter().find(|i| &i.action == a).and_then(|i| i.keys).map(|(k, m)| crate::input::describe_keys(k, m)).unwrap_or_default();
        let ro = self.options.read_only;
        let f = &self.features;
        let act = |label: &'static str, a: Action, enabled: bool| MenuItem { keys: keys_of(&a), label, cmd: MenuCmd::Act(a), enabled };
        let sep = || MenuItem { label: "", keys: String::new(), cmd: MenuCmd::Separator, enabled: true };
        let items = vec![
            act("Go to Definition", Action::GotoDefinition, f.definition),
            act("Peek Definition", Action::PeekDefinition, f.definition),
            act("Find All References", Action::FindReferences, f.references),
            sep(),
            act("Rename Symbol", Action::Rename, f.rename && !ro),
            act("Format Document", Action::FormatDocument, f.format && !ro),
            act("Command Palette", Action::CommandPalette, true),
            sep(),
            act("Cut", Action::Edit(Command::Cut), !ro),
            act("Copy", Action::Edit(Command::Copy), true),
            MenuItem { label: "Paste", keys: "Ctrl+V".into(), cmd: MenuCmd::Paste, enabled: !ro },
            sep(),
            act("Select All", Action::Edit(Command::SelectAll), true),
        ];
        self.hover = None;
        self.completion = None;
        self.menu = Some(ContextMenu { items, x, y, selected: None });
    }

    /// Panel and per-item rectangles (separators included) of the open menu.
    pub fn menu_rects(&self) -> Option<(Rect, Vec<Rect>)> {
        let m = self.menu.as_ref()?;
        let g = self.geometry();
        let pad = (10.0 * self.scale).round();
        let row_h = (g.line_h * 1.35).round();
        let sep_h = (9.0 * self.scale).round();
        let cells = |s: &str| s.chars().count();
        let label_w = m.items.iter().map(|i| cells(i.label)).max().unwrap_or(0);
        let keys_w = m.items.iter().map(|i| cells(&i.keys)).max().unwrap_or(0);
        let w = ((label_w + keys_w + 4) as f32 * g.cell_w + 2.0 * pad).max(200.0 * self.scale);
        let h: f32 = m.items.iter().map(|i| if i.is_separator() { sep_h } else { row_h }).sum::<f32>() + 2.0 * (4.0 * self.scale).round();
        let x = m.x.min(self.width - w).max(0.0);
        let y = if m.y + h > self.height { (m.y - h).max(0.0) } else { m.y };
        let panel = Rect::new(x, y, w, h);
        let mut cy = y + (4.0 * self.scale).round();
        let rows = m
            .items
            .iter()
            .map(|i| {
                let hh = if i.is_separator() { sep_h } else { row_h };
                let r = Rect::new(x + 1.0, cy, w - 2.0, hh);
                cy += hh;
                r
            })
            .collect();
        Some((panel, rows))
    }

    fn menu_run_selected(&mut self) {
        let Some(cmd) = self.menu.as_ref().and_then(|m| m.current()).map(|i| i.cmd.clone()) else { return };
        self.menu = None;
        self.focus = Focus::Editor;
        match cmd {
            MenuCmd::Act(a) => self.run_action(a),
            MenuCmd::Paste => self.events.push(ViewEvent::RequestPaste),
            MenuCmd::Separator => {}
        }
    }

    fn accept_completion(&mut self) {
        let Some(p) = self.completion.take() else { return };
        let Some(item) = p.current().cloned() else { return };
        let caret = self.editor.selections().primary().head;
        let (start, end) = item.replace.unwrap_or((p.anchor, caret));
        let end = end.max(caret.min(end.max(start)));
        if item.snippet {
            self.insert_snippet_at(start, end, &item.insert_text);
            return;
        }
        let n = item.insert_text.chars().count();
        let sel = SelectionSet::single(Selection::caret(start + n));
        let _ = self.editor.doc.apply(vec![Edit::replace(start, end, item.insert_text)], Some(sel), EditKind::Other);
        self.after_edit_command();
    }

    pub fn run_action(&mut self, a: Action) {
        self.hover = None;
        match a {
            Action::Edit(Command::Move { motion, select }) if self.wrap_active() && self.wrap_move(motion, select) => {
                self.after_edit_command();
            }
            Action::Edit(cmd) => {
                let mutating = !matches!(cmd, Command::Move { .. } | Command::SelectAll | Command::SelectLine | Command::Copy | Command::AddCursorAbove | Command::AddCursorBelow | Command::AddNextOccurrence | Command::SelectAllOccurrences | Command::CursorsAtLineEnds | Command::CollapseCursors);
                if mutating && self.options.read_only && !matches!(cmd, Command::Undo | Command::Redo) {
                    return;
                }
                if matches!(cmd, Command::Cut) && self.options.read_only {
                    return;
                }
                let out = self.editor.execute(cmd.clone());
                if let Some(t) = out.clipboard {
                    self.events.push(ViewEvent::SetClipboard(t));
                }
                self.after_edit_command();
                if matches!(cmd, Command::Newline) {
                    self.signature = None;
                }
            }
            Action::Find => self.open_find(false),
            Action::Replace => self.open_find(true),
            Action::FindNext => self.find_step(true),
            Action::FindPrevious => self.find_step(false),
            Action::GotoLine => {
                let buf = self.editor.buffer();
                let cur = buf.offset_to_position(self.editor.selections().primary().head).line + 1;
                let mut p = Picker::new(PickerMode::GotoLine, "Go to line", Vec::new());
                p.hint = format!("Type a line number between 1 and {} to navigate to (current: {})", buf.len_lines(), cur);
                self.picker = Some(p);
            }
            Action::CommandPalette => self.open_palette(),
            Action::QuickOpen => self.events.push(ViewEvent::RequestQuickOpen),
            Action::Fold => self.fold_at_caret(true),
            Action::Unfold => self.fold_at_caret(false),
            Action::ToggleFold => {
                let line = self.caret_line();
                match self.folds.innermost_at(line) {
                    Some(r) if self.folds.is_collapsed(r.start) => self.fold_at_caret(false),
                    _ => self.fold_at_caret(true),
                }
            }
            Action::FoldAll => {
                self.folds.fold_all();
                self.sync_fold_anchors();
                self.keep_caret_visible_after_fold();
            }
            Action::UnfoldAll => {
                self.folds.unfold_all();
                self.sync_fold_anchors();
            }
            Action::GotoBracket => self.goto_bracket(),
            Action::ToggleWordWrap => {
                self.options.word_wrap = !self.options.word_wrap;
                self.scroll_x = 0.0;
                self.sync_layout();
                self.reveal_caret();
            }
            Action::ToggleMinimap => self.options.minimap = !self.options.minimap,
            Action::ToggleStickyScroll => self.options.sticky_scroll = !self.options.sticky_scroll,
            Action::ToggleBreadcrumbs => {
                self.options.breadcrumbs = !self.options.breadcrumbs;
                self.sync_layout();
                self.clamp_scroll();
                self.reveal_caret();
            }
            Action::ToggleBracketColors => {
                self.options.bracket_colors = !self.options.bracket_colors;
                self.derived_version = None;
            }
            Action::ToggleLigatures => self.options.ligatures = !self.options.ligatures,
            Action::ToggleIndentGuides => self.options.indent_guides = !self.options.indent_guides,
            Action::ToggleLineNumbers => self.options.line_numbers = !self.options.line_numbers,
            Action::ZoomIn => self.zoom(1.0),
            Action::ZoomOut => self.zoom(-1.0),
            Action::ZoomReset => {
                self.options.font_pt = 14.0;
                self.set_scale(self.scale);
            }
            Action::ToggleTheme => self.theme = if self.theme.dark { Theme::light() } else { Theme::dark() },
            Action::TriggerSuggest => {
                if self.features.completion {
                    let offset = self.editor.selections().primary().head;
                    self.events.push(ViewEvent::RequestCompletion { offset, trigger: None });
                } else {
                    self.open_local_suggest();
                }
            }
            Action::TriggerSignatureHelp => {
                let offset = self.editor.selections().primary().head;
                self.events.push(ViewEvent::RequestSignatureHelp { offset });
            }
            Action::ShowHover => {
                let offset = self.editor.selections().primary().head;
                self.hover_asked = None;
                self.resolve_hover(offset);
                if self.hover.is_none() && !self.features.hover {
                    self.hover = Some(HoverBox { text: "No hover information available.".into(), offset });
                }
            }
            Action::GotoDefinition => {
                let offset = self.editor.selections().primary().head;
                self.events.push(ViewEvent::RequestDefinition { offset });
            }
            Action::Rename => {
                let offset = self.editor.selections().primary().head;
                if !self.features.rename {
                    self.notify("Rename needs a language server that supports it.");
                } else if let Some((a, b)) = word_at(self.editor.buffer(), offset) {
                    let word = self.editor.buffer().slice_to_string(a..b);
                    let mut p = Picker::new(PickerMode::Input, "New name", Vec::new());
                    p.field = TextField::new(&word);
                    p.hint = "Press Enter to rename, Escape to cancel".into();
                    self.picker = Some(p);
                    self.input_for = Some(offset);
                } else {
                    self.notify("Put the caret on a symbol to rename it.");
                }
            }
            Action::FindReferences => {
                let offset = self.editor.selections().primary().head;
                if self.features.references {
                    self.events.push(ViewEvent::RequestReferences { offset });
                } else {
                    self.notify("Find References needs a language server.");
                }
            }
            Action::PeekDefinition => {
                let offset = self.editor.selections().primary().head;
                if self.features.definition {
                    self.events.push(ViewEvent::RequestPeek { offset });
                } else {
                    self.notify("Peek Definition needs a language server.");
                }
            }
            Action::CodeActions => {
                let s = *self.editor.selections().primary();
                if self.features.code_actions {
                    self.events.push(ViewEvent::RequestCodeActions { start: s.start(), end: s.end() });
                } else {
                    self.notify("Quick Fix needs a language server.");
                }
            }
            Action::FormatDocument => {
                if self.options.read_only {
                    return;
                }
                let s = *self.editor.selections().primary();
                if self.features.format {
                    self.events.push(ViewEvent::RequestFormat { range: (!s.is_empty()).then(|| (s.start(), s.end())) });
                } else {
                    self.notify("Format needs a language server that can format.");
                }
            }
            Action::GotoSymbol => {
                if !self.symbols.is_empty() {
                    self.open_symbol_picker();
                } else if self.features.symbols {
                    self.events.push(ViewEvent::RequestSymbols);
                } else {
                    self.notify("Go to Symbol needs a language server.");
                }
            }
            Action::Save => self.events.push(ViewEvent::Save),
            Action::NextProblem => self.jump_problem(true),
            Action::PreviousProblem => self.jump_problem(false),
            Action::ScrollLineUp => {
                let g = self.geometry();
                self.scroll_y -= g.line_h;
                self.clamp_scroll();
            }
            Action::ScrollLineDown => {
                let g = self.geometry();
                self.scroll_y += g.line_h;
                self.clamp_scroll();
            }
            Action::ScrollPageUp | Action::ScrollPageDown => {}
            Action::Escape => {
                if self.signature.is_some() {
                    self.signature = None;
                } else if self.find.is_some() {
                    self.close_find();
                } else {
                    self.run_action(Action::Edit(Command::CollapseCursors));
                }
            }
        }
    }

    /// Caret movement that follows display rows instead of buffer lines.
    /// Returns false for motions that wrapping does not change.
    fn wrap_move(&mut self, motion: Motion, select: bool) -> bool {
        if !matches!(motion, Motion::Up(_) | Motion::Down(_) | Motion::LineStartSmart | Motion::LineEnd) {
            return false;
        }
        let tab = self.editor.config.tab_size;
        let total = self.total_rows();
        let sels = self.editor.selections().clone();
        let mut out = Vec::with_capacity(sels.len());
        for s in sels.iter() {
            let head = s.head.min(self.editor.buffer().len_chars());
            let (row, seg) = self.row_of_offset(head);
            let (line, col) = {
                let p = self.editor.buffer().offset_to_position(head);
                (p.line, p.col)
            };
            let buf = self.editor.buffer();
            let cells = seg.indent + buf.visual_column(line, col, tab).saturating_sub(seg.start_vis);
            let (new_head, goal) = match motion {
                Motion::Up(n) | Motion::Down(n) => {
                    let goal = s.goal_col.unwrap_or(cells);
                    let up = matches!(motion, Motion::Up(_));
                    let to = if up { row.checked_sub(n) } else { (row + n < total).then_some(row + n) };
                    let off = match to {
                        None if up => 0,
                        None => buf.len_chars(),
                        Some(r) => {
                            let (l2, si) = self.row_line_seg(r);
                            let segs = self.line_segs(l2);
                            let sg = segs[si.min(segs.len() - 1)];
                            let vis = sg.start_vis + goal.saturating_sub(sg.indent);
                            let hi = if si + 1 >= segs.len() { sg.end_col } else { sg.end_col.saturating_sub(1).max(sg.start_col) };
                            buf.line_start(l2) + buf.col_for_visual(l2, vis, tab).clamp(sg.start_col, hi)
                        }
                    };
                    (off, Some(goal))
                }
                Motion::LineStartSmart if seg.start_col > 0 => (buf.line_start(line) + seg.start_col, None),
                Motion::LineEnd => {
                    let segs = self.line_segs(line);
                    let last = segs.last().is_some_and(|l| l.end_col == seg.end_col);
                    let col = if last { seg.end_col } else { seg.end_col.saturating_sub(1).max(seg.start_col) };
                    (buf.line_start(line) + col, None)
                }
                _ => (editor_core::motion::move_selection(buf, s, motion, select, tab).head, None),
            };
            let mut ns = if select { s.with_head(new_head) } else { Selection::caret(new_head) };
            ns.goal_col = goal;
            out.push(ns);
        }
        let primary = self.editor.selections().primary_index();
        self.editor.set_selections(SelectionSet::new(out, primary));
        true
    }

    fn caret_line(&self) -> usize {
        self.editor.buffer().offset_to_position(self.editor.selections().primary().head).line
    }

    fn zoom(&mut self, d: f32) {
        self.options.font_pt = (self.options.font_pt + d).clamp(8.0, 40.0);
        self.glyphs.set_font_size((self.options.font_pt * self.scale).round());
        self.sync_layout();
        self.clamp_scroll();
        self.reveal_caret();
    }

    fn jump_problem(&mut self, forward: bool) {
        if self.diagnostics.is_empty() {
            return;
        }
        let mut starts: Vec<usize> = self.diagnostics.iter().map(|d| d.start).collect();
        starts.sort_unstable();
        starts.dedup();
        let caret = self.editor.selections().primary().head;
        let target = if forward {
            starts.iter().copied().find(|&s| s > caret).unwrap_or(starts[0])
        } else {
            starts.iter().rev().copied().find(|&s| s < caret).unwrap_or(*starts.last().unwrap())
        };
        self.editor.set_selections(SelectionSet::single(Selection::caret(target)));
        self.reveal_offset(target);
        self.resolve_hover(target);
    }

    fn goto_bracket(&mut self) {
        let caret = self.editor.selections().primary().head;
        let partner = self
            .bracket_pair(caret)
            .map(|(a, b)| if a == caret || a + 1 == caret && caret != b { b } else { a });
        if let Some(p) = partner {
            self.editor.set_selections(SelectionSet::single(Selection::caret(p)));
            self.reveal_offset(p);
        }
    }

    /// Matching bracket pair next to `caret` (tree-aware when a grammar is loaded).
    pub fn bracket_pair(&self, caret: usize) -> Option<(usize, usize)> {
        let buf = self.editor.buffer();
        if self.lang.is_some() {
            for at in [Some(caret), caret.checked_sub(1)].into_iter().flatten() {
                if let Some(m) = self.highlighter.bracket_match(buf, at) {
                    return Some(m);
                }
            }
            return None;
        }
        editor_core::find_matching_bracket(buf, caret, &[('(', ')'), ('[', ']'), ('{', '}')], 20_000)
    }

    // ---- folding --------------------------------------------------------------------------

    fn fold_at_caret(&mut self, fold: bool) {
        let line = self.caret_line();
        let target = if fold {
            // Fold the innermost region that is not folded yet, going outward.
            let mut best = None;
            for r in self.folds.ranges() {
                if r.start <= line && line <= r.end && !self.folds.is_collapsed(r.start) {
                    if best.is_none_or(|b: crate::fold::FoldRange| r.end - r.start < b.end - b.start) {
                        best = Some(*r);
                    }
                }
            }
            best.map(|r| r.start)
        } else {
            self.folds
                .ranges()
                .iter()
                .filter(|r| r.start <= line && line <= r.end && self.folds.is_collapsed(r.start))
                .min_by_key(|r| r.end - r.start)
                .map(|r| r.start)
        };
        if let Some(start) = target {
            self.folds.toggle(start);
            self.sync_fold_anchors();
            if fold {
                self.keep_caret_visible_after_fold();
            }
        }
    }

    fn keep_caret_visible_after_fold(&mut self) {
        // A caret inside folded text moves to the end of the fold header line.
        let buf = self.editor.buffer();
        let sel = self.editor.selections().map(|s| {
            let line = buf.offset_to_position(s.head).line;
            if self.folds.is_hidden(line) {
                let row = self.folds.line_to_row(line);
                let header = self.folds.row_to_line(row);
                Selection::caret(buf.line_end(header))
            } else {
                *s
            }
        });
        self.editor.set_selections(sel);
        self.clamp_scroll();
    }

    // ---- find -------------------------------------------------------------------------------

    fn open_find(&mut self, replace: bool) {
        let sel = self.editor.selections().primary();
        let buf = self.editor.buffer();
        let selected = (!sel.is_empty() && buf.offset_to_position(sel.start()).line == buf.offset_to_position(sel.end()).line)
            .then(|| buf.slice_to_string(sel.start()..sel.end()))
            .or_else(|| word_at(buf, sel.head).map(|(a, b)| buf.slice_to_string(a..b)));
        match self.find.as_mut() {
            Some(f) => {
                if let Some(t) = selected {
                    f.find.set_text(&t);
                    f.session.set_query(&t);
                }
                f.show_replace |= replace;
                f.focus = if replace && f.show_replace && !f.find.text().is_empty() { FindFocus::Replace } else { FindFocus::Find };
                f.field_mut().select_all();
            }
            None => {
                let (q, opts) = self.find_memory.clone().unwrap_or((String::new(), FindOptions::default()));
                // a selection spanning lines becomes the search scope instead of the query
                let range = (sel.start(), sel.end());
                let multi = !sel.is_empty() && buf.offset_to_position(range.0).line != buf.offset_to_position(range.1).line;
                let q = if multi { q } else { selected.unwrap_or(q) };
                let mut w = FindWidget::new(&q, replace);
                w.session.set_options(opts);
                if multi {
                    w.session.set_scope(Some(range.0..range.1));
                }
                if replace && !q.is_empty() {
                    w.focus = FindFocus::Replace;
                }
                self.find = Some(w);
            }
        }
        self.focus = Focus::Find;
        self.derived_version = None;
        self.refresh_derived();
        // Select the first match at or after the caret, like typing in the box.
        self.find_jump_from_caret();
    }

    fn close_find(&mut self) {
        if let Some(f) = self.find.take() {
            self.find_memory = Some((f.find.text(), f.options()));
        }
        self.focus = Focus::Editor;
    }

    fn find_jump_from_caret(&mut self) {
        let from = self.editor.selections().primary().start();
        let Some(f) = self.find.as_mut() else { return };
        f.session.refresh(self.editor.buffer());
        if let Some(m) = f.session.next(from) {
            f.current = f.session.matches().iter().position(|x| *x == m);
            self.editor.set_selections(SelectionSet::single(Selection::new(m.start, m.end)));
            self.reveal_offset(m.start);
        } else {
            f.current = None;
        }
    }

    fn find_step(&mut self, forward: bool) {
        if self.find.is_none() {
            self.open_find(false);
        }
        let sel = *self.editor.selections().primary();
        let Some(f) = self.find.as_mut() else { return };
        f.session.refresh(self.editor.buffer());
        let m = if forward { f.session.next(sel.end().max(sel.start() + usize::from(sel.is_empty()))) } else { f.session.prev(sel.start()) };
        let m = if forward && sel.is_empty() { f.session.next(sel.head) } else { m };
        if let Some(m) = m {
            f.current = f.session.matches().iter().position(|x| *x == m);
            self.editor.set_selections(SelectionSet::single(Selection::new(m.start, m.end)));
            self.reveal_offset(m.start);
        }
    }

    fn find_text_input(&mut self, s: &str) {
        let Some(f) = self.find.as_mut() else { return };
        let changed = f.field_mut().insert_text(s);
        let focus = f.focus;
        if changed && focus == FindFocus::Find {
            let q = f.find.text();
            f.session.set_query(&q);
            f.current = None;
            self.find_jump_from_caret();
        }
    }

    /// Returns true when the key was consumed by the find widget.
    fn find_key(&mut self, key: Key, mods: Mods) -> bool {
        let Some(f) = self.find.as_mut() else { return false };
        // option toggles
        if mods == Mods::ALT {
            match key {
                Key::Char('c') => f.toggle_case(),
                Key::Char('w') => f.toggle_word(),
                Key::Char('r') => f.toggle_regex(),
                Key::Char('l') => {
                    // find in selection: on takes the current selection, off lifts it
                    if f.session.scope.is_some() {
                        f.session.set_scope(None);
                    } else {
                        let s = self.editor.selections().primary();
                        if !s.is_empty() {
                            f.session.set_scope(Some(s.start()..s.end()));
                        }
                    }
                }
                _ => return false,
            }
            self.derived_version = None;
            self.refresh_derived();
            self.find_jump_from_caret();
            return true;
        }
        if mods == Mods::CTRL_ALT && key == Key::Enter {
            self.replace_all();
            return true;
        }
        let r = f.field_mut().key(key, mods);
        match r {
            FieldKey::Ignored => false,
            FieldKey::Handled => true,
            FieldKey::Changed => {
                if f.focus == FindFocus::Find {
                    let q = f.find.text();
                    f.session.set_query(&q);
                    f.current = None;
                    self.find_jump_from_caret();
                }
                true
            }
            FieldKey::Enter { shift } => {
                if f.focus == FindFocus::Replace {
                    self.replace_one();
                } else {
                    self.find_step(!shift);
                }
                true
            }
            FieldKey::Escape => {
                self.close_find();
                true
            }
            FieldKey::Tab { shift } => {
                let _ = shift;
                if f.show_replace {
                    f.focus = if f.focus == FindFocus::Find { FindFocus::Replace } else { FindFocus::Find };
                    f.field_mut().select_all();
                    true
                } else {
                    false
                }
            }
            FieldKey::Clipboard(t) => {
                self.events.push(ViewEvent::SetClipboard(t));
                true
            }
            FieldKey::RequestPaste => {
                self.events.push(ViewEvent::RequestPaste);
                true
            }
        }
    }

    pub fn replace_one(&mut self) {
        if self.options.read_only {
            return;
        }
        let Some(f) = self.find.as_mut() else { return };
        f.session.refresh(self.editor.buffer());
        let Some(matcher) = f.session.matcher().cloned() else { return };
        let template = f.replace.text();
        let sel = *self.editor.selections().primary();
        // Replace the selected match if the selection is one; else find next first.
        let cur = f.session.matches().iter().find(|m| m.start == sel.start() && m.end == sel.end()).cloned();
        match cur {
            Some(m) => {
                let edits = matcher.replace_edits(self.editor.buffer(), &template, Some(m.clone()));
                let after = edits.first().map_or(m.end, |e| e.start + e.text.chars().count());
                let _ = self.editor.doc.apply(edits, Some(SelectionSet::single(Selection::caret(after))), EditKind::Other);
                self.after_change();
                self.find_step(true);
            }
            None => self.find_step(true),
        }
    }

    pub fn replace_all(&mut self) {
        if self.options.read_only {
            return;
        }
        let Some(f) = self.find.as_mut() else { return };
        f.session.refresh(self.editor.buffer());
        let Some(matcher) = f.session.matcher().cloned() else { return };
        let edits = matcher.replace_edits(self.editor.buffer(), &f.replace.text(), f.session.scope.clone());
        if edits.is_empty() {
            return;
        }
        let sel = self.editor.selections().clone();
        let keep = sel.mapped_through(&edits);
        let _ = self.editor.doc.apply(edits, Some(keep), EditKind::Other);
        self.after_change();
    }

    // ---- palette ------------------------------------------------------------------------------

    fn open_palette(&mut self) {
        let table = action_table(self.page_rows());
        let items: Vec<PickerItem> = table
            .iter()
            .enumerate()
            .filter(|(_, a)| !matches!(a.action, Action::Escape))
            // Rows that only exist to give a second key to an action are not listed twice.
            .filter(|(_, a)| !a.label.contains('('))
            .map(|(_, a)| PickerItem {
                label: a.label.to_string(),
                detail: a.keys.map(|(k, m)| describe_keys(k, m)).unwrap_or_default(),
                data: PickerData::Run(a.action.clone()),
            })
            .collect();
        self.picker = Some(Picker::new(PickerMode::Commands, "Type the name of a command to run", items));
    }

    fn picker_key(&mut self, key: Key, mods: Mods) {
        let rows = 10;
        let Some(p) = self.picker.as_mut() else { return };
        match p.key(key, mods, rows) {
            PickerOutcome::None => {}
            PickerOutcome::Close => {
                self.picker = None;
                self.host_prompt = false;
            }
            PickerOutcome::Choose(PickerData::Run(a)) => {
                self.picker = None;
                self.run_action(a);
            }
            PickerOutcome::Choose(PickerData::Line(l)) => {
                self.picker = None;
                let off = self.editor.buffer().line_start(l);
                self.jump_to(off);
            }
            PickerOutcome::Choose(PickerData::Custom(i)) => {
                self.picker = None;
                self.events.push(ViewEvent::PickerChosen(i));
            }
            PickerOutcome::Choose(PickerData::Offset(o)) => {
                self.picker = None;
                self.jump_to(o.min(self.editor.buffer().len_chars()));
            }
            PickerOutcome::Submit(text) => {
                self.picker = None;
                if let Some(offset) = self.input_for.take() {
                    let name = text.trim().to_string();
                    if !name.is_empty() {
                        self.events.push(ViewEvent::RequestRename { offset, new_name: name });
                    }
                } else if std::mem::take(&mut self.host_prompt) {
                    self.events.push(ViewEvent::PromptSubmitted(text));
                }
            }
            PickerOutcome::Goto(text) => {
                if let Some(off) = parse_goto(self.editor.buffer(), &text) {
                    self.picker = None;
                    self.jump_to(off);
                }
            }
            PickerOutcome::Clipboard(t) => self.events.push(ViewEvent::SetClipboard(t)),
            PickerOutcome::RequestPaste => self.events.push(ViewEvent::RequestPaste),
        }
    }

    /// Move the caret to `offset` and scroll it into view, centered if far away.
    pub fn jump_to(&mut self, offset: usize) {
        self.editor.set_selections(SelectionSet::single(Selection::caret(offset)));
        let line = self.editor.buffer().offset_to_position(offset).line;
        if self.folds.reveal(line) {
            self.sync_fold_anchors();
        }
        self.sync_layout();
        let g = self.geometry();
        let row = self.line_row(line) as f32;
        let (top, bottom) = (row * g.line_h, (row + 1.0) * g.line_h);
        if top < self.scroll_y || bottom > self.scroll_y + g.text.h {
            self.scroll_y = (top - g.text.h / 2.0 + g.line_h / 2.0).max(0.0);
        }
        self.clamp_scroll();
        self.reveal_caret();
        self.focus = Focus::Editor;
    }

    // ---- mouse ------------------------------------------------------------------------------------

    fn on_wheel(&mut self, dx: f32, dy: f32, mods: Mods) {
        self.menu = None;
        if mods.ctrl {
            self.zoom(if dy < 0.0 { 1.0 } else { -1.0 });
            return;
        }
        let (dx, dy) = if mods.shift && dx == 0.0 { (dy, 0.0) } else { (dx, dy) };
        self.scroll_y += dy;
        self.scroll_x += dx;
        self.hover = None;
        self.hover_pending = None;
        self.clamp_scroll();
    }

    fn on_mouse_move(&mut self, x: f32, y: f32, _mods: Mods) {
        self.mouse = Some((x, y));
        let g = self.geometry();
        if let Some((_, rows)) = self.menu_rects() {
            let hit = rows.iter().position(|r| r.contains(x, y));
            if let Some(m) = self.menu.as_mut() {
                m.hover(hit);
            }
            return;
        }
        match self.drag {
            Drag::Text { lo, hi, unit } => {
                // Dragging past an edge scrolls.
                if y < g.text.y {
                    self.scroll_y -= (g.text.y - y).min(g.line_h * 2.0) * 0.5 + 1.0;
                } else if y > g.text.bottom() {
                    self.scroll_y += (y - g.text.bottom()).min(g.line_h * 2.0) * 0.5 + 1.0;
                }
                self.clamp_scroll();
                let off = self.offset_at(x, y.clamp(g.text.y, g.text.bottom() - 1.0));
                let (a, b) = self.unit_range(off, unit);
                let sel = if off < lo { Selection::new(hi, a) } else { Selection::new(lo, b) };
                let set = match &self.drag_base {
                    Some(base) => base.with_added(sel),
                    None => SelectionSet::single(sel),
                };
                self.editor.set_selections(set);
                return;
            }
            Drag::Move { lo, hi, px, py, active, .. } => {
                self.drag_copy = _mods.ctrl;
                let active = active || (x - px).abs() > 4.0 || (y - py).abs() > 4.0;
                if y < g.text.y {
                    self.scroll_y -= (g.text.y - y).min(g.line_h * 2.0) * 0.5 + 1.0;
                } else if y > g.text.bottom() {
                    self.scroll_y += (y - g.text.bottom()).min(g.line_h * 2.0) * 0.5 + 1.0;
                }
                self.clamp_scroll();
                let drop = self.offset_at(x, y.clamp(g.text.y, g.text.bottom() - 1.0));
                self.drag = Drag::Move { lo, hi, px, py, active, drop };
                return;
            }
            Drag::Gutter { anchor_line } => {
                let buf = self.editor.buffer();
                let line = self.row_line_seg(self.row_at_y(y)).0.min(buf.len_lines() - 1);
                let (a, b) = (anchor_line.min(line), anchor_line.max(line));
                let start = buf.line_start(a);
                let end = buf.line_end_with_break(b);
                self.editor.set_selections(SelectionSet::single(if line < anchor_line { Selection::new(end, start) } else { Selection::new(start, end) }));
                return;
            }
            Drag::Minimap => {
                self.scroll_to_minimap_y(y);
                return;
            }
            Drag::VBar { grab } => {
                let (track, thumb) = self.vbar_metrics();
                let range = (track - thumb).max(1.0);
                let ratio = ((y - g.vbar.y - grab) / range).clamp(0.0, 1.0);
                self.scroll_y = ratio * self.max_scroll_y(&g);
                self.clamp_scroll();
                return;
            }
            Drag::HBar { grab } => {
                let (track, thumb) = self.hbar_metrics();
                let range = (track - thumb).max(1.0);
                let ratio = ((x - g.text.x - grab) / range).clamp(0.0, 1.0);
                self.scroll_x = ratio * self.max_scroll_x(&g);
                self.clamp_scroll();
                return;
            }
            Drag::None => {}
        }
        // Hover tracking over text.
        if g.text.contains(x, y) && self.picker.is_none() {
            let off = self.offset_at(x, y);
            let key = word_at(self.editor.buffer(), off).map_or(off, |w| w.0);
            let same = self.hover.as_ref().is_some_and(|h| word_at(self.editor.buffer(), h.offset).map_or(h.offset, |w| w.0) == key)
                || self.hover_pending.is_some_and(|(o, _)| word_at(self.editor.buffer(), o).map_or(o, |w| w.0) == key);
            if !same {
                self.hover = None;
                self.hover_asked = None;
                self.hover_pending = Some((off, self.now));
            }
        } else {
            self.hover_pending = None;
            if self.hover.is_some() && !g.text.contains(x, y) {
                self.hover = None;
            }
        }
    }

    fn unit_range(&self, off: usize, unit: Unit) -> (usize, usize) {
        let buf = self.editor.buffer();
        match unit {
            Unit::Char => (off, off),
            Unit::Word => word_at(buf, off).unwrap_or((off, off)),
            Unit::Line => {
                let l = buf.offset_to_position(off).line;
                (buf.line_start(l), buf.line_end_with_break(l))
            }
        }
    }

    pub fn vbar_metrics(&self) -> (f32, f32) {
        let g = self.geometry();
        let content = self.max_scroll_y(&g) + g.text.h;
        let track = g.vbar.h;
        let thumb = (track * g.text.h / content.max(1.0)).clamp(20.0 * self.scale, track);
        (track, thumb)
    }

    pub fn hbar_metrics(&self) -> (f32, f32) {
        let g = self.geometry();
        let content = self.max_scroll_x(&g) + g.text.w;
        let track = g.text.w;
        let thumb = (track * g.text.w / content.max(1.0)).clamp(20.0 * self.scale, track);
        (track, thumb)
    }

    /// Scroll position of the minimap's drawn content, in minimap pixels.
    pub fn minimap_offset(&self, g: &Geometry) -> f32 {
        let Some(m) = g.minimap else { return 0.0 };
        let content = self.total_rows() as f32 * self.minimap_line_h();
        let max = self.max_scroll_y(g).max(1.0);
        if content <= m.h { 0.0 } else { (self.scroll_y / max) * (content - m.h) }
    }

    pub fn minimap_line_h(&self) -> f32 {
        (2.0 * self.scale).max(2.0)
    }

    fn scroll_to_minimap_y(&mut self, y: f32) {
        let g = self.geometry();
        let off = self.minimap_offset(&g);
        let row = (y + off) / self.minimap_line_h();
        self.scroll_y = row * g.line_h - g.text.h / 2.0;
        self.clamp_scroll();
    }

    fn on_mouse_down(&mut self, x: f32, y: f32, button: MouseButton, mods: Mods) {
        self.hover = None;
        self.hover_pending = None;
        if let Some(handled) = self.overlay_click(x, y, button) {
            if handled {
                return;
            }
        }
        if self.completion.is_some() {
            self.completion = None;
        }
        let g = self.geometry();
        if button != MouseButton::Left {
            if button == MouseButton::Right && g.text.contains(x, y) {
                let off = self.offset_at(x, y);
                let sel = self.editor.selections().iter().any(|s| s.contains(off) && !s.is_empty());
                if !sel {
                    self.editor.set_selections(SelectionSet::single(Selection::caret(off)));
                }
                self.open_context_menu(x, y);
            }
            return;
        }
        if let Some(bar) = g.crumbs.filter(|b| b.contains(x, y)) {
            let _ = bar;
            if let Some((_, _, Some(off))) = self.crumb_rects(&g).into_iter().find(|(r, _, _)| x >= r.x && x < r.right()) {
                self.jump_to(off);
            }
            return;
        }
        let pinned = self.sticky_lines();
        if !pinned.is_empty() && y >= g.text.y && y < g.text.y + pinned.len() as f32 * g.line_h && x < g.vbar.x && !g.gutter.contains(x, y) {
            let line = pinned[((y - g.text.y) / g.line_h) as usize];
            let off = self.editor.buffer().line_start(line);
            self.jump_to(off);
            return;
        }
        // scrollbars and minimap
        if g.vbar.contains(x, y) {
            let (_, thumb) = self.vbar_metrics();
            let range = (g.vbar.h - thumb).max(1.0);
            let top = g.vbar.y + (self.scroll_y / self.max_scroll_y(&g).max(1.0)) * range;
            if y >= top && y <= top + thumb {
                self.drag = Drag::VBar { grab: y - top };
            } else {
                self.scroll_y += if y < top { -g.text.h } else { g.text.h };
                self.clamp_scroll();
            }
            return;
        }
        if g.hbar.is_some_and(|h| h.contains(x, y)) {
            let (_, thumb) = self.hbar_metrics();
            let range = (g.text.w - thumb).max(1.0);
            let left = g.text.x + (self.scroll_x / self.max_scroll_x(&g).max(1.0)) * range;
            self.drag = Drag::HBar { grab: (x - left).clamp(0.0, thumb) };
            if x < left || x > left + thumb {
                self.scroll_x += if x < left { -g.text.w } else { g.text.w };
                self.clamp_scroll();
            }
            return;
        }
        if g.minimap.is_some_and(|m| m.contains(x, y)) {
            self.drag = Drag::Minimap;
            self.scroll_to_minimap_y(y);
            return;
        }
        // gutter
        if x < g.text.x {
            self.focus = Focus::Editor;
            let buf = self.editor.buffer();
            let line = self.row_line_seg(self.row_at_y(y)).0.min(buf.len_lines() - 1);
            if self.options.folding && x >= g.fold_x && self.folds.region_starting_at(line).is_some() {
                self.folds.toggle(line);
                self.sync_fold_anchors();
                self.keep_caret_visible_after_fold();
                return;
            }
            let (s, e) = (buf.line_start(line), buf.line_end_with_break(line));
            self.editor.set_selections(SelectionSet::single(Selection::new(s, e)));
            self.drag = Drag::Gutter { anchor_line: line };
            return;
        }
        if !g.text.contains(x, y) {
            return;
        }
        self.focus = Focus::Editor;
        let off = self.offset_at(x, y);
        let count = match self.last_click {
            Some((t, lx, ly, c)) if self.now.duration_since(t) < DOUBLE_CLICK && (lx - x).abs() < 4.0 && (ly - y).abs() < 4.0 => (c % 3) + 1,
            _ => 1,
        };
        self.last_click = Some((self.now, x, y, count));
        self.blink_epoch = self.now;
        if mods.ctrl && count == 1 && !mods.alt && self.features.definition {
            self.editor.set_selections(SelectionSet::single(Selection::caret(off)));
            self.events.push(ViewEvent::RequestDefinition { offset: off });
            return;
        }
        // pressing on selected text starts a drag-and-drop (or collapses to a caret on a plain click)
        if count == 1 && !mods.shift && !mods.alt && !mods.ctrl && !self.options.read_only {
            let under = self.offset_at(x - g.cell_w * 0.5 + 0.01, y);
            if let Some(s) = self.editor.selections().iter().find(|s| !s.is_empty() && s.start() <= under && under < s.end()) {
                self.drag = Drag::Move { lo: s.start(), hi: s.end(), px: x, py: y, active: false, drop: off };
                self.drag_copy = false;
                self.drag_base = None;
                return;
            }
        }
        let unit = match count {
            1 => Unit::Char,
            2 => Unit::Word,
            _ => Unit::Line,
        };
        let (a, b) = self.unit_range(off, unit);
        let mut sels = self.editor.selections().clone();
        self.drag_base = None;
        if mods.shift && count == 1 {
            let p = *sels.primary();
            let anchor = p.anchor;
            sels = SelectionSet::single(Selection::new(anchor, off));
            self.drag = Drag::Text { lo: anchor.min(off), hi: anchor.max(off), unit };
        } else if mods.alt {
            self.drag_base = Some(sels.clone());
            sels = sels.with_added(Selection::new(a, b));
            self.drag = Drag::Text { lo: a, hi: b, unit };
        } else {
            sels = SelectionSet::single(Selection::new(a, b));
            self.drag = Drag::Text { lo: a, hi: b, unit };
        }
        self.editor.set_selections(sels);
        self.editor.doc.break_undo_group();
    }

    fn on_mouse_up(&mut self, _x: f32, _y: f32) {
        let drag = std::mem::replace(&mut self.drag, Drag::None);
        let Drag::Move { lo, hi, active, drop, .. } = drag else { return };
        if !active {
            // it was a plain click inside the selection
            self.editor.set_selections(SelectionSet::single(Selection::caret(drop)));
            self.blink_epoch = self.now;
            return;
        }
        if self.drag_copy || drop < lo || drop > hi {
            self.drop_text(lo, hi, drop, self.drag_copy);
        }
    }

    /// Move (or copy) `lo..hi` to `at`, as one undo step. The result stays selected.
    pub fn drop_text(&mut self, lo: usize, hi: usize, at: usize, copy: bool) {
        if self.options.read_only || lo >= hi {
            return;
        }
        let text = self.editor.buffer().slice_to_string(lo..hi);
        let len = hi - lo;
        let mut edits = Vec::new();
        let new_start;
        if copy {
            edits.push(Edit::replace(at, at, text));
            new_start = at;
        } else if at < lo {
            edits.push(Edit::replace(at, at, text));
            edits.push(Edit::replace(lo, hi, String::new()));
            new_start = at;
        } else {
            edits.push(Edit::replace(lo, hi, String::new()));
            edits.push(Edit::replace(at, at, text));
            new_start = at - len;
        }
        // for a copy the old text stays, and the new copy is selected where it landed
        let sel = SelectionSet::single(Selection::new(new_start, new_start + len));
        self.editor.doc.break_undo_group();
        let _ = self.editor.doc.apply(edits, Some(sel), EditKind::Other);
        self.editor.doc.break_undo_group();
        self.after_edit_command();
    }

    /// Where a dragged piece of text would land, while a text drag is in progress.
    pub fn drop_target(&self) -> Option<usize> {
        match self.drag {
            Drag::Move { active: true, drop, .. } => Some(drop),
            _ => None,
        }
    }

    fn overlay_click(&mut self, _x: f32, _y: f32, _b: MouseButton) -> Option<bool> {
        let (x, y) = (_x, _y);
        if let Some((panel, rows)) = self.menu_rects() {
            if let Some(i) = rows.iter().position(|r| r.contains(x, y)) {
                if _b == MouseButton::Left {
                    if let Some(m) = self.menu.as_mut() {
                        m.hover(Some(i));
                    }
                    self.menu_run_selected();
                }
                return Some(true);
            }
            self.menu = None;
            // a click on the menu's own padding is swallowed; elsewhere it falls through
            return if panel.contains(x, y) { Some(true) } else { None };
        }
        if let Some(rects) = self.picker_rects() {
            if !rects.panel.contains(x, y) {
                self.picker = None;
                return Some(true);
            }
            for (i, r) in rects.rows.iter().enumerate() {
                if r.contains(x, y) {
                    let p = self.picker.as_mut().unwrap();
                    p.selected = p.scroll + i;
                    self.picker_key(Key::Enter, Mods::NONE);
                    return Some(true);
                }
            }
            return Some(true);
        }
        if let Some(r) = self.find_rects() {
            if !r.widget.contains(x, y) {
                if self.find.is_some() {
                    self.focus = Focus::Editor;
                }
                return None;
            }
            self.focus = Focus::Find;
            if r.close.contains(x, y) {
                self.close_find();
            } else if r.in_selection.contains(x, y) {
                self.find_key(Key::Char('l'), Mods::ALT);
            } else if r.case.contains(x, y) {
                self.find_key(Key::Char('c'), Mods::ALT);
            } else if r.word.contains(x, y) {
                self.find_key(Key::Char('w'), Mods::ALT);
            } else if r.regex.contains(x, y) {
                self.find_key(Key::Char('r'), Mods::ALT);
            } else if r.next.contains(x, y) {
                self.find_step(true);
            } else if r.prev.contains(x, y) {
                self.find_step(false);
            } else if r.toggle_replace.contains(x, y) {
                if let Some(f) = self.find.as_mut() {
                    f.show_replace = !f.show_replace;
                }
            } else if r.replace_one.contains(x, y) {
                self.replace_one();
            } else if r.replace_all.contains(x, y) {
                self.replace_all();
            } else if r.find_input.contains(x, y) {
                if let Some(f) = self.find.as_mut() {
                    f.focus = FindFocus::Find;
                }
            } else if r.replace_input.contains(x, y) {
                if let Some(f) = self.find.as_mut() {
                    f.focus = FindFocus::Replace;
                }
            }
            return Some(true);
        }
        if let Some((rect, rows)) = self.completion_rects() {
            if rect.contains(x, y) {
                for (i, r) in rows.iter().enumerate() {
                    if r.contains(x, y) {
                        if let Some(p) = self.completion.as_mut() {
                            p.selected = p.scroll + i;
                        }
                        self.accept_completion();
                        break;
                    }
                }
                return Some(true);
            }
        }
        None
    }

    // ---- status ------------------------------------------------------------------------------------

    /// "Ln 3, Col 5" style text for the status bar.
    pub fn position_text(&self) -> String {
        let buf = self.editor.buffer();
        let p = *self.editor.selections().primary();
        let pos = buf.offset_to_position(p.head);
        let col = buf.visual_column(pos.line, pos.col, self.editor.config.tab_size) + 1;
        let mut s = format!("Ln {}, Col {}", pos.line + 1, col);
        if !p.is_empty() {
            s.push_str(&format!(" ({} selected)", p.len()));
        }
        if self.editor.selections().is_multi() {
            s = format!("{} cursors", self.editor.selections().len());
        }
        s
    }

    pub fn page_up_down(&mut self, up: bool) {
        let g = self.geometry();
        self.scroll_y += if up { -g.text.h } else { g.text.h };
        self.clamp_scroll();
    }

    pub fn select_motion(&mut self, m: Motion) {
        self.run_action(Action::Edit(Command::Move { motion: m, select: false }));
    }
}
