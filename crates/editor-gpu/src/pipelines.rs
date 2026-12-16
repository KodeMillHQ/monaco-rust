//! Bind group layouts and render pipelines.

use crate::shaders;

/// Straight-alpha source-over, exactly what `raster::render` does per pixel:
/// `rgb = src.rgb * src.a + dst.rgb * (1 - src.a)`. The destination alpha is
/// kept opaque (the frame is always cleared with alpha 1).
const STRAIGHT_ALPHA_OVER: wgpu::BlendState = wgpu::BlendState {
    color: wgpu::BlendComponent {
        src_factor: wgpu::BlendFactor::SrcAlpha,
        dst_factor: wgpu::BlendFactor::OneMinusSrcAlpha,
        operation: wgpu::BlendOperation::Add,
    },
    alpha: wgpu::BlendComponent {
        src_factor: wgpu::BlendFactor::One,
        dst_factor: wgpu::BlendFactor::OneMinusSrcAlpha,
        operation: wgpu::BlendOperation::Add,
    },
};

/// Layouts and shader modules shared by every target format.
pub(crate) struct Shared {
    pub(crate) scene_module: wgpu::ShaderModule,
    pub(crate) globals_layout: wgpu::BindGroupLayout,
    pub(crate) atlas_layout: wgpu::BindGroupLayout,
    rect_layout: wgpu::PipelineLayout,
    glyph_layout: wgpu::PipelineLayout,
}

/// The three scene pipelines for one color target format.
pub(crate) struct ScenePipelines {
    pub(crate) format: wgpu::TextureFormat,
    pub(crate) rect: wgpu::RenderPipeline,
    pub(crate) mask: wgpu::RenderPipeline,
    pub(crate) color: wgpu::RenderPipeline,
}

/// Full-screen copy for sRGB targets.
pub(crate) struct Blit {
    pub(crate) layout: wgpu::BindGroupLayout,
    pub(crate) pipeline: wgpu::RenderPipeline,
}

fn texture_entry(visibility: wgpu::ShaderStages) -> wgpu::BindGroupLayoutEntry {
    wgpu::BindGroupLayoutEntry {
        binding: 0,
        visibility,
        ty: wgpu::BindingType::Texture {
            // `textureLoad` only: no sampler, so unfilterable float is enough.
            sample_type: wgpu::TextureSampleType::Float { filterable: false },
            view_dimension: wgpu::TextureViewDimension::D2,
            multisampled: false,
        },
        count: None,
    }
}

impl Shared {
    pub(crate) fn new(device: &wgpu::Device) -> Self {
        let scene_module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("editor-gpu scene"),
            source: wgpu::ShaderSource::Wgsl(shaders::SCENE.into()),
        });
        let globals_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("editor-gpu globals"),
            entries: &[wgpu::BindGroupLayoutEntry {
                binding: 0,
                visibility: wgpu::ShaderStages::VERTEX,
                ty: wgpu::BindingType::Buffer {
                    ty: wgpu::BufferBindingType::Uniform,
                    has_dynamic_offset: false,
                    min_binding_size: wgpu::BufferSize::new(16),
                },
                count: None,
            }],
        });
        let atlas_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("editor-gpu atlas"),
            entries: &[texture_entry(wgpu::ShaderStages::FRAGMENT)],
        });
        let rect_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("editor-gpu rect layout"),
            bind_group_layouts: &[Some(&globals_layout)],
            immediate_size: 0,
        });
        let glyph_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("editor-gpu glyph layout"),
            bind_group_layouts: &[Some(&globals_layout), Some(&atlas_layout)],
            immediate_size: 0,
        });
        Self { scene_module, globals_layout, atlas_layout, rect_layout, glyph_layout }
    }
}

const RECT_ATTRS: [wgpu::VertexAttribute; 2] = wgpu::vertex_attr_array![0 => Float32x4, 1 => Unorm8x4];
const GLYPH_ATTRS: [wgpu::VertexAttribute; 3] = wgpu::vertex_attr_array![0 => Float32x4, 1 => Uint32x2, 2 => Unorm8x4];

impl ScenePipelines {
    pub(crate) fn new(device: &wgpu::Device, shared: &Shared, format: wgpu::TextureFormat) -> Self {
        let rect_buffers = [Some(wgpu::VertexBufferLayout {
            array_stride: size_of::<crate::RectInstance>() as u64,
            step_mode: wgpu::VertexStepMode::Instance,
            attributes: &RECT_ATTRS,
        })];
        let glyph_buffers = [Some(wgpu::VertexBufferLayout {
            array_stride: size_of::<crate::GlyphInstance>() as u64,
            step_mode: wgpu::VertexStepMode::Instance,
            attributes: &GLYPH_ATTRS,
        })];
        let make = |label: &str, layout: &wgpu::PipelineLayout, vs: &str, fs: &str, buffers: &[Option<wgpu::VertexBufferLayout>]| {
            device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some(label),
                layout: Some(layout),
                vertex: wgpu::VertexState {
                    module: &shared.scene_module,
                    entry_point: Some(vs),
                    compilation_options: wgpu::PipelineCompilationOptions::default(),
                    buffers,
                },
                primitive: wgpu::PrimitiveState { topology: wgpu::PrimitiveTopology::TriangleStrip, ..Default::default() },
                depth_stencil: None,
                multisample: wgpu::MultisampleState::default(),
                fragment: Some(wgpu::FragmentState {
                    module: &shared.scene_module,
                    entry_point: Some(fs),
                    compilation_options: wgpu::PipelineCompilationOptions::default(),
                    targets: &[Some(wgpu::ColorTargetState {
                        format,
                        blend: Some(STRAIGHT_ALPHA_OVER),
                        write_mask: wgpu::ColorWrites::ALL,
                    })],
                }),
                multiview_mask: None,
                cache: None,
            })
        };
        Self {
            format,
            rect: make("editor-gpu rects", &shared.rect_layout, "vs_rect", "fs_rect", &rect_buffers),
            mask: make("editor-gpu mask glyphs", &shared.glyph_layout, "vs_glyph", "fs_mask", &glyph_buffers),
            color: make("editor-gpu color glyphs", &shared.glyph_layout, "vs_glyph", "fs_color", &glyph_buffers),
        }
    }
}

impl Blit {
    pub(crate) fn new(device: &wgpu::Device, target_format: wgpu::TextureFormat) -> Self {
        let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("editor-gpu srgb blit"),
            source: wgpu::ShaderSource::Wgsl(shaders::SRGB_BLIT.into()),
        });
        let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("editor-gpu blit source"),
            entries: &[texture_entry(wgpu::ShaderStages::FRAGMENT)],
        });
        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("editor-gpu blit layout"),
            bind_group_layouts: &[Some(&layout)],
            immediate_size: 0,
        });
        let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("editor-gpu srgb blit"),
            layout: Some(&pipeline_layout),
            vertex: wgpu::VertexState {
                module: &module,
                entry_point: Some("vs_blit"),
                compilation_options: wgpu::PipelineCompilationOptions::default(),
                buffers: &[],
            },
            primitive: wgpu::PrimitiveState::default(),
            depth_stencil: None,
            multisample: wgpu::MultisampleState::default(),
            fragment: Some(wgpu::FragmentState {
                module: &module,
                entry_point: Some("fs_blit"),
                compilation_options: wgpu::PipelineCompilationOptions::default(),
                targets: &[Some(wgpu::ColorTargetState { format: target_format, blend: None, write_mask: wgpu::ColorWrites::ALL })],
            }),
            multiview_mask: None,
            cache: None,
        });
        Self { layout, pipeline }
    }
}
