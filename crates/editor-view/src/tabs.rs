//! A tab strip for hosts that hold several documents. It owns no documents:
//! the host gives it titles and reacts to what was hit.

use crate::frame::{Color, Layer, Rect};
use crate::glyphs::GlyphCache;
use crate::paint::{Canvas, fit, text_cells};
use crate::theme::Theme;

/// One tab's label.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TabInfo {
    pub title: String,
    /// Unsaved changes: shown as a dot that turns into a close button on hover.
    pub dirty: bool,
}

/// What a click landed on.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TabHit {
    Select(usize),
    Close(usize),
}

#[derive(Clone, Debug, Default)]
pub struct TabBar {
    pub tabs: Vec<TabInfo>,
    pub active: usize,
    /// Mouse position in bar coordinates, for hover effects.
    pub mouse: Option<(f32, f32)>,
    scroll: f32,
}

const MAX_TITLE: usize = 24;

impl TabBar {
    /// Height of the strip for the given font.
    pub fn height(glyphs: &GlyphCache, scale: f32) -> f32 {
        let _ = scale;
        (glyphs.metrics().line_height * 1.8).round()
    }

    /// `(tab, close button)` rectangles before scrolling.
    fn slots(&self, cell_w: f32, h: f32, scale: f32) -> Vec<(Rect, Rect)> {
        let pad = (10.0 * scale).round();
        let close = (cell_w * 2.0).round();
        let mut x = 0.0;
        self.tabs
            .iter()
            .map(|t| {
                let w = text_cells(&fit(&t.title, MAX_TITLE)) as f32 * cell_w + pad * 2.0 + close;
                let r = Rect::new(x, 0.0, w.round(), h);
                x += r.w;
                (r, Rect::new(r.right() - pad - close + cell_w * 0.5, 0.0, close, h))
            })
            .collect()
    }

    fn total_width(&self, cell_w: f32, h: f32, scale: f32) -> f32 {
        self.slots(cell_w, h, scale).last().map_or(0.0, |(r, _)| r.right())
    }

    /// Scroll just enough to show the active tab.
    pub fn ensure_visible(&mut self, glyphs: &GlyphCache, scale: f32, width: f32) {
        let (cw, h) = (glyphs.metrics().cell_width, Self::height(glyphs, scale));
        let slots = self.slots(cw, h, scale);
        if let Some((r, _)) = slots.get(self.active) {
            if r.x < self.scroll {
                self.scroll = r.x;
            } else if r.right() > self.scroll + width {
                self.scroll = r.right() - width;
            }
        }
        self.scroll = self.scroll.clamp(0.0, (self.total_width(cw, h, scale) - width).max(0.0));
    }

    /// Scroll with the wheel (pixels).
    pub fn wheel(&mut self, glyphs: &GlyphCache, scale: f32, width: f32, d: f32) {
        let (cw, h) = (glyphs.metrics().cell_width, Self::height(glyphs, scale));
        self.scroll = (self.scroll + d).clamp(0.0, (self.total_width(cw, h, scale) - width).max(0.0));
    }

    /// What is under `(x, y)` (bar coordinates)?
    pub fn hit(&self, glyphs: &GlyphCache, scale: f32, x: f32, y: f32) -> Option<TabHit> {
        let (cw, h) = (glyphs.metrics().cell_width, Self::height(glyphs, scale));
        if y < 0.0 || y >= h {
            return None;
        }
        let ax = x + self.scroll;
        let slots = self.slots(cw, h, scale);
        let i = slots.iter().position(|(r, _)| ax >= r.x && ax < r.right())?;
        let on_close = ax >= slots[i].1.x && (i == self.active || self.tabs[i].dirty || self.hovered(glyphs, scale) == Some(i));
        Some(if on_close { TabHit::Close(i) } else { TabHit::Select(i) })
    }

    fn hovered(&self, glyphs: &GlyphCache, scale: f32) -> Option<usize> {
        let (mx, my) = self.mouse?;
        let (cw, h) = (glyphs.metrics().cell_width, Self::height(glyphs, scale));
        if my < 0.0 || my >= h {
            return None;
        }
        self.slots(cw, h, scale).iter().position(|(r, _)| mx + self.scroll >= r.x && mx + self.scroll < r.right())
    }

    /// Display layers for a strip `width` pixels wide (origin at 0,0).
    pub fn paint(&self, glyphs: &GlyphCache, theme: &Theme, scale: f32, width: f32) -> Vec<Layer> {
        let cw = glyphs.metrics().cell_width;
        let h = Self::height(glyphs, scale);
        let mut cv = Canvas::new(cw);
        cv.layer(Some(Rect::new(0.0, 0.0, width, h)));
        cv.rect(Rect::new(0.0, 0.0, width, h), theme.widget_bg);
        cv.rect(Rect::new(0.0, h - 1.0, width, 1.0), theme.widget_border);
        let hover = self.hovered(glyphs, scale);
        let line_h = glyphs.metrics().line_height;
        let pad = (10.0 * scale).round();
        for (i, (r, close)) in self.slots(cw, h, scale).into_iter().enumerate() {
            let r = Rect::new(r.x - self.scroll, r.y, r.w, r.h);
            let close = Rect::new(close.x - self.scroll, close.y, close.w, close.h);
            if r.right() < 0.0 || r.x > width {
                continue;
            }
            let active = i == self.active;
            let tab = &self.tabs[i];
            if active {
                cv.rect(Rect::new(r.x, r.y, r.w, r.h - 1.0), theme.background);
                cv.rect(Rect::new(r.x, r.y, r.w, (2.0 * scale).round().max(1.0)), theme.accent);
            } else if hover == Some(i) {
                cv.rect(r, theme.list_hover_bg);
            }
            cv.rect(Rect::new(r.right() - 1.0, 4.0 * scale, 1.0, h - 8.0 * scale), theme.widget_border);
            let fg = if active { theme.widget_fg } else { theme.widget_dim };
            let ty = (h - line_h) / 2.0;
            cv.text(r.x + pad, ty, &fit(&tab.title, MAX_TITLE), fg);
            let show_close = active || hover == Some(i);
            let glyph = match (tab.dirty, show_close && hover == Some(i)) {
                (true, false) => Some('●'),
                (_, true) => Some('×'),
                (false, false) if active => Some('×'),
                _ => None,
            };
            if let Some(g) = glyph {
                cv.glyph(close.x + (close.w - cw) / 2.0, ty, g, if tab.dirty && g == '●' { Color::hex(0xe2c08d) } else { fg });
            }
        }
        cv.finish()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn bar(n: usize) -> TabBar {
        TabBar { tabs: (0..n).map(|i| TabInfo { title: format!("file{i}.rs"), dirty: i == 1 }).collect(), active: 0, mouse: None, scroll: 0.0 }
    }

    #[test]
    fn tabs_are_laid_out_left_to_right_and_hit_tested() {
        let g = GlyphCache::new(None, 14.0);
        let b = bar(3);
        let h = TabBar::height(&g, 1.0);
        let slots = b.slots(g.metrics().cell_width, h, 1.0);
        assert!(slots.windows(2).all(|w| (w[0].0.right() - w[1].0.x).abs() < 0.5));
        // the middle of the first tab selects it; its close button closes it (active)
        let mid = slots[0].0.x + 12.0;
        assert_eq!(b.hit(&g, 1.0, mid, h / 2.0), Some(TabHit::Select(0)));
        assert_eq!(b.hit(&g, 1.0, slots[0].1.x + 2.0, h / 2.0), Some(TabHit::Close(0)));
        // an inactive, clean tab has no close hit area until hovered
        assert_eq!(b.hit(&g, 1.0, slots[2].1.x + 2.0, h / 2.0), Some(TabHit::Select(2)));
        // a dirty inactive tab can still be closed from its dot
        assert_eq!(b.hit(&g, 1.0, slots[1].1.x + 2.0, h / 2.0), Some(TabHit::Close(1)));
        assert_eq!(b.hit(&g, 1.0, mid, h + 5.0), None);
        assert_eq!(b.hit(&g, 1.0, 100_000.0, h / 2.0), None);
    }

    #[test]
    fn the_active_tab_scrolls_into_view() {
        let g = GlyphCache::new(None, 14.0);
        let mut b = bar(30);
        b.active = 29;
        b.ensure_visible(&g, 1.0, 400.0);
        let h = TabBar::height(&g, 1.0);
        let last = b.slots(g.metrics().cell_width, h, 1.0)[29].0;
        assert!(last.right() - b.scroll <= 400.5 && last.x - b.scroll >= 0.0);
        b.active = 0;
        b.ensure_visible(&g, 1.0, 400.0);
        assert_eq!(b.scroll, 0.0);
    }

    #[test]
    fn painting_produces_items() {
        let g = GlyphCache::new(None, 14.0);
        let layers = bar(2).paint(&g, &Theme::dark(), 1.0, 600.0);
        assert!(layers.iter().map(|l| l.items.len()).sum::<usize>() > 10);
    }
}
