//! GPU renderer against the software reference (`editor_view::raster`).
//!
//! The tests need a wgpu adapter. They try the default adapter, then wgpu's
//! fallback adapter, then lavapipe (software Vulkan) via `VK_ICD_FILENAMES`.
//! If none exists they print `SKIPPED` and pass. Set `EDITOR_GPU_SAMPLE_PNG`
//! to a path to have the text test write its GPU image there.

use editor_gpu::{GpuRenderer, Options, read_texture};
use editor_view::raster::{self, Image};
use editor_view::{BitmapKind, Color, Frame, GlyphBitmap, GlyphCache, GlyphStyle, Item, Layer, Rect};
use std::rc::Rc;
use std::sync::OnceLock;

struct Gpu {
    device: wgpu::Device,
    queue: wgpu::Queue,
    description: String,
}

fn try_adapter(instance: &wgpu::Instance, force_fallback: bool) -> Option<wgpu::Adapter> {
    pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
        force_fallback_adapter: force_fallback,
        ..Default::default()
    }))
    .ok()
}

fn init_gpu() -> Option<Gpu> {
    let new_instance = || wgpu::Instance::new(wgpu::InstanceDescriptor::new_without_display_handle());
    let mut adapter = try_adapter(&new_instance(), false).or_else(|| try_adapter(&new_instance(), true));
    if adapter.is_none() {
        let lvp = "/usr/share/vulkan/icd.d/lvp_icd.x86_64.json";
        if std::path::Path::new(lvp).exists() {
            // Runs inside a `OnceLock` initializer: other tests wait for it.
            unsafe { std::env::set_var("VK_ICD_FILENAMES", lvp) };
            let instance = new_instance();
            adapter = try_adapter(&instance, false).or_else(|| try_adapter(&instance, true));
        }
    }
    let adapter = adapter?;
    let info = adapter.get_info();
    let (device, queue) = pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor::default())).ok()?;
    let description = format!("{} ({:?}, {:?})", info.name, info.backend, info.device_type);
    eprintln!("editor-gpu tests use adapter: {description}");
    Some(Gpu { device, queue, description })
}

fn gpu() -> Option<&'static Gpu> {
    static GPU: OnceLock<Option<Gpu>> = OnceLock::new();
    let gpu = GPU.get_or_init(init_gpu).as_ref();
    if gpu.is_none() {
        eprintln!("SKIPPED: no wgpu adapter available (default, fallback and lavapipe all failed)");
    }
    gpu
}

#[derive(Debug)]
struct Diff {
    /// Mean absolute difference over all RGB channels.
    mean: f64,
    /// Largest single-channel difference.
    max: u8,
    /// Highest mean difference inside any 8x8 block (local mismatch).
    worst_block_mean: f64,
    /// Pixels with a channel difference above 8.
    pixels_over_8: usize,
}

fn compare(a: &Image, b: &Image) -> Diff {
    assert_eq!((a.width, a.height), (b.width, b.height), "image sizes");
    let (w, h) = (a.width as usize, a.height as usize);
    let mut total = 0u64;
    let mut max = 0u8;
    let mut over = 0;
    let (bw, bh) = (w.div_ceil(8), h.div_ceil(8));
    let mut blocks = vec![(0u64, 0u64); bw * bh];
    for y in 0..h {
        for x in 0..w {
            let i = (y * w + x) * 4;
            let mut pixel_max = 0u8;
            for c in 0..3 {
                let d = a.rgba[i + c].abs_diff(b.rgba[i + c]);
                total += u64::from(d);
                pixel_max = pixel_max.max(d);
                let blk = &mut blocks[(y / 8) * bw + x / 8];
                blk.0 += u64::from(d);
                blk.1 += 1;
            }
            max = max.max(pixel_max);
            if pixel_max > 8 {
                over += 1;
            }
        }
    }
    let worst = blocks.iter().filter(|b| b.1 > 0).map(|b| b.0 as f64 / b.1 as f64).fold(0.0, f64::max);
    Diff { mean: total as f64 / (w * h * 3) as f64, max, worst_block_mean: worst, pixels_over_8: over }
}

fn rect(x: f32, y: f32, w: f32, h: f32, color: Color) -> Item {
    Item::Rect { rect: Rect::new(x, y, w, h), color }
}

/// Renders offscreen on the GPU and with the reference; returns the diff.
fn gpu_vs_reference(gpu: &Gpu, renderer: &mut GpuRenderer, frame: &Frame, glyphs: &mut GlyphCache) -> (Image, Diff) {
    let want = raster::render(frame, glyphs);
    let got = renderer.render_to_image(&gpu.device, &gpu.queue, frame, glyphs);
    let diff = compare(&got, &want);
    (got, diff)
}

/// No pixel is covered by more than one translucent item, so each blended
/// pixel has a single rounding step (the GPU rounds, the reference truncates).
fn simple_rect_frame() -> Frame {
    let mut f = Frame::new(120, 80, Color::hex(0x102030));
    f.layers.push(Layer {
        clip: None,
        items: vec![
            rect(0.0, 0.0, 30.0, 40.0, Color::hex(0xff0000)),
            rect(30.0, 0.0, 20.0, 40.0, Color::rgba(0, 255, 0, 128)),
            rect(50.0, 0.0, 20.0, 40.0, Color::rgba(255, 255, 255, 77)),
            rect(10.5, 50.5, 20.4, 10.6, Color::hex(0x8844cc)),
            rect(-5.0, 70.0, 20.0, 20.0, Color::hex(0xffcc00)),
            rect(100.0, -3.0, 40.0, 20.0, Color::rgba(0, 0, 255, 200)),
            rect(100.0, 60.0, 0.4, 30.0, Color::hex(0xffffff)), // rounds to nothing
            rect(1.0, 45.0, 1.0, 1.0, Color::rgba(255, 255, 255, 254)),
            rect(3.0, 45.0, 1.0, 1.0, Color::rgba(255, 255, 255, 1)),
            rect(5.0, 45.0, 1.0, 1.0, Color::rgba(255, 255, 255, 0)),
        ],
    });
    // Clip with fractional edges, and clips entirely outside / empty.
    f.layers.push(Layer { clip: Some(Rect::new(70.4, 40.6, 20.2, 20.0)), items: vec![rect(0.0, 0.0, 120.0, 80.0, Color::rgba(255, 0, 255, 160))] });
    f.layers.push(Layer { clip: Some(Rect::new(200.0, 0.0, 10.0, 10.0)), items: vec![rect(0.0, 0.0, 120.0, 80.0, Color::hex(0xffffff))] });
    f.layers.push(Layer { clip: Some(Rect::new(10.0, 10.0, 0.0, 10.0)), items: vec![rect(0.0, 0.0, 120.0, 80.0, Color::hex(0xffffff))] });
    f
}

/// Translucent rects stacked on each other and under clipped layers: errors of
/// the single steps add up.
fn rect_frame() -> Frame {
    let mut f = Frame::new(120, 80, Color::hex(0x102030));
    f.layers.push(Layer {
        clip: None,
        items: vec![
            rect(0.0, 0.0, 60.0, 40.0, Color::hex(0xff0000)),
            // Half transparent over the red one and over the clear color.
            rect(30.0, 20.0, 60.0, 40.0, Color::rgba(0, 255, 0, 128)),
            rect(50.0, 10.0, 50.0, 50.0, Color::rgba(255, 255, 255, 77)),
            // Rounding of .5 and fractional edges (round half away from zero).
            rect(10.5, 50.5, 20.4, 10.6, Color::hex(0x8844cc)),
            rect(-5.0, 70.0, 20.0, 20.0, Color::hex(0xffcc00)),
            rect(110.0, -3.0, 40.0, 20.0, Color::rgba(0, 0, 255, 200)),
            rect(100.0, 60.0, 0.4, 30.0, Color::hex(0xffffff)), // rounds to nothing
            rect(1.0, 1.0, 1.0, 1.0, Color::rgba(255, 255, 255, 254)),
            rect(3.0, 1.0, 1.0, 1.0, Color::rgba(255, 255, 255, 1)),
            rect(5.0, 1.0, 1.0, 1.0, Color::rgba(255, 255, 255, 0)),
        ],
    });
    f.layers.push(Layer {
        clip: Some(Rect::new(20.4, 30.6, 50.2, 20.0)),
        items: vec![
            rect(0.0, 0.0, 120.0, 80.0, Color::rgba(255, 0, 255, 160)),
            rect(40.0, 35.0, 10.0, 10.0, Color::hex(0x00ffff)),
        ],
    });
    // A clip entirely outside, one empty, one partly negative.
    f.layers.push(Layer { clip: Some(Rect::new(200.0, 0.0, 10.0, 10.0)), items: vec![rect(0.0, 0.0, 120.0, 80.0, Color::hex(0xffffff))] });
    f.layers.push(Layer { clip: Some(Rect::new(10.0, 10.0, 0.0, 10.0)), items: vec![rect(0.0, 0.0, 120.0, 80.0, Color::hex(0xffffff))] });
    f.layers.push(Layer {
        clip: Some(Rect::new(-20.0, -20.0, 40.0, 40.0)),
        items: vec![rect(0.0, 0.0, 120.0, 80.0, Color::rgba(255, 128, 0, 100))],
    });
    f
}

#[test]
fn rects_match_reference() {
    let Some(gpu) = gpu() else { return };
    let mut renderer = GpuRenderer::new(&gpu.device, &gpu.queue, wgpu::TextureFormat::Rgba8Unorm);
    let mut glyphs = GlyphCache::new(None, 16.0);
    let (_, diff) = gpu_vs_reference(gpu, &mut renderer, &simple_rect_frame(), &mut glyphs);
    eprintln!("simple rects on {}: {diff:?}", gpu.description);
    assert!(diff.max <= 1, "rect frame differs: {diff:?}");
    let (_, diff) = gpu_vs_reference(gpu, &mut renderer, &rect_frame(), &mut glyphs);
    eprintln!("stacked translucent rects: {diff:?}");
    assert!(diff.max <= 2, "stacked rect frame differs: {diff:?}");
}

/// Draws straight into textures of several formats through `render` and reads
/// the stored bytes back; blended rects must match the reference for linear
/// and sRGB, RGBA and BGRA targets alike.
#[test]
fn target_formats_match_reference() {
    let Some(gpu) = gpu() else { return };
    let mut glyphs = GlyphCache::new(None, 16.0);
    let frame = simple_rect_frame();
    let want = raster::render(&frame, &mut glyphs);
    for format in [
        wgpu::TextureFormat::Rgba8Unorm,
        wgpu::TextureFormat::Bgra8Unorm,
        wgpu::TextureFormat::Rgba8UnormSrgb,
        wgpu::TextureFormat::Bgra8UnormSrgb,
    ] {
        let mut renderer = GpuRenderer::new(&gpu.device, &gpu.queue, format);
        let texture = gpu.device.create_texture(&wgpu::TextureDescriptor {
            label: Some("test target"),
            size: wgpu::Extent3d { width: frame.width, height: frame.height, depth_or_array_layers: 1 },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
            view_formats: &[],
            texture_binding_view_dimension: None,
        });
        let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
        renderer.render(&gpu.device, &gpu.queue, &frame, &mut glyphs, &view);
        let got = read_texture(&gpu.device, &gpu.queue, &texture);
        let diff = compare(&got, &want);
        eprintln!("rects into {format:?}: {diff:?}");
        assert!(diff.max <= 1, "{format:?}: {diff:?}");
    }
}

fn is_wide(c: char) -> bool {
    let u = c as u32;
    (0x1100..=0x115f).contains(&u) || (0x2e80..=0xa4cf).contains(&u) || (0xac00..=0xd7a3).contains(&u) || (0xff00..=0xff60).contains(&u) || u >= 0x1f000
}

/// Lays text out on the cell grid like the editor does and adds a few
/// decorations (line backgrounds, translucent selection, translucent text).
fn text_frame(glyphs: &mut GlyphCache, lines: &[&str], width: u32) -> Frame {
    let m = glyphs.metrics();
    let (cw, lh) = (m.cell_width, m.line_height);
    let height = (lines.len() as f32 * lh) as u32 + 8;
    let mut frame = Frame::new(width, height, Color::hex(0x1e1e1e));
    let mut bg = Layer::default();
    let mut text = Layer::default();
    let palette = [0xd4d4d4, 0x569cd6, 0xce9178, 0x4ec9b0, 0xdcdcaa, 0xc586c0];
    for (row, line) in lines.iter().enumerate() {
        let y = 4.0 + row as f32 * lh;
        if row % 2 == 1 {
            bg.items.push(rect(0.0, y, width as f32, lh, Color::rgba(255, 255, 255, 12)));
        }
        let mut col = 0.0;
        for (i, ch) in line.chars().enumerate() {
            let style = GlyphStyle { bold: row % 4 == 2, italic: row % 4 == 3 };
            let mut color = Color::hex(palette[(i / 5 + row) % palette.len()]);
            if i % 11 == 7 {
                color = color.with_alpha(150);
            }
            let cells = if is_wide(ch) { 2.0 } else { 1.0 };
            if i % 17 == 3 {
                bg.items.push(rect(4.0 + col * cw, y, cells * cw, lh, Color::rgba(38, 79, 120, 200)));
            }
            text.items.push(Item::Glyph { x: 4.0 + col * cw, y, ch, style, color });
            col += cells;
        }
    }
    frame.layers.push(bg);
    frame.layers.push(text);
    // Text under a clipped layer: glyphs are cut by the scissor.
    frame.layers.push(Layer {
        clip: Some(Rect::new(30.5, 10.0, 90.0, lh * 2.0)),
        items: vec![Item::Glyph { x: 20.0, y: 8.0, ch: 'W', style: GlyphStyle::default(), color: Color::hex(0xff5555) }, rect(60.0, 20.0, 80.0, 6.0, Color::rgba(0, 200, 255, 120))],
    });
    frame
}

const TEXT_LINES: &[&str] = &[
    "fn main() { println!(\"Hello, world!\"); }",
    "    let café = naïve(\"crème brûlée\"); // ÀÉÎÕÜ àéîõü ß ñ ç œ",
    "bold row: The quick brown fox jumps over the lazy dog 0123456789",
    "italic row: {}[]()<>=+-*/%&|^~!?;:,. \\ @#$ _ `",
    "数据 = 日本語のテキスト; // 中文字符 한국어 テスト",
    "emoji: 😀 🚀 ✅ ❤ 🎉 and math ∑ ∫ ≠ ≤ → ←",
];

#[test]
fn text_matches_reference() {
    let Some(gpu) = gpu() else { return };
    let mut renderer = GpuRenderer::new(&gpu.device, &gpu.queue, wgpu::TextureFormat::Rgba8Unorm);
    let mut glyphs = GlyphCache::new(None, 16.0);
    let frame = text_frame(&mut glyphs, TEXT_LINES, 700);
    let (mut masks, mut colors, mut missing) = (0, 0, 0);
    for ch in TEXT_LINES.iter().flat_map(|l| l.chars()).collect::<std::collections::BTreeSet<_>>() {
        match glyphs.bitmap(ch, GlyphStyle::default()) {
            Some(b) if b.kind == BitmapKind::Color => colors += 1,
            Some(_) => masks += 1,
            None if ch != ' ' => missing += 1,
            None => {}
        }
    }
    eprintln!("distinct chars: {masks} mask, {colors} color, {missing} without bitmap");
    assert!(masks > 40);
    let (img, diff) = gpu_vs_reference(gpu, &mut renderer, &frame, &mut glyphs);
    eprintln!("text on {}: {diff:?} ({} items)", gpu.description, frame.item_count());
    assert!(diff.mean < 0.75, "mean {} too high: {diff:?}", diff.mean);
    assert!(diff.max <= 3, "{diff:?}");
    assert!(diff.worst_block_mean < 2.0, "{diff:?}");
    assert_eq!(diff.pixels_over_8, 0);
    // Make sure the text is really there (not just an equal blank frame).
    let blank = raster::render(&Frame::new(frame.width, frame.height, frame.clear), &mut glyphs);
    assert!(compare(&img, &blank).mean > 1.0);
    if let Ok(path) = std::env::var("EDITOR_GPU_SAMPLE_PNG") {
        img.save_png(std::path::Path::new(&path)).expect("write sample png");
        eprintln!("wrote {path}");
    }
}

/// The reference blend of `raster.rs`, with a custom bitmap source. Used to
/// check the GPU's color-bitmap path when no color font is installed (and
/// validated against `raster::render` itself in `reference_copy_is_faithful`).
fn reference_render(frame: &Frame, source: &mut dyn FnMut(char, GlyphStyle) -> Option<Rc<GlyphBitmap>>) -> Image {
    let (w, h) = (frame.width as i32, frame.height as i32);
    let mut img = Image { width: frame.width, height: frame.height, rgba: vec![0; (w * h * 4) as usize] };
    for px in img.rgba.chunks_exact_mut(4) {
        px.copy_from_slice(&[frame.clear.r, frame.clear.g, frame.clear.b, 255]);
    }
    let blend = |img: &mut Image, x: i32, y: i32, c: Color, coverage: u8| {
        let a = c.a as u32 * coverage as u32 / 255;
        if a == 0 {
            return;
        }
        let i = ((y * w + x) * 4) as usize;
        for (d, s) in img.rgba[i..i + 3].iter_mut().zip([c.r, c.g, c.b]) {
            *d = ((s as u32 * a + *d as u32 * (255 - a)) / 255) as u8;
        }
    };
    for layer in &frame.layers {
        let clip = layer.clip.unwrap_or(Rect::new(0.0, 0.0, w as f32, h as f32));
        let (cx0, cy0) = (clip.x.max(0.0).round() as i32, clip.y.max(0.0).round() as i32);
        let (cx1, cy1) = ((clip.right().round() as i32).min(w), (clip.bottom().round() as i32).min(h));
        for item in &layer.items {
            match *item {
                Item::Rect { rect, color } => {
                    for y in (rect.y.round() as i32).max(cy0)..(rect.bottom().round() as i32).min(cy1) {
                        for x in (rect.x.round() as i32).max(cx0)..(rect.right().round() as i32).min(cx1) {
                            blend(&mut img, x, y, color, 255);
                        }
                    }
                }
                Item::Glyph { x, y, ch, style, color } => {
                    let Some(bm) = source(ch, style) else { continue };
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

/// A 14x14 color bitmap with varying alpha (transparent corners, soft edge).
fn synthetic_color_bitmap() -> Rc<GlyphBitmap> {
    let (w, h) = (14u32, 14u32);
    let mut data = Vec::new();
    for y in 0..h {
        for x in 0..w {
            let (dx, dy) = (x as f32 - 6.5, y as f32 - 6.5);
            let r = (dx * dx + dy * dy).sqrt();
            let a = ((7.5 - r) * 90.0).clamp(0.0, 255.0) as u8;
            data.extend_from_slice(&[(x * 18) as u8, (y * 18) as u8, 200 - (x * 5) as u8, a]);
        }
    }
    Rc::new(GlyphBitmap { left: -1, top: 3, width: w, height: h, kind: BitmapKind::Color, data })
}

#[test]
fn reference_copy_is_faithful() {
    let mut glyphs = GlyphCache::new(None, 16.0);
    let frame = text_frame(&mut glyphs, TEXT_LINES, 700);
    let want = raster::render(&frame, &mut glyphs);
    // `text_frame` ends with a clipped layer; the copy must agree exactly.
    let got = reference_render(&frame, &mut |c, s| glyphs.bitmap(c, s));
    assert_eq!(got.rgba, want.rgba);
}

/// Interleaved kinds must keep their order: rect, mask glyph, translucent rect
/// on top of it, mask glyph again, color bitmap, rect, repeated. The color
/// bitmap is synthetic (see `synthetic_color_bitmap`).
#[test]
fn draw_order_and_color_bitmaps() {
    let Some(gpu) = gpu() else { return };
    let mut renderer = GpuRenderer::new(&gpu.device, &gpu.queue, wgpu::TextureFormat::Rgba8Unorm);
    let mut glyphs = GlyphCache::new(None, 32.0);
    let color_bitmap = synthetic_color_bitmap();
    let mut f = Frame::new(240, 120, Color::hex(0x202020));
    let mut layer = Layer::default();
    for k in 0..6 {
        let x = 4.0 + k as f32 * 38.0;
        layer.items.push(rect(x, 10.0, 34.0, 50.0, Color::hex(0xcc3333)));
        layer.items.push(Item::Glyph { x, y: 12.0, ch: 'W', style: GlyphStyle::default(), color: Color::hex(0xffffff) });
        layer.items.push(rect(x + 8.0, 20.0, 20.0, 20.0, Color::rgba(0, 0, 255, 140)));
        layer.items.push(Item::Glyph { x: x + 4.0, y: 24.0, ch: 'g', style: GlyphStyle::default(), color: Color::rgba(255, 255, 0, 200) });
        // The item color is ignored for color bitmaps.
        layer.items.push(Item::Glyph { x, y: 50.0 + k as f32, ch: '\u{1F680}', style: GlyphStyle::default(), color: Color::hex(0x00ff00) });
        layer.items.push(rect(x + 10.0, 70.0, 12.0, 12.0, Color::rgba(0, 255, 0, 90)));
    }
    f.layers.push(layer);
    f.layers.push(Layer {
        clip: Some(Rect::new(20.0, 40.0, 100.0, 40.0)),
        items: vec![Item::Glyph { x: 16.0, y: 45.0, ch: '\u{1F680}', style: GlyphStyle::default(), color: Color::hex(0xffffff) }],
    });
    let mut source = |c: char, s: GlyphStyle| if c == '\u{1F680}' { Some(color_bitmap.clone()) } else { glyphs.bitmap(c, s) };
    let want = reference_render(&f, &mut source);
    let got = renderer.render_to_image_with_source(&gpu.device, &gpu.queue, &f, 0, &mut source);
    let diff = compare(&got, &want);
    eprintln!("order + color bitmaps: {diff:?}, draws {}", renderer.stats().last_frame_draws);
    assert!(diff.max <= 3 && diff.mean < 0.4, "{diff:?}");
    // The color bitmap really was drawn.
    let plain = reference_render(&f, &mut |c, s| if c == '\u{1F680}' { None } else { source_plain(c, s) });
    fn source_plain(_: char, _: GlyphStyle) -> Option<Rc<GlyphBitmap>> {
        None
    }
    assert!(compare(&want, &plain).mean > 0.5);
    // Items alternate kinds: nothing may be merged across kinds.
    assert!(renderer.stats().last_frame_draws >= 30, "{} draws", renderer.stats().last_frame_draws);
}

#[test]
fn consecutive_items_are_batched() {
    let Some(gpu) = gpu() else { return };
    let mut renderer = GpuRenderer::new(&gpu.device, &gpu.queue, wgpu::TextureFormat::Rgba8Unorm);
    let mut glyphs = GlyphCache::new(None, 16.0);
    let frame = text_frame(&mut glyphs, &["hello world, this is plain text"], 400);
    let _ = renderer.render_to_image(&gpu.device, &gpu.queue, &frame, &mut glyphs);
    let s = renderer.stats();
    eprintln!("batching: {} items in {} draws", s.last_frame_instances, s.last_frame_draws);
    assert!(s.last_frame_instances > 25);
    assert!(s.last_frame_draws <= 10, "{} draws", s.last_frame_draws);
}

/// Thousands of distinct characters in one frame.
fn many_glyphs_frame(glyphs: &mut GlyphCache) -> (Frame, usize) {
    let mut chars: Vec<char> = Vec::new();
    for range in [0x21u32..0x7f, 0xa1..0x250, 0x370..0x400, 0x400..0x530, 0x2190..0x2200, 0x2500..0x2600, 0x3041..0x3100, 0x4e00..0x5700] {
        chars.extend(range.filter_map(char::from_u32));
    }
    let m = glyphs.metrics();
    let (cw, lh) = (m.cell_width.max(m.font_size), m.line_height);
    let cols = 80usize;
    let rows = chars.len().div_ceil(cols);
    let mut frame = Frame::new((cols as f32 * cw) as u32 + 8, (rows as f32 * lh) as u32 + 8, Color::hex(0x111111));
    let mut layer = Layer::default();
    let mut drawn = 0;
    for (i, &ch) in chars.iter().enumerate() {
        if glyphs.bitmap(ch, GlyphStyle::default()).is_some() {
            drawn += 1;
        }
        let (col, row) = (i % cols, i / cols);
        layer.items.push(Item::Glyph {
            x: 4.0 + col as f32 * cw,
            y: 4.0 + row as f32 * lh,
            ch,
            style: GlyphStyle { bold: i % 7 == 0, italic: false },
            color: Color::hex(0xe0e0e0),
        });
    }
    frame.layers.push(layer);
    (frame, drawn)
}

#[test]
fn atlas_grows_and_resets() {
    let Some(gpu) = gpu() else { return };
    let mut glyphs = GlyphCache::new(None, 16.0);
    let (frame, drawn) = many_glyphs_frame(&mut glyphs);
    eprintln!("many glyphs: {} items, {drawn} with bitmaps, frame {}x{}", frame.item_count(), frame.width, frame.height);
    assert!(drawn > 2000, "font fallback provides only {drawn} bitmaps");
    let want = raster::render(&frame, &mut glyphs);

    // Default options: grows from 512 but never needs to reset.
    let mut renderer = GpuRenderer::new(&gpu.device, &gpu.queue, wgpu::TextureFormat::Rgba8Unorm);
    let got = renderer.render_to_image(&gpu.device, &gpu.queue, &frame, &mut glyphs);
    let diff = compare(&got, &want);
    let s = renderer.stats();
    eprintln!("default atlas: {diff:?}; grows {}, resets {}, uploads {}, atlas {:?}", s.atlas_grows, s.atlas_resets, s.glyph_uploads, renderer.atlas_sizes());
    assert!(diff.max <= 3 && diff.mean < 0.4, "{diff:?}");
    assert!(s.atlas_grows >= 1, "expected the atlas to grow");
    assert_eq!(s.atlas_resets, 0);
    // A second frame needs no uploads at all.
    let uploads = s.glyph_uploads;
    let again = renderer.render_to_image(&gpu.device, &gpu.queue, &frame, &mut glyphs);
    assert_eq!(renderer.stats().glyph_uploads, uploads);
    assert_eq!(again.rgba, got.rgba);

    // Tiny atlas: 64 growing to 256 only, so it must reset repeatedly, in the
    // middle of the frame (several passes).
    let mut tiny = GpuRenderer::with_options(&gpu.device, &gpu.queue, wgpu::TextureFormat::Rgba8Unorm, Options { atlas_initial: 64, atlas_max: 256 });
    let got = tiny.render_to_image(&gpu.device, &gpu.queue, &frame, &mut glyphs);
    let diff = compare(&got, &want);
    let s = tiny.stats();
    eprintln!("tiny atlas: {diff:?}; grows {}, resets {}, passes {}, uploads {}, atlas {:?}", s.atlas_grows, s.atlas_resets, s.passes, s.glyph_uploads, tiny.atlas_sizes());
    assert!(diff.max <= 3 && diff.mean < 0.4, "{diff:?}");
    assert!(s.atlas_grows >= 2, "{s:?}");
    assert!(s.atlas_resets >= 3, "{s:?}");
    assert!(s.passes > 3, "{s:?}");
    assert_eq!(tiny.atlas_sizes().0, 256);
}

#[test]
fn font_size_change_re_renders() {
    let Some(gpu) = gpu() else { return };
    let mut renderer = GpuRenderer::new(&gpu.device, &gpu.queue, wgpu::TextureFormat::Rgba8Unorm);
    let mut glyphs = GlyphCache::new(None, 14.0);
    let lines = &TEXT_LINES[..3];
    let mut previous: Option<Image> = None;
    for size in [14.0f32, 28.0, 11.0, 14.0] {
        glyphs.set_font_size(size);
        let frame = text_frame(&mut glyphs, lines, 900);
        let (img, diff) = gpu_vs_reference(gpu, &mut renderer, &frame, &mut glyphs);
        eprintln!("font size {size}: {diff:?}, generation {}, resets {}", glyphs.generation(), renderer.stats().atlas_resets);
        assert!(diff.max <= 3 && diff.mean < 0.4, "size {size}: {diff:?}");
        if let Some(prev) = &previous {
            assert!(prev.height != img.height || prev.rgba != img.rgba, "image did not change with the font size");
        }
        previous = Some(img);
    }
    assert!(renderer.stats().atlas_resets >= 3);
}

#[test]
fn render_to_image_reuses_buffers() {
    let Some(gpu) = gpu() else { return };
    let mut renderer = GpuRenderer::new(&gpu.device, &gpu.queue, wgpu::TextureFormat::Rgba8Unorm);
    let mut glyphs = GlyphCache::new(None, 16.0);
    let frame = text_frame(&mut glyphs, TEXT_LINES, 700);
    let first = renderer.render_to_image(&gpu.device, &gpu.queue, &frame, &mut glyphs);
    let after_first = renderer.stats();
    let second = renderer.render_to_image(&gpu.device, &gpu.queue, &frame, &mut glyphs);
    let after_second = renderer.stats();
    assert_eq!(first.rgba, second.rgba);
    assert_eq!(after_first.buffer_allocations, after_second.buffer_allocations, "buffers were reallocated");
    assert_eq!(after_first.texture_allocations, after_second.texture_allocations, "textures were reallocated");
    assert_eq!(after_first.glyph_uploads, after_second.glyph_uploads);
    // A different frame of the same size and no more items still reuses everything.
    let other = text_frame(&mut glyphs, &TEXT_LINES[..4], 700);
    let mut other = other;
    other.width = frame.width;
    other.height = frame.height;
    let _ = renderer.render_to_image(&gpu.device, &gpu.queue, &other, &mut glyphs);
    assert_eq!(after_first.buffer_allocations, renderer.stats().buffer_allocations);
    assert_eq!(after_first.texture_allocations, renderer.stats().texture_allocations);
    eprintln!("allocations after 3 renders: {:?}", renderer.stats());
}
