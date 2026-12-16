//! Software rasterizer for a `Frame`: used by tests and screenshots, and as the
//! reference the GPU backend is compared against.

use crate::frame::{Color, Frame, Item, Rect};
use crate::glyphs::{BitmapKind, GlyphCache};

pub struct Image {
    pub width: u32,
    pub height: u32,
    /// RGBA8, row-major.
    pub rgba: Vec<u8>,
}

impl Image {
    pub fn pixel(&self, x: u32, y: u32) -> [u8; 4] {
        let i = ((y * self.width + x) * 4) as usize;
        [self.rgba[i], self.rgba[i + 1], self.rgba[i + 2], self.rgba[i + 3]]
    }

    pub fn save_png(&self, path: &std::path::Path) -> std::io::Result<()> {
        let file = std::io::BufWriter::new(std::fs::File::create(path)?);
        let mut enc = png::Encoder::new(file, self.width, self.height);
        enc.set_color(png::ColorType::Rgba);
        enc.set_depth(png::BitDepth::Eight);
        let mut w = enc.write_header().map_err(std::io::Error::other)?;
        w.write_image_data(&self.rgba).map_err(std::io::Error::other)
    }
}

pub fn render(frame: &Frame, glyphs: &mut GlyphCache) -> Image {
    let (w, h) = (frame.width, frame.height);
    let mut img = Image { width: w, height: h, rgba: vec![0; (w * h * 4) as usize] };
    for px in img.rgba.chunks_exact_mut(4) {
        px.copy_from_slice(&[frame.clear.r, frame.clear.g, frame.clear.b, 255]);
    }
    for layer in &frame.layers {
        let clip = layer.clip.unwrap_or(Rect::new(0.0, 0.0, w as f32, h as f32));
        let (cx0, cy0) = (clip.x.max(0.0).round() as i32, clip.y.max(0.0).round() as i32);
        let (cx1, cy1) = ((clip.right().round() as i32).min(w as i32), (clip.bottom().round() as i32).min(h as i32));
        for item in &layer.items {
            match *item {
                Item::Rect { rect, color } => {
                    let x0 = (rect.x.round() as i32).max(cx0);
                    let y0 = (rect.y.round() as i32).max(cy0);
                    let x1 = (rect.right().round() as i32).min(cx1);
                    let y1 = (rect.bottom().round() as i32).min(cy1);
                    for y in y0..y1 {
                        for x in x0..x1 {
                            blend(&mut img, x, y, color, 255);
                        }
                    }
                }
                Item::Glyph { x, y, ch, style, color } => {
                    let Some(bm) = glyphs.bitmap(ch, style) else { continue };
                    let (ox, oy) = (x.round() as i32 + bm.left, y.round() as i32 + bm.top);
                    for by in 0..bm.height as i32 {
                        for bx in 0..bm.width as i32 {
                            let (px, py) = (ox + bx, oy + by);
                            if px < cx0 || py < cy0 || px >= cx1 || py >= cy1 {
                                continue;
                            }
                            let i = (by as u32 * bm.width + bx as u32) as usize;
                            match bm.kind {
                                BitmapKind::Mask => blend(&mut img, px, py, color, bm.data[i]),
                                BitmapKind::Color => {
                                    let p = &bm.data[i * 4..i * 4 + 4];
                                    blend(&mut img, px, py, Color::rgba(p[0], p[1], p[2], p[3]), 255);
                                }
                            }
                        }
                    }
                }
            }
        }
    }
    img
}

fn blend(img: &mut Image, x: i32, y: i32, c: Color, coverage: u8) {
    if x < 0 || y < 0 || x >= img.width as i32 || y >= img.height as i32 {
        return;
    }
    let a = c.a as u32 * coverage as u32 / 255;
    if a == 0 {
        return;
    }
    let i = ((y as u32 * img.width + x as u32) * 4) as usize;
    let dst = &mut img.rgba[i..i + 4];
    for (d, s) in dst.iter_mut().zip([c.r, c.g, c.b]) {
        *d = ((s as u32 * a + *d as u32 * (255 - a)) / 255) as u8;
    }
    dst[3] = 255;
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::frame::{GlyphStyle, Layer};

    #[test]
    fn rect_and_clip() {
        let mut f = Frame::new(10, 10, Color::hex(0x000000));
        f.layers.push(Layer {
            clip: Some(Rect::new(2.0, 2.0, 4.0, 4.0)),
            items: vec![Item::Rect { rect: Rect::new(0.0, 0.0, 10.0, 10.0), color: Color::hex(0xff0000) }],
        });
        let img = render(&f, &mut GlyphCache::new(None, 12.0));
        assert_eq!(img.pixel(1, 1), [0, 0, 0, 255]);
        assert_eq!(img.pixel(3, 3), [255, 0, 0, 255]);
        assert_eq!(img.pixel(6, 6), [0, 0, 0, 255]);
    }

    #[test]
    fn glyph_draws_some_pixels() {
        let mut f = Frame::new(40, 40, Color::hex(0x000000));
        f.layers.push(Layer {
            clip: None,
            items: vec![Item::Glyph { x: 5.0, y: 5.0, ch: 'W', style: GlyphStyle::default(), color: Color::hex(0xffffff) }],
        });
        let img = render(&f, &mut GlyphCache::new(None, 20.0));
        let lit = img.rgba.chunks(4).filter(|p| p[0] > 128).count();
        assert!(lit > 20, "lit pixels: {lit}");
    }

    #[test]
    fn alpha_blends() {
        let mut f = Frame::new(2, 1, Color::hex(0x000000));
        f.layers.push(Layer { clip: None, items: vec![Item::Rect { rect: Rect::new(0.0, 0.0, 1.0, 1.0), color: Color::rgba(255, 255, 255, 128) }] });
        let img = render(&f, &mut GlyphCache::new(None, 12.0));
        assert!((img.pixel(0, 0)[0] as i32 - 128).abs() <= 1);
    }
}
