//! The display list the editor view produces. Renderer-agnostic: a software
//! rasterizer (`raster`) and a GPU backend both draw the same `Frame`.
//!
//! Everything is in physical pixels, origin top-left.

/// Straight-alpha RGBA.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Color {
    pub r: u8,
    pub g: u8,
    pub b: u8,
    pub a: u8,
}

impl Color {
    pub const fn rgba(r: u8, g: u8, b: u8, a: u8) -> Self {
        Self { r, g, b, a }
    }

    /// `0xRRGGBB`, opaque.
    pub const fn hex(rgb: u32) -> Self {
        Self::rgba((rgb >> 16) as u8, (rgb >> 8) as u8, rgb as u8, 255)
    }

    pub const fn with_alpha(self, a: u8) -> Self {
        Self { a, ..self }
    }

    pub fn to_f32(self) -> [f32; 4] {
        [self.r as f32 / 255.0, self.g as f32 / 255.0, self.b as f32 / 255.0, self.a as f32 / 255.0]
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Rect {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

impl Rect {
    pub const fn new(x: f32, y: f32, w: f32, h: f32) -> Self {
        Self { x, y, w, h }
    }

    pub fn right(&self) -> f32 {
        self.x + self.w
    }

    pub fn bottom(&self) -> f32 {
        self.y + self.h
    }

    pub fn contains(&self, x: f32, y: f32) -> bool {
        x >= self.x && x < self.right() && y >= self.y && y < self.bottom()
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct GlyphStyle {
    pub bold: bool,
    pub italic: bool,
}

/// One thing to draw. Items in a layer are drawn in order.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Item {
    Rect { rect: Rect, color: Color },
    /// A character cell. `x`,`y` is the top-left of the cell box (`y` = top of
    /// the line box). The renderer places the glyph bitmap using the offsets
    /// from `GlyphCache::bitmap` (`left`, `top` are relative to this point).
    Glyph { x: f32, y: f32, ch: char, style: GlyphStyle, color: Color },
}

/// Items drawn together, optionally clipped to a rectangle.
#[derive(Clone, Debug, Default)]
pub struct Layer {
    pub clip: Option<Rect>,
    pub items: Vec<Item>,
}

#[derive(Clone, Debug)]
pub struct Frame {
    pub width: u32,
    pub height: u32,
    pub clear: Color,
    pub layers: Vec<Layer>,
}

impl Frame {
    pub fn new(width: u32, height: u32, clear: Color) -> Self {
        Self { width, height, clear, layers: Vec::new() }
    }

    /// Move everything down by `dy` pixels (to make room above the content).
    pub fn translate_y(&mut self, dy: f32) {
        for layer in &mut self.layers {
            if let Some(c) = layer.clip.as_mut() {
                c.y += dy;
            }
            for it in &mut layer.items {
                match it {
                    Item::Rect { rect, .. } => rect.y += dy,
                    Item::Glyph { y, .. } => *y += dy,
                }
            }
        }
    }

    pub fn item_count(&self) -> usize {
        self.layers.iter().map(|l| l.items.len()).sum()
    }
}
