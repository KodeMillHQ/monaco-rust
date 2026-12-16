//! wgpu backend for `editor_view::Frame` display lists.
//!
//! [`GpuRenderer`] draws exactly what `editor_view::raster::render` draws,
//! pixel for pixel (see "Pixel semantics"), using instanced quads and glyph
//! atlases.
//!
//! # Design
//!
//! * **CPU does the geometry.** Positions are rounded to whole pixels on the
//!   CPU with the same arithmetic as the software reference (`f32::round` on
//!   the rectangle's left/right/top/bottom edges, on the glyph cell origin,
//!   and on the layer clip). The GPU only receives integer-valued pixel
//!   rectangles, so there is no rounding difference to chase.
//! * **Layer clip = scissor.** Each layer's clip is rounded and clamped to the
//!   target exactly like the reference and applied with `set_scissor_rect`;
//!   an empty clip skips the layer. Rectangles are additionally clamped to the
//!   clip on the CPU, and glyphs that lie fully outside it are dropped.
//! * **Draw order is preserved by run batching.** Items are visited in
//!   frame order; consecutive items of the same kind (rect, mask glyph, color
//!   glyph) under the same scissor become one instanced draw (4-vertex
//!   triangle strip, instance data only, no vertex buffer). Switching kind or
//!   clip starts a new draw, so overlapping items blend in the right order.
//! * **Glyph atlases.** Mask bitmaps (1 byte coverage) live in an `R8Unorm`
//!   atlas, color bitmaps (RGBA) in a separate `Rgba8Unorm` atlas, both packed
//!   with a shelf allocator. Texels are fetched with `textureLoad`, so there
//!   is no sampler, no filtering and no padding. The atlas starts small
//!   ([`Options::atlas_initial`]) and doubles, keeping all existing glyph
//!   positions (GPU-side copy), up to [`Options::atlas_max`] (capped by the
//!   device limit). When a glyph still does not fit, the passes recorded so
//!   far are submitted (they reference the old atlas contents), the full atlas
//!   is reset and refilled on demand. A change of
//!   `GlyphCache::generation()` resets both atlases, since the cached bitmaps
//!   were invalidated. One `GpuRenderer` must therefore be used with one
//!   `GlyphCache` (or at least caches whose generations are never confused).
//! * **Buffers are reused.** Instance buffers only grow (power of two); the
//!   CPU-side staging vectors, uniform buffer, bind groups, pipelines and the
//!   offscreen/readback resources are kept between frames. See [`Stats`].
//!
//! # Pixel semantics and color spaces
//!
//! The reference blends straight-alpha colors in the encoded 8-bit space:
//! `dst = src * a + dst * (1 - a)` per channel, with `a = color.a * coverage`
//! for mask glyphs and the bitmap's own alpha for color glyphs, and it keeps
//! the destination opaque. The blend state here is the same operation
//! (`SrcAlpha / OneMinusSrcAlpha` for rgb), shaders output straight alpha, and
//! colors are passed as `unorm8x4` so `value / 255` is exact.
//!
//! * **Linear formats** (`Rgba8Unorm`, `Bgra8Unorm`, `Rgba16Float`, ...): the
//!   scene is drawn straight into the target. No conversion happens; the
//!   hardware's channel order is irrelevant because shaders write `rgba`.
//! * **sRGB formats** (`*Srgb`): writing to such a view would make the
//!   hardware blend in linear light and re-encode, which does not match the
//!   reference (and would shift every semi-transparent edge). So the scene is
//!   rendered into a private `Rgba8Unorm` texture, where blending happens on
//!   the encoded values as in the reference, and one full-screen pass then
//!   copies it to the sRGB target after applying the sRGB to linear decode;
//!   the hardware's encode on write restores the same bytes. (If you can
//!   choose, a non-sRGB surface format avoids that extra pass.)
//!
//! Accuracy: rectangles and opaque pixels are exact; blended pixels can differ
//! from the reference by one or two levels per channel, because the reference
//! truncates in integer math while the GPU rounds in float.
//!
//! # Use
//!
//! ```no_run
//! # fn demo(device: &wgpu::Device, queue: &wgpu::Queue, view: &wgpu::TextureView,
//! #         frame: &editor_view::Frame, glyphs: &mut editor_view::GlyphCache) {
//! let mut gpu = editor_gpu::GpuRenderer::new(device, queue, wgpu::TextureFormat::Bgra8Unorm);
//! gpu.render(device, queue, frame, glyphs, view);
//! # }
//! ```
//!
//! `render_to_image` draws offscreen and reads the pixels back; it is meant
//! for tests and screenshots.

mod atlas;
mod pipelines;
mod shaders;

use atlas::Atlas;
use bytemuck::{Pod, Zeroable};
use editor_view::raster::Image;
use editor_view::{BitmapKind, Frame, GlyphBitmap, GlyphCache, GlyphStyle, Item};
use pipelines::{Blit, ScenePipelines, Shared};
use std::collections::HashMap;
use std::rc::Rc;

/// Supplies glyph bitmaps (normally `GlyphCache::bitmap`).
type GlyphSource<'a> = &'a mut dyn FnMut(char, GlyphStyle) -> Option<Rc<GlyphBitmap>>;

/// Format of the offscreen texture behind [`GpuRenderer::render_to_image`].
const OFFSCREEN_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8Unorm;

/// Tuning knobs. The defaults are what the editor uses; tests shrink the atlas
/// to force growth and resets.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Options {
    /// Side of each (square) glyph atlas texture at start, in texels.
    pub atlas_initial: u32,
    /// Largest atlas side to grow to before resetting instead. Also capped by
    /// the device's `max_texture_dimension_2d`.
    pub atlas_max: u32,
}

impl Default for Options {
    fn default() -> Self {
        Self { atlas_initial: 512, atlas_max: 4096 }
    }
}

/// Counters for observing resource reuse and atlas behavior. All totals are
/// cumulative over the renderer's lifetime unless noted.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Stats {
    /// GPU buffers created (instance, uniform, readback).
    pub buffer_allocations: u64,
    /// GPU textures created (atlases, scene/offscreen targets).
    pub texture_allocations: u64,
    /// Atlas doublings.
    pub atlas_grows: u64,
    /// Atlas resets because a full atlas could not grow (including generation
    /// changes).
    pub atlas_resets: u64,
    /// Glyph bitmaps uploaded to an atlas.
    pub glyph_uploads: u64,
    /// Render passes submitted for scenes.
    pub passes: u64,
    /// Instanced draw calls issued in the most recent frame.
    pub last_frame_draws: u32,
    /// Instances (rects + glyphs) drawn in the most recent frame.
    pub last_frame_instances: u32,
}

/// One solid rectangle in whole target pixels.
#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
pub(crate) struct RectInstance {
    /// x, y, w, h.
    rect: [f32; 4],
    color: [u8; 4],
}

/// One atlas glyph in whole target pixels.
#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
pub(crate) struct GlyphInstance {
    /// x, y, w, h on the target.
    dst: [f32; 4],
    /// Top-left texel in the atlas.
    src: [u32; 2],
    color: [u8; 4],
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Kind {
    Rect,
    Mask,
    Color,
}

/// One instanced draw: `count` instances of `kind` starting at `first`.
#[derive(Clone, Copy)]
struct DrawCmd {
    kind: Kind,
    /// x, y, w, h.
    scissor: [u32; 4],
    first: u32,
    count: u32,
}

/// Where a glyph lives in its atlas, plus its placement relative to the cell.
#[derive(Clone, Copy, Debug)]
struct GlyphEntry {
    kind: Kind,
    left: i32,
    top: i32,
    width: u32,
    height: u32,
    ax: u32,
    ay: u32,
}

/// Instances of one type: a CPU staging vector and a grow-only GPU buffer.
struct InstanceBuffer<T: Pod> {
    label: &'static str,
    cpu: Vec<T>,
    gpu: Option<wgpu::Buffer>,
    /// Capacity of `gpu` in instances.
    capacity: usize,
}

impl<T: Pod> InstanceBuffer<T> {
    fn new(label: &'static str) -> Self {
        Self { label, cpu: Vec::new(), gpu: None, capacity: 0 }
    }

    fn upload(&mut self, device: &wgpu::Device, queue: &wgpu::Queue, allocations: &mut u64) {
        if self.cpu.is_empty() {
            return;
        }
        if self.gpu.is_none() || self.capacity < self.cpu.len() {
            self.capacity = self.cpu.len().next_power_of_two().max(256);
            self.gpu = Some(device.create_buffer(&wgpu::BufferDescriptor {
                label: Some(self.label),
                size: (self.capacity * size_of::<T>()) as u64,
                usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            }));
            *allocations += 1;
        }
        if let Some(buffer) = &self.gpu {
            queue.write_buffer(buffer, 0, bytemuck::cast_slice(&self.cpu));
        }
    }
}

struct AtlasGroups {
    mask_version: u64,
    color_version: u64,
    mask: wgpu::BindGroup,
    color: wgpu::BindGroup,
}

/// Private `Rgba8Unorm` target used for sRGB outputs.
struct SceneTarget {
    size: (u32, u32),
    view: wgpu::TextureView,
    blit_group: wgpu::BindGroup,
}

/// Texture and readback buffer behind `render_to_image`.
struct Offscreen {
    size: (u32, u32),
    texture: wgpu::Texture,
    view: wgpu::TextureView,
}

/// State of one frame being recorded.
struct FrameState {
    scene: wgpu::TextureView,
    pipelines: usize,
    clear: wgpu::Color,
    size: (u32, u32),
    /// False until the first pass (which clears) has been submitted.
    loaded: bool,
}

/// Draws `editor_view::Frame`s with wgpu. See the crate docs.
pub struct GpuRenderer {
    target_format: wgpu::TextureFormat,
    srgb_target: bool,
    options: Options,
    shared: Shared,
    pipelines: Vec<ScenePipelines>,
    blit: Option<Blit>,
    globals: wgpu::Buffer,
    globals_group: wgpu::BindGroup,
    mask_atlas: Atlas,
    color_atlas: Atlas,
    atlas_groups: Option<AtlasGroups>,
    glyph_map: HashMap<(char, GlyphStyle), Option<GlyphEntry>>,
    glyph_generation: Option<u64>,
    rects: InstanceBuffer<RectInstance>,
    mask_glyphs: InstanceBuffer<GlyphInstance>,
    color_glyphs: InstanceBuffer<GlyphInstance>,
    cmds: Vec<DrawCmd>,
    scene_target: Option<SceneTarget>,
    offscreen: Option<Offscreen>,
    readback: Option<wgpu::Buffer>,
    stats: Stats,
}

impl GpuRenderer {
    /// Creates a renderer drawing to views of `target_format`.
    pub fn new(device: &wgpu::Device, queue: &wgpu::Queue, target_format: wgpu::TextureFormat) -> Self {
        Self::with_options(device, queue, target_format, Options::default())
    }

    /// Like [`GpuRenderer::new`] with explicit [`Options`].
    pub fn with_options(device: &wgpu::Device, _queue: &wgpu::Queue, target_format: wgpu::TextureFormat, options: Options) -> Self {
        let device_max = device.limits().max_texture_dimension_2d;
        let max = options.atlas_max.min(device_max).max(1);
        let initial = options.atlas_initial.clamp(1, max);
        let options = Options { atlas_initial: initial, atlas_max: max };

        let shared = Shared::new(device);
        let srgb_target = target_format.remove_srgb_suffix() != target_format;
        let globals = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("editor-gpu globals"),
            size: 16,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let globals_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("editor-gpu globals"),
            layout: &shared.globals_layout,
            entries: &[wgpu::BindGroupEntry { binding: 0, resource: globals.as_entire_binding() }],
        });
        let mask_atlas = Atlas::new(device, "editor-gpu mask atlas", wgpu::TextureFormat::R8Unorm, 1, initial, max);
        let color_atlas = Atlas::new(device, "editor-gpu color atlas", wgpu::TextureFormat::Rgba8Unorm, 4, initial, max);
        let mut renderer = Self {
            target_format,
            srgb_target,
            options,
            shared,
            pipelines: Vec::new(),
            blit: srgb_target.then(|| Blit::new(device, target_format)),
            globals,
            globals_group,
            mask_atlas,
            color_atlas,
            atlas_groups: None,
            glyph_map: HashMap::new(),
            glyph_generation: None,
            rects: InstanceBuffer::new("editor-gpu rect instances"),
            mask_glyphs: InstanceBuffer::new("editor-gpu mask glyph instances"),
            color_glyphs: InstanceBuffer::new("editor-gpu color glyph instances"),
            cmds: Vec::new(),
            scene_target: None,
            offscreen: None,
            readback: None,
            stats: Stats::default(),
        };
        renderer.stats.buffer_allocations += 1;
        renderer.stats.texture_allocations += 2;
        // The pipelines for the target are built up front; the offscreen one
        // (only if different) on first use of `render_to_image`.
        let scene_format = renderer.scene_format();
        renderer.pipeline_index(device, scene_format);
        renderer
    }

    /// The format passed to [`GpuRenderer::new`].
    pub fn target_format(&self) -> wgpu::TextureFormat {
        self.target_format
    }

    /// The options in effect (after clamping to the device limits).
    pub fn options(&self) -> Options {
        self.options
    }

    /// Resource and atlas counters.
    pub fn stats(&self) -> Stats {
        self.stats
    }

    /// Current side of the (mask, color) atlas textures.
    pub fn atlas_sizes(&self) -> (u32, u32) {
        (self.mask_atlas.size(), self.color_atlas.size())
    }

    /// Format the scene pipelines render to when drawing for the target.
    fn scene_format(&self) -> wgpu::TextureFormat {
        if self.srgb_target { OFFSCREEN_FORMAT } else { self.target_format }
    }

    fn pipeline_index(&mut self, device: &wgpu::Device, format: wgpu::TextureFormat) -> usize {
        if let Some(i) = self.pipelines.iter().position(|p| p.format == format) {
            return i;
        }
        self.pipelines.push(ScenePipelines::new(device, &self.shared, format));
        self.pipelines.len() - 1
    }

    /// Clears `target` to `frame.clear` and draws every layer.
    ///
    /// `target` must be a view of a texture of the `target_format` this
    /// renderer was created for, with `RENDER_ATTACHMENT` usage and exactly
    /// `frame.width x frame.height` texels. Everything is submitted to `queue`
    /// before returning (one pass, or several if the atlas had to be reset
    /// mid-frame; one more for sRGB targets).
    pub fn render(&mut self, device: &wgpu::Device, queue: &wgpu::Queue, frame: &Frame, glyphs: &mut GlyphCache, target: &wgpu::TextureView) {
        if frame.width == 0 || frame.height == 0 {
            return;
        }
        if self.srgb_target {
            self.ensure_scene_target(device, frame.width, frame.height);
            let scene = self.scene_target.as_ref().map(|s| s.view.clone()).expect("scene target");
            self.draw_scene(device, queue, frame, glyphs.generation(), &mut |c, s| glyphs.bitmap(c, s), &scene, OFFSCREEN_FORMAT);
            self.blit_to(device, queue, target);
        } else {
            let format = self.target_format;
            self.draw_scene(device, queue, frame, glyphs.generation(), &mut |c, s| glyphs.bitmap(c, s), target, format);
        }
    }

    /// Renders `frame` offscreen into an `Rgba8Unorm` texture and reads it
    /// back (rows are padded to 256 bytes on the GPU side and unpadded here).
    /// The texture and the readback buffer are reused while the size stays the
    /// same. Blocks until the GPU is done.
    pub fn render_to_image(&mut self, device: &wgpu::Device, queue: &wgpu::Queue, frame: &Frame, glyphs: &mut GlyphCache) -> Image {
        self.render_to_image_with_source(device, queue, frame, glyphs.generation(), &mut |c, s| glyphs.bitmap(c, s))
    }

    /// [`GpuRenderer::render_to_image`] with a custom bitmap source instead of
    /// a `GlyphCache`; `generation` must change whenever the source's bitmaps
    /// change. Mostly useful for testing (e.g. synthetic color bitmaps when no
    /// color font is installed).
    #[doc(hidden)]
    pub fn render_to_image_with_source(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        frame: &Frame,
        generation: u64,
        source: &mut dyn FnMut(char, GlyphStyle) -> Option<Rc<GlyphBitmap>>,
    ) -> Image {
        let (w, h) = (frame.width, frame.height);
        if w == 0 || h == 0 {
            return Image { width: w, height: h, rgba: Vec::new() };
        }
        if self.offscreen.as_ref().is_none_or(|o| o.size != (w, h)) {
            let texture = device.create_texture(&wgpu::TextureDescriptor {
                label: Some("editor-gpu offscreen"),
                size: wgpu::Extent3d { width: w, height: h, depth_or_array_layers: 1 },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: OFFSCREEN_FORMAT,
                usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
                view_formats: &[],
                texture_binding_view_dimension: None,
            });
            let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
            self.offscreen = Some(Offscreen { size: (w, h), texture, view });
            self.stats.texture_allocations += 1;
        }
        let (view, texture) = {
            let o = self.offscreen.as_ref().expect("offscreen");
            (o.view.clone(), o.texture.clone())
        };
        self.draw_scene(device, queue, frame, generation, source, &view, OFFSCREEN_FORMAT);
        read_pixels(device, queue, &texture, &mut self.readback, &mut self.stats.buffer_allocations)
    }

    fn ensure_scene_target(&mut self, device: &wgpu::Device, w: u32, h: u32) {
        if self.scene_target.as_ref().is_some_and(|s| s.size == (w, h)) {
            return;
        }
        let texture = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("editor-gpu srgb scene"),
            size: wgpu::Extent3d { width: w, height: h, depth_or_array_layers: 1 },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: OFFSCREEN_FORMAT,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
            view_formats: &[],
            texture_binding_view_dimension: None,
        });
        let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
        let blit = self.blit.as_ref().expect("blit exists for sRGB targets");
        let blit_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("editor-gpu blit source"),
            layout: &blit.layout,
            entries: &[wgpu::BindGroupEntry { binding: 0, resource: wgpu::BindingResource::TextureView(&view) }],
        });
        self.scene_target = Some(SceneTarget { size: (w, h), view, blit_group });
        self.stats.texture_allocations += 1;
    }

    fn blit_to(&mut self, device: &wgpu::Device, queue: &wgpu::Queue, target: &wgpu::TextureView) {
        let (Some(blit), Some(scene)) = (&self.blit, &self.scene_target) else { return };
        let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor { label: Some("editor-gpu srgb blit") });
        {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("editor-gpu srgb blit"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: target,
                    depth_slice: None,
                    resolve_target: None,
                    ops: wgpu::Operations { load: wgpu::LoadOp::Clear(wgpu::Color::BLACK), store: wgpu::StoreOp::Store },
                })],
                depth_stencil_attachment: None,
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            });
            pass.set_pipeline(&blit.pipeline);
            pass.set_bind_group(0, &scene.blit_group, &[]);
            pass.draw(0..3, 0..1);
        }
        queue.submit([encoder.finish()]);
    }

    /// Drops the atlas contents when the glyph cache invalidated its bitmaps.
    fn sync_generation(&mut self, device: &wgpu::Device, generation: u64) {
        if self.glyph_generation == Some(generation) {
            return;
        }
        if self.glyph_generation.is_some() {
            self.stats.atlas_resets += 1;
        }
        self.glyph_generation = Some(generation);
        self.glyph_map.clear();
        let a = self.mask_atlas.reset_to_initial(device);
        let b = self.color_atlas.reset_to_initial(device);
        if a || b {
            self.stats.texture_allocations += u64::from(a) + u64::from(b);
        }
    }

    fn atlas_mut(&mut self, kind: Kind) -> &mut Atlas {
        match kind {
            Kind::Color => &mut self.color_atlas,
            _ => &mut self.mask_atlas,
        }
    }

    /// Looks up (or rasterizes and uploads) a glyph. `None` for glyphs that
    /// draw nothing or cannot be stored.
    fn glyph_entry(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        source: GlyphSource<'_>,
        st: &mut FrameState,
        key: (char, GlyphStyle),
    ) -> Option<GlyphEntry> {
        if let Some(entry) = self.glyph_map.get(&key) {
            return *entry;
        }
        let entry = source(key.0, key.1).and_then(|bm| self.place(device, queue, st, &bm));
        self.glyph_map.insert(key, entry);
        entry
    }

    /// Stores a bitmap in its atlas: allocate, else grow, else flush and reset.
    fn place(&mut self, device: &wgpu::Device, queue: &wgpu::Queue, st: &mut FrameState, bm: &GlyphBitmap) -> Option<GlyphEntry> {
        let (kind, bytes_per_texel) = match bm.kind {
            BitmapKind::Mask => (Kind::Mask, 1),
            BitmapKind::Color => (Kind::Color, 4),
        };
        let (w, h) = (bm.width, bm.height);
        if w == 0 || h == 0 || bm.data.len() != (w * h * bytes_per_texel) as usize {
            return None;
        }
        loop {
            let atlas = self.atlas_mut(kind);
            if let Some((ax, ay)) = atlas.try_alloc(w, h) {
                atlas.upload(queue, ax, ay, w, h, &bm.data);
                self.stats.glyph_uploads += 1;
                return Some(GlyphEntry { kind, left: bm.left, top: bm.top, width: w, height: h, ax, ay });
            }
            if atlas.grow(device, queue) {
                self.stats.atlas_grows += 1;
                self.stats.texture_allocations += 1;
                continue;
            }
            if atlas.is_empty() {
                // Bigger than the largest atlas this device allows.
                return None;
            }
            // Full at the maximum size. The instances recorded so far point
            // into the current contents, so draw them before overwriting.
            self.flush(device, queue, st);
            self.atlas_mut(kind).reset();
            self.glyph_map.retain(|_, e| e.is_none_or(|e| e.kind != kind));
            self.stats.atlas_resets += 1;
        }
    }

    fn ensure_atlas_groups(&mut self, device: &wgpu::Device) {
        let current = self
            .atlas_groups
            .as_ref()
            .is_some_and(|g| g.mask_version == self.mask_atlas.texture_version && g.color_version == self.color_atlas.texture_version);
        if current {
            return;
        }
        let make = |view: &wgpu::TextureView| {
            device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("editor-gpu atlas"),
                layout: &self.shared.atlas_layout,
                entries: &[wgpu::BindGroupEntry { binding: 0, resource: wgpu::BindingResource::TextureView(view) }],
            })
        };
        self.atlas_groups = Some(AtlasGroups {
            mask_version: self.mask_atlas.texture_version,
            color_version: self.color_atlas.texture_version,
            mask: make(&self.mask_atlas.view),
            color: make(&self.color_atlas.view),
        });
    }

    /// Walks the frame, builds the instance lists and draws them into `scene`.
    fn draw_scene(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        frame: &Frame,
        generation: u64,
        source: GlyphSource<'_>,
        scene: &wgpu::TextureView,
        format: wgpu::TextureFormat,
    ) {
        let pipelines = self.pipeline_index(device, format);
        self.sync_generation(device, generation);
        self.cmds.clear();
        self.rects.cpu.clear();
        self.mask_glyphs.cpu.clear();
        self.color_glyphs.cpu.clear();
        self.stats.last_frame_draws = 0;
        self.stats.last_frame_instances = 0;

        let clear = frame.clear;
        let mut st = FrameState {
            scene: scene.clone(),
            pipelines,
            clear: wgpu::Color {
                r: f64::from(clear.r) / 255.0,
                g: f64::from(clear.g) / 255.0,
                b: f64::from(clear.b) / 255.0,
                a: 1.0,
            },
            size: (frame.width, frame.height),
            loaded: false,
        };
        let (w, h) = (frame.width as i32, frame.height as i32);

        for layer in &frame.layers {
            // Same rounding and clamping as the reference.
            let (cx0, cy0, cx1, cy1) = match layer.clip {
                Some(clip) => (
                    clip.x.max(0.0).round() as i32,
                    clip.y.max(0.0).round() as i32,
                    (clip.right().round() as i32).min(w),
                    (clip.bottom().round() as i32).min(h),
                ),
                None => (0, 0, w, h),
            };
            if cx1 <= cx0 || cy1 <= cy0 {
                continue;
            }
            let scissor = [cx0 as u32, cy0 as u32, (cx1 - cx0) as u32, (cy1 - cy0) as u32];
            for item in &layer.items {
                match *item {
                    Item::Rect { rect, color } => {
                        if color.a == 0 {
                            continue;
                        }
                        let x0 = (rect.x.round() as i32).max(cx0);
                        let y0 = (rect.y.round() as i32).max(cy0);
                        let x1 = (rect.right().round() as i32).min(cx1);
                        let y1 = (rect.bottom().round() as i32).min(cy1);
                        if x1 <= x0 || y1 <= y0 {
                            continue;
                        }
                        let first = self.rects.cpu.len() as u32;
                        self.rects.cpu.push(RectInstance {
                            rect: [x0 as f32, y0 as f32, (x1 - x0) as f32, (y1 - y0) as f32],
                            color: [color.r, color.g, color.b, color.a],
                        });
                        self.note_instance(Kind::Rect, scissor, first);
                    }
                    Item::Glyph { x, y, ch, style, color } => {
                        let Some(entry) = self.glyph_entry(device, queue, &mut *source, &mut st, (ch, style)) else { continue };
                        if entry.kind == Kind::Mask && color.a == 0 {
                            continue;
                        }
                        let ox = x.round() as i32 + entry.left;
                        let oy = y.round() as i32 + entry.top;
                        let (gw, gh) = (entry.width as i32, entry.height as i32);
                        if ox >= cx1 || oy >= cy1 || ox + gw <= cx0 || oy + gh <= cy0 {
                            continue;
                        }
                        let instance = GlyphInstance {
                            dst: [ox as f32, oy as f32, gw as f32, gh as f32],
                            src: [entry.ax, entry.ay],
                            color: [color.r, color.g, color.b, color.a],
                        };
                        let buffer = if entry.kind == Kind::Color { &mut self.color_glyphs } else { &mut self.mask_glyphs };
                        let first = buffer.cpu.len() as u32;
                        buffer.cpu.push(instance);
                        self.note_instance(entry.kind, scissor, first);
                    }
                }
            }
        }
        self.flush(device, queue, &mut st);
    }

    /// Records that the instance at `first` (just pushed) belongs to a draw of
    /// `kind` under `scissor`, extending the previous draw when possible.
    fn note_instance(&mut self, kind: Kind, scissor: [u32; 4], first: u32) {
        if let Some(last) = self.cmds.last_mut()
            && last.kind == kind
            && last.scissor == scissor
            && last.first + last.count == first
        {
            last.count += 1;
            return;
        }
        self.cmds.push(DrawCmd { kind, scissor, first, count: 1 });
    }

    /// Uploads the pending instances and submits one render pass for them.
    /// The first pass of a frame clears; later ones (after a mid-frame atlas
    /// reset) load.
    fn flush(&mut self, device: &wgpu::Device, queue: &wgpu::Queue, st: &mut FrameState) {
        if self.cmds.is_empty() && st.loaded {
            return;
        }
        let allocations = &mut self.stats.buffer_allocations;
        self.rects.upload(device, queue, allocations);
        self.mask_glyphs.upload(device, queue, allocations);
        self.color_glyphs.upload(device, queue, allocations);
        queue.write_buffer(&self.globals, 0, bytemuck::bytes_of(&[st.size.0 as f32, st.size.1 as f32, 0.0, 0.0]));
        self.ensure_atlas_groups(device);

        let mut draws = 0;
        let mut instances = 0;
        let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor { label: Some("editor-gpu frame") });
        {
            let load = if st.loaded { wgpu::LoadOp::Load } else { wgpu::LoadOp::Clear(st.clear) };
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("editor-gpu frame"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &st.scene,
                    depth_slice: None,
                    resolve_target: None,
                    ops: wgpu::Operations { load, store: wgpu::StoreOp::Store },
                })],
                depth_stencil_attachment: None,
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            });
            pass.set_bind_group(0, &self.globals_group, &[]);
            let pipelines = &self.pipelines[st.pipelines];
            let groups = self.atlas_groups.as_ref().expect("atlas groups");
            let mut current: Option<Kind> = None;
            for cmd in &self.cmds {
                if current != Some(cmd.kind) {
                    current = Some(cmd.kind);
                    let (pipeline, buffer) = match cmd.kind {
                        Kind::Rect => (&pipelines.rect, self.rects.gpu.as_ref()),
                        Kind::Mask => (&pipelines.mask, self.mask_glyphs.gpu.as_ref()),
                        Kind::Color => (&pipelines.color, self.color_glyphs.gpu.as_ref()),
                    };
                    pass.set_pipeline(pipeline);
                    match cmd.kind {
                        Kind::Rect => {}
                        Kind::Mask => pass.set_bind_group(1, &groups.mask, &[]),
                        Kind::Color => pass.set_bind_group(1, &groups.color, &[]),
                    }
                    pass.set_vertex_buffer(0, buffer.expect("instances were uploaded").slice(..));
                }
                let [x, y, w, h] = cmd.scissor;
                pass.set_scissor_rect(x, y, w, h);
                pass.draw(0..4, cmd.first..cmd.first + cmd.count);
                draws += 1;
                instances += cmd.count;
            }
        }
        queue.submit([encoder.finish()]);
        st.loaded = true;
        self.stats.passes += 1;
        self.stats.last_frame_draws += draws;
        self.stats.last_frame_instances += instances;
        self.cmds.clear();
        self.rects.cpu.clear();
        self.mask_glyphs.cpu.clear();
        self.color_glyphs.cpu.clear();
    }
}

/// Copies an 8-bit RGBA or BGRA texture (`COPY_SRC` usage required) to the CPU
/// and returns it as an RGBA [`Image`]. The bytes are returned as stored: for
/// an sRGB texture these are the encoded values, which is what to compare with
/// `raster::render`. Blocks until the copy is done.
///
/// # Panics
/// If the format is not one of `Rgba8Unorm[Srgb]` / `Bgra8Unorm[Srgb]`.
pub fn read_texture(device: &wgpu::Device, queue: &wgpu::Queue, texture: &wgpu::Texture) -> Image {
    read_pixels(device, queue, texture, &mut None, &mut 0)
}

/// Readback with a reusable staging buffer (grown when too small).
fn read_pixels(device: &wgpu::Device, queue: &wgpu::Queue, texture: &wgpu::Texture, staging: &mut Option<wgpu::Buffer>, allocations: &mut u64) -> Image {
    let bgra = match texture.format() {
        wgpu::TextureFormat::Rgba8Unorm | wgpu::TextureFormat::Rgba8UnormSrgb => false,
        wgpu::TextureFormat::Bgra8Unorm | wgpu::TextureFormat::Bgra8UnormSrgb => true,
        other => panic!("read_texture: unsupported format {other:?}"),
    };
    let (w, h) = (texture.width(), texture.height());
    // Rows in a texture-to-buffer copy must start at 256-byte multiples.
    let padded_row = (w * 4).next_multiple_of(wgpu::COPY_BYTES_PER_ROW_ALIGNMENT);
    let size = u64::from(padded_row) * u64::from(h);
    if staging.as_ref().is_none_or(|b| b.size() < size) {
        *staging = Some(device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("editor-gpu readback"),
            size,
            usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        }));
        *allocations += 1;
    }
    let buffer = staging.as_ref().expect("staging buffer");
    let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor { label: Some("editor-gpu readback") });
    encoder.copy_texture_to_buffer(
        wgpu::TexelCopyTextureInfo { texture, mip_level: 0, origin: wgpu::Origin3d::ZERO, aspect: wgpu::TextureAspect::All },
        wgpu::TexelCopyBufferInfo {
            buffer,
            layout: wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(padded_row), rows_per_image: Some(h) },
        },
        wgpu::Extent3d { width: w, height: h, depth_or_array_layers: 1 },
    );
    queue.submit([encoder.finish()]);

    let slice = buffer.slice(..size);
    let (tx, rx) = std::sync::mpsc::channel();
    slice.map_async(wgpu::MapMode::Read, move |result| {
        let _ = tx.send(result);
    });
    device.poll(wgpu::PollType::wait_indefinitely()).expect("device poll while reading back");
    rx.recv().expect("map callback").expect("map readback buffer");

    let mut rgba = Vec::with_capacity((w * h * 4) as usize);
    {
        let data = slice.get_mapped_range().expect("mapped range");
        for row in data.chunks_exact(padded_row as usize).take(h as usize) {
            rgba.extend_from_slice(&row[..(w * 4) as usize]);
        }
    }
    buffer.unmap();
    if bgra {
        for px in rgba.chunks_exact_mut(4) {
            px.swap(0, 2);
        }
    }
    Image { width: w, height: h, rgba }
}
