//! WGSL sources, embedded as strings.
//!
//! All geometry is computed on the CPU in whole pixels (see the crate docs),
//! so the shaders only turn pixel coordinates into clip space and fetch atlas
//! texels with `textureLoad` (no sampler, no filtering, no UV rounding).

/// Instanced quads: solid rectangles and atlas glyphs.
///
/// Every instance is drawn as a 4-vertex triangle strip. `vertex_index`
/// picks the corner, so there is no vertex buffer besides the instances.
pub(crate) const SCENE: &str = r#"
struct Globals {
    // Target size in pixels (xy), padding (zw).
    size: vec4<f32>,
}
@group(0) @binding(0) var<uniform> globals: Globals;

fn to_clip(p: vec2<f32>) -> vec4<f32> {
    return vec4<f32>(
        p.x / globals.size.x * 2.0 - 1.0,
        1.0 - p.y / globals.size.y * 2.0,
        0.0,
        1.0,
    );
}

fn corner(vi: u32) -> vec2<f32> {
    return vec2<f32>(f32(vi & 1u), f32(vi >> 1u));
}

// ---- rectangles -----------------------------------------------------------

struct RectVarying {
    @builtin(position) pos: vec4<f32>,
    @location(0) color: vec4<f32>,
}

@vertex
fn vs_rect(
    @builtin(vertex_index) vi: u32,
    @location(0) rect: vec4<f32>,   // x, y, w, h in whole pixels
    @location(1) color: vec4<f32>,  // straight alpha, from unorm8x4
) -> RectVarying {
    var out: RectVarying;
    out.pos = to_clip(rect.xy + corner(vi) * rect.zw);
    out.color = color;
    return out;
}

@fragment
fn fs_rect(in: RectVarying) -> @location(0) vec4<f32> {
    return in.color;
}

// ---- glyphs ----------------------------------------------------------------

// Bound to the R8Unorm coverage atlas (fs_mask) or the Rgba8Unorm color atlas
// (fs_color): both are plain float textures, only the pipeline differs.
@group(1) @binding(0) var atlas: texture_2d<f32>;

struct GlyphVarying {
    @builtin(position) pos: vec4<f32>,
    @location(0) @interpolate(flat) color: vec4<f32>,
    @location(1) @interpolate(flat) dst_origin: vec2<f32>,
    @location(2) @interpolate(flat) src_origin: vec2<u32>,
}

@vertex
fn vs_glyph(
    @builtin(vertex_index) vi: u32,
    @location(0) dst: vec4<f32>,    // x, y, w, h on the target, whole pixels
    @location(1) src: vec2<u32>,    // top-left texel in the atlas
    @location(2) color: vec4<f32>,  // straight alpha, from unorm8x4
) -> GlyphVarying {
    var out: GlyphVarying;
    out.pos = to_clip(dst.xy + corner(vi) * dst.zw);
    out.color = color;
    out.dst_origin = dst.xy;
    out.src_origin = src;
    return out;
}

fn atlas_texel(in: GlyphVarying) -> vec2<i32> {
    // `pos` is the pixel centre (k + 0.5); dst_origin is a whole number.
    let local = vec2<i32>(floor(in.pos.xy - in.dst_origin));
    return vec2<i32>(in.src_origin) + local;
}

@fragment
fn fs_mask(in: GlyphVarying) -> @location(0) vec4<f32> {
    let coverage = textureLoad(atlas, atlas_texel(in), 0).r;
    // The reference computes the alpha in integers: a = color.a * coverage / 255,
    // truncated. Do the same quantization (the epsilon only absorbs float error).
    let a = floor(in.color.a * coverage * 255.0 + 0.001) / 255.0;
    return vec4<f32>(in.color.rgb, a);
}

@fragment
fn fs_color(in: GlyphVarying) -> @location(0) vec4<f32> {
    // Color bitmaps are drawn as they are (the item color is ignored).
    return textureLoad(atlas, atlas_texel(in), 0);
}
"#;

/// Full-screen copy used only for sRGB targets: the scene is rendered with
/// raw 8-bit values into a linear texture (so blending happens on the encoded
/// values, like the software reference), and this pass hands those values to
/// the sRGB target pre-decoded, so that the hardware's linear to sRGB encode on
/// write restores the exact same bytes.
pub(crate) const SRGB_BLIT: &str = r#"
@group(0) @binding(0) var scene: texture_2d<f32>;

@vertex
fn vs_blit(@builtin(vertex_index) vi: u32) -> @builtin(position) vec4<f32> {
    // One big triangle covering the viewport.
    let x = f32(i32(vi) / 2) * 4.0 - 1.0;
    let y = f32(i32(vi) & 1) * 4.0 - 1.0;
    return vec4<f32>(x, y, 0.0, 1.0);
}

fn srgb_to_linear(c: vec3<f32>) -> vec3<f32> {
    let lo = c / 12.92;
    let hi = pow((c + vec3<f32>(0.055)) / 1.055, vec3<f32>(2.4));
    return select(hi, lo, c <= vec3<f32>(0.04045));
}

@fragment
fn fs_blit(@builtin(position) pos: vec4<f32>) -> @location(0) vec4<f32> {
    let texel = textureLoad(scene, vec2<i32>(pos.xy), 0);
    return vec4<f32>(srgb_to_linear(texel.rgb), 1.0);
}
"#;
