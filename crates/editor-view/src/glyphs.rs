//! Glyph bitmaps for a monospace font, via cosmic-text (shaping, fallback)
//! and swash (rasterizing). The editor lays text out on a character grid, so
//! each character is shaped on its own and cached.

use crate::frame::GlyphStyle;
use cosmic_text::{Attrs, Buffer, Family, FontSystem, Metrics, Shaping, Style, SwashCache, SwashContent, Weight};
use std::collections::HashMap;
use std::rc::Rc;

/// What a glyph bitmap's bytes mean.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BitmapKind {
    /// One byte per pixel: coverage, to be tinted with the text color.
    Mask,
    /// Four bytes per pixel RGBA (color emoji), drawn as is.
    Color,
}

#[derive(Clone, Debug)]
pub struct GlyphBitmap {
    /// Offset of the bitmap's top-left from the cell's top-left, in pixels.
    pub left: i32,
    pub top: i32,
    pub width: u32,
    pub height: u32,
    pub kind: BitmapKind,
    pub data: Vec<u8>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct FontMetrics {
    pub font_size: f32,
    /// Height of one text row.
    pub line_height: f32,
    /// Advance of one character cell (integer, so the grid stays crisp).
    pub cell_width: f32,
}

/// Tried, in order, for a character the normal fallback cannot draw. The
/// colour emoji font installed on most Linux systems uses COLRv1, which the
/// rasterizer cannot render, so these monochrome fonts stand in for it.
const SYMBOL_FALLBACKS: &[&str] = &["Noto Emoji", "Symbola", "Noto Sans Symbols 2", "Noto Sans Symbols", "DejaVu Sans"];

const PREFERRED: &[&str] = &["JetBrains Mono", "Fira Code", "Source Code Pro", "Cascadia Code", "DejaVu Sans Mono", "Noto Sans Mono", "Liberation Mono", "Menlo", "Consolas"];

/// First private-use char handed out for glyphs that are not a font's plain
/// glyph for one character (ligatures and contextual alternates). Plane 16
/// (PUA-B) is used because icon fonts put their glyphs in plane 15 and the BMP.
const VIRTUAL_BASE: u32 = 0x10_0000;
/// Stop handing out virtual glyphs beyond this many.
const VIRTUAL_LIMIT: usize = 20_000;

/// One glyph of a shaped token: draw `ch` (a virtual char) at `cell` cells
/// from the token's first cell.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TokenGlyph {
    pub cell: usize,
    pub ch: char,
}

pub struct GlyphCache {
    fonts: FontSystem,
    /// Shaped tokens: `None` when shaping them changes nothing.
    tokens: HashMap<(String, GlyphStyle), Option<Rc<Vec<TokenGlyph>>>>,
    /// `(token, glyph index within its shaping)` behind each virtual char.
    virtuals: Vec<(Rc<str>, usize)>,
    virtual_ids: HashMap<(Rc<str>, usize), char>,
    swash: SwashCache,
    family: Option<String>,
    /// Entries of `SYMBOL_FALLBACKS` that are installed.
    symbol_fonts: Vec<String>,
    metrics: FontMetrics,
    cache: HashMap<(char, GlyphStyle), Option<Rc<GlyphBitmap>>>,
    generation: u64,
}

impl GlyphCache {
    /// `family`: a font family name, or `None` for the first preferred
    /// monospace font installed. `font_size` is in physical pixels.
    pub fn new(family: Option<&str>, font_size: f32) -> Self {
        Self::with_fonts(family, font_size, Vec::new())
    }

    /// Like [`GlyphCache::new`], with extra font files (TTF/OTF bytes) added to the system fonts.
    pub fn with_fonts(family: Option<&str>, font_size: f32, extra_fonts: Vec<Vec<u8>>) -> Self {
        let mut fonts = FontSystem::new();
        let had: std::collections::HashSet<_> = fonts.db().faces().map(|f| f.id).collect();
        for data in extra_fonts {
            fonts.db_mut().load_font_data(data);
        }
        // with no family named, a font the caller brought is the one they want
        let brought = fonts.db().faces().find(|f| !had.contains(&f.id)).and_then(|f| f.families.first().map(|(n, _)| n.clone()));
        let family = family.map(str::to_string).or(brought).or_else(|| pick_family(&fonts));
        let symbol_fonts = SYMBOL_FALLBACKS.iter().filter(|w| fonts.db().faces().any(|f| f.families.iter().any(|(n, _)| n == *w))).map(|s| s.to_string()).collect();
        let mut c = Self {
            fonts,
            tokens: HashMap::new(),
            virtuals: Vec::new(),
            virtual_ids: HashMap::new(),
            swash: SwashCache::new(),
            family,
            symbol_fonts,
            metrics: FontMetrics { font_size, line_height: (font_size * 1.4).round(), cell_width: (font_size * 0.6).round() },
            cache: HashMap::new(),
            generation: 0,
        };
        c.measure();
        c
    }

    pub fn metrics(&self) -> FontMetrics {
        self.metrics
    }

    pub fn family(&self) -> Option<&str> {
        self.family.as_deref()
    }

    /// Bumps whenever cached bitmaps are invalidated (font size change).
    pub fn generation(&self) -> u64 {
        self.generation
    }

    pub fn set_font_size(&mut self, font_size: f32) {
        if (font_size - self.metrics.font_size).abs() < f32::EPSILON {
            return;
        }
        self.metrics.font_size = font_size;
        self.metrics.line_height = (font_size * 1.4).round();
        self.cache.clear();
        self.tokens.clear();
        self.virtuals.clear();
        self.virtual_ids.clear();
        self.swash.image_cache.clear();
        self.generation += 1;
        self.measure();
    }

    fn attrs(&self, style: GlyphStyle) -> Attrs<'_> {
        self.attrs_with(style, self.family.as_deref())
    }

    fn attrs_with<'a>(&'a self, style: GlyphStyle, family: Option<&'a str>) -> Attrs<'a> {
        let mut a = Attrs::new();
        a = match family {
            Some(f) => a.family(Family::Name(f)),
            None => a.family(Family::Monospace),
        };
        if style.bold {
            a = a.weight(Weight::BOLD);
        }
        if style.italic {
            a = a.style(Style::Italic);
        }
        a
    }

    fn measure(&mut self) {
        let mut buf = Buffer::new_empty(Metrics::new(self.metrics.font_size, self.metrics.line_height));
        let attrs = self.attrs(GlyphStyle::default()).clone();
        buf.set_size(None, None);
        buf.set_text("M", &attrs, Shaping::Advanced, None);
        buf.shape_until_scroll(&mut self.fonts, false);
        if let Some(run) = buf.layout_runs().next() {
            if let Some(g) = run.glyphs.first() {
                self.metrics.cell_width = g.w.round().max(1.0);
            }
        }
    }

    /// The bitmap for `ch`, or `None` for characters that draw nothing
    /// (spaces, controls) or that no installed font has.
    pub fn bitmap(&mut self, ch: char, style: GlyphStyle) -> Option<Rc<GlyphBitmap>> {
        if ch == ' ' || ch.is_control() {
            return None;
        }
        if let Some(hit) = self.cache.get(&(ch, style)) {
            return hit.clone();
        }
        if let Some(i) = (ch as u32).checked_sub(VIRTUAL_BASE).map(|i| i as usize).filter(|&i| i < self.virtuals.len()) {
            let (token, idx) = self.virtuals[i].clone();
            let bm = self.rasterize_token_glyph(&token, idx, style).map(Rc::new);
            self.cache.insert((ch, style), bm.clone());
            return bm;
        }
        let mut bm = self.rasterize(ch, style, None);
        if bm.is_none() && !ch.is_ascii() {
            // the default fallback found nothing drawable: try the monochrome symbol fonts
            for f in self.symbol_fonts.clone() {
                bm = self.rasterize(ch, style, Some(&f));
                if bm.is_some() {
                    break;
                }
            }
        }
        let bm = bm.map(Rc::new);
        self.cache.insert((ch, style), bm.clone());
        bm
    }

    /// Shape `text` and list `(start byte, end byte, font, glyph id)` of its glyphs.
    fn shape(&mut self, text: &str, style: GlyphStyle) -> Vec<(usize, usize, cosmic_text::fontdb::ID, u16)> {
        let mut buf = Buffer::new_empty(Metrics::new(self.metrics.font_size, self.metrics.line_height));
        let attrs = self.attrs(style).clone();
        buf.set_size(None, None);
        buf.set_text(text, &attrs, Shaping::Advanced, None);
        buf.shape_until_scroll(&mut self.fonts, false);
        buf.layout_runs().next().map(|run| run.glyphs.iter().map(|g| (g.start, g.end, g.font_id, g.glyph_id)).collect()).unwrap_or_default()
    }

    /// How a font that does ligatures (or contextual alternates, as Fira Code
    /// and JetBrains Mono do) draws `token`: ASCII text without spaces, one
    /// cell per char. `None` when shaping the whole token gives nothing but
    /// the plain glyph of each character, which is what the cell grid draws
    /// anyway.
    pub fn token_glyphs(&mut self, token: &str, style: GlyphStyle) -> Option<Rc<Vec<TokenGlyph>>> {
        if !token.is_ascii() || token.len() < 2 || token.len() > 32 {
            return None;
        }
        if let Some(hit) = self.tokens.get(&(token.to_string(), style)) {
            return hit.clone();
        }
        let whole = self.shape(token, style);
        let mut differs = whole.len() != token.len();
        if !differs {
            for (i, ch) in token.char_indices() {
                let mut one = [0u8; 4];
                let alone = self.shape(ch.encode_utf8(&mut one), style);
                if alone.first().map(|g| (g.2, g.3)) != whole.get(i).map(|g| (g.2, g.3)) {
                    differs = true;
                    break;
                }
            }
        }
        let plan = if differs && self.virtuals.len() + whole.len() <= VIRTUAL_LIMIT {
            let run: Rc<str> = Rc::from(token);
            let mut glyphs = Vec::with_capacity(whole.len());
            for (idx, g) in whole.iter().enumerate() {
                let key = (run.clone(), idx);
                let ch = match self.virtual_ids.get(&key) {
                    Some(&c) => c,
                    None => {
                        let c = char::from_u32(VIRTUAL_BASE + self.virtuals.len() as u32).expect("private use char");
                        self.virtuals.push((run.clone(), idx));
                        self.virtual_ids.insert(key, c);
                        c
                    }
                };
                glyphs.push(TokenGlyph { cell: g.0, ch });
            }
            Some(Rc::new(glyphs))
        } else {
            None
        };
        self.tokens.insert((token.to_string(), style), plan.clone());
        plan
    }

    /// Bitmap of glyph `idx` of the shaped `token`, positioned from its own origin.
    fn rasterize_token_glyph(&mut self, token: &str, idx: usize, style: GlyphStyle) -> Option<GlyphBitmap> {
        let mut buf = Buffer::new_empty(Metrics::new(self.metrics.font_size, self.metrics.line_height));
        let attrs = self.attrs(style).clone();
        buf.set_size(None, None);
        buf.set_text(token, &attrs, Shaping::Advanced, None);
        buf.shape_until_scroll(&mut self.fonts, false);
        let (key, px, py) = {
            let run = buf.layout_runs().next()?;
            let g = run.glyphs.get(idx)?;
            // cancel the glyph's own place in the run: it is drawn from its cell
            let p = g.physical((-g.x, run.line_y), 1.0);
            (p.cache_key, p.x, p.y)
        };
        let img = self.swash.get_image(&mut self.fonts, key).as_ref()?;
        if img.placement.width == 0 || img.placement.height == 0 {
            return None;
        }
        let (kind, data) = match img.content {
            SwashContent::Mask => (BitmapKind::Mask, img.data.clone()),
            SwashContent::Color => (BitmapKind::Color, img.data.clone()),
            SwashContent::SubpixelMask => {
                (BitmapKind::Mask, img.data.chunks(4).map(|c| ((c[0] as u16 + c[1] as u16 + c[2] as u16) / 3) as u8).collect())
            }
        };
        Some(GlyphBitmap { left: px + img.placement.left, top: py - img.placement.top, width: img.placement.width, height: img.placement.height, kind, data })
    }

    fn rasterize(&mut self, ch: char, style: GlyphStyle, family: Option<&str>) -> Option<GlyphBitmap> {
        let mut buf = Buffer::new_empty(Metrics::new(self.metrics.font_size, self.metrics.line_height));
        let attrs = match family {
            Some(f) => self.attrs_with(style, Some(f)).clone(),
            None => self.attrs(style).clone(),
        };
        buf.set_size(None, None);
        let mut s = [0u8; 4];
        buf.set_text(ch.encode_utf8(&mut s), &attrs, Shaping::Advanced, None);
        buf.shape_until_scroll(&mut self.fonts, false);
        let (key, px, py) = {
            let run = buf.layout_runs().next()?;
            let g = run.glyphs.first()?;
            let p = g.physical((0.0, run.line_y), 1.0);
            (p.cache_key, p.x, p.y)
        };
        let img = self.swash.get_image(&mut self.fonts, key).as_ref()?;
        if img.placement.width == 0 || img.placement.height == 0 {
            return None;
        }
        let (kind, data) = match img.content {
            SwashContent::Mask => (BitmapKind::Mask, img.data.clone()),
            SwashContent::Color => (BitmapKind::Color, img.data.clone()),
            // Subpixel masks are RGB coverage; average them into one channel.
            SwashContent::SubpixelMask => {
                (BitmapKind::Mask, img.data.chunks(4).map(|c| ((c[0] as u16 + c[1] as u16 + c[2] as u16) / 3) as u8).collect())
            }
        };
        Some(GlyphBitmap {
            left: px + img.placement.left,
            top: py - img.placement.top,
            width: img.placement.width,
            height: img.placement.height,
            kind,
            data,
        })
    }
}

fn pick_family(fonts: &FontSystem) -> Option<String> {
    let db = fonts.db();
    for want in PREFERRED {
        if db.faces().any(|f| f.families.iter().any(|(n, _)| n == want)) {
            return Some((*want).to_string());
        }
    }
    db.faces().find(|f| f.monospaced).and_then(|f| f.families.first().map(|(n, _)| n.clone()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn metrics_are_whole_pixels_and_letters_have_bitmaps() {
        let mut g = GlyphCache::new(None, 16.0);
        let m = g.metrics();
        assert_eq!(m.cell_width.fract(), 0.0);
        assert!(m.cell_width >= 6.0 && m.cell_width <= 14.0, "{m:?}");
        let a = g.bitmap('A', GlyphStyle::default()).expect("A has a bitmap");
        assert!(a.width > 0 && a.height > 0);
        assert!(g.bitmap(' ', GlyphStyle::default()).is_none());
        // cached: same allocation
        let a2 = g.bitmap('A', GlyphStyle::default()).unwrap();
        assert!(Rc::ptr_eq(&a, &a2));
    }

    #[test]
    fn emoji_without_a_renderable_default_fall_back_to_a_monochrome_font() {
        let mut g = GlyphCache::new(None, 16.0);
        if g.symbol_fonts.is_empty() {
            return; // no symbol font installed: nothing to fall back to
        }
        for ch in ['😀', '🎉', '❤', '★'] {
            let b = g.bitmap(ch, GlyphStyle::default());
            assert!(b.is_some_and(|b| b.width > 0 && b.height > 0), "{ch} drew nothing");
        }
    }

    /// A font with ligatures, read from `KODEMILL_TEST_LIGATURE_FONT` (a path
    /// to e.g. FiraCode-Regular.ttf). The repository ships no font, so these
    /// tests do nothing when the variable is not set.
    fn ligature_font() -> Option<Vec<u8>> {
        let path = std::env::var_os("KODEMILL_TEST_LIGATURE_FONT")?;
        std::fs::read(path).ok()
    }

    #[test]
    fn a_ligature_font_gets_virtual_glyphs_for_its_ligatures_only() {
        let Some(font) = ligature_font() else {
            eprintln!("KODEMILL_TEST_LIGATURE_FONT not set: skipped");
            return;
        };
        let mut g = GlyphCache::with_fonts(Some("Fira Code"), 16.0, vec![font]);
        assert_eq!(g.family(), Some("Fira Code"));
        let st = GlyphStyle::default();
        for token in ["->", "=>", "!=", "==", ">=", "<=", "===", "www", "::", "/*"] {
            let plan = g.token_glyphs(token, st).unwrap_or_else(|| panic!("{token} should shape into something other than plain glyphs"));
            assert!(!plan.is_empty());
            let mut drawn = 0;
            for tg in plan.iter() {
                assert!(tg.cell < token.len());
                assert!(tg.ch as u32 >= VIRTUAL_BASE);
                // a spacer glyph (the other half of a wide ligature) legitimately draws nothing
                if let Some(b) = g.bitmap(tg.ch, st) {
                    assert!(b.width > 0 && b.height > 0);
                    drawn += 1;
                }
            }
            assert!(drawn > 0, "{token} draws nothing");
        }
        // ordinary words and single characters are left to the plain per-character path
        for token in ["ab", "main", "let", "x"] {
            assert!(g.token_glyphs(token, st).is_none(), "{token}");
        }
        // cached: the same plan comes back
        let a = g.token_glyphs("->", st).unwrap();
        let b = g.token_glyphs("->", st).unwrap();
        assert!(Rc::ptr_eq(&a, &b));
    }

    #[test]
    fn the_arrow_ligature_looks_different_from_a_hyphen_and_a_greater_than() {
        let Some(font) = ligature_font() else {
            return;
        };
        let mut g = GlyphCache::with_fonts(Some("Fira Code"), 16.0, vec![font]);
        let st = GlyphStyle::default();
        let plan = g.token_glyphs("->", st).unwrap();
        let plain_dash = g.bitmap('-', st).unwrap();
        let lig_first = g.bitmap(plan[0].ch, st).unwrap();
        assert!(lig_first.width != plain_dash.width || lig_first.data != plain_dash.data, "the ligature draws something else than the plain hyphen");
    }

    #[test]
    fn a_font_without_ligatures_yields_no_virtual_glyphs() {
        let mut g = GlyphCache::new(Some("Liberation Mono"), 16.0);
        let st = GlyphStyle::default();
        if g.family() != Some("Liberation Mono") {
            return; // font not installed
        }
        for token in ["->", "==", "www", "!="] {
            assert!(g.token_glyphs(token, st).is_none(), "{token}");
        }
    }

    #[test]
    fn size_change_invalidates() {
        let mut g = GlyphCache::new(None, 12.0);
        let w12 = g.metrics().cell_width;
        let gen0 = g.generation();
        g.set_font_size(24.0);
        assert!(g.generation() > gen0);
        assert!(g.metrics().cell_width > w12);
    }
}
