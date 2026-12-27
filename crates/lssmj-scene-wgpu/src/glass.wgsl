// Liquid Glass pass for `lssmj-scene-wgpu`.
//
// Entry points:
//   vs_fullscreen + fs_downsample : 4-tap box downsample into the blur pyramid
//   vs_fullscreen + fs_blit       : copy the offscreen backdrop to the surface
//   vs_glass      + fs_glass      : per-panel liquid glass shader
//
// Binding numbers are unique module-wide (same convention as post.wgsl):
//   0    GlassGlobals (viewport: width, height, 1/width, 1/height)
//   1    linear clamp sampler
//   2    full-resolution backdrop (Rgba8UnormSrgb)
//   3..6 blur pyramid levels 1..4 (1/2, 1/4, 1/8, 1/16; linear HDR/LDR)
//   7    downsample params (1/src_w, 1/src_h, src_w, src_h)
//   8    downsample source
//   9    downsample sampler

struct GlassGlobals {
    // [width, height, 1/width, 1/height] in physical pixels.
    viewport: vec4<f32>,
};

@group(0) @binding(0) var<uniform> glass_globals: GlassGlobals;
@group(0) @binding(1) var glass_sampler: sampler;
@group(0) @binding(2) var backdrop_texture: texture_2d<f32>;
@group(0) @binding(3) var blur_1_texture: texture_2d<f32>;
@group(0) @binding(4) var blur_2_texture: texture_2d<f32>;
@group(0) @binding(5) var blur_3_texture: texture_2d<f32>;
@group(0) @binding(6) var blur_4_texture: texture_2d<f32>;

@group(0) @binding(7) var<uniform> ds_params: vec4<f32>;
@group(0) @binding(8) var ds_source: texture_2d<f32>;
@group(0) @binding(9) var ds_sampler: sampler;

struct FullscreenVarying {
    @builtin(position) clip: vec4<f32>,
    @location(0) uv: vec2<f32>,
};

@vertex
fn vs_fullscreen(@builtin(vertex_index) index: u32) -> FullscreenVarying {
    var positions = array<vec2<f32>, 3>(
        vec2<f32>(-1.0, 1.0),
        vec2<f32>(3.0, 1.0),
        vec2<f32>(-1.0, -3.0),
    );
    let p = positions[index];
    var out: FullscreenVarying;
    out.clip = vec4<f32>(p, 0.0, 1.0);
    out.uv = vec2<f32>((p.x + 1.0) * 0.5, (1.0 - p.y) * 0.5);
    return out;
}

@fragment
fn fs_downsample(in: FullscreenVarying) -> @location(0) vec4<f32> {
    // ds_params.xy = 1 / source size. A 3x3 Gaussian-weighted tap pattern
    // (center 4/16, axial 2/16, diagonal 1/16) denoises and anti-aliases while
    // halving resolution, avoiding the boxy/sparkly look of a plain 2x2 box.
    let uv = in.uv;
    let t = ds_params.xy;
    let o = t * 0.75;
    let dx = vec2<f32>(o.x, 0.0);
    let dy = vec2<f32>(0.0, o.y);
    var acc = textureSampleLevel(ds_source, ds_sampler, uv, 0.0) * 0.25;
    acc += textureSampleLevel(ds_source, ds_sampler, uv + dx, 0.0) * 0.125;
    acc += textureSampleLevel(ds_source, ds_sampler, uv - dx, 0.0) * 0.125;
    acc += textureSampleLevel(ds_source, ds_sampler, uv + dy, 0.0) * 0.125;
    acc += textureSampleLevel(ds_source, ds_sampler, uv - dy, 0.0) * 0.125;
    acc += textureSampleLevel(ds_source, ds_sampler, uv + dx + dy, 0.0) * 0.0625;
    acc += textureSampleLevel(ds_source, ds_sampler, uv + dx - dy, 0.0) * 0.0625;
    acc += textureSampleLevel(ds_source, ds_sampler, uv - dx + dy, 0.0) * 0.0625;
    acc += textureSampleLevel(ds_source, ds_sampler, uv - dx - dy, 0.0) * 0.0625;
    return vec4<f32>(acc.rgb, 1.0);
}

@fragment
fn fs_blit(in: FullscreenVarying) -> @location(0) vec4<f32> {
    let c = textureSampleLevel(backdrop_texture, glass_sampler, in.uv, 0.0);
    return vec4<f32>(c.rgb, 1.0);
}

struct GlassVertexInput {
    @location(0) pos: vec2<f32>,
    @location(1) rect: vec4<f32>,
    @location(2) shape: vec4<f32>,
    @location(3) blur: vec4<f32>,
    @location(4) lens: vec4<f32>,
    @location(5) lens2: vec4<f32>,
    @location(6) tint: vec4<f32>,
    @location(7) rim: vec4<f32>,
    @location(8) rim_color: vec4<f32>,
    @location(9) shadow: vec4<f32>,
    @location(10) shadow2: vec4<f32>,
    @location(11) surface: vec4<f32>,
};

struct GlassVarying {
    @builtin(position) clip: vec4<f32>,
    @location(0) @interpolate(flat) rect: vec4<f32>,
    @location(1) @interpolate(flat) shape: vec4<f32>,
    @location(2) @interpolate(flat) blur: vec4<f32>,
    @location(3) @interpolate(flat) lens: vec4<f32>,
    @location(4) @interpolate(flat) lens2: vec4<f32>,
    @location(5) @interpolate(flat) tint: vec4<f32>,
    @location(6) @interpolate(flat) rim: vec4<f32>,
    @location(7) @interpolate(flat) rim_color: vec4<f32>,
    @location(8) @interpolate(flat) shadow: vec4<f32>,
    @location(9) @interpolate(flat) shadow2: vec4<f32>,
    @location(10) @interpolate(flat) surface: vec4<f32>,
};

@vertex
fn vs_glass(v: GlassVertexInput) -> GlassVarying {
    let vp = glass_globals.viewport;
    var out: GlassVarying;
    let ndc = vec2<f32>(v.pos.x * vp.z * 2.0 - 1.0, 1.0 - v.pos.y * vp.w * 2.0);
    out.clip = vec4<f32>(ndc, 0.0, 1.0);
    out.rect = v.rect;
    out.shape = v.shape;
    out.blur = v.blur;
    out.lens = v.lens;
    out.lens2 = v.lens2;
    out.tint = v.tint;
    out.rim = v.rim;
    out.rim_color = v.rim_color;
    out.shadow = v.shadow;
    out.shadow2 = v.shadow2;
    out.surface = v.surface;
    return out;
}

fn luminance(c: vec3<f32>) -> f32 {
    return dot(c, vec3<f32>(0.2126, 0.7152, 0.0722));
}

// Standard rounded-box signed distance (negative inside).
fn sdf_rounded(p: vec2<f32>, b: vec2<f32>, r: f32) -> f32 {
    let rr = min(r, min(b.x, b.y));
    let q = abs(p) - b + vec2<f32>(rr);
    return min(max(q.x, q.y), 0.0) + length(max(q, vec2<f32>(0.0))) - rr;
}

// Approximate superellipse (n = 4 squircle) signed distance in pixels.
fn sdf_squircle(p: vec2<f32>, b: vec2<f32>) -> f32 {
    let q = abs(p) / max(b, vec2<f32>(1.0));
    let qx2 = q.x * q.x;
    let qy2 = q.y * q.y;
    let f = qx2 * qx2 + qy2 * qy2;
    return (pow(f, 0.25) - 1.0) * min(b.x, b.y);
}

fn glass_sdf(p: vec2<f32>, b: vec2<f32>, r: f32, squircle: f32) -> f32 {
    let d_round = sdf_rounded(p, b, r);
    if (squircle <= 0.001) {
        return d_round;
    }
    return mix(d_round, sdf_squircle(p, b), clamp(squircle, 0.0, 1.0));
}

// Outward normal of a rounded-box edge. Finite-difference SDF gradients are
// unreliable in the interior (the field is flat and its squircle
// approximation has creases); this analytic direction is smooth and
// NaN-free everywhere, which keeps bevel refraction and rim highlights clean.
fn glass_normal(p: vec2<f32>, b: vec2<f32>, r: f32) -> vec2<f32> {
    let rr = clamp(r, 0.0, min(b.x, b.y));
    let core = max(b - vec2<f32>(rr), vec2<f32>(0.0));
    let q = p - clamp(p, -core, core);
    let len = length(q);
    if (len > 0.05) {
        return q / len;
    }
    return vec2<f32>(0.0, -1.0);
}

fn sample_level(uv: vec2<f32>, level: i32) -> vec3<f32> {
    if (level <= 0) {
        return textureSampleLevel(backdrop_texture, glass_sampler, uv, 0.0).rgb;
    }
    if (level == 1) {
        return textureSampleLevel(blur_1_texture, glass_sampler, uv, 0.0).rgb;
    }
    if (level == 2) {
        return textureSampleLevel(blur_2_texture, glass_sampler, uv, 0.0).rgb;
    }
    if (level == 3) {
        return textureSampleLevel(blur_3_texture, glass_sampler, uv, 0.0).rgb;
    }
    return textureSampleLevel(blur_4_texture, glass_sampler, uv, 0.0).rgb;
}

// 5-tap Gaussian-like sample of two adjacent blur-pyramid levels (soft
// trilinear approximation), shifted by `shift_px` full-resolution pixels.
fn sample_soft(
    uv: vec2<f32>,
    radius_px: f32,
    max_level: i32,
    shift_px: vec2<f32>,
) -> vec3<f32> {
    let vp = glass_globals.viewport;
    let base_uv = uv + shift_px * vec2<f32>(vp.z, vp.w);
    if (radius_px <= 0.75) {
        return sample_level(base_uv, 0);
    }
    let lod = clamp(log2(max(radius_px, 2.0) * 0.5), 0.0, f32(max_level));
    let lo = i32(floor(lod));
    let hi = min(lo + 1, max_level);
    let mix_t = lod - f32(lo);
    let spread = (radius_px * 0.22) * vec2<f32>(vp.z, vp.w);
    let dx = vec2<f32>(spread.x, 0.0);
    let dy = vec2<f32>(0.0, spread.y);
    // 5-tap cross Gaussian (center 0.4, four axial 0.15), smoothly blended
    // between adjacent pyramid levels; the levels themselves are Gaussian
    // downsampled, so this stays clean without speckle.
    let c = sample_level(base_uv, lo) * 0.4;
    let a = c
        + sample_level(base_uv + dx, lo) * 0.15
        + sample_level(base_uv - dx, lo) * 0.15
        + sample_level(base_uv + dy, lo) * 0.15
        + sample_level(base_uv - dy, lo) * 0.15;
    if (hi == lo) {
        return a;
    }
    let ch = sample_level(base_uv, hi) * 0.4;
    let b = ch
        + sample_level(base_uv + dx, hi) * 0.15
        + sample_level(base_uv - dx, hi) * 0.15
        + sample_level(base_uv + dy, hi) * 0.15
        + sample_level(base_uv - dy, hi) * 0.15;
    return mix(a, b, mix_t);
}

fn apply_grade(c: vec3<f32>, blur: vec4<f32>) -> vec3<f32> {
    let l = luminance(c);
    var out = mix(vec3<f32>(l), c, blur.y);
    out = (out - vec3<f32>(0.5)) * blur.w + vec3<f32>(0.5) + vec3<f32>(blur.z);
    return max(out, vec3<f32>(0.0));
}

fn hash21(p: vec2<f32>) -> f32 {
    var p3 = fract(vec3<f32>(p.x, p.y, p.x) * 0.1031);
    p3 += dot(p3, vec3<f32>(p3.y, p3.z, p3.x) + vec3<f32>(33.33));
    return fract((p3.x + p3.y) * p3.z);
}

// Combined ambient + key shadow opacity at `p` (relative to the panel centre).
fn shadow_alpha(
    p: vec2<f32>,
    half: vec2<f32>,
    radius: f32,
    squircle: f32,
    shadow: vec4<f32>,
    shadow2: vec4<f32>,
) -> f32 {
    if (shadow2.z <= 0.5) {
        return 0.0;
    }
    let blur = max(shadow.z, 0.001);
    let spread = max(shadow.w, 0.0);
    let expanded = half + vec2<f32>(spread);
    let r_exp = min(radius + spread, min(expanded.x, expanded.y));
    let d_ambient = glass_sdf(
        p - vec2<f32>(0.0, shadow.y * 0.25),
        expanded,
        r_exp,
        squircle,
    );
    let d_key = glass_sdf(p - shadow.xy, expanded, r_exp, squircle);
    let a_ambient = 1.0 - smoothstep(-blur * 0.6, blur, d_ambient);
    let a_key = 1.0 - smoothstep(-blur * 0.6, blur * 0.85, d_key);
    return clamp(shadow2.x * a_ambient + shadow2.y * a_key, 0.0, 1.0);
}

@fragment
fn fs_glass(in: GlassVarying) -> @location(0) vec4<f32> {
    let vp = glass_globals.viewport;
    let pixel = in.clip.xy;
    let center = in.rect.xy;
    let half = in.rect.zw;
    let p = pixel - center;

    let flags = i32(in.shape.w + 0.5);
    let opaque = (flags & 1) != 0;
    let high_contrast = (flags & 2) != 0;
    let blur_on = (flags & 4) != 0;
    let lens_on = (flags & 8) != 0;
    let tint_on = (flags & 16) != 0;
    let rim_on = (flags & 32) != 0;
    let surface_on = (flags & 128) != 0;
    let quality = (flags >> 8) & 3;
    var max_level: i32 = 4;
    if (quality == 0) {
        max_level = 2;
    } else if (quality == 1) {
        max_level = 3;
    }

    let radius = in.shape.x;
    let squircle = in.shape.y;
    let opacity = in.shape.z;
    let high_f = select(0.0, 1.0, high_contrast);

    let d = glass_sdf(p, half, radius, squircle);
    let body_coverage = 1.0 - smoothstep(-0.75, 0.5, d);

    let n = glass_normal(p, half, radius);

    let inside_px = max(-d, 0.0);
    let uv = pixel * vec2<f32>(vp.z, vp.w);

    var body = vec3<f32>(0.0);
    var body_alpha = 0.0;
    let lx = clamp(p.x / max(half.x, 1.0), -1.0, 1.0);
    let ly = clamp(p.y / max(half.y, 1.0), -1.0, 1.0);

    if (opaque) {
        // Accessibility fallback: solid body, no backdrop sampling.
        body = max(in.tint.rgb, vec3<f32>(0.0)) * (1.0 - 0.15 * high_f);
        body_alpha = body_coverage;
    } else {
        let bevel = max(in.lens.x, 0.001);
        let edge_t = clamp(1.0 - inside_px / bevel, 0.0, 1.0);
        let falloff = max(in.lens2.x, 0.5);
        let lens_on_f = select(0.0, 1.0, lens_on);
        let ior_scale = max(in.lens.z - 1.0, 0.0);
        // Liquid lens: stronger curvature near the bevel bends the backdrop
        // inward like a real thick-glass edge, wider than the rim line.
        let bend_px = in.lens.x * 0.40 * in.lens.y * ior_scale
            * pow(edge_t, falloff) * lens_on_f;
        let shift = -n * bend_px;
        let disp_px = in.lens.w * lens_on_f
            * pow(edge_t, max(falloff * 0.5, 0.5));
        let blur_radius = select(0.0, in.blur.x, blur_on);

        let c_center = sample_soft(uv, blur_radius, max_level, shift);
        var bg = c_center;
        if (disp_px > 0.01) {
            let disp = n * disp_px;
            let cr = sample_soft(uv, blur_radius, max_level, shift + disp).r;
            let cb = sample_soft(uv, blur_radius, max_level, shift - disp).b;
            bg = vec3<f32>(cr, c_center.g, cb);
        }
        bg = apply_grade(bg, in.blur);

        if (tint_on) {
            let lum = luminance(bg);
            // Over bright backdrops the tint body becomes slightly stronger
            // so foreground text keeps contrast.
            let adapt = mix(1.0, 1.0 + (lum - 0.5) * 0.9, in.lens2.y);
            let tint_mix = clamp(in.lens2.z * in.tint.a * adapt * (1.0 + 0.25 * high_f), 0.0, 1.0);
            bg = mix(bg, in.tint.rgb, tint_mix);
        }
        // iOS 26-style interior light: a soft diagonal specular sweep and a
        // cool inner luminescence near the bevel keep the glass alive even
        // over dark backdrops.
        let sweep_pos = lx * 0.66 + ly * 0.76 + 0.16;
        let sweep = exp(-sweep_pos * sweep_pos * 7.0);
        let sweep_tint = mix(
            vec3<f32>(0.28, 0.56, 1.0),
            vec3<f32>(0.74, 0.50, 1.0),
            clamp(lx * 0.5 + 0.5, 0.0, 1.0),
        );
        bg += sweep_tint * sweep * (0.052 + 0.028 * high_f) * opacity;
        // Broad upper-left reflection field: a clear, luminous glass face
        // instead of a flat smoked slab.
        let upper_field = (1.0 - smoothstep(-0.95, 0.10, ly))
            * (0.55 + 0.45 * (1.0 - smoothstep(-0.85, 0.85, lx)));
        bg += vec3<f32>(0.55, 0.74, 1.0) * upper_field * 0.042 * opacity;
        // Lower caustic: light exiting through the bottom bevel.
        let lower_caustic = smoothstep(0.30, 0.99, ly)
            * exp(-inside_px / max(in.lens.x * 0.55, 5.0));
        bg += vec3<f32>(0.24, 0.50, 0.95) * lower_caustic * 0.050 * opacity;
        let inner_glow_band = exp(-inside_px / max(in.lens.x * 0.42, 3.0));
        bg += vec3<f32>(0.20, 0.38, 0.78) * inner_glow_band * 0.055 * opacity;
        if (high_contrast) {
            let grey = luminance(bg);
            bg = mix(bg, vec3<f32>(grey * 0.6), 0.22);
        }
        body = bg;
        body_alpha = body_coverage * opacity;
    }

    // Rim, top specular line and inner glow.
    var rim_premul = vec3<f32>(0.0);
    if (rim_on) {
        let rim_w = max(in.rim.x, 0.25);
        let band = 1.0 - smoothstep(0.0, rim_w, inside_px);
        let angle = in.rim.z;
        let ldir = vec2<f32>(cos(angle), sin(angle));
        let ndl = dot(n, ldir);
        let facing = clamp(ndl * 0.5 + 0.5, 0.0, 1.0);
        let spec = pow(max(ndl, 0.0), max(in.rim.w, 0.2));
        let hot = pow(max(ndl, 0.0), 14.0);
        let rim_profile = band * mix(0.16, 1.0, facing) * (0.34 + 0.66 * spec);
        let top = band * smoothstep(0.25, 0.9, -n.y) * in.lens2.w;
        let glow_w = max(in.lens.x * 0.5, 2.0);
        let glow = exp(-inside_px / glow_w) * in.rim_color.w * 0.42;
        let total = (rim_profile + top * 1.05 + glow + hot * 0.45) * in.rim.y;
        let irid = mix(
            vec3<f32>(0.52, 0.80, 1.0),
            vec3<f32>(0.90, 0.64, 1.0),
            clamp(n.x * 0.5 + 0.5, 0.0, 1.0),
        );
        let rim_rgb = mix(in.rim_color.rgb, irid, 0.52);
        // Note: WGSL pow(x, 2.0) is undefined for negative x; square by
        // multiplication so these highlights never produce NaNs.
        let arc_t = (ly + 0.62 + lx * 0.15) / 0.12;
        let arc = exp(-arc_t * arc_t)
            * (1.0 - smoothstep(0.28, 0.95, abs(lx)));
        // A second smaller glint on the upper-left corner, like a light
        // catching a curved liquid edge.
        let glint_x = (lx + 0.72) / 0.16;
        let glint_y = (ly + 0.72) / 0.16;
        let corner_glint = exp(-(glint_x * glint_x + glint_y * glint_y));
        rim_premul = rim_rgb * total * body_coverage
            + in.rim_color.rgb * (arc * 0.16 + corner_glint * 0.12) * in.rim.y * body_coverage;
    }

    let shadow_a = shadow_alpha(p, half, radius, squircle, in.shadow, in.shadow2);
    let body_premul = body * body_alpha;
    let out_alpha = body_alpha + shadow_a * (1.0 - body_alpha);
    // Shadow colour is black on the pure-black stage, so only its alpha
    // (dimming whatever backdrop is already on the surface) matters.
    var premul = body_premul + rim_premul;

    if (surface_on) {
        let cell = floor(pixel);
        let grain = (hash21(cell) - 0.5) * in.surface.x * body_alpha;
        let dither = (hash21(cell + vec2<f32>(37.0, 17.0)) - 0.5)
            * (in.surface.y / 255.0) * out_alpha;
        premul = max(premul + vec3<f32>(grain + dither), vec3<f32>(0.0));
    }

    return vec4<f32>(premul, clamp(out_alpha, 0.0, 1.0));
}
