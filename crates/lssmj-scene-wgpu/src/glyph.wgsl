//! Textured R8 glyph atlas pass for the 2D HUD layer of `lssmj-scene-wgpu`.
//!
//! Glyph quads are uploaded in NDC (converted on the CPU from physical pixel
//! positions) with an atlas UV and a linear RGBA color. The fragment shader
//! samples the single-channel `R8Unorm` coverage atlas with a linear
//! clamp-to-edge sampler and multiplies the coverage into the vertex alpha, so
//! glyphs use the same straight-alpha blending as the flat HUD pass. There is
//! no depth attachment and the pass draws straight onto the surface after the
//! flat HUD pass.

@group(0) @binding(0) var glyph_atlas: texture_2d<f32>;
@group(0) @binding(1) var glyph_sampler: sampler;

struct GlyphVertex {
    @location(0) pos: vec2<f32>,
    @location(1) uv: vec2<f32>,
    @location(2) color: vec4<f32>,
};

struct GlyphVarying {
    @builtin(position) clip: vec4<f32>,
    @location(0) uv: vec2<f32>,
    @location(1) color: vec4<f32>,
};

@vertex
fn vs_ui_glyph(vertex: GlyphVertex) -> GlyphVarying {
    var out: GlyphVarying;
    out.clip = vec4<f32>(vertex.pos, 0.0, 1.0);
    out.uv = vertex.uv;
    out.color = vertex.color;
    return out;
}

@fragment
fn fs_ui_glyph(in: GlyphVarying) -> @location(0) vec4<f32> {
    let coverage = textureSample(glyph_atlas, glyph_sampler, in.uv).r;
    return vec4<f32>(in.color.rgb, in.color.a * coverage);
}
