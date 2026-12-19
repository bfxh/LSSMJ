//! CPU-side camera/CSM math, instanced batch building, unit-cube mesh,
//! model vertex packing, material/uniform packing, HUD conversion, and hashing.
//!
//! Everything here is deterministic and GPU-free so the shading-relevant
//! inputs (instance buffers, batch grouping, cascade split/matrices, texel
//! snapping, material and post uniforms) can be unit-tested without an adapter.

use std::collections::HashMap;

use bytemuck::{Pod, Zeroable};
use lssmj_assets::{ModelId, ModelVertex};
use lssmj_ui::{GlyphVertex, UiAtlasPage, UiVertex};
use lssmj_view::{
    CameraState, HitEntry, InstanceView, SceneFrame, ShapeView, interpolate, interpolate_rotation,
};

use crate::environment::EnvironmentSettings;

/// Half extent used when an instance carries no shape.
pub(crate) const DEFAULT_HALF_M: f32 = 0.5;
/// Smallest half extent emitted, so degenerate shapes stay drawable.
pub(crate) const MIN_HALF_M: f32 = 5.0e-3;
/// Largest half extent emitted, keeping positions finite.
pub(crate) const MAX_HALF_M: f32 = 1.0e5;
const MIN_NEAR_M: f32 = 1.0e-4;
const MAX_FAR_M: f32 = 1.0e9;

/// Largest per-face UV scale honoured. Matches `lssmj_assets::MAX_UV_SCALE` so
/// material data needs no second clamp.
pub(crate) const MAX_UV_SCALE: f32 = 1024.0;
/// Upper bound for emissive strength mirrored from the asset contract.
const MAX_EMISSIVE_STRENGTH: f32 = 1024.0;
/// Upper bound for the normal-map strength mirrored from the asset contract.
const MAX_NORMAL_STRENGTH: f32 = 4.0;
/// Upper bound for the per-material IBL scale mirrored from the asset contract.
const MAX_IBL_SCALE: f32 = 4.0;

/// Number of cascades in the cascaded shadow map.
pub(crate) const CSM_CASCADE_COUNT: usize = 3;
/// Practical-split blend factor (log vs. uniform) for the cascade depths.
pub(crate) const CSM_LAMBDA: f32 = 0.65;
/// Upper bound on the shadowed view depth, metres: view distances beyond
/// `min(camera.far_m, 80 m)` receive no shadow (fully lit).
pub(crate) const MAX_SHADOW_DISTANCE_M: f32 = 80.0;
/// Shadow map resolution per cascade; fixed, independent of the swapchain.
pub(crate) const SHADOW_MAP_SIZE: u32 = 2048;
/// Extra view depth (metres) added before/after each frustum slice when
/// building its world AABB, so casters just outside the slice still shadow it.
const CASCADE_SLICE_PADDING_M: f32 = 2.0;
/// Minimum world-space padding (metres) added on every axis around a slice
/// AABB to include off-frustum (lateral) shadow casters.
const CASCADE_MIN_WORLD_PADDING_M: f32 = 2.0;
/// Fraction of the slice's largest horizontal extent added as world padding.
const CASCADE_WORLD_PADDING_FRACTION: f32 = 0.1;
/// Light-space depth padding as a fraction of the slice's light-space depth.
const CASCADE_DEPTH_PADDING_FRACTION: f32 = 0.1;
/// Number of texels of slack added per side before snapping, so snapping the
/// light-space centre to the texel grid can never push a corner outside.
const CASCADE_TEXEL_SLACK: f32 = 2.0;
/// World-space unit vector pointing *towards* the directional light. Kept
/// close to the previous renderer's fixed light so the look stays familiar
/// (bright from above, slightly right and behind the default view).
pub(crate) const LIGHT_DIR_TOWARD: [f32; 3] = [0.439_678, 0.830_5, -0.341_972];
/// Clamp for the camera world position in metres, keeping light-space maths
/// finite for far-from-origin worlds.
pub(crate) const MAX_CAMERA_WORLD_M: f32 = 1.0e5;

/// Downsample divisor of the bloom chain: bloom targets are 1/4 of the surface.
pub(crate) const BLOOM_DOWNSAMPLE: u32 = 4;
/// Preferred HDR colour format of the offscreen scene target and bloom chain.
pub(crate) const HDR_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba16Float;
/// LDR fallback used when the adapter cannot render and filter [`HDR_FORMAT`];
/// highlights then clamp at `1.0` instead of carrying HDR values.
pub(crate) const HDR_FALLBACK_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8Unorm;

const POST_EXPOSURE_MIN: f32 = 0.05;
const POST_EXPOSURE_MAX: f32 = 8.0;
const POST_BLOOM_MIN: f32 = 0.0;
const POST_BLOOM_MAX: f32 = 2.0;
const POST_VIGNETTE_MIN: f32 = 0.0;
const POST_VIGNETTE_MAX: f32 = 1.0;
const POST_GRAIN_MIN: f32 = 0.0;
const POST_GRAIN_MAX: f32 = 0.2;

const POST_SSAO_MIN: f32 = 0.0;
const POST_SSAO_MAX: f32 = 2.0;
const POST_DOF_MIN: f32 = 0.0;
const POST_DOF_MAX: f32 = 1.0;
const POST_FOCUS_MIN: f32 = 0.1;
const POST_FOCUS_MAX: f32 = 1000.0;
const POST_APERTURE_MIN: f32 = 0.0;
const POST_APERTURE_MAX: f32 = 16.0;

/// Screen-space ambient occlusion radius in metres (world units of the scene).
pub(crate) const SSAO_RADIUS_M: f32 = 0.8;
/// Depth bias (metres) protecting flat surfaces from self-occlusion.
pub(crate) const SSAO_BIAS: f32 = 0.02;
/// Width of the CSM cascade blend band as a fraction of each cascade's depth
/// span (the last cascade fades out to fully unshadowed across its band).
/// Mirrors `CSM_BLEND_FRACTION` in `shader.wgsl`.
#[cfg(test)]
pub(crate) const CSM_BLEND_FRACTION: f32 = 0.15;
/// Current-frame weight of the temporal anti-aliasing history blend
/// (`0.1` current + `0.9` history).
pub(crate) const TAA_CURRENT_WEIGHT: f32 = 0.1;
/// Maximum depth-of-field blur radius as a fraction of the smaller viewport
/// dimension (clamped to 1..=24 pixels).
pub(crate) const DOF_MAX_RADIUS_FRACTION: f32 = 0.04;
/// Upper bound of the DOF blur radius in pixels.
pub(crate) const DOF_MAX_RADIUS_PX: f32 = 24.0;

/// Post-processing parameters applied by the HDR post chain.
///
/// Every field must be finite and inside its documented closed range;
/// [`PostFxSettings::validate`] rejects anything else and
/// [`PostFxSettings::clamp`] maps it back into range.
/// [`SceneWgpuBackend::set_post_fx`](crate::SceneWgpuBackend::set_post_fx)
/// stores the clamped form, so the backend never uploads an out-of-range value.
///
/// Pipeline order: HDR scene (MRT colour + indirect + normal) -> SSAO
/// (`ssao_strength`, multiplied into the indirect/IBL term only) -> TAA
/// (`taa_enabled`, Halton(2,3) subpixel jitter + history reprojection) ->
/// bloom (`bloom_strength`) -> DOF (`dof_strength` / `focus_distance_m` /
/// `aperture`) -> composite (exposure, vignette, grain, ACES) -> HUD.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PostFxSettings {
    /// Exposure multiplier applied to the linear HDR colour before the tone
    /// curve, `0.05..=8.0` (default `1.0`).
    pub exposure: f32,
    /// Bloom contribution added on top of the HDR colour, `0.0..=2.0` (default
    /// `0.25`). `0.0` skips the bloom passes; the composite still runs.
    pub bloom_strength: f32,
    /// Screen-edge vignette darkening, `0.0..=1.0` (default `0.25`); `0.0`
    /// leaves the image untouched.
    pub vignette: f32,
    /// Deterministic additive grain amplitude applied before the tone curve,
    /// `0.0..=0.2` (default `0.02`); `0.0` leaves the image untouched.
    pub grain: f32,
    /// Screen-space ambient occlusion strength, `0.0..=2.0` (default `0.8`).
    /// Scales how strongly the half-resolution SSAO term darkens the indirect
    /// (IBL/ambient) lighting; `0.0` disables the darkening, direct light and
    /// emissive are never occluded.
    pub ssao_strength: f32,
    /// Depth-of-field strength, `0.0..=1.0` (default `0.0`, off). When `0.0`
    /// the DOF pass copies the resolved HDR image unchanged.
    pub dof_strength: f32,
    /// Focus distance in metres from the camera, `0.1..=1000.0` (default
    /// `5.0`). Pixels whose linear view depth equals this distance stay sharp.
    pub focus_distance_m: f32,
    /// Lens aperture factor scaling the circle of confusion, `0.0..=16.0`
    /// (default `1.0`); larger values blur out-of-focus regions more.
    pub aperture: f32,
    /// Enables temporal anti-aliasing (default `false`): Halton(2,3) subpixel
    /// projection jitter for the 3D scene pass (HUD/UI is never jittered) and
    /// history reprojection/resolve before bloom/DOF/composite.
    pub taa_enabled: bool,
}

impl Default for PostFxSettings {
    fn default() -> Self {
        Self {
            exposure: 1.0,
            bloom_strength: 0.25,
            vignette: 0.25,
            grain: 0.02,
            ssao_strength: 0.8,
            dof_strength: 0.0,
            focus_distance_m: 5.0,
            aperture: 1.0,
            taa_enabled: false,
        }
    }
}

impl PostFxSettings {
    /// Checks that every field is finite and inside its documented range.
    ///
    /// Returns a message naming the first offending field, e.g.
    /// `post_fx.exposure is not finite: NaN` or
    /// `post_fx.exposure=9 is outside 0.05..=8`.
    pub fn validate(&self) -> Result<(), String> {
        let checks = [
            (
                "exposure",
                self.exposure,
                POST_EXPOSURE_MIN,
                POST_EXPOSURE_MAX,
            ),
            (
                "bloom_strength",
                self.bloom_strength,
                POST_BLOOM_MIN,
                POST_BLOOM_MAX,
            ),
            (
                "vignette",
                self.vignette,
                POST_VIGNETTE_MIN,
                POST_VIGNETTE_MAX,
            ),
            ("grain", self.grain, POST_GRAIN_MIN, POST_GRAIN_MAX),
            (
                "ssao_strength",
                self.ssao_strength,
                POST_SSAO_MIN,
                POST_SSAO_MAX,
            ),
            (
                "dof_strength",
                self.dof_strength,
                POST_DOF_MIN,
                POST_DOF_MAX,
            ),
            (
                "focus_distance_m",
                self.focus_distance_m,
                POST_FOCUS_MIN,
                POST_FOCUS_MAX,
            ),
            (
                "aperture",
                self.aperture,
                POST_APERTURE_MIN,
                POST_APERTURE_MAX,
            ),
        ];
        for (field, value, min, max) in checks {
            if !value.is_finite() {
                return Err(format!("post_fx.{field} is not finite: {value}"));
            }
            if value < min || value > max {
                return Err(format!("post_fx.{field}={value} is outside {min}..={max}"));
            }
        }
        Ok(())
    }

    /// Returns a copy with every field clamped into its documented range.
    ///
    /// Finite out-of-range values clamp to the nearest bound; non-finite values
    /// (NaN, ±infinity) fall back to that field's default. The result always
    /// passes [`PostFxSettings::validate`].
    pub fn clamp(&self) -> Self {
        let defaults = Self::default();
        let clamp_field = |value: f32, min: f32, max: f32, fallback: f32| {
            if value.is_finite() {
                value.clamp(min, max)
            } else {
                fallback
            }
        };
        Self {
            exposure: clamp_field(
                self.exposure,
                POST_EXPOSURE_MIN,
                POST_EXPOSURE_MAX,
                defaults.exposure,
            ),
            bloom_strength: clamp_field(
                self.bloom_strength,
                POST_BLOOM_MIN,
                POST_BLOOM_MAX,
                defaults.bloom_strength,
            ),
            vignette: clamp_field(
                self.vignette,
                POST_VIGNETTE_MIN,
                POST_VIGNETTE_MAX,
                defaults.vignette,
            ),
            grain: clamp_field(self.grain, POST_GRAIN_MIN, POST_GRAIN_MAX, defaults.grain),
            ssao_strength: clamp_field(
                self.ssao_strength,
                POST_SSAO_MIN,
                POST_SSAO_MAX,
                defaults.ssao_strength,
            ),
            dof_strength: clamp_field(
                self.dof_strength,
                POST_DOF_MIN,
                POST_DOF_MAX,
                defaults.dof_strength,
            ),
            focus_distance_m: clamp_field(
                self.focus_distance_m,
                POST_FOCUS_MIN,
                POST_FOCUS_MAX,
                defaults.focus_distance_m,
            ),
            aperture: clamp_field(
                self.aperture,
                POST_APERTURE_MIN,
                POST_APERTURE_MAX,
                defaults.aperture,
            ),
            taa_enabled: self.taa_enabled,
        }
    }
}

/// 3-cascade shadow-map view-depth splits (metres along the camera forward
/// axis, i.e. view-space `z` of a camera-relative point).
///
/// `splits[0] < splits[1] < splits[2] == shadow_distance`; fragments with a
/// view depth `>= splits[2]` receive no shadow. Cascade `i` covers
/// `[splits[i - 1], splits[i]]` (with `splits[-1] = near`).
///
/// The split depths use the practical split scheme with `lambda = 0.65` over
/// `[near, shadow_distance]`:
///
/// ```text
/// shadow_distance = min(far, 80 m)
/// p_i    = i / 3                       (i = 1, 2, 3)
/// log_i  = near * (shadow_distance / near)^p_i
/// uni_i  = near + (shadow_distance - near) * p_i
/// s_i    = lambda * log_i + (1 - lambda) * uni_i
/// splits = [s_1, s_2, shadow_distance]
/// ```
///
/// Degenerate inputs are sanitised: `near` is clamped to `1e-4..=1e6`, `far`
/// to at least `near + 1e-3` (capped at `1e9`). When `near` is already at or
/// beyond the 80 m cap (or `far` collapses onto `near`), `shadow_distance` is
/// extended just past `near` so three representable, strictly increasing
/// splits still exist. In every case the result is finite,
/// `splits[0] >= near`, `splits[0] < splits[1] < splits[2]`, and
/// `splits[2] >= shadow_distance` (equal to `shadow_distance`).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct CsmSplits {
    /// Far view-depth bound of cascades 0, 1 and 2, strictly increasing.
    pub splits: [f32; 3],
    /// Effective shadow distance in metres (`== splits[2]`).
    pub shadow_distance: f32,
}

impl CsmSplits {
    /// Computes the splits for `camera.near_m` / `camera.far_m` with the
    /// practical-split formula documented on [`CsmSplits`].
    pub fn for_camera(camera: &CameraState) -> Self {
        Self::new(camera.near_m, camera.far_m)
    }

    /// Same as [`CsmSplits::for_camera`], taking `near` / `far` in metres.
    pub fn new(near_m: f32, far_m: f32) -> Self {
        let (near, far) = sanitized_near_far(near_m, far_m);
        let mut distance = far.min(MAX_SHADOW_DISTANCE_M);
        if distance <= near {
            // near is at/beyond the 80 m cap or far collapsed onto near: keep
            // enough representable room above near for three strict splits.
            let span = ((f64::from(near) * 1.0e-5).max(1.0e-3)) as f32;
            let extended = near + span;
            distance = if extended > near {
                extended
            } else {
                near.next_up()
            };
        }

        let n = f64::from(near);
        let d = f64::from(distance);
        let lambda = f64::from(CSM_LAMBDA);
        let gap = (d - n) / 64.0;
        let mut splits = [0.0f32; 3];
        let mut previous = near;
        for (index, slot) in splits.iter_mut().take(2).enumerate() {
            let progress = (index + 1) as f64 / 3.0;
            let log_split = n * (d / n).powf(progress);
            let uniform_split = n + (d - n) * progress;
            let raw = (lambda * log_split + (1.0 - lambda) * uniform_split) as f32;
            let minimum = ((f64::from(previous) + gap) as f32).max(previous.next_up());
            let chosen = if raw.is_finite() && raw >= minimum {
                raw
            } else {
                minimum
            };
            *slot = chosen;
            previous = chosen;
        }
        let last = distance.max(previous.next_up());
        splits[2] = last;
        Self {
            splits,
            shadow_distance: last,
        }
    }
}

/// Cascade blend selection at `view_depth`, mirroring the scene shader's
/// `shadow_factor`: `primary` is the cascade that owns the depth, `next` the
/// cascade blended in near its far split (`None` for the last cascade, which
/// fades to fully unshadowed), and `blend` the smoothstep weight of `next`
/// (`0.0` deep inside `primary`'s range, `1.0` at the split).
#[cfg(test)]
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct CsmBlendSample {
    pub primary: usize,
    pub next: Option<usize>,
    pub blend: f32,
}

#[cfg(test)]
fn smoothstep(edge0: f32, edge1: f32, value: f32) -> f32 {
    if edge1 <= edge0 {
        return if value >= edge1 { 1.0 } else { 0.0 };
    }
    let t = ((value - edge0) / (edge1 - edge0)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

/// CPU mirror of the shader's cross-cascade blend weights.
///
/// Cascade `i` covers `[0, splits[i])` for `i == 0` and `[splits[i-1],
/// splits[i])` otherwise. Within the last [`CSM_BLEND_FRACTION`] of its span
/// the cascade blends with `i + 1` (or with "no shadow", weight `1.0`, for the
/// final cascade) using `smoothstep(split - band, split, view_depth)`. Depths
/// at or beyond `splits[2]` return `primary = 2, next = None, blend = 1.0`
/// (fully unshadowed).
#[cfg(test)]
pub(crate) fn csm_cascade_blend(view_depth: f32, splits: &CsmSplits) -> CsmBlendSample {
    let depth = if view_depth.is_finite() {
        view_depth.max(0.0)
    } else {
        0.0
    };
    for primary in 0..CSM_CASCADE_COUNT {
        let end = splits.splits[primary];
        if depth < end || primary + 1 == CSM_CASCADE_COUNT {
            let start = if primary == 0 {
                0.0
            } else {
                splits.splits[primary - 1]
            };
            let span = (end - start).max(0.0);
            let band = CSM_BLEND_FRACTION * span;
            let blend = if band > 0.0 && depth > end - band {
                smoothstep(end - band, end, depth)
            } else {
                0.0
            };
            let next = if primary + 1 < CSM_CASCADE_COUNT {
                Some(primary + 1)
            } else {
                None
            };
            return CsmBlendSample {
                primary,
                next,
                blend: if depth >= end && next.is_none() {
                    1.0
                } else {
                    blend
                },
            };
        }
    }
    CsmBlendSample {
        primary: CSM_CASCADE_COUNT - 1,
        next: None,
        blend: 1.0,
    }
}

/// Sanitised `(near, far)` pair for a camera, matching the clamps used by the
/// projection, CSM splits and the TAA/DOF depth linearisation.
pub(crate) fn camera_near_far(camera: &CameraState) -> (f32, f32) {
    sanitized_near_far(camera.near_m, camera.far_m)
}

/// Sanitises a camera near/far pair the same way for CSM splits and cascade
/// slices: finite, `near` in `1e-4..=1e6`, `far >= near + 1e-3` (up to `1e9`).
fn sanitized_near_far(near_m: f32, far_m: f32) -> (f32, f32) {
    let near = if near_m.is_nan() {
        0.1
    } else {
        near_m.clamp(MIN_NEAR_M, 1.0e6)
    };
    let minimum_far = near + 1.0e-3;
    let far = if far_m.is_nan() {
        minimum_far
    } else {
        far_m.clamp(minimum_far, MAX_FAR_M)
    };
    (near, far)
}

/// Packs the composite-pass uniform (`PostParams` in `post.wgsl`, 8 floats =
/// 32 bytes): the clamped settings as `[exposure, bloom_strength, vignette,
/// grain]` followed by `[width, height, 0, 0]` of the surface target.
pub(crate) fn post_uniform_data(settings: &PostFxSettings, width: u32, height: u32) -> [f32; 8] {
    let effective = settings.clamp();
    [
        effective.exposure,
        effective.bloom_strength,
        effective.vignette,
        effective.grain,
        width.max(1) as f32,
        height.max(1) as f32,
        0.0,
        0.0,
    ]
}

/// Packs the SSAO pass uniform (`SsaoParams` in `post.wgsl`, 40 floats = 160
/// bytes): `proj` (column-major, jittered camera-relative view-projection),
/// `inv_proj` (its inverse), `params = [radius_m, bias, strength, 0]` and
/// `viewport = [width, height, half_width, half_height]`.
pub(crate) fn ssao_uniform_data(
    vp: &Mat4,
    inv_vp: &Mat4,
    width: u32,
    height: u32,
    radius_m: f32,
    bias: f32,
    strength: f32,
) -> [f32; 40] {
    let mut data = [0.0f32; 40];
    data[0..16].copy_from_slice(&vp.into_columns());
    data[16..32].copy_from_slice(&inv_vp.into_columns());
    data[32] = if radius_m.is_finite() {
        radius_m.max(0.01)
    } else {
        SSAO_RADIUS_M
    };
    data[33] = if bias.is_finite() {
        bias.max(0.0)
    } else {
        SSAO_BIAS
    };
    data[34] = if strength.is_finite() {
        strength.clamp(POST_SSAO_MIN, POST_SSAO_MAX)
    } else {
        PostFxSettings::default().ssao_strength
    };
    let width = width.max(1);
    let height = height.max(1);
    data[36] = width as f32;
    data[37] = height as f32;
    data[38] = (width / 2).max(1) as f32;
    data[39] = (height / 2).max(1) as f32;
    data
}

/// Packs the TAA resolve uniform (`TaaParams` in `post.wgsl`, 48 floats = 192
/// bytes): `inv_vp` (jittered current view-projection inverse), `prev_vp`
/// (previous frame's unjittered view-projection), `camera_world`,
/// `prev_camera_world`, `params = [history_valid, current_weight, near, far]`
/// and `prev_near_far = [prev_near, prev_far, 0, 0]`.
#[allow(clippy::too_many_arguments)]
pub(crate) fn taa_uniform_data(
    inv_vp: &Mat4,
    prev_vp: &Mat4,
    camera_world: [f32; 3],
    prev_camera_world: [f32; 3],
    history_valid: bool,
    current_weight: f32,
    near_m: f32,
    far_m: f32,
    prev_near_m: f32,
    prev_far_m: f32,
) -> [f32; 48] {
    let mut data = [0.0f32; 48];
    data[0..16].copy_from_slice(&inv_vp.into_columns());
    data[16..32].copy_from_slice(&prev_vp.into_columns());
    data[32..35].copy_from_slice(&camera_world);
    data[36..39].copy_from_slice(&prev_camera_world);
    data[40] = if history_valid { 1.0 } else { 0.0 };
    data[41] = if current_weight.is_finite() {
        current_weight.clamp(0.01, 1.0)
    } else {
        TAA_CURRENT_WEIGHT
    };
    data[42] = near_m;
    data[43] = far_m;
    data[44] = prev_near_m;
    data[45] = prev_far_m;
    data
}

/// Packs the depth-of-field pass uniform (`DofParams` in `post.wgsl`, 8 floats
/// = 32 bytes): `[dof_strength, focus_distance_m, aperture, near_m]` and
/// `[far_m, max_radius_px, 0, 0]`. `max_radius_px` scales with the smaller
/// viewport dimension (`4%`, clamped to `1..=24` pixels).
pub(crate) fn dof_uniform_data(
    settings: &PostFxSettings,
    width: u32,
    height: u32,
    near_m: f32,
    far_m: f32,
) -> [f32; 8] {
    let effective = settings.clamp();
    let min_dim = width.max(1).min(height.max(1)) as f32;
    let max_radius = (min_dim * DOF_MAX_RADIUS_FRACTION).clamp(1.0, DOF_MAX_RADIUS_PX);
    [
        effective.dof_strength,
        effective.focus_distance_m,
        effective.aperture,
        near_m,
        far_m,
        max_radius,
        0.0,
        0.0,
    ]
}

/// Packs one separable-blur uniform (`BlurParams` in `post.wgsl`, 4 floats =
/// 16 bytes): the UV step per blur tap along the horizontal or vertical axis of
/// a bloom target of `bloom_size`. Zero dimensions count as one pixel.
pub(crate) fn blur_step_data(bloom_size: (u32, u32), horizontal: bool) -> [f32; 4] {
    let width = bloom_size.0.max(1) as f32;
    let height = bloom_size.1.max(1) as f32;
    if horizontal {
        [1.0 / width, 0.0, 0.0, 0.0]
    } else {
        [0.0, 1.0 / height, 0.0, 0.0]
    }
}

/// Bloom target size for a surface of `width` x `height`: each axis divided by
/// [`BLOOM_DOWNSAMPLE`], rounded down and floored at one pixel.
pub(crate) fn bloom_size(width: u32, height: u32) -> (u32, u32) {
    (
        (width / BLOOM_DOWNSAMPLE).max(1),
        (height / BLOOM_DOWNSAMPLE).max(1),
    )
}

/// Sanitises an animation time in seconds: negative, zero and non-finite values
/// become `0.0`; positive finite values pass through. Wrapping by the clip
/// length is left to `ModelAsset::evaluate`.
pub(crate) fn sanitize_animation_time(seconds: f32) -> f32 {
    if seconds.is_finite() && seconds > 0.0 {
        seconds
    } else {
        0.0
    }
}

/// Immutable unit-cube vertex: corner sign in `-1..=1` (scaled by the
/// instance's half extents in the shader), face normal, per-face UV in
/// `0..=1` (multiplied by the material's `uv_scale` in the shader), and the
/// face tangent `[x, y, z, w]` (`w = +1`, `bitangent = cross(normal, tangent)`
/// along the face's +V axis for normal mapping).
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Pod, Zeroable)]
pub(crate) struct CubeVertex {
    pub pos: [f32; 3],
    pub normal: [f32; 3],
    pub uv: [f32; 2],
    pub tangent: [f32; 4],
}

/// Identity rotation quaternion `[x, y, z, w]` (no rotation).
pub(crate) const IDENTITY_ROTATION: [f32; 4] = [0.0, 0.0, 0.0, 1.0];
/// Squared-length floor below which an interpolated rotation is treated as
/// degenerate and replaced by [`IDENTITY_ROTATION`].
const MIN_ROTATION_NORM_SQ: f32 = 1.0e-12;

/// Per-instance data for the unit-cube (box / capsule approximation) path:
/// camera-relative centre metres, half extents metres along the box's local
/// axes, linear RGBA tint (RGB used: white when the asset has a material, the
/// legacy palette colour for default-material instances) and the unit
/// local-to-world rotation quaternion `[x, y, z, w]` (`[0, 0, 0, 1]` when the
/// instance carries no rotation). The shader scales the unit cube by `half`,
/// rotates by `rotation` and then adds `center`.
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Pod, Zeroable)]
pub(crate) struct BoxInstance {
    pub center: [f32; 3],
    pub half: [f32; 3],
    pub tint: [f32; 4],
    pub rotation: [f32; 4],
}

/// Per-instance data for a bound model: camera-relative centre metres (model
/// rest vertices are already world-sized, so the instance adds only a rotation
/// and a translation), RGBA tint (white for models) and the unit local-to-world
/// rotation quaternion `[x, y, z, w]` (`[0, 0, 0, 1]` when the instance carries
/// no rotation). The shader rotates the rest (or skinned) vertex by `rotation`
/// and then adds `center`.
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Pod, Zeroable)]
pub(crate) struct ModelInstance {
    pub center: [f32; 3],
    pub tint: [f32; 4],
    pub rotation: [f32; 4],
    /// Uniform model scale decoded from the engine's low `flags` hint bits
    /// (`1.0` when absent). Applied to rest/posed vertices before rotation.
    pub scale: f32,
    /// Skeletal clip clocks for up to four blended poses (slot 0 is primary).
    pub pose_times: [f32; 4],
    /// Normalized blend weights of the four poses (inactive slots are `0`).
    pub pose_weights: [f32; 4],
}

/// Maximum number of simultaneous skeletal poses blended per instance; mirrors
/// the renderer's four-slot GPU pose layout.
pub(crate) const MAX_POSE_POSES: usize = 4;

/// Decodes the optional uniform model-scale hint from `InstanceView::flags`
/// bits 1..=7 (mirrors `trit_view_adapter::shape_hint::model_scale`; code 0 is
/// identity, otherwise `log2(scale)` spans `-4..=4` in 126 steps).
pub(crate) fn model_scale_from_flags(flags: u32) -> f32 {
    let code = (flags >> 1) & 0x7f;
    if code == 0 {
        return 1.0;
    }
    let log2 = -4.0 + (code - 1) as f32 * 8.0 / 126.0;
    2.0_f32.powf(log2)
}

/// Upload-ready rest vertex of a model mesh: position, normal, UV, 4 joint
/// slots (`u16`), 4 weights, and the tangent `[x, y, z, w]` (from
/// [`lssmj_assets::ModelAsset::tangents`]). Static models carry zero
/// joints/weights.
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Pod, Zeroable)]
pub(crate) struct ModelVertexGpu {
    pub pos: [f32; 3],
    pub normal: [f32; 3],
    pub uv: [f32; 2],
    pub joints: [u16; 4],
    pub weights: [f32; 4],
    pub tangent: [f32; 4],
}

impl ModelVertexGpu {
    /// Packs a rest vertex plus its tangent for GPU upload, sanitising
    /// non-finite values: non-finite positions/UVs become `0`, a non-finite
    /// normal becomes `(0, 1, 0)`, non-finite weights become all-zero (shader
    /// falls back to the rest pose for zero weight sums), a non-finite or
    /// zero-length tangent becomes `(1, 0, 0, +1)`.
    pub(crate) fn from_rest(vertex: &ModelVertex, tangent: [f32; 4]) -> Self {
        let normal = if vertex.normal.iter().all(|value| value.is_finite()) {
            vertex.normal
        } else {
            [0.0, 1.0, 0.0]
        };
        let weights = if vertex.weights.iter().all(|value| value.is_finite()) {
            vertex.weights
        } else {
            [0.0; 4]
        };
        let xyz = [tangent[0], tangent[1], tangent[2]];
        let length_sq = xyz[0] * xyz[0] + xyz[1] * xyz[1] + xyz[2] * xyz[2];
        let tangent = if xyz.iter().all(|value| value.is_finite())
            && length_sq.is_finite()
            && length_sq > 1.0e-12
        {
            let inv = 1.0 / length_sq.sqrt();
            [
                xyz[0] * inv,
                xyz[1] * inv,
                xyz[2] * inv,
                if tangent[3].is_finite() && tangent[3] < 0.0 {
                    -1.0
                } else {
                    1.0
                },
            ]
        } else {
            [1.0, 0.0, 0.0, 1.0]
        };
        Self {
            pos: vertex.position.map(|value| finite_or(value, 0.0)),
            normal,
            uv: [finite_or(vertex.uv[0], 0.0), finite_or(vertex.uv[1], 0.0)],
            joints: vertex.joints,
            weights,
            tangent,
        }
    }
}

/// One HUD vertex after pixel -> NDC conversion, ready for upload.
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Pod, Zeroable)]
pub(crate) struct UiVertexGpu {
    pub pos: [f32; 2],
    pub color: [f32; 4],
}

/// One textured HUD glyph vertex after pixel -> NDC conversion, ready for
/// upload. `uv` addresses the R8 coverage atlas and `color` is the linear RGBA
/// tint the sampled coverage multiplies into.
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Pod, Zeroable)]
pub(crate) struct UiGlyphVertexGpu {
    pub pos: [f32; 2],
    pub uv: [f32; 2],
    pub color: [f32; 4],
}

/// Identity of a glyph atlas page uploaded to the GPU: page dimensions,
/// producer version and a stable hash of the R8 pixel bytes.
///
/// The backend caches its `R8Unorm` atlas texture and bind group keyed by this
/// value: while the key is unchanged the texture is neither re-created nor
/// re-uploaded, and when the page size, version or any pixel changes the
/// texture and bind group are rebuilt.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct GlyphAtlasKey {
    pub(crate) width: u32,
    pub(crate) height: u32,
    pub(crate) version: u64,
    pub(crate) data_hash: u64,
}

impl GlyphAtlasKey {
    /// Builds the key of an atlas page snapshot, hashing its R8 pixels.
    pub(crate) fn new(page: &UiAtlasPage) -> Self {
        Self {
            width: page.width,
            height: page.height,
            version: page.version,
            data_hash: atlas_data_hash(&page.r8),
        }
    }
}

/// Stable FNV1a64 over R8 atlas pixels, eight bytes per mix. The trailing
/// byte count is folded in so differently padded inputs cannot collide.
fn atlas_data_hash(bytes: &[u8]) -> u64 {
    let mut hash = Fnv1a64::new();
    let (chunks, remainder) = bytes.as_chunks::<8>();
    for chunk in chunks {
        hash.mix_u64(u64::from_le_bytes(*chunk));
    }
    hash.mix_u32(remainder.len() as u32);
    for byte in remainder {
        hash.mix_u32(u32::from(*byte));
    }
    hash.finish()
}

/// Model identity resolved from an asset binding: which loaded [`ModelId`]
/// supplies the immutable GPU mesh and whether it carries a skin (needs the
/// GPU skinning pipeline + per-frame palette).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct ModelBinding {
    pub model: ModelId,
    pub skinned: bool,
}

/// Instanced box draw batch: all unit-cube instances sharing a material key.
///
/// `material` is the asset id whose `MaterialSpec` drives the group-1 bind
/// group, or `None` for the default material (instances whose asset has no
/// material entry). Batches appear in first-sighting order.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct BoxBatch {
    pub material: Option<u64>,
    pub instances: Vec<BoxInstance>,
}

/// Instanced model draw batch: instances sharing a material key **and** the
/// same [`ModelId`]. `skinned` mirrors `ModelAsset::is_skinned` at batch time.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct ModelBatch {
    pub material: Option<u64>,
    pub model: ModelId,
    pub skinned: bool,
    pub instances: Vec<ModelInstance>,
}

/// One transparent draw batch (already ordered far-to-near by
/// [`batch_scene_with_materials`]); boxes and models share one ordering so
/// alpha blending sees the correct back-to-front sequence across both kinds.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum TransparentBatch {
    Box(BoxBatch),
    Model(ModelBatch),
}

/// All draw batches of one frame: opaque instanced boxes/models first, then
/// transparent batches sorted from far to near with a stable tie-break.
#[derive(Clone, Debug, PartialEq, Default)]
pub(crate) struct SceneBatches {
    pub boxes: Vec<BoxBatch>,
    pub models: Vec<ModelBatch>,
    pub transparent: Vec<TransparentBatch>,
}

impl SceneBatches {
    /// Whether the frame has no drawable batches.
    pub(crate) fn is_empty(&self) -> bool {
        self.boxes.is_empty() && self.models.is_empty() && self.transparent.is_empty()
    }
}

/// Batch-relevant material properties: UV scale and whether the material is
/// drawn in the transparent pass (`alpha < 1.0` or base-colour alpha `< 1.0`).
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct BatchMaterial {
    pub uv_scale: f32,
    pub transparent: bool,
}

/// Material lookup table used by batching: per-asset entries plus the default
/// material's transparency for assets without an entry.
#[derive(Clone, Debug, Default)]
pub(crate) struct BatchMaterials {
    pub by_asset: HashMap<u64, BatchMaterial>,
    pub default_transparent: bool,
}

/// Row-major 4x4 matrix with only the operations this crate needs.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Mat4 {
    pub rows: [[f32; 4]; 4],
}

impl Mat4 {
    /// Identity matrix.
    pub(crate) const IDENTITY: Self = Self {
        rows: [
            [1.0, 0.0, 0.0, 0.0],
            [0.0, 1.0, 0.0, 0.0],
            [0.0, 0.0, 1.0, 0.0],
            [0.0, 0.0, 0.0, 1.0],
        ],
    };

    fn mul(&self, rhs: &Self) -> Self {
        let mut rows = [[0.0f32; 4]; 4];
        for (r, row) in rows.iter_mut().enumerate() {
            for (c, cell) in row.iter_mut().enumerate() {
                *cell = (0..4)
                    .map(|k| self.rows[r][k] * rhs.rows[k][c])
                    .sum::<f32>();
            }
        }
        Self { rows }
    }

    #[cfg(test)]
    pub(crate) fn mul_vec4(&self, v: [f32; 4]) -> [f32; 4] {
        let mut out = [0.0f32; 4];
        for (slot, row) in out.iter_mut().zip(self.rows) {
            *slot = row.iter().zip(v).map(|(a, b)| a * b).sum();
        }
        out
    }

    /// General 4x4 inverse by Gauss-Jordan elimination with partial pivoting.
    /// Returns `None` when the matrix is singular or produces non-finite values.
    #[allow(clippy::needless_range_loop)]
    pub(crate) fn inverse(&self) -> Option<Self> {
        let mut augmented = [[0.0f64; 8]; 4];
        for row in 0..4 {
            for col in 0..4 {
                augmented[row][col] = f64::from(self.rows[row][col]);
                augmented[row][col + 4] = if row == col { 1.0 } else { 0.0 };
            }
        }
        for pivot in 0..4 {
            let mut best = pivot;
            for row in pivot + 1..4 {
                if augmented[row][pivot].abs() > augmented[best][pivot].abs() {
                    best = row;
                }
            }
            if !augmented[best][pivot].is_finite() || augmented[best][pivot].abs() < 1.0e-12 {
                return None;
            }
            augmented.swap(pivot, best);
            let divisor = augmented[pivot][pivot];
            for value in &mut augmented[pivot] {
                *value /= divisor;
            }
            for row in 0..4 {
                if row == pivot {
                    continue;
                }
                let factor = augmented[row][pivot];
                if factor == 0.0 {
                    continue;
                }
                for col in 0..8 {
                    augmented[row][col] -= factor * augmented[pivot][col];
                }
            }
        }
        let mut rows = [[0.0f32; 4]; 4];
        for row in 0..4 {
            for col in 0..4 {
                let value = augmented[row][col + 4] as f32;
                if !value.is_finite() {
                    return None;
                }
                rows[row][col] = value;
            }
        }
        Some(Self { rows })
    }

    /// Column-major layout for a WGSL `mat4x4<f32>` uniform.
    pub(crate) fn into_columns(self) -> [f32; 16] {
        let mut out = [0.0f32; 16];
        for (r, row) in self.rows.iter().enumerate() {
            for (c, value) in row.iter().enumerate() {
                out[c * 4 + r] = *value;
            }
        }
        out
    }
}

fn dot3(a: [f32; 3], b: [f32; 3]) -> f32 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

fn cross3(a: [f32; 3], b: [f32; 3]) -> [f32; 3] {
    [
        a[1] * b[2] - a[2] * b[1],
        a[2] * b[0] - a[0] * b[2],
        a[0] * b[1] - a[1] * b[0],
    ]
}

fn normalize3(v: [f32; 3]) -> [f32; 3] {
    let length = dot3(v, v).sqrt();
    if !length.is_finite() || length <= 1.0e-9 {
        return [0.0, 1.0, 0.0];
    }
    [v[0] / length, v[1] / length, v[2] / length]
}

/// Builds `projection * view` for the LSSMJ camera convention.
///
/// The camera sits at the origin and looks down +Z; instance transforms are
/// already camera-relative metres, so the view part is a pure rotation:
/// first yaw about Y (`x' = x*cos - z*sin`, `z' = x*sin + z*cos`), then pitch
/// about X (`y' = y*cos - z'*sin`, `z'' = y*sin + z'*cos`). This matches
/// `lssmj-view-cpu`, so a +Z object with yaw = 0 projects to screen centre.
/// Depth maps to wgpu clip space `0..=1`. Non-finite or degenerate camera
/// fields are clamped instead of producing NaNs.
pub(crate) fn view_projection(camera: &CameraState, width: u32, height: u32) -> Mat4 {
    view_projection_with_jitter(camera, width, height, [0.0, 0.0])
}

/// Builds `projection * view` with a subpixel TAA jitter (`jitter_px` in
/// pixels, added to the projection's clip-space offsets). Zero jitter is
/// identical to [`view_projection`].
pub(crate) fn view_projection_with_jitter(
    camera: &CameraState,
    width: u32,
    height: u32,
    jitter_px: [f32; 2],
) -> Mat4 {
    let yaw = camera.yaw_deg.to_radians();
    let pitch = camera.pitch_deg.to_radians();
    let (sin_yaw, cos_yaw) = yaw.sin_cos();
    let (sin_pitch, cos_pitch) = pitch.sin_cos();
    let fov = camera.fov_y_deg.clamp(1.0, 179.0).to_radians();
    let f = 1.0 / (fov * 0.5).tan();
    let near = camera.near_m.clamp(MIN_NEAR_M, 1.0e6);
    let far = camera.far_m.clamp(near + 1.0e-3, MAX_FAR_M);
    let aspect = width.max(1) as f32 / height.max(1) as f32;

    let view = Mat4 {
        rows: [
            [cos_yaw, 0.0, -sin_yaw, 0.0],
            [-sin_pitch * sin_yaw, cos_pitch, -sin_pitch * cos_yaw, 0.0],
            [cos_pitch * sin_yaw, sin_pitch, cos_pitch * cos_yaw, 0.0],
            [0.0, 0.0, 0.0, 1.0],
        ],
    };
    // Jitter is defined in pixels and converted to NDC (2 px = width/height
    // NDC units); adding it to the projection's view-z column shifts
    // clip.x/clip.y by jitter_ndc * view_z = jitter_ndc * w, i.e. shifts NDC
    // directly without depending on depth.
    let jitter_x = if jitter_px[0].is_finite() {
        2.0 * jitter_px[0] / width.max(1) as f32
    } else {
        0.0
    };
    let jitter_y = if jitter_px[1].is_finite() {
        2.0 * jitter_px[1] / height.max(1) as f32
    } else {
        0.0
    };
    let projection = Mat4 {
        rows: [
            [f / aspect, 0.0, jitter_x, 0.0],
            [0.0, f, jitter_y, 0.0],
            [0.0, 0.0, far / (far - near), -far * near / (far - near)],
            [0.0, 0.0, 1.0, 0.0],
        ],
    };
    projection.mul(&view)
}

/// Radical inverse of `index` in `base` (Halton sequence element in `0..1`).
pub(crate) fn halton(mut index: u32, base: u32) -> f32 {
    if base < 2 {
        return 0.0;
    }
    let mut fraction = 1.0f32;
    let mut result = 0.0f32;
    while index > 0 {
        fraction /= base as f32;
        result += fraction * (index % base) as f32;
        index /= base;
    }
    result
}

/// TAA subpixel jitter in pixels for frame `frame_index` (0-based): the
/// Halton(2,3) point shifted to `-0.5..0.5` pixels, so the 3D scene is
/// rendered with a deterministic subpixel offset; HUD/UI vertices are never
/// jittered.
pub(crate) fn taa_jitter_px(frame_index: u64) -> [f32; 2] {
    let index = u32::try_from(frame_index % (u32::MAX as u64 - 1)).unwrap_or(0) + 1;
    [halton(index, 2) - 0.5, halton(index, 3) - 0.5]
}

/// Projects a camera-relative point to NDC, or `None` when it is behind the
/// camera (w <= 0) or the result is not finite.
#[cfg(test)]
pub(crate) fn project_ndc(vp: &Mat4, point: [f32; 3]) -> Option<[f32; 3]> {
    let clip = vp.mul_vec4([point[0], point[1], point[2], 1.0]);
    let w = clip[3];
    if !w.is_finite() || w <= 1.0e-6 {
        return None;
    }
    let ndc = [clip[0] / w, clip[1] / w, clip[2] / w];
    ndc.iter().all(|value| value.is_finite()).then_some(ndc)
}

/// Converts a camera world position from millimetres to metres, clamped so
/// light-space arithmetic stays finite far from the origin.
pub(crate) fn camera_world_m_from_mm(world_mm: [i64; 3]) -> [f32; 3] {
    let limit = f64::from(MAX_CAMERA_WORLD_M);
    world_mm.map(|value| (value as f64 * 0.001).clamp(-limit, limit) as f32)
}

/// World position of a camera-relative point: `camera_world + local`.
///
/// The GPU path adds `camera_world` in the shader; this CPU mirror feeds the
/// camera-world unit tests.
#[cfg(test)]
pub(crate) fn world_position(camera_world_m: [f32; 3], local_m: [f32; 3]) -> [f32; 3] {
    [
        camera_world_m[0] + local_m[0],
        camera_world_m[1] + local_m[1],
        camera_world_m[2] + local_m[2],
    ]
}

/// Orthonormal camera basis `(right, up, forward)` in camera-relative/world
/// axes for `camera`, matching [`view_projection`]: yaw about Y, then pitch
/// about X, camera looks down `forward`. Non-finite yaw/pitch fall back to 0.
fn camera_basis(camera: &CameraState) -> ([f32; 3], [f32; 3], [f32; 3]) {
    let yaw = finite_or(camera.yaw_deg, 0.0).to_radians();
    let pitch = finite_or(camera.pitch_deg, 0.0).to_radians();
    let (sin_yaw, cos_yaw) = yaw.sin_cos();
    let (sin_pitch, cos_pitch) = pitch.sin_cos();
    let right = [cos_yaw, 0.0, -sin_yaw];
    let up = [-sin_pitch * sin_yaw, cos_pitch, -sin_pitch * cos_yaw];
    let forward = [cos_pitch * sin_yaw, sin_pitch, cos_pitch * cos_yaw];
    (right, up, forward)
}

/// Sanitised vertical field of view in radians (`1..=179` degrees, default 60
/// for non-finite input), matching [`view_projection`].
fn camera_fov_radians(camera: &CameraState) -> f32 {
    finite_or(camera.fov_y_deg, 60.0)
        .clamp(1.0, 179.0)
        .to_radians()
}

fn sanitized_aspect(aspect: f32) -> f32 {
    if aspect.is_finite() && aspect > 0.0 {
        aspect
    } else {
        1.0
    }
}

/// World-space corners of the camera frustum slice between view depths
/// `z_near` and `z_far` (metres along the camera forward axis), 8 points:
/// `(near/far) x (left/right) x (bottom/top)`.
///
/// `aspect` is width / height; a non-finite or non-positive aspect acts as 1.
/// Non-finite depths fall back to 0 and `z_far` is clamped to at least
/// `z_near`; the camera world position is sanitised like
/// [`camera_world_m_from_mm`].
pub(crate) fn frustum_slice_corners(
    camera: &CameraState,
    aspect: f32,
    camera_world_m: [f32; 3],
    z_near: f32,
    z_far: f32,
) -> [[f32; 3]; 8] {
    let (right, up, forward) = camera_basis(camera);
    let tan_half = (camera_fov_radians(camera) * 0.5).tan();
    let aspect = sanitized_aspect(aspect);
    let world = sanitized_camera_world(camera_world_m);
    let near = finite_or(z_near, 0.0).max(0.0);
    let far = finite_or(z_far, near).max(near);
    let mut corners = [[0.0f32; 3]; 8];
    let mut index = 0;
    for depth in [near, far] {
        let half_height = depth * tan_half;
        let half_width = half_height * aspect;
        for y_sign in [-1.0f32, 1.0] {
            for x_sign in [-1.0f32, 1.0] {
                let offset_x = x_sign * half_width;
                let offset_y = y_sign * half_height;
                let mut corner = world;
                for axis in 0..3 {
                    corner[axis] +=
                        forward[axis] * depth + right[axis] * offset_x + up[axis] * offset_y;
                }
                corners[index] = corner;
                index += 1;
            }
        }
    }
    corners
}

fn sanitized_camera_world(camera_world_m: [f32; 3]) -> [f32; 3] {
    camera_world_m.map(|value| finite_or(value, 0.0).clamp(-MAX_CAMERA_WORLD_M, MAX_CAMERA_WORLD_M))
}

/// Light-space basis `(right, up, forward)` for the fixed directional light:
/// `forward = -normalize(LIGHT_DIR_TOWARD)` (pointing from light to scene),
/// right-handed frame with `world_up = (0, 1, 0)` (or `(0, 0, 1)` when the
/// light is nearly vertical). Identical to the previous single-shadow-map
/// basis so shading orientation stays compatible.
fn light_basis() -> ([f32; 3], [f32; 3], [f32; 3]) {
    let direction = normalize3(LIGHT_DIR_TOWARD);
    let forward = [-direction[0], -direction[1], -direction[2]];
    let world_up = if forward[1].abs() > 0.99 {
        [0.0, 0.0, 1.0]
    } else {
        [0.0, 1.0, 0.0]
    };
    let right = normalize3(cross3(forward, world_up));
    let up = cross3(right, forward);
    (right, up, forward)
}

/// One cascade's fitted orthographic light projection plus the intermediate
/// values needed to test coverage and texel snapping.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct CascadeLight {
    /// Light-space `projection * view`, maps world positions to wgpu clip
    /// space (`x, y in -1..=1`, `z in 0..=1` with `z = 0` nearest the light).
    pub light_vp: Mat4,
    /// Padded world-space AABB of the frustum slice (includes lateral
    /// padding for off-frustum shadow casters).
    pub world_min: [f32; 3],
    pub world_max: [f32; 3],
    /// Light-space XY centre of the orthographic window, snapped to an
    /// integer multiple of [`Self::texel_world_size`].
    pub light_center: [f32; 2],
    /// World-space size of one shadow-map texel.
    pub texel_world_size: f32,
    /// Half extent of the square light-space XY window (metres).
    pub half_extent: f32,
    /// Light-space depth range mapped to `0..=1`.
    pub depth_near: f32,
    pub depth_far: f32,
}

/// Builds the fitted light-space matrix for one frustum slice.
///
/// Steps:
/// 1. extend the slice depth by [`CASCADE_SLICE_PADDING_M`] on both ends
///    (clamped at the camera plane) and take the 8 world-space frustum corners;
/// 2. take their world AABB and pad every axis by
///    `2 m + 10% * max(horizontal extent)` to cover shadow casters outside the
///    view frustum (lateral padding);
/// 3. transform the padded AABB corners into the fixed light basis, take the
///    square XY window covering them plus [`CASCADE_TEXEL_SLACK`] texels of
///    slack, and snap the window centre to an integer multiple of the texel
///    size (reduces shimmer when the camera moves);
/// 4. map light-space depth over the padded depth range to `0..=1`.
pub(crate) fn build_cascade_light(
    camera: &CameraState,
    aspect: f32,
    camera_world_m: [f32; 3],
    z_near: f32,
    z_far: f32,
) -> CascadeLight {
    let near = finite_or(z_near, 0.0).max(0.0);
    let far = finite_or(z_far, near).max(near);
    let padded_near = (near - CASCADE_SLICE_PADDING_M).max(0.0);
    let padded_far = far + CASCADE_SLICE_PADDING_M;
    let corners = frustum_slice_corners(camera, aspect, camera_world_m, padded_near, padded_far);
    let mut world_min = [f32::INFINITY; 3];
    let mut world_max = [f32::NEG_INFINITY; 3];
    for corner in &corners {
        for axis in 0..3 {
            world_min[axis] = world_min[axis].min(corner[axis]);
            world_max[axis] = world_max[axis].max(corner[axis]);
        }
    }
    let horizontal_extent = (world_max[0] - world_min[0]).max(world_max[2] - world_min[2]);
    let world_padding = (CASCADE_MIN_WORLD_PADDING_M
        + CASCADE_WORLD_PADDING_FRACTION * horizontal_extent)
        .max(CASCADE_MIN_WORLD_PADDING_M);
    for axis in 0..3 {
        world_min[axis] -= world_padding;
        world_max[axis] += world_padding;
    }

    let (right, up, forward) = light_basis();
    let mut min_light = [f32::INFINITY; 3];
    let mut max_light = [f32::NEG_INFINITY; 3];
    for x in [world_min[0], world_max[0]] {
        for y in [world_min[1], world_max[1]] {
            for z in [world_min[2], world_max[2]] {
                let point = [x, y, z];
                let light = [dot3(right, point), dot3(up, point), dot3(forward, point)];
                for axis in 0..3 {
                    min_light[axis] = min_light[axis].min(light[axis]);
                    max_light[axis] = max_light[axis].max(light[axis]);
                }
            }
        }
    }

    let raw_half = 0.5 * (max_light[0] - min_light[0]).max(max_light[1] - min_light[1]);
    let base_half = if raw_half.is_finite() && raw_half > 1.0e-3 {
        raw_half
    } else {
        1.0
    };
    let base_texel = 2.0 * base_half / SHADOW_MAP_SIZE as f32;
    let half_extent = base_half + CASCADE_TEXEL_SLACK * base_texel;
    let texel_world_size = 2.0 * half_extent / SHADOW_MAP_SIZE as f32;
    let snap = |value: f32| -> f32 { (value / texel_world_size).round() * texel_world_size };
    let center_x = snap(0.5 * (min_light[0] + max_light[0]));
    let center_y = snap(0.5 * (min_light[1] + max_light[1]));

    let depth_span = (max_light[2] - min_light[2]).max(0.0);
    let depth_padding = 1.0 + CASCADE_DEPTH_PADDING_FRACTION * depth_span;
    let depth_near = min_light[2] - depth_padding;
    let depth_far = max_light[2] + depth_padding;
    let depth_range = (depth_far - depth_near).max(1.0e-3);

    let view = Mat4 {
        rows: [
            [right[0], right[1], right[2], 0.0],
            [up[0], up[1], up[2], 0.0],
            [forward[0], forward[1], forward[2], 0.0],
            [0.0, 0.0, 0.0, 1.0],
        ],
    };
    let orthographic = Mat4 {
        rows: [
            [1.0 / half_extent, 0.0, 0.0, -center_x / half_extent],
            [0.0, 1.0 / half_extent, 0.0, -center_y / half_extent],
            [0.0, 0.0, 1.0 / depth_range, -depth_near / depth_range],
            [0.0, 0.0, 0.0, 1.0],
        ],
    };
    CascadeLight {
        light_vp: orthographic.mul(&view),
        world_min,
        world_max,
        light_center: [center_x, center_y],
        texel_world_size,
        half_extent,
        depth_near,
        depth_far,
    }
}

/// Everything the main pass and hash need for the frame's 3 cascades:
/// split depths, per-cascade light matrices, and the camera forward axis
/// (used by the shader to compute view depth for cascade selection).
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct CsmData {
    pub splits: CsmSplits,
    pub light_vps: [Mat4; CSM_CASCADE_COUNT],
    pub camera_forward: [f32; 3],
}

/// Builds the 3-cascade shadow data for `camera`, viewport `aspect`
/// (width / height) and camera world position.
///
/// Cascade slices are `[near, splits[0]]`, `[splits[0], splits[1]]`,
/// `[splits[1], splits[2]]`; each light matrix comes from
/// [`build_cascade_light`]. `near` is sanitised exactly like
/// [`CsmSplits::new`].
pub(crate) fn csm_data(camera: &CameraState, aspect: f32, camera_world_m: [f32; 3]) -> CsmData {
    let splits = CsmSplits::for_camera(camera);
    let (near, _far) = sanitized_near_far(camera.near_m, camera.far_m);
    let slice_bounds = [
        (near, splits.splits[0]),
        (splits.splits[0], splits.splits[1]),
        (splits.splits[1], splits.splits[2]),
    ];
    let light_vps = std::array::from_fn(|index| {
        let (z_near, z_far) = slice_bounds[index];
        build_cascade_light(camera, aspect, camera_world_m, z_near, z_far).light_vp
    });
    let (_right, _up, forward) = camera_basis(camera);
    CsmData {
        splits,
        light_vps,
        camera_forward: forward,
    }
}

/// Shadow-map UV of a world position for one cascade, or `None` when the
/// point falls outside that cascade's light volume (in which case the shader
/// treats it as unoccluded).
///
/// CPU mirror of the GPU-side clamping: out-of-range and non-finite inputs
/// return `None` instead of unclamped coordinates.
#[cfg(test)]
pub(crate) fn shadow_uv(light_vp: &Mat4, world_m: [f32; 3]) -> Option<[f32; 2]> {
    let clip = light_vp.mul_vec4([world_m[0], world_m[1], world_m[2], 1.0]);
    if !clip.iter().all(|value| value.is_finite()) || clip[3].abs() < 1.0e-6 {
        return None;
    }
    let ndc = [clip[0] / clip[3], clip[1] / clip[3], clip[2] / clip[3]];
    let inside = ndc[0] >= -1.0
        && ndc[0] <= 1.0
        && ndc[1] >= -1.0
        && ndc[1] <= 1.0
        && ndc[2] >= 0.0
        && ndc[2] <= 1.0;
    inside.then(|| [ndc[0] * 0.5 + 0.5, 0.5 - ndc[1] * 0.5])
}

/// Packs the group-0 main-pass uniform (`Globals` in `shader.wgsl`, 84 floats =
/// 336 bytes):
///
/// | floats | field |
/// |---|---|
/// | `0..16` | `vp` (column-major, includes TAA jitter when enabled) |
/// | `16..64` | `light_vps` (3 × column-major mat4) |
/// | `64..67` | `camera_world` |
/// | `67` | `shadow_enabled` (1.0 when CSM passes ran) |
/// | `68..71` | `light_dir` (towards the light) + pad |
/// | `72..76` | `splits.x, splits.y, splits.z, shadow_distance` |
/// | `76..79` | `camera_forward` + pad |
/// | `80` | `ibl_strength` (from `EnvironmentSettings`) |
/// | `81..84` | padding |
pub(crate) fn globals_data(
    vp: &Mat4,
    csm: &CsmData,
    camera_world_m: [f32; 3],
    shadows_enabled: bool,
    ibl_strength: f32,
) -> [f32; 84] {
    let mut data = [0.0f32; 84];
    data[0..16].copy_from_slice(&vp.into_columns());
    for (index, light_vp) in csm.light_vps.iter().enumerate() {
        let start = 16 + index * 16;
        data[start..start + 16].copy_from_slice(&light_vp.into_columns());
    }
    data[64..67].copy_from_slice(&camera_world_m);
    data[67] = if shadows_enabled { 1.0 } else { 0.0 };
    data[68..71].copy_from_slice(&LIGHT_DIR_TOWARD);
    data[72..75].copy_from_slice(&csm.splits.splits);
    data[75] = csm.splits.shadow_distance;
    data[76..79].copy_from_slice(&csm.camera_forward);
    data[80] = if ibl_strength.is_finite() {
        ibl_strength.clamp(0.0, 4.0)
    } else {
        1.0
    };
    data
}

/// Packs one cascade's shadow-pass uniform (`ShadowGlobals` in `shader.wgsl`,
/// 20 floats = 80 bytes): `light_vp` (column-major), `camera_world`, pad.
pub(crate) fn shadow_globals_data(light_vp: &Mat4, camera_world_m: [f32; 3]) -> [f32; 20] {
    let mut data = [0.0f32; 20];
    data[0..16].copy_from_slice(&light_vp.into_columns());
    data[16..19].copy_from_slice(&camera_world_m);
    data
}

/// Packs the group-1 material uniform (16 floats = 64 bytes, matching the
/// WGSL `Material` layout) with defensive clamping so GPU inputs stay in the
/// documented PBR ranges:
///
/// | floats | field |
/// |---|---|
/// | `0..4` | `base_color` RGBA (each `0..=1`) |
/// | `4` | `metallic` (`0..=1`) |
/// | `5` | `roughness` (`0..=1`) |
/// | `6` | `emissive_strength` (`0..=1024`) |
/// | `7` | `uv_scale` (`>0`, up to 1024; non-positive/non-finite falls back to 1) |
/// | `8..11` | `emissive` RGB (`0..=1`) |
/// | `11` | `normal_strength` (`0..=4`, non-finite falls back to 1) |
/// | `12` | `alpha` (`0..=1`, non-finite falls back to 1) |
/// | `13` | `ibl_scale` (`0..=4`, non-finite falls back to 1) |
/// | `14..16` | padding |
#[allow(clippy::too_many_arguments)]
pub(crate) fn material_uniform_data(
    base_color: [f32; 4],
    metallic: f32,
    roughness: f32,
    emissive: [f32; 3],
    emissive_strength: f32,
    uv_scale: f32,
    normal_strength: f32,
    alpha: f32,
    ibl_scale: f32,
) -> [f32; 16] {
    let channel = |value: f32, fallback: f32| {
        let value = if value.is_finite() { value } else { fallback };
        value.clamp(0.0, 1.0)
    };
    let range = |value: f32, fallback: f32, max: f32| {
        if value.is_finite() {
            value.clamp(0.0, max)
        } else {
            fallback
        }
    };
    let mut data = [0.0f32; 16];
    data[0] = channel(base_color[0], 0.0);
    data[1] = channel(base_color[1], 0.0);
    data[2] = channel(base_color[2], 0.0);
    data[3] = channel(base_color[3], 1.0);
    data[4] = channel(metallic, 0.0);
    data[5] = channel(roughness, 0.5);
    data[6] = if emissive_strength.is_finite() {
        emissive_strength.clamp(0.0, MAX_EMISSIVE_STRENGTH)
    } else {
        0.0
    };
    data[7] = sanitized_uv_scale(uv_scale);
    data[8] = channel(emissive[0], 0.0);
    data[9] = channel(emissive[1], 0.0);
    data[10] = channel(emissive[2], 0.0);
    data[11] = range(normal_strength, 1.0, MAX_NORMAL_STRENGTH);
    data[12] = channel(alpha, 1.0);
    data[13] = range(ibl_scale, 1.0, MAX_IBL_SCALE);
    data
}

/// Half extents in metres: exact for boxes, the bounding box for capsules, and
/// a 0.5 m cube when no shape is carried.
pub(crate) fn instance_half_m(instance: &InstanceView) -> [f32; 3] {
    match instance.shape {
        Some(ShapeView::Box { half_m }) => half_m,
        Some(ShapeView::Capsule {
            radius_m,
            half_height_m,
        }) => [radius_m, half_height_m + radius_m, radius_m],
        None => [DEFAULT_HALF_M; 3],
    }
}

fn sanitized_half_m(half: [f32; 3]) -> Option<[f32; 3]> {
    if !half.iter().all(|value| value.is_finite()) {
        return None;
    }
    Some(half.map(|value| value.clamp(MIN_HALF_M, MAX_HALF_M)))
}

fn sanitized_uv_scale(scale: f32) -> f32 {
    if scale.is_finite() && scale > 0.0 {
        scale.min(MAX_UV_SCALE)
    } else {
        1.0
    }
}

/// Sanitises an interpolated instance rotation quaternion (`xyzw`).
///
/// `None` (no rotation) becomes [`IDENTITY_ROTATION`]. Non-finite quaternions
/// and quaternions whose squared length is `<= 1e-12` (or not finite) also
/// fall back to [`IDENTITY_ROTATION`]; every other finite quaternion is
/// normalised to unit length so the GPU receives a valid rotation.
pub(crate) fn sanitized_rotation(quaternion: Option<[f32; 4]>) -> [f32; 4] {
    let Some(q) = quaternion else {
        return IDENTITY_ROTATION;
    };
    if !q.iter().all(|value| value.is_finite()) {
        return IDENTITY_ROTATION;
    }
    let norm_sq: f32 = q.iter().map(|value| value * value).sum();
    if !norm_sq.is_finite() || norm_sq <= MIN_ROTATION_NORM_SQ {
        return IDENTITY_ROTATION;
    }
    let inv = 1.0 / norm_sq.sqrt();
    let normalized = [q[0] * inv, q[1] * inv, q[2] * inv, q[3] * inv];
    if normalized.iter().all(|value| value.is_finite()) {
        normalized
    } else {
        IDENTITY_ROTATION
    }
}

/// CPU mirror of the shader's `rotate_by_quat`: rotates `v` by the unit
/// quaternion `q` (`xyz` vector axis, `w` scalar) using
/// `v + 2 * (w * cross(u, v) + cross(u, cross(u, v)))`, identical to
/// `v + 2 * cross(u, cross(u, v) + w * v)`. Identity `[0, 0, 0, 1]` returns
/// `v` unchanged bit-for-bit.
#[cfg(test)]
pub(crate) fn rotate_by_quat(q: [f32; 4], v: [f32; 3]) -> [f32; 3] {
    let u = [q[0], q[1], q[2]];
    let w = q[3];
    let uv = cross3(u, v);
    let uuv = cross3(u, uv);
    [
        v[0] + 2.0 * (w * uv[0] + uuv[0]),
        v[1] + 2.0 * (w * uv[1] + uuv[1]),
        v[2] + 2.0 * (w * uv[2] + uuv[2]),
    ]
}

/// One box face: corner sign vectors in counter-clockwise order seen from
/// outside the box (right-hand rule points along the outward normal), the
/// outward normal, and the UV tangent axes where `u_axis × v_axis = normal`.
type Face = ([[f32; 3]; 4], [f32; 3], [f32; 3], [f32; 3]);

/// The six box faces.
const FACES: [Face; 6] = [
    (
        [
            [-1.0, -1.0, -1.0],
            [-1.0, -1.0, 1.0],
            [-1.0, 1.0, 1.0],
            [-1.0, 1.0, -1.0],
        ],
        [-1.0, 0.0, 0.0],
        [0.0, 0.0, 1.0],
        [0.0, 1.0, 0.0],
    ),
    (
        [
            [1.0, -1.0, 1.0],
            [1.0, -1.0, -1.0],
            [1.0, 1.0, -1.0],
            [1.0, 1.0, 1.0],
        ],
        [1.0, 0.0, 0.0],
        [0.0, 0.0, -1.0],
        [0.0, 1.0, 0.0],
    ),
    (
        [
            [-1.0, -1.0, -1.0],
            [1.0, -1.0, -1.0],
            [1.0, -1.0, 1.0],
            [-1.0, -1.0, 1.0],
        ],
        [0.0, -1.0, 0.0],
        [1.0, 0.0, 0.0],
        [0.0, 0.0, 1.0],
    ),
    (
        [
            [-1.0, 1.0, 1.0],
            [1.0, 1.0, 1.0],
            [1.0, 1.0, -1.0],
            [-1.0, 1.0, -1.0],
        ],
        [0.0, 1.0, 0.0],
        [1.0, 0.0, 0.0],
        [0.0, 0.0, -1.0],
    ),
    (
        [
            [-1.0, -1.0, -1.0],
            [-1.0, 1.0, -1.0],
            [1.0, 1.0, -1.0],
            [1.0, -1.0, -1.0],
        ],
        [0.0, 0.0, -1.0],
        [-1.0, 0.0, 0.0],
        [0.0, 1.0, 0.0],
    ),
    (
        [
            [1.0, -1.0, 1.0],
            [1.0, 1.0, 1.0],
            [-1.0, 1.0, 1.0],
            [-1.0, -1.0, 1.0],
        ],
        [0.0, 0.0, 1.0],
        [1.0, 0.0, 0.0],
        [0.0, 1.0, 0.0],
    ),
];

fn finite_or(value: f32, fallback: f32) -> f32 {
    if value.is_finite() { value } else { fallback }
}

/// Vertex and index data of the immutable unit cube: 24 vertices (4 per face,
/// position sign in `-1..=1`, face normal, UV `0..=1`) and 36 indices
/// (`[0, 1, 2, 0, 2, 3]` per face, keeping the original box winding).
pub(crate) fn unit_cube_mesh() -> (Vec<CubeVertex>, Vec<u32>) {
    let mut vertices = Vec::with_capacity(24);
    let mut indices = Vec::with_capacity(36);
    for (corners, normal, u_axis, v_axis) in FACES {
        let base = vertices.len() as u32;
        for sign in corners {
            vertices.push(CubeVertex {
                pos: sign,
                normal,
                uv: [
                    (dot3(sign, u_axis) + 1.0) * 0.5,
                    (dot3(sign, v_axis) + 1.0) * 0.5,
                ],
                // u_axis x v_axis == normal, so w = +1 gives bitangent = v_axis.
                tangent: [u_axis[0], u_axis[1], u_axis[2], 1.0],
            });
        }
        for corner in [0u32, 1, 2, 0, 2, 3] {
            indices.push(base + corner);
        }
    }
    (vertices, indices)
}

/// Turns every visible instance into one per-instance record grouped into
/// instanced batches, treating every material as opaque (compatibility
/// wrapper around [`batch_scene_with_materials`] for callers that only track
/// UV scales).
#[cfg(test)]
pub(crate) fn batch_scene(
    frame: &SceneFrame,
    uv_scales: &HashMap<u64, f32>,
    model_source: &mut dyn FnMut(u64) -> Option<ModelBinding>,
) -> SceneBatches {
    let materials = BatchMaterials {
        by_asset: uv_scales
            .iter()
            .map(|(&asset, &uv_scale)| {
                (
                    asset,
                    BatchMaterial {
                        uv_scale,
                        transparent: false,
                    },
                )
            })
            .collect(),
        default_transparent: false,
    };
    batch_scene_with_materials(frame, &materials, model_source)
}

/// One transparent instance pending the global far-to-near sort.
struct PendingTransparent {
    distance_sq: f32,
    order: usize,
    material: Option<u64>,
    model: Option<ModelId>,
    skinned: bool,
    center: [f32; 3],
    half: [f32; 3],
    tint: [f32; 4],
    rotation: [f32; 4],
    scale: f32,
    pose_times: [f32; 4],
    pose_weights: [f32; 4],
}

/// Turns every visible instance into per-instance records grouped into
/// instanced batches; boxes/models are never expanded into per-vertex geometry.
///
/// `materials` is the batch material table: an asset with an entry keys its
/// batch as `Some(asset)` and gets a white box tint; assets without an entry
/// join the `None` batch that renders with the default material and carry the
/// legacy palette tint on boxes. UV scaling is applied by the shader from the
/// bound material uniform (`uv * material.uv_scale`).
///
/// Opaque instances (`alpha == 1`) keep first-sighting order in
/// `boxes`/`models`. Transparent instances (`alpha < 1`, or every instance
/// when the default material is transparent) are collected separately and
/// sorted by camera distance (squared length of the camera-relative centre)
/// from far to near, with the original instance order as a stable tie-break.
/// Consecutive sorted entries sharing `(material, ModelId, skinned)` (or
/// `material` for boxes) merge into one batch, so the transparent batch list
/// drawn after all opaque batches preserves global back-to-front order.
///
/// `model_source` is asked once per distinct asset id per call whether the
/// asset is bound to a loaded model; `Some(binding)` routes the instance to
/// the model path (`ModelInstance { center, tint: white, rotation }`). Model
/// instances ignore [`ShapeView`] entirely and use the model's rest mesh world
/// size. `None` keeps the box path: a unit-cube instance with `half` from
/// [`instance_half_m`] and the tint described above. Zero or negative extents
/// clamp to [`MIN_HALF_M`]; non-finite centres skip the instance.
///
/// Positions come from [`interpolate`] in camera-relative metres. Orientations
/// come from [`interpolate_rotation`] (`None` = identity): the result is
/// sanitised by [`sanitized_rotation`] (non-finite or near-zero-length
/// quaternions fall back to `[0, 0, 0, 1]`, all others are normalised) and
/// written to every opaque and transparent box/model instance record.
#[allow(dead_code)]
pub(crate) fn batch_scene_with_materials(
    frame: &SceneFrame,
    materials: &BatchMaterials,
    model_source: &mut dyn FnMut(u64) -> Option<ModelBinding>,
) -> SceneBatches {
    batch_scene_with_pose(frame, materials, model_source, &mut |_| None, 0.0)
}

/// Sanitises a per-instance multi-pose skeletal request: up to four
/// `(clock, weight)` slots. Non-finite clocks become `0`, weights clamp to
/// `>= 0` (non-finite weights drop to `0`), slots with negligible weight are
/// removed while preserving order, the surviving weights are normalized to
/// sum to `1`, and inactive slots reuse the primary clock with weight `0`.
/// When every weight is zero the request collapses to a single pose at the
/// first clock.
pub(crate) fn sanitize_pose_mix(times: [f32; 4], weights: [f32; 4]) -> ([f32; 4], [f32; 4]) {
    let mut active: [(f32, f32); MAX_POSE_POSES] = [(0.0, 0.0); MAX_POSE_POSES];
    let mut count = 0usize;
    for slot in 0..MAX_POSE_POSES {
        let weight = if weights[slot].is_finite() {
            weights[slot].max(0.0)
        } else {
            0.0
        };
        if weight > 1.0e-6 {
            active[count] = (sanitize_animation_time(times[slot]), weight);
            count += 1;
        }
    }
    if count == 0 {
        let primary = sanitize_animation_time(times[0]);
        return ([primary; 4], [1.0, 0.0, 0.0, 0.0]);
    }
    let primary = active[0].0;
    let total: f32 = active[..count].iter().map(|entry| entry.1).sum();
    let mut out_times = [primary; 4];
    let mut out_weights = [0.0f32; 4];
    let mut accumulated = 0.0f32;
    for slot in 0..count {
        out_times[slot] = active[slot].0;
        let normalized = if slot + 1 == count {
            (1.0 - accumulated).max(0.0)
        } else {
            active[slot].1 / total
        };
        out_weights[slot] = normalized;
        accumulated += normalized;
    }
    (out_times, out_weights)
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn batch_scene_with_pose(
    frame: &SceneFrame,
    materials: &BatchMaterials,
    model_source: &mut dyn FnMut(u64) -> Option<ModelBinding>,
    pose_source: &mut dyn FnMut(u64) -> Option<([f32; 4], [f32; 4])>,
    default_pose_time: f32,
) -> SceneBatches {
    let mut batches = SceneBatches::default();
    let mut box_index: HashMap<Option<u64>, usize> = HashMap::new();
    let mut model_index: HashMap<(Option<u64>, ModelId), usize> = HashMap::new();
    // Per-frame cache: each asset's model binding is looked up at most once,
    // even when several instances reference it (absent bindings cached too).
    let mut models: HashMap<u64, Option<ModelBinding>> = HashMap::new();
    let mut transparent: Vec<PendingTransparent> = Vec::new();
    for (order, instance) in frame.snapshot.instances.iter().enumerate() {
        let center = interpolate(instance, frame.alpha);
        if !center.iter().all(|value| value.is_finite()) {
            continue;
        }
        let rotation = sanitized_rotation(interpolate_rotation(instance, frame.alpha));
        let asset = instance.asset.get();
        let material = materials.by_asset.get(&asset);
        let key = material.map(|_| asset);
        let is_transparent = material
            .map(|entry| entry.transparent)
            .unwrap_or(materials.default_transparent);
        let binding = *models.entry(asset).or_insert_with(|| model_source(asset));
        let model_scale = model_scale_from_flags(instance.flags);
        let (raw_pose_times, raw_pose_weights) = pose_source(instance.id.get())
            .unwrap_or(([default_pose_time; 4], [1.0, 0.0, 0.0, 0.0]));
        let (pose_times, pose_weights) = sanitize_pose_mix(raw_pose_times, raw_pose_weights);
        if let Some(binding) = binding {
            if is_transparent {
                transparent.push(PendingTransparent {
                    distance_sq: dot3(center, center),
                    order,
                    material: key,
                    model: Some(binding.model),
                    skinned: binding.skinned,
                    center,
                    half: [0.0; 3],
                    tint: [1.0; 4],
                    rotation,
                    scale: model_scale,
                    pose_times,
                    pose_weights,
                });
                continue;
            }
            let slot = *model_index.entry((key, binding.model)).or_insert_with(|| {
                batches.models.push(ModelBatch {
                    material: key,
                    model: binding.model,
                    skinned: binding.skinned,
                    instances: Vec::new(),
                });
                batches.models.len() - 1
            });
            batches.models[slot].instances.push(ModelInstance {
                center,
                tint: [1.0; 4],
                rotation,
                scale: model_scale,
                pose_times,
                pose_weights,
            });
            continue;
        }
        let Some(half) = sanitized_half_m(instance_half_m(instance)) else {
            continue;
        };
        let tint = match key {
            Some(_) => [1.0; 4],
            None => {
                let color = asset_color(asset);
                [color[0], color[1], color[2], 1.0]
            }
        };
        if is_transparent {
            transparent.push(PendingTransparent {
                distance_sq: dot3(center, center),
                order,
                material: key,
                model: None,
                skinned: false,
                center,
                half,
                tint,
                rotation,
                scale: 1.0,
                pose_times: [0.0; 4],
                pose_weights: [1.0, 0.0, 0.0, 0.0],
            });
            continue;
        }
        let slot = *box_index.entry(key).or_insert_with(|| {
            batches.boxes.push(BoxBatch {
                material: key,
                instances: Vec::new(),
            });
            batches.boxes.len() - 1
        });
        batches.boxes[slot].instances.push(BoxInstance {
            center,
            half,
            tint,
            rotation,
        });
    }

    // Far-to-near, stable tie-break on the original instance order.
    transparent.sort_by(|a, b| {
        b.distance_sq
            .total_cmp(&a.distance_sq)
            .then_with(|| a.order.cmp(&b.order))
    });
    let mut current: Option<TransparentBatch> = None;
    let flush = |batches: &mut SceneBatches, current: &mut Option<TransparentBatch>| {
        if let Some(batch) = current.take() {
            batches.transparent.push(batch);
        }
    };
    for pending in transparent {
        match pending.model {
            Some(model) => {
                let same = matches!(
                    &current,
                    Some(TransparentBatch::Model(batch))
                        if batch.material == pending.material
                            && batch.model == model
                            && batch.skinned == pending.skinned
                );
                if !same {
                    flush(&mut batches, &mut current);
                    current = Some(TransparentBatch::Model(ModelBatch {
                        material: pending.material,
                        model,
                        skinned: pending.skinned,
                        instances: Vec::new(),
                    }));
                }
                if let Some(TransparentBatch::Model(batch)) = &mut current {
                    batch.instances.push(ModelInstance {
                        center: pending.center,
                        tint: pending.tint,
                        rotation: pending.rotation,
                        scale: pending.scale,
                        pose_times: pending.pose_times,
                        pose_weights: pending.pose_weights,
                    });
                }
            }
            None => {
                let same = matches!(
                    &current,
                    Some(TransparentBatch::Box(batch)) if batch.material == pending.material
                );
                if !same {
                    flush(&mut batches, &mut current);
                    current = Some(TransparentBatch::Box(BoxBatch {
                        material: pending.material,
                        instances: Vec::new(),
                    }));
                }
                if let Some(TransparentBatch::Box(batch)) = &mut current {
                    batch.instances.push(BoxInstance {
                        center: pending.center,
                        half: pending.half,
                        tint: pending.tint,
                        rotation: pending.rotation,
                    });
                }
            }
        }
    }
    flush(&mut batches, &mut current);
    batches
}

/// Bright crystal palette for demo assets `10..=40`.
pub(crate) const BRIGHT_PALETTE: [[f32; 3]; 6] = [
    [0.20, 0.85, 0.95], // cyan
    [0.95, 0.30, 0.85], // magenta
    [0.98, 0.85, 0.25], // yellow
    [0.35, 0.90, 0.45], // green
    [0.98, 0.55, 0.20], // orange
    [0.60, 0.45, 0.98], // violet
];

/// Stable linear RGB albedo for an asset id.
///
/// 0 is the default light grey, 1 a dark grey-blue floor, 2 a mid grey
/// obstacle, and 10..=40 cycle the bright crystal palette. Every other id maps
/// to a deterministic saturated colour, so unknown assets keep a fixed look.
/// These colours are the vertex tint used when an instance has no material
/// entry in the asset library.
pub(crate) fn asset_color(asset: u64) -> [f32; 3] {
    match asset {
        0 => [0.78, 0.79, 0.82],
        1 => [0.20, 0.25, 0.32],
        2 => [0.47, 0.48, 0.50],
        10..=40 => BRIGHT_PALETTE[((asset - 10) % 6) as usize],
        other => {
            let seed = fnv1a64(&other.to_le_bytes());
            let channel = |shift: u32| {
                let byte = ((seed >> shift) & 0xff) as f32 / 255.0;
                0.30 + 0.60 * byte
            };
            [channel(0), channel(8), channel(16)]
        }
    }
}

fn fnv1a64(bytes: &[u8]) -> u64 {
    let mut hash = 0xcbf2_9ce4_8422_2325u64;
    for byte in bytes {
        hash ^= u64::from(*byte);
        hash = hash.wrapping_mul(0x100_0000_01b3);
    }
    hash
}

/// FNV1a64 over draw data.
pub(crate) struct Fnv1a64 {
    state: u64,
}

impl Fnv1a64 {
    pub(crate) fn new() -> Self {
        Self {
            state: 0xcbf2_9ce4_8422_2325,
        }
    }

    pub(crate) fn mix_u32(&mut self, value: u32) {
        for byte in value.to_le_bytes() {
            self.state ^= u64::from(byte);
            self.state = self.state.wrapping_mul(0x100_0000_01b3);
        }
    }

    pub(crate) fn mix_u64(&mut self, value: u64) {
        for byte in value.to_le_bytes() {
            self.state ^= u64::from(byte);
            self.state = self.state.wrapping_mul(0x100_0000_01b3);
        }
    }

    pub(crate) fn mix_f32(&mut self, value: f32) {
        self.mix_u32(value.to_bits());
    }

    fn mix_material_key(&mut self, material: Option<u64>) {
        match material {
            Some(asset) => {
                self.mix_u32(1);
                self.mix_u64(asset);
            }
            None => {
                self.mix_u32(0);
                self.mix_u64(0);
            }
        }
    }

    pub(crate) fn finish(self) -> u64 {
        self.state
    }
}

/// Everything [`frame_data_hash`] folds into the per-frame hash.
pub(crate) struct FrameHashInputs<'a> {
    pub frame_id: u64,
    pub width: u32,
    pub height: u32,
    /// Instanced box/model batches (material keys, model ids, centres, half
    /// extents, tints, per-instance rotation quaternions and instance counts).
    pub batches: &'a SceneBatches,
    pub ui: &'a [UiVertexGpu],
    /// Textured glyph vertices of the HUD glyph layer (NDC positions, atlas
    /// UVs, colors).
    pub glyphs: &'a [UiGlyphVertexGpu],
    /// Identity (size, version, pixel hash) of the glyph atlas page the glyph
    /// vertices sample, or `None` when the frame carries no atlas page.
    pub glyph_atlas: Option<GlyphAtlasKey>,
    pub shadows_enabled: bool,
    pub camera_world_m: [f32; 3],
    /// 3-cascade shadow data: splits + the three light matrices + camera
    /// forward. Hashed in full so CSM mode/split/matrix changes are visible.
    pub csm: &'a CsmData,
    pub post_fx: PostFxSettings,
    pub animation_time: f32,
    /// Per-model skin palettes uploaded this frame `(ModelId, joint matrices)`.
    /// Each matrix is column-major `[[f32; 4]; 4]`; changes to any joint matrix
    /// change the hash even when instance data is identical.
    pub skin_frames: &'a [(ModelId, Vec<[[f32; 4]; 4]>)],
    /// IBL environment settings (hashed clamped: strength + sky/ground
    /// colours).
    pub environment: EnvironmentSettings,
    /// TAA subpixel jitter in pixels for this frame (`[0, 0]` when TAA is
    /// disabled).
    pub jitter_px: [f32; 2],
    /// Whether this frame resolved against a valid TAA history.
    pub taa_history_valid: bool,
    /// Stable digest of the active material table (normal texture reference /
    /// strength, alpha, IBL scale, colours, ...), so normal-map and
    /// transparency settings participate even when instance data is unchanged.
    pub material_digest: u64,
}

/// Full per-frame draw-data hash: instanced box/model batches (material keys,
/// model ids, per-instance centres/half extents/tints/rotation quaternions,
/// including every transparent box/model instance in its far-to-near draw
/// order), the flat HUD, the
/// textured glyph layer (positions, atlas UVs and colors) plus the glyph atlas
/// identity (size, version and pixel hash), the shadow toggle, the camera
/// world origin, the 3-cascade CSM data (splits, three light matrices, camera
/// forward), the uploaded skin palettes (joint matrices), the effective
/// (clamped) post-processing settings, and the animation time.
/// [`lssmj_view::FrameOutput::pixels_hash`] carries this so
/// material/shadow/model/CSM/skin/animation/post/glyph/rotation changes are
/// observable.
pub(crate) fn frame_data_hash(inputs: &FrameHashInputs<'_>) -> u64 {
    let mut hash = Fnv1a64::new();
    hash.mix_u64(inputs.frame_id);
    hash.mix_u32(inputs.width);
    hash.mix_u32(inputs.height);
    let batches = inputs.batches;
    let ui = inputs.ui;
    hash.mix_u32(batches.boxes.len() as u32);
    for batch in &batches.boxes {
        hash.mix_material_key(batch.material);
        hash.mix_u32(batch.instances.len() as u32);
        for instance in &batch.instances {
            for value in instance.center {
                hash.mix_f32(value);
            }
            for value in instance.half {
                hash.mix_f32(value);
            }
            for value in instance.tint {
                hash.mix_f32(value);
            }
            for value in instance.rotation {
                hash.mix_f32(value);
            }
        }
    }
    hash.mix_u32(batches.models.len() as u32);
    for batch in &batches.models {
        hash.mix_material_key(batch.material);
        hash.mix_u64(batch.model.0);
        hash.mix_u32(u32::from(batch.skinned));
        hash.mix_u32(batch.instances.len() as u32);
        for instance in &batch.instances {
            for value in instance.center {
                hash.mix_f32(value);
            }
            for value in instance.tint {
                hash.mix_f32(value);
            }
            for value in instance.rotation {
                hash.mix_f32(value);
            }
            hash.mix_f32(instance.scale);
            for value in instance.pose_times {
                hash.mix_f32(value);
            }
            for value in instance.pose_weights {
                hash.mix_f32(value);
            }
        }
    }
    // Transparent batches are hashed in their far-to-near draw order, so
    // reordering the transparent queue changes the hash.
    hash.mix_u32(batches.transparent.len() as u32);
    for batch in &batches.transparent {
        match batch {
            TransparentBatch::Box(batch) => {
                hash.mix_u32(0);
                hash.mix_material_key(batch.material);
                hash.mix_u64(0);
                hash.mix_u32(0);
                hash.mix_u32(batch.instances.len() as u32);
                for instance in &batch.instances {
                    for value in instance.center {
                        hash.mix_f32(value);
                    }
                    for value in instance.half {
                        hash.mix_f32(value);
                    }
                    for value in instance.tint {
                        hash.mix_f32(value);
                    }
                    for value in instance.rotation {
                        hash.mix_f32(value);
                    }
                }
            }
            TransparentBatch::Model(batch) => {
                hash.mix_u32(1);
                hash.mix_material_key(batch.material);
                hash.mix_u64(batch.model.0);
                hash.mix_u32(u32::from(batch.skinned));
                hash.mix_u32(batch.instances.len() as u32);
                for instance in &batch.instances {
                    for value in instance.center {
                        hash.mix_f32(value);
                    }
                    for value in instance.tint {
                        hash.mix_f32(value);
                    }
                    for value in instance.rotation {
                        hash.mix_f32(value);
                    }
                    hash.mix_f32(instance.scale);
                    for value in instance.pose_times {
                        hash.mix_f32(value);
                    }
                    for value in instance.pose_weights {
                        hash.mix_f32(value);
                    }
                }
            }
        }
    }
    for vertex in ui {
        for value in vertex.pos {
            hash.mix_f32(value);
        }
        for value in vertex.color {
            hash.mix_f32(value);
        }
    }
    hash.mix_u32(inputs.glyphs.len() as u32);
    for vertex in inputs.glyphs {
        for value in vertex.pos {
            hash.mix_f32(value);
        }
        for value in vertex.uv {
            hash.mix_f32(value);
        }
        for value in vertex.color {
            hash.mix_f32(value);
        }
    }
    match inputs.glyph_atlas {
        Some(key) => {
            hash.mix_u32(1);
            hash.mix_u32(key.width);
            hash.mix_u32(key.height);
            hash.mix_u64(key.version);
            hash.mix_u64(key.data_hash);
        }
        None => hash.mix_u32(0),
    }
    hash.mix_u32(u32::from(inputs.shadows_enabled));
    for value in inputs.camera_world_m {
        hash.mix_f32(value);
    }
    for value in inputs.csm.splits.splits {
        hash.mix_f32(value);
    }
    hash.mix_f32(inputs.csm.splits.shadow_distance);
    for light_vp in &inputs.csm.light_vps {
        for row in &light_vp.rows {
            for value in row {
                hash.mix_f32(*value);
            }
        }
    }
    for value in inputs.csm.camera_forward {
        hash.mix_f32(value);
    }
    hash.mix_u32(inputs.skin_frames.len() as u32);
    for (model, matrices) in inputs.skin_frames {
        hash.mix_u64(model.0);
        hash.mix_u32(matrices.len() as u32);
        for matrix in matrices {
            for column in matrix {
                for value in column {
                    hash.mix_f32(*value);
                }
            }
        }
    }
    let post = inputs.post_fx.clamp();
    for value in [
        post.exposure,
        post.bloom_strength,
        post.vignette,
        post.grain,
        post.ssao_strength,
        post.dof_strength,
        post.focus_distance_m,
        post.aperture,
    ] {
        hash.mix_f32(value);
    }
    hash.mix_u32(u32::from(post.taa_enabled));
    let environment = inputs.environment.clamp();
    hash.mix_f32(environment.ibl_strength);
    for value in environment
        .sky_top
        .into_iter()
        .chain(environment.sky_horizon)
        .chain(environment.ground)
    {
        hash.mix_f32(value);
    }
    for value in inputs.jitter_px {
        hash.mix_f32(value);
    }
    hash.mix_u32(u32::from(inputs.taa_history_valid));
    hash.mix_u64(inputs.material_digest);
    hash.mix_f32(inputs.animation_time);
    hash.finish()
}

/// Converts one HUD pixel position to NDC (top-left origin, y flipped).
pub(crate) fn ui_pixel_to_ndc(pos: [f32; 2], width: u32, height: u32) -> [f32; 2] {
    let width = width.max(1) as f32;
    let height = height.max(1) as f32;
    [pos[0] / width * 2.0 - 1.0, 1.0 - pos[1] / height * 2.0]
}

/// Converts copied HUD vertices to GPU NDC vertices; colours pass through.
pub(crate) fn build_ui_vertices(
    vertices: &[UiVertex],
    width: u32,
    height: u32,
) -> Vec<UiVertexGpu> {
    vertices
        .iter()
        .map(|vertex| UiVertexGpu {
            pos: ui_pixel_to_ndc(vertex.pos, width, height),
            color: vertex.color,
        })
        .collect()
}

/// Converts copied HUD glyph vertices to GPU NDC vertices: pixel positions are
/// mapped with [`ui_pixel_to_ndc`], atlas UVs and colours pass through.
pub(crate) fn build_glyph_vertices(
    vertices: &[GlyphVertex],
    width: u32,
    height: u32,
) -> Vec<UiGlyphVertexGpu> {
    vertices
        .iter()
        .map(|vertex| UiGlyphVertexGpu {
            pos: ui_pixel_to_ndc(vertex.pos, width, height),
            uv: vertex.uv,
            color: vertex.color,
        })
        .collect()
}

fn clip_bounds(
    x0: f32,
    y0: f32,
    x1: f32,
    y1: f32,
    width: u32,
    height: u32,
) -> Option<(u32, u32, u32, u32)> {
    let x0 = x0.floor().clamp(0.0, width as f32) as u32;
    let y0 = y0.floor().clamp(0.0, height as f32) as u32;
    let x1 = x1.ceil().clamp(0.0, width as f32) as u32;
    let y1 = y1.ceil().clamp(0.0, height as f32) as u32;
    (x1 > x0 && y1 > y0).then_some((x0, y0, x1, y1))
}

/// Screen rectangles for the frame's UI items, clipped to the viewport.
pub(crate) fn hits_for(frame: &SceneFrame, width: u32, height: u32) -> Vec<HitEntry> {
    frame
        .ui
        .iter()
        .filter_map(|item| {
            let (x0, y0, x1, y1) = clip_bounds(
                item.rect[0],
                item.rect[1],
                item.rect[0] + item.rect[2],
                item.rect[1] + item.rect[3],
                width,
                height,
            )?;
            Some(HitEntry {
                id: item.id,
                rect: [x0 as f32, y0 as f32, (x1 - x0) as f32, (y1 - y0) as f32],
            })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use lssmj_ui::UiCanvas;
    use lssmj_view::{AssetId, EntityId, FrameId, UiItem, ViewSnapshot};

    fn camera(yaw_deg: f32, pitch_deg: f32) -> CameraState {
        CameraState {
            frame: FrameId::new(1),
            yaw_deg,
            pitch_deg,
            fov_y_deg: 60.0,
            near_m: 0.1,
            far_m: 1_000.0,
        }
    }

    fn camera_full(
        yaw_deg: f32,
        pitch_deg: f32,
        fov_y_deg: f32,
        near_m: f32,
        far_m: f32,
    ) -> CameraState {
        CameraState {
            frame: FrameId::new(1),
            yaw_deg,
            pitch_deg,
            fov_y_deg,
            near_m,
            far_m,
        }
    }

    fn instance(asset: u64, transform_m: [f32; 3]) -> InstanceView {
        InstanceView {
            id: EntityId::new(1),
            asset: AssetId::new(asset),
            transform_m,
            prev_transform_m: None,
            rotation: None,
            prev_rotation: None,
            shape: None,
            flags: 0,
        }
    }

    fn boxed(asset: u64, transform_m: [f32; 3], half_m: f32) -> InstanceView {
        let mut view = instance(asset, transform_m);
        view.shape = Some(ShapeView::Box {
            half_m: [half_m; 3],
        });
        view
    }

    fn frame(instances: Vec<InstanceView>, alpha: f32, camera: CameraState) -> SceneFrame {
        SceneFrame {
            frame_id: 7,
            snapshot: ViewSnapshot {
                tick: 3,
                frame_id: FrameId::new(3),
                camera,
                instances,
            },
            alpha,
            clear_rgba: [0.05, 0.06, 0.08, 1.0],
            ui: vec![UiItem {
                id: 11,
                rect: [4.0, 4.0, 20.0, 10.0],
            }],
        }
    }

    /// World-space corners of a box instance: local corners
    /// `(±half.x, ±half.y, ±half.z)` rotated by `instance.rotation` (identity
    /// leaves them unchanged) and translated by `instance.center`, mirroring
    /// the vertex shader's `rotate_by_quat(q, vertex.pos * half) + center`.
    fn box_corners(instance: &BoxInstance) -> [[f32; 3]; 8] {
        let mut corners = [[0.0f32; 3]; 8];
        let mut index = 0;
        for sy in [-1.0f32, 1.0] {
            for sx in [-1.0f32, 1.0] {
                for sz in [-1.0f32, 1.0] {
                    let local = [
                        sx * instance.half[0],
                        sy * instance.half[1],
                        sz * instance.half[2],
                    ];
                    let rotated = rotate_by_quat(instance.rotation, local);
                    corners[index] = [
                        instance.center[0] + rotated[0],
                        instance.center[1] + rotated[1],
                        instance.center[2] + rotated[2],
                    ];
                    index += 1;
                }
            }
        }
        corners
    }

    fn mean_corners(corners: &[[f32; 3]; 8]) -> [f32; 3] {
        let mut sum = [0.0f32; 3];
        for corner in corners {
            for (slot, value) in sum.iter_mut().zip(corner) {
                *slot += value;
            }
        }
        [sum[0] / 8.0, sum[1] / 8.0, sum[2] / 8.0]
    }

    fn all_box_corners(batches: &SceneBatches) -> Vec<[f32; 3]> {
        batches
            .boxes
            .iter()
            .flat_map(|batch| batch.instances.iter())
            .flat_map(box_corners)
            .collect()
    }

    /// Unit quaternion for a rotation of `degrees` about `axis` (`[x, y, z, w]`).
    fn quat_axis_angle(axis: [f32; 3], degrees: f32) -> [f32; 4] {
        let half = degrees.to_radians() * 0.5;
        let s = half.sin();
        [axis[0] * s, axis[1] * s, axis[2] * s, half.cos()]
    }

    /// Asserts `actual` matches the unit quaternion `expected` componentwise.
    fn assert_rotation_close(actual: [f32; 4], expected: [f32; 4], tolerance: f32) {
        for (a, e) in actual.into_iter().zip(expected) {
            assert!(
                (a - e).abs() < tolerance,
                "rotation {actual:?} vs expected {expected:?}"
            );
        }
        let norm_sq: f32 = actual.iter().map(|value| value * value).sum();
        assert!(
            (norm_sq - 1.0).abs() < tolerance,
            "rotation {actual:?} is not unit length (norm^2 = {norm_sq})"
        );
    }

    #[allow(clippy::too_many_arguments)]
    fn hash_with(
        batches: &SceneBatches,
        camera_world_m: [f32; 3],
        csm: &CsmData,
        shadows_enabled: bool,
        post_fx: PostFxSettings,
        animation_time: f32,
        ui: &[UiVertexGpu],
        glyphs: &[UiGlyphVertexGpu],
        glyph_atlas: Option<GlyphAtlasKey>,
        skin_frames: &[(ModelId, Vec<[[f32; 4]; 4]>)],
    ) -> u64 {
        frame_data_hash(&FrameHashInputs {
            frame_id: 3,
            width: 320,
            height: 200,
            batches,
            ui,
            glyphs,
            glyph_atlas,
            shadows_enabled,
            camera_world_m,
            csm,
            post_fx: post_fx.clamp(),
            animation_time,
            skin_frames,
            environment: EnvironmentSettings::default(),
            jitter_px: [0.0, 0.0],
            taa_history_valid: false,
            material_digest: 0,
        })
    }

    fn identity_matrix() -> [[f32; 4]; 4] {
        [
            [1.0, 0.0, 0.0, 0.0],
            [0.0, 1.0, 0.0, 0.0],
            [0.0, 0.0, 1.0, 0.0],
            [0.0, 0.0, 0.0, 1.0],
        ]
    }

    #[test]
    fn default_camera_puts_a_plus_z_box_at_the_clip_centre() {
        let scene = frame(
            vec![boxed(10, [0.0, 0.0, 10.0], 0.5)],
            0.5,
            camera(0.0, 0.0),
        );
        let batches = batch_scene(&scene, &HashMap::new(), &mut |_asset| None);
        assert_eq!(batches.boxes.len(), 1);
        assert!(batches.models.is_empty());
        assert_eq!(batches.boxes[0].instances.len(), 1);
        let record = batches.boxes[0].instances[0];
        assert_eq!(record.center, [0.0, 0.0, 10.0]);
        assert_eq!(record.half, [0.5; 3]);

        let corners = box_corners(&record);
        let centre = mean_corners(&corners);
        assert!((centre[0]).abs() < 1e-6, "{centre:?}");
        assert!((centre[1]).abs() < 1e-6, "{centre:?}");
        assert!((centre[2] - 10.0).abs() < 1e-6, "{centre:?}");

        let vp = view_projection(&scene.snapshot.camera, 800, 600);
        let projected = project_ndc(&vp, centre).expect("centre projects");
        assert!(projected[0].abs() < 1e-5, "{projected:?}");
        assert!(projected[1].abs() < 1e-5, "{projected:?}");
        assert!(projected[2] > 0.0 && projected[2] < 1.0, "{projected:?}");

        let mut sum = [0.0f32; 2];
        for corner in &corners {
            let ndc = project_ndc(&vp, *corner).expect("corner in front");
            assert!(ndc[2] > 0.0 && ndc[2] < 1.0, "{ndc:?}");
            sum[0] += ndc[0];
            sum[1] += ndc[1];
        }
        assert!((sum[0] / 8.0).abs() < 1e-4, "{:?}", sum[0] / 8.0);
        assert!((sum[1] / 8.0).abs() < 1e-4, "{:?}", sum[1] / 8.0);
    }

    #[test]
    fn closer_box_is_nearer_in_depth_and_hashes_differently() {
        let near = frame(vec![boxed(10, [0.0, 0.0, 5.0], 0.5)], 1.0, camera(0.0, 0.0));
        let far = frame(
            vec![boxed(10, [0.0, 0.0, 10.0], 0.5)],
            1.0,
            camera(0.0, 0.0),
        );
        let near_batches = batch_scene(&near, &HashMap::new(), &mut |_| None);
        let far_batches = batch_scene(&far, &HashMap::new(), &mut |_| None);
        let near_center = near_batches.boxes[0].instances[0].center;
        let far_center = far_batches.boxes[0].instances[0].center;

        let vp = view_projection(&near.snapshot.camera, 640, 480);
        let near_depth = project_ndc(&vp, near_center).expect("near")[2];
        let far_depth = project_ndc(&vp, far_center).expect("far")[2];
        assert!(near_depth < far_depth, "{near_depth} !< {far_depth}");

        let csm = csm_data(&near.snapshot.camera, 640.0 / 480.0, [0.0; 3]);
        let hash = |batches: &SceneBatches| {
            hash_with(
                batches,
                [0.0; 3],
                &csm,
                true,
                PostFxSettings::default(),
                0.0,
                &[],
                &[],
                None,
                &[],
            )
        };
        assert_ne!(hash(&near_batches), hash(&far_batches));
        assert_eq!(hash(&near_batches), hash(&near_batches));
    }

    #[test]
    fn quarter_yaw_swings_the_plus_z_box_to_the_side() {
        let scene = frame(
            vec![boxed(10, [0.0, 0.0, 10.0], 0.5)],
            1.0,
            camera(90.0, 0.0),
        );
        let vp = view_projection(&scene.snapshot.camera, 800, 600);
        // The centre now sits on the camera plane (w == 0) and cannot project.
        assert!(project_ndc(&vp, [0.0, 0.0, 10.0]).is_none());
        let batches = batch_scene(&scene, &HashMap::new(), &mut |_| None);
        let corners = all_box_corners(&batches);
        assert_eq!(corners.len(), 8);
        let mut clipped = 0;
        for corner in &corners {
            match project_ndc(&vp, *corner) {
                None => clipped += 1,
                Some(ndc) => assert!(ndc[0] < -1.0, "expected off-screen left: {ndc:?}"),
            }
        }
        assert!(clipped > 0, "half the box must fall behind the camera");
    }

    #[test]
    fn alpha_blends_previous_and_current_positions() {
        let mut view = boxed(12, [2.0, 0.0, 10.0], 0.5);
        view.prev_transform_m = Some([0.0, 0.0, 10.0]);

        let batches_at = |alpha: f32| {
            batch_scene(
                &frame(vec![view], alpha, camera(0.0, 0.0)),
                &HashMap::new(),
                &mut |_| None,
            )
        };
        let half = batches_at(0.5);
        let center = half.boxes[0].instances[0].center;
        assert!((center[0] - 1.0).abs() < 1e-5, "{center:?}");

        let zero = batches_at(0.0);
        let end = batches_at(1.0);
        assert!(zero.boxes[0].instances[0].center[0].abs() < 1e-5);
        assert!((end.boxes[0].instances[0].center[0] - 2.0).abs() < 1e-5);

        let csm = csm_data(&camera(0.0, 0.0), 1.0, [0.0; 3]);
        let hash = |batches: &SceneBatches| {
            hash_with(
                batches,
                [0.0; 3],
                &csm,
                true,
                PostFxSettings::default(),
                0.0,
                &[],
                &[],
                None,
                &[],
            )
        };
        assert_ne!(hash(&zero), hash(&end));
    }

    #[test]
    fn instances_without_rotation_batch_with_identity_and_unchanged_corners() {
        let scene = frame(
            vec![
                boxed(10, [1.0, 2.0, 10.0], 0.5),
                instance(20, [3.0, -1.0, 8.0]),
                instance(30, [-2.0, 0.5, 9.0]),
            ],
            0.5,
            camera(0.0, 0.0),
        );
        let mut materials = BatchMaterials::default();
        materials.by_asset.insert(
            20,
            BatchMaterial {
                uv_scale: 1.0,
                transparent: true,
            },
        );
        materials.by_asset.insert(
            30,
            BatchMaterial {
                uv_scale: 1.0,
                transparent: false,
            },
        );
        // Asset 20 is a transparent static model, asset 30 an opaque skinned
        // model; asset 10 has no material entry so it takes the box path.
        let batches = batch_scene_with_materials(&scene, &materials, &mut |asset| match asset {
            20 => Some(ModelBinding {
                model: ModelId(1),
                skinned: false,
            }),
            30 => Some(ModelBinding {
                model: ModelId(2),
                skinned: true,
            }),
            _ => None,
        });
        assert_eq!(batches.boxes.len(), 1);
        let record = batches.boxes[0].instances[0];
        assert_eq!(record.rotation, IDENTITY_ROTATION);
        assert_eq!(record.center, [1.0, 2.0, 10.0]);
        let mut expected = Vec::new();
        for sy in [-1.0f32, 1.0] {
            for sx in [-1.0f32, 1.0] {
                for sz in [-1.0f32, 1.0] {
                    expected.push([1.0 + sx * 0.5, 2.0 + sy * 0.5, 10.0 + sz * 0.5]);
                }
            }
        }
        assert_eq!(box_corners(&record), expected.as_slice());

        assert_eq!(batches.models.len(), 1);
        assert_eq!(batches.models[0].material, Some(30));
        let model_record = batches.models[0].instances[0];
        assert_eq!(model_record.rotation, IDENTITY_ROTATION);
        assert_eq!(model_record.center, [-2.0, 0.5, 9.0]);

        assert_eq!(batches.transparent.len(), 1);
        match &batches.transparent[0] {
            TransparentBatch::Model(batch) => {
                assert_eq!(batch.material, Some(20));
                assert_eq!(batch.instances[0].rotation, IDENTITY_ROTATION);
                assert_eq!(batch.instances[0].center, [3.0, -1.0, 8.0]);
            }
            other => panic!("expected transparent model batch, got {other:?}"),
        }
    }

    #[test]
    fn box_and_model_batches_keep_instance_rotation_in_opaque_and_transparent_paths() {
        let q_box = quat_axis_angle([0.0, 0.0, 1.0], 90.0);
        let q_model = quat_axis_angle([0.0, 1.0, 0.0], 90.0);
        let q_transparent_box = quat_axis_angle([1.0, 0.0, 0.0], 180.0);
        let q_transparent_model = quat_axis_angle([0.0, 0.0, 1.0], 45.0);

        let mut opaque_box = boxed(10, [0.0, 0.0, 10.0], 0.5);
        opaque_box.rotation = Some(q_box);
        let mut transparent_box = boxed(11, [0.0, 0.0, 9.0], 0.5);
        transparent_box.rotation = Some(q_transparent_box);
        let mut opaque_model = instance(12, [1.0, 0.0, 10.0]);
        opaque_model.rotation = Some(q_model);
        let mut transparent_model = instance(13, [2.0, 0.0, 8.0]);
        transparent_model.rotation = Some(q_transparent_model);

        let scene = frame(
            vec![opaque_box, transparent_box, opaque_model, transparent_model],
            1.0,
            camera(0.0, 0.0),
        );
        let mut materials = BatchMaterials::default();
        for asset in [10, 12] {
            materials.by_asset.insert(
                asset,
                BatchMaterial {
                    uv_scale: 1.0,
                    transparent: false,
                },
            );
        }
        for asset in [11, 13] {
            materials.by_asset.insert(
                asset,
                BatchMaterial {
                    uv_scale: 1.0,
                    transparent: true,
                },
            );
        }
        let batches = batch_scene_with_materials(&scene, &materials, &mut |asset| match asset {
            12 => Some(ModelBinding {
                model: ModelId(1),
                skinned: false,
            }),
            13 => Some(ModelBinding {
                model: ModelId(2),
                skinned: true,
            }),
            _ => None,
        });
        assert_eq!(batches.boxes.len(), 1);
        assert_eq!(batches.boxes[0].material, Some(10));
        assert_rotation_close(batches.boxes[0].instances[0].rotation, q_box, 1e-6);
        assert_eq!(batches.models.len(), 1);
        assert_eq!(batches.models[0].material, Some(12));
        assert_rotation_close(batches.models[0].instances[0].rotation, q_model, 1e-6);

        // Transparent box (z = 9, squared distance 81) draws before the
        // transparent model (2, 0, 8), squared distance 68.
        assert_eq!(batches.transparent.len(), 2);
        match &batches.transparent[0] {
            TransparentBatch::Box(batch) => {
                assert_eq!(batch.material, Some(11));
                assert_eq!(batch.instances[0].center, [0.0, 0.0, 9.0]);
                assert_rotation_close(batch.instances[0].rotation, q_transparent_box, 1e-6);
            }
            other => panic!("expected transparent box batch, got {other:?}"),
        }
        match &batches.transparent[1] {
            TransparentBatch::Model(batch) => {
                assert_eq!(batch.material, Some(13));
                assert_eq!(batch.model, ModelId(2));
                assert!(batch.skinned);
                assert_eq!(batch.instances[0].center, [2.0, 0.0, 8.0]);
                assert_rotation_close(batch.instances[0].rotation, q_transparent_model, 1e-6);
            }
            other => panic!("expected transparent model batch, got {other:?}"),
        }
    }

    #[test]
    fn rotation_interpolates_previous_and_current_and_normalizes() {
        let q_y90 = quat_axis_angle([0.0, 1.0, 0.0], 90.0);
        let mut view = boxed(10, [0.0, 0.0, 10.0], 0.5);
        view.shape = Some(ShapeView::Box {
            half_m: [1.0, 0.25, 0.5],
        });
        view.prev_rotation = Some([0.0, 0.0, 0.0, 1.0]);
        view.rotation = Some(q_y90);

        let batches_at = |alpha: f32| {
            batch_scene(
                &frame(vec![view], alpha, camera(0.0, 0.0)),
                &HashMap::new(),
                &mut |_| None,
            )
        };
        let halfway = batches_at(0.5);
        let record = halfway.boxes[0].instances[0];
        let expected = quat_axis_angle([0.0, 1.0, 0.0], 45.0);
        assert_rotation_close(record.rotation, expected, 1e-5);
        assert!(
            (record.rotation[1] - 0.382_683_43).abs() < 1e-5,
            "{record:?}"
        );
        assert!(
            (record.rotation[3] - 0.923_879_5).abs() < 1e-5,
            "{record:?}"
        );
        assert_eq!(record.rotation[0], 0.0);
        assert_eq!(record.rotation[2], 0.0);

        // 45° about Y maps local (x, y, z) to (c*x + s*z, y, -s*x + c*z):
        // the centre is unchanged and the corners follow the rotated box.
        let (s, c) = 45.0f32.to_radians().sin_cos();
        let corners = box_corners(&record);
        let centre = mean_corners(&corners);
        for axis in 0..3 {
            assert!(
                (centre[axis] - record.center[axis]).abs() < 1e-5,
                "{centre:?} vs {:?}",
                record.center
            );
        }
        let max_x = corners
            .iter()
            .map(|corner| corner[0])
            .fold(f32::NEG_INFINITY, f32::max);
        let min_z = corners
            .iter()
            .map(|corner| corner[2])
            .fold(f32::INFINITY, f32::min);
        let expected_max_x = record.center[0] + c * 1.0 + s * 0.5;
        let expected_min_z = record.center[2] - s * 1.0 - c * 0.5;
        assert!(
            (max_x - expected_max_x).abs() < 1e-5,
            "{max_x} vs {expected_max_x}"
        );
        assert!(
            (min_z - expected_min_z).abs() < 1e-5,
            "{min_z} vs {expected_min_z}"
        );

        let start = batches_at(0.0);
        assert_rotation_close(
            start.boxes[0].instances[0].rotation,
            IDENTITY_ROTATION,
            1e-6,
        );
        let end = batches_at(1.0);
        assert_rotation_close(end.boxes[0].instances[0].rotation, q_y90, 1e-6);

        // Models (transparent path) interpolate and normalise identically.
        let mut model = instance(20, [0.0, 0.0, 10.0]);
        model.prev_rotation = Some([0.0, 0.0, 0.0, 1.0]);
        model.rotation = Some(q_y90);
        let model_scene = frame(vec![model], 0.5, camera(0.0, 0.0));
        let mut materials = BatchMaterials::default();
        materials.by_asset.insert(
            20,
            BatchMaterial {
                uv_scale: 1.0,
                transparent: true,
            },
        );
        let model_batches = batch_scene_with_materials(&model_scene, &materials, &mut |_| {
            Some(ModelBinding {
                model: ModelId(3),
                skinned: true,
            })
        });
        match &model_batches.transparent[0] {
            TransparentBatch::Model(batch) => {
                assert_rotation_close(batch.instances[0].rotation, expected, 1e-5);
            }
            other => panic!("expected transparent model batch, got {other:?}"),
        }
    }

    #[test]
    fn non_finite_or_degenerate_rotations_fall_back_to_identity() {
        let batches_for = |rotation: Option<[f32; 4]>, prev: Option<[f32; 4]>, alpha: f32| {
            let mut view = boxed(10, [0.0, 0.0, 10.0], 0.5);
            view.rotation = rotation;
            view.prev_rotation = prev;
            batch_scene(
                &frame(vec![view], alpha, camera(0.0, 0.0)),
                &HashMap::new(),
                &mut |_| None,
            )
        };
        for bad in [
            [f32::NAN, 0.0, 0.0, 1.0],
            [0.0, f32::INFINITY, 0.0, 0.0],
            [0.0, 0.0, f32::NEG_INFINITY, 1.0],
            [0.0, 0.0, 0.0, 0.0],
            [0.0, 0.0, 0.0, 1.0e-7],
            [1.0e20, 0.0, 0.0, 0.0],
        ] {
            let batches = batches_for(Some(bad), None, 0.5);
            assert_eq!(
                batches.boxes[0].instances[0].rotation, IDENTITY_ROTATION,
                "rotation {bad:?} must fall back to identity"
            );
        }
        // Finite non-unit quaternions are normalised rather than rejected.
        let batches = batches_for(Some([0.0, 0.0, 0.0, 2.0]), None, 0.5);
        assert_rotation_close(
            batches.boxes[0].instances[0].rotation,
            IDENTITY_ROTATION,
            1e-6,
        );
        let batches = batches_for(Some([0.0, 0.0, 3.0, 4.0]), None, 0.5);
        assert_rotation_close(
            batches.boxes[0].instances[0].rotation,
            [0.0, 0.0, 0.6, 0.8],
            1e-6,
        );
        // A non-finite previous sample poisons the interpolation -> fallback.
        let batches = batches_for(
            Some([0.0, 0.0, 0.0, 1.0]),
            Some([0.0, f32::NAN, 0.0, 1.0]),
            0.5,
        );
        assert_eq!(batches.boxes[0].instances[0].rotation, IDENTITY_ROTATION);

        // Transparent box path uses the same fallback.
        let mut transparent_box = boxed(11, [0.0, 0.0, 8.0], 0.5);
        transparent_box.rotation = Some([0.0, 0.0, 0.0, 0.0]);
        let mut materials = BatchMaterials::default();
        materials.by_asset.insert(
            11,
            BatchMaterial {
                uv_scale: 1.0,
                transparent: true,
            },
        );
        let transparent_box_batches = batch_scene_with_materials(
            &frame(vec![transparent_box], 0.5, camera(0.0, 0.0)),
            &materials,
            &mut |_| None,
        );
        match &transparent_box_batches.transparent[0] {
            TransparentBatch::Box(batch) => {
                assert_eq!(batch.instances[0].rotation, IDENTITY_ROTATION);
            }
            other => panic!("expected transparent box batch, got {other:?}"),
        }

        // Opaque and transparent model paths too.
        let mut broken_model = instance(20, [0.0, 0.0, 10.0]);
        broken_model.rotation = Some([f32::NAN; 4]);
        let model_scene = frame(vec![broken_model], 0.5, camera(0.0, 0.0));
        let opaque_model = batch_scene(&model_scene, &HashMap::new(), &mut |_| {
            Some(ModelBinding {
                model: ModelId(1),
                skinned: false,
            })
        });
        assert_eq!(
            opaque_model.models[0].instances[0].rotation,
            IDENTITY_ROTATION
        );
        let mut model_materials = BatchMaterials::default();
        model_materials.by_asset.insert(
            20,
            BatchMaterial {
                uv_scale: 1.0,
                transparent: true,
            },
        );
        let transparent_model =
            batch_scene_with_materials(&model_scene, &model_materials, &mut |_| {
                Some(ModelBinding {
                    model: ModelId(1),
                    skinned: true,
                })
            });
        match &transparent_model.transparent[0] {
            TransparentBatch::Model(batch) => {
                assert_eq!(batch.instances[0].rotation, IDENTITY_ROTATION);
            }
            other => panic!("expected transparent model batch, got {other:?}"),
        }
    }

    #[test]
    fn frame_hash_covers_instance_rotation_for_boxes_and_models() {
        let scene = frame(
            vec![boxed(10, [0.0, 0.0, 10.0], 0.5)],
            1.0,
            camera(0.0, 0.0),
        );
        let cam = scene.snapshot.camera;
        let csm = csm_data(&cam, 64.0 / 64.0, [0.0; 3]);
        let hash = |batches: &SceneBatches| {
            hash_with(
                batches,
                [0.0; 3],
                &csm,
                true,
                PostFxSettings::default(),
                0.0,
                &[],
                &[],
                None,
                &[],
            )
        };
        let q = quat_axis_angle([0.0, 0.0, 1.0], 90.0);

        // Opaque box.
        let box_batches = batch_scene(&scene, &HashMap::new(), &mut |_| None);
        let base = hash(&box_batches);
        assert_eq!(base, hash(&box_batches));
        let mut rotated_box = box_batches.clone();
        rotated_box.boxes[0].instances[0].rotation = q;
        assert_ne!(base, hash(&rotated_box), "opaque box rotation participates");

        // Opaque model.
        let model_batches = batch_scene(&scene, &HashMap::new(), &mut |_| {
            Some(ModelBinding {
                model: ModelId(2),
                skinned: false,
            })
        });
        let model_base = hash(&model_batches);
        assert_eq!(model_base, hash(&model_batches));
        let mut rotated_model = model_batches.clone();
        rotated_model.models[0].instances[0].rotation = q;
        assert_ne!(
            model_base,
            hash(&rotated_model),
            "opaque model rotation participates"
        );

        // Transparent box and transparent model.
        let mut materials = BatchMaterials::default();
        materials.by_asset.insert(
            10,
            BatchMaterial {
                uv_scale: 1.0,
                transparent: true,
            },
        );
        let transparent_box_batches = batch_scene_with_materials(&scene, &materials, &mut |_| None);
        let transparent_base = hash(&transparent_box_batches);
        let mut rotated_transparent_box = transparent_box_batches.clone();
        match &mut rotated_transparent_box.transparent[0] {
            TransparentBatch::Box(batch) => batch.instances[0].rotation = q,
            other => panic!("expected transparent box batch, got {other:?}"),
        }
        assert_ne!(
            transparent_base,
            hash(&rotated_transparent_box),
            "transparent box rotation participates"
        );

        let transparent_model_batches = batch_scene_with_materials(&scene, &materials, &mut |_| {
            Some(ModelBinding {
                model: ModelId(2),
                skinned: true,
            })
        });
        let transparent_model_base = hash(&transparent_model_batches);
        let mut rotated_transparent_model = transparent_model_batches.clone();
        match &mut rotated_transparent_model.transparent[0] {
            TransparentBatch::Model(batch) => batch.instances[0].rotation = q,
            other => panic!("expected transparent model batch, got {other:?}"),
        }
        assert_ne!(
            transparent_model_base,
            hash(&rotated_transparent_model),
            "transparent model rotation participates"
        );

        // A scene-level rotation reaches the hash through batching as well.
        let mut rotated_scene = scene.clone();
        rotated_scene.snapshot.instances[0].rotation = Some(q);
        let rotated_scene_batches = batch_scene(&rotated_scene, &HashMap::new(), &mut |_| None);
        assert_ne!(base, hash(&rotated_scene_batches));
    }

    #[test]
    fn palette_is_stable_and_separates_floor_from_crystals() {
        let floor = asset_color(1);
        let obstacle = asset_color(2);
        let default = asset_color(0);
        let crystal = asset_color(10);
        assert_ne!(floor, obstacle);
        assert_ne!(floor, crystal);
        assert!(floor[2] > floor[0], "floor should be grey-blue: {floor:?}");
        assert!(default.iter().all(|value| *value > 0.7));
        assert_eq!(asset_color(15), asset_color(15));
        assert_ne!(asset_color(10), asset_color(11));
        let unknown = asset_color(777);
        assert_eq!(unknown, asset_color(777));
        assert_ne!(unknown, asset_color(778));
        assert!(unknown.iter().all(|value| (0.25..=0.95).contains(value)));
    }

    #[test]
    fn degenerate_shapes_clamp_or_skip() {
        let zero = batch_scene(
            &frame(
                vec![boxed(10, [0.0, 0.0, 10.0], 0.0)],
                1.0,
                camera(0.0, 0.0),
            ),
            &HashMap::new(),
            &mut |_| None,
        );
        assert_eq!(zero.boxes.len(), 1);
        let clamped = zero.boxes[0].instances[0].half;
        for half in clamped {
            assert!((half - MIN_HALF_M).abs() < 1e-6, "{clamped:?}");
        }

        let mut negative = boxed(10, [0.0, 0.0, 10.0], 1.0);
        negative.shape = Some(ShapeView::Box {
            half_m: [0.0, -2.0, 0.0],
        });
        let negative_batches = batch_scene(
            &frame(vec![negative], 1.0, camera(0.0, 0.0)),
            &HashMap::new(),
            &mut |_| None,
        );
        let negative_half = negative_batches.boxes[0].instances[0].half;
        for half in negative_half {
            assert!((half - MIN_HALF_M).abs() < 1e-6, "{negative_half:?}");
        }

        let mut capsule = instance(10, [0.0, 0.0, 10.0]);
        capsule.shape = Some(ShapeView::Capsule {
            radius_m: 1.0,
            half_height_m: 2.0,
        });
        let capsule_batches = batch_scene(
            &frame(vec![capsule], 1.0, camera(0.0, 0.0)),
            &HashMap::new(),
            &mut |_| None,
        );
        let capsule_half = capsule_batches.boxes[0].instances[0].half;
        assert_eq!(capsule_half, [1.0, 3.0, 1.0]);

        let mut nan_centre = boxed(10, [f32::NAN, 0.0, 10.0], 0.5);
        assert!(
            batch_scene(
                &frame(vec![nan_centre], 1.0, camera(0.0, 0.0)),
                &HashMap::new(),
                &mut |_| None,
            )
            .is_empty()
        );
        nan_centre.transform_m = [0.0, 0.0, 10.0];
        nan_centre.shape = Some(ShapeView::Box {
            half_m: [f32::INFINITY, 1.0, 1.0],
        });
        assert!(
            batch_scene(
                &frame(vec![nan_centre], 1.0, camera(0.0, 0.0)),
                &HashMap::new(),
                &mut |_| None,
            )
            .is_empty()
        );

        let mut tiny_capsule = instance(3, [1.0, 2.0, 9.0]);
        tiny_capsule.shape = Some(ShapeView::Capsule {
            radius_m: 0.0,
            half_height_m: 0.0,
        });
        let tiny = batch_scene(
            &frame(vec![tiny_capsule], 1.0, camera(0.0, 0.0)),
            &HashMap::new(),
            &mut |_| None,
        );
        let tiny_half = tiny.boxes[0].instances[0].half;
        assert!(tiny_half.iter().all(|value| value.is_finite()));
        for half in tiny_half {
            assert!((half - MIN_HALF_M).abs() < 1e-6, "{tiny_half:?}");
        }
    }

    #[test]
    fn unit_cube_mesh_has_24_vertices_and_36_indices_with_unit_face_uvs() {
        let (vertices, indices) = unit_cube_mesh();
        assert_eq!(vertices.len(), 24);
        assert_eq!(indices.len(), 36);
        assert_eq!(indices.len(), 6 * 6);
        for (face, (corners, normal, u_axis, v_axis)) in FACES.iter().enumerate() {
            let chunk = &vertices[face * 4..face * 4 + 4];
            for (local, vertex) in chunk.iter().enumerate() {
                assert_eq!(vertex.pos, corners[local], "face {face} corner {local}");
                assert_eq!(vertex.normal, *normal);
                assert_eq!(
                    [vertex.tangent[0], vertex.tangent[1], vertex.tangent[2]],
                    *u_axis,
                    "face {face} tangent must follow the UV +U axis"
                );
                assert_eq!(vertex.tangent[3], 1.0, "face {face} tangent handedness");
                let bitangent = cross3(*normal, *u_axis);
                for axis in 0..3 {
                    assert!(
                        (bitangent[axis] * vertex.tangent[3] - v_axis[axis]).abs() < 1e-6,
                        "face {face}: bitangent {bitangent:?} vs v_axis {v_axis:?}"
                    );
                }
                assert!(
                    vertex
                        .pos
                        .iter()
                        .all(|value| *value == -1.0 || *value == 1.0)
                );
                assert!(vertex.uv[0] == 0.0 || vertex.uv[0] == 1.0);
                assert!(vertex.uv[1] == 0.0 || vertex.uv[1] == 1.0);
            }
            let mut combos = Vec::new();
            for vertex in chunk {
                if !combos.contains(&vertex.uv) {
                    combos.push(vertex.uv);
                }
            }
            assert_eq!(
                combos.len(),
                4,
                "face {face} must have 4 distinct UV corners"
            );
            let base = (face * 4) as u32;
            assert_eq!(
                &indices[face * 6..face * 6 + 6],
                &[base, base + 1, base + 2, base, base + 2, base + 3]
            );
            // Right-hand rule of the first triangle points along the outward
            // normal (same corner order/winding as the old expanded box).
            let edge_a = [
                corners[1][0] - corners[0][0],
                corners[1][1] - corners[0][1],
                corners[1][2] - corners[0][2],
            ];
            let edge_b = [
                corners[2][0] - corners[0][0],
                corners[2][1] - corners[0][1],
                corners[2][2] - corners[0][2],
            ];
            let cross = cross3(edge_a, edge_b);
            let dot = dot3(cross, *normal);
            assert!(
                dot > 0.0,
                "face {face}: cross {cross:?} vs normal {normal:?}"
            );
        }
    }

    #[test]
    fn instance_and_vertex_gpu_structs_have_expected_pod_layout() {
        assert_eq!(std::mem::size_of::<CubeVertex>(), 48);
        assert_eq!(std::mem::size_of::<BoxInstance>(), 56);
        assert_eq!(std::mem::size_of::<ModelInstance>(), 80);
        assert_eq!(std::mem::size_of::<ModelVertexGpu>(), 72);
        assert_eq!(std::mem::align_of::<BoxInstance>(), 4);
        assert_eq!(std::mem::align_of::<ModelInstance>(), 4);
        assert_eq!(std::mem::align_of::<ModelVertexGpu>(), 4);
        // Fields sit at the offsets advertised by the vertex attribute tables:
        // BoxInstance center 0, half 12, tint 24, rotation 40;
        // ModelInstance center 0, tint 12, rotation 28;
        // ModelVertexGpu joints 32, weights 40, tangent 56; CubeVertex tangent 32.
        assert_eq!(std::mem::offset_of!(BoxInstance, center), 0);
        assert_eq!(std::mem::offset_of!(BoxInstance, half), 12);
        assert_eq!(std::mem::offset_of!(BoxInstance, tint), 24);
        assert_eq!(std::mem::offset_of!(BoxInstance, rotation), 40);
        assert_eq!(std::mem::offset_of!(ModelInstance, center), 0);
        assert_eq!(std::mem::offset_of!(ModelInstance, tint), 12);
        assert_eq!(std::mem::offset_of!(ModelInstance, rotation), 28);
        assert_eq!(std::mem::offset_of!(ModelInstance, scale), 44);
        assert_eq!(std::mem::offset_of!(ModelVertexGpu, joints), 32);
        assert_eq!(std::mem::offset_of!(ModelVertexGpu, weights), 40);
        assert_eq!(std::mem::offset_of!(ModelVertexGpu, tangent), 56);
        assert_eq!(std::mem::offset_of!(CubeVertex, tangent), 32);

        let box_instance = BoxInstance {
            center: [1.0, 2.0, 3.0],
            half: [4.0, 5.0, 6.0],
            tint: [0.1, 0.2, 0.3, 1.0],
            rotation: [0.0, 0.6, 0.0, 0.8],
        };
        let bytes: &[u8] = bytemuck::bytes_of(&box_instance);
        assert_eq!(bytes.len(), 56);
        assert_eq!(&bytes[40..44], &0.0f32.to_le_bytes());
        assert_eq!(&bytes[44..48], &0.6f32.to_le_bytes());
        assert_eq!(&bytes[48..52], &0.0f32.to_le_bytes());
        assert_eq!(&bytes[52..56], &0.8f32.to_le_bytes());
        let restored: BoxInstance = bytemuck::pod_read_unaligned::<BoxInstance>(bytes);
        assert_eq!(restored, box_instance);

        let model_instance = ModelInstance {
            center: [1.0, 2.0, 3.0],
            tint: [0.1, 0.2, 0.3, 1.0],
            rotation: [0.5, 0.5, 0.5, 0.5],
            scale: 1.5,
            pose_times: [0.25, 1.75, 2.5, 0.25],
            pose_weights: [0.5, 0.25, 0.25, 0.0],
        };
        assert_eq!(std::mem::offset_of!(ModelInstance, pose_times), 48);
        assert_eq!(std::mem::offset_of!(ModelInstance, pose_weights), 64);
        let bytes: &[u8] = bytemuck::bytes_of(&model_instance);
        assert_eq!(bytes.len(), 80);
        assert_eq!(&bytes[12..16], &0.1f32.to_le_bytes());
        assert_eq!(&bytes[28..32], &0.5f32.to_le_bytes());
        assert_eq!(&bytes[32..36], &0.5f32.to_le_bytes());
        assert_eq!(&bytes[36..40], &0.5f32.to_le_bytes());
        assert_eq!(&bytes[40..44], &0.5f32.to_le_bytes());
        assert_eq!(&bytes[44..48], &1.5f32.to_le_bytes());
        assert_eq!(&bytes[48..52], &0.25f32.to_le_bytes());
        assert_eq!(&bytes[52..56], &1.75f32.to_le_bytes());
        assert_eq!(&bytes[56..60], &2.5f32.to_le_bytes());
        assert_eq!(&bytes[60..64], &0.25f32.to_le_bytes());
        assert_eq!(&bytes[64..68], &0.5f32.to_le_bytes());
        assert_eq!(&bytes[68..72], &0.25f32.to_le_bytes());
        assert_eq!(&bytes[72..76], &0.25f32.to_le_bytes());
        assert_eq!(&bytes[76..80], &0.0f32.to_le_bytes());
        let restored: ModelInstance = bytemuck::pod_read_unaligned::<ModelInstance>(bytes);
        assert_eq!(restored, model_instance);

        let model_vertex = ModelVertexGpu {
            pos: [1.0, 2.0, 3.0],
            normal: [0.0, 1.0, 0.0],
            uv: [0.25, 0.75],
            joints: [1, 2, 3, 4],
            weights: [0.25; 4],
            tangent: [1.0, 0.0, 0.0, -1.0],
        };
        let bytes = bytemuck::bytes_of(&model_vertex);
        assert_eq!(bytes.len(), 72);
        assert_eq!(&bytes[32..40], &[1, 0, 2, 0, 3, 0, 4, 0]);
        assert_eq!(&bytes[40..44], &0.25f32.to_le_bytes());
        assert_eq!(&bytes[56..60], &1.0f32.to_le_bytes());
        assert_eq!(&bytes[68..72], &(-1.0f32).to_le_bytes());
    }

    #[test]
    fn model_vertex_gpu_sanitises_non_finite_fields() {
        let clean = ModelVertex {
            position: [1.0, 2.0, 3.0],
            normal: [0.0, 0.0, 1.0],
            uv: [0.5, 0.25],
            joints: [1, 2, 3, 4],
            weights: [0.5, 0.5, 0.0, 0.0],
        };
        let packed = ModelVertexGpu::from_rest(&clean, [1.0, 0.0, 0.0, -1.0]);
        assert_eq!(packed.pos, clean.position);
        assert_eq!(packed.normal, clean.normal);
        assert_eq!(packed.uv, clean.uv);
        assert_eq!(packed.joints, clean.joints);
        assert_eq!(packed.weights, clean.weights);
        assert_eq!(packed.tangent, [1.0, 0.0, 0.0, -1.0]);

        let broken = ModelVertex {
            position: [f32::NAN, 1.5, f32::INFINITY],
            normal: [f32::NAN, 0.0, 1.0],
            uv: [f32::INFINITY, 0.75],
            joints: [7, 0, 0, 0],
            weights: [1.0, f32::NAN, 0.0, 0.0],
        };
        let packed = ModelVertexGpu::from_rest(&broken, [f32::NAN, 0.0, 1.0, -2.0]);
        assert_eq!(packed.pos, [0.0, 1.5, 0.0]);
        assert_eq!(packed.normal, [0.0, 1.0, 0.0]);
        assert_eq!(packed.uv, [0.0, 0.75]);
        assert_eq!(packed.joints, [7, 0, 0, 0]);
        assert_eq!(packed.weights, [0.0; 4]);
        assert_eq!(packed.tangent, [1.0, 0.0, 0.0, 1.0]);
        // Non-unit but finite tangents are normalised, handedness kept.
        let scaled = ModelVertexGpu::from_rest(&clean, [0.0, 3.0, 4.0, -0.25]);
        assert_eq!(scaled.tangent[0], 0.0);
        assert!((scaled.tangent[1] - 0.6).abs() < 1e-6);
        assert!((scaled.tangent[2] - 0.8).abs() < 1e-6);
        assert_eq!(scaled.tangent[3], -1.0);
    }

    #[test]
    fn hud_pixels_map_to_ndc_and_keep_alpha() {
        assert_eq!(ui_pixel_to_ndc([0.0, 0.0], 800, 600), [-1.0, 1.0]);
        assert_eq!(ui_pixel_to_ndc([800.0, 600.0], 800, 600), [1.0, -1.0]);
        assert_eq!(ui_pixel_to_ndc([400.0, 300.0], 800, 600), [0.0, 0.0]);

        let color = [0.1, 0.2, 0.3, 0.4];
        let mut canvas = UiCanvas::new(100, 50);
        canvas.rect([0.0, 0.0, 10.0, 10.0], color);
        let converted = build_ui_vertices(canvas.vertices(), 100, 50);
        assert_eq!(converted.len(), 6);
        assert_eq!(converted[0].pos, [-1.0, 1.0]);
        for vertex in &converted {
            assert_eq!(vertex.color, color);
            assert!((-1.0..=1.0).contains(&vertex.pos[0]));
            assert!((-1.0..=1.0).contains(&vertex.pos[1]));
        }
    }

    #[test]
    fn hits_clip_to_the_viewport() {
        let scene = frame(vec![], 1.0, camera(0.0, 0.0));
        let hits = hits_for(&scene, 16, 12);
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].rect, [4.0, 4.0, 12.0, 8.0]);

        let mut empty = scene.clone();
        empty.ui.clear();
        assert!(hits_for(&empty, 16, 12).is_empty());

        let mut offscreen = scene.clone();
        offscreen.ui[0].rect = [-50.0, -50.0, 4.0, 4.0];
        assert!(hits_for(&offscreen, 16, 12).is_empty());
    }

    #[test]
    fn hash_covers_ui_vertices() {
        let scene = frame(
            vec![boxed(10, [0.0, 0.0, 10.0], 0.5)],
            1.0,
            camera(0.0, 0.0),
        );
        let batches = batch_scene(&scene, &HashMap::new(), &mut |_| None);
        let csm = csm_data(&scene.snapshot.camera, 64.0 / 64.0, [0.0; 3]);
        let none = hash_with(
            &batches,
            [0.0; 3],
            &csm,
            true,
            PostFxSettings::default(),
            0.0,
            &[],
            &[],
            None,
            &[],
        );
        let ui = build_ui_vertices(
            &[UiVertex {
                pos: [4.0, 4.0],
                color: [1.0, 1.0, 1.0, 1.0],
            }],
            64,
            64,
        );
        let with_ui = hash_with(
            &batches,
            [0.0; 3],
            &csm,
            true,
            PostFxSettings::default(),
            0.0,
            &ui,
            &[],
            None,
            &[],
        );
        assert_ne!(none, with_ui);
        assert_ne!(
            with_ui,
            hash_with(
                &batches,
                [0.0; 3],
                &csm,
                true,
                PostFxSettings::default(),
                0.0,
                &[],
                &[],
                None,
                &[],
            )
        );
    }

    #[test]
    fn glyph_vertices_map_to_ndc_and_keep_uv_and_color() {
        let color = [0.2, 0.4, 0.6, 0.8];
        let vertices = [
            GlyphVertex {
                pos: [0.0, 0.0],
                uv: [0.0, 0.0],
                color,
            },
            GlyphVertex {
                pos: [100.0, 50.0],
                uv: [0.25, 0.75],
                color: [1.0, 0.5, 0.25, 1.0],
            },
            GlyphVertex {
                pos: [50.0, 25.0],
                uv: [1.0, 1.0],
                color: [0.0; 4],
            },
        ];
        let converted = build_glyph_vertices(&vertices, 100, 50);
        assert_eq!(converted.len(), 3);
        assert_eq!(converted[0].pos, [-1.0, 1.0]);
        assert_eq!(converted[1].pos, [1.0, -1.0]);
        assert!(converted[2].pos[0].abs() < 1e-6 && converted[2].pos[1].abs() < 1e-6);
        assert_eq!(converted[0].uv, [0.0, 0.0]);
        assert_eq!(converted[1].uv, [0.25, 0.75]);
        assert_eq!(converted[2].uv, [1.0, 1.0]);
        assert_eq!(converted[0].color, color);
        assert_eq!(converted[1].color, [1.0, 0.5, 0.25, 1.0]);
        assert!(build_glyph_vertices(&[], 100, 50).is_empty());
        // Zero-sized viewports clamp to one pixel like the flat HUD path.
        let clamped = build_glyph_vertices(&vertices[..1], 0, 0);
        assert_eq!(clamped[0].pos, [-1.0, 1.0]);
    }

    #[test]
    fn glyph_atlas_key_tracks_size_version_and_pixels() {
        let page = |width: u32, height: u32, version: u64, r8: &[u8]| UiAtlasPage {
            width,
            height,
            r8: r8.to_vec(),
            version,
        };
        let pixels = [0u8, 1, 2, 3, 4, 5, 6, 255];
        let base = GlyphAtlasKey::new(&page(4, 2, 1, &pixels));
        assert_eq!(base, GlyphAtlasKey::new(&page(4, 2, 1, &pixels)));
        assert_ne!(base, GlyphAtlasKey::new(&page(4, 2, 2, &pixels)));
        let mut changed = pixels;
        changed[7] = 254;
        assert_ne!(base, GlyphAtlasKey::new(&page(4, 2, 1, &changed)));
        assert_ne!(base, GlyphAtlasKey::new(&page(2, 4, 1, &pixels)));
        let mut longer = pixels.to_vec();
        longer.push(0);
        assert_ne!(base, GlyphAtlasKey::new(&page(4, 2, 1, &longer)));
    }

    #[test]
    fn frame_hash_covers_glyph_vertices_and_atlas() {
        let scene = frame(
            vec![boxed(10, [0.0, 0.0, 10.0], 0.5)],
            1.0,
            camera(0.0, 0.0),
        );
        let batches = batch_scene(&scene, &HashMap::new(), &mut |_| None);
        let csm = csm_data(&scene.snapshot.camera, 320.0 / 200.0, [0.0; 3]);
        let page = |version: u64, pixel: u8| UiAtlasPage {
            width: 2,
            height: 2,
            r8: vec![0, pixel, 128, 255],
            version,
        };
        let atlas = GlyphAtlasKey::new(&page(1, 64));
        let glyph = |pos: [f32; 2], uv: [f32; 2], color: [f32; 4]| GlyphVertex { pos, uv, color };
        let hash = |glyphs: &[UiGlyphVertexGpu], atlas: Option<GlyphAtlasKey>| {
            hash_with(
                &batches,
                [0.0; 3],
                &csm,
                true,
                PostFxSettings::default(),
                0.0,
                &[],
                glyphs,
                atlas,
                &[],
            )
        };
        let vertices = build_glyph_vertices(
            &[glyph([0.0, 0.0], [0.0, 0.0], [1.0, 1.0, 1.0, 1.0])],
            320,
            200,
        );
        let base = hash(&[], None);
        assert_eq!(base, hash(&[], None));
        assert_ne!(base, hash(&vertices, None), "glyph vertices participate");
        assert_ne!(base, hash(&[], Some(atlas)), "atlas identity participates");
        assert_ne!(hash(&vertices, Some(atlas)), hash(&vertices, None));
        let same_atlas = GlyphAtlasKey::new(&page(1, 64));
        assert_eq!(
            hash(&vertices, Some(atlas)),
            hash(&vertices, Some(same_atlas))
        );
        assert_ne!(
            hash(&vertices, Some(atlas)),
            hash(&vertices, Some(GlyphAtlasKey::new(&page(2, 64))))
        );
        assert_ne!(
            hash(&vertices, Some(atlas)),
            hash(&vertices, Some(GlyphAtlasKey::new(&page(1, 65))))
        );
        let moved = build_glyph_vertices(
            &[glyph([4.0, 0.0], [0.0, 0.0], [1.0, 1.0, 1.0, 1.0])],
            320,
            200,
        );
        let reuv = build_glyph_vertices(
            &[glyph([0.0, 0.0], [0.5, 0.0], [1.0, 1.0, 1.0, 1.0])],
            320,
            200,
        );
        let recolored = build_glyph_vertices(
            &[glyph([0.0, 0.0], [0.0, 0.0], [1.0, 1.0, 1.0, 0.5])],
            320,
            200,
        );
        for variant in [&moved, &reuv, &recolored] {
            assert_ne!(hash(&vertices, Some(atlas)), hash(variant, Some(atlas)));
        }
    }

    #[test]
    fn materials_select_batches_and_tint_only_unmaterialed_instances() {
        let scene = frame(
            vec![
                boxed(10, [0.0, 0.0, 10.0], 0.5),
                boxed(12, [1.0, 0.0, 10.0], 0.5),
                boxed(77, [2.0, 0.0, 10.0], 0.5),
                boxed(10, [3.0, 0.0, 10.0], 0.5),
            ],
            1.0,
            camera(0.0, 0.0),
        );
        let mut uv_scales = HashMap::new();
        uv_scales.insert(10u64, 2.0);
        uv_scales.insert(12u64, 3.0);
        let batches = batch_scene(&scene, &uv_scales, &mut |_asset| None);
        assert!(batches.models.is_empty());
        assert_eq!(batches.boxes.len(), 3, "material/default grouping");
        assert_eq!(batches.boxes[0].material, Some(10));
        assert_eq!(batches.boxes[0].instances.len(), 2);
        assert!(
            batches.boxes[0]
                .instances
                .iter()
                .all(|instance| instance.tint == [1.0; 4])
        );
        assert_eq!(batches.boxes[0].instances[0].center, [0.0, 0.0, 10.0]);
        assert_eq!(batches.boxes[0].instances[1].center, [3.0, 0.0, 10.0]);
        assert_eq!(batches.boxes[1].material, Some(12));
        assert_eq!(batches.boxes[1].instances.len(), 1);
        assert_eq!(batches.boxes[1].instances[0].tint, [1.0; 4]);
        assert_eq!(batches.boxes[2].material, None);
        assert_eq!(batches.boxes[2].instances.len(), 1);
        let palette = asset_color(77);
        assert_eq!(
            batches.boxes[2].instances[0].tint,
            [palette[0], palette[1], palette[2], 1.0]
        );
        assert_eq!(batches.boxes[2].instances[0].half, [0.5; 3]);
    }

    #[test]
    fn model_batches_follow_material_selection_and_lookup_once_per_asset() {
        let boxed_10 = boxed(10, [0.0, 0.0, 10.0], 0.5);
        let mut capsule_10 = instance(10, [5.0, 0.0, 10.0]);
        capsule_10.shape = Some(ShapeView::Capsule {
            radius_m: 1.0,
            half_height_m: 2.0,
        });
        let scene = frame(
            vec![
                boxed_10,
                capsule_10,
                instance(20, [7.0, 0.0, 10.0]),
                boxed(12, [1.0, 0.0, 10.0], 0.5),
                instance(88, [3.0, 0.0, 10.0]),
            ],
            1.0,
            camera(0.0, 0.0),
        );
        // Asset 10 has a material entry and a skinned model; asset 20 has only
        // a static model; assets 12 and 88 have neither.
        let mut uv_scales = HashMap::new();
        uv_scales.insert(10u64, 2.0);
        let mut calls = Vec::new();
        let mut source = |asset: u64| -> Option<ModelBinding> {
            calls.push(asset);
            match asset {
                10 => Some(ModelBinding {
                    model: ModelId(1),
                    skinned: true,
                }),
                20 => Some(ModelBinding {
                    model: ModelId(2),
                    skinned: false,
                }),
                _ => None,
            }
        };
        let batches = batch_scene(&scene, &uv_scales, &mut source);
        assert_eq!(
            calls,
            vec![10, 20, 12, 88],
            "each asset is looked up once per frame, in first-appearance order"
        );
        assert_eq!(batches.models.len(), 2);
        assert_eq!(batches.boxes.len(), 1);

        let first = &batches.models[0];
        assert_eq!(first.material, Some(10));
        assert_eq!(first.model, ModelId(1));
        assert!(first.skinned);
        assert_eq!(first.instances.len(), 2, "both asset-10 instances merge");
        assert_eq!(first.instances[0].center, [0.0, 0.0, 10.0]);
        assert_eq!(first.instances[1].center, [5.0, 0.0, 10.0]);
        assert!(
            first.instances.iter().all(|i| i.tint == [1.0; 4]),
            "model instances keep a white tint"
        );

        let second = &batches.models[1];
        assert_eq!(second.material, None, "model without a material entry");
        assert_eq!(second.model, ModelId(2));
        assert!(!second.skinned);
        assert_eq!(second.instances.len(), 1);
        assert_eq!(second.instances[0].center, [7.0, 0.0, 10.0]);
        assert_eq!(second.instances[0].tint, [1.0; 4]);

        // The materialless box instances fall back to tinted unit-cube records
        // (shapes: asset 12 box 0.5 m, asset 88 legacy 0.5 m default).
        let default_boxes = &batches.boxes[0];
        assert_eq!(default_boxes.material, None);
        assert_eq!(default_boxes.instances.len(), 2);
        assert_eq!(default_boxes.instances[0].center, [1.0, 0.0, 10.0]);
        assert_eq!(default_boxes.instances[0].half, [0.5; 3]);
        let palette_12 = asset_color(12);
        assert_eq!(
            default_boxes.instances[0].tint,
            [palette_12[0], palette_12[1], palette_12[2], 1.0]
        );
        assert_eq!(default_boxes.instances[1].center, [3.0, 0.0, 10.0]);
        assert_eq!(default_boxes.instances[1].half, [0.5; 3]);
        let palette_88 = asset_color(88);
        assert_eq!(
            default_boxes.instances[1].tint,
            [palette_88[0], palette_88[1], palette_88[2], 1.0]
        );
    }

    #[test]
    fn model_batches_merge_same_model_and_split_by_material() {
        let scene = frame(
            vec![
                boxed(10, [0.0, 0.0, 10.0], 0.5),
                boxed(11, [1.0, 0.0, 10.0], 0.5),
                boxed(10, [2.0, 0.0, 10.0], 0.5),
                boxed(12, [3.0, 0.0, 10.0], 0.5),
                boxed(13, [4.0, 0.0, 10.0], 0.5),
            ],
            1.0,
            camera(0.0, 0.0),
        );
        let mut uv_scales = HashMap::new();
        uv_scales.insert(10u64, 1.0);
        uv_scales.insert(12u64, 1.0);
        let mut source = |asset: u64| -> Option<ModelBinding> {
            match asset {
                10 | 11 => Some(ModelBinding {
                    model: ModelId(7),
                    skinned: true,
                }),
                12 | 13 => Some(ModelBinding {
                    model: ModelId(8),
                    skinned: false,
                }),
                _ => None,
            }
        };
        let batches = batch_scene(&scene, &uv_scales, &mut source);
        assert!(batches.boxes.is_empty());
        assert_eq!(batches.models.len(), 4);
        type BatchSummary = (Option<u64>, ModelId, bool, usize, [f32; 3]);
        let summary: Vec<BatchSummary> = batches
            .models
            .iter()
            .map(|batch| {
                (
                    batch.material,
                    batch.model,
                    batch.skinned,
                    batch.instances.len(),
                    batch.instances[0].center,
                )
            })
            .collect();
        assert_eq!(
            summary,
            vec![
                (Some(10), ModelId(7), true, 2, [0.0, 0.0, 10.0]),
                (None, ModelId(7), true, 1, [1.0, 0.0, 10.0]),
                (Some(12), ModelId(8), false, 1, [3.0, 0.0, 10.0]),
                (None, ModelId(8), false, 1, [4.0, 0.0, 10.0]),
            ]
        );
        // Same model + same material merges even across non-adjacent instances.
        assert_eq!(batches.models[0].instances[1].center, [2.0, 0.0, 10.0]);
    }

    /// Minimal single-triangle glTF 2.0 document (POSITION, TEXCOORD_0 and
    /// indices only) and its binary buffer, matching the `lssmj-assets` model
    /// importer.
    fn triangle_gltf_fixture() -> (String, Vec<u8>) {
        let json = r#"{
            "asset": {"version": "2.0"},
            "scene": 0,
            "scenes": [{"nodes": [0]}],
            "nodes": [{"mesh": 0}],
            "meshes": [{"primitives": [{"attributes": {"POSITION": 0, "TEXCOORD_0": 1}, "indices": 2, "mode": 4}]}],
            "buffers": [{"byteLength": 66}],
            "bufferViews": [
                {"buffer": 0, "byteOffset": 0, "byteLength": 36},
                {"buffer": 0, "byteOffset": 36, "byteLength": 24},
                {"buffer": 0, "byteOffset": 60, "byteLength": 6}
            ],
            "accessors": [
                {"bufferView": 0, "componentType": 5126, "count": 3, "type": "VEC3"},
                {"bufferView": 1, "componentType": 5126, "count": 3, "type": "VEC2"},
                {"bufferView": 2, "componentType": 5123, "count": 3, "type": "SCALAR"}
            ]
        }"#;
        let mut buffer = Vec::new();
        for position in [[-1.0f32, -1.0, 0.0], [-1.0, 1.0, 0.0], [1.0, 1.0, 0.0]] {
            for value in position {
                buffer.extend_from_slice(&value.to_le_bytes());
            }
        }
        for uv in [[0.0f32, 0.0], [0.0, 1.0], [1.0, 1.0]] {
            for value in uv {
                buffer.extend_from_slice(&value.to_le_bytes());
            }
        }
        for index in [0u16, 1, 2] {
            buffer.extend_from_slice(&index.to_le_bytes());
        }
        (json.to_owned(), buffer)
    }

    #[test]
    fn asset_library_models_replace_boxes_in_batch_scene() {
        let (json, buffer) = triangle_gltf_fixture();
        let model = lssmj_assets::ModelAsset::from_gltf_json(json.as_bytes(), &[&buffer])
            .expect("triangle glTF builds a model");
        assert!(!model.is_skinned());
        let mut assets = lssmj_assets::AssetLibrary::new();
        assets
            .models
            .insert(lssmj_assets::ModelId(1), model)
            .expect("model insert");
        assets
            .bind_model(10, lssmj_assets::ModelId(1))
            .expect("bind model");
        assert!(assets.validate().is_ok());
        assert!(assets.model_for_asset(10).is_some());
        assert!(assets.model_for_asset(12).is_none());

        let scene = frame(
            vec![
                boxed(10, [0.0, 0.0, 10.0], 0.5),
                instance(12, [2.0, 0.0, 10.0]),
            ],
            1.0,
            camera(0.0, 0.0),
        );
        let mut uv_scales = HashMap::new();
        uv_scales.insert(10u64, 2.0);
        // The same lookup closure shape the backend submits with.
        let mut model_source = |asset: u64| -> Option<ModelBinding> {
            let model = assets.model_for_asset(asset)?;
            let model_id = assets.model_id_for_asset(asset)?;
            Some(ModelBinding {
                model: model_id,
                skinned: model.is_skinned(),
            })
        };
        let batches = batch_scene(&scene, &uv_scales, &mut model_source);
        assert_eq!(batches.models.len(), 1);
        assert_eq!(batches.boxes.len(), 1);
        assert_eq!(batches.models[0].material, Some(10));
        assert_eq!(batches.models[0].model, lssmj_assets::ModelId(1));
        assert!(!batches.models[0].skinned);
        assert_eq!(
            batches.models[0].instances.len(),
            1,
            "the bound model replaces the box with one instance record"
        );
        assert_eq!(batches.models[0].instances[0].center, [0.0, 0.0, 10.0]);
        assert_eq!(batches.models[0].instances[0].tint, [1.0; 4]);
        assert_eq!(batches.boxes[0].material, None);
        assert_eq!(
            batches.boxes[0].instances.len(),
            1,
            "asset without a model binding keeps the box path"
        );
        assert_eq!(batches.boxes[0].instances[0].center, [2.0, 0.0, 10.0]);
        assert_eq!(batches.boxes[0].instances[0].half, [0.5; 3]);
        let palette = asset_color(12);
        assert_eq!(
            batches.boxes[0].instances[0].tint,
            [palette[0], palette[1], palette[2], 1.0]
        );
    }

    #[test]
    fn empty_or_assetless_scenes_still_batch_boxes() {
        let empty = frame(vec![], 1.0, camera(0.0, 0.0));
        assert!(batch_scene(&empty, &HashMap::new(), &mut |_| None).is_empty());

        let scene = frame(
            vec![boxed(10, [0.0, 0.0, 10.0], 0.5)],
            1.0,
            camera(0.0, 0.0),
        );
        // No model binding at all: every instance is a unit-cube record.
        let batches = batch_scene(&scene, &HashMap::new(), &mut |_| None);
        assert_eq!(batches.models.len(), 0);
        assert_eq!(batches.boxes.len(), 1);
        assert_eq!(batches.boxes[0].material, None);
        assert_eq!(batches.boxes[0].instances.len(), 1);
        assert_eq!(batches.boxes[0].instances[0].half, [0.5; 3]);

        // Material entry without a model still uses the box path with white tint.
        let mut uv_scales = HashMap::new();
        uv_scales.insert(10u64, 4.0);
        let batches = batch_scene(&scene, &uv_scales, &mut |_| None);
        assert_eq!(batches.boxes.len(), 1);
        assert_eq!(batches.boxes[0].material, Some(10));
        assert_eq!(batches.boxes[0].instances[0].tint, [1.0; 4]);
    }

    #[test]
    fn csm_splits_follow_practical_split_formula_and_stay_strictly_increasing() {
        assert!((CSM_LAMBDA - 0.65).abs() < 1e-6);
        assert_eq!(CSM_CASCADE_COUNT, 3);
        assert_eq!(MAX_SHADOW_DISTANCE_M, 80.0);

        // near 0.1 / far 100 → shadow distance capped at 80 m and the first two
        // splits match the practical split formula.
        let splits = CsmSplits::new(0.1, 100.0);
        assert_eq!(splits.shadow_distance, 80.0);
        assert_eq!(splits.splits[2], 80.0);
        let expected = |p: f64| -> f32 {
            let n = 0.1f64;
            let d = 80.0f64;
            let log_split = n * (d / n).powf(p);
            let uni_split = n + (d - n) * p;
            (0.65 * log_split + 0.35 * uni_split) as f32
        };
        assert!(
            (splits.splits[0] - expected(1.0 / 3.0)).abs() < 1e-4,
            "{splits:?}"
        );
        assert!(
            (splits.splits[1] - expected(2.0 / 3.0)).abs() < 1e-4,
            "{splits:?}"
        );
        // Practical split with lambda 0.65 sits between the uniform and log splits.
        let uniform_1 = 0.1 + (80.0 - 0.1) / 3.0;
        let log_1 = 0.1 * (80.0f32 / 0.1).powf(1.0 / 3.0);
        assert!(splits.splits[0] > log_1 && splits.splits[0] < uniform_1);
        assert!(splits.splits[0] >= 0.1);
        assert!(splits.splits[0] < splits.splits[1]);
        assert!(splits.splits[1] < splits.splits[2]);
        assert!(splits.splits[2] >= splits.shadow_distance);
        assert_eq!(
            CsmSplits::for_camera(&camera_full(0.0, 0.0, 60.0, 0.1, 100.0)),
            splits
        );

        // far below the cap is used as the shadow distance.
        let short = CsmSplits::new(0.5, 50.0);
        assert_eq!(short.shadow_distance, 50.0);
        assert_eq!(short.splits[2], 50.0);
        assert!(short.splits[0] >= 0.5 && short.splits[0] < short.splits[1]);
        assert!(short.splits[1] < short.splits[2]);

        // Degenerate near/far pairs stay finite, ordered and above the
        // sanitised near plane.
        for (near_m, far_m) in [
            (0.1f32, 0.1f32),
            (0.1, 0.05),
            (0.0, 100.0),
            (-5.0, 10.0),
            (100.0, 200.0),
            (1.0e6, 1.0e6),
            (f32::NAN, f32::NAN),
            (0.1, f32::INFINITY),
            (f32::NEG_INFINITY, 10.0),
            (0.1, 1.0e12),
        ] {
            let result = CsmSplits::new(near_m, far_m);
            let sanitized_near = if near_m.is_nan() {
                0.1f32
            } else {
                near_m.clamp(MIN_NEAR_M, 1.0e6)
            };
            assert!(
                result
                    .splits
                    .iter()
                    .all(|value| value.is_finite() && *value > 0.0),
                "{near_m}..{far_m}: {:?}",
                result.splits
            );
            assert!(result.shadow_distance.is_finite());
            assert!(
                result.splits[0] >= sanitized_near,
                "{near_m}..{far_m}: {:?} near {sanitized_near}",
                result.splits
            );
            assert!(
                result.splits[0] < result.splits[1] && result.splits[1] < result.splits[2],
                "{near_m}..{far_m}: {:?}",
                result.splits
            );
            assert!(
                result.splits[2] >= result.shadow_distance,
                "{near_m}..{far_m}: {:?}",
                result.splits
            );
            assert_eq!(result.splits[2], result.shadow_distance);
            if near_m.is_finite() && far_m.is_finite() && near_m < MAX_SHADOW_DISTANCE_M {
                assert!(
                    result.shadow_distance <= MAX_SHADOW_DISTANCE_M,
                    "{near_m}..{far_m}: {}",
                    result.shadow_distance
                );
            }
        }
    }

    fn assert_finite_mat4(matrix: &Mat4, label: &str) {
        for row in &matrix.rows {
            assert!(
                row.iter().all(|value| value.is_finite()),
                "{label}: {matrix:?}"
            );
        }
    }

    #[test]
    fn frustum_slice_corners_and_cascade_aabb_cover_the_slice() {
        let cam = camera_full(30.0, -20.0, 60.0, 0.1, 100.0);
        let aspect = 16.0 / 9.0;
        let world = [12.0, -3.0, 45.0];
        let (right, up, forward) = camera_basis(&cam);
        let tan_half = (60.0f32.to_radians() * 0.5).tan();
        let (z_near, z_far) = (5.0f32, 15.0f32);
        let corners = frustum_slice_corners(&cam, aspect, world, z_near, z_far);
        assert_eq!(corners.len(), 8);
        let mut near_count = 0;
        let mut far_count = 0;
        for corner in &corners {
            let offset = [
                corner[0] - world[0],
                corner[1] - world[1],
                corner[2] - world[2],
            ];
            let depth = dot3(forward, offset);
            let lateral = dot3(right, offset);
            let vertical = dot3(up, offset);
            if (depth - z_near).abs() < 1e-3 {
                near_count += 1;
                assert!((lateral.abs() - z_near * tan_half * aspect).abs() < 1e-3);
                assert!((vertical.abs() - z_near * tan_half).abs() < 1e-3);
            } else if (depth - z_far).abs() < 1e-3 {
                far_count += 1;
                assert!((lateral.abs() - z_far * tan_half * aspect).abs() < 1e-3);
                assert!((vertical.abs() - z_far * tan_half).abs() < 1e-3);
            } else {
                panic!("corner depth {depth} outside [{z_near}, {z_far}]");
            }
        }
        assert_eq!(near_count, 4);
        assert_eq!(far_count, 4);

        // World AABB of the cascade covers every slice corner (the slice is
        // padded along view depth and the AABB is padded on every axis).
        let light = build_cascade_light(&cam, aspect, world, z_near, z_far);
        let mut corner_min = [f32::INFINITY; 3];
        let mut corner_max = [f32::NEG_INFINITY; 3];
        for corner in &corners {
            for axis in 0..3 {
                corner_min[axis] = corner_min[axis].min(corner[axis]);
                corner_max[axis] = corner_max[axis].max(corner[axis]);
                assert!(
                    light.world_min[axis] <= corner[axis] && corner[axis] <= light.world_max[axis],
                    "corner {corner:?} outside AABB {:?}..{:?}",
                    light.world_min,
                    light.world_max
                );
            }
        }
        for axis in 0..3 {
            assert!(
                light.world_min[axis] <= corner_min[axis] - CASCADE_MIN_WORLD_PADDING_M + 1e-3,
                "axis {axis}: min {:?} vs corners {:?}",
                light.world_min,
                corner_min
            );
            assert!(
                light.world_max[axis] >= corner_max[axis] + CASCADE_MIN_WORLD_PADDING_M - 1e-3,
                "axis {axis}: max {:?} vs corners {:?}",
                light.world_max,
                corner_max
            );
        }

        // Every slice corner projects inside the cascade's light clip volume.
        assert_finite_mat4(&light.light_vp, "cascade light");
        for corner in &corners {
            let clip = light
                .light_vp
                .mul_vec4([corner[0], corner[1], corner[2], 1.0]);
            assert!(clip[3].abs() > 0.5, "{clip:?}");
            let ndc = [clip[0] / clip[3], clip[1] / clip[3], clip[2] / clip[3]];
            assert!(
                ndc[0] >= -1.0 - 1e-3 && ndc[0] <= 1.0 + 1e-3,
                "{ndc:?} corner {corner:?}"
            );
            assert!(
                ndc[1] >= -1.0 - 1e-3 && ndc[1] <= 1.0 + 1e-3,
                "{ndc:?} corner {corner:?}"
            );
            assert!(
                ndc[2] >= -1e-3 && ndc[2] <= 1.0 + 1e-3,
                "{ndc:?} corner {corner:?}"
            );
        }

        // Light basis: rows 0..2 linear parts are orthonormal light axes and
        // the depth row points away from the light (-LIGHT_DIR_TOWARD).
        let row = |index: usize| {
            [
                light.light_vp.rows[index][0],
                light.light_vp.rows[index][1],
                light.light_vp.rows[index][2],
            ]
        };
        let right_axis = normalize3(row(0));
        let up_axis = normalize3(row(1));
        let forward_axis = normalize3(row(2));
        let toward = normalize3(LIGHT_DIR_TOWARD);
        for (value, target) in forward_axis.iter().zip(toward) {
            assert!((value + target).abs() < 1e-4);
        }
        assert!(dot3(right_axis, up_axis).abs() < 1e-4);
        assert!(dot3(right_axis, forward_axis).abs() < 1e-4);
        assert!(dot3(up_axis, forward_axis).abs() < 1e-4);
        // The light-space basis is identical for every cascade (same light dir).
        let second = build_cascade_light(&cam, aspect, world, 15.0, 30.0);
        let second_axis = normalize3([
            second.light_vp.rows[2][0],
            second.light_vp.rows[2][1],
            second.light_vp.rows[2][2],
        ]);
        for (value, target) in second_axis.iter().zip(forward_axis) {
            assert!((value - target).abs() < 1e-5);
        }
    }

    #[test]
    fn cascade_light_snaps_texels_and_tracks_the_camera_world() {
        let cam = camera_full(15.0, -10.0, 60.0, 0.1, 100.0);
        let aspect = 4.0 / 3.0;
        let light = build_cascade_light(&cam, aspect, [0.0; 3], 0.1, 10.0);
        assert!(light.texel_world_size > 0.0 && light.texel_world_size.is_finite());
        assert!(light.half_extent >= light.texel_world_size);
        assert!(
            (light.texel_world_size - 2.0 * light.half_extent / SHADOW_MAP_SIZE as f32).abs()
                < 1e-6
        );
        // The window centre is an integer multiple of the texel size.
        let snapped = |center: f32, texel: f32| -> bool {
            let units = center / texel;
            (units - units.round()).abs() < 1e-4
        };
        assert!(snapped(light.light_center[0], light.texel_world_size));
        assert!(snapped(light.light_center[1], light.texel_world_size));
        assert!(light.depth_far > light.depth_near);

        // Translating the camera world keeps the slice shape (same texel size),
        // re-snaps the window to the texel grid, and moves the light matrix.
        let moved = build_cascade_light(&cam, aspect, [0.37, -0.21, 0.53], 0.1, 10.0);
        assert!(
            (moved.texel_world_size - light.texel_world_size).abs() < 1e-5,
            "{} vs {}",
            moved.texel_world_size,
            light.texel_world_size
        );
        assert!(snapped(moved.light_center[0], moved.texel_world_size));
        assert!(snapped(moved.light_center[1], moved.texel_world_size));
        assert_ne!(moved.light_vp.rows, light.light_vp.rows);
        // The snapped window centres can only move by whole texels.
        for axis in 0..2 {
            let delta =
                (moved.light_center[axis] - light.light_center[axis]) / light.texel_world_size;
            assert!((delta - delta.round()).abs() < 1e-3, "axis {axis}: {delta}");
        }

        // A world shift purely along the light direction does not change the
        // light-space XY window or its snapping → XY rows stay identical.
        let toward = normalize3(LIGHT_DIR_TOWARD);
        let along_light = [toward[0] * 3.0, toward[1] * 3.0, toward[2] * 3.0];
        let shifted = build_cascade_light(&cam, aspect, along_light, 0.1, 10.0);
        for axis in 0..2 {
            assert!(
                (shifted.light_center[axis] - light.light_center[axis]).abs() < 1e-4,
                "axis {axis}: {:?} vs {:?}",
                shifted.light_center,
                light.light_center
            );
            for column in 0..4 {
                assert!(
                    (shifted.light_vp.rows[axis][column] - light.light_vp.rows[axis][column]).abs()
                        < 1e-4,
                    "axis {axis} col {column}"
                );
            }
        }
        assert_ne!(shifted.light_vp.rows[2], light.light_vp.rows[2]);

        // Extreme camera worlds are clamped to ±MAX_CAMERA_WORLD_M and remain finite.
        let far = build_cascade_light(&cam, aspect, [1.0e12, -1.0e12, 1.0e12], 0.1, 10.0);
        assert_finite_mat4(&far.light_vp, "far cascade");
        let clamped = build_cascade_light(
            &cam,
            aspect,
            [MAX_CAMERA_WORLD_M, -MAX_CAMERA_WORLD_M, MAX_CAMERA_WORLD_M],
            0.1,
            10.0,
        );
        assert_eq!(far.light_vp.rows, clamped.light_vp.rows);
    }

    #[test]
    fn csm_light_matrices_cover_every_slice_corner() {
        let cam = camera(0.0, 0.0);
        let aspect = 800.0 / 600.0;
        let world = [1500.0, -20.0, 300.0];
        let csm = csm_data(&cam, aspect, world);
        let splits = CsmSplits::for_camera(&cam);
        assert_eq!(csm.splits, splits);
        let (near, _far) = sanitized_near_far(cam.near_m, cam.far_m);
        let bounds = [
            (near, splits.splits[0]),
            (splits.splits[0], splits.splits[1]),
            (splits.splits[1], splits.splits[2]),
        ];
        for (cascade, (z_near, z_far)) in bounds.iter().enumerate() {
            assert_finite_mat4(&csm.light_vps[cascade], "csm light");
            let corners = frustum_slice_corners(&cam, aspect, world, *z_near, *z_far);
            for corner in &corners {
                let clip = csm.light_vps[cascade].mul_vec4([corner[0], corner[1], corner[2], 1.0]);
                let ndc = [clip[0] / clip[3], clip[1] / clip[3], clip[2] / clip[3]];
                assert!(
                    ndc[0].abs() <= 1.0 + 1e-3 && ndc[1].abs() <= 1.0 + 1e-3,
                    "cascade {cascade}: {ndc:?} for corner {corner:?}"
                );
                assert!(
                    ndc[2] >= -1e-3 && ndc[2] <= 1.0 + 1e-3,
                    "cascade {cascade}: depth {ndc:?}"
                );
            }
        }
        // yaw 0 / pitch 0 looks down +Z; the shader uses this for view depth.
        assert!((csm.camera_forward[0]).abs() < 1e-6);
        assert!((csm.camera_forward[1]).abs() < 1e-6);
        assert!((csm.camera_forward[2] - 1.0).abs() < 1e-6);
        // Cascades are distinct and cover increasing distances.
        assert_ne!(csm.light_vps[0].rows, csm.light_vps[1].rows);
        assert_ne!(csm.light_vps[1].rows, csm.light_vps[2].rows);
        let cam_yaw = camera_full(45.0, 15.0, 75.0, 0.2, 60.0);
        let csm_yaw = csm_data(&cam_yaw, 1.0, [-5.0, 3.0, 9.0]);
        let (_, _, forward) = camera_basis(&cam_yaw);
        for (actual, expected) in csm_yaw.camera_forward.iter().zip(forward.iter()) {
            assert!((actual - expected).abs() < 1e-6);
        }
        assert_eq!(csm_yaw.splits.shadow_distance, 60.0);
    }

    #[test]
    fn shadow_uv_clamps_outside_the_cascade_volume() {
        let cam = camera(0.0, 0.0);
        let csm = csm_data(&cam, 1.0, [0.0; 3]);
        let (_, _, forward) = camera_basis(&cam);
        let inside = [forward[0] * 3.0, forward[1] * 3.0, forward[2] * 3.0];
        let uv = shadow_uv(&csm.light_vps[0], inside).expect("slice point inside cascade 0");
        assert!(
            (0.0..=1.0).contains(&uv[0]) && (0.0..=1.0).contains(&uv[1]),
            "{uv:?}"
        );

        assert!(shadow_uv(&csm.light_vps[0], [1.0e6, 0.0, 0.0]).is_none());
        assert!(shadow_uv(&csm.light_vps[0], [f32::NAN, 0.0, 0.0]).is_none());
        assert!(shadow_uv(&csm.light_vps[0], [0.0, 0.0, f32::INFINITY]).is_none());

        // Extreme camera worlds are clamped, leaving finite matrices whose
        // cascade-0 slice centre is still inside the volume.
        let far_csm = csm_data(&cam, 1.0, [1.0e12, -1.0e12, 1.0e12]);
        for light_vp in &far_csm.light_vps {
            for row in &light_vp.rows {
                assert!(row.iter().all(|value| value.is_finite()));
            }
        }
        let clamped_world = [MAX_CAMERA_WORLD_M, -MAX_CAMERA_WORLD_M, MAX_CAMERA_WORLD_M];
        let point = [
            clamped_world[0] + forward[0] * 3.0,
            clamped_world[1] + forward[1] * 3.0,
            clamped_world[2] + forward[2] * 3.0,
        ];
        assert!(shadow_uv(&far_csm.light_vps[0], point).is_some());
    }

    #[test]
    fn camera_world_shifts_world_positions_but_not_the_view() {
        let cam = camera(15.0, -10.0);
        let vp = view_projection(&cam, 800, 600);
        let local = [1.5, 2.0, 10.0];
        let ndc_local = project_ndc(&vp, local).expect("local point");
        assert_eq!(world_position([0.0; 3], local), local);

        let world_mm = [12_000, -3_500, 45_000];
        let camera_world = camera_world_m_from_mm(world_mm);
        assert_eq!(camera_world, [12.0, -3.5, 45.0]);
        let world = world_position(camera_world, local);
        assert!((world[0] - 13.5).abs() < 1e-5, "{world:?}");
        assert!((world[1] + 1.5).abs() < 1e-5, "{world:?}");
        assert!((world[2] - 55.0).abs() < 1e-5, "{world:?}");

        // The camera-relative vector back out of the world position projects
        // to exactly the same screen point: view/projection do not depend on
        // the world origin.
        let relative = [
            world[0] - camera_world[0],
            world[1] - camera_world[1],
            world[2] - camera_world[2],
        ];
        let ndc_shifted = project_ndc(&vp, relative).expect("relative point");
        for axis in 0..3 {
            assert!(
                (ndc_local[axis] - ndc_shifted[axis]).abs() < 1e-5,
                "{ndc_local:?} vs {ndc_shifted:?}"
            );
        }

        // The cascade matrices move with the camera world, and the camera
        // world point at mid cascade 0 stays inside that cascade's volume.
        let zero = csm_data(&cam, 800.0 / 600.0, [0.0; 3]);
        let moved = csm_data(&cam, 800.0 / 600.0, camera_world);
        assert_ne!(zero.light_vps[0].rows, moved.light_vps[0].rows);
        let (_, _, forward) = camera_basis(&cam);
        let point = [
            camera_world[0] + forward[0] * 2.0,
            camera_world[1] + forward[1] * 2.0,
            camera_world[2] + forward[2] * 2.0,
        ];
        let uv = shadow_uv(&moved.light_vps[0], point).expect("camera world slice point inside");
        assert!((0.0..=1.0).contains(&uv[0]) && (0.0..=1.0).contains(&uv[1]));
    }

    #[test]
    fn material_uniform_stays_in_the_pbr_ranges() {
        let data = material_uniform_data(
            [2.0, -1.0, 0.5, 0.25],
            5.0,
            -2.0,
            [0.1, 2.0, -3.0],
            1.0e6,
            0.0,
            9.0,
            3.0,
            -4.0,
        );
        assert_eq!(data.len(), 16);
        assert_eq!(data[0], 1.0);
        assert_eq!(data[1], 0.0);
        assert_eq!(data[2], 0.5);
        assert_eq!(data[3], 0.25, "base-colour alpha is preserved");
        assert_eq!(data[4], 1.0);
        assert_eq!(data[5], 0.0);
        assert_eq!(data[6], MAX_EMISSIVE_STRENGTH);
        assert_eq!(data[7], 1.0, "non-positive uv scale falls back to 1");
        assert_eq!(data[8], 0.1);
        assert_eq!(data[9], 1.0);
        assert_eq!(data[10], 0.0);
        assert_eq!(data[11], MAX_NORMAL_STRENGTH, "normal strength clamps to 4");
        assert_eq!(data[12], 1.0, "alpha clamps to 1");
        assert_eq!(data[13], 0.0, "ibl scale clamps to 0");
        assert_eq!(data[14], 0.0, "padding");
        assert_eq!(data[15], 0.0, "padding");

        let nan = material_uniform_data(
            [f32::NAN, 0.0, 0.0, f32::NAN],
            f32::NAN,
            f32::NAN,
            [f32::NAN; 3],
            f32::NAN,
            f32::NAN,
            f32::NAN,
            f32::NAN,
            f32::NAN,
        );
        assert!(nan.iter().all(|value| value.is_finite()), "{nan:?}");
        assert_eq!(nan[3], 1.0, "non-finite base alpha falls back to 1");
        assert_eq!(nan[5], 0.5, "non-finite roughness falls back");
        assert_eq!(nan[7], 1.0);
        assert_eq!(nan[11], 1.0, "non-finite normal strength falls back to 1");
        assert_eq!(nan[12], 1.0, "non-finite alpha falls back to 1");
        assert_eq!(nan[13], 1.0, "non-finite ibl scale falls back to 1");

        let large_uv =
            material_uniform_data([0.0; 4], 0.0, 0.5, [0.0; 3], 0.0, 5000.0, 2.5, 0.5, 1.25);
        assert_eq!(large_uv[7], MAX_UV_SCALE);
        assert_eq!(large_uv[11], 2.5);
        assert_eq!(large_uv[12], 0.5);
        assert_eq!(large_uv[13], 1.25);
    }

    #[test]
    fn globals_pack_vp_csm_camera_and_splits() {
        let cam = camera(15.0, -10.0);
        let vp = view_projection(&cam, 320, 200);
        let csm = csm_data(&cam, 320.0 / 200.0, [1.0, 2.0, 3.0]);
        let data = globals_data(&vp, &csm, [1.0, 2.0, 3.0], true, 1.5);
        assert_eq!(data.len(), 84);
        assert_eq!(&data[0..16], &vp.into_columns());
        for (index, light_vp) in csm.light_vps.iter().enumerate() {
            let start = 16 + index * 16;
            assert_eq!(&data[start..start + 16], &light_vp.into_columns());
        }
        assert_eq!(&data[64..67], &[1.0, 2.0, 3.0]);
        assert_eq!(data[67], 1.0);
        assert_eq!(&data[68..71], &LIGHT_DIR_TOWARD);
        assert_eq!(data[71], 0.0, "light_dir pad");
        assert_eq!(&data[72..75], &csm.splits.splits);
        assert_eq!(data[75], csm.splits.shadow_distance);
        assert_eq!(&data[76..79], &csm.camera_forward);
        assert_eq!(data[79], 0.0, "camera_forward pad");
        assert_eq!(data[80], 1.5, "ibl strength");
        assert_eq!(&data[81..84], &[0.0, 0.0, 0.0], "ibl pad");

        let off = globals_data(&vp, &csm, [0.0; 3], false, f32::NAN);
        assert_eq!(off[67], 0.0);
        assert_eq!(off[80], 1.0, "non-finite ibl strength falls back to 1");
        assert_eq!(&off[16..64], &data[16..64], "CSM matrices stay packed");

        let clamped = globals_data(&vp, &csm, [0.0; 3], false, 99.0);
        assert_eq!(clamped[80], 4.0, "ibl strength clamps to 4");

        let shadow = shadow_globals_data(&csm.light_vps[1], [4.0, 5.0, 6.0]);
        assert_eq!(shadow.len(), 20);
        assert_eq!(&shadow[0..16], &csm.light_vps[1].into_columns());
        assert_eq!(&shadow[16..19], &[4.0, 5.0, 6.0]);
        assert_eq!(shadow[19], 0.0);
    }

    #[test]
    fn frame_hash_covers_instances_material_and_csm_state() {
        let scene = frame(
            vec![
                boxed(10, [0.0, 0.0, 10.0], 0.5),
                boxed(77, [2.0, 0.0, 12.0], 0.5),
            ],
            1.0,
            camera(0.0, 0.0),
        );
        let cam = scene.snapshot.camera;
        let csm = csm_data(&cam, 320.0 / 200.0, [0.0; 3]);
        let empty = HashMap::new();
        let batches = batch_scene(&scene, &empty, &mut |_asset| None);
        let hash = |batches: &SceneBatches,
                    ui: &[UiVertexGpu],
                    shadows: bool,
                    camera_world_m: [f32; 3],
                    csm: &CsmData| {
            hash_with(
                batches,
                camera_world_m,
                csm,
                shadows,
                PostFxSettings::default(),
                0.0,
                ui,
                &[],
                None,
                &[],
            )
        };
        let base = hash(&batches, &[], true, [0.0; 3], &csm);
        assert_eq!(base, hash(&batches, &[], true, [0.0; 3], &csm));

        // Shadow toggle and CSM mode data.
        assert_ne!(base, hash(&batches, &[], false, [0.0; 3], &csm));
        let moved_csm = csm_data(&cam, 320.0 / 200.0, [5.0, 0.0, 0.0]);
        assert_ne!(base, hash(&batches, &[], true, [5.0, 0.0, 0.0], &moved_csm));
        let far_cam = camera_full(0.0, 0.0, 60.0, 0.1, 50.0);
        let short_csm = csm_data(&far_cam, 320.0 / 200.0, [0.0; 3]);
        assert_ne!(
            base,
            hash(&batches, &[], true, [0.0; 3], &short_csm),
            "split/shadow distance change"
        );
        // Material assignment changes batch keys.
        let mut uv_scales = HashMap::new();
        uv_scales.insert(10u64, 4.0);
        let with_material = batch_scene(&scene, &uv_scales, &mut |_asset| None);
        assert_ne!(base, hash(&with_material, &[], true, [0.0; 3], &csm));
        // Instance data: centre, half extents and tint each participate.
        let mut moved_scene = scene.clone();
        moved_scene.snapshot.instances[0].transform_m = [0.5, 0.0, 10.0];
        let moved = batch_scene(&moved_scene, &empty, &mut |_| None);
        assert_ne!(base, hash(&moved, &[], true, [0.0; 3], &csm));
        let mut resized_scene = scene.clone();
        resized_scene.snapshot.instances[0].shape = Some(ShapeView::Box {
            half_m: [0.6, 0.5, 0.5],
        });
        let resized = batch_scene(&resized_scene, &empty, &mut |_| None);
        assert_ne!(base, hash(&resized, &[], true, [0.0; 3], &csm));
        let mut retinted_scene = scene.clone();
        retinted_scene.snapshot.instances[1].asset = AssetId::new(78);
        let retinted = batch_scene(&retinted_scene, &empty, &mut |_| None);
        assert_ne!(base, hash(&retinted, &[], true, [0.0; 3], &csm));
        // Duplicate/extra instances participate through the count.
        let mut extra_scene = scene.clone();
        extra_scene
            .snapshot
            .instances
            .push(boxed(10, [4.0, 0.0, 10.0], 0.5));
        let extra = batch_scene(&extra_scene, &empty, &mut |_| None);
        assert_ne!(base, hash(&extra, &[], true, [0.0; 3], &csm));
        // HUD vertices still participate.
        let ui = build_ui_vertices(
            &[UiVertex {
                pos: [1.0, 2.0],
                color: [1.0, 1.0, 1.0, 1.0],
            }],
            320,
            200,
        );
        assert_ne!(base, hash(&batches, &ui, true, [0.0; 3], &csm));
    }

    #[test]
    fn frame_hash_covers_skin_palette_and_model_batches() {
        let scene = frame(
            vec![boxed(10, [0.0, 0.0, 10.0], 0.5)],
            1.0,
            camera(0.0, 0.0),
        );
        let cam = scene.snapshot.camera;
        let csm = csm_data(&cam, 1.0, [0.0; 3]);
        let boxes = batch_scene(&scene, &HashMap::new(), &mut |_| None);
        let make_models = |model: ModelId, skinned: bool| {
            batch_scene(&scene, &HashMap::new(), &mut |_| {
                Some(ModelBinding { model, skinned })
            })
        };
        let models = make_models(ModelId(5), true);
        let hash = |batches: &SceneBatches,
                    skin_frames: &[(ModelId, Vec<[[f32; 4]; 4]>)],
                    animation_time: f32| {
            hash_with(
                batches,
                [0.0; 3],
                &csm,
                true,
                PostFxSettings::default(),
                animation_time,
                &[],
                &[],
                None,
                skin_frames,
            )
        };
        let identity = vec![identity_matrix()];
        let mut translated = identity_matrix();
        translated[3][0] = 0.75;
        let palette_a = vec![(ModelId(5), identity.clone())];
        let palette_b = vec![(ModelId(5), vec![translated])];
        let base = hash(&models, &palette_a, 0.5);
        assert_eq!(base, hash(&models, &palette_a, 0.5));
        assert_ne!(
            hash(&models, &[], 0.5),
            base,
            "skin palette presence participates"
        );
        assert_ne!(
            base,
            hash(&models, &palette_b, 0.5),
            "joint matrix changes participate"
        );
        assert_ne!(
            hash(&models, &palette_a, 0.5),
            hash(&models, &palette_a, 0.75),
            "animation time participates"
        );
        let other_palette = vec![(ModelId(6), identity.clone())];
        assert_ne!(
            base,
            hash(&models, &other_palette, 0.5),
            "palette model id participates"
        );
        // Model selection (box vs model), model id and skinned flag participate.
        assert_ne!(base, hash(&boxes, &palette_a, 0.5));
        let static_models = make_models(ModelId(5), false);
        assert_ne!(base, hash(&static_models, &palette_a, 0.5));
        let other_model = make_models(ModelId(6), true);
        assert_ne!(base, hash(&other_model, &palette_a, 0.5));
        // Instance record fields of model batches participate.
        let mut moved = boxes.clone();
        moved.models = models.models.clone();
        moved.models[0].instances[0].center[0] += 0.25;
        assert_ne!(base, hash(&moved, &palette_a, 0.5));
        let mut recolored = boxes.clone();
        recolored.models = models.models.clone();
        recolored.models[0].instances[0].tint = [0.5, 1.0, 1.0, 1.0];
        assert_ne!(base, hash(&recolored, &palette_a, 0.5));
    }

    #[test]
    fn frame_hash_covers_post_fx_and_model_selection() {
        let scene = frame(
            vec![boxed(10, [0.0, 0.0, 10.0], 0.5)],
            1.0,
            camera(0.0, 0.0),
        );
        let cam = scene.snapshot.camera;
        let csm = csm_data(&cam, 320.0 / 200.0, [0.0; 3]);
        let empty = HashMap::new();
        let boxes = batch_scene(&scene, &empty, &mut |_asset| None);
        let hash = |batches: &SceneBatches, post_fx: PostFxSettings, animation_time: f32| {
            hash_with(
                batches,
                [0.0; 3],
                &csm,
                true,
                post_fx,
                animation_time,
                &[],
                &[],
                None,
                &[],
            )
        };
        let base_post = PostFxSettings::default();
        let base = hash(&boxes, base_post, 0.0);
        assert_eq!(base, hash(&boxes, base_post, 0.0));

        // Every post-processing field participates in the hash.
        for changed in [
            PostFxSettings {
                exposure: 1.5,
                ..base_post
            },
            PostFxSettings {
                bloom_strength: 0.5,
                ..base_post
            },
            PostFxSettings {
                vignette: 0.5,
                ..base_post
            },
            PostFxSettings {
                grain: 0.1,
                ..base_post
            },
            PostFxSettings {
                ssao_strength: 0.2,
                ..base_post
            },
            PostFxSettings {
                dof_strength: 0.5,
                ..base_post
            },
            PostFxSettings {
                focus_distance_m: 8.0,
                ..base_post
            },
            PostFxSettings {
                aperture: 2.0,
                ..base_post
            },
            PostFxSettings {
                taa_enabled: true,
                ..base_post
            },
        ] {
            assert_ne!(base, hash(&boxes, changed, 0.0), "{changed:?}");
        }
        // Out-of-range settings hash as the clamped values the GPU receives.
        assert_eq!(
            hash(
                &boxes,
                PostFxSettings {
                    exposure: 100.0,
                    ..base_post
                },
                0.0
            ),
            hash(
                &boxes,
                PostFxSettings {
                    exposure: 8.0,
                    ..base_post
                },
                0.0
            )
        );
        // Animation time participates even for a box-only frame.
        assert_ne!(base, hash(&boxes, base_post, 0.75));

        // Model selection: box fallback vs model batch (same material key).
        let model = batch_scene(&scene, &empty, &mut |_asset| {
            Some(ModelBinding {
                model: ModelId(3),
                skinned: false,
            })
        });
        assert_ne!(base, hash(&model, base_post, 0.0));
        // Different instance centres on the same model batch change the hash.
        let mut moved_scene = scene.clone();
        moved_scene.snapshot.instances[0].transform_m = [0.25, 0.0, 10.0];
        let moved_model = batch_scene(&moved_scene, &empty, &mut |_asset| {
            Some(ModelBinding {
                model: ModelId(3),
                skinned: false,
            })
        });
        assert_ne!(
            hash(&model, base_post, 0.5),
            hash(&moved_model, base_post, 0.5)
        );
    }

    #[test]
    fn post_fx_defaults_validate_and_clamp_within_documented_ranges() {
        let defaults = PostFxSettings::default();
        assert_eq!(
            defaults,
            PostFxSettings {
                exposure: 1.0,
                bloom_strength: 0.25,
                vignette: 0.25,
                grain: 0.02,
                ssao_strength: 0.8,
                dof_strength: 0.0,
                focus_distance_m: 5.0,
                aperture: 1.0,
                taa_enabled: false,
            }
        );
        assert_eq!(defaults.validate(), Ok(()));
        assert_eq!(defaults.clamp(), defaults);

        // Inclusive bounds are valid and left untouched by clamp.
        let low = PostFxSettings {
            exposure: 0.05,
            bloom_strength: 0.0,
            vignette: 0.0,
            grain: 0.0,
            ssao_strength: 0.0,
            dof_strength: 0.0,
            focus_distance_m: 0.1,
            aperture: 0.0,
            taa_enabled: false,
        };
        assert_eq!(low.validate(), Ok(()));
        assert_eq!(low.clamp(), low);
        let high = PostFxSettings {
            exposure: 8.0,
            bloom_strength: 2.0,
            vignette: 1.0,
            grain: 0.2,
            ssao_strength: 2.0,
            dof_strength: 1.0,
            focus_distance_m: 1000.0,
            aperture: 16.0,
            taa_enabled: true,
        };
        assert_eq!(high.validate(), Ok(()));
        assert_eq!(high.clamp(), high);
    }

    #[test]
    fn post_fx_validate_rejects_out_of_range_and_non_finite_fields() {
        let base = PostFxSettings::default();
        let bad = [
            PostFxSettings {
                exposure: 0.049,
                ..base
            },
            PostFxSettings {
                exposure: 8.01,
                ..base
            },
            PostFxSettings {
                bloom_strength: -0.01,
                ..base
            },
            PostFxSettings {
                bloom_strength: 2.01,
                ..base
            },
            PostFxSettings {
                vignette: -0.1,
                ..base
            },
            PostFxSettings {
                vignette: 1.1,
                ..base
            },
            PostFxSettings {
                grain: -0.001,
                ..base
            },
            PostFxSettings {
                grain: 0.21,
                ..base
            },
            PostFxSettings {
                ssao_strength: -0.01,
                ..base
            },
            PostFxSettings {
                ssao_strength: 2.01,
                ..base
            },
            PostFxSettings {
                dof_strength: -0.001,
                ..base
            },
            PostFxSettings {
                dof_strength: 1.001,
                ..base
            },
            PostFxSettings {
                focus_distance_m: 0.09,
                ..base
            },
            PostFxSettings {
                focus_distance_m: 1000.1,
                ..base
            },
            PostFxSettings {
                aperture: -0.1,
                ..base
            },
            PostFxSettings {
                aperture: 16.1,
                ..base
            },
            PostFxSettings {
                exposure: f32::NAN,
                ..base
            },
            PostFxSettings {
                bloom_strength: f32::INFINITY,
                ..base
            },
            PostFxSettings {
                vignette: f32::NEG_INFINITY,
                ..base
            },
            PostFxSettings {
                grain: f32::NAN,
                ..base
            },
            PostFxSettings {
                ssao_strength: f32::NAN,
                ..base
            },
            PostFxSettings {
                dof_strength: f32::INFINITY,
                ..base
            },
            PostFxSettings {
                focus_distance_m: f32::NEG_INFINITY,
                ..base
            },
            PostFxSettings {
                aperture: f32::NAN,
                ..base
            },
        ];
        for settings in bad {
            assert!(
                settings.validate().is_err(),
                "{settings:?} should be rejected"
            );
        }
        for (settings, field) in [
            (
                PostFxSettings {
                    exposure: 9.0,
                    ..base
                },
                "exposure",
            ),
            (
                PostFxSettings {
                    ssao_strength: 3.0,
                    ..base
                },
                "ssao_strength",
            ),
            (
                PostFxSettings {
                    dof_strength: 2.0,
                    ..base
                },
                "dof_strength",
            ),
            (
                PostFxSettings {
                    focus_distance_m: 0.0,
                    ..base
                },
                "focus_distance_m",
            ),
            (
                PostFxSettings {
                    aperture: 20.0,
                    ..base
                },
                "aperture",
            ),
        ] {
            let error = settings.validate().expect_err(field);
            assert!(error.contains(field), "{error}");
            assert!(error.contains("outside"), "{error}");
        }
        let error = PostFxSettings {
            grain: f32::NAN,
            ..base
        }
        .validate()
        .expect_err("non-finite grain");
        assert!(error.contains("grain"), "{error}");
        assert!(error.contains("not finite"), "{error}");
    }

    #[test]
    fn post_fx_clamp_maps_values_into_range_and_non_finite_to_defaults() {
        let valid = PostFxSettings {
            exposure: 2.5,
            bloom_strength: 1.0,
            vignette: 0.4,
            grain: 0.1,
            ssao_strength: 1.25,
            dof_strength: 0.5,
            focus_distance_m: 12.0,
            aperture: 2.5,
            taa_enabled: true,
        };
        assert_eq!(valid.clamp(), valid);

        let wild = PostFxSettings {
            exposure: 100.0,
            bloom_strength: -3.0,
            vignette: 5.0,
            grain: 9.0,
            ssao_strength: 99.0,
            dof_strength: -1.0,
            focus_distance_m: -5.0,
            aperture: f32::NAN,
            taa_enabled: true,
        };
        let clamped = wild.clamp();
        assert_eq!(
            clamped,
            PostFxSettings {
                exposure: 8.0,
                bloom_strength: 0.0,
                vignette: 1.0,
                grain: 0.2,
                ssao_strength: 2.0,
                dof_strength: 0.0,
                focus_distance_m: 0.1,
                aperture: 1.0,
                taa_enabled: true,
            }
        );
        assert_eq!(clamped.validate(), Ok(()));

        let low = PostFxSettings {
            exposure: 0.0,
            bloom_strength: -0.0,
            vignette: -1.0,
            grain: -0.5,
            ssao_strength: -1.0,
            dof_strength: -1.0,
            focus_distance_m: 0.0,
            aperture: -3.0,
            taa_enabled: false,
        };
        assert_eq!(
            low.clamp(),
            PostFxSettings {
                exposure: 0.05,
                bloom_strength: 0.0,
                vignette: 0.0,
                grain: 0.0,
                ssao_strength: 0.0,
                dof_strength: 0.0,
                focus_distance_m: 0.1,
                aperture: 0.0,
                taa_enabled: false,
            }
        );

        let non_finite = PostFxSettings {
            exposure: f32::NAN,
            bloom_strength: f32::INFINITY,
            vignette: f32::NEG_INFINITY,
            grain: f32::NAN,
            ssao_strength: f32::NAN,
            dof_strength: f32::INFINITY,
            focus_distance_m: f32::NEG_INFINITY,
            aperture: f32::NAN,
            taa_enabled: false,
        };
        assert_eq!(non_finite.clamp(), PostFxSettings::default());
        assert_eq!(non_finite.clamp().validate(), Ok(()));
    }

    #[test]
    fn post_uniform_data_packs_clamped_settings_and_viewport() {
        let data = post_uniform_data(
            &PostFxSettings {
                exposure: 4.0,
                bloom_strength: 0.5,
                vignette: 0.75,
                grain: 0.05,
                ..PostFxSettings::default()
            },
            1280,
            720,
        );
        assert_eq!(data, [4.0, 0.5, 0.75, 0.05, 1280.0, 720.0, 0.0, 0.0]);

        let clamped = post_uniform_data(
            &PostFxSettings {
                exposure: 100.0,
                bloom_strength: f32::NAN,
                vignette: 2.0,
                grain: -1.0,
                ..PostFxSettings::default()
            },
            0,
            0,
        );
        assert_eq!(clamped, [8.0, 0.25, 1.0, 0.0, 1.0, 1.0, 0.0, 0.0]);
    }

    #[test]
    fn ssao_taa_and_dof_uniforms_pack_clamped_values() {
        let cam = camera(0.0, 0.0);
        let vp = view_projection_with_jitter(&cam, 100, 50, [0.25, -0.125]);
        let inv_vp = vp.inverse().expect("invertible projection");
        let ssao = ssao_uniform_data(&vp, &inv_vp, 100, 50, 0.6, 0.02, 9.0);
        assert_eq!(ssao.len(), 40);
        assert_eq!(&ssao[0..16], &vp.into_columns());
        assert_eq!(&ssao[16..32], &inv_vp.into_columns());
        assert_eq!(ssao[32], 0.6);
        assert_eq!(ssao[33], 0.02);
        assert_eq!(ssao[34], 2.0, "ssao strength clamps to 2");
        assert_eq!(&ssao[36..40], &[100.0, 50.0, 50.0, 25.0]);
        let ssao_small = ssao_uniform_data(&vp, &inv_vp, 3, 3, f32::NAN, -1.0, f32::NAN);
        assert_eq!(ssao_small[32], SSAO_RADIUS_M);
        assert_eq!(ssao_small[33], 0.0);
        assert_eq!(ssao_small[34], 0.8, "non-finite ssao strength falls back");
        assert_eq!(&ssao_small[38..40], &[1.0, 1.0], "half-res floors at 1");

        let prev_vp = view_projection_with_jitter(&cam, 100, 50, [0.0, 0.0]);
        let taa = taa_uniform_data(
            &inv_vp,
            &prev_vp,
            [1.0, 2.0, 3.0],
            [4.0, 5.0, 6.0],
            true,
            0.1,
            0.1,
            100.0,
            0.2,
            90.0,
        );
        assert_eq!(taa.len(), 48);
        assert_eq!(&taa[0..16], &inv_vp.into_columns());
        assert_eq!(&taa[16..32], &prev_vp.into_columns());
        assert_eq!(&taa[32..35], &[1.0, 2.0, 3.0]);
        assert_eq!(&taa[36..39], &[4.0, 5.0, 6.0]);
        assert_eq!(&taa[40..46], &[1.0, 0.1, 0.1, 100.0, 0.2, 90.0]);
        let taa_invalid = taa_uniform_data(
            &inv_vp,
            &prev_vp,
            [0.0; 3],
            [0.0; 3],
            false,
            f32::NAN,
            0.1,
            100.0,
            0.1,
            100.0,
        );
        assert_eq!(taa_invalid[40], 0.0);
        assert_eq!(taa_invalid[41], TAA_CURRENT_WEIGHT);

        let settings = PostFxSettings {
            dof_strength: 2.0,
            focus_distance_m: 7.5,
            aperture: 3.0,
            ..PostFxSettings::default()
        };
        let dof = dof_uniform_data(&settings, 64, 64, 0.1, 100.0);
        assert_eq!(dof.len(), 8);
        assert_eq!(&dof[0..4], &[1.0, 7.5, 3.0, 0.1]);
        assert_eq!(dof[4], 100.0);
        assert!((dof[5] - 2.56).abs() < 1e-5, "64 px * 4% = 2.56 px");
        let dof_hd = dof_uniform_data(&PostFxSettings::default(), 1920, 1080, 0.1, 100.0);
        assert_eq!(dof_hd[5], DOF_MAX_RADIUS_PX, "radius caps at 24 px");
    }

    #[test]
    fn halton_jitter_and_matrix_inverse_are_deterministic() {
        assert_eq!(halton(1, 2), 0.5);
        assert_eq!(halton(2, 2), 0.25);
        assert_eq!(halton(3, 2), 0.75);
        assert!((halton(1, 3) - 1.0 / 3.0).abs() < 1e-6);
        assert!((halton(2, 3) - 2.0 / 3.0).abs() < 1e-6);
        assert!((halton(3, 3) - 1.0 / 9.0).abs() < 1e-6);
        assert_eq!(halton(0, 2), 0.0);
        let mut seen = Vec::new();
        for frame in 0..8u64 {
            let jitter = taa_jitter_px(frame);
            for value in jitter {
                assert!((-0.5..=0.5).contains(&value), "{jitter:?}");
            }
            let key = (jitter[0].to_bits(), jitter[1].to_bits());
            assert!(!seen.contains(&key), "{jitter:?}");
            seen.push(key);
        }

        let cam = camera(25.0, -15.0);
        let base = view_projection(&cam, 320, 200);
        let a = view_projection_with_jitter(&cam, 320, 200, [0.0, 0.0]);
        assert_eq!(a.rows, base.rows, "zero jitter equals unjittered VP");
        let jittered = view_projection_with_jitter(&cam, 320, 200, [1.0, -0.5]);
        let point = [0.0, 0.0, 5.0];
        let plain_ndc = project_ndc(&base, point).expect("plain");
        let jitter_ndc = project_ndc(&jittered, point).expect("jittered");
        assert!((jitter_ndc[0] - plain_ndc[0] - 2.0 / 320.0).abs() < 1e-5);
        assert!((jitter_ndc[1] - plain_ndc[1] + 1.0 / 200.0).abs() < 1e-5);
        assert!(
            (jitter_ndc[2] - plain_ndc[2]).abs() < 1e-6,
            "depth unchanged"
        );

        let inverse = jittered.inverse().expect("inverse");
        let product = inverse.mul(&jittered);
        for (row_index, row) in product.rows.iter().enumerate() {
            for (col_index, value) in row.iter().enumerate() {
                let expected = if row_index == col_index { 1.0 } else { 0.0 };
                assert!(
                    (value - expected).abs() < 1e-4,
                    "inverse mismatch at {row_index},{col_index}: {value}"
                );
            }
        }
        let singular = Mat4 {
            rows: [
                [1.0, 0.0, 0.0, 0.0],
                [0.0, 1.0, 0.0, 0.0],
                [0.0, 0.0, 0.0, 0.0],
                [0.0, 0.0, 0.0, 1.0],
            ],
        };
        assert_eq!(singular.inverse(), None);
    }

    #[test]
    fn csm_cascade_blend_weights_and_boundaries_are_continuous() {
        let splits = CsmSplits::new(0.1, 100.0);
        let [s0, s1, s2] = splits.splits;
        let band0 = CSM_BLEND_FRACTION * s0;
        let band1 = CSM_BLEND_FRACTION * (s1 - s0);
        let band2 = CSM_BLEND_FRACTION * (s2 - s1);
        assert!(band0 > 0.0 && band1 > 0.0 && band2 > 0.0);

        let deep0 = csm_cascade_blend(s0 - band0 * 2.0, &splits);
        assert_eq!(deep0.primary, 0);
        assert_eq!(deep0.next, Some(1));
        assert_eq!(deep0.blend, 0.0, "far from the split: no blending");

        let mid0 = csm_cascade_blend(s0 - band0 * 0.5, &splits);
        assert_eq!(mid0.primary, 0);
        assert_eq!(mid0.next, Some(1));
        let expected = smoothstep(s0 - band0, s0, s0 - band0 * 0.5);
        assert!((mid0.blend - expected).abs() < 1e-5);
        assert!(mid0.blend > 0.3 && mid0.blend < 0.8, "{}", mid0.blend);

        let edge_before = csm_cascade_blend(s0 - 1.0e-4, &splits);
        assert_eq!(edge_before.primary, 0);
        assert!(edge_before.blend > 0.999, "{}", edge_before.blend);
        let edge_after = csm_cascade_blend(s0 + 1.0e-4, &splits);
        assert_eq!(edge_after.primary, 1);
        assert_eq!(edge_after.next, Some(2));
        assert_eq!(edge_after.blend, 0.0, "just past the split: pure next");

        let deep1 = csm_cascade_blend(s1 - band1 * 2.0, &splits);
        assert_eq!(deep1.primary, 1);
        assert_eq!(deep1.blend, 0.0);
        let mid1 = csm_cascade_blend(s1 - band1 * 0.25, &splits);
        assert_eq!(mid1.primary, 1);
        assert_eq!(mid1.next, Some(2));
        assert!(mid1.blend > 0.0 && mid1.blend < 1.0);

        let mid2 = csm_cascade_blend(s2 - band2 * 0.5, &splits);
        assert_eq!(mid2.primary, 2);
        assert_eq!(mid2.next, None, "final cascade fades to unshadowed");
        let expected2 = smoothstep(s2 - band2, s2, s2 - band2 * 0.5);
        assert!((mid2.blend - expected2).abs() < 1e-5);
        let at_end = csm_cascade_blend(s2, &splits);
        assert_eq!(at_end.primary, 2);
        assert_eq!(at_end.next, None);
        assert_eq!(
            at_end.blend, 1.0,
            "at the shadow distance: fully unshadowed"
        );
        assert_eq!(csm_cascade_blend(s2 + 5.0, &splits).blend, 1.0);
        assert_eq!(csm_cascade_blend(f32::NAN, &splits).primary, 0);
        assert_eq!(csm_cascade_blend(-3.0, &splits).primary, 0);
        assert_eq!(csm_cascade_blend(-3.0, &splits).blend, 0.0);
    }

    #[test]
    fn transparent_batches_sort_far_to_near_with_stable_tie_break_and_hash() {
        let scene = frame(
            vec![
                boxed(10, [0.0, 0.0, 3.0], 0.5),
                boxed(20, [0.0, 0.0, 9.0], 0.5),
                boxed(10, [0.0, 0.0, -3.0], 0.5),
                boxed(30, [0.0, 2.0, 4.0], 0.5),
            ],
            1.0,
            camera(0.0, 0.0),
        );
        let mut materials = BatchMaterials::default();
        materials.by_asset.insert(
            10,
            BatchMaterial {
                uv_scale: 1.0,
                transparent: true,
            },
        );
        materials.by_asset.insert(
            20,
            BatchMaterial {
                uv_scale: 1.0,
                transparent: true,
            },
        );
        materials.by_asset.insert(
            30,
            BatchMaterial {
                uv_scale: 1.0,
                transparent: false,
            },
        );
        let batches = batch_scene_with_materials(&scene, &materials, &mut |_| None);
        // Opaque asset 30 stays in the opaque list.
        assert_eq!(batches.boxes.len(), 1);
        assert_eq!(batches.boxes[0].material, Some(30));
        // Transparent queue: farthest (z = 9) first, then the two z = 3 tie
        // entries in original instance order, merged into one consecutive run
        // because no other transparent batch sits between them.
        assert_eq!(batches.transparent.len(), 2);
        match &batches.transparent[0] {
            TransparentBatch::Box(batch) => {
                assert_eq!(batch.material, Some(20));
                assert_eq!(batch.instances.len(), 1);
                assert_eq!(batch.instances[0].center, [0.0, 0.0, 9.0]);
            }
            other => panic!("expected box batch, got {other:?}"),
        }
        match &batches.transparent[1] {
            TransparentBatch::Box(batch) => {
                assert_eq!(batch.material, Some(10));
                assert_eq!(batch.instances.len(), 2);
                // Both are 3 m from the camera (squared distance 9): the
                // stable tie-break keeps original instance order.
                assert_eq!(batch.instances[0].center, [0.0, 0.0, 3.0]);
                assert_eq!(batch.instances[1].center, [0.0, 0.0, -3.0]);
            }
            other => panic!("expected box batch, got {other:?}"),
        }

        // Interleaved materials stay in global far-to-near order: the z = 9
        // asset-10 instance must come before the z = 5 asset-20 instance.
        let interleaved = frame(
            vec![
                boxed(20, [0.0, 0.0, 5.0], 0.5),
                boxed(10, [0.0, 0.0, 9.0], 0.5),
            ],
            1.0,
            camera(0.0, 0.0),
        );
        let batches = batch_scene_with_materials(&interleaved, &materials, &mut |_| None);
        assert_eq!(batches.transparent.len(), 2);
        match (&batches.transparent[0], &batches.transparent[1]) {
            (TransparentBatch::Box(first), TransparentBatch::Box(second)) => {
                assert_eq!(first.material, Some(10), "farther z = 9 draws first");
                assert_eq!(first.instances[0].center, [0.0, 0.0, 9.0]);
                assert_eq!(second.material, Some(20));
                assert_eq!(second.instances[0].center, [0.0, 0.0, 5.0]);
            }
            other => panic!("expected two box batches, got {other:?}"),
        }

        // Models participate in the same queue: a model at z = 2 draws after
        // the opaque box path entry at z = 5.
        let models = batch_scene_with_materials(&interleaved, &materials, &mut |asset| {
            (asset == 20).then_some(ModelBinding {
                model: ModelId(4),
                skinned: false,
            })
        });
        assert_eq!(models.transparent.len(), 2);
        assert!(matches!(models.transparent[1], TransparentBatch::Model(_)));
        assert!(matches!(models.transparent[0], TransparentBatch::Box(_)));

        // Hash covers the transparent queue: changing a transparent instance
        // position or turning transparency off changes the hash.
        let cam = scene.snapshot.camera;
        let csm = csm_data(&cam, 1.0, [0.0; 3]);
        let hash = |batches: &SceneBatches, digest: u64| {
            frame_data_hash(&FrameHashInputs {
                frame_id: 1,
                width: 64,
                height: 64,
                batches,
                ui: &[],
                glyphs: &[],
                glyph_atlas: None,
                shadows_enabled: true,
                camera_world_m: [0.0; 3],
                csm: &csm,
                post_fx: PostFxSettings::default(),
                animation_time: 0.0,
                skin_frames: &[],
                environment: EnvironmentSettings::default(),
                jitter_px: [0.0, 0.0],
                taa_history_valid: false,
                material_digest: digest,
            })
        };
        let base = hash(&batches, 0);
        assert_eq!(base, hash(&batches, 0));
        assert_ne!(base, hash(&batches, 7), "material digest participates");
        let mut moved = scene.clone();
        moved.snapshot.instances[1].transform_m = [0.0, 0.0, 8.0];
        let moved_batches = batch_scene_with_materials(&moved, &materials, &mut |_| None);
        assert_ne!(base, hash(&moved_batches, 0));
        let opaque_materials = BatchMaterials::default();
        let opaque_batches = batch_scene_with_materials(&scene, &opaque_materials, &mut |_| None);
        assert!(opaque_batches.transparent.is_empty());
        assert_ne!(base, hash(&opaque_batches, 0));
    }

    #[test]
    fn frame_hash_covers_environment_jitter_and_taa_state() {
        let scene = frame(vec![boxed(10, [0.0, 0.0, 5.0], 0.5)], 1.0, camera(0.0, 0.0));
        let cam = scene.snapshot.camera;
        let csm = csm_data(&cam, 1.0, [0.0; 3]);
        let batches = batch_scene(&scene, &HashMap::new(), &mut |_| None);
        let base = FrameHashInputs {
            frame_id: 1,
            width: 64,
            height: 64,
            batches: &batches,
            ui: &[],
            glyphs: &[],
            glyph_atlas: None,
            shadows_enabled: true,
            camera_world_m: [0.0; 3],
            csm: &csm,
            post_fx: PostFxSettings::default(),
            animation_time: 0.0,
            skin_frames: &[],
            environment: EnvironmentSettings::default(),
            jitter_px: [0.0, 0.0],
            taa_history_valid: false,
            material_digest: 0,
        };
        let base_hash = frame_data_hash(&base);
        assert_eq!(base_hash, frame_data_hash(&base));

        let env = EnvironmentSettings {
            ibl_strength: 0.5,
            ..EnvironmentSettings::default()
        };
        let hash =
            |environment: EnvironmentSettings, jitter_px: [f32; 2], valid: bool, digest: u64| {
                frame_data_hash(&FrameHashInputs {
                    environment,
                    jitter_px,
                    taa_history_valid: valid,
                    material_digest: digest,
                    ..FrameHashInputs {
                        frame_id: base.frame_id,
                        width: base.width,
                        height: base.height,
                        batches: base.batches,
                        ui: base.ui,
                        glyphs: base.glyphs,
                        glyph_atlas: base.glyph_atlas,
                        shadows_enabled: base.shadows_enabled,
                        camera_world_m: base.camera_world_m,
                        csm: base.csm,
                        post_fx: base.post_fx,
                        animation_time: base.animation_time,
                        skin_frames: base.skin_frames,
                        environment: base.environment,
                        jitter_px: base.jitter_px,
                        taa_history_valid: base.taa_history_valid,
                        material_digest: base.material_digest,
                    }
                })
            };
        assert_ne!(
            base_hash,
            hash(env, [0.0, 0.0], false, 0),
            "ibl strength participates"
        );
        let mut sky = EnvironmentSettings::default();
        sky.sky_top[0] += 0.1;
        assert_ne!(
            base_hash,
            hash(sky, [0.0, 0.0], false, 0),
            "sky_top participates"
        );
        assert_ne!(
            base_hash,
            hash(EnvironmentSettings::default(), [0.25, -0.25], false, 0),
            "jitter participates"
        );
        assert_ne!(
            base_hash,
            hash(EnvironmentSettings::default(), [0.0, 0.0], true, 0),
            "taa history flag participates"
        );
    }

    #[test]
    fn bloom_size_is_a_quarter_resolution_floored_at_one_pixel() {
        assert_eq!(bloom_size(1920, 1080), (480, 270));
        assert_eq!(bloom_size(64, 64), (16, 16));
        assert_eq!(bloom_size(4, 4), (1, 1));
        assert_eq!(bloom_size(7, 3), (1, 1));
        assert_eq!(bloom_size(0, 0), (1, 1));
    }

    #[test]
    fn blur_step_data_steps_one_texel_along_one_axis() {
        let horizontal = blur_step_data((16, 8), true);
        assert_eq!(horizontal, [1.0 / 16.0, 0.0, 0.0, 0.0]);
        let vertical = blur_step_data((16, 8), false);
        assert_eq!(vertical, [0.0, 1.0 / 8.0, 0.0, 0.0]);
        // Zero sizes count as one pixel instead of dividing by zero.
        assert_eq!(blur_step_data((0, 0), true), [1.0, 0.0, 0.0, 0.0]);
        assert_eq!(blur_step_data((0, 0), false), [0.0, 1.0, 0.0, 0.0]);
    }

    #[test]
    fn animation_time_sanitises_negative_and_non_finite_values() {
        assert_eq!(sanitize_animation_time(0.0), 0.0);
        assert_eq!(sanitize_animation_time(-0.0), 0.0);
        assert_eq!(sanitize_animation_time(-2.5), 0.0);
        assert_eq!(sanitize_animation_time(f32::NAN), 0.0);
        assert_eq!(sanitize_animation_time(f32::INFINITY), 0.0);
        assert_eq!(sanitize_animation_time(f32::NEG_INFINITY), 0.0);
        assert_eq!(sanitize_animation_time(1.25), 1.25);
    }

    #[test]
    fn pose_blends_attach_per_instance_clocks_and_sanitise_inputs() {
        let mut first = instance(30, [0.0, 0.0, 10.0]);
        first.id = EntityId::new(7);
        let mut second = instance(30, [1.0, 0.0, 10.0]);
        second.id = EntityId::new(8);
        let mut third = instance(30, [2.0, 0.0, 10.0]);
        third.id = EntityId::new(9);
        let scene = frame(vec![first, second, third], 0.0, camera(0.0, 0.0));
        let materials = BatchMaterials::default();
        let mut model_source = |asset| {
            (asset == 30).then_some(ModelBinding {
                model: ModelId(2),
                skinned: true,
            })
        };
        let mut pose_source = |entity_id| match entity_id {
            7 => Some(([0.5, 1.5, 0.0, 0.0], [0.75, 0.25, 0.0, 0.0])),
            8 => Some(([0.5, 1.5, 0.0, 0.0], [0.0, 1.0, 0.0, 0.0])),
            9 => Some(([0.5, 1.5, 2.5, 0.0], [0.5, 0.25, 0.25, 0.0])),
            _ => None,
        };
        let batches =
            batch_scene_with_pose(&scene, &materials, &mut model_source, &mut pose_source, 0.0);
        assert_eq!(batches.models.len(), 1);
        let instances = &batches.models[0].instances;
        assert_eq!(instances.len(), 3);
        assert_eq!(instances[0].pose_times, [0.5, 1.5, 0.5, 0.5]);
        assert_eq!(instances[0].pose_weights, [0.75, 0.25, 0.0, 0.0]);
        // A zero primary weight compacts the surviving pose into slot 0.
        assert_eq!(instances[1].pose_times, [1.5, 1.5, 1.5, 1.5]);
        assert_eq!(instances[1].pose_weights, [1.0, 0.0, 0.0, 0.0]);
        // Three active clips keep three slots with normalized weights.
        assert_eq!(instances[2].pose_times, [0.5, 1.5, 2.5, 0.5]);
        assert_eq!(instances[2].pose_weights, [0.5, 0.25, 0.25, 0.0]);

        // Without a pose entry, instances sample `default_pose_time` as one pose.
        let mut model_source = |asset| {
            (asset == 30).then_some(ModelBinding {
                model: ModelId(2),
                skinned: true,
            })
        };
        let mut none_source = |_| None;
        let defaulted =
            batch_scene_with_pose(&scene, &materials, &mut model_source, &mut none_source, 2.5);
        let record = defaulted.models[0].instances[0];
        assert_eq!(record.pose_times, [2.5; 4]);
        assert_eq!(record.pose_weights, [1.0, 0.0, 0.0, 0.0]);

        // Non-finite weights drop, non-finite clocks collapse to 0, remaining
        // weights normalize, and empty requests fall back to a single pose.
        assert_eq!(
            sanitize_pose_mix([f32::NAN, 1.0, 2.0, 3.0], [f32::NAN, 1.0, 3.0, 0.0]),
            ([1.0, 2.0, 1.0, 1.0], [0.25, 0.75, 0.0, 0.0])
        );
        let (times, weights) = sanitize_pose_mix([f32::NAN, 1.0, 2.0, 3.0], [1.0, 1.0, 2.0, 1.0]);
        assert_eq!(times, [0.0, 1.0, 2.0, 3.0]);
        for (got, expected) in weights.iter().zip([0.2, 0.2, 0.4, 0.2]) {
            assert!((got - expected).abs() < 1.0e-6, "weights={weights:?}");
        }
        assert_eq!(
            sanitize_pose_mix([0.5, 1.0, 2.0, 3.0], [0.0, 0.0, 0.0, 0.0]),
            ([0.5; 4], [1.0, 0.0, 0.0, 0.0])
        );
        let (times, weights) =
            sanitize_pose_mix([0.5, f32::INFINITY, 2.0, 3.0], [1.0, 1.0, 2.0, 1.0]);
        assert_eq!(times, [0.5, 0.0, 2.0, 3.0]);
        for (got, expected) in weights.iter().zip([0.2, 0.2, 0.4, 0.2]) {
            assert!((got - expected).abs() < 1.0e-6, "weights={weights:?}");
        }
        // Inactive slots reuse the primary clock so pose-group keys stay stable.
        assert_eq!(
            sanitize_pose_mix([0.5, 9.0, 9.0, 9.0], [1.0, 0.0, 0.0, 0.0]),
            ([0.5; 4], [1.0, 0.0, 0.0, 0.0])
        );
    }
}
