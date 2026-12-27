// Textured RGBA8 overlay image layer for `lssmj-scene-wgpu`.
//
// Drawn after glass panels and before the HUD/glyph layers. Each image has
// its own texture/bind group and a 6-vertex rounded-rectangle quad whose clip
// positions are baked on the CPU for the current viewport size.
//
// Bindings are unique module-wide:
//   0  overlay RGBA8 sRGB texture
//   1  linear clamp sampler

@group(0) @binding(0) var image_texture: texture_2d<f32>;
@group(0) @binding(1) var image_sampler: sampler;

struct OverlayVertexInput {
    @location(0) clip: vec2<f32>,
    @location(1) uv: vec2<f32>,
    @location(2) rect: vec4<f32>,
    @location(3) params: vec2<f32>,
};

struct OverlayVarying {
    @builtin(position) clip: vec4<f32>,
    @location(0) uv: vec2<f32>,
    @location(1) @interpolate(flat) rect: vec4<f32>,
    @location(2) @interpolate(flat) params: vec2<f32>,
};

@vertex
fn vs_ui_image(v: OverlayVertexInput) -> OverlayVarying {
    var out: OverlayVarying;
    out.clip = vec4<f32>(v.clip, 0.0, 1.0);
    out.uv = v.uv;
    out.rect = v.rect;
    out.params = v.params;
    return out;
}

@fragment
fn fs_ui_image(in: OverlayVarying) -> @location(0) vec4<f32> {
    let color = textureSample(image_texture, image_sampler, in.uv);
    let p = in.clip.xy - in.rect.xy;
    let half = in.rect.zw;
    let r = min(in.params.x, min(half.x, half.y));
    let q = abs(p) - half + vec2<f32>(r);
    let d = min(max(q.x, q.y), 0.0) + length(max(q, vec2<f32>(0.0))) - r;
    let coverage = 1.0 - smoothstep(-0.75, 0.5, d);
    return vec4<f32>(color.rgb, color.a * coverage);
}
