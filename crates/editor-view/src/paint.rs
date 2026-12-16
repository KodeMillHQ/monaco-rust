//! Turning an `EditorView` into a `Frame`, plus the layout rectangles of the
//! overlays (shared with hit testing in `view.rs`).

use crate::frame::{Color, Frame, GlyphStyle, Item, Layer, Rect};
use crate::view::{EditorView, Focus, Geometry};
use crate::widgets::{FindFocus, PickerMode, Severity, TextField};
use editor_syntax::Span;
use unicode_width::UnicodeWidthChar;

/// Collects draw items into layers.
pub(crate) struct Canvas {
    layers: Vec<Layer>,
    cur: Layer,
    cell_w: f32,
}

impl Canvas {
    pub(crate) fn new(cell_w: f32) -> Self {
        Self { layers: Vec::new(), cur: Layer::default(), cell_w }
    }

    pub(crate) fn layer(&mut self, clip: Option<Rect>) {
        let old = std::mem::replace(&mut self.cur, Layer { clip, items: Vec::new() });
        if !old.items.is_empty() {
            self.layers.push(old);
        }
    }

    pub(crate) fn rect(&mut self, r: Rect, color: Color) {
        if r.w > 0.0 && r.h > 0.0 && color.a > 0 {
            self.cur.items.push(Item::Rect { rect: r, color });
        }
    }

    pub(crate) fn border(&mut self, r: Rect, t: f32, color: Color) {
        self.rect(Rect::new(r.x, r.y, r.w, t), color);
        self.rect(Rect::new(r.x, r.bottom() - t, r.w, t), color);
        self.rect(Rect::new(r.x, r.y + t, t, r.h - 2.0 * t), color);
        self.rect(Rect::new(r.right() - t, r.y + t, t, r.h - 2.0 * t), color);
    }

    pub(crate) fn glyph(&mut self, x: f32, y: f32, ch: char, color: Color) {
        self.cur.items.push(Item::Glyph { x, y, ch, style: GlyphStyle::default(), color });
    }

    /// Draw plain UI text; returns the x after the last char.
    pub(crate) fn text(&mut self, x: f32, y: f32, s: &str, color: Color) -> f32 {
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

    pub(crate) fn finish(mut self) -> Vec<Layer> {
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

pub(crate) fn text_cells(s: &str) -> usize {
    s.chars().map(|c| c.width().unwrap_or(0)).sum()
}

/// Cut `s` to at most `max` cells, ending with `…` when it was cut.
pub(crate) fn fit(s: &str, max: usize) -> String {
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

#[derive(Clone, Debug)]
pub struct FindRects {
    pub widget: Rect,
    pub toggle_replace: Rect,
    pub find_input: Rect,
    pub replace_input: Rect,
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
        let widget = Rect::new(x, 0.0, w, h);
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
        let arrow_w = (cw * 2.0).round();
        let toggle_replace = Rect::new(widget.x + pad, y1, arrow_w, if f.show_replace { row_h * 2.0 + gap } else { row_h });
        let in_x = widget.x + pad + arrow_w + gap;
        let find_input = Rect::new(in_x, y1, (cur - gap - in_x).max(40.0), row_h);
        let replace_all = Rect::new(widget.right() - pad - bw, y2, bw, row_h);
        let replace_one = Rect::new(replace_all.x - bw, y2, bw, row_h);
        let replace_input = Rect::new(in_x, y2, (replace_one.x - gap - in_x).max(40.0), row_h);
        Some(FindRects { widget, toggle_replace, find_input, replace_input, case, word, regex, status, prev, next, close, replace_one, replace_all })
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
        let hint_h = if p.mode == PickerMode::GotoLine { row_h } else { 0.0 };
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
        self.paint_scrollbars(&mut cv, &g);
        lap("scrollbars");
        self.paint_status(&mut cv, &g);
        lap("status");
        cv.layer(None);
        self.paint_signature(&mut cv, &g);
        self.paint_completion(&mut cv, &g);
        self.paint_hover(&mut cv, &g);
        self.paint_find(&mut cv, &g);
        self.paint_picker(&mut cv, &g);
        lap("overlays");
        Frame { width: self.width.round() as u32, height: self.height.round() as u32, clear: self.theme.background, layers: cv.finish() }
    }

    /// (line, y) for every shown row in the viewport.
    fn visible_lines(&self, g: &Geometry) -> Vec<(usize, f32)> {
        let rows = self.total_rows();
        let first = (self.scroll_y / g.line_h).floor() as usize;
        let last = (((self.scroll_y + g.text.h) / g.line_h).ceil() as usize).min(rows);
        (first..last).map(|r| (self.folds.row_to_line(r), g.text.y + r as f32 * g.line_h - self.scroll_y)).collect()
    }

    /// Highlight spans for the given lines, fetched in contiguous runs.
    fn spans_for(&self, lines: &[usize]) -> Vec<Vec<Span>> {
        spans_runs(&self.highlighter, self.editor.buffer(), lines)
    }

    fn vis_x(&self, g: &Geometry, line: usize, col: usize) -> f32 {
        let vis = self.editor.buffer().visual_column(line, col, self.editor.config.tab_size);
        g.text.x + g.text_pad - self.scroll_x + vis as f32 * g.cell_w
    }

    fn paint_text_area(&self, cv: &mut Canvas, g: &Geometry) {
        let th = &self.theme;
        let buf = self.editor.buffer();
        let tab = self.editor.config.tab_size;
        cv.layer(Some(g.text));
        let vis = self.visible_lines(g);
        if vis.is_empty() {
            return;
        }
        let lines: Vec<usize> = vis.iter().map(|v| v.0).collect();
        let spans = self.spans_for(&lines);
        let sels = self.editor.selections();
        let focused = self.window_focused;
        let first_off = buf.line_start(lines[0]);
        let last_off = buf.line_end_with_break(*lines.last().unwrap());
        let x0 = g.text.x + g.text_pad - self.scroll_x;
        let cw = g.cell_w;
        let right = g.text.right();

        // current line
        for &(line, y) in &vis {
            if sels.iter().any(|s| s.is_empty() && buf.offset_to_position(s.head).line == line) {
                cv.rect(Rect::new(g.text.x, y, g.text.w, g.line_h), th.line_highlight);
            }
        }

        // other occurrences of the word under the caret
        if self.options.word_highlight && !sels.is_multi() {
            let s = sels.primary();
            if let Some((a, b)) = if s.is_empty() { editor_core::word_at(buf, s.head) } else { None } {
                let word = buf.slice_to_string(a..b);
                for &(line, y) in &vis {
                    let text = buf.line_text(line);
                    let chars: Vec<char> = text.chars().collect();
                    let w: Vec<char> = word.chars().collect();
                    let mut i = 0;
                    while i + w.len() <= chars.len() {
                        let hit = chars[i..i + w.len()] == w[..]
                            && (i == 0 || !editor_core::motion::is_word_char(chars[i - 1]))
                            && chars.get(i + w.len()).is_none_or(|c| !editor_core::motion::is_word_char(*c));
                        if hit && buf.line_start(line) + i != a {
                            let (xa, xb) = (self.vis_x(g, line, i), self.vis_x(g, line, i + w.len()));
                            cv.rect(Rect::new(xa, y, xb - xa, g.line_h), th.word_highlight);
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
                let Some(&(_, y)) = vis.iter().find(|v| v.0 == line) else { continue };
                let ls = buf.line_start(line);
                let (xa, xb) = (self.vis_x(g, line, m.start - ls), self.vis_x(g, line, (m.end - ls).min(buf.line_len(line))));
                let color = if m.start == cur.start() && m.end == cur.end() { th.find_match_current } else { th.find_match };
                cv.rect(Rect::new(xa, y, (xb - xa).max(cw * 0.5), g.line_h), color);
            }
        }

        // selections
        let sel_color = if focused { th.selection } else { th.selection_inactive };
        for s in sels.iter().filter(|s| !s.is_empty()) {
            if s.end() < first_off || s.start() > last_off {
                continue;
            }
            for &(line, y) in &vis {
                let (ls, le, lb) = (buf.line_start(line), buf.line_end(line), buf.line_end_with_break(line));
                if s.end() <= ls || s.start() >= lb.max(ls + 1) && s.start() > le {
                    continue;
                }
                let a = s.start().max(ls) - ls;
                let b = s.end().min(le) - ls;
                let (xa, mut xb) = (self.vis_x(g, line, a), self.vis_x(g, line, b));
                if s.end() > le && s.start() <= le && lb > le || (s.end() > le && le == ls && s.start() <= ls) {
                    xb += (cw * 0.6).round().max(2.0);
                }
                if xb > xa {
                    cv.rect(Rect::new(xa, y, xb - xa, g.line_h), sel_color);
                }
            }
        }

        // matching bracket
        if self.options.bracket_highlight && !sels.is_multi() && sels.primary().is_empty() {
            if let Some((a, b)) = self.bracket_pair(sels.primary().head) {
                for off in [a, b] {
                    let p = buf.offset_to_position(off);
                    if let Some(&(_, y)) = vis.iter().find(|v| v.0 == p.line) {
                        let x = self.vis_x(g, p.line, p.col);
                        let r = Rect::new(x, y, cw, g.line_h);
                        cv.rect(r, th.bracket_match_bg);
                        cv.border(r, 1.0f32.max(self.scale.round()), th.bracket_match_border);
                    }
                }
            }
        }

        // indent guides
        if self.options.indent_guides {
            let caret_line = buf.offset_to_position(sels.primary().head).line;
            let active_indent = self.indent_of_line(caret_line, tab);
            for &(line, y) in &vis {
                let ind = self.indent_of_line(line, tab);
                let mut c = tab;
                while c < ind {
                    let x = x0 + c as f32 * cw;
                    let color = if c == active_indent.saturating_sub(tab) && active_indent > 0 && line_in_block(self, caret_line, line, c, tab) { th.indent_guide_active } else { th.indent_guide };
                    cv.rect(Rect::new(x, y, 1.0f32.max(self.scale.floor()), g.line_h), color);
                    c += tab;
                }
            }
        }

        // text
        let ascent_pad = 0.0;
        for (i, &(line, y)) in vis.iter().enumerate() {
            let text = buf.line_text(line);
            let mut vis_col = 0usize;
            let mut si = 0;
            for (col, ch) in text.chars().enumerate() {
                while si < spans[i].len() && spans[i][si].end_col <= col {
                    si += 1;
                }
                let w = if ch == '\t' { tab - vis_col % tab } else { ch.width().unwrap_or(0) };
                let x = x0 + vis_col as f32 * cw;
                if x > right {
                    break;
                }
                if x + w as f32 * cw >= g.text.x && !ch.is_whitespace() && w > 0 {
                    let color = match spans[i].get(si) {
                        Some(sp) if sp.start_col <= col => th.token_color(sp.kind),
                        _ => th.foreground,
                    };
                    cv.glyph(x, y + ascent_pad, ch, color);
                }
                vis_col += w;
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
            for &(line, y) in &vis {
                let (ls, le) = (buf.line_start(line), buf.line_end(line));
                let (a, b) = (d.start.max(ls), d.end.min(le).max(d.start.max(ls) + usize::from(d.end <= d.start)));
                if b <= a || a > le || d.start > le || d.end < ls {
                    continue;
                }
                let (xa, xb) = (self.vis_x(g, line, a - ls), self.vis_x(g, line, (b - ls).min(buf.line_len(line))).max(self.vis_x(g, line, a - ls) + cw));
                self.squiggle(cv, xa, xb, y + g.line_h - 3.0 * self.scale.max(1.0), color);
            }
        }

        // IME preedit
        if !self.preedit.is_empty() {
            let p = sels.primary().head;
            let pos = buf.offset_to_position(p);
            if let Some(&(_, y)) = vis.iter().find(|v| v.0 == pos.line) {
                let x = self.vis_x(g, pos.line, pos.col);
                let w = text_cells(&self.preedit) as f32 * cw;
                cv.rect(Rect::new(x, y, w, g.line_h), th.background);
                let end = cv.text(x, y, &self.preedit, th.foreground);
                cv.rect(Rect::new(x, y + g.line_h - 2.0, end - x, 1.0f32.max(self.scale.floor())), th.foreground);
            }
        }

        // carets
        if self.cursor_visible() && self.focus == Focus::Editor {
            let cw_px = (2.0 * self.scale).round().max(1.0);
            for s in sels.iter() {
                let pos = buf.offset_to_position(s.head);
                if let Some(&(_, y)) = vis.iter().find(|v| v.0 == pos.line) {
                    let mut x = self.vis_x(g, pos.line, pos.col);
                    if !self.preedit.is_empty() && std::ptr::eq(s, sels.primary()) {
                        x += text_cells(&self.preedit) as f32 * cw;
                    }
                    cv.rect(Rect::new(x, y, cw_px, g.line_h), th.cursor);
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
        for (line, y) in self.visible_lines(g) {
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
        let lines: Vec<usize> = (first..last).map(|r| self.folds.row_to_line(r)).collect();
        let spans = self.spans_for(&lines);
        let cw = (1.0 * self.scale).max(1.0);
        let max_cols = (((m.w - 8.0 * self.scale) / cw) as usize).min(160);
        let tab = self.editor.config.tab_size;
        for (i, &line) in lines.iter().enumerate() {
            let y = m.y + (first + i) as f32 * lh - off;
            let text = buf.line_text(line);
            let mut vis = 0usize;
            let mut run: Option<(usize, usize, Color)> = None;
            let mut si = 0;
            let flush = |cv: &mut Canvas, run: &mut Option<(usize, usize, Color)>| {
                if let Some((a, b, c)) = run.take() {
                    cv.rect(Rect::new(m.x + 4.0 * self.scale + a as f32 * cw, y, (b - a) as f32 * cw, lh * 0.7), c.with_alpha(190));
                }
            };
            for (col, ch) in text.chars().enumerate() {
                if vis >= max_cols {
                    break;
                }
                while si < spans[i].len() && spans[i][si].end_col <= col {
                    si += 1;
                }
                let w = if ch == '\t' { tab - vis % tab } else { ch.width().unwrap_or(0) };
                if ch.is_whitespace() || w == 0 {
                    flush(cv, &mut run);
                } else {
                    let color = match spans[i].get(si) {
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
        cv.rect(r, th.status_bg);
        let y = r.y + (r.h - g.line_h) / 2.0;
        let pad = (10.0 * self.scale).round();
        let mut x = r.x + pad;
        let errs = self.diagnostics.iter().filter(|d| d.severity == Severity::Error).count();
        let warns = self.diagnostics.iter().filter(|d| d.severity == Severity::Warning).count();
        x = cv.text(x, y, &format!("✖ {errs}  ⚠ {warns}"), th.status_fg);
        let _ = x;
        let eol = match self.editor.buffer().eol() {
            editor_core::Eol::Lf => "LF",
            editor_core::Eol::CrLf => "CRLF",
            editor_core::Eol::Cr => "CR",
        };
        let indent = if self.editor.config.insert_spaces { format!("Spaces: {}", self.editor.config.tab_size) } else { format!("Tab Size: {}", self.editor.config.tab_size) };
        let lang = self.lang.map_or("Plain Text", |l| l.id());
        let parts = [self.position_text(), indent, "UTF-8".to_string(), eol.to_string(), lang.to_string()];
        let total: f32 = parts.iter().map(|p| text_cells(p) as f32 * g.cell_w).sum::<f32>() + (parts.len() - 1) as f32 * 2.0 * g.cell_w;
        let mut x = r.right() - pad - total;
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

    fn paint_picker(&self, cv: &mut Canvas, g: &Geometry) {
        let (Some(p), Some(r)) = (&self.picker, self.picker_rects()) else { return };
        let th = &self.theme;
        self.panel(cv, r.panel);
        let placeholder = if p.mode == PickerMode::GotoLine { "Go to line (e.g. 42 or 42:7)" } else { p.prompt.as_str() };
        self.paint_field(cv, g, r.input, &p.field, true, placeholder, 0.0);
        if p.mode == PickerMode::GotoLine {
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
