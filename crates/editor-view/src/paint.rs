//! Turning an `EditorView` into a `Frame`, plus the layout rectangles of the
//! overlays (shared with hit testing in `view.rs`).

use crate::frame::{Color, Frame, GlyphStyle, Item, Layer, Rect};
use crate::view::{EditorView, Focus, Geometry};
use crate::widgets::{FindFocus, LineMarkKind, PickerMode, Severity, TextField};
use editor_syntax::Span;
use unicode_width::UnicodeWidthChar;

/// Collects draw items into layers. Hosts use it to paint their own panels
/// (explorer, terminal, status line) in the same display list as the editor.
pub struct Canvas {
    layers: Vec<Layer>,
    cur: Layer,
    cell_w: f32,
}

impl Canvas {
    /// `cell_w` is the advance of one character cell (`GlyphCache::metrics().cell_width`).
    pub fn new(cell_w: f32) -> Self {
        Self { layers: Vec::new(), cur: Layer::default(), cell_w }
    }

    pub fn layer(&mut self, clip: Option<Rect>) {
        let old = std::mem::replace(&mut self.cur, Layer { clip, items: Vec::new() });
        if !old.items.is_empty() {
            self.layers.push(old);
        }
    }

    pub fn rect(&mut self, r: Rect, color: Color) {
        if r.w > 0.0 && r.h > 0.0 && color.a > 0 {
            self.cur.items.push(Item::Rect { rect: r, color });
        }
    }

    pub fn border(&mut self, r: Rect, t: f32, color: Color) {
        self.rect(Rect::new(r.x, r.y, r.w, t), color);
        self.rect(Rect::new(r.x, r.bottom() - t, r.w, t), color);
        self.rect(Rect::new(r.x, r.y + t, t, r.h - 2.0 * t), color);
        self.rect(Rect::new(r.right() - t, r.y + t, t, r.h - 2.0 * t), color);
    }

    pub fn glyph(&mut self, x: f32, y: f32, ch: char, color: Color) {
        self.cur.items.push(Item::Glyph { x, y, ch, style: GlyphStyle::default(), color });
    }

    /// Draw plain UI text; returns the x after the last char.
    pub fn text(&mut self, x: f32, y: f32, s: &str, color: Color) -> f32 {
        let mut x = x;
        for ch in s.chars() {
            let w = ch.width().unwrap_or(0);
            if w > 0 && !ch.is_whitespace() {
                self.glyph(x, y, ch, color);
            }
            x += w as f32 * self.cell_w;
        }
        x
    }

    pub fn finish(mut self) -> Vec<Layer> {
        if !self.cur.items.is_empty() {
            self.layers.push(self.cur);
        }
        self.layers
    }
}

/// Highlight spans for arbitrary (ascending) lines, fetched in contiguous runs.
pub(crate) fn spans_runs(h: &editor_syntax::Highlighter, buf: &editor_core::Buffer, lines: &[usize]) -> Vec<Vec<Span>> {
    let mut out = Vec::with_capacity(lines.len());
    let mut i = 0;
    while i < lines.len() {
        let mut j = i;
        while j + 1 < lines.len() && lines[j + 1] == lines[j] + 1 {
            j += 1;
        }
        let mut v = h.spans_for_lines(buf, lines[i], lines[j] + 1);
        v.resize(j - i + 1, Vec::new());
        out.extend(v);
        i = j + 1;
    }
    out
}

pub fn text_cells(s: &str) -> usize {
    s.chars().map(|c| c.width().unwrap_or(0)).sum()
}

/// Cut `s` to at most `max` cells, ending with `…` when it was cut.
pub fn fit(s: &str, max: usize) -> String {
    if text_cells(s) <= max {
        return s.to_string();
    }
    let mut out = String::new();
    let mut w = 0;
    for c in s.chars() {
        let cw = c.width().unwrap_or(0);
        if w + cw + 1 > max {
            break;
        }
        out.push(c);
        w += cw;
    }
    out.push('…');
    out
}

/// One display row of the viewport: a buffer line, or one wrapped piece of it.
#[derive(Clone, Copy, Debug)]
struct VRow {
    line: usize,
    y: f32,
    seg: crate::wrap::Seg,
    /// Index of the segment within its line (0 = first row).
    si: usize,
    /// Is this the last row of its line?
    last: bool,
}

#[derive(Clone, Debug)]
pub struct FindRects {
    pub widget: Rect,
    pub toggle_replace: Rect,
    pub find_input: Rect,
    pub replace_input: Rect,
    pub in_selection: Rect,
    pub case: Rect,
    pub word: Rect,
    pub regex: Rect,
    pub status: Rect,
    pub prev: Rect,
    pub next: Rect,
    pub close: Rect,
    pub replace_one: Rect,
    pub replace_all: Rect,
}

#[derive(Clone, Debug)]
pub struct PickerRects {
    pub panel: Rect,
    pub input: Rect,
    pub rows: Vec<Rect>,
}

const PICKER_ROWS: usize = 10;
const COMPLETION_ROWS: usize = 8;

impl EditorView {
    pub(crate) fn find_rects(&self) -> Option<FindRects> {
        let f = self.find.as_ref()?;
        let g = self.geometry();
        let s = self.scale;
        let (cw, lh) = (g.cell_w, g.line_h);
        let row_h = (lh * 1.5).round();
        let pad = (6.0 * s).round();
        let gap = (4.0 * s).round();
        let w = (g.text.w - 20.0 * s).min((48.0 * cw).round()).max(200.0);
        let x = g.text.right() - w - (8.0 * s).round();
        let h = pad * 2.0 + row_h * if f.show_replace { 2.0 } else { 1.0 } + if f.show_replace { gap } else { 0.0 };
        let widget = Rect::new(x, g.text.y, w, h);
        let bw = (cw * 2.4).round();
        let y1 = widget.y + pad;
        let y2 = y1 + row_h + gap;
        let mut cur = widget.right() - pad;
        let close = Rect::new(cur - bw, y1, bw, row_h);
        cur -= bw;
        let next = Rect::new(cur - bw, y1, bw, row_h);
        cur -= bw;
        let prev = Rect::new(cur - bw, y1, bw, row_h);
        cur -= bw + gap;
        let status = Rect::new(cur - 9.0 * cw, y1, 9.0 * cw, row_h);
        cur -= 9.0 * cw;
        let regex = Rect::new(cur - bw, y1, bw, row_h);
        cur -= bw;
        let word = Rect::new(cur - bw, y1, bw, row_h);
        cur -= bw;
        let case = Rect::new(cur - bw, y1, bw, row_h);
        cur -= bw;
        let in_selection = Rect::new(cur - bw, y1, bw, row_h);
        cur -= bw;
        let arrow_w = (cw * 2.0).round();
        let toggle_replace = Rect::new(widget.x + pad, y1, arrow_w, if f.show_replace { row_h * 2.0 + gap } else { row_h });
        let in_x = widget.x + pad + arrow_w + gap;
        let find_input = Rect::new(in_x, y1, (cur - gap - in_x).max(40.0), row_h);
        let replace_all = Rect::new(widget.right() - pad - bw, y2, bw, row_h);
        let replace_one = Rect::new(replace_all.x - bw, y2, bw, row_h);
        let replace_input = Rect::new(in_x, y2, (replace_one.x - gap - in_x).max(40.0), row_h);
        Some(FindRects { widget, toggle_replace, find_input, replace_input, in_selection, case, word, regex, status, prev, next, close, replace_one, replace_all })
    }

    pub(crate) fn picker_rects(&self) -> Option<PickerRects> {
        let p = self.picker.as_ref()?;
        let g = self.geometry();
        let s = self.scale;
        let (cw, lh) = (g.cell_w, g.line_h);
        let w = (self.width - 40.0 * s).min((64.0 * cw).round()).max(200.0);
        let x = ((self.width - w) / 2.0).round();
        let pad = (6.0 * s).round();
        let in_h = (lh * 1.6).round();
        let row_h = (lh * 1.4).round();
        let n = p.filtered.len().min(PICKER_ROWS);
        let hint_h = if matches!(p.mode, PickerMode::GotoLine | PickerMode::Input) { row_h } else { 0.0 };
        let h = pad * 2.0 + in_h + hint_h + if n > 0 { pad + n as f32 * row_h } else { 0.0 };
        let panel = Rect::new(x, (6.0 * s).round(), w, h);
        let input = Rect::new(panel.x + pad, panel.y + pad, w - 2.0 * pad, in_h);
        let top = input.bottom() + pad;
        let rows = (0..n).map(|i| Rect::new(panel.x, top + i as f32 * row_h, w, row_h)).collect();
        Some(PickerRects { panel, input, rows })
    }

    pub(crate) fn completion_rects(&self) -> Option<(Rect, Vec<Rect>)> {
        let p = self.completion.as_ref()?;
        let g = self.geometry();
        let caret = self.caret_rect();
        let cw = g.cell_w;
        let longest = p
            .shown
            .iter()
            .map(|&i| text_cells(&p.all[i].label) + 2 + text_cells(&p.all[i].detail).min(24))
            .max()
            .unwrap_or(10);
        let w = ((longest + 6).clamp(24, 64) as f32 * cw).round();
        let n = p.shown.len().min(COMPLETION_ROWS);
        let row_h = g.line_h;
        let h = n as f32 * row_h + 2.0;
        let mut x = caret.x;
        if x + w > self.width - 4.0 {
            x = (self.width - w - 4.0).max(0.0);
        }
        let below = caret.bottom() + h <= g.text.bottom();
        let y = if below { caret.bottom() } else { (caret.y - h).max(0.0) };
        let rect = Rect::new(x, y, w, h);
        let rows = (0..n).map(|i| Rect::new(x + 1.0, y + 1.0 + i as f32 * row_h, w - 2.0, row_h)).collect();
        Some((rect, rows))
    }

    /// Render the current state.
    pub fn paint(&mut self) -> Frame {
        self.clamp_scroll();
        self.plan_ligatures();
        if let Some(f) = self.find.as_mut() {
            f.session.refresh(self.editor.buffer());
        }
        self.grow_max_line_len();
        let g = self.geometry();
        let mut cv = Canvas::new(g.cell_w);
        let profile = std::env::var_os("KODEMILL_PAINT_PROFILE").is_some();
        let mut mark = std::time::Instant::now();
        let mut lap = |name: &str| {
            if profile {
                eprintln!("paint {name}: {:?}", mark.elapsed());
                mark = std::time::Instant::now();
            }
        };
        self.paint_text_area(&mut cv, &g);
        lap("text");
        self.paint_gutter(&mut cv, &g);
        lap("gutter");
        self.paint_minimap(&mut cv, &g);
        lap("minimap");
        self.paint_sticky(&mut cv, &g);
        self.paint_crumbs(&mut cv, &g);
        self.paint_scrollbars(&mut cv, &g);
        lap("scrollbars");
        self.paint_status(&mut cv, &g);
        lap("status");
        cv.layer(None);
        self.paint_signature(&mut cv, &g);
        self.paint_completion(&mut cv, &g);
        self.paint_hover(&mut cv, &g);
        self.paint_peek(&mut cv, &g);
        self.paint_find(&mut cv, &g);
        self.paint_picker(&mut cv, &g);
        self.paint_menu(&mut cv, &g);
        lap("overlays");
        Frame { width: self.width.round() as u32, height: self.height.round() as u32, clear: self.theme.background, layers: cv.finish() }
    }

    /// Every display row in the viewport, top to bottom.
    /// Ask the font how the symbol runs of the visible text should look, and
    /// remember which cells draw a ligature glyph instead of their character.
    fn plan_ligatures(&mut self) {
        self.lig_map.clear();
        if !self.options.ligatures {
            return;
        }
        let g = self.geometry();
        for r in self.visible_rows(&g) {
            if self.bidi_line(r.line).is_some() {
                continue;
            }
            let chars: Vec<char> = self.editor.buffer().line_text(r.line).chars().collect();
            let end = r.seg.end_col.min(chars.len());
            let mut i = r.seg.start_col;
            while i < end {
                let c = chars[i];
                let sym = |c: char| c.is_ascii_punctuation() && !matches!(c, '"' | '\'' | '`' | '_');
                let mut j = i + 1;
                if sym(c) {
                    while j < end && sym(chars[j]) {
                        j += 1;
                    }
                } else if c == 'w' {
                    while j < end && chars[j] == 'w' {
                        j += 1;
                    }
                    if j - i < 3 {
                        i = j;
                        continue;
                    }
                    // "www" ligates inside longer words too, but only as a group of three
                    j = i + 3;
                } else {
                    i += 1;
                    continue;
                }
                let token: String = chars[i..j].iter().collect();
                if let Some(plan) = self.glyphs.token_glyphs(&token, crate::frame::GlyphStyle::default()) {
                    for cell in 0..token.len() {
                        self.lig_map.insert((r.line, i + cell), None);
                    }
                    for tg in plan.iter() {
                        self.lig_map.insert((r.line, i + tg.cell), Some(tg.ch));
                    }
                }
                i = j;
            }
        }
    }

    fn visible_rows(&self, g: &Geometry) -> Vec<VRow> {
        let rows = self.total_rows();
        let first = (self.scroll_y / g.line_h).floor() as usize;
        let last = (((self.scroll_y + g.text.h) / g.line_h).ceil() as usize).min(rows);
        self.rows_between(first, last, |r| g.text.y + r as f32 * g.line_h - self.scroll_y)
    }

    fn rows_between(&self, first: usize, last: usize, y_of: impl Fn(usize) -> f32) -> Vec<VRow> {
        let mut out = Vec::with_capacity(last.saturating_sub(first));
        let mut cache: Option<(usize, Vec<crate::wrap::Seg>)> = None;
        for r in first..last {
            let (line, si) = self.row_line_seg(r);
            if cache.as_ref().map(|c| c.0) != Some(line) {
                cache = Some((line, self.line_segs(line)));
            }
            let segs = &cache.as_ref().unwrap().1;
            let si = si.min(segs.len() - 1);
            out.push(VRow { line, y: y_of(r), seg: segs[si], si, last: si + 1 == segs.len() });
        }
        out
    }

    /// Highlight spans for the given lines, fetched in contiguous runs.
    fn spans_for(&self, lines: &[usize]) -> Vec<Vec<Span>> {
        spans_runs(&self.highlighter, self.editor.buffer(), lines)
    }

    /// x of char column `col` of `row`'s line, as drawn on that row.
    fn row_x(&self, g: &Geometry, row: &VRow, col: usize) -> f32 {
        let vis = self.cell_of(row.line, col);
        g.text.x + g.text_pad - self.scroll_x + (row.seg.indent + vis.saturating_sub(row.seg.start_vis)) as f32 * g.cell_w
    }

    /// Left edge of the cell holding char column `col` (unlike `row_x`, which
    /// is where a caret before it sits: the right edge for right-to-left characters).
    fn cell_left(&self, g: &Geometry, row: &VRow, col: usize) -> f32 {
        match self.bidi_line(row.line) {
            Some(b) if col < b.start.len() => g.text.x + g.text_pad - self.scroll_x + b.start[col] as f32 * g.cell_w,
            _ => self.row_x(g, row, col),
        }
    }

    /// Horizontal extents `(left, right)` covering the char columns `a..b` of
    /// a row: one for ordinary text, one per visual run in right-to-left text.
    fn range_x(&self, g: &Geometry, row: &VRow, a: usize, b: usize) -> Vec<(f32, f32)> {
        match self.bidi_line(row.line) {
            Some(bd) => {
                let x0 = g.text.x + g.text_pad - self.scroll_x;
                bd.ranges(a, b).into_iter().map(|(s, e)| (x0 + s as f32 * g.cell_w, x0 + e as f32 * g.cell_w)).collect()
            }
            None => vec![(self.row_x(g, row, a), self.row_x(g, row, b))],
        }
    }

    /// The part of the line range `a..b` (char columns) that this row shows.
    fn clip(row: &VRow, a: usize, b: usize) -> Option<(usize, usize)> {
        let (a, b) = (a.max(row.seg.start_col), b.min(row.seg.end_col));
        (a <= b).then_some((a, b))
    }

    /// The row that draws char column `col` of `line`.
    fn row_for<'a>(rows: &'a [VRow], line: usize, col: usize) -> Option<&'a VRow> {
        rows.iter().find(|r| r.line == line && col >= r.seg.start_col && (col < r.seg.end_col || r.last))
    }

    fn paint_text_area(&self, cv: &mut Canvas, g: &Geometry) {
        let th = &self.theme;
        let buf = self.editor.buffer();
        let tab = self.editor.config.tab_size;
        cv.layer(Some(g.text));
        let vis = self.visible_rows(g);
        if vis.is_empty() {
            return;
        }
        let mut lines: Vec<usize> = vis.iter().map(|v| v.line).collect();
        lines.dedup();
        let spans = self.spans_for(&lines);
        let sels = self.editor.selections();
        let focused = self.window_focused;
        let first_off = buf.line_start(lines[0]);
        let last_off = buf.line_end_with_break(*lines.last().unwrap());
        let x0 = g.text.x + g.text_pad - self.scroll_x;
        let cw = g.cell_w;
        let right = g.text.right();

        // current line (every row of a wrapped line)
        let caret_lines: Vec<usize> = sels.iter().filter(|s| s.is_empty()).map(|s| buf.offset_to_position(s.head).line).collect();
        for r in &vis {
            if caret_lines.contains(&r.line) {
                cv.rect(Rect::new(g.text.x, r.y, g.text.w, g.line_h), th.line_highlight);
            }
        }

        // other occurrences of the word under the caret
        if self.options.word_highlight && !sels.is_multi() {
            let s = sels.primary();
            if let Some((a, b)) = if s.is_empty() { editor_core::word_at(buf, s.head) } else { None } {
                let word: Vec<char> = buf.slice_to_string(a..b).chars().collect();
                let mut cached: Option<(usize, Vec<char>)> = None;
                for r in &vis {
                    if cached.as_ref().map(|c| c.0) != Some(r.line) {
                        cached = Some((r.line, buf.line_text(r.line).chars().collect()));
                    }
                    let chars = &cached.as_ref().unwrap().1;
                    let w = &word;
                    let mut i = r.seg.start_col.saturating_sub(w.len().saturating_sub(1));
                    while i + w.len() <= chars.len() && i < r.seg.end_col {
                        let hit = chars[i..i + w.len()] == w[..]
                            && (i == 0 || !editor_core::motion::is_word_char(chars[i - 1]))
                            && chars.get(i + w.len()).is_none_or(|c| !editor_core::motion::is_word_char(*c));
                        if hit && buf.line_start(r.line) + i != a {
                            if let Some((ca, cb)) = Self::clip(r, i, i + w.len()) {
                                if cb > ca {
                                    for (xa, xb) in self.range_x(g, r, ca, cb) {
                                        cv.rect(Rect::new(xa, r.y, xb - xa, g.line_h), th.word_highlight);
                                    }
                                }
                            }
                            i += w.len();
                        } else {
                            i += 1;
                        }
                    }
                }
            }
        }

        // find matches
        if let Some(f) = &self.find {
            let ms = f.session.matches();
            let start = ms.partition_point(|m| m.end <= first_off);
            let cur = sels.primary();
            for m in ms[start..].iter().take_while(|m| m.start < last_off) {
                let line = buf.offset_to_position(m.start).line;
                let ls = buf.line_start(line);
                let (ma, mb) = (m.start - ls, (m.end - ls).min(buf.line_len(line)));
                let color = if m.start == cur.start() && m.end == cur.end() { th.find_match_current } else { th.find_match };
                for r in vis.iter().filter(|r| r.line == line) {
                    let Some((ca, cb)) = Self::clip(r, ma, mb) else { continue };
                    if cb <= ca && !(ca == ma && ma == mb) {
                        continue;
                    }
                    for (xa, xb) in self.range_x(g, r, ca, cb) {
                        cv.rect(Rect::new(xa, r.y, (xb - xa).max(cw * 0.5), g.line_h), color);
                    }
                }
            }
        }

        // selections
        let sel_color = if focused { th.selection } else { th.selection_inactive };
        for s in sels.iter().filter(|s| !s.is_empty()) {
            if s.end() < first_off || s.start() > last_off {
                continue;
            }
            for r in &vis {
                let line = r.line;
                let (ls, le, lb) = (buf.line_start(line), buf.line_end(line), buf.line_end_with_break(line));
                if s.end() <= ls || s.start() >= lb.max(ls + 1) && s.start() > le {
                    continue;
                }
                let a = s.start().max(ls) - ls;
                let b = s.end().min(le) - ls;
                let Some((ca, cb)) = Self::clip(r, a, b) else { continue };
                let mut runs = self.range_x(g, r, ca, cb);
                if r.last && (s.end() > le && s.start() <= le && lb > le || (s.end() > le && le == ls && s.start() <= ls)) {
                    // the selected line break shows as a short tail after the text
                    if let Some(last) = runs.last_mut() {
                        last.1 += (cw * 0.6).round().max(2.0);
                    }
                }
                for (xa, xb) in runs {
                    if xb > xa {
                        cv.rect(Rect::new(xa, r.y, xb - xa, g.line_h), sel_color);
                    }
                }
            }
        }

        // matching bracket
        if self.options.bracket_highlight && !sels.is_multi() && sels.primary().is_empty() {
            if let Some((a, b)) = self.bracket_pair(sels.primary().head) {
                for off in [a, b] {
                    let p = buf.offset_to_position(off);
                    if let Some(r) = Self::row_for(&vis, p.line, p.col) {
                        let x = self.cell_left(g, r, p.col);
                        let rc = Rect::new(x, r.y, cw, g.line_h);
                        cv.rect(rc, th.bracket_match_bg);
                        cv.border(rc, 1.0f32.max(self.scale.round()), th.bracket_match_border);
                    }
                }
            }
        }

        // indent guides
        if self.options.indent_guides {
            let caret_line = buf.offset_to_position(sels.primary().head).line;
            let active_indent = self.indent_of_line(caret_line, tab);
            let mut ind_cache: Option<(usize, usize)> = None;
            for r in &vis {
                let ind = match ind_cache {
                    Some((l, i)) if l == r.line => i,
                    _ => {
                        let i = self.indent_of_line(r.line, tab);
                        ind_cache = Some((r.line, i));
                        i
                    }
                };
                // continuation rows only carry guides inside their own indent
                let limit = if r.si == 0 { ind } else { ind.min(r.seg.indent) };
                let mut c = tab;
                while c < limit {
                    let x = x0 + c as f32 * cw;
                    let color = if c == active_indent.saturating_sub(tab) && active_indent > 0 && line_in_block(self, caret_line, r.line, c, tab) { th.indent_guide_active } else { th.indent_guide };
                    cv.rect(Rect::new(x, r.y, 1.0f32.max(self.scale.floor()), g.line_h), color);
                    c += tab;
                }
            }
        }

        // bracket colours of the visible rows
        let brackets: std::collections::HashMap<usize, u8> = match &self.bracket_cache {
            Some(c) if c.version == buf.version() => {
                let from = c.items.partition_point(|&(o, _)| o < first_off);
                c.items[from..].iter().take_while(|&&(o, _)| o <= last_off).copied().collect()
            }
            _ => Default::default(),
        };

        // text
        let mut li = 0usize;
        let mut prev_line = vis[0].line;
        for r in &vis {
            if r.line != prev_line {
                li += 1;
                prev_line = r.line;
            }
            let text = buf.line_text(r.line);
            let bd = self.bidi_line(r.line);
            let mut vis_col = r.seg.start_vis;
            let mut si = 0;
            let mut base_x = f32::NEG_INFINITY;
            for (col, ch) in text.chars().enumerate().skip(r.seg.start_col).take(r.seg.end_col - r.seg.start_col) {
                while si < spans[li].len() && spans[li][si].end_col <= col {
                    si += 1;
                }
                let (x, w, ch) = match &bd {
                    Some(b) => (x0 + b.start[col] as f32 * cw, b.width[col], b.shown[col]),
                    None => {
                        let w = if ch == '\t' { tab - vis_col % tab } else { ch.width().unwrap_or(0) };
                        (x0 + (r.seg.indent + vis_col - r.seg.start_vis) as f32 * cw, w, ch)
                    }
                };
                if bd.is_none() {
                    vis_col += w;
                }
                if x > right && bd.is_none() {
                    break;
                }
                let ch = match self.lig_map.get(&(r.line, col)) {
                    Some(Some(v)) => *v,
                    Some(None) => continue,
                    None => ch,
                };
                // a combining mark rides on the cell of the character before it
                if w > 0 {
                    base_x = x;
                }
                let (x, w) = if w == 0 && !ch.is_control() && base_x.is_finite() { (base_x, 1) } else { (x, w) };
                if x + w as f32 * cw >= g.text.x && x <= right && !ch.is_whitespace() && w > 0 {
                    let mut color = match spans[li].get(si) {
                        Some(sp) if sp.start_col <= col => th.token_color(sp.kind),
                        _ => th.foreground,
                    };
                    if let Some(&lv) = brackets.get(&(buf.line_start(r.line) + col)).filter(|_| matches!(ch, '(' | ')' | '[' | ']' | '{' | '}')) {
                        color = if lv == crate::brackets::UNMATCHED { th.bracket_unmatched } else { th.bracket_colors[lv as usize % 3] };
                    }
                    cv.glyph(x, r.y, ch, color);
                }
            }
        }

        // diagnostics
        for d in &self.diagnostics {
            if d.end < first_off || d.start > last_off {
                continue;
            }
            let color = match d.severity {
                Severity::Error => th.error,
                Severity::Warning => th.warning,
                Severity::Info => th.info,
                Severity::Hint => th.hint,
            };
            for r in &vis {
                let (ls, le) = (buf.line_start(r.line), buf.line_end(r.line));
                let (a, b) = (d.start.max(ls), d.end.min(le).max(d.start.max(ls) + usize::from(d.end <= d.start)));
                if b <= a || a > le || d.start > le || d.end < ls {
                    continue;
                }
                let Some((ca, cb)) = Self::clip(r, a - ls, (b - ls).min(buf.line_len(r.line))) else { continue };
                for (xa, xb) in self.range_x(g, r, ca, cb) {
                    self.squiggle(cv, xa, xb.max(xa + cw), r.y + g.line_h - 3.0 * self.scale.max(1.0), color);
                }
            }
        }

        // IME preedit
        if !self.preedit.is_empty() {
            let pos = buf.offset_to_position(sels.primary().head);
            if let Some(r) = Self::row_for(&vis, pos.line, pos.col) {
                let x = self.row_x(g, r, pos.col);
                let w = text_cells(&self.preedit) as f32 * cw;
                cv.rect(Rect::new(x, r.y, w, g.line_h), th.background);
                let end = cv.text(x, r.y, &self.preedit, th.foreground);
                cv.rect(Rect::new(x, r.y + g.line_h - 2.0, end - x, 1.0f32.max(self.scale.floor())), th.foreground);
            }
        }

        // snippet tab stops
        if let Some(s) = &self.snippet {
            for (si, stop) in s.stops.iter().enumerate() {
                let color = if si == s.active { th.snippet_stop_active } else { th.snippet_stop };
                for &(a, b) in &stop.ranges {
                    let (la, lb) = (buf.offset_to_position(a).line, buf.offset_to_position(b).line);
                    for line in la..=lb {
                        let ls = buf.line_start(line);
                        let (ma, mb) = (if line == la { a - ls } else { 0 }, if line == lb { b - ls } else { buf.line_len(line) });
                        for r in vis.iter().filter(|r| r.line == line) {
                            let Some((ca, cb)) = Self::clip(r, ma, mb) else { continue };
                            if cb <= ca {
                                cv.rect(Rect::new(self.row_x(g, r, ca), r.y, (2.0 * self.scale).round().max(1.0), g.line_h), color);
                                continue;
                            }
                            for (xa, xb) in self.range_x(g, r, ca, cb) {
                                cv.rect(Rect::new(xa, r.y, xb - xa, g.line_h), color);
                            }
                        }
                    }
                }
            }
        }

        // drop marker of a text drag
        if let Some(at) = self.drop_target() {
            let pos = buf.offset_to_position(at);
            if let Some(r) = Self::row_for(&vis, pos.line, pos.col) {
                let x = self.row_x(g, r, pos.col);
                cv.rect(Rect::new(x, r.y, (2.0 * self.scale).round().max(1.0), g.line_h), th.accent);
            }
        }

        // carets
        if self.cursor_visible() && self.focus == Focus::Editor && self.drop_target().is_none() {
            let cw_px = (2.0 * self.scale).round().max(1.0);
            for s in sels.iter() {
                let pos = buf.offset_to_position(s.head);
                if let Some(r) = Self::row_for(&vis, pos.line, pos.col) {
                    let mut x = self.row_x(g, r, pos.col);
                    if !self.preedit.is_empty() && std::ptr::eq(s, sels.primary()) {
                        x += text_cells(&self.preedit) as f32 * cw;
                    }
                    cv.rect(Rect::new(x, r.y, cw_px, g.line_h), th.cursor);
                }
            }
        }
    }

    fn indent_of_line(&self, line: usize, tab: usize) -> usize {
        let buf = self.editor.buffer();
        let text = buf.line_text(line);
        if text.trim().is_empty() {
            // blank lines continue the guides of their neighbours
            let up = (0..line).rev().take(40).map(|l| buf.line_text(l)).find(|t| !t.trim().is_empty());
            let down = (line + 1..buf.len_lines()).take(40).map(|l| buf.line_text(l)).find(|t| !t.trim().is_empty());
            let w = |t: &Option<String>| t.as_ref().map_or(0, |t| leading_width(t, tab));
            return w(&up).min(w(&down));
        }
        leading_width(&text, tab)
    }

    fn squiggle(&self, cv: &mut Canvas, x0: f32, x1: f32, y: f32, color: Color) {
        let step = (2.0 * self.scale).round().max(2.0);
        let t = 1.0f32.max(self.scale.floor());
        let mut x = x0;
        let mut up = false;
        while x < x1 {
            cv.rect(Rect::new(x, y + if up { 0.0 } else { t }, (step).min(x1 - x), t), color);
            up = !up;
            x += step;
        }
    }

    fn paint_gutter(&self, cv: &mut Canvas, g: &Geometry) {
        let th = &self.theme;
        let buf = self.editor.buffer();
        cv.layer(Some(g.gutter));
        cv.rect(g.gutter, th.gutter_bg);
        let caret_lines: Vec<usize> = self.editor.selections().iter().map(|s| buf.offset_to_position(s.head).line).collect();
        let hovering = self.mouse.is_some_and(|(x, y)| g.gutter.contains(x, y));
        for r in self.visible_rows(g).into_iter().filter(|r| r.si == 0) {
            let (line, y) = (r.line, r.y);
            if self.options.line_numbers {
                let s = (line + 1).to_string();
                let w = s.len() as f32 * g.cell_w;
                let color = if caret_lines.contains(&line) { th.line_number_active } else { th.line_number };
                cv.text(g.num_x + g.num_w - w, y, &s, color);
            }
            let worst = self.diagnostics.iter().filter(|d| buf.offset_to_position(d.start).line == line).map(|d| d.severity).max();
            if let Some(sev) = worst {
                let color = match sev {
                    Severity::Error => th.error,
                    Severity::Warning => th.warning,
                    Severity::Info => th.info,
                    Severity::Hint => th.hint,
                };
                let d = (g.line_h * 0.45).round();
                cv.rect(Rect::new(2.0 * self.scale, y + (g.line_h - d) / 2.0, d.min(g.num_x - 2.0 * self.scale - 1.0).max(3.0), d), color);
            }
            if let Some(m) = self.line_marks.iter().find(|m| m.line == line) {
                let (color, bar_h) = match m.kind {
                    LineMarkKind::Added => (th.mark_added, g.line_h),
                    LineMarkKind::Modified => (th.mark_modified, g.line_h),
                    LineMarkKind::Deleted => (th.mark_deleted, (2.0 * self.scale).round().max(2.0)),
                };
                // In the padding between the fold column and the text; a deletion is a short bar on the line's top edge.
                let w = (3.0 * self.scale).round().max(2.0);
                cv.rect(Rect::new(g.gutter.right() - w - self.scale.round().max(1.0), y, w, bar_h), color);
            }
            if self.options.folding {
                if let Some(r) = self.folds.region_starting_at(line) {
                    let collapsed = self.folds.is_collapsed(line);
                    if collapsed || hovering {
                        let ch = if collapsed { '▸' } else { '▾' };
                        let _ = r;
                        cv.glyph(g.fold_x + ((16.0 * self.scale - g.cell_w) / 2.0).max(0.0), y, ch, th.line_number_active);
                    }
                }
            }
        }
    }

    fn paint_minimap(&self, cv: &mut Canvas, g: &Geometry) {
        let Some(m) = g.minimap else { return };
        let th = &self.theme;
        let buf = self.editor.buffer();
        cv.layer(Some(m));
        let lh = self.minimap_line_h();
        let off = self.minimap_offset(g);
        let rows = self.total_rows();
        let first = (off / lh).floor() as usize;
        let last = (((off + m.h) / lh).ceil() as usize).min(rows);
        let rows = self.rows_between(first, last, |r| m.y + r as f32 * lh - off);
        let mut lines: Vec<usize> = rows.iter().map(|r| r.line).collect();
        lines.dedup();
        let spans = self.spans_for(&lines);
        let cw = (1.0 * self.scale).max(1.0);
        let max_cols = (((m.w - 8.0 * self.scale) / cw) as usize).min(160);
        let tab = self.editor.config.tab_size;
        let mut li = 0usize;
        let mut prev_line = rows.first().map_or(0, |r| r.line);
        for r in &rows {
            if r.line != prev_line {
                li += 1;
                prev_line = r.line;
            }
            let y = r.y;
            let text = buf.line_text(r.line);
            let mut vis = r.seg.indent;
            let mut abs = r.seg.start_vis;
            let mut run: Option<(usize, usize, Color)> = None;
            let mut si = 0;
            let flush = |cv: &mut Canvas, run: &mut Option<(usize, usize, Color)>| {
                if let Some((a, b, c)) = run.take() {
                    cv.rect(Rect::new(m.x + 4.0 * self.scale + a as f32 * cw, y, (b - a) as f32 * cw, lh * 0.7), c.with_alpha(190));
                }
            };
            for (col, ch) in text.chars().enumerate().skip(r.seg.start_col).take(r.seg.end_col - r.seg.start_col) {
                if vis >= max_cols {
                    break;
                }
                while si < spans[li].len() && spans[li][si].end_col <= col {
                    si += 1;
                }
                let w = if ch == '\t' { tab - abs % tab } else { ch.width().unwrap_or(0) };
                if ch.is_whitespace() || w == 0 {
                    flush(cv, &mut run);
                } else {
                    let color = match spans[li].get(si) {
                        Some(sp) if sp.start_col <= col => th.token_color(sp.kind),
                        _ => th.foreground.with_alpha(150),
                    };
                    match &mut run {
                        Some((_, b, c)) if *c == color && *b == vis => *b = vis + w,
                        _ => {
                            flush(cv, &mut run);
                            run = Some((vis, vis + w, color));
                        }
                    }
                }
                vis += w;
                abs += w;
            }
            flush(cv, &mut run);
        }
        // slider
        let top = m.y + (self.scroll_y / g.line_h) * lh - off;
        let h = (g.text.h / g.line_h) * lh;
        if self.minimap_slider_visible(g) {
            cv.rect(Rect::new(m.x, top, m.w, h.min(m.h)), th.minimap_slider);
        }
    }

    /// Scope headers pinned over the first rows of the text.
    fn paint_sticky(&self, cv: &mut Canvas, g: &Geometry) {
        let lines = self.sticky_lines();
        if lines.is_empty() {
            return;
        }
        let th = &self.theme;
        let buf = self.editor.buffer();
        let tab = self.editor.config.tab_size;
        let h = lines.len() as f32 * g.line_h;
        let spans = self.spans_for(&lines);
        // gutter part: background and line numbers
        cv.layer(Some(g.gutter));
        cv.rect(Rect::new(g.gutter.x, g.text.y, g.gutter.w, h), th.gutter_bg);
        for (i, &line) in lines.iter().enumerate() {
            if self.options.line_numbers {
                let s = (line + 1).to_string();
                cv.text(g.num_x + g.num_w - s.len() as f32 * g.cell_w, g.text.y + i as f32 * g.line_h, &s, th.line_number);
            }
        }
        // text part
        cv.layer(Some(g.text));
        cv.rect(Rect::new(g.text.x, g.text.y, g.text.w, h), th.background);
        let x0 = g.text.x + g.text_pad - self.scroll_x;
        for (i, &line) in lines.iter().enumerate() {
            let y = g.text.y + i as f32 * g.line_h;
            let mut vis = 0usize;
            let mut si = 0;
            for (col, ch) in buf.line_text(line).chars().enumerate() {
                while si < spans[i].len() && spans[i][si].end_col <= col {
                    si += 1;
                }
                let w = if ch == '\t' { tab - vis % tab } else { ch.width().unwrap_or(0) };
                let x = x0 + vis as f32 * g.cell_w;
                if x > g.text.right() {
                    break;
                }
                if !ch.is_whitespace() && w > 0 && x + g.cell_w >= g.text.x {
                    let color = match spans[i].get(si) {
                        Some(sp) if sp.start_col <= col => th.token_color(sp.kind),
                        _ => th.foreground,
                    };
                    cv.glyph(x, y, ch, color);
                }
                vis += w;
            }
        }
        // a soft edge under the pinned block
        let edge = Rect::new(g.gutter.x, g.text.y + h, g.gutter.w + g.text.w, (2.0 * self.scale).round().max(1.0));
        cv.layer(None);
        cv.rect(edge, Color::rgba(0, 0, 0, if th.dark { 110 } else { 45 }));
    }

    /// The breadcrumb bar.
    fn paint_crumbs(&self, cv: &mut Canvas, g: &Geometry) {
        let Some(bar) = g.crumbs else { return };
        let th = &self.theme;
        cv.layer(Some(bar));
        cv.rect(bar, th.background);
        cv.rect(Rect::new(bar.x, bar.bottom() - 1.0, bar.w, 1.0), th.widget_border);
        let items = self.crumb_rects(g);
        let n = items.len();
        let y = bar.y + (bar.h - g.line_h) / 2.0;
        let m = self.mouse.unwrap_or((-1.0, -1.0));
        for (i, (r, label, target)) in items.iter().enumerate() {
            if i > 0 {
                cv.text(r.x - 2.5 * g.cell_w, y, "›", th.widget_dim);
            }
            let hover = target.is_some() && r.contains(m.0, m.1);
            let color = if hover || i + 1 == n { th.widget_fg } else { th.widget_dim };
            cv.text(r.x, y, label, color);
        }
    }

    fn paint_scrollbars(&self, cv: &mut Canvas, g: &Geometry) {
        let th = &self.theme;
        cv.layer(None);
        let (track, thumb) = self.vbar_metrics();
        let range = (track - thumb).max(0.0);
        let max = (self.total_rows() as f32 - 1.0).max(0.0) * g.line_h;
        let top = g.vbar.y + if max > 0.0 { self.scroll_y / max * range } else { 0.0 };
        let hover = self.mouse.is_some_and(|(x, y)| g.vbar.contains(x, y));
        let inset = (2.0 * self.scale).round();
        cv.rect(Rect::new(g.vbar.x + inset, top, g.vbar.w - 2.0 * inset, thumb), if hover { th.scrollbar_hover } else { th.scrollbar });
        // problem marks on the track
        let buf = self.editor.buffer();
        let lines = buf.len_lines().max(1) as f32;
        for d in &self.diagnostics {
            let y = g.vbar.y + buf.offset_to_position(d.start).line as f32 / lines * g.vbar.h;
            let color = match d.severity {
                Severity::Error => th.error,
                Severity::Warning => th.warning,
                _ => th.info,
            };
            cv.rect(Rect::new(g.vbar.x + g.vbar.w * 0.55, y, g.vbar.w * 0.45, (2.0 * self.scale).max(2.0)), color);
        }
        if let Some(h) = g.hbar {
            let (track, thumb) = self.hbar_metrics();
            let range = (track - thumb).max(0.0);
            let maxx = self.max_scroll_x(g).max(1.0);
            let left = h.x + self.scroll_x / maxx * range;
            cv.rect(Rect::new(left, h.y + inset, thumb, h.h - 2.0 * inset), th.scrollbar);
        }
    }

    fn paint_status(&self, cv: &mut Canvas, g: &Geometry) {
        let Some(r) = g.status else { return };
        let th = &self.theme;
        cv.layer(Some(r));
        cv.rect(r, self.status_tint.unwrap_or(th.status_bg));
        let y = r.y + (r.h - g.line_h) / 2.0;
        let pad = (10.0 * self.scale).round();
        let mut x = r.x + pad;
        let errs = self.diagnostics.iter().filter(|d| d.severity == Severity::Error).count();
        let warns = self.diagnostics.iter().filter(|d| d.severity == Severity::Warning).count();
        x = cv.text(x, y, &format!("✖ {errs}  ⚠ {warns}"), th.status_fg);
        let eol = match self.editor.buffer().eol() {
            editor_core::Eol::Lf => "LF",
            editor_core::Eol::CrLf => "CRLF",
            editor_core::Eol::Cr => "CR",
        };
        let indent = if self.editor.config.insert_spaces { format!("Spaces: {}", self.editor.config.tab_size) } else { format!("Tab Size: {}", self.editor.config.tab_size) };
        let lang = self.lang.map_or("Plain Text", |l| l.id());
        let parts = [self.position_text(), indent, "UTF-8".to_string(), eol.to_string(), lang.to_string()];
        let total: f32 = parts.iter().map(|p| text_cells(p) as f32 * g.cell_w).sum::<f32>() + (parts.len() - 1) as f32 * 2.0 * g.cell_w;
        let right_x = r.right() - pad - total;
        // The host's note takes the room between the counters and the right-hand items, cut with `…` when too long.
        if !self.status_note.is_empty() {
            x += 2.0 * g.cell_w;
            let room = ((right_x - x - 2.0 * g.cell_w) / g.cell_w).floor();
            if room >= 2.0 {
                cv.text(x, y, &fit(&self.status_note, room as usize), th.status_fg);
            }
        }
        let mut x = right_x;
        for p in &parts {
            x = cv.text(x, y, p, th.status_fg) + 2.0 * g.cell_w;
        }
    }

    fn panel(&self, cv: &mut Canvas, r: Rect) {
        let th = &self.theme;
        let s = (3.0 * self.scale).round();
        cv.rect(Rect::new(r.x + s, r.y + s, r.w, r.h), Color::rgba(0, 0, 0, if th.dark { 90 } else { 40 }));
        cv.rect(r, th.widget_bg);
        cv.border(r, 1.0f32.max(self.scale.floor()), th.widget_border);
    }

    fn paint_field(&self, cv: &mut Canvas, g: &Geometry, r: Rect, field: &TextField, focused: bool, placeholder: &str, right_pad: f32) {
        let th = &self.theme;
        cv.rect(r, th.input_bg);
        cv.border(r, 1.0f32.max(self.scale.floor()), if focused { th.input_border_focus } else { th.widget_border });
        let pad = (6.0 * self.scale).round();
        let cells = (((r.w - 2.0 * pad - right_pad) / g.cell_w).floor() as usize).max(1);
        let y = r.y + (r.h - g.line_h) / 2.0;
        let text = field.text();
        let x0 = r.x + pad;
        let clip = Rect::new(r.x + 1.0, r.y + 1.0, r.w - 2.0 - right_pad, r.h - 2.0);
        cv.layer(Some(clip));
        if text.is_empty() && !placeholder.is_empty() {
            cv.text(x0, y, placeholder, th.widget_dim);
        }
        let scroll = field.scroll_cells as f32 * g.cell_w;
        for s in field.ed.selections().iter().filter(|s| !s.is_empty()) {
            cv.rect(Rect::new(x0 + s.start() as f32 * g.cell_w - scroll, y, s.len() as f32 * g.cell_w, g.line_h), th.selection);
        }
        cv.text(x0 - scroll, y, &text, th.widget_fg);
        if focused && self.cursor_visible() {
            let c = field.caret();
            cv.rect(Rect::new(x0 + c as f32 * g.cell_w - scroll, y, (2.0 * self.scale).round().max(1.0), g.line_h), th.cursor);
        }
        let _ = cells;
        cv.layer(None);
    }

    fn button(&self, cv: &mut Canvas, g: &Geometry, r: Rect, label: &str, active: bool, hover: bool) {
        let th = &self.theme;
        if active {
            cv.rect(r, th.input_border_focus.with_alpha(110));
            cv.border(r, 1.0f32.max(self.scale.floor()), th.input_border_focus);
        } else if hover {
            cv.rect(r, th.list_hover_bg);
        }
        let w = text_cells(label) as f32 * g.cell_w;
        cv.text(r.x + (r.w - w) / 2.0, r.y + (r.h - g.line_h) / 2.0, label, th.widget_fg);
    }

    fn paint_find(&self, cv: &mut Canvas, g: &Geometry) {
        let (Some(f), Some(r)) = (&self.find, self.find_rects()) else { return };
        let th = &self.theme;
        self.panel(cv, r.widget);
        let m = self.mouse.unwrap_or((-1.0, -1.0));
        let h = |rect: Rect| rect.contains(m.0, m.1);
        let o = f.options();
        let arrow = if f.show_replace { "▾" } else { "▸" };
        self.button(cv, g, r.toggle_replace, arrow, false, h(r.toggle_replace));
        let right_pad = 0.0;
        self.paint_field(cv, g, r.find_input, &f.find, self.focus == Focus::Find && f.focus == FindFocus::Find, "Find", right_pad);
        self.button(cv, g, r.in_selection, "≡", f.session.scope.is_some(), h(r.in_selection));
        self.button(cv, g, r.case, "Aa", o.case_sensitive, h(r.case));
        self.button(cv, g, r.word, "ab", o.whole_word, h(r.word));
        self.button(cv, g, r.regex, ".*", o.regex, h(r.regex));
        let status = f.status(self.editor.selections().primary().head);
        let color = if status == "No results" || f.session.error().is_some() { th.error } else { th.widget_dim };
        let shown = fit(&status, 9);
        cv.text(r.status.x + (r.status.w - text_cells(&shown) as f32 * g.cell_w) / 2.0, r.status.y + (r.status.h - g.line_h) / 2.0, &shown, color);
        self.button(cv, g, r.prev, "↑", false, h(r.prev));
        self.button(cv, g, r.next, "↓", false, h(r.next));
        self.button(cv, g, r.close, "×", false, h(r.close));
        if f.show_replace {
            self.paint_field(cv, g, r.replace_input, &f.replace, self.focus == Focus::Find && f.focus == FindFocus::Replace, "Replace", 0.0);
            self.button(cv, g, r.replace_one, "⏎", false, h(r.replace_one));
            self.button(cv, g, r.replace_all, "⏎⏎", false, h(r.replace_all));
        }
    }

    fn paint_menu(&self, cv: &mut Canvas, g: &Geometry) {
        let (Some(m), Some((panel, rows))) = (&self.menu, self.menu_rects()) else { return };
        let th = &self.theme;
        cv.layer(None);
        self.panel(cv, panel);
        let pad = (10.0 * self.scale).round();
        for (i, (item, row)) in m.items.iter().zip(&rows).enumerate() {
            if item.is_separator() {
                cv.rect(Rect::new(row.x + pad * 0.5, row.y + (row.h / 2.0).floor(), row.w - pad, 1.0), th.widget_border);
                continue;
            }
            let selected = m.selected == Some(i);
            if selected {
                cv.rect(*row, th.list_selected_bg);
            }
            let fg = if !item.enabled { th.widget_dim } else if selected && !th.dark { Color::hex(0xffffff) } else { th.widget_fg };
            let y = row.y + (row.h - g.line_h) / 2.0;
            cv.text(row.x + pad, y, item.label, fg);
            let kw = item.keys.chars().count() as f32 * g.cell_w;
            cv.text(row.right() - pad - kw, y, &item.keys, if selected { fg } else { th.widget_dim });
        }
    }

    fn paint_picker(&self, cv: &mut Canvas, g: &Geometry) {
        let (Some(p), Some(r)) = (&self.picker, self.picker_rects()) else { return };
        let th = &self.theme;
        self.panel(cv, r.panel);
        let placeholder = if p.mode == PickerMode::GotoLine { "Go to line (e.g. 42 or 42:7)" } else { p.prompt.as_str() };
        self.paint_field(cv, g, r.input, &p.field, true, placeholder, 0.0);
        if matches!(p.mode, PickerMode::GotoLine | PickerMode::Input) {
            let y = r.input.bottom() + (6.0 * self.scale).round();
            cv.text(r.input.x, y, &fit(&p.hint, ((r.input.w / g.cell_w) as usize).max(10)), th.widget_dim);
        }
        let m = self.mouse.unwrap_or((-1.0, -1.0));
        for (i, row) in r.rows.iter().enumerate() {
            let idx = p.scroll + i;
            let Some((item_i, matched)) = p.filtered.get(idx) else { break };
            let item = &p.items[*item_i];
            let selected = idx == p.selected;
            if selected {
                cv.rect(*row, th.list_selected_bg);
            } else if row.contains(m.0, m.1) {
                cv.rect(*row, th.list_hover_bg);
            }
            let y = row.y + (row.h - g.line_h) / 2.0;
            let pad = (10.0 * self.scale).round();
            let fg = if selected && !th.dark { Color::hex(0xffffff) } else { th.widget_fg };
            let detail_w = text_cells(&item.detail) as f32 * g.cell_w;
            let max_label = (((row.w - 2.0 * pad - detail_w - 2.0 * g.cell_w) / g.cell_w) as usize).max(4);
            let label = fit(&item.label, max_label);
            let mut x = row.x + pad;
            for (ci, ch) in label.chars().enumerate() {
                let w = ch.width().unwrap_or(0) as f32 * g.cell_w;
                let hit = matched.contains(&ci);
                let color = if hit { th.accent } else { fg };
                if !ch.is_whitespace() {
                    cv.glyph(x, y, ch, if hit { Color::hex(0x2aaaff) } else { color });
                }
                x += w;
            }
            cv.text(row.right() - pad - detail_w, y, &item.detail, if selected { fg } else { th.widget_dim });
        }
        if r.rows.is_empty() && p.mode != PickerMode::GotoLine {
            let y = r.input.bottom() + (6.0 * self.scale).round();
            let _ = y;
        }
    }

    fn paint_completion(&self, cv: &mut Canvas, g: &Geometry) {
        let (Some(p), Some((rect, rows))) = (&self.completion, self.completion_rects()) else { return };
        let th = &self.theme;
        self.panel(cv, rect);
        for (i, row) in rows.iter().enumerate() {
            let idx = p.scroll + i;
            let Some(&ai) = p.shown.get(idx) else { break };
            let e = &p.all[ai];
            let selected = idx == p.selected;
            if selected {
                cv.rect(*row, th.list_selected_bg);
            }
            let y = row.y;
            let kcolor = match e.kind {
                'f' | 'm' => th.tokens.function,
                'v' | 'p' => th.tokens.variable,
                'c' | 's' | 'i' | 'e' => th.tokens.type_,
                'k' => th.tokens.keyword,
                'u' => th.tokens.string,
                _ => th.widget_dim,
            };
            cv.text(row.x + g.cell_w * 0.5, y, &e.kind.to_string(), kcolor);
            let fg = if selected && !th.dark { Color::hex(0xffffff) } else { th.widget_fg };
            let max_label = ((row.w / g.cell_w) as usize).saturating_sub(4);
            let label = fit(&e.label, max_label);
            let end = cv.text(row.x + g.cell_w * 2.5, y, &label, fg);
            let room = ((row.right() - end) / g.cell_w) as usize;
            if room > 6 && !e.detail.is_empty() {
                let d = fit(&e.detail, room - 2);
                let w = text_cells(&d) as f32 * g.cell_w;
                cv.text(row.right() - w - g.cell_w * 0.5, y, &d, th.widget_dim);
            }
        }
    }

    fn wrapped(text: &str, width: usize) -> Vec<String> {
        let mut out = Vec::new();
        for line in text.lines() {
            let mut cur = String::new();
            let mut w = 0;
            for ch in line.chars() {
                let cw = ch.width().unwrap_or(0);
                if w + cw > width {
                    out.push(std::mem::take(&mut cur));
                    w = 0;
                }
                cur.push(ch);
                w += cw;
            }
            out.push(cur);
        }
        if out.is_empty() {
            out.push(String::new());
        }
        out
    }

    fn paint_hover(&self, cv: &mut Canvas, g: &Geometry) {
        let Some(h) = &self.hover else { return };
        if self.completion.is_some() || self.picker.is_some() {
            return;
        }
        let th = &self.theme;
        let lines = Self::wrapped(&h.text, 72);
        let w_cells = lines.iter().map(|l| text_cells(l)).max().unwrap_or(4) + 2;
        let lines: Vec<String> = lines.into_iter().take(16).collect();
        let w = w_cells as f32 * g.cell_w;
        let hgt = lines.len() as f32 * g.line_h + (8.0 * self.scale).round();
        let (ax, ay) = self.xy_of_offset(h.offset);
        let mut x = ax.max(0.0);
        if x + w > self.width {
            x = (self.width - w - 4.0).max(0.0);
        }
        let above = ay - hgt - 2.0;
        let y = if above >= 0.0 { above } else { ay + g.line_h + 2.0 };
        let r = Rect::new(x, y, w, hgt);
        self.panel(cv, r);
        for (i, l) in lines.iter().enumerate() {
            cv.text(r.x + g.cell_w, r.y + (4.0 * self.scale).round() + i as f32 * g.line_h, l, th.widget_fg);
        }
    }

    /// The peek panel: a few lines of another place, under the caret line.
    fn paint_peek(&self, cv: &mut Canvas, g: &Geometry) {
        let Some(p) = &self.peek else { return };
        let th = &self.theme;
        let n = p.buf.len_lines().min(12);
        let w = (self.width - g.gutter.w - 40.0 * self.scale).min(100.0 * g.cell_w).max(20.0 * g.cell_w).round();
        let hgt = (n + 1) as f32 * g.line_h + (8.0 * self.scale).round();
        let (_, cy) = self.xy_of_offset(self.editor.selections().primary().head);
        let x = (g.text.x + (8.0 * self.scale).round()).min(self.width - w).max(0.0);
        let below = cy + g.line_h + 2.0;
        let y = if below + hgt <= g.text.bottom() { below } else { (cy - hgt - 2.0).max(0.0) };
        let r = Rect::new(x, y, w, hgt);
        self.panel(cv, r);
        let pad = g.cell_w;
        cv.rect(Rect::new(r.x + 1.0, r.y + 1.0, r.w - 2.0, g.line_h + 2.0), th.list_hover_bg);
        cv.text(r.x + pad, r.y + 1.0, &fit(&p.title, (((r.w - 2.0 * pad) / g.cell_w) as usize).max(4)), th.widget_fg);
        let lines: Vec<usize> = (0..n).collect();
        let spans = spans_runs(&p.hl, &p.buf, &lines);
        let digits = (p.first_line + n).to_string().len();
        let code_x = r.x + pad + (digits + 2) as f32 * g.cell_w;
        let tab = self.editor.config.tab_size;
        for (i, line) in lines.iter().enumerate() {
            let ly = r.y + (4.0 * self.scale).round() + (i + 1) as f32 * g.line_h;
            if i == p.focus {
                cv.rect(Rect::new(r.x + 1.0, ly, r.w - 2.0, g.line_h), th.list_selected_bg);
            }
            let num = (p.first_line + i + 1).to_string();
            cv.text(r.x + pad + (digits - num.len()) as f32 * g.cell_w, ly, &num, th.line_number);
            let mut vis = 0usize;
            let mut si = 0;
            for (col, ch) in p.buf.line_text(*line).chars().enumerate() {
                while si < spans[i].len() && spans[i][si].end_col <= col {
                    si += 1;
                }
                let w = if ch == '\t' { tab - vis % tab } else { ch.width().unwrap_or(0) };
                let x = code_x + vis as f32 * g.cell_w;
                if x + g.cell_w > r.right() - 2.0 {
                    break;
                }
                if !ch.is_whitespace() && w > 0 {
                    let color = match spans[i].get(si) {
                        Some(sp) if sp.start_col <= col => th.token_color(sp.kind),
                        _ => th.foreground,
                    };
                    cv.glyph(x, ly, ch, color);
                }
                vis += w;
            }
        }
    }

    fn paint_signature(&self, cv: &mut Canvas, g: &Geometry) {
        let Some(s) = &self.signature else { return };
        if self.completion.is_some() {
            return;
        }
        let th = &self.theme;
        let label = fit(&s.label, 90);
        let w = (text_cells(&label) + 2) as f32 * g.cell_w;
        let hgt = g.line_h + (6.0 * self.scale).round();
        let caret = self.caret_rect();
        let x = caret.x.min(self.width - w - 4.0).max(0.0);
        let y = if caret.y - hgt - 2.0 >= 0.0 { caret.y - hgt - 2.0 } else { caret.bottom() + 2.0 };
        let r = Rect::new(x, y, w, hgt);
        self.panel(cv, r);
        let ty = r.y + (3.0 * self.scale).round();
        let mut cx = r.x + g.cell_w;
        for (i, ch) in label.chars().enumerate() {
            let active = s.active.is_some_and(|(a, b)| i >= a && i < b);
            if !ch.is_whitespace() {
                cv.glyph(cx, ty, ch, if active { Color::hex(0x2aaaff) } else { th.widget_fg });
            }
            if active {
                cv.rect(Rect::new(cx, ty + g.line_h - 2.0, g.cell_w, 1.0f32.max(self.scale.floor())), Color::hex(0x2aaaff));
            }
            cx += ch.width().unwrap_or(0) as f32 * g.cell_w;
        }
    }
}

fn leading_width(text: &str, tab: usize) -> usize {
    let mut w = 0;
    for c in text.chars() {
        match c {
            ' ' => w += 1,
            '\t' => w += tab - w % tab,
            _ => break,
        }
    }
    w
}

/// Whether `line` belongs to the block that the active indent guide at `col`
/// belongs to (the run of lines around the caret indented at least that far).
fn line_in_block(v: &EditorView, caret_line: usize, line: usize, col: usize, tab: usize) -> bool {
    let (a, b) = if line < caret_line { (line, caret_line) } else { (caret_line, line) };
    (a..=b).all(|l| v.indent_of_line(l, tab) > col)
}
