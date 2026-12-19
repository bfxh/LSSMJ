// Fullscreen post-processing shaders for `lssmj-scene-wgpu`:
//
//   Pipeline order:
//     HDR scene (MRT colour + indirect + normal, depth)
//       -> SSAO (half-res hemisphere AO from depth + normal, H/V blur)
//       -> AO apply (multiplies SSAO into the indirect/IBL term only)
//       -> TAA (Halton(2,3) jittered current frame reprojected into history)
//       -> bloom extract / blur H / blur V
//       -> DOF (depth-based CoC 9-tap disc blur; pass-through when off)
//       -> composite (exposure, bloom, vignette, grain, ACES) -> surface
//       -> HUD/glyph (not post-processed, never jittered).
//
// Bindings are unique module-wide (never aliased with a different type):
//   0/1  bloom extract source + sampler
//   2..4 bloom/AO blur uniform + source + sampler
//   5..8 composite uniform + HDR (DOF output) + bloom + clamp sampler
//   9    ssao uniform (SSAO pass + AO apply)
//   10   scene depth texture (SSAO, TAA, DOF; textureLoad only)
//   11   scene normal texture (SSAO; textureLoad only)
//   12   AO texture (AO apply)
//   13   taa uniform
//   14   taa history colour
//   15   taa source (AO-applied HDR)
//   16   previous-frame depth
//   17   dof uniform
//   18   dof source (TAA-resolved HDR)
//   19   scene full HDR colour (AO apply)
//   20   scene indirect-only HDR colour (AO apply)

struct PostParams {
    // [exposure, bloom_strength, vignette, grain] from PostFxSettings.
    settings: vec4<f32>,
    // [width, height, 0, 0] of the surface target in pixels.
    viewport: vec4<f32>,
};

struct BlurParams {
    // xy = UV step per blur tap (1 / bloom-or-AO width, 0) or (0, 1 / height).
    step: vec4<f32>,
};

struct SsaoParams {
    // Current (jittered when TAA is on) camera-relative view-projection.
    proj: mat4x4<f32>,
    // Its inverse (clip space -> camera-relative position).
    inv_proj: mat4x4<f32>,
    // [radius_m, bias_m, ssao_strength, 0].
    params: vec4<f32>,
    // [full_width, full_height, half_width, half_height].
    viewport: vec4<f32>,
};

struct TaaParams {
    // Inverse of the current jittered view-projection.
    inv_vp: mat4x4<f32>,
    // Previous frame's unjittered view-projection.
    prev_vp: mat4x4<f32>,
    // Current and previous camera world positions (xyz + pad).
    camera_world: vec4<f32>,
    prev_camera_world: vec4<f32>,
    // [history_valid, current_weight, near_m, far_m].
    params: vec4<f32>,
    // [prev_near_m, prev_far_m, 0, 0].
    prev_near_far: vec4<f32>,
};

struct DofParams {
    // [dof_strength, focus_distance_m, aperture, near_m].
    params: vec4<f32>,
    // [far_m, max_radius_px, 0, 0].
    params2: vec4<f32>,
};

// Extract pass (group 0): HDR colour resolved by TAA.
@group(0) @binding(0) var hdr_source: texture_2d<f32>;
@group(0) @binding(1) var hdr_source_sampler: sampler;

// Blur pass (group 0): one axis of the blur over a bloom or AO target.
@group(0) @binding(2) var<uniform> blur: BlurParams;
@group(0) @binding(3) var blur_source: texture_2d<f32>;
@group(0) @binding(4) var blur_sampler: sampler;

// Composite pass (group 0): DOF-resolved HDR colour + bloom + clamp sampler.
@group(0) @binding(5) var<uniform> post: PostParams;
@group(0) @binding(6) var hdr_texture: texture_2d<f32>;
@group(0) @binding(7) var bloom_texture: texture_2d<f32>;
@group(0) @binding(8) var composite_sampler: sampler;

// SSAO pass.
@group(0) @binding(9) var<uniform> ssao: SsaoParams;
@group(0) @binding(10) var depth_texture: texture_depth_2d;
@group(0) @binding(11) var normal_texture: texture_2d<f32>;

// AO apply pass.
@group(0) @binding(12) var ao_texture: texture_2d<f32>;
@group(0) @binding(19) var scene_color_texture: texture_2d<f32>;
@group(0) @binding(20) var scene_indirect_texture: texture_2d<f32>;

// TAA resolve pass.
@group(0) @binding(13) var<uniform> taa: TaaParams;
@group(0) @binding(14) var taa_history: texture_2d<f32>;
@group(0) @binding(15) var taa_source: texture_2d<f32>;
@group(0) @binding(16) var prev_depth_texture: texture_depth_2d;

// DOF pass.
@group(0) @binding(17) var<uniform> dof: DofParams;
@group(0) @binding(18) var dof_source: texture_2d<f32>;

// Bright-pass threshold in linear HDR units: only radiance above this blooms.
const BLOOM_THRESHOLD: f32 = 1.0;
// Upper clamp on the extracted bloom colour, keeps fireflies bounded and
// keeps +inf/NaN out of the blur taps.
const BLOOM_MAX_INPUT: f32 = 16.0;
// Upper clamp on the HDR sample in the composite, keeps the ACES division
// finite even if the scene pass stored an overflowing half-float value.
const HDR_MAX_INPUT: f32 = 64.0;
const TAU: f32 = 6.28318530718;
// Fixed deterministic SSAO hemisphere sample count.
const SSAO_SAMPLES: i32 = 16;

struct PostVarying {
    @builtin(position) clip: vec4<f32>,
    @location(0) uv: vec2<f32>,
};

// One oversized triangle covering the whole viewport. uv (0, 0) is the
// top-left of the source/target texture (wgpu framebuffer origin), matching
// the scene pass, which renders into an offscreen texture with the same
// orientation as the surface.
@vertex
fn vs_post(@builtin(vertex_index) index: u32) -> PostVarying {
    var positions = array<vec2<f32>, 3>(
        vec2<f32>(-1.0, -1.0),
        vec2<f32>(3.0, -1.0),
        vec2<f32>(-1.0, 3.0),
    );
    let position = positions[index];
    var out: PostVarying;
    out.clip = vec4<f32>(position, 0.0, 1.0);
    out.uv = vec2<f32>(position.x * 0.5 + 0.5, 0.5 - position.y * 0.5);
    return out;
}

@fragment
fn fs_bloom_extract(in: PostVarying) -> @location(0) vec4<f32> {
    let dims = vec2<f32>(textureDimensions(hdr_source));
    let texel = 1.0 / max(dims, vec2<f32>(1.0));
    // Four bilinear taps one full-resolution texel off-centre; each averages a
    // 2x2 footprint, together they cover the 4x4 block under this 1/4-res
    // output pixel.
    var color = textureSample(hdr_source, hdr_source_sampler, in.uv + vec2<f32>(-1.0, -1.0) * texel).rgb;
    color = color + textureSample(hdr_source, hdr_source_sampler, in.uv + vec2<f32>(1.0, -1.0) * texel).rgb;
    color = color + textureSample(hdr_source, hdr_source_sampler, in.uv + vec2<f32>(-1.0, 1.0) * texel).rgb;
    color = color + textureSample(hdr_source, hdr_source_sampler, in.uv + vec2<f32>(1.0, 1.0) * texel).rgb;
    color = color * 0.25;
    // Clamp before the bright-pass weight so an overflowing HDR pixel cannot
    // turn the ratio into NaN.
    color = min(max(color, vec3<f32>(0.0)), vec3<f32>(BLOOM_MAX_INPUT));

    // Soft bright-pass on the brightest channel: keeps the colour ratio of hot
    // pixels, emits nothing at or below the threshold.
    let peak = max(color.r, max(color.g, color.b));
    let weight = max(peak - BLOOM_THRESHOLD, 0.0) / max(peak, 1.0e-4);
    let bright = min(color * weight, vec3<f32>(BLOOM_MAX_INPUT));
    return vec4<f32>(bright, 1.0);
}

@fragment
fn fs_bloom_blur(in: PostVarying) -> @location(0) vec4<f32> {
    // 9 taps at 0, +-1, +-2, +-3, +-4 texels with a normalised Gaussian kernel.
    let step = blur.step.xy;
    var sum = textureSample(blur_source, blur_sampler, in.uv).rgb * 0.227027;
    sum = sum + (textureSample(blur_source, blur_sampler, in.uv + step).rgb
        + textureSample(blur_source, blur_sampler, in.uv - step).rgb) * 0.1945946;
    sum = sum + (textureSample(blur_source, blur_sampler, in.uv + step * 2.0).rgb
        + textureSample(blur_source, blur_sampler, in.uv - step * 2.0).rgb) * 0.1216216;
    sum = sum + (textureSample(blur_source, blur_sampler, in.uv + step * 3.0).rgb
        + textureSample(blur_source, blur_sampler, in.uv - step * 3.0).rgb) * 0.054054;
    sum = sum + (textureSample(blur_source, blur_sampler, in.uv + step * 4.0).rgb
        + textureSample(blur_source, blur_sampler, in.uv - step * 4.0).rgb) * 0.016216;
    return vec4<f32>(sum, 1.0);
}

// ---------------------------------------------------------------------------
// SSAO
// ---------------------------------------------------------------------------

// Interleaved gradient noise in 0..1 from the half-res pixel coordinate: a
// deterministic per-pixel rotation angle (no time input, no noise texture).
fn ssao_noise(pixel: vec2<u32>) -> f32 {
    let x = f32(pixel.x);
    let y = f32(pixel.y);
    return fract(52.9829189 * fract(0.06711056 * x + 0.00583715 * y));
}

// Reconstructs the camera-relative position of a depth sample at `uv`.
fn reconstruct_position(uv: vec2<f32>, depth: f32) -> vec3<f32> {
    let ndc = vec4<f32>(uv.x * 2.0 - 1.0, 1.0 - uv.y * 2.0, depth, 1.0);
    let homogeneous = ssao.inv_proj * ndc;
    return homogeneous.xyz / max(abs(homogeneous.w), 1.0e-9) * sign(homogeneous.w);
}

// Half-resolution SSAO: 16 fixed hemisphere samples around the reconstructed
// camera-relative position, rotated per pixel, depth-tested against the scene
// depth. Output 1.0 = unoccluded, 0.0 = fully occluded (written to Rgba8Unorm).
@fragment
fn fs_ssao(in: PostVarying) -> @location(0) vec4<f32> {
    let full_dims = vec2<i32>(i32(ssao.viewport.x), i32(ssao.viewport.y));
    let max_pixel = full_dims - vec2<i32>(1, 1);
    let full_f = vec2<f32>(full_dims);
    let center_px = clamp(vec2<i32>(in.uv * full_f), vec2<i32>(0, 0), max_pixel);
    let depth = textureLoad(depth_texture, center_px, 0);
    if (depth >= 0.99999) {
        return vec4<f32>(1.0, 1.0, 1.0, 1.0);
    }
    let normal_raw = textureLoad(normal_texture, center_px, 0).xyz;
    let normal_len_sq = dot(normal_raw, normal_raw);
    if (normal_len_sq < 0.25) {
        return vec4<f32>(1.0, 1.0, 1.0, 1.0);
    }
    let n = normal_raw / sqrt(normal_len_sq);
    let uv = in.uv;
    let p = reconstruct_position(uv, depth);

    // Per-pixel rotation of the hemisphere kernel around the normal.
    let pixel = vec2<u32>(u32(in.clip.x), u32(in.clip.y));
    let angle = ssao_noise(pixel) * TAU;
    let up = select(vec3<f32>(0.0, 1.0, 0.0), vec3<f32>(1.0, 0.0, 0.0), abs(n.y) > 0.99);
    let t0 = normalize(cross(up, n));
    let b0 = cross(n, t0);
    let cs = cos(angle);
    let sn = sin(angle);
    let t = t0 * cs + b0 * sn;
    let b = -t0 * sn + b0 * cs;

    let radius = ssao.params.x;
    let bias = ssao.params.y;
    var occlusion = 0.0;
    for (var i = 0; i < SSAO_SAMPLES; i = i + 1) {
        let fi = f32(i) + 0.5;
        let r = sqrt(fi / f32(SSAO_SAMPLES));
        let phi = fi * 2.39996323;
        let hemisphere = vec3<f32>(r * cos(phi), r * sin(phi), sqrt(max(0.0, 1.0 - r * r)));
        let unit = f32(i) / f32(SSAO_SAMPLES);
        let scale = 0.25 + 0.75 * unit * unit;
        let q = p + (t * hemisphere.x + b * hemisphere.y + n * hemisphere.z) * (radius * scale);
        let clip = ssao.proj * vec4<f32>(q, 1.0);
        if (clip.w <= 1.0e-6) {
            continue;
        }
        let ndc = clip.xyz / clip.w;
        let suv = vec2<f32>(ndc.x * 0.5 + 0.5, 0.5 - ndc.y * 0.5);
        if (suv.x < 0.0 || suv.x > 1.0 || suv.y < 0.0 || suv.y > 1.0 || ndc.z < 0.0 || ndc.z > 1.0) {
            continue;
        }
        let sample_px = clamp(vec2<i32>(suv * full_f), vec2<i32>(0, 0), max_pixel);
        let sample_depth = textureLoad(depth_texture, sample_px, 0);
        if (sample_depth >= 0.99999) {
            continue;
        }
        let sample_pos = reconstruct_position(suv, sample_depth);
        // Range check on the forward-depth gap between the fragment and the
        // stored geometry (soft cutoff at the SSAO radius); occlusion when
        // the stored geometry is closer to the camera than the sample point.
        let depth_gap = abs(p.z - sample_pos.z);
        if (depth_gap < radius) {
            let range = 1.0 - smoothstep(radius * 0.75, radius, depth_gap);
            let occluded = select(0.0, 1.0, sample_pos.z < q.z - bias);
            occlusion = occlusion + occluded * range;
        }
    }
    let ao = clamp(1.0 - occlusion / f32(SSAO_SAMPLES), 0.0, 1.0);
    return vec4<f32>(ao, ao, ao, 1.0);
}

// Separable 9-tap Gaussian blur over the half-res AO target (same taps and
// weights as the bloom blur; outputs scalar AO replicated into RGBA).
@fragment
fn fs_ao_blur(in: PostVarying) -> @location(0) vec4<f32> {
    let step = blur.step.xy;
    var sum = textureSampleLevel(blur_source, blur_sampler, in.uv, 0.0).r * 0.227027;
    sum = sum + (textureSampleLevel(blur_source, blur_sampler, in.uv + step, 0.0).r
        + textureSampleLevel(blur_source, blur_sampler, in.uv - step, 0.0).r) * 0.1945946;
    sum = sum + (textureSampleLevel(blur_source, blur_sampler, in.uv + step * 2.0, 0.0).r
        + textureSampleLevel(blur_source, blur_sampler, in.uv - step * 2.0, 0.0).r) * 0.1216216;
    sum = sum + (textureSampleLevel(blur_source, blur_sampler, in.uv + step * 3.0, 0.0).r
        + textureSampleLevel(blur_source, blur_sampler, in.uv - step * 3.0, 0.0).r) * 0.054054;
    sum = sum + (textureSampleLevel(blur_source, blur_sampler, in.uv + step * 4.0, 0.0).r
        + textureSampleLevel(blur_source, blur_sampler, in.uv - step * 4.0, 0.0).r) * 0.016216;
    return vec4<f32>(sum, sum, sum, 1.0);
}

// Applies AO to the indirect (IBL/ambient) term only:
//   colour' = (colour - indirect) + indirect * clamp(1 - strength * (1 - ao), 0, 1)
// Direct light, specular highlights and emissive are never darkened.
@fragment
fn fs_ao_apply(in: PostVarying) -> @location(0) vec4<f32> {
    let color = textureSampleLevel(scene_color_texture, composite_sampler, in.uv, 0.0).rgb;
    let indirect = textureSampleLevel(scene_indirect_texture, composite_sampler, in.uv, 0.0).rgb;
    let ao = textureSampleLevel(ao_texture, composite_sampler, in.uv, 0.0).r;
    let strength = ssao.params.z;
    let factor = clamp(1.0 - strength * (1.0 - ao), 0.0, 1.0);
    let rgb = (color - indirect) + indirect * factor;
    return vec4<f32>(max(rgb, vec3<f32>(0.0)), 1.0);
}

// ---------------------------------------------------------------------------
// TAA
// ---------------------------------------------------------------------------

// Inverse of the camera depth projection: non-linear 0..1 depth -> linear
// forward view depth (metres).
fn linearize_depth(depth: f32, near: f32, far: f32) -> f32 {
    let d = clamp(depth, 0.0, 1.0);
    let denominator = far - d * (far - near);
    if (abs(denominator) < 1.0e-9) {
        return far;
    }
    return near * far / denominator;
}

// Temporal resolve: when history is valid, reconstruct the camera-relative
// world position from the current depth, reproject it with the previous
// frame's view-projection, reject out-of-bounds / background / large depth
// mismatches, and blend `current_weight` of the jittered current frame with
// the rest of the history colour (0.1 current + 0.9 history). When history is
// invalid (first frame, resize, camera jump, TAA disabled) the current colour
// passes through unchanged.
@fragment
fn fs_taa(in: PostVarying) -> @location(0) vec4<f32> {
    let dims_f = vec2<f32>(textureDimensions(taa_source));
    let dims = vec2<i32>(textureDimensions(taa_source));
    let max_px = dims - vec2<i32>(1, 1);
    let px = clamp(vec2<i32>(in.clip.xy), vec2<i32>(0, 0), max_px);
    let current = textureSampleLevel(taa_source, composite_sampler, in.uv, 0.0).rgb;
    if (taa.params.x < 0.5) {
        return vec4<f32>(current, 1.0);
    }

    // 3x3 neighbourhood colour bounds of the current frame; history is
    // clamped to them so stale/ghost colours cannot accumulate.
    var lo = current;
    var hi = current;
    for (var dy = -1; dy <= 1; dy = dy + 1) {
        for (var dx = -1; dx <= 1; dx = dx + 1) {
            let tap = textureLoad(
                taa_source,
                clamp(px + vec2<i32>(dx, dy), vec2<i32>(0, 0), max_px),
                0,
            ).rgb;
            lo = min(lo, tap);
            hi = max(hi, tap);
        }
    }

    let depth = textureLoad(depth_texture, px, 0);
    var prev_uv = in.uv;
    if (depth >= 0.99999) {
        // Background pixel: history is sampled at the same uv (no motion
        // vectors) and clamped to the neighbourhood bounds, so jittered
        // silhouette pixels still converge without accumulating stale ghosts.
        prev_uv = in.uv;
    } else {
        // Reconstruct the camera-relative position and reproject it with the
        // previous frame's (jittered) view-projection.
        let ndc = vec3<f32>(in.uv.x * 2.0 - 1.0, 1.0 - in.uv.y * 2.0, depth);
        let world_h = taa.inv_vp * vec4<f32>(ndc, 1.0);
        if (abs(world_h.w) < 1.0e-9) {
            return vec4<f32>(current, 1.0);
        }
        let current_relative = world_h.xyz / world_h.w;
        let world = taa.camera_world.xyz + current_relative;
        let prev_relative = world - taa.prev_camera_world.xyz;
        let prev_clip = taa.prev_vp * vec4<f32>(prev_relative, 1.0);
        if (prev_clip.w <= 1.0e-6) {
            return vec4<f32>(current, 1.0);
        }
        let prev_ndc = prev_clip.xyz / prev_clip.w;
        prev_uv = vec2<f32>(prev_ndc.x * 0.5 + 0.5, 0.5 - prev_ndc.y * 0.5);
        if (prev_uv.x < 0.0 || prev_uv.x > 1.0 || prev_uv.y < 0.0 || prev_uv.y > 1.0 ||
            prev_ndc.z < 0.0 || prev_ndc.z > 1.0) {
            return vec4<f32>(current, 1.0);
        }
        let prev_px = clamp(vec2<i32>(prev_uv * dims_f), vec2<i32>(0, 0), max_px);
        let prev_stored = textureLoad(prev_depth_texture, prev_px, 0);
        if (prev_stored >= 0.99999) {
            return vec4<f32>(current, 1.0);
        }
        let prev_near = taa.prev_near_far.x;
        let prev_far = taa.prev_near_far.y;
        let expected_linear = linearize_depth(prev_ndc.z, prev_near, prev_far);
        let stored_linear = linearize_depth(prev_stored, prev_near, prev_far);
        if (abs(stored_linear - expected_linear) > max(0.05, 0.03 * expected_linear)) {
            return vec4<f32>(current, 1.0);
        }
    }
    let history = clamp(
        textureSampleLevel(taa_history, composite_sampler, prev_uv, 0.0).rgb,
        lo,
        hi,
    );
    let weight = clamp(taa.params.y, 0.0, 1.0);
    let resolved = mix(history, current, weight);
    return vec4<f32>(max(resolved, vec3<f32>(0.0)), 1.0);
}

// ---------------------------------------------------------------------------
// Depth of field
// ---------------------------------------------------------------------------

// Depth-based 9-tap disc blur: circle of confusion from the linear view depth
// relative to focus_distance_m, scaled by aperture and dof_strength. Disabled
// (strength 0) passes the resolved HDR colour through unchanged; background
// pixels also pass through.
@fragment
fn fs_dof(in: PostVarying) -> @location(0) vec4<f32> {
    let current = textureSampleLevel(dof_source, composite_sampler, in.uv, 0.0).rgb;
    let strength = dof.params.x;
    if (strength <= 0.0) {
        return vec4<f32>(current, 1.0);
    }
    let dims = vec2<f32>(textureDimensions(dof_source));
    let dims_i = vec2<i32>(textureDimensions(dof_source));
    let px = clamp(vec2<i32>(in.clip.xy), vec2<i32>(0, 0), dims_i - vec2<i32>(1, 1));
    let depth = textureLoad(depth_texture, px, 0);
    if (depth >= 0.99999) {
        return vec4<f32>(current, 1.0);
    }
    let near = dof.params.w;
    let far = dof.params2.x;
    let linear = linearize_depth(depth, near, far);
    let focus = max(dof.params.y, 0.01);
    let aperture = dof.params.z;
    let coc = clamp(aperture * abs(linear - focus) / max(linear, 0.05), 0.0, 1.0) * strength;
    let radius_px = coc * dof.params2.y;
    if (radius_px < 0.25) {
        return vec4<f32>(current, 1.0);
    }
    let radius_uv = radius_px / max(dims, vec2<f32>(1.0));
    var offsets = array<vec2<f32>, 8>(
        vec2<f32>(1.0, 0.0),
        vec2<f32>(-1.0, 0.0),
        vec2<f32>(0.0, 1.0),
        vec2<f32>(0.0, -1.0),
        vec2<f32>(0.70710678, 0.70710678),
        vec2<f32>(-0.70710678, 0.70710678),
        vec2<f32>(0.70710678, -0.70710678),
        vec2<f32>(-0.70710678, -0.70710678),
    );
    var sum = current * 0.25;
    for (var i = 0; i < 8; i = i + 1) {
        let tap = textureSampleLevel(
            dof_source,
            composite_sampler,
            in.uv + offsets[i] * radius_uv,
            0.0,
        ).rgb;
        sum = sum + tap * 0.09375;
    }
    return vec4<f32>(max(sum, vec3<f32>(0.0)), 1.0);
}

fn aces_tonemap(color: vec3<f32>) -> vec3<f32> {
    let mapped = (color * (2.51 * color + 0.03)) / (color * (2.43 * color + 0.59) + 0.14);
    return clamp(mapped, vec3<f32>(0.0), vec3<f32>(1.0));
}

// Deterministic noise in -1..=1 derived only from the integer pixel
// coordinate (no time input), so identical frames read back identically.
fn grain_noise(pixel: vec2<u32>) -> f32 {
    var h = pixel.x * 374761393u + pixel.y * 668265263u + 1013904223u;
    h = (h ^ (h >> 13u)) * 1274126177u;
    h = h ^ (h >> 16u);
    let unit = f32(h & 0xffffu) / 65535.0;
    return unit * 2.0 - 1.0;
}

@fragment
fn fs_composite(in: PostVarying) -> @location(0) vec4<f32> {
    let exposure = post.settings.x;
    let bloom_strength = post.settings.y;
    let vignette = post.settings.z;
    let grain = post.settings.w;

    var color = min(
        textureSample(hdr_texture, composite_sampler, in.uv).rgb,
        vec3<f32>(HDR_MAX_INPUT),
    );
    // Uniform branch: when bloom is disabled the bloom targets may hold no
    // rendered content yet, so they are never sampled.
    if (bloom_strength > 0.0) {
        color = color + textureSample(bloom_texture, composite_sampler, in.uv).rgb * bloom_strength;
    }
    color = color * exposure;

    // Vignette: elliptical radial falloff matching the viewport aspect; 0 at
    // the centre, 1 in the corners. `vignette == 0` leaves colour untouched.
    let aspect = max(post.viewport.x, 1.0) / max(post.viewport.y, 1.0);
    let extent = vec2<f32>(aspect, 1.0);
    let centered = (in.uv * 2.0 - vec2<f32>(1.0)) * extent / max(length(extent), 1.0);
    let falloff = smoothstep(0.3, 1.0, dot(centered, centered));
    color = color * (1.0 - vignette * falloff);

    // Deterministic additive grain before the tone curve; grain == 0 adds 0.
    let pixel = vec2<u32>(u32(in.clip.x), u32(in.clip.y));
    color = color + vec3<f32>(grain_noise(pixel) * grain);
    color = max(color, vec3<f32>(0.0));

    // ACES tone curve into display-linear 0..1; the sRGB surface lets the
    // hardware apply the final linear -> sRGB encode.
    let mapped = aces_tonemap(color);
    return vec4<f32>(mapped, 1.0);
}
