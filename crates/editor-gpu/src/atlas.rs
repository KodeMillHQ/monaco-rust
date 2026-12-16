//! Glyph atlas: one GPU texture plus a shelf packer.
//!
//! Glyphs are packed left to right on horizontal shelves; a shelf is opened
//! when no existing shelf of a suitable height has room. Texels are fetched
//! with `textureLoad`, so no padding between glyphs is needed.

/// Shelf allocator over a `size x size` square.
#[derive(Debug)]
pub(crate) struct ShelfPacker {
    size: u32,
    shelves: Vec<Shelf>,
    next_y: u32,
}

#[derive(Debug)]
struct Shelf {
    y: u32,
    height: u32,
    /// First free x on this shelf.
    x: u32,
}

/// Shelf heights are rounded up to this, so glyphs of 15, 16 and 17 pixels
/// share shelves instead of each opening their own.
const SHELF_QUANTUM: u32 = 4;

impl ShelfPacker {
    pub(crate) fn new(size: u32) -> Self {
        Self { size, shelves: Vec::new(), next_y: 0 }
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.shelves.is_empty()
    }

    pub(crate) fn alloc(&mut self, w: u32, h: u32) -> Option<(u32, u32)> {
        if w == 0 || h == 0 || w > self.size || h > self.size {
            return None;
        }
        // Best fit: the shortest existing shelf that is tall enough and has room.
        let size = self.size;
        let best = self
            .shelves
            .iter_mut()
            .filter(|s| s.height >= h && s.x + w <= size)
            .min_by_key(|s| s.height);
        if let Some(shelf) = best {
            let pos = (shelf.x, shelf.y);
            shelf.x += w;
            return Some(pos);
        }
        let height = h.div_ceil(SHELF_QUANTUM) * SHELF_QUANTUM;
        let height = height.min(self.size - self.next_y.min(self.size));
        if height < h {
            return None;
        }
        let y = self.next_y;
        self.next_y += height;
        self.shelves.push(Shelf { y, height, x: w });
        Some((0, y))
    }

    /// Enlarges the square. Existing allocations keep their positions.
    pub(crate) fn grow(&mut self, size: u32) {
        debug_assert!(size >= self.size);
        self.size = size;
    }

    pub(crate) fn reset(&mut self) {
        self.shelves.clear();
        self.next_y = 0;
    }
}

/// A square texture and its packer.
pub(crate) struct Atlas {
    label: &'static str,
    format: wgpu::TextureFormat,
    bytes_per_texel: u32,
    pub(crate) texture: wgpu::Texture,
    pub(crate) view: wgpu::TextureView,
    packer: ShelfPacker,
    size: u32,
    max_size: u32,
    initial_size: u32,
    /// Bumped whenever `texture` is replaced, so bind groups can be rebuilt.
    pub(crate) texture_version: u64,
}

impl Atlas {
    pub(crate) fn new(
        device: &wgpu::Device,
        label: &'static str,
        format: wgpu::TextureFormat,
        bytes_per_texel: u32,
        initial_size: u32,
        max_size: u32,
    ) -> Self {
        let (texture, view) = create_texture(device, label, format, initial_size);
        Self {
            label,
            format,
            bytes_per_texel,
            texture,
            view,
            packer: ShelfPacker::new(initial_size),
            size: initial_size,
            max_size,
            initial_size,
            texture_version: 0,
        }
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.packer.is_empty()
    }

    pub(crate) fn size(&self) -> u32 {
        self.size
    }

    pub(crate) fn try_alloc(&mut self, w: u32, h: u32) -> Option<(u32, u32)> {
        self.packer.alloc(w, h)
    }

    pub(crate) fn upload(&self, queue: &wgpu::Queue, x: u32, y: u32, w: u32, h: u32, data: &[u8]) {
        debug_assert_eq!(data.len(), (w * h * self.bytes_per_texel) as usize);
        queue.write_texture(
            wgpu::TexelCopyTextureInfo {
                texture: &self.texture,
                mip_level: 0,
                origin: wgpu::Origin3d { x, y, z: 0 },
                aspect: wgpu::TextureAspect::All,
            },
            data,
            wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(w * self.bytes_per_texel), rows_per_image: Some(h) },
            wgpu::Extent3d { width: w, height: h, depth_or_array_layers: 1 },
        );
    }

    /// Doubles the texture (up to the maximum), keeping the contents and all
    /// glyph positions. Returns `false` when already at the maximum.
    pub(crate) fn grow(&mut self, device: &wgpu::Device, queue: &wgpu::Queue) -> bool {
        if self.size >= self.max_size {
            return false;
        }
        let new_size = (self.size * 2).min(self.max_size);
        let (texture, view) = create_texture(device, self.label, self.format, new_size);
        let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor { label: Some("editor-gpu atlas grow") });
        encoder.copy_texture_to_texture(
            wgpu::TexelCopyTextureInfo { texture: &self.texture, mip_level: 0, origin: wgpu::Origin3d::ZERO, aspect: wgpu::TextureAspect::All },
            wgpu::TexelCopyTextureInfo { texture: &texture, mip_level: 0, origin: wgpu::Origin3d::ZERO, aspect: wgpu::TextureAspect::All },
            wgpu::Extent3d { width: self.size, height: self.size, depth_or_array_layers: 1 },
        );
        // Earlier `write_texture` calls are flushed before this submission.
        queue.submit([encoder.finish()]);
        self.texture = texture;
        self.view = view;
        self.packer.grow(new_size);
        self.size = new_size;
        self.texture_version += 1;
        true
    }

    /// Forgets every glyph. Texel contents are left as they are (they are
    /// only ever read through freshly allocated glyph rectangles).
    pub(crate) fn reset(&mut self) {
        self.packer.reset();
    }

    /// Back to the initial size and empty (used when the glyph generation
    /// changes: a different font size usually means different bitmap sizes).
    pub(crate) fn reset_to_initial(&mut self, device: &wgpu::Device) -> bool {
        self.packer.reset();
        if self.size == self.initial_size {
            return false;
        }
        let (texture, view) = create_texture(device, self.label, self.format, self.initial_size);
        self.texture = texture;
        self.view = view;
        self.packer = ShelfPacker::new(self.initial_size);
        self.size = self.initial_size;
        self.texture_version += 1;
        true
    }
}

fn create_texture(device: &wgpu::Device, label: &str, format: wgpu::TextureFormat, size: u32) -> (wgpu::Texture, wgpu::TextureView) {
    let texture = device.create_texture(&wgpu::TextureDescriptor {
        label: Some(label),
        size: wgpu::Extent3d { width: size, height: size, depth_or_array_layers: 1 },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format,
        usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST | wgpu::TextureUsages::COPY_SRC,
        view_formats: &[],
        texture_binding_view_dimension: None,
    });
    let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
    (texture, view)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn packs_without_overlap_and_reports_full() {
        let mut p = ShelfPacker::new(64);
        let mut placed: Vec<(u32, u32, u32, u32)> = Vec::new();
        let mut n = 0;
        while let Some((x, y)) = p.alloc(7 + n % 5, 9 + n % 7) {
            let (w, h) = (7 + n % 5, 9 + n % 7);
            assert!(x + w <= 64 && y + h <= 64);
            for &(ox, oy, ow, oh) in &placed {
                assert!(x + w <= ox || ox + ow <= x || y + h <= oy || oy + oh <= y, "overlap");
            }
            placed.push((x, y, w, h));
            n += 1;
        }
        assert!(n > 10, "only {n} fit");
        p.reset();
        assert!(p.alloc(64, 64).is_some());
    }

    #[test]
    fn grow_keeps_positions_and_adds_room() {
        let mut p = ShelfPacker::new(16);
        assert_eq!(p.alloc(10, 10), Some((0, 0)));
        assert_eq!(p.alloc(10, 10), None);
        p.grow(32);
        let second = p.alloc(10, 10).unwrap();
        assert_ne!(second, (0, 0));
    }

    #[test]
    fn oversized_is_refused() {
        let mut p = ShelfPacker::new(16);
        assert_eq!(p.alloc(17, 4), None);
        assert_eq!(p.alloc(4, 17), None);
        assert_eq!(p.alloc(0, 4), None);
    }
}
