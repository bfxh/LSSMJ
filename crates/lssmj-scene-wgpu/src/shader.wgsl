//! PBR scene pass (instanced boxes + static/GPU-skinned models), 3-cascade
//! directional-light shadow passes (CSM), and 2D HUD pass for
//! `lssmj-scene-wgpu`.
//!
//! Surfaces use a Cook-Torrance GGX model driven by one fixed world-space
//! directional light (`LIGHT_RADIANCE`) plus image-based lighting sampled from
//! procedural cubemaps (diffuse irradiance + prefiltered specular mip chain,
//! scaled by `globals.ibl_strength * material.ibl_scale`). Base colour is
//! sampled from an sRGB texture, normals from a linear tangent-space normal
//! map (`normal_strength`, flat 1x1 fallback when absent) perturbed through
//! the per-vertex TBN frame (boxes carry per-face tangents, models carry glTF
//! or generated tangents). Emissive is added on top.
//!
//! The fragment shader writes three render targets (MRT):
//!   location 0: full linear HDR colour (direct + indirect + emissive),
//!   location 1: the indirect (IBL/ambient) term alone, so the AO-apply pass
//!               can darken only the indirect light by SSAO,
//!   location 2: geometric world normal (xyz) for the SSAO pass.
//! Alpha is `material.alpha * base_color.a * texture.a`; opaque pipelines
//! ignore it (alpha = 1), transparent pipelines blend with straight alpha.
//!
//! Every box/model instance carries a unit local-to-world rotation quaternion
//! (`BoxInstance.rotation` at location 6, `ModelInstance.rotation` at
//! location 8). Both the main scene pass and the CSM shadow passes build the
//! camera-relative position as `rotate_by_quat(q, local) + center`: boxes scale
//! the unit cube by `half` (local-axis half extents) first, models rotate the
//! rest vertex and skinned models rotate the LBS-posed vertex. The main pass
//! rotates normals and tangents by the same `q`, so lighting and normal maps
//! follow the orientation; `tangent_sign` is unchanged.
//!
//! Shadow lookup uses `view_depth = dot(camera-relative position, camera
//! forward)` to choose cascade 0/1/2 against `globals.splits.xyz`. Near each
//! cascade's far split the last 15% of the cascade span blends the current
//! cascade with the next cascade's 3x3 PCF using `smoothstep`; the final
//! cascade fades to fully unshadowed across its band, and fragments at or
//! beyond `splits.z` (or frames with `shadow_enabled == 0`) are fully lit.
//!
//! Bindings are unique module-wide:
//!   group 0 binding 0: main `Globals` uniform (main pipelines)
//!   group 0 binding 1: `ShadowGlobals` uniform (shadow pipelines)
//!   group 1 binding 0..2: per-material uniform + base texture + sampler (main)
//!   group 1 binding 3: skin palette storage (skinned shadow pipelines)
//!   group 1 binding 4..5: normal texture (linear) + normal sampler (main)
//!   group 2 binding 0..2: three cascade depth textures (main fragment)
//!   group 2 binding 3..5: irradiance cube, prefiltered specular cube, env sampler
//!   group 3 binding 0: skin palette storage (skinned main pipelines)

struct Globals {
    // Camera-relative view-projection (includes TAA subpixel jitter when on).
    vp: mat4x4<f32>,
    light_vps: array<mat4x4<f32>, 3>,
    camera_world: vec3<f32>,
    // 1.0 when the CSM shadow passes ran this frame, 0.0 otherwise.
    shadow_enabled: f32,
    // Unit direction *towards* the light, world space.
    light_dir: vec3<f32>,
    pad0: f32,
    // xyz = cascade far view depths, w = shadow distance (== z).
    splits: vec4<f32>,
    // Camera forward axis in camera-relative/world-rotated space.
    camera_forward: vec3<f32>,
    pad1: f32,
    // IBL strength from EnvironmentSettings (0 disables IBL).
    ibl_strength: f32,
    pad2: f32,
    pad3: f32,
    pad4: f32,
};

struct ShadowGlobals {
    light_vp: mat4x4<f32>,
    camera_world: vec3<f32>,
    pad: f32,
};

struct Material {
    // rgb = linear base colour, a = base colour alpha.
    base_color: vec4<f32>,
    metallic: f32,
    roughness: f32,
    emissive_strength: f32,
    uv_scale: f32,
    emissive: vec3<f32>,
    normal_strength: f32,
    alpha: f32,
    ibl_scale: f32,
    pad0: f32,
    pad1: f32,
};

@group(0) @binding(0) var<uniform> globals: Globals;
@group(0) @binding(1) var<uniform> shadow_globals: ShadowGlobals;

@group(1) @binding(0) var<uniform> material: Material;
@group(1) @binding(1) var base_color_texture: texture_2d<f32>;
@group(1) @binding(2) var base_color_sampler: sampler;
// Skinned shadow pipelines bind the palette at group 1 (no material there).
@group(1) @binding(3) var<storage, read> shadow_skin_palette: array<mat4x4<f32>>;
@group(1) @binding(4) var normal_texture: texture_2d<f32>;
@group(1) @binding(5) var normal_sampler: sampler;

// Group 2 keeps the cascade depth maps out of the group-0 bind group used by
// the shadow passes themselves: depth textures cannot be sampled and written
// as attachments in the same usage scope. The procedural IBL cubemaps share
// this group (bindings 3..5) to stay within the 4-bind-group limit.
@group(2) @binding(0) var shadow_map_0: texture_depth_2d;
@group(2) @binding(1) var shadow_map_1: texture_depth_2d;
@group(2) @binding(2) var shadow_map_2: texture_depth_2d;
@group(2) @binding(3) var irradiance_cube: texture_cube<f32>;
@group(2) @binding(4) var specular_cube: texture_cube<f32>;
@group(2) @binding(5) var env_sampler: sampler;

// Main skinned pipelines bind the palette at group 3.
@group(3) @binding(0) var<storage, read> skin_palette: array<mat4x4<f32>>;

const PI: f32 = 3.14159265;
// Directional radiance, slightly warm to match the previous look.
const LIGHT_RADIANCE: vec3<f32> = vec3<f32>(3.0, 2.9, 2.7);
// Added on top of the rasteriser's slope-scaled depth bias.
const SHADOW_BIAS: f32 = 0.0012;
// CSM cross-cascade blend band as a fraction of each cascade's depth span.
const CSM_BLEND_FRACTION: f32 = 0.15;
// Highest LOD of the prefiltered specular cubemap (mip count - 1).
const ENV_SPECULAR_LAST_MIP: f32 = 4.0;

struct CubeVertex {
    @location(0) pos: vec3<f32>,
    @location(1) normal: vec3<f32>,
    @location(2) uv: vec2<f32>,
    @location(7) tangent: vec4<f32>,
};

struct BoxInstance {
    @location(3) center: vec3<f32>,
    // Half extents along the box's local axes (scaled before rotation).
    @location(4) half: vec3<f32>,
    @location(5) tint: vec4<f32>,
    // Unit local-to-world quaternion [x, y, z, w]; identity = (0, 0, 0, 1).
    @location(6) rotation: vec4<f32>,
};

struct ModelVertex {
    @location(0) pos: vec3<f32>,
    @location(1) normal: vec3<f32>,
    @location(2) uv: vec2<f32>,
    @location(3) joints: vec4<u32>,
    @location(4) weights: vec4<f32>,
    @location(7) tangent: vec4<f32>,
};

struct ModelInstance {
    @location(5) center: vec3<f32>,
    @location(6) tint: vec4<f32>,
    // Unit local-to-world quaternion [x, y, z, w]; identity = (0, 0, 0, 1).
    @location(8) rotation: vec4<f32>,
    // Uniform model scale (sanitised to > 0 by the batching pass).
    @location(9) scale: f32,
    // Multi-pose skinning: palette matrix base indices and normalized blend
    // weights for up to four simultaneous poses (slot 0 is the primary pose).
    @location(10) pose_bases: vec4<u32>,
    @location(11) pose_weights: vec4<f32>,
};

struct SceneVarying {
    @builtin(position) clip: vec4<f32>,
    @location(0) world: vec3<f32>,
    @location(1) normal: vec3<f32>,
    @location(2) uv: vec2<f32>,
    @location(3) color: vec3<f32>,
    // Camera-relative vector from the surface towards the camera.
    @location(4) to_camera: vec3<f32>,
    // View-space depth along the camera forward axis (cascade selection).
    @location(5) view_depth: f32,
    @location(6) tangent: vec3<f32>,
    @location(7) tangent_sign: f32,
};

// Normalises an instance rotation quaternion. Non-finite or (near-)zero
// length quaternions fall back to identity so a bad instance never produces
// NaNs or collapses geometry.
fn sanitized_rotation(q: vec4<f32>) -> vec4<f32> {
    let length_sq = dot(q, q);
    if (!(length_sq > 1.0e-8 && length_sq < 1.0e30)) {
        return vec4<f32>(0.0, 0.0, 0.0, 1.0);
    }
    return q / sqrt(length_sq);
}

// Rotates `v` by the unit quaternion `q` (xyz = vector axis, w = scalar):
// v + 2 * (w * cross(u, v) + cross(u, cross(u, v))), which equals
// v + 2 * cross(u, cross(u, v) + w * v) and matches q * v * q^-1.
fn rotate_by_quat(q: vec4<f32>, v: vec3<f32>) -> vec3<f32> {
    let u = q.xyz;
    let uv = cross(u, v);
    let uuv = cross(u, uv);
    return v + 2.0 * (uv * q.w + uuv);
}

@vertex
fn vs_box_scene(vertex: CubeVertex, instance: BoxInstance) -> SceneVarying {
    let q = sanitized_rotation(instance.rotation);
    // Non-uniform half extents scale the unit cube in its local frame first;
    // box face normals/tangents are axis-aligned local axes, so rotating them
    // by q keeps them perpendicular to the rotated faces.
    let local = vertex.pos * instance.half;
    let relative = rotate_by_quat(q, local) + instance.center;
    var out: SceneVarying;
    out.clip = globals.vp * vec4<f32>(relative, 1.0);
    out.world = globals.camera_world + relative;
    out.normal = rotate_by_quat(q, vertex.normal);
    out.uv = vertex.uv;
    out.color = instance.tint.rgb;
    out.to_camera = -relative;
    out.view_depth = dot(relative, globals.camera_forward);
    out.tangent = rotate_by_quat(q, vertex.tangent.xyz);
    out.tangent_sign = vertex.tangent.w;
    return out;
}

@vertex
fn vs_box_shadow(vertex: CubeVertex, instance: BoxInstance) -> @builtin(position) vec4<f32> {
    let q = sanitized_rotation(instance.rotation);
    let local = vertex.pos * instance.half;
    let relative = rotate_by_quat(q, local) + instance.center;
    let world = shadow_globals.camera_world + relative;
    return shadow_globals.light_vp * vec4<f32>(world, 1.0);
}

@vertex
fn vs_model_static_scene(vertex: ModelVertex, instance: ModelInstance) -> SceneVarying {
    let q = sanitized_rotation(instance.rotation);
    let relative = rotate_by_quat(q, vertex.pos * instance.scale) + instance.center;
    var out: SceneVarying;
    out.clip = globals.vp * vec4<f32>(relative, 1.0);
    out.world = globals.camera_world + relative;
    out.normal = rotate_by_quat(q, vertex.normal);
    out.uv = vertex.uv;
    out.color = instance.tint.rgb;
    out.to_camera = -relative;
    out.view_depth = dot(relative, globals.camera_forward);
    out.tangent = rotate_by_quat(q, vertex.tangent.xyz);
    out.tangent_sign = vertex.tangent.w;
    return out;
}

@vertex
fn vs_model_static_shadow(
    vertex: ModelVertex,
    instance: ModelInstance,
) -> @builtin(position) vec4<f32> {
    let q = sanitized_rotation(instance.rotation);
    let relative = rotate_by_quat(q, vertex.pos * instance.scale) + instance.center;
    let world = shadow_globals.camera_world + relative;
    return shadow_globals.light_vp * vec4<f32>(world, 1.0);
}

struct PosedVertex {
    pos: vec3<f32>,
    normal: vec3<f32>,
    tangent: vec3<f32>,
};

fn normalized_weights(weights: vec4<f32>) -> vec4<f32> {
    let sum = weights.x + weights.y + weights.z + weights.w;
    if (!(sum > 1.0e-8)) {
        return vec4<f32>(0.0);
    }
    return weights / sum;
}

fn identity_matrix() -> mat4x4<f32> {
    return mat4x4<f32>(
        vec4<f32>(1.0, 0.0, 0.0, 0.0),
        vec4<f32>(0.0, 1.0, 0.0, 0.0),
        vec4<f32>(0.0, 0.0, 1.0, 0.0),
        vec4<f32>(0.0, 0.0, 0.0, 1.0),
    );
}

fn main_palette_matrix(base: u32, index: u32) -> mat4x4<f32> {
    let count = arrayLength(&skin_palette);
    if (count == 0u) {
        return identity_matrix();
    }
    return skin_palette[min(base + index, count - 1u)];
}

fn shadow_palette_matrix(base: u32, index: u32) -> mat4x4<f32> {
    let count = arrayLength(&shadow_skin_palette);
    if (count == 0u) {
        return identity_matrix();
    }
    return shadow_skin_palette[min(base + index, count - 1u)];
}

fn blend_matrices(
    weights: vec4<f32>,
    m0: mat4x4<f32>,
    m1: mat4x4<f32>,
    m2: mat4x4<f32>,
    m3: mat4x4<f32>,
) -> mat4x4<f32> {
    return m0 * weights.x + m1 * weights.y + m2 * weights.z + m3 * weights.w;
}

fn safe_normalize(v: vec3<f32>, fallback: vec3<f32>) -> vec3<f32> {
    let length_sq = dot(v, v);
    return select(
        fallback,
        v / sqrt(max(length_sq, 1.0e-16)),
        length_sq > 1.0e-16 && length_sq < 1.0e30,
    );
}

// Evaluates the 4-weight LBS skin matrix of one basis pose (all four joints
// read from the palette slice starting at `base`).
fn posed_main_matrix(vertex: ModelVertex, weights: vec4<f32>, base: u32) -> mat4x4<f32> {
    return blend_matrices(
        weights,
        main_palette_matrix(base, vertex.joints.x),
        main_palette_matrix(base, vertex.joints.y),
        main_palette_matrix(base, vertex.joints.z),
        main_palette_matrix(base, vertex.joints.w),
    );
}

fn posed_shadow_matrix(vertex: ModelVertex, weights: vec4<f32>, base: u32) -> mat4x4<f32> {
    return blend_matrices(
        weights,
        shadow_palette_matrix(base, vertex.joints.x),
        shadow_palette_matrix(base, vertex.joints.y),
        shadow_palette_matrix(base, vertex.joints.z),
        shadow_palette_matrix(base, vertex.joints.w),
    );
}

// 4-weight LBS: position is the weighted sum of transformed rest positions,
// normal/tangent are the weighted sums of the upper 3x3 transformed rest
// vectors, renormalised (degenerate normal -> (0, 1, 0)). Zero weight sums
// keep the rest pose. Up to four basis poses (pose_bases / pose_weights) are
// evaluated and linearly blended per vertex with normalized weights; slot 0
// alone is evaluated when the other slots carry zero weight.
fn skin_main_vertices(vertex: ModelVertex, instance: ModelInstance) -> PosedVertex {
    var out: PosedVertex;
    let weights = normalized_weights(vertex.weights);
    if (weights.x + weights.y + weights.z + weights.w <= 0.0) {
        out.pos = vertex.pos;
        out.normal = vertex.normal;
        out.tangent = vertex.tangent.xyz;
        return out;
    }
    let w0 = max(instance.pose_weights.x, 0.0);
    let w1 = max(instance.pose_weights.y, 0.0);
    let w2 = max(instance.pose_weights.z, 0.0);
    let w3 = max(instance.pose_weights.w, 0.0);
    var blended = posed_main_matrix(vertex, weights, instance.pose_bases.x) * w0;
    var total = w0;
    if (w1 > 1.0e-6) {
        blended += posed_main_matrix(vertex, weights, instance.pose_bases.y) * w1;
        total += w1;
    }
    if (w2 > 1.0e-6) {
        blended += posed_main_matrix(vertex, weights, instance.pose_bases.z) * w2;
        total += w2;
    }
    if (w3 > 1.0e-6) {
        blended += posed_main_matrix(vertex, weights, instance.pose_bases.w) * w3;
        total += w3;
    }
    if (total > 1.0e-6) {
        blended = blended * (1.0 / total);
    } else {
        blended = posed_main_matrix(vertex, weights, instance.pose_bases.x);
    }
    out.pos = (blended * vec4<f32>(vertex.pos, 1.0)).xyz;
    out.normal = safe_normalize(
        (blended * vec4<f32>(vertex.normal, 0.0)).xyz,
        vec3<f32>(0.0, 1.0, 0.0),
    );
    out.tangent = safe_normalize(
        (blended * vec4<f32>(vertex.tangent.xyz, 0.0)).xyz,
        vec3<f32>(1.0, 0.0, 0.0),
    );
    return out;
}

fn skin_shadow_position(vertex: ModelVertex, instance: ModelInstance) -> vec3<f32> {
    let weights = normalized_weights(vertex.weights);
    if (weights.x + weights.y + weights.z + weights.w <= 0.0) {
        return vertex.pos;
    }
    let w0 = max(instance.pose_weights.x, 0.0);
    let w1 = max(instance.pose_weights.y, 0.0);
    let w2 = max(instance.pose_weights.z, 0.0);
    let w3 = max(instance.pose_weights.w, 0.0);
    var blended = posed_shadow_matrix(vertex, weights, instance.pose_bases.x) * w0;
    var total = w0;
    if (w1 > 1.0e-6) {
        blended += posed_shadow_matrix(vertex, weights, instance.pose_bases.y) * w1;
        total += w1;
    }
    if (w2 > 1.0e-6) {
        blended += posed_shadow_matrix(vertex, weights, instance.pose_bases.z) * w2;
        total += w2;
    }
    if (w3 > 1.0e-6) {
        blended += posed_shadow_matrix(vertex, weights, instance.pose_bases.w) * w3;
        total += w3;
    }
    if (total > 1.0e-6) {
        blended = blended * (1.0 / total);
    } else {
        blended = posed_shadow_matrix(vertex, weights, instance.pose_bases.x);
    }
    return (blended * vec4<f32>(vertex.pos, 1.0)).xyz;
}

@vertex
fn vs_model_skinned_scene(vertex: ModelVertex, instance: ModelInstance) -> SceneVarying {
    // LBS first in model space (rest pose fallback included), then the
    // per-instance rotation + translation.
    let posed = skin_main_vertices(vertex, instance);
    let q = sanitized_rotation(instance.rotation);
    let relative = rotate_by_quat(q, posed.pos * instance.scale) + instance.center;
    var out: SceneVarying;
    out.clip = globals.vp * vec4<f32>(relative, 1.0);
    out.world = globals.camera_world + relative;
    out.normal = rotate_by_quat(q, posed.normal);
    out.uv = vertex.uv;
    out.color = instance.tint.rgb;
    out.to_camera = -relative;
    out.view_depth = dot(relative, globals.camera_forward);
    out.tangent = rotate_by_quat(q, posed.tangent);
    out.tangent_sign = vertex.tangent.w;
    return out;
}

@vertex
fn vs_model_skinned_shadow(
    vertex: ModelVertex,
    instance: ModelInstance,
) -> @builtin(position) vec4<f32> {
    let posed = skin_shadow_position(vertex, instance);
    let q = sanitized_rotation(instance.rotation);
    let relative = rotate_by_quat(q, posed * instance.scale) + instance.center;
    let world = shadow_globals.camera_world + relative;
    return shadow_globals.light_vp * vec4<f32>(world, 1.0);
}

fn distribution_ggx(n_dot_h: f32, alpha: f32) -> f32 {
    let a2 = alpha * alpha;
    let d = n_dot_h * n_dot_h * (a2 - 1.0) + 1.0;
    return a2 / max(PI * d * d, 1.0e-6);
}

fn geometry_smith(n_dot_v: f32, n_dot_l: f32, roughness: f32) -> f32 {
    let k = (roughness + 1.0) * (roughness + 1.0) / 8.0;
    let gv = n_dot_v / max(n_dot_v * (1.0 - k) + k, 1.0e-6);
    let gl = n_dot_l / max(n_dot_l * (1.0 - k) + k, 1.0e-6);
    return gv * gl;
}

fn fresnel_schlick(cos_theta: f32, f0: vec3<f32>) -> vec3<f32> {
    return f0 + (vec3<f32>(1.0) - f0) * pow(1.0 - cos_theta, 5.0);
}

fn fresnel_schlick_roughness(cos_theta: f32, f0: vec3<f32>, roughness: f32) -> vec3<f32> {
    let ceiling = max(vec3<f32>(1.0 - roughness), f0);
    return f0 + (ceiling - f0) * pow(1.0 - cos_theta, 5.0);
}

// Analytic env-BRDF approximation (Karis mobile): returns the specular
// reflectance scale/bias for the prefiltered radiance lookup.
fn env_brdf_approx(f0: vec3<f32>, roughness: f32, n_dot_v: f32) -> vec3<f32> {
    let c0 = vec4<f32>(-1.0, -0.0275, -0.572, 0.022);
    let c1 = vec4<f32>(1.0, 0.0425, 1.04, -0.04);
    let r = roughness * c0 + c1;
    let a004 = min(r.x * r.x, exp2(-9.28 * n_dot_v)) * r.x + r.y;
    let ab = vec2<f32>(-1.04, 1.04) * a004 + r.zw;
    return f0 * ab.x + vec3<f32>(ab.y);
}

// 3x3 PCF over one cascade's depth map. Outside the light volume the fragment
// is fully lit.
fn sample_cascade(light_vp: mat4x4<f32>, map: texture_depth_2d, world: vec3<f32>) -> f32 {
    let clip = light_vp * vec4<f32>(world, 1.0);
    let inv_w = 1.0 / max(abs(clip.w), 1.0e-6);
    let ndc = clip.xyz * inv_w;
    if (ndc.x < -1.0 || ndc.x > 1.0 || ndc.y < -1.0 || ndc.y > 1.0 ||
        ndc.z < 0.0 || ndc.z > 1.0) {
        return 1.0;
    }
    let uv = vec2<f32>(ndc.x * 0.5 + 0.5, 0.5 - ndc.y * 0.5);
    let dims = vec2<f32>(textureDimensions(map));
    let center = vec2<i32>(uv * dims);
    let max_xy = vec2<i32>(dims) - vec2<i32>(1, 1);
    var lit: f32 = 0.0;
    for (var dy = -1; dy <= 1; dy = dy + 1) {
        for (var dx = -1; dx <= 1; dx = dx + 1) {
            let coord = clamp(center + vec2<i32>(dx, dy), vec2<i32>(0, 0), max_xy);
            let stored = textureLoad(map, coord, 0);
            lit = lit + select(0.0, 1.0, stored + SHADOW_BIAS >= ndc.z);
        }
    }
    return lit / 9.0;
}

// Cascade selection by view depth with cross-cascade blending. Near each
// split the last 15% of the cascade span blends the current cascade with the
// next one (3x3 PCF on both) using smoothstep; the final cascade fades to
// fully unshadowed across its band, so there is no hard seam. Only opaque 3D
// geometry samples shadows; the HUD pass does not touch the shadow maps.
fn shadow_factor(world: vec3<f32>, view_depth: f32) -> f32 {
    if (globals.shadow_enabled < 0.5) {
        return 1.0;
    }
    let s = globals.splits;
    if (view_depth >= s.z) {
        return 1.0;
    }
    var primary: i32 = 0;
    if (view_depth >= s.y) {
        primary = 2;
    } else if (view_depth >= s.x) {
        primary = 1;
    }
    var start: f32 = 0.0;
    var end: f32 = s.x;
    if (primary == 1) {
        start = s.x;
        end = s.y;
    } else if (primary == 2) {
        start = s.y;
        end = s.z;
    }
    var current: f32 = 1.0;
    if (primary == 0) {
        current = sample_cascade(globals.light_vps[0], shadow_map_0, world);
    } else if (primary == 1) {
        current = sample_cascade(globals.light_vps[1], shadow_map_1, world);
    } else {
        current = sample_cascade(globals.light_vps[2], shadow_map_2, world);
    }
    let band = CSM_BLEND_FRACTION * max(end - start, 0.0);
    let blend_start = end - band;
    if (band <= 0.0 || view_depth <= blend_start) {
        return current;
    }
    let weight = smoothstep(blend_start, end, view_depth);
    var following: f32 = 1.0;
    if (primary == 0) {
        following = sample_cascade(globals.light_vps[1], shadow_map_1, world);
    } else if (primary == 1) {
        following = sample_cascade(globals.light_vps[2], shadow_map_2, world);
    }
    // primary == 2 fades out to unshadowed (following == 1.0).
    return mix(current, following, weight);
}

// Perturbs the geometric normal by the tangent-space normal map (linear
// texture; flat fallback decodes to +Z) through the orthonormalised TBN frame.
fn perturb_normal(geometric: vec3<f32>, tangent_raw: vec3<f32>, tangent_sign: f32, uv: vec2<f32>) -> vec3<f32> {
    let n = normalize(geometric);
    let projected = tangent_raw - n * dot(n, tangent_raw);
    let projected_len = length(projected);
    var t: vec3<f32>;
    if (projected_len > 1.0e-5) {
        t = projected / projected_len;
    } else {
        let axis = select(vec3<f32>(1.0, 0.0, 0.0), vec3<f32>(0.0, 1.0, 0.0), abs(n.x) < 0.9);
        t = normalize(cross(axis, n));
    }
    let sign = select(1.0, -1.0, tangent_sign < -0.5);
    let b = cross(n, t) * sign;
    let sampled = textureSample(normal_texture, normal_sampler, uv * material.uv_scale).xyz * 2.0 - 1.0;
    let strength = material.normal_strength;
    let tangent_normal = vec3<f32>(sampled.x * strength, sampled.y * strength, sampled.z);
    let len_sq = dot(tangent_normal, tangent_normal);
    if (len_sq < 1.0e-8) {
        return n;
    }
    let mapped = tangent_normal / sqrt(len_sq);
    return normalize(t * mapped.x + b * mapped.y + n * mapped.z);
}

struct SceneOutput {
    @location(0) color: vec4<f32>,
    @location(1) indirect: vec4<f32>,
    @location(2) normal_depth: vec4<f32>,
};

@fragment
fn fs_scene(in: SceneVarying) -> SceneOutput {
    let geometric = normalize(in.normal);
    let n = perturb_normal(geometric, in.tangent, in.tangent_sign, in.uv);
    let l = normalize(globals.light_dir);
    let to_camera = in.to_camera;
    let v = to_camera / max(length(to_camera), 1.0e-4);
    let h = normalize(v + l);

    // Material UV scale is applied here instead of baking it into vertices:
    // cube UVs and model UVs are 0..1 / rest UVs, scaled identically.
    let tex = textureSample(base_color_texture, base_color_sampler, in.uv * material.uv_scale);
    // Instance tint: white for material-driven boxes and models, the legacy
    // palette colour for default-material boxes.
    let albedo = material.base_color.rgb * tex.rgb * in.color;

    let metallic = clamp(material.metallic, 0.0, 1.0);
    let roughness = clamp(material.roughness, 0.045, 1.0);
    let n_dot_l = max(dot(n, l), 0.0);
    let n_dot_v = max(dot(n, v), 1.0e-4);
    let n_dot_h = max(dot(n, h), 0.0);
    let v_dot_h = max(dot(v, h), 0.0);

    let f0 = mix(vec3<f32>(0.04), albedo, metallic);
    let fresnel = fresnel_schlick(v_dot_h, f0);
    let distribution = distribution_ggx(n_dot_h, roughness * roughness);
    let geometry = geometry_smith(n_dot_v, n_dot_l, roughness);
    let specular = (distribution * geometry * fresnel) / max(4.0 * n_dot_v * n_dot_l, 1.0e-4);
    let kd = (vec3<f32>(1.0) - fresnel) * (1.0 - metallic);

    let shadow = shadow_factor(in.world, in.view_depth);
    let direct = (kd * albedo / PI + specular) * LIGHT_RADIANCE * n_dot_l * shadow;

    // Image-based lighting: diffuse irradiance along the perturbed normal and
    // prefiltered specular radiance along the reflection vector at a mip
    // chosen by roughness, scaled by globals.ibl_strength * material.ibl_scale.
    let ibl_scale = globals.ibl_strength * material.ibl_scale;
    var ambient = vec3<f32>(0.0);
    if (ibl_scale > 0.0) {
        let irradiance = textureSampleLevel(irradiance_cube, env_sampler, n, 0.0).rgb;
        let reflection = reflect(-v, n);
        let prefiltered = textureSampleLevel(
            specular_cube,
            env_sampler,
            reflection,
            roughness * ENV_SPECULAR_LAST_MIP,
        ).rgb;
        let f_env = fresnel_schlick_roughness(n_dot_v, f0, roughness);
        let kd_env = (vec3<f32>(1.0) - f_env) * (1.0 - metallic);
        let diffuse_ibl = kd_env * albedo * irradiance;
        let specular_ibl = prefiltered * env_brdf_approx(f0, roughness, n_dot_v);
        ambient = (diffuse_ibl + specular_ibl) * ibl_scale;
    }

    let emissive = material.emissive * material.emissive_strength;
    let alpha = clamp(material.base_color.a * material.alpha * tex.a, 0.0, 1.0);
    // Linear HDR output: no tone curve in the scene pass, values above 1.0 are
    // kept for bloom and tone-mapped by the composite pass.
    var out: SceneOutput;
    out.color = vec4<f32>(direct + ambient + emissive, alpha);
    out.indirect = vec4<f32>(ambient, alpha);
    out.normal_depth = vec4<f32>(geometric, 1.0);
    return out;
}

struct UiVertex {
    @location(0) pos: vec2<f32>,
    @location(1) color: vec4<f32>,
};

struct UiVarying {
    @builtin(position) clip: vec4<f32>,
    @location(0) color: vec4<f32>,
};

@vertex
fn vs_ui(vertex: UiVertex) -> UiVarying {
    var out: UiVarying;
    out.clip = vec4<f32>(vertex.pos, 0.0, 1.0);
    out.color = vertex.color;
    return out;
}

@fragment
fn fs_ui(in: UiVarying) -> @location(0) vec4<f32> {
    return in.color;
}
