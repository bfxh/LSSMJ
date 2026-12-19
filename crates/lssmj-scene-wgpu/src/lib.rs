//! Real 3D scene backend for LSSMJ on wgpu 30.
//!
//! A small-scene renderer, not a game engine. Geometry is drawn through
//! instanced batches: every non-model instance (box, capsule approximation, or
//! instance without a shape) is one `BoxInstance` record rendered from an
//! immutable indexed unit cube scaled by half extents along the instance's
//! local axes; every
//! instance bound to a loaded [`lssmj_assets::ModelAsset`] is one
//! `ModelInstance` record rendered from that model's immutable rest
//! vertex/index buffers (now including per-vertex tangents). Per-instance data
//! is never expanded into per-vertex geometry on the CPU. Opaque batches are
//! grouped by material asset and, for models, by `(material, ModelId)`;
//! instances of the same asset/model merge into one `draw_indexed` call.
//!
//! Models with a skin are posed on the GPU: a read-only storage buffer per
//! skinned model holds the column-major `jointGlobal * inverseBind` matrices
//! from [`lssmj_assets::ModelAsset::gpu_skin_frame`], uploaded once per frame
//! from the current [`SceneWgpuBackend::set_animation_time`] clock and shared
//! by the main, transparent and shadow passes. The vertex shader does 4-weight
//! LBS on positions, normals and tangents (zero weight sums keep the rest
//! pose). [`SceneWgpuBackend::apply_assets`] validates materials/textures
//! first, then builds the new material set and mesh cache and swaps both
//! atomically; a failed call leaves the old GPU resources and library snapshot
//! untouched.
//!
//! # Shading
//!
//! Surfaces use Cook-Torrance GGX PBR lit by one fixed directional light
//! (`LIGHT_RADIANCE`) plus procedural image-based lighting. Materials bind an
//! sRGB base-colour texture and a **linear** (`Rgba8Unorm`) tangent-space
//! normal map (1x1 flat fallback) scaled by `normal_strength`; the fragment
//! shader builds an orthonormal TBN frame from the per-vertex tangent (unit
//! cube faces carry per-face tangents, models carry glTF `TANGENT` or
//! generated tangents) and perturbs the geometric normal for direct light,
//! IBL and shadows. IBL samples a procedural environment baked on the CPU at
//! construction / [`SceneWgpuBackend::set_environment`]: a `16x16x6` diffuse
//! irradiance cube and a `64x64x6`, 5-mip prefiltered specular cube (lod =
//! `roughness * 4`), both `Rgba16Float`, scaled by
//! `EnvironmentSettings::ibl_strength * MaterialSpec::ibl_scale`.
//!
//! # Transparency
//!
//! Materials with `alpha < 1` (or base-colour alpha `< 1`) are transparent.
//! Opaque draws run first with depth write on; transparent boxes/models are
//! then drawn in one globally sorted far-to-near queue (squared distance from
//! the camera, original instance order as stable tie-break, consecutive
//! entries of the same material/model merged into a batch) using dedicated
//! pipelines with `LessEqual` depth test, depth write off and straight-alpha
//! blending, inside the same HDR scene pass. Transparent instances are never
//! drawn into the CSM shadow maps (only opaque geometry casts shadows).
//! Transparent instances carry the same per-instance rotation as opaque ones.
//!
//! # Instance rotation
//!
//! Every box, static model and GPU-skinned model instance is oriented by
//! `InstanceView.rotation` (unit quaternion `[x, y, z, w]`; `None` is
//! identity). Each frame [`lssmj_view::interpolate_rotation`] blends
//! `prev_rotation` towards `rotation` by `frame.alpha`; the batch builder
//! normalises the result and falls back to identity for non-finite or
//! near-zero-length quaternions, then uploads it in the per-instance record
//! (`BoxInstance.rotation` at location 6, `ModelInstance.rotation` at
//! location 8) for opaque and transparent batches alike. Boxes (and the
//! capsule approximation, which shares the unit-cube path) scale the unit cube
//! by `half` along the instance's local axes and then rotate:
//! `center + rotate(q, vertex.pos * half)`. Model instances ignore
//! [`lssmj_view::ShapeView`]: static models rotate the rest vertex, skinned
//! models run LBS first and rotate the posed vertex, then translate. The main
//! pass rotates normals and tangents by the same quaternion, and the CSM
//! shadow passes apply the identical position transform, so opaque,
//! transparent, static-model, skinned-model and shadow rendering agree.
//!
//! # CSM shadows
//!
//! Shadows use 3 cascades of fixed 2048x2048 `Depth32Float` maps (48 MiB
//! total). View-depth splits follow the practical split scheme
//! (`lambda = 0.65`, shadow distance capped at 80 m; see [`CsmSplits`]). Each
//! cascade fits an orthographic light matrix around the padded world AABB of
//! its frustum slice with texel-snapped translation. Cascade selection uses a
//! 3x3 PCF lookup; near each split the last 15% of the cascade's depth span
//! blends the current cascade with the next one's 3x3 PCF by `smoothstep`, and
//! the final cascade fades to fully unshadowed across its band (no hard
//! seams). `set_shadows_enabled(false)` skips the CSM passes and disables
//! shadow lookups.
//!
//! # Frame pipeline
//!
//! 1. CSM shadow passes (opaque geometry only).
//! 2. HDR scene pass (opaque then sorted transparent) into an offscreen
//!    `Rgba16Float` colour target (documented `Rgba8Unorm` fallback when the
//!    adapter cannot filter `Rgba16Float`) with MRT attachments: full colour,
//!    indirect-only colour (IBL/ambient), geometric world normal
//!    (`Rgba16Float`), plus `Depth32Float` depth. The projection matrix
//!    includes the Halton(2,3) subpixel TAA jitter when `taa_enabled`; HUD/UI
//!    is never jittered.
//! 3. SSAO at half resolution (16 deterministic hemisphere samples rotated by
//!    interleaved gradient noise, depth/normal reconstruction,
//!    `Rgba8Unorm`), separable 9-tap H/V blur, then AO apply:
//!    `colour' = (colour - indirect) + indirect * (1 - ssao_strength * (1 - ao))`
//!    so only the indirect/IBL term is darkened (direct light, direct
//!    specular and emissive are untouched). `ssao_strength == 0` is a no-op.
//! 4. TAA resolve: reprojects the current depth-reconstructed position with
//!    the previous frame's view-projection, rejects out-of-range / background
//!    / depth-mismatched history, blends `0.1` current + `0.9` history. First
//!    frame, resize, TAA toggle, camera jumps (matrix delta > 0.05 or camera
//!    world move > 2 m) and disabled TAA reset history so the current frame
//!    passes through. History colour and previous depth are copied each
//!    enabled frame.
//! 5. Bloom chain at ~1/4 resolution: bright-pass extract/downsample,
//!    horizontal and vertical 9-tap Gaussian blur (skipped when
//!    `bloom_strength == 0`).
//! 6. DOF pass: linear view depth -> circle of confusion around
//!    `focus_distance_m` scaled by `aperture` and `dof_strength`; 9-tap disc
//!    blur when `dof_strength > 0`, otherwise exact pass-through.
//! 7. Composite: exposure, bloom, vignette, deterministic grain, ACES tone
//!    curve, linear colour to the sRGB surface.
//! 8. HUD/glyph passes straight onto the surface (never post-processed).
//!
//! All size-dependent targets and bind groups are rebuilt on
//! [`SceneWgpuBackend::resize`], which also resets TAA history.
//!
//! # Intentional limitations
//!
//! No global illumination beyond the procedural IBL approximation, no
//! real-time PCSS/soft area shadows (CSM uses fixed 3x3 PCF with cascade
//! blending), no screen-space reflections, no TAA history compression
//! (history is full-precision `Rgba16Float`), no motion vectors (reprojection
//! is depth-based; fast sub-pixel motion and disocclusions fall back to the
//! current frame), no CoC-weighted DOF gather (simple 9-tap disc; foreground
//! can bleed onto blurred background), point lights, per-instance scale
//! (instances rotate and translate only; box size comes from `half`), morph
//! targets, multi-material model groups, blending multiple animation
//! clips, HDR surface output, and physics. A capsule's unit-cube
//! approximation is what casts its shadow unless the asset carries a model.
//!
//! Surface textures cannot be read back, so [`lssmj_view::FrameOutput`]'s
//! `pixels_hash` is a stable FNV1a64 hash of the draw data (opaque and
//! transparent batches with material keys/order, model ids, centres, half
//! extents, tints, per-instance rotation quaternions and instance counts; the
//! uploaded skin palettes' joint
//! matrices; the CSM splits and light matrices; camera forward; HUD vertices;
//! glyph vertices with UVs/colors; glyph atlas identity; the shadow toggle;
//! camera world origin; the effective clamped [`PostFxSettings`] including
//! SSAO/DOF/focus/aperture/TAA; the clamped [`EnvironmentSettings`]; the TAA
//! jitter and history-valid flag; a digest of the material table (normal
//! texture/strength, alpha, IBL scale, ...) and the animation time), not a
//! pixel hash.

#![forbid(unsafe_code)]
#![deny(missing_docs)]

mod environment;
mod geometry;
mod glass;
mod overlay;

use std::collections::HashMap;
use std::num::NonZeroU64;

use environment::{GeneratedCubemap, generate_irradiance_cubemap, generate_specular_cubemap};
use geometry::{
    BatchMaterial, BatchMaterials, BoxInstance, CsmData, CubeVertex, GlyphAtlasKey, Mat4,
    ModelBinding, ModelVertexGpu, SceneBatches, TransparentBatch, UiGlyphVertexGpu, UiVertexGpu,
};
use lssmj_assets::{AssetLibrary, ImageAsset, MaterialSpec, ModelAsset, ModelId, TextureId};
use lssmj_ui::{GlyphVertex, UiAtlasPage, UiVertex};
use lssmj_view::{CameraState, FrameOutput, SceneFrame, ViewBackend, ViewError};
use wgpu::util::DeviceExt;

pub use environment::EnvironmentSettings;
pub use geometry::{CsmSplits, PostFxSettings};
pub use overlay::UiImage;

/// Depth format used by the main depth buffer and all cascade shadow maps.
const DEPTH_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Depth32Float;
/// Byte size of the group-0 main `Globals` uniform (84 floats).
const GLOBALS_SIZE: u64 = 336;
/// Byte size of the group-0 shadow `ShadowGlobals` uniform (20 floats).
const SHADOW_GLOBALS_SIZE: u64 = 80;
/// Byte size of the group-1 `Material` uniform (16 floats).
const MATERIAL_SIZE: u64 = 64;
/// Byte size of one skin palette matrix (column-major mat4x4<f32>).
const SKIN_MATRIX_SIZE: u64 = 64;
/// Maximum number of distinct four-clock pose groups uploaded per skinned
/// model in one frame. Each group stores four pose palettes (primary plus up
/// to three blended poses), so a model's palette buffer is
/// `MAX_SKIN_POSE_GROUPS * 4 * joint_count` matrices. Instances beyond the cap
/// fall back to the first uploaded group.
const MAX_SKIN_POSE_GROUPS: usize = 8;
/// Number of skeletal poses blended per instance (mirrors the four-slot GPU
/// instance layout).
pub const MAX_POSE_BLEND_POSES: usize = 4;
/// Byte size of the composite-pass `PostParams` uniform (8 floats).
const POST_UNIFORM_SIZE: u64 = 32;
/// Byte size of one blur (bloom or AO) `BlurParams` uniform (4 floats).
const BLUR_UNIFORM_SIZE: u64 = 16;
/// Byte size of the `SsaoParams` uniform (40 floats).
const SSAO_UNIFORM_SIZE: u64 = 160;
/// Byte size of the `TaaParams` uniform (48 floats).
const TAA_UNIFORM_SIZE: u64 = 192;
/// Byte size of the `DofParams` uniform (8 floats).
const DOF_UNIFORM_SIZE: u64 = 32;
/// Base-colour asset textures are uploaded with this sRGB format.
const TEXTURE_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8UnormSrgb;
/// Normal-map asset textures are uploaded with this linear format.
const NORMAL_TEXTURE_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8Unorm;
/// World-normal MRT attachment format (read with `textureLoad`, never filtered).
const NORMAL_TARGET_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba16Float;
/// Half-resolution SSAO / blur target format.
const AO_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8Unorm;
/// Flat tangent-space normal fallback: (0.5, 0.5, 1.0, 1.0) in linear RGBA8.
const FLAT_NORMAL_RGBA: [u8; 4] = [128, 128, 255, 255];
/// Procedural cubemap format.
const ENV_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba16Float;
/// Largest camera-world translation delta (metres) before TAA history resets.
const TAA_CAMERA_JUMP_TRANSLATION_M: f32 = 2.0;
/// Largest per-element unjittered view-projection delta before TAA resets.
const TAA_CAMERA_JUMP_MATRIX_DELTA: f32 = 0.05;

/// Per-instance multi-pose skeletal blend keyed by the scene entity id
/// (`InstanceSpec::id` / `InstanceView::id`).
///
/// Up to [`MAX_POSE_BLEND_POSES`] poses are sampled at their own clocks and
/// linearly combined per vertex: `normalized_sum(weights[i] * pose[i])` for
/// positions, normals and tangents in both the main pass and the CSM shadow
/// passes. Weights are sanitized (non-finite / negative weights drop, the rest
/// normalize to sum to `1`); an all-zero request collapses to a single pose at
/// `times_s[0]`. See also [`SceneWgpuBackend::set_pose_mixes`].
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PoseMix {
    /// Scene entity id of the instance to blend.
    pub entity_id: u64,
    /// Clip clocks in seconds for each pose slot (slot 0 is the primary pose).
    pub times_s: [f32; MAX_POSE_BLEND_POSES],
    /// Blend weights for each pose slot.
    pub weights: [f32; MAX_POSE_BLEND_POSES],
}

/// Per-instance dual-clip skeletal pose blend keyed by the scene entity id
/// (`InstanceSpec::id` / `InstanceView::id`).
///
/// Convenience two-pose form of [`PoseMix`]: palette A sampled at `time_a_s`
/// and palette B sampled at `time_b_s`, blended as
/// `(1 - weight_b) * A + weight_b * B`. Passed to
/// [`SceneWgpuBackend::set_pose_blends`]; use [`SceneWgpuBackend::set_pose_mixes`]
/// for three or four simultaneous poses.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PoseBlend {
    /// Scene entity id of the instance to blend.
    pub entity_id: u64,
    /// Clip A clock in seconds (the primary pose).
    pub time_a_s: f32,
    /// Clip B clock in seconds (the incoming pose).
    pub time_b_s: f32,
    /// Blend weight of clip B (`0..=1`).
    pub weight_b: f32,
}

/// Depth-tested PBR renderer (instanced boxes and models with GPU skinning)
/// with normal mapping, procedural IBL, a 3-cascade blended CSM shadow map,
/// a sorted transparent pass, an HDR post-processing chain (half-res SSAO,
/// TAA, bloom, DOF, exposure, vignette, grain, ACES composite), and a 2D HUD
/// overlay, presenting to a wgpu surface.
///
/// The caller owns the window and the `wgpu::Surface<'static>`; this backend
/// owns the swapchain configuration, pipelines, GPU material/texture and
/// environment-cubemap resources, the immutable mesh cache, the CSM shadow
/// maps, the offscreen G-buffer/HDR/SSAO/TAA/DOF/bloom targets, and per-frame
/// uploads. Width and height must be non-zero at construction;
/// [`SceneWgpuBackend::resize`] ignores zero sizes.
pub struct SceneWgpuBackend {
    surface: wgpu::Surface<'static>,
    config: wgpu::SurfaceConfiguration,
    device: wgpu::Device,
    queue: wgpu::Queue,
    scene: SceneGpu,
    ui_pipeline: wgpu::RenderPipeline,
    glyph_pipeline: wgpu::RenderPipeline,
    glyph_atlas_layout: wgpu::BindGroupLayout,
    glyph_sampler: wgpu::Sampler,
    post: PostResources,
    post_targets: PostTargets,
    glass_renderer: glass::GlassRenderer,
    glass_targets: Option<glass::GlassTargets>,
    glass_packed: Vec<lssmj_glass::PackedGlassSurface>,
    glass_hash: u64,
    ui_image_renderer: overlay::UiImageRenderer,
    backdrop_image_renderer: overlay::UiImageRenderer,
    backdrop_images: Vec<UiImage>,
    backdrop_layers: Vec<overlay::GpuUiImage>,
    backdrop_dirty: bool,
    backdrop_hash: u64,
    ui_images: Vec<UiImage>,
    ui_image_layers: Vec<overlay::GpuUiImage>,
    ui_images_dirty: bool,
    ui_images_hash: u64,
    ui_foreground_images: Vec<UiImage>,
    ui_foreground_layers: Vec<overlay::GpuUiImage>,
    ui_foreground_dirty: bool,
    ui_foreground_hash: u64,
    ui_vertices: Vec<UiVertex>,
    glyph_vertices: Vec<GlyphVertex>,
    glyph_atlas: Option<UiAtlasPage>,
    overlay_ui_vertices: Vec<UiVertex>,
    overlay_glyph_vertices: Vec<GlyphVertex>,
    overlay_glyph_atlas: Option<UiAtlasPage>,
    glyph_atlas_gpu: Option<GpuGlyphAtlas>,
    adapter_name: String,
    camera_world_mm: [i64; 3],
    camera_world_m: [f32; 3],
    shadows_enabled: bool,
    post_fx: PostFxSettings,
    animation_time: f32,
    pose_mixes: HashMap<u64, PoseMix>,
}

impl SceneWgpuBackend {
    /// Creates the backend from an instance and a surface created from it.
    ///
    /// `surface` must be `'static` (usually an `Arc<Window>`). The swapchain
    /// prefers FIFO present mode and an sRGB format. Returns an error string on
    /// zero size, missing adapter/device, or missing surface formats.
    ///
    /// The offscreen HDR target format is chosen once from the adapter's
    /// format features: `Rgba16Float` when it is renderable and filterable,
    /// otherwise `Rgba8Unorm` (highlights clamp at 1.0 and bloom runs on LDR
    /// values).
    pub fn new(
        instance: &wgpu::Instance,
        surface: wgpu::Surface<'static>,
        width: u32,
        height: u32,
    ) -> Result<Self, String> {
        if width == 0 || height == 0 {
            return Err("surface size must be non-zero".to_owned());
        }
        let adapter = pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
            compatible_surface: Some(&surface),
            ..wgpu::RequestAdapterOptions::default()
        }))
        .map_err(|error| format!("request_adapter: {error:?}"))?;
        let (device, queue) = request_device_blocking(&adapter, "lssmj-scene-wgpu")?;

        let caps = surface.get_capabilities(&adapter);
        let format = preferred_format(&caps.formats)
            .ok_or_else(|| "surface reports no formats".to_owned())?;
        let present_mode = if caps.present_modes.contains(&wgpu::PresentMode::Fifo) {
            wgpu::PresentMode::Fifo
        } else {
            caps.present_modes
                .first()
                .copied()
                .unwrap_or(wgpu::PresentMode::Fifo)
        };
        let alpha_mode = caps
            .alpha_modes
            .first()
            .copied()
            .unwrap_or(wgpu::CompositeAlphaMode::Opaque);
        let config = wgpu::SurfaceConfiguration {
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
            format,
            color_space: wgpu::SurfaceColorSpace::Auto,
            width,
            height,
            present_mode,
            desired_maximum_frame_latency: 2,
            alpha_mode,
            view_formats: Vec::new(),
        };
        surface.configure(&device, &config);

        let hdr_format = select_hdr_format(&adapter);
        let shader = device.create_shader_module(wgpu::include_wgsl!("shader.wgsl"));
        let post_shader = device.create_shader_module(wgpu::include_wgsl!("post.wgsl"));
        let scene = SceneGpu::new(&device, &queue, &shader, hdr_format)?;
        let ui_pipeline = create_ui_pipeline(&device, &shader, format);
        let glyph_shader = device.create_shader_module(wgpu::include_wgsl!("glyph.wgsl"));
        let glyph_atlas_layout = glyph_atlas_layout(&device);
        let glyph_sampler = create_glyph_sampler(&device);
        let glyph_pipeline =
            create_glyph_pipeline(&device, &glyph_shader, &glyph_atlas_layout, format);
        let post = PostResources::new(&device, &post_shader, hdr_format, format);
        let post_targets = post.build_targets(&device, &queue, width, height);
        let glass_renderer = glass::GlassRenderer::new(&device, format, hdr_format);
        let ui_image_renderer = overlay::UiImageRenderer::new(&device, format);
        let backdrop_image_renderer =
            overlay::UiImageRenderer::new(&device, glass::GLASS_BACKDROP_FORMAT);
        let camera_world_mm = [0i64; 3];
        let camera_world_m = geometry::camera_world_m_from_mm(camera_world_mm);

        Ok(Self {
            surface,
            config,
            device,
            queue,
            scene,
            ui_pipeline,
            glyph_pipeline,
            glyph_atlas_layout,
            glyph_sampler,
            post,
            post_targets,
            glass_renderer,
            glass_targets: None,
            glass_packed: Vec::new(),
            glass_hash: 0,
            ui_image_renderer,
            backdrop_image_renderer,
            backdrop_images: Vec::new(),
            backdrop_layers: Vec::new(),
            backdrop_dirty: false,
            backdrop_hash: 0,
            ui_images: Vec::new(),
            ui_image_layers: Vec::new(),
            ui_images_dirty: false,
            ui_images_hash: 0,
            ui_foreground_images: Vec::new(),
            ui_foreground_layers: Vec::new(),
            ui_foreground_dirty: false,
            ui_foreground_hash: 0,
            ui_vertices: Vec::new(),
            glyph_vertices: Vec::new(),
            glyph_atlas: None,
            overlay_ui_vertices: Vec::new(),
            overlay_glyph_vertices: Vec::new(),
            overlay_glyph_atlas: None,
            glyph_atlas_gpu: None,
            adapter_name: adapter.get_info().name,
            camera_world_mm,
            camera_world_m,
            shadows_enabled: true,
            post_fx: PostFxSettings::default(),
            animation_time: 0.0,
            pose_mixes: HashMap::new(),
        })
    }

    /// Reconfigures the swapchain and rebuilds every size-dependent offscreen
    /// target (G-buffer colour/indirect/normal/depth, SSAO and blur targets,
    /// TAA resolved/history colour and previous depth, DOF target, bloom
    /// targets) and their bind groups, refreshing the bloom and AO blur
    /// uniforms for the new texel sizes, and resets TAA history.
    ///
    /// Zero sizes are ignored, matching the surface backend. The three fixed
    /// 2048x2048 cascade shadow maps and the cached glyph atlas texture are
    /// independent of the window size and are not recreated; the procedural
    /// environment cubemaps are regenerated from the current
    /// [`EnvironmentSettings`], and cascade light matrices are rebuilt each
    /// `submit` from the frame camera.
    pub fn resize(&mut self, width: u32, height: u32) {
        if width == 0 || height == 0 {
            return;
        }
        self.config.width = width;
        self.config.height = height;
        self.surface.configure(&self.device, &self.config);
        self.post_targets = self
            .post
            .build_targets(&self.device, &self.queue, width, height);
        // Glass targets are rebuilt lazily at the new size on the next glass
        // frame (or stay absent when no glass is used).
        self.glass_targets = None;
        if !self.ui_images.is_empty() {
            self.ui_images_dirty = true;
        }
        if !self.ui_foreground_images.is_empty() {
            self.ui_foreground_dirty = true;
        }
        if !self.backdrop_images.is_empty() {
            self.backdrop_dirty = true;
        }
        // Regenerate the procedural environment cubemaps from the current
        // settings on resize (deterministic; keeps the environment bind group
        // in sync with the rebuilt post/size state).
        let environment = self.scene.environment();
        self.scene
            .set_environment(&self.device, &self.queue, environment);
        // History textures are rebuilt at the new size; restart TAA fresh.
        self.scene.reset_taa();
    }

    /// Current swapchain width in pixels.
    pub fn width(&self) -> u32 {
        self.config.width
    }

    /// Current swapchain height in pixels.
    pub fn height(&self) -> u32 {
        self.config.height
    }

    /// Swapchain texture format (sRGB when the surface offers one).
    pub fn format(&self) -> wgpu::TextureFormat {
        self.config.format
    }

    /// Name of the adapter the backend renders with.
    pub fn adapter_name(&self) -> &str {
        &self.adapter_name
    }

    /// Copies the HUD layers of `ui`; they are drawn by the next `submit`.
    ///
    /// Copies the flat vertices ([`lssmj_ui::UiCanvas::vertices`]), the
    /// textured glyph vertices ([`lssmj_ui::UiCanvas::glyph_vertices`]) and the
    /// glyph atlas page snapshot ([`lssmj_ui::UiCanvas::atlas_page`]).
    /// Coordinates stay in physical pixels and are mapped to NDC with the
    /// viewport current at submit time, so the same copy follows a resize
    /// without being re-uploaded.
    ///
    /// The atlas page becomes an `R8Unorm` texture plus a linear clamp-to-edge
    /// sampler bind group on the next `submit`. The GPU texture and bind group
    /// are cached by the page's dimensions, version and pixel data (the
    /// `GlyphAtlasKey` built in `geometry`): unchanged pages are neither
    /// re-created nor re-uploaded, while a new version, changed pixels or a
    /// different page size rebuilds the texture and bind group. Pages with a
    /// zero dimension, dimensions beyond the device limit, or a byte length
    /// other than `width * height` are ignored and the glyph layer is skipped
    /// for them.
    pub fn set_ui(&mut self, ui: &lssmj_ui::UiCanvas) {
        self.ui_vertices.clear();
        self.ui_vertices.extend_from_slice(ui.vertices());
        self.glyph_vertices.clear();
        self.glyph_vertices.extend_from_slice(ui.glyph_vertices());
        self.glyph_atlas = ui.atlas_page().cloned();
    }

    /// Drops the stored HUD vertices (flat and glyph) and the atlas page
    /// snapshot; the next `submit` draws no overlay. The cached GPU atlas
    /// texture is kept so a later frame with the same atlas reuses it.
    pub fn clear_ui(&mut self) {
        self.ui_vertices.clear();
        self.glyph_vertices.clear();
        self.glyph_atlas = None;
        self.overlay_ui_vertices.clear();
        self.overlay_glyph_vertices.clear();
        self.overlay_glyph_atlas = None;
    }

    /// Copies a second HUD canvas drawn **after** the base HUD/glyph pass.
    ///
    /// Unlike rects inside the base HUD (whose flat geometry is drawn before
    /// all glyphs), the overlay layer renders its flat rects first and then
    /// its own glyphs, so floating context menus and popovers can cover base
    /// HUD text with an opaque panel and still render readable text on top.
    /// Overlay glyphs share the base glyph atlas pipeline.
    pub fn set_ui_overlay(&mut self, ui: &lssmj_ui::UiCanvas) {
        self.overlay_ui_vertices.clear();
        self.overlay_ui_vertices.extend_from_slice(ui.vertices());
        self.overlay_glyph_vertices.clear();
        self.overlay_glyph_vertices
            .extend_from_slice(ui.glyph_vertices());
        self.overlay_glyph_atlas = ui.atlas_page().cloned();
    }

    /// Drops the overlay HUD layer (menus/popovers) for the next `submit`.
    pub fn clear_ui_overlay(&mut self) {
        self.overlay_ui_vertices.clear();
        self.overlay_glyph_vertices.clear();
        self.overlay_glyph_atlas = None;
    }

    /// Copies the Liquid Glass panels of `canvas`; they are drawn by the next
    /// `submit` below the HUD/glyph layers.
    ///
    /// The panels are packed with the canvas quality tier and accessibility
    /// overrides and sorted by `z` (stable insertion order for ties). When at
    /// least one valid panel is present the frame takes the glass path:
    /// 1. the regular post chain (bloom, DOF, composite) writes into an
    ///    offscreen `Rgba8UnormSrgb` backdrop instead of the surface;
    /// 2. the backdrop is downsampled into a 4-level blur pyramid and blitted
    ///    to the surface;
    /// 3. every panel is drawn as a quad expanded by its shadow margin with
    ///    the `glass.wgsl` shader (SDF rounded/squircle panel, shadow, blur
    ///    pyramid sampling, bevel refraction and RGB dispersion, tint with
    ///    luminance adaptation, directional rim/top specular/inner glow,
    ///    grain and dither), using premultiplied-alpha blending;
    /// 4. the existing HUD flat/glyph passes draw on top unchanged.
    ///
    /// Panels only refract the single shared scene/backdrop layer captured
    /// before any glass is drawn (no recursive glass-behind-glass capture in
    /// P1). Calling [`SceneWgpuBackend::clear_glass_ui`] or passing a canvas
    /// with no valid panels returns to the direct composite path with the
    /// original pixel hash.
    pub fn set_glass_ui(&mut self, canvas: &lssmj_glass::GlassCanvas) {
        self.glass_packed = canvas.packed();
        self.glass_hash = lssmj_glass::packed_digest(&self.glass_packed);
    }

    /// Drops all stored glass panels; the next `submit` composites straight
    /// to the surface exactly like a build without glass panels.
    pub fn clear_glass_ui(&mut self) {
        self.glass_packed.clear();
        self.glass_hash = 0;
    }

    /// Number of valid glass panels stored for the next `submit`.
    pub fn glass_surface_count(&self) -> usize {
        self.glass_packed.len()
    }

    /// Replaces the RGBA8 image overlay list drawn by the next `submit`.
    ///
    /// Overlay images are rounded rectangles (optional corner radius) drawn
    /// after glass panels and before the HUD/glyph layers, so editor previews,
    /// thumbnails and icon images sit on top of glass surfaces while text
    /// stays crisp above them. Textures are cached by a digest of rect,
    /// radius, dimensions and pixels; calling this every frame with unchanged
    /// images is cheap. Invalid entries (non-finite rect, zero size, wrong
    /// pixel length, dimensions beyond the device limit) are skipped when the
    /// GPU layers are built. A non-empty list participates in the frame hash.
    pub fn set_ui_images(&mut self, images: Vec<UiImage>) {
        if images.is_empty() {
            self.clear_ui_images();
            return;
        }
        let digest = overlay::ui_images_digest(&images);
        if !self.ui_images_dirty && self.ui_images_hash == digest {
            return;
        }
        self.ui_images = images;
        self.ui_images_hash = digest;
        self.ui_images_dirty = true;
    }

    /// Drops all overlay images; the next `submit` draws none (and the old
    /// frame hash path is restored when no glass panels are present either).
    pub fn clear_ui_images(&mut self) {
        if self.ui_images.is_empty() && self.ui_image_layers.is_empty() {
            return;
        }
        self.ui_images.clear();
        self.ui_image_layers.clear();
        self.ui_images_hash = 0;
        self.ui_images_dirty = false;
    }

    /// Number of overlay images stored for the next `submit`.
    pub fn ui_image_count(&self) -> usize {
        self.ui_images.len()
    }

    /// Replaces the foreground RGBA8 image list drawn by the next `submit`.
    ///
    /// Unlike [`SceneWgpuBackend::set_ui_images`], these images are drawn
    /// after the HUD/glyph pass, so a flattened editor UI can paint docked
    /// panel backgrounds first and still show thumbnails and previews on top
    /// of them. Textures use the same digest cache and validation rules.
    pub fn set_ui_foreground_images(&mut self, images: Vec<UiImage>) {
        if images.is_empty() {
            self.clear_ui_foreground_images();
            return;
        }
        let digest = overlay::ui_images_digest(&images);
        if !self.ui_foreground_dirty && self.ui_foreground_hash == digest {
            return;
        }
        self.ui_foreground_images = images;
        self.ui_foreground_hash = digest;
        self.ui_foreground_dirty = true;
    }

    /// Drops all foreground overlay images; the next `submit` draws none.
    pub fn clear_ui_foreground_images(&mut self) {
        if self.ui_foreground_images.is_empty() && self.ui_foreground_layers.is_empty() {
            return;
        }
        self.ui_foreground_images.clear();
        self.ui_foreground_layers.clear();
        self.ui_foreground_hash = 0;
        self.ui_foreground_dirty = false;
    }

    /// Number of foreground overlay images stored for the next `submit`.
    pub fn ui_foreground_image_count(&self) -> usize {
        self.ui_foreground_images.len()
    }

    /// Replaces the backdrop image list drawn **before** the glass pass.
    ///
    /// Backdrop images are composited into the offscreen backdrop target right
    /// after the 3D scene and before the blur pyramid is built, so Liquid Glass
    /// panels genuinely refract, blur and tint this content. Images use the
    /// same validation and digest cache as [`SceneWgpuBackend::set_ui_images`]
    /// and render with the backdrop's sRGB format. They are only drawn on
    /// frames that carry glass panels.
    pub fn set_backdrop_images(&mut self, images: Vec<UiImage>) {
        if images.is_empty() {
            self.clear_backdrop_images();
            return;
        }
        let digest = overlay::ui_images_digest(&images);
        if !self.backdrop_dirty && self.backdrop_hash == digest {
            return;
        }
        self.backdrop_images = images;
        self.backdrop_hash = digest;
        self.backdrop_dirty = true;
    }

    /// Drops all backdrop images; the backdrop target then contains only the
    /// rendered 3D scene.
    pub fn clear_backdrop_images(&mut self) {
        if self.backdrop_images.is_empty() && self.backdrop_layers.is_empty() {
            return;
        }
        self.backdrop_images.clear();
        self.backdrop_layers.clear();
        self.backdrop_hash = 0;
        self.backdrop_dirty = false;
    }

    /// Number of backdrop images stored for the next `submit`.
    pub fn backdrop_image_count(&self) -> usize {
        self.backdrop_images.len()
    }

    fn ensure_ui_images(&mut self) {
        let (width, height) = (self.config.width, self.config.height);
        if self.ui_images_dirty {
            self.ui_image_layers = self.ui_image_renderer.build_layers(
                &self.device,
                &self.queue,
                width,
                height,
                &self.ui_images,
            );
            self.ui_images_dirty = false;
        }
        if self.ui_foreground_dirty {
            self.ui_foreground_layers = self.ui_image_renderer.build_layers(
                &self.device,
                &self.queue,
                width,
                height,
                &self.ui_foreground_images,
            );
            self.ui_foreground_dirty = false;
        }
        if self.backdrop_dirty {
            self.backdrop_layers = self.backdrop_image_renderer.build_layers(
                &self.device,
                &self.queue,
                width,
                height,
                &self.backdrop_images,
            );
            self.backdrop_dirty = false;
        }
    }

    fn ensure_glass_targets(&mut self, width: u32, height: u32) {
        let rebuild = self
            .glass_targets
            .as_ref()
            .is_none_or(|targets| targets.width != width || targets.height != height);
        if rebuild {
            let targets = self
                .glass_renderer
                .build_targets(&self.device, width, height);
            self.glass_targets = Some(targets);
        }
    }

    /// Creates or refreshes the cached GPU glyph atlas for `key`.
    ///
    /// Returns a valid atlas key when an `R8Unorm` texture and bind group are
    /// available for drawing the glyph layer. Called from `submit` only, so
    /// [`SceneWgpuBackend::resize`] never invalidates the atlas.
    fn ensure_glyph_atlas(&mut self) -> Option<GlyphAtlasKey> {
        sync_gpu_glyph_atlas(
            &self.device,
            &self.queue,
            &self.glyph_atlas_layout,
            &self.glyph_sampler,
            &mut self.glyph_atlas_gpu,
            self.glyph_atlas.as_ref(),
        )
    }

    /// Uploads (or replaces) all material, texture and model-mesh GPU resources
    /// from `assets`, and snapshots the library so the next `submit` can
    /// resolve asset -> model bindings and skin frames.
    ///
    /// Only textures actually referenced by a material's
    /// [`lssmj_assets::MaterialSpec::base_color_texture`] or
    /// [`lssmj_assets::MaterialSpec::normal_texture`] are uploaded
    /// (`TextureLibrary` exposes no iteration; unreferenced images would never
    /// be sampled). Base-colour textures use `Rgba8UnormSrgb`; normal maps use
    /// the linear `Rgba8Unorm` format so tangent-space normals are not
    /// gamma-decoded; both use Repeat/Linear sampling and mip level 0 only.
    /// Materials become group-1 bind groups (uniform + base texture + linear
    /// normal texture + sampler; missing textures bind a 1x1 white base / 1x1
    /// flat normal fallback). Instances whose asset has no entry fall back to
    /// [`lssmj_assets::MaterialLibrary::default_material`] (group-1 bind group
    /// `default`) with the legacy palette instance tint.
    ///
    /// The immutable mesh cache uploads, for every loaded model in ascending
    /// [`ModelId`] order, one rest vertex buffer (`pos`/`normal`/`uv`/`joints`
    /// u16x4/`weights` f32x4/`tangent` f32x4 from
    /// [`lssmj_assets::ModelAsset::tangents`]) and one index buffer, plus a
    /// read-only storage skin palette buffer (sized `skin_joint_count * 64`
    /// bytes) and its two bind groups **only** for skinned models with at
    /// least one joint. Transparent materials are batched separately (sorted
    /// far-to-near) after the opaque draw of the same scene pass.
    /// Static models and box-only scenes never allocate skin palettes.
    ///
    /// Validation happens before anything is GPU-side replaced, so a failure
    /// leaves the previous resources (and the previous library snapshot)
    /// untouched:
    /// - [`AssetLibrary::validate`] for material-to-texture and asset-to-model
    ///   references;
    /// - every referenced image must have a consistent `width * height * 4`
    ///   byte layout and fit the device's `max_texture_dimension_2d`;
    /// - every material must pass [`MaterialSpec::clamped`] (values are then
    ///   clamped into the documented PBR ranges by the CPU uniform packer).
    ///
    /// On success the material set (including its bind group cache), the mesh
    /// cache and the `assets` snapshot are swapped in together; the old set is
    /// dropped afterwards.
    pub fn apply_assets(&mut self, assets: &AssetLibrary) -> Result<(), String> {
        self.scene.apply_assets(&self.device, &self.queue, assets)
    }

    /// Sets the camera's world position in millimetres (default `[0, 0, 0]`).
    ///
    /// The app calls this every frame. Instance transforms stay
    /// camera-relative; world positions are `camera_world + camera-relative`
    /// (used by the CSM shadow passes and lookups), so the cascade volumes
    /// follow the camera. Values are clamped to `±`1e5 m after conversion. The
    /// view/projection matrices do not depend on this, so on-screen positions
    /// are unchanged; cascade light matrices are rebuilt on the next `submit`
    /// from the frame camera and this world position.
    pub fn set_camera_world_mm(&mut self, world_mm: [i64; 3]) {
        if self.camera_world_mm == world_mm {
            return;
        }
        self.camera_world_mm = world_mm;
        self.camera_world_m = geometry::camera_world_m_from_mm(world_mm);
    }

    /// Current camera world position in millimetres.
    pub fn camera_world_mm(&self) -> [i64; 3] {
        self.camera_world_mm
    }

    /// Enables or disables the cascaded shadow pass (default enabled).
    ///
    /// When disabled all three CSM shadow passes are skipped and the shader's
    /// `shadow_enabled` uniform is set to 0.0, so nothing occludes. When
    /// enabled each cascade draws every opaque instanced batch (boxes, static
    /// models and GPU-skinned models); transparent materials are excluded
    /// from the shadow maps (only opaque geometry casts shadows).
    pub fn set_shadows_enabled(&mut self, enabled: bool) {
        self.shadows_enabled = enabled;
    }

    /// Whether the cascaded shadow pass is enabled.
    pub fn shadows_enabled(&self) -> bool {
        self.shadows_enabled
    }

    /// Sets the post-processing parameters used by the next `submit`.
    ///
    /// The value is stored clamped via [`PostFxSettings::clamp`], so
    /// [`SceneWgpuBackend::post_fx`] returns the effective in-range settings:
    /// finite out-of-range fields clamp to the nearest bound, non-finite fields
    /// fall back to their defaults. With `bloom_strength == 0.0` the bloom
    /// passes are skipped while the composite, vignette and grain still run;
    /// `vignette == 0.0` and `grain == 0.0` leave the image untouched.
    /// `ssao_strength == 0.0` disables AO darkening, `dof_strength == 0.0`
    /// passes the HDR image through the DOF pass unchanged, and
    /// `taa_enabled == false` disables jitter and temporal accumulation.
    pub fn set_post_fx(&mut self, settings: PostFxSettings) {
        self.post_fx = settings.clamp();
    }

    /// Effective post-processing settings: the clamped value last passed to
    /// [`SceneWgpuBackend::set_post_fx`], or [`PostFxSettings::default`].
    pub fn post_fx(&self) -> PostFxSettings {
        self.post_fx
    }

    /// Replaces the IBL environment and regenerates the procedural
    /// irradiance / prefiltered specular cubemaps on the GPU immediately.
    ///
    /// The value is stored clamped via [`EnvironmentSettings::clamp`], so
    /// [`SceneWgpuBackend::environment`] returns the effective settings.
    /// `ibl_strength == 0.0` disables the indirect (IBL/ambient) term while
    /// keeping direct lighting and emissive; changing `sky_top`,
    /// `sky_horizon` or `ground` regenerates the `Rgba16Float` cubemaps.
    pub fn set_environment(&mut self, settings: EnvironmentSettings) {
        let clamped = settings.clamp();
        self.scene
            .set_environment(&self.device, &self.queue, clamped);
    }

    /// Effective environment settings: the clamped value last passed to
    /// [`SceneWgpuBackend::set_environment`], or
    /// [`EnvironmentSettings::default`].
    pub fn environment(&self) -> EnvironmentSettings {
        self.scene.environment()
    }

    /// Sets the animation time in seconds used to sample skinned models (via
    /// [`lssmj_assets::ModelAsset::gpu_skin_frame`]) on the next `submit`
    /// (default `0.0`).
    ///
    /// Negative and non-finite values become `0.0`; wrapping by clip 0's
    /// duration and the rest-pose fallback are handled by the asset crate.
    pub fn set_animation_time(&mut self, seconds: f32) {
        self.animation_time = geometry::sanitize_animation_time(seconds);
    }

    /// Current animation time in seconds (never negative, always finite).
    pub fn animation_time(&self) -> f32 {
        self.animation_time
    }

    /// Replaces the per-entity skeletal pose blends used on the next `submit`
    /// (two-pose convenience form; see [`SceneWgpuBackend::set_pose_mixes`] for
    /// three or four simultaneous poses). Entities not listed sample the single
    /// global [`SceneWgpuBackend::set_animation_time`] clock.
    ///
    /// Non-finite clocks become `0`, `weight_b` is clamped to `0..=1`, and
    /// entries with `entity_id == 0` are ignored. The list is copied, so callers
    /// may pass a temporary slice every frame.
    pub fn set_pose_blends(&mut self, blends: &[PoseBlend]) {
        self.pose_mixes.clear();
        for blend in blends {
            if blend.entity_id == 0 {
                continue;
            }
            let weight_b = if blend.weight_b.is_finite() {
                blend.weight_b.clamp(0.0, 1.0)
            } else {
                0.0
            };
            let mix = PoseMix {
                entity_id: blend.entity_id,
                times_s: [
                    blend.time_a_s,
                    blend.time_b_s,
                    blend.time_a_s,
                    blend.time_a_s,
                ],
                weights: [1.0 - weight_b, weight_b, 0.0, 0.0],
            };
            self.insert_pose_mix(mix);
        }
    }

    /// Replaces the per-entity multi-pose skeletal blends used on the next
    /// `submit`. Each [`PoseMix`] blends up to [`MAX_POSE_BLEND_POSES`] pose
    /// clocks with normalized weights in both the main and shadow passes.
    ///
    /// Non-finite clocks become `0`, non-finite or negative weights drop and
    /// the surviving weights normalize to sum to `1`; entries with
    /// `entity_id == 0` are ignored. The list is copied and later entries for
    /// the same entity win.
    pub fn set_pose_mixes(&mut self, mixes: &[PoseMix]) {
        self.pose_mixes.clear();
        for mix in mixes {
            if mix.entity_id == 0 {
                continue;
            }
            self.insert_pose_mix(*mix);
        }
    }

    fn insert_pose_mix(&mut self, mix: PoseMix) {
        let (times_s, weights) = geometry::sanitize_pose_mix(mix.times_s, mix.weights);
        self.pose_mixes.insert(
            mix.entity_id,
            PoseMix {
                entity_id: mix.entity_id,
                times_s,
                weights,
            },
        );
    }

    /// Clears all per-entity pose blends (back to single-clip skinning).
    pub fn clear_pose_blends(&mut self) {
        self.pose_mixes.clear();
    }

    /// Number of active per-entity pose blends (diagnostics/tests).
    pub fn pose_blend_count(&self) -> usize {
        self.pose_mixes.len()
    }

    /// Number of active per-entity pose blends/mixes (alias of
    /// [`SceneWgpuBackend::pose_blend_count`]).
    pub fn pose_mix_count(&self) -> usize {
        self.pose_mixes.len()
    }

    /// Computes the 3-cascade shadow splits for `camera` with the same
    /// practical-split formula `submit` uses (`lambda = 0.65`, shadow distance
    /// capped at 80 m; see [`CsmSplits`]).
    pub fn csm_splits(&self, camera: &CameraState) -> CsmSplits {
        CsmSplits::for_camera(camera)
    }
}

/// Cached GPU glyph atlas: the uploaded `R8Unorm` texture, its view, the bind
/// group sampling it with [`create_glyph_sampler`], and the [`GlyphAtlasKey`]
/// it was built for. Lives across frames and resizes; replaced only when
/// `submit` sees a different key.
struct GpuGlyphAtlas {
    key: GlyphAtlasKey,
    _texture: wgpu::Texture,
    _view: wgpu::TextureView,
    bind_group: wgpu::BindGroup,
}

/// Creates or refreshes the cached GPU glyph atlas from `page`.
///
/// Returns `Some(key)` when a valid `R8Unorm` texture and bind group are
/// cached for drawing the glyph layer, `None` when `page` is absent or not
/// drawable (zero dimension, dimension beyond the device's
/// `max_texture_dimension_2d`, or `r8.len() != width * height`).
///
/// When the cached atlas already has the page's [`GlyphAtlasKey`] (same size,
/// version and pixel hash) the existing texture and bind group are reused
/// untouched. Otherwise a new `R8Unorm` texture (linear-filterable,
/// `TEXTURE_BINDING | COPY_DST`) is created, filled with `page.r8` through
/// `Queue::write_texture`, and bound with a new bind group, replacing any
/// previous cached atlas. Because the key contains the page size, a page size
/// change rebuilds both the texture and the bind group.
fn sync_gpu_glyph_atlas(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    layout: &wgpu::BindGroupLayout,
    sampler: &wgpu::Sampler,
    cache: &mut Option<GpuGlyphAtlas>,
    page: Option<&UiAtlasPage>,
) -> Option<GlyphAtlasKey> {
    let page = page?;
    let limit = device.limits().max_texture_dimension_2d;
    if page.width == 0 || page.height == 0 || page.width > limit || page.height > limit {
        return None;
    }
    if (page.width as usize).checked_mul(page.height as usize) != Some(page.r8.len()) {
        return None;
    }
    let key = GlyphAtlasKey::new(page);
    if cache.as_ref().is_some_and(|gpu| gpu.key == key) {
        return Some(key);
    }
    let texture = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("lssmj-scene-glyph-atlas"),
        size: wgpu::Extent3d {
            width: page.width,
            height: page.height,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::R8Unorm,
        usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
        view_formats: &[],
    });
    queue.write_texture(
        wgpu::TexelCopyTextureInfo {
            texture: &texture,
            mip_level: 0,
            origin: wgpu::Origin3d::ZERO,
            aspect: wgpu::TextureAspect::All,
        },
        &page.r8,
        wgpu::TexelCopyBufferLayout {
            offset: 0,
            bytes_per_row: Some(page.width),
            rows_per_image: Some(page.height),
        },
        wgpu::Extent3d {
            width: page.width,
            height: page.height,
            depth_or_array_layers: 1,
        },
    );
    let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
    let bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("lssmj-scene-glyph-atlas-bind-group"),
        layout,
        entries: &[
            wgpu::BindGroupEntry {
                binding: 0,
                resource: wgpu::BindingResource::TextureView(&view),
            },
            wgpu::BindGroupEntry {
                binding: 1,
                resource: wgpu::BindingResource::Sampler(sampler),
            },
        ],
    });
    *cache = Some(GpuGlyphAtlas {
        key,
        _texture: texture,
        _view: view,
        bind_group,
    });
    Some(key)
}

impl ViewBackend for SceneWgpuBackend {
    fn submit(&mut self, frame: &SceneFrame) -> Result<FrameOutput, ViewError> {
        frame.validate()?;
        let surface_texture = match self.surface.get_current_texture() {
            wgpu::CurrentSurfaceTexture::Success(texture)
            | wgpu::CurrentSurfaceTexture::Suboptimal(texture) => texture,
            wgpu::CurrentSurfaceTexture::Timeout => {
                return Err(ViewError::Backend("surface timeout".to_owned()));
            }
            wgpu::CurrentSurfaceTexture::Occluded => {
                return Err(ViewError::Backend("surface occluded".to_owned()));
            }
            wgpu::CurrentSurfaceTexture::Outdated => {
                self.surface.configure(&self.device, &self.config);
                return Err(ViewError::Backend(
                    "surface outdated; reconfigured".to_owned(),
                ));
            }
            wgpu::CurrentSurfaceTexture::Lost => {
                return Err(ViewError::Backend(
                    "surface lost; recreate instance/surface".to_owned(),
                ));
            }
            wgpu::CurrentSurfaceTexture::Validation => {
                return Err(ViewError::Backend("surface validation error".to_owned()));
            }
        };

        let width = self.config.width;
        let height = self.config.height;
        let glass_active = !self.glass_packed.is_empty();
        if glass_active {
            self.ensure_glass_targets(width, height);
            self.glass_renderer
                .write_globals(&self.queue, width, height);
        }
        let glass_vertices = if glass_active {
            glass::build_glass_vertices(&self.glass_packed)
        } else {
            Vec::new()
        };
        self.ensure_ui_images();
        // Globals + all three cascade light matrices are rebuilt every frame
        // from the frame camera and camera world position; TAA state advances
        // (jitter, previous view-projection, history validity).
        let frame_uniforms = self.scene.write_frame_uniforms(
            &self.queue,
            &frame.snapshot.camera,
            width,
            height,
            self.camera_world_m,
            self.shadows_enabled,
            self.post_fx.taa_enabled,
        );
        write_post_uniforms(
            &self.queue,
            &self.post,
            &frame_uniforms,
            &self.post_fx,
            width,
            height,
        );

        // Per-frame CPU work is limited to instance records and skin palettes;
        // mesh vertex/index buffers are immutable GPU resources from
        // `apply_assets`.
        let batches = self
            .scene
            .batch_scene(frame, &self.pose_mixes, self.animation_time);
        let prepared = self
            .scene
            .prepare(&self.device, &self.queue, &batches, self.animation_time);
        let ui = geometry::build_ui_vertices(&self.ui_vertices, width, height);
        let glyphs = geometry::build_glyph_vertices(&self.glyph_vertices, width, height);
        let overlay_ui = geometry::build_ui_vertices(&self.overlay_ui_vertices, width, height);
        let overlay_glyphs =
            geometry::build_glyph_vertices(&self.overlay_glyph_vertices, width, height);
        let overlay_atlas_key = self.overlay_glyph_atlas.as_ref().map(GlyphAtlasKey::new);
        // Sync (and only if needed, re-create and re-upload) the GPU atlas when
        // there is any glyph layer to draw. Frames without glyph vertices skip
        // the glyph pass entirely and leave the cached atlas alone.
        // Prefer the overlay atlas snapshot when the overlay has glyphs: it
        // was shaped after the base HUD canvas, so it is the newest page and
        // contains every glyph used by both layers.
        let drawable_glyphs = if glyphs.is_empty() && overlay_glyphs.is_empty() {
            None
        } else if !overlay_glyphs.is_empty() && self.overlay_glyph_atlas.is_some() {
            sync_gpu_glyph_atlas(
                &self.device,
                &self.queue,
                &self.glyph_atlas_layout,
                &self.glyph_sampler,
                &mut self.glyph_atlas_gpu,
                self.overlay_glyph_atlas.as_ref(),
            )
        } else {
            self.ensure_glyph_atlas()
        };
        let glyph_atlas_key = drawable_glyphs
            .or_else(|| self.glyph_atlas.as_ref().map(GlyphAtlasKey::new))
            .or(overlay_atlas_key);
        let draw_glyphs = drawable_glyphs.is_some();

        let color_view = surface_texture
            .texture
            .create_view(&wgpu::TextureViewDescriptor::default());
        let mut encoder = self
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("lssmj-scene-encoder"),
            });
        let frame_target_view = if glass_active {
            self.glass_targets
                .as_ref()
                .map_or(&color_view, |targets| &targets.backdrop_view)
        } else {
            &color_view
        };
        let composite_pipeline = if glass_active {
            &self.post.composite_backdrop_pipeline
        } else {
            &self.post.composite_pipeline
        };
        record_frame_passes(
            &mut encoder,
            FramePassInputs {
                scene: &self.scene,
                prepared: &prepared,
                post: &self.post,
                targets: &self.post_targets,
                clear_rgba: frame.clear_rgba,
                shadows_enabled: self.shadows_enabled,
                taa_enabled: self.post_fx.taa_enabled,
                bloom_enabled: self.post_fx.bloom_strength > 0.0,
                composite_pipeline,
                target_view: frame_target_view,
            },
        );
        if glass_active && !self.backdrop_layers.is_empty() {
            self.backdrop_image_renderer.record(
                &mut encoder,
                &self.backdrop_layers,
                frame_target_view,
            );
        }
        if glass_active && let Some(glass_targets) = self.glass_targets.as_ref() {
            glass::record_glass_passes(
                &mut encoder,
                &self.device,
                &self.glass_renderer,
                glass_targets,
                &glass_vertices,
                &color_view,
            );
        }
        if !self.ui_image_layers.is_empty() {
            self.ui_image_renderer
                .record(&mut encoder, &self.ui_image_layers, &color_view);
        }
        // HUD last, straight onto the surface: UI colours bypass post-processing.
        // The flat vertex layer draws first, then the textured glyph layer on
        // top of it (same pass, same alpha blending, no depth).
        if !ui.is_empty() || draw_glyphs || !overlay_ui.is_empty() || !overlay_glyphs.is_empty() {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("lssmj-scene-hud-pass"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &color_view,
                    depth_slice: None,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Load,
                        store: wgpu::StoreOp::Store,
                    },
                })],
                depth_stencil_attachment: None,
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            });
            if !ui.is_empty() {
                let buffer = self
                    .device
                    .create_buffer_init(&wgpu::util::BufferInitDescriptor {
                        label: Some("lssmj-scene-hud-vertices"),
                        contents: bytemuck::cast_slice(&ui),
                        usage: wgpu::BufferUsages::VERTEX,
                    });
                pass.set_pipeline(&self.ui_pipeline);
                pass.set_vertex_buffer(0, buffer.slice(..));
                pass.draw(0..ui.len() as u32, 0..1);
            }
            if draw_glyphs && let Some(gpu) = self.glyph_atlas_gpu.as_ref() {
                let buffer = self
                    .device
                    .create_buffer_init(&wgpu::util::BufferInitDescriptor {
                        label: Some("lssmj-scene-hud-glyph-vertices"),
                        contents: bytemuck::cast_slice(&glyphs),
                        usage: wgpu::BufferUsages::VERTEX,
                    });
                pass.set_pipeline(&self.glyph_pipeline);
                pass.set_bind_group(0, &gpu.bind_group, &[]);
                pass.set_vertex_buffer(0, buffer.slice(..));
                pass.draw(0..glyphs.len() as u32, 0..1);
            }
            // Overlay HUD (context menus/popovers): flat rects first, then its
            // own glyphs, so it covers base HUD text completely.
            if !overlay_ui.is_empty() {
                let buffer = self
                    .device
                    .create_buffer_init(&wgpu::util::BufferInitDescriptor {
                        label: Some("lssmj-scene-hud-overlay-vertices"),
                        contents: bytemuck::cast_slice(&overlay_ui),
                        usage: wgpu::BufferUsages::VERTEX,
                    });
                pass.set_pipeline(&self.ui_pipeline);
                pass.set_vertex_buffer(0, buffer.slice(..));
                pass.draw(0..overlay_ui.len() as u32, 0..1);
            }
            if draw_glyphs
                && !overlay_glyphs.is_empty()
                && let Some(gpu) = self.glyph_atlas_gpu.as_ref()
            {
                let buffer = self
                    .device
                    .create_buffer_init(&wgpu::util::BufferInitDescriptor {
                        label: Some("lssmj-scene-hud-overlay-glyph-vertices"),
                        contents: bytemuck::cast_slice(&overlay_glyphs),
                        usage: wgpu::BufferUsages::VERTEX,
                    });
                pass.set_pipeline(&self.glyph_pipeline);
                pass.set_bind_group(0, &gpu.bind_group, &[]);
                pass.set_vertex_buffer(0, buffer.slice(..));
                pass.draw(0..overlay_glyphs.len() as u32, 0..1);
            }
        }
        if !self.ui_foreground_layers.is_empty() {
            self.ui_image_renderer
                .record(&mut encoder, &self.ui_foreground_layers, &color_view);
        }
        self.queue.submit([encoder.finish()]);
        self.queue.present(surface_texture);

        let mut pixels_hash = geometry::frame_data_hash(&geometry::FrameHashInputs {
            frame_id: frame.frame_id,
            width,
            height,
            batches: &batches,
            ui: &ui,
            glyphs: &glyphs,
            glyph_atlas: glyph_atlas_key,
            shadows_enabled: self.shadows_enabled,
            camera_world_m: self.camera_world_m,
            csm: &frame_uniforms.csm,
            post_fx: self.post_fx,
            animation_time: self.animation_time,
            skin_frames: &prepared.skin_frames,
            environment: self.scene.environment(),
            jitter_px: frame_uniforms.jitter_px,
            taa_history_valid: frame_uniforms.history_valid,
            material_digest: self.scene.material_digest(),
        });
        if glass_active {
            pixels_hash =
                pixels_hash.wrapping_mul(0x0000_0100_0000_01b3) ^ self.glass_hash.rotate_left(17);
            if !self.backdrop_layers.is_empty() {
                pixels_hash = pixels_hash.wrapping_mul(0x0000_0100_0000_01b3)
                    ^ self.backdrop_hash.rotate_left(29);
            }
        }
        if !overlay_ui.is_empty() || !overlay_glyphs.is_empty() {
            let mut mix = 0xcbf2_9ce4_8422_2325u64;
            for vertex in &overlay_ui {
                for value in vertex.pos.into_iter().chain(vertex.color) {
                    mix = (mix ^ u64::from(value.to_bits())).wrapping_mul(0x0000_0100_0000_01b3);
                }
            }
            for vertex in &overlay_glyphs {
                for value in vertex.pos.into_iter().chain(vertex.uv).chain(vertex.color) {
                    mix = (mix ^ u64::from(value.to_bits())).wrapping_mul(0x0000_0100_0000_01b3);
                }
            }
            pixels_hash = pixels_hash.wrapping_mul(0x0000_0100_0000_01b3) ^ mix.rotate_left(37);
        }
        if !self.ui_images.is_empty() {
            pixels_hash = pixels_hash.wrapping_mul(0x0000_0100_0000_01b3)
                ^ self.ui_images_hash.rotate_left(23);
        }
        if !self.ui_foreground_images.is_empty() {
            pixels_hash = pixels_hash.wrapping_mul(0x0000_0100_0000_01b3)
                ^ self.ui_foreground_hash.rotate_left(29);
        }
        Ok(FrameOutput {
            frame_id: frame.frame_id,
            width,
            height,
            pixels_hash,
            hits: geometry::hits_for(frame, width, height),
        })
    }
}

/// Picks the offscreen HDR colour format from the adapter's format features:
/// `Rgba16Float` when it can be rendered to, sampled and linearly filtered,
/// otherwise the documented `Rgba8Unorm` LDR fallback.
fn select_hdr_format(adapter: &wgpu::Adapter) -> wgpu::TextureFormat {
    let features = adapter.get_texture_format_features(geometry::HDR_FORMAT);
    choose_hdr_format(&features).unwrap_or(geometry::HDR_FALLBACK_FORMAT)
}

/// Pure format choice behind [`select_hdr_format`]: `Some(Rgba16Float)` when the
/// format features allow render-attachment and texture-binding usages plus
/// filterable sampling, `None` when the LDR fallback must be used.
fn choose_hdr_format(features: &wgpu::TextureFormatFeatures) -> Option<wgpu::TextureFormat> {
    let needed = wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING;
    (features.allowed_usages.contains(needed)
        && features
            .flags
            .contains(wgpu::TextureFormatFeatureFlags::FILTERABLE))
    .then_some(geometry::HDR_FORMAT)
}

/// Device-lifetime post-processing resources: the HDR post pipelines (bloom
/// extract, bloom/AO blur, SSAO, AO apply, TAA, DOF, composite), their bind
/// group layouts, a clamp-to-edge linear sampler, and all post uniforms.
/// Size-dependent textures and bind groups live in [`PostTargets`] and are
/// rebuilt on resize.
struct PostResources {
    hdr_format: wgpu::TextureFormat,
    extract_pipeline: wgpu::RenderPipeline,
    blur_pipeline: wgpu::RenderPipeline,
    composite_pipeline: wgpu::RenderPipeline,
    composite_backdrop_pipeline: wgpu::RenderPipeline,
    ssao_pipeline: wgpu::RenderPipeline,
    ao_blur_pipeline: wgpu::RenderPipeline,
    ao_apply_pipeline: wgpu::RenderPipeline,
    taa_pipeline: wgpu::RenderPipeline,
    dof_pipeline: wgpu::RenderPipeline,
    extract_layout: wgpu::BindGroupLayout,
    blur_layout: wgpu::BindGroupLayout,
    composite_layout: wgpu::BindGroupLayout,
    ssao_layout: wgpu::BindGroupLayout,
    ao_apply_layout: wgpu::BindGroupLayout,
    taa_layout: wgpu::BindGroupLayout,
    dof_layout: wgpu::BindGroupLayout,
    post_uniform: wgpu::Buffer,
    blur_h_uniform: wgpu::Buffer,
    blur_v_uniform: wgpu::Buffer,
    ao_blur_h_uniform: wgpu::Buffer,
    ao_blur_v_uniform: wgpu::Buffer,
    ssao_uniform: wgpu::Buffer,
    taa_uniform: wgpu::Buffer,
    dof_uniform: wgpu::Buffer,
    clamp_sampler: wgpu::Sampler,
}

impl PostResources {
    fn new(
        device: &wgpu::Device,
        shader: &wgpu::ShaderModule,
        hdr_format: wgpu::TextureFormat,
        surface_format: wgpu::TextureFormat,
    ) -> Self {
        let extract_layout = post_extract_layout(device);
        let blur_layout = post_blur_layout(device);
        let composite_layout = post_composite_layout(device);
        let ssao_layout = post_ssao_layout(device);
        let ao_apply_layout = post_ao_apply_layout(device);
        let taa_layout = post_taa_layout(device);
        let dof_layout = post_dof_layout(device);
        let extract_pipeline = create_post_pipeline(
            device,
            shader,
            "lssmj-bloom-extract-pipeline",
            "fs_bloom_extract",
            &extract_layout,
            hdr_format,
        );
        let blur_pipeline = create_post_pipeline(
            device,
            shader,
            "lssmj-bloom-blur-pipeline",
            "fs_bloom_blur",
            &blur_layout,
            hdr_format,
        );
        let composite_pipeline = create_post_pipeline(
            device,
            shader,
            "lssmj-post-composite-pipeline",
            "fs_composite",
            &composite_layout,
            surface_format,
        );
        let composite_backdrop_pipeline = create_post_pipeline(
            device,
            shader,
            "lssmj-post-composite-backdrop-pipeline",
            "fs_composite",
            &composite_layout,
            glass::GLASS_BACKDROP_FORMAT,
        );
        let ssao_pipeline = create_post_pipeline(
            device,
            shader,
            "lssmj-ssao-pipeline",
            "fs_ssao",
            &ssao_layout,
            AO_FORMAT,
        );
        let ao_blur_pipeline = create_post_pipeline(
            device,
            shader,
            "lssmj-ao-blur-pipeline",
            "fs_ao_blur",
            &blur_layout,
            AO_FORMAT,
        );
        let ao_apply_pipeline = create_post_pipeline(
            device,
            shader,
            "lssmj-ao-apply-pipeline",
            "fs_ao_apply",
            &ao_apply_layout,
            hdr_format,
        );
        let taa_pipeline = create_post_pipeline(
            device,
            shader,
            "lssmj-taa-pipeline",
            "fs_taa",
            &taa_layout,
            hdr_format,
        );
        let dof_pipeline = create_post_pipeline(
            device,
            shader,
            "lssmj-dof-pipeline",
            "fs_dof",
            &dof_layout,
            hdr_format,
        );
        let uniform = |label: &str, size: u64| {
            device.create_buffer(&wgpu::BufferDescriptor {
                label: Some(label),
                size,
                usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            })
        };
        Self {
            hdr_format,
            extract_pipeline,
            blur_pipeline,
            composite_pipeline,
            composite_backdrop_pipeline,
            ssao_pipeline,
            ao_blur_pipeline,
            ao_apply_pipeline,
            taa_pipeline,
            dof_pipeline,
            extract_layout,
            blur_layout,
            composite_layout,
            ssao_layout,
            ao_apply_layout,
            taa_layout,
            dof_layout,
            post_uniform: uniform("lssmj-post-uniform", POST_UNIFORM_SIZE),
            blur_h_uniform: uniform("lssmj-bloom-blur-h-uniform", BLUR_UNIFORM_SIZE),
            blur_v_uniform: uniform("lssmj-bloom-blur-v-uniform", BLUR_UNIFORM_SIZE),
            ao_blur_h_uniform: uniform("lssmj-ao-blur-h-uniform", BLUR_UNIFORM_SIZE),
            ao_blur_v_uniform: uniform("lssmj-ao-blur-v-uniform", BLUR_UNIFORM_SIZE),
            ssao_uniform: uniform("lssmj-ssao-uniform", SSAO_UNIFORM_SIZE),
            taa_uniform: uniform("lssmj-taa-uniform", TAA_UNIFORM_SIZE),
            dof_uniform: uniform("lssmj-dof-uniform", DOF_UNIFORM_SIZE),
            clamp_sampler: create_clamp_sampler(device),
        }
    }

    /// Builds the size-dependent targets for a `width` x `height` surface:
    /// G-buffer MRT targets (colour, indirect, normal) + depth, half-res SSAO
    /// raw/blur ping-pong targets, AO-applied HDR, TAA resolved + history
    /// colour and previous depth, DOF output, 1/4-resolution bloom ping-pong
    /// targets, every pass bind group, and the blur uniforms for the new
    /// bloom / AO texel sizes.
    fn build_targets(
        &self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        width: u32,
        height: u32,
    ) -> PostTargets {
        let width = width.max(1);
        let height = height.max(1);
        let half = ((width / 2).max(1), (height / 2).max(1));
        let bloom = geometry::bloom_size(width, height);
        queue.write_buffer(
            &self.blur_h_uniform,
            0,
            bytemuck::cast_slice(&geometry::blur_step_data(bloom, true)),
        );
        queue.write_buffer(
            &self.blur_v_uniform,
            0,
            bytemuck::cast_slice(&geometry::blur_step_data(bloom, false)),
        );
        queue.write_buffer(
            &self.ao_blur_h_uniform,
            0,
            bytemuck::cast_slice(&geometry::blur_step_data(half, true)),
        );
        queue.write_buffer(
            &self.ao_blur_v_uniform,
            0,
            bytemuck::cast_slice(&geometry::blur_step_data(half, false)),
        );

        // Full-resolution G-buffer targets.
        let hdr_full =
            create_color_target(device, "lssmj-scene-hdr", self.hdr_format, width, height);
        let hdr_full_view = hdr_full.create_view(&wgpu::TextureViewDescriptor::default());
        let hdr_indirect = create_color_target(
            device,
            "lssmj-scene-indirect",
            self.hdr_format,
            width,
            height,
        );
        let hdr_indirect_view = hdr_indirect.create_view(&wgpu::TextureViewDescriptor::default());
        let normal = create_color_target(
            device,
            "lssmj-scene-normal",
            NORMAL_TARGET_FORMAT,
            width,
            height,
        );
        let normal_view = normal.create_view(&wgpu::TextureViewDescriptor::default());
        let (depth_texture, depth_view) = create_depth_target(device, width, height);
        let hdr_ao = create_color_target(device, "lssmj-hdr-ao", self.hdr_format, width, height);
        let hdr_ao_view = hdr_ao.create_view(&wgpu::TextureViewDescriptor::default());

        // Half-resolution SSAO targets.
        let ao_raw = create_color_target(device, "lssmj-ao-raw", AO_FORMAT, half.0, half.1);
        let ao_raw_view = ao_raw.create_view(&wgpu::TextureViewDescriptor::default());
        let ao_blur_a = create_color_target(device, "lssmj-ao-blur-a", AO_FORMAT, half.0, half.1);
        let ao_blur_a_view = ao_blur_a.create_view(&wgpu::TextureViewDescriptor::default());
        let ao_blur_b = create_color_target(device, "lssmj-ao-blur-b", AO_FORMAT, half.0, half.1);
        let ao_blur_b_view = ao_blur_b.create_view(&wgpu::TextureViewDescriptor::default());

        // TAA resolved output, history colour and previous-frame depth.
        let hdr_resolved =
            create_color_target(device, "lssmj-hdr-resolved", self.hdr_format, width, height);
        let hdr_resolved_view = hdr_resolved.create_view(&wgpu::TextureViewDescriptor::default());
        let hdr_history =
            create_color_target(device, "lssmj-hdr-history", self.hdr_format, width, height);
        let hdr_history_view = hdr_history.create_view(&wgpu::TextureViewDescriptor::default());
        let (prev_depth_texture, prev_depth_view) = create_prev_depth_target(device, width, height);

        // DOF output (composite source).
        let hdr_dof = create_color_target(device, "lssmj-hdr-dof", self.hdr_format, width, height);
        let hdr_dof_view = hdr_dof.create_view(&wgpu::TextureViewDescriptor::default());

        // Quarter-resolution bloom ping-pong.
        let bloom_a =
            create_color_target(device, "lssmj-bloom-a", self.hdr_format, bloom.0, bloom.1);
        let bloom_a_view = bloom_a.create_view(&wgpu::TextureViewDescriptor::default());
        let bloom_b =
            create_color_target(device, "lssmj-bloom-b", self.hdr_format, bloom.0, bloom.1);
        let bloom_b_view = bloom_b.create_view(&wgpu::TextureViewDescriptor::default());

        let extract_bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("lssmj-bloom-extract-bind-group"),
            layout: &self.extract_layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::TextureView(&hdr_resolved_view),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::Sampler(&self.clamp_sampler),
                },
            ],
        });
        let blur_bind_group = |label: &str, uniform: &wgpu::Buffer, source: &wgpu::TextureView| {
            device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some(label),
                layout: &self.blur_layout,
                entries: &[
                    wgpu::BindGroupEntry {
                        binding: 2,
                        resource: uniform.as_entire_binding(),
                    },
                    wgpu::BindGroupEntry {
                        binding: 3,
                        resource: wgpu::BindingResource::TextureView(source),
                    },
                    wgpu::BindGroupEntry {
                        binding: 4,
                        resource: wgpu::BindingResource::Sampler(&self.clamp_sampler),
                    },
                ],
            })
        };
        // Bloom: horizontal blur reads bloom A and writes bloom B; vertical
        // blur reads bloom B and writes bloom A, which the composite samples.
        let blur_h_bind_group = blur_bind_group(
            "lssmj-bloom-blur-h-bind-group",
            &self.blur_h_uniform,
            &bloom_a_view,
        );
        let blur_v_bind_group = blur_bind_group(
            "lssmj-bloom-blur-v-bind-group",
            &self.blur_v_uniform,
            &bloom_b_view,
        );
        // AO blur: H reads raw -> blur A, V reads blur A -> blur B.
        let ao_blur_h_bind_group = blur_bind_group(
            "lssmj-ao-blur-h-bind-group",
            &self.ao_blur_h_uniform,
            &ao_raw_view,
        );
        let ao_blur_v_bind_group = blur_bind_group(
            "lssmj-ao-blur-v-bind-group",
            &self.ao_blur_v_uniform,
            &ao_blur_a_view,
        );

        let ssao_bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("lssmj-ssao-bind-group"),
            layout: &self.ssao_layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 9,
                    resource: self.ssao_uniform.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 10,
                    resource: wgpu::BindingResource::TextureView(&depth_view),
                },
                wgpu::BindGroupEntry {
                    binding: 11,
                    resource: wgpu::BindingResource::TextureView(&normal_view),
                },
            ],
        });
        let ao_apply_bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("lssmj-ao-apply-bind-group"),
            layout: &self.ao_apply_layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 9,
                    resource: self.ssao_uniform.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 12,
                    resource: wgpu::BindingResource::TextureView(&ao_blur_b_view),
                },
                wgpu::BindGroupEntry {
                    binding: 19,
                    resource: wgpu::BindingResource::TextureView(&hdr_full_view),
                },
                wgpu::BindGroupEntry {
                    binding: 20,
                    resource: wgpu::BindingResource::TextureView(&hdr_indirect_view),
                },
                wgpu::BindGroupEntry {
                    binding: 8,
                    resource: wgpu::BindingResource::Sampler(&self.clamp_sampler),
                },
            ],
        });
        let taa_bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("lssmj-taa-bind-group"),
            layout: &self.taa_layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 13,
                    resource: self.taa_uniform.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 14,
                    resource: wgpu::BindingResource::TextureView(&hdr_history_view),
                },
                wgpu::BindGroupEntry {
                    binding: 15,
                    resource: wgpu::BindingResource::TextureView(&hdr_ao_view),
                },
                wgpu::BindGroupEntry {
                    binding: 10,
                    resource: wgpu::BindingResource::TextureView(&depth_view),
                },
                wgpu::BindGroupEntry {
                    binding: 16,
                    resource: wgpu::BindingResource::TextureView(&prev_depth_view),
                },
                wgpu::BindGroupEntry {
                    binding: 8,
                    resource: wgpu::BindingResource::Sampler(&self.clamp_sampler),
                },
            ],
        });
        let dof_bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("lssmj-dof-bind-group"),
            layout: &self.dof_layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 17,
                    resource: self.dof_uniform.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 18,
                    resource: wgpu::BindingResource::TextureView(&hdr_resolved_view),
                },
                wgpu::BindGroupEntry {
                    binding: 10,
                    resource: wgpu::BindingResource::TextureView(&depth_view),
                },
                wgpu::BindGroupEntry {
                    binding: 8,
                    resource: wgpu::BindingResource::Sampler(&self.clamp_sampler),
                },
            ],
        });
        let composite_bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("lssmj-post-composite-bind-group"),
            layout: &self.composite_layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 5,
                    resource: self.post_uniform.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 6,
                    resource: wgpu::BindingResource::TextureView(&hdr_dof_view),
                },
                wgpu::BindGroupEntry {
                    binding: 7,
                    resource: wgpu::BindingResource::TextureView(&bloom_a_view),
                },
                wgpu::BindGroupEntry {
                    binding: 8,
                    resource: wgpu::BindingResource::Sampler(&self.clamp_sampler),
                },
            ],
        });

        PostTargets {
            extent: wgpu::Extent3d {
                width,
                height,
                depth_or_array_layers: 1,
            },
            _hdr_full: hdr_full,
            hdr_full_view,
            _hdr_indirect: hdr_indirect,
            hdr_indirect_view,
            _normal: normal,
            normal_view,
            depth_texture,
            depth_view,
            _hdr_ao: hdr_ao,
            hdr_ao_view,
            _ao_raw: ao_raw,
            ao_raw_view,
            _ao_blur_a: ao_blur_a,
            ao_blur_a_view,
            _ao_blur_b: ao_blur_b,
            ao_blur_b_view,
            _hdr_resolved: hdr_resolved,
            hdr_resolved_view,
            _hdr_history: hdr_history,
            _hdr_history_view: hdr_history_view,
            _prev_depth: prev_depth_texture,
            _prev_depth_view: prev_depth_view,
            _hdr_dof: hdr_dof,
            hdr_dof_view,
            _bloom_a: bloom_a,
            bloom_a_view,
            _bloom_b: bloom_b,
            bloom_b_view,
            extract_bind_group,
            blur_h_bind_group,
            blur_v_bind_group,
            ao_blur_h_bind_group,
            ao_blur_v_bind_group,
            ssao_bind_group,
            ao_apply_bind_group,
            taa_bind_group,
            dof_bind_group,
            composite_bind_group,
        }
    }
}

/// Size-dependent post-processing targets and their bind groups. Rebuilt by
/// [`PostResources::build_targets`] at construction and on every non-zero
/// resize; the texture fields keep the views alive (and the resolved colour /
/// depth / history textures are copy sources/destinations for TAA history).
struct PostTargets {
    extent: wgpu::Extent3d,
    _hdr_full: wgpu::Texture,
    hdr_full_view: wgpu::TextureView,
    _hdr_indirect: wgpu::Texture,
    hdr_indirect_view: wgpu::TextureView,
    _normal: wgpu::Texture,
    normal_view: wgpu::TextureView,
    depth_texture: wgpu::Texture,
    depth_view: wgpu::TextureView,
    _hdr_ao: wgpu::Texture,
    hdr_ao_view: wgpu::TextureView,
    _ao_raw: wgpu::Texture,
    ao_raw_view: wgpu::TextureView,
    _ao_blur_a: wgpu::Texture,
    ao_blur_a_view: wgpu::TextureView,
    _ao_blur_b: wgpu::Texture,
    ao_blur_b_view: wgpu::TextureView,
    _hdr_resolved: wgpu::Texture,
    hdr_resolved_view: wgpu::TextureView,
    _hdr_history: wgpu::Texture,
    _hdr_history_view: wgpu::TextureView,
    _prev_depth: wgpu::Texture,
    _prev_depth_view: wgpu::TextureView,
    _hdr_dof: wgpu::Texture,
    hdr_dof_view: wgpu::TextureView,
    _bloom_a: wgpu::Texture,
    bloom_a_view: wgpu::TextureView,
    _bloom_b: wgpu::Texture,
    bloom_b_view: wgpu::TextureView,
    extract_bind_group: wgpu::BindGroup,
    blur_h_bind_group: wgpu::BindGroup,
    blur_v_bind_group: wgpu::BindGroup,
    ao_blur_h_bind_group: wgpu::BindGroup,
    ao_blur_v_bind_group: wgpu::BindGroup,
    ssao_bind_group: wgpu::BindGroup,
    ao_apply_bind_group: wgpu::BindGroup,
    taa_bind_group: wgpu::BindGroup,
    dof_bind_group: wgpu::BindGroup,
    composite_bind_group: wgpu::BindGroup,
}

/// CPU-side material parameters extracted from one [`MaterialSpec`].
#[derive(Clone, Debug, PartialEq)]
struct CpuMaterial {
    base_color: [f32; 4],
    metallic: f32,
    roughness: f32,
    emissive: [f32; 3],
    emissive_strength: f32,
    uv_scale: f32,
    texture: Option<TextureId>,
    normal_texture: Option<TextureId>,
    normal_strength: f32,
    alpha: f32,
    ibl_scale: f32,
}

impl CpuMaterial {
    fn from_spec(spec: &MaterialSpec) -> Self {
        Self {
            base_color: spec.base_color,
            metallic: spec.metallic,
            roughness: spec.roughness,
            emissive: spec.emissive,
            emissive_strength: spec.emissive_strength,
            uv_scale: spec.uv_scale,
            texture: spec.base_color_texture,
            normal_texture: spec.normal_texture,
            normal_strength: spec.normal_strength,
            alpha: spec.alpha,
            ibl_scale: spec.ibl_scale,
        }
    }

    /// UV scale mirrored into the material uniform, matching the clamp used by
    /// the shader (`uv * material.uv_scale`).
    fn uv_scale_for_vertices(&self) -> f32 {
        if self.uv_scale.is_finite() && self.uv_scale > 0.0 {
            self.uv_scale.min(geometry::MAX_UV_SCALE)
        } else {
            1.0
        }
    }

    fn effective_alpha(&self) -> f32 {
        if self.alpha.is_finite() {
            self.alpha.clamp(0.0, 1.0)
        } else {
            1.0
        }
    }

    fn effective_base_alpha(&self) -> f32 {
        let value = self.base_color[3];
        if value.is_finite() {
            value.clamp(0.0, 1.0)
        } else {
            1.0
        }
    }

    /// `alpha < 1` (or base-colour alpha `< 1`) routes the material to the
    /// sorted transparent batch queue instead of the opaque queue.
    fn is_transparent(&self) -> bool {
        self.effective_alpha() < 1.0 || self.effective_base_alpha() < 1.0
    }

    fn batch_material(&self) -> BatchMaterial {
        BatchMaterial {
            uv_scale: self.uv_scale_for_vertices(),
            transparent: self.is_transparent(),
        }
    }
}

impl Default for CpuMaterial {
    fn default() -> Self {
        Self {
            base_color: [1.0; 4],
            metallic: 0.0,
            roughness: 0.5,
            emissive: [0.0; 3],
            emissive_strength: 0.0,
            uv_scale: 1.0,
            texture: None,
            normal_texture: None,
            normal_strength: 1.0,
            alpha: 1.0,
            ibl_scale: 1.0,
        }
    }
}

/// Validated CPU-side snapshot of an asset library, ready for GPU upload.
#[derive(Debug)]
struct AssetPlan {
    /// Base-colour textures (uploaded as sRGB `Rgba8UnormSrgb`).
    textures: Vec<(TextureId, ImageAsset)>,
    /// Normal-map textures (uploaded as linear `Rgba8Unorm`).
    normal_textures: Vec<(TextureId, ImageAsset)>,
    materials: Vec<(u64, CpuMaterial)>,
    default_material: CpuMaterial,
}

/// Stable digest of the material table (default + per-asset specs, sorted by
/// asset id) plus the referenced base-colour / normal-map texture pixels:
/// folds every field that affects shading, including the normal texture
/// reference / strength, alpha and IBL scale, so material-only changes
/// (e.g. swapping or editing a normal map, or turning a material transparent)
/// change the frame hash even when the batch layout is identical.
fn material_table_digest(
    default: &CpuMaterial,
    materials: &[(u64, CpuMaterial)],
    base_textures: &[(TextureId, ImageAsset)],
    normal_textures: &[(TextureId, ImageAsset)],
) -> u64 {
    let mut hash = geometry::Fnv1a64::new();
    // Referenced texture pixels (base colour and normal maps) participate in
    // the digest, so swapping a normal map's contents for the same TextureId
    // still changes the frame hash.
    let mix_texture_pixels = |hash: &mut geometry::Fnv1a64,
                              textures: &[(TextureId, ImageAsset)]| {
        hash.mix_u32(textures.len() as u32);
        for (id, image) in textures {
            hash.mix_u64(id.0);
            hash.mix_u32(image.width);
            hash.mix_u32(image.height);
            for pixel in image.rgba8.as_chunks::<4>().0 {
                hash.mix_u32(u32::from_le_bytes(*pixel));
            }
        }
    };
    mix_texture_pixels(&mut hash, base_textures);
    mix_texture_pixels(&mut hash, normal_textures);
    let mix_material = |hash: &mut geometry::Fnv1a64, material: &CpuMaterial| {
        for value in material.base_color {
            hash.mix_f32(value);
        }
        for value in [
            material.metallic,
            material.roughness,
            material.emissive_strength,
            material.uv_scale,
            material.normal_strength,
            material.alpha,
            material.ibl_scale,
        ] {
            hash.mix_f32(value);
        }
        for value in material.emissive {
            hash.mix_f32(value);
        }
        let mix_texture = |hash: &mut geometry::Fnv1a64, texture: Option<TextureId>| match texture {
            Some(id) => {
                hash.mix_u32(1);
                hash.mix_u64(id.0);
            }
            None => {
                hash.mix_u32(0);
                hash.mix_u64(0);
            }
        };
        mix_texture(hash, material.texture);
        mix_texture(hash, material.normal_texture);
    };
    mix_material(&mut hash, default);
    hash.mix_u32(materials.len() as u32);
    for (asset, material) in materials {
        hash.mix_u64(*asset);
        mix_material(&mut hash, material);
    }
    hash.finish()
}

/// Validates an asset library and extracts everything the GPU needs.
///
/// Runs entirely on the CPU (no device touched) so failures leave the current
/// GPU resources intact and this can be unit-tested with any
/// `max_texture_dimension`. Base-colour and normal textures referenced by any
/// material (the default material included) are deduplicated and returned in
/// deterministic id order; normal textures are kept in a separate list so
/// they are uploaded with the linear `Rgba8Unorm` format.
fn plan_assets(assets: &AssetLibrary, max_texture_dimension: u32) -> Result<AssetPlan, String> {
    assets
        .validate()
        .map_err(|error| format!("asset library: {error}"))?;

    let mut referenced_base: Vec<TextureId> = Vec::new();
    let mut referenced_normal: Vec<TextureId> = Vec::new();
    for (_, spec) in assets.materials.iter() {
        if let Some(id) = spec.base_color_texture
            && !referenced_base.contains(&id)
        {
            referenced_base.push(id);
        }
        if let Some(id) = spec.normal_texture
            && !referenced_normal.contains(&id)
        {
            referenced_normal.push(id);
        }
    }
    let load_list = |mut ids: Vec<TextureId>| -> Result<Vec<(TextureId, ImageAsset)>, String> {
        ids.sort_by_key(|id| id.0);
        let mut textures = Vec::with_capacity(ids.len());
        for id in ids {
            let image = assets
                .textures
                .get(id)
                .ok_or_else(|| format!("material references missing {id}"))?;
            image.validate().map_err(|error| format!("{id}: {error}"))?;
            if image.width > max_texture_dimension || image.height > max_texture_dimension {
                return Err(format!(
                    "{id}: {}x{} exceeds device limit {max_texture_dimension}",
                    image.width, image.height
                ));
            }
            textures.push((id, image.clone()));
        }
        Ok(textures)
    };
    let textures = load_list(referenced_base)?;
    let normal_textures = load_list(referenced_normal)?;

    let mut materials = Vec::with_capacity(assets.materials.len());
    for (asset, spec) in assets.materials.iter() {
        let clamped = spec
            .clamped()
            .map_err(|error| format!("material {asset}: {error}"))?;
        materials.push((asset, CpuMaterial::from_spec(&clamped)));
    }
    materials.sort_by_key(|(asset, _)| *asset);

    let default = assets
        .materials
        .default_material()
        .clamped()
        .map_err(|error| format!("default material: {error}"))?;
    Ok(AssetPlan {
        textures,
        normal_textures,
        materials,
        default_material: CpuMaterial::from_spec(&default),
    })
}

/// A texture on the GPU; used as a group-1 binding source.
struct GpuTexture {
    _texture: wgpu::Texture,
    view: wgpu::TextureView,
}

/// One material's group-1 uniform and bind group. Dropping it drops the bind
/// group, which is the bind group cache.
struct GpuMaterial {
    _uniform: wgpu::Buffer,
    bind_group: wgpu::BindGroup,
}

/// All GPU material resources plus the CPU batch table and material digest.
struct MaterialSet {
    default: GpuMaterial,
    by_asset: HashMap<u64, GpuMaterial>,
    /// Batch lookup table (UV scale + transparency per asset and default).
    batch: BatchMaterials,
    /// Digest of the clamped material table folded into the frame hash.
    material_digest: u64,
    /// Keeps the base-colour GPU textures alive for their bind groups.
    _base_textures: HashMap<TextureId, GpuTexture>,
    /// Keeps the linear normal-map GPU textures alive for their bind groups.
    _normal_textures: HashMap<TextureId, GpuTexture>,
}

impl MaterialSet {
    fn bind_group(&self, material: Option<u64>) -> &wgpu::BindGroup {
        material
            .and_then(|asset| self.by_asset.get(&asset))
            .map(|material| &material.bind_group)
            .unwrap_or(&self.default.bind_group)
    }
}

/// Uploads one RGBA8 image as a texture with Repeat/Linear sampling in the
/// requested format (sRGB for base colour, linear `Rgba8Unorm` for normals).
fn upload_texture(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    label: &str,
    width: u32,
    height: u32,
    rgba8: &[u8],
    format: wgpu::TextureFormat,
) -> Result<GpuTexture, String> {
    let expected = (width as u64)
        .checked_mul(u64::from(height))
        .and_then(|pixels| pixels.checked_mul(4))
        .filter(|bytes| *bytes <= u64::MAX / 2)
        .ok_or_else(|| format!("{label}: dimensions overflow"))?;
    if u64::try_from(rgba8.len()).ok() != Some(expected) {
        return Err(format!(
            "{label}: {} bytes do not match {width}x{height} RGBA8",
            rgba8.len()
        ));
    }
    let texture = device.create_texture(&wgpu::TextureDescriptor {
        label: Some(label),
        size: wgpu::Extent3d {
            width,
            height,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format,
        usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
        view_formats: &[],
    });
    queue.write_texture(
        wgpu::TexelCopyTextureInfo {
            texture: &texture,
            mip_level: 0,
            origin: wgpu::Origin3d::ZERO,
            aspect: wgpu::TextureAspect::All,
        },
        rgba8,
        wgpu::TexelCopyBufferLayout {
            offset: 0,
            bytes_per_row: Some(width * 4),
            rows_per_image: Some(height),
        },
        wgpu::Extent3d {
            width,
            height,
            depth_or_array_layers: 1,
        },
    );
    let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
    Ok(GpuTexture {
        _texture: texture,
        view,
    })
}

#[allow(clippy::too_many_arguments)]
fn create_material_gpu(
    device: &wgpu::Device,
    layout: &wgpu::BindGroupLayout,
    sampler: &wgpu::Sampler,
    material: &CpuMaterial,
    base_view: &wgpu::TextureView,
    normal_view: &wgpu::TextureView,
    label: &str,
) -> GpuMaterial {
    let data = geometry::material_uniform_data(
        material.base_color,
        material.metallic,
        material.roughness,
        material.emissive,
        material.emissive_strength,
        material.uv_scale,
        material.normal_strength,
        material.alpha,
        material.ibl_scale,
    );
    let uniform = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
        label: Some(label),
        contents: bytemuck::cast_slice(&data),
        usage: wgpu::BufferUsages::UNIFORM,
    });
    let bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some(label),
        layout,
        entries: &[
            wgpu::BindGroupEntry {
                binding: 0,
                resource: uniform.as_entire_binding(),
            },
            wgpu::BindGroupEntry {
                binding: 1,
                resource: wgpu::BindingResource::TextureView(base_view),
            },
            wgpu::BindGroupEntry {
                binding: 2,
                resource: wgpu::BindingResource::Sampler(sampler),
            },
            wgpu::BindGroupEntry {
                binding: 4,
                resource: wgpu::BindingResource::TextureView(normal_view),
            },
            wgpu::BindGroupEntry {
                binding: 5,
                resource: wgpu::BindingResource::Sampler(sampler),
            },
        ],
    });
    GpuMaterial {
        _uniform: uniform,
        bind_group,
    }
}

/// Builds a full material set (white sRGB base fallback texture, flat linear
/// normal fallback texture, default material, one bind group per material)
/// from a validated plan. Nothing here mutates the backend; the caller swaps
/// the finished set in.
fn build_material_set(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    layout: &wgpu::BindGroupLayout,
    sampler: &wgpu::Sampler,
    plan: AssetPlan,
) -> Result<MaterialSet, String> {
    let material_digest = material_table_digest(
        &plan.default_material,
        &plan.materials,
        &plan.textures,
        &plan.normal_textures,
    );
    let batch = BatchMaterials {
        by_asset: plan
            .materials
            .iter()
            .map(|(asset, material)| (*asset, material.batch_material()))
            .collect(),
        default_transparent: plan.default_material.is_transparent(),
    };
    let white = upload_texture(
        device,
        queue,
        "lssmj-white-texture",
        1,
        1,
        &[255; 4],
        TEXTURE_FORMAT,
    )?;
    let flat_normal = upload_texture(
        device,
        queue,
        "lssmj-flat-normal-texture",
        1,
        1,
        &FLAT_NORMAL_RGBA,
        NORMAL_TEXTURE_FORMAT,
    )?;
    let mut base_textures = HashMap::with_capacity(plan.textures.len());
    for (id, image) in plan.textures {
        let texture = upload_texture(
            device,
            queue,
            &format!("lssmj-texture-{}", id.0),
            image.width,
            image.height,
            &image.rgba8,
            TEXTURE_FORMAT,
        )
        .map_err(|error| format!("{id}: {error}"))?;
        base_textures.insert(id, texture);
    }
    let mut normal_textures = HashMap::with_capacity(plan.normal_textures.len());
    for (id, image) in plan.normal_textures {
        let texture = upload_texture(
            device,
            queue,
            &format!("lssmj-normal-texture-{}", id.0),
            image.width,
            image.height,
            &image.rgba8,
            NORMAL_TEXTURE_FORMAT,
        )
        .map_err(|error| format!("normal {id}: {error}"))?;
        normal_textures.insert(id, texture);
    }
    let default = create_material_gpu(
        device,
        layout,
        sampler,
        &plan.default_material,
        &white.view,
        &flat_normal.view,
        "lssmj-material-default",
    );
    let mut by_asset = HashMap::with_capacity(plan.materials.len());
    for (asset, material) in &plan.materials {
        let base_view = material
            .texture
            .and_then(|id| base_textures.get(&id))
            .map(|texture| &texture.view)
            .unwrap_or(&white.view);
        let normal_view = material
            .normal_texture
            .and_then(|id| normal_textures.get(&id))
            .map(|texture| &texture.view)
            .unwrap_or(&flat_normal.view);
        by_asset.insert(
            *asset,
            create_material_gpu(
                device,
                layout,
                sampler,
                material,
                base_view,
                normal_view,
                &format!("lssmj-material-{asset}"),
            ),
        );
    }
    Ok(MaterialSet {
        default,
        by_asset,
        batch,
        material_digest,
        _base_textures: base_textures,
        _normal_textures: normal_textures,
    })
}

/// The default (no assets) material set: default material + white / flat
/// normal fallback textures.
fn empty_material_set(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    layout: &wgpu::BindGroupLayout,
    sampler: &wgpu::Sampler,
) -> Result<MaterialSet, String> {
    build_material_set(
        device,
        queue,
        layout,
        sampler,
        AssetPlan {
            textures: Vec::new(),
            normal_textures: Vec::new(),
            materials: Vec::new(),
            default_material: CpuMaterial::default(),
        },
    )
}

/// Per-model skin palette on the GPU: a read-only storage buffer holding the
/// column-major joint matrices (`joint_count * 64` bytes) plus the bind groups
/// used at group 3 (main skinned pipelines) and group 1 binding 3 (shadow
/// skinned pipelines). Only created for skinned models with `joint_count > 0`.
struct GpuSkinPalette {
    buffer: wgpu::Buffer,
    bind_group: wgpu::BindGroup,
    shadow_bind_group: wgpu::BindGroup,
    joint_count: usize,
}

/// Immutable GPU mesh of one loaded model: rest vertex/index buffers, index
/// count, skin flag, and an optional skin palette.
struct GpuMesh {
    vertex_buffer: wgpu::Buffer,
    index_buffer: wgpu::Buffer,
    index_count: u32,
    skinned: bool,
    palette: Option<GpuSkinPalette>,
}

/// Immutable GPU mesh cache: the shared indexed unit cube plus one
/// [`GpuMesh`] per loaded [`ModelId`]. Rebuilt on `apply_assets` and swapped
/// atomically; never mutated per frame.
struct GpuMeshCache {
    cube_vertex_buffer: wgpu::Buffer,
    cube_index_buffer: wgpu::Buffer,
    cube_index_count: u32,
    models: HashMap<ModelId, GpuMesh>,
}

impl GpuMeshCache {
    fn new(device: &wgpu::Device) -> Self {
        let (vertices, indices) = geometry::unit_cube_mesh();
        let cube_vertex_buffer = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("lssmj-unit-cube-vertices"),
            contents: bytemuck::cast_slice(&vertices),
            usage: wgpu::BufferUsages::VERTEX,
        });
        let cube_index_buffer = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("lssmj-unit-cube-indices"),
            contents: bytemuck::cast_slice(&indices),
            usage: wgpu::BufferUsages::INDEX,
        });
        Self {
            cube_vertex_buffer,
            cube_index_buffer,
            cube_index_count: indices.len() as u32,
            models: HashMap::new(),
        }
    }

    fn get(&self, id: ModelId) -> Option<&GpuMesh> {
        self.models.get(&id)
    }
}

/// Loaded models in deterministic ascending [`ModelId`] order; each loaded
/// model gets exactly one immutable GPU mesh (skinned models additionally get
/// a palette). Pure CPU planning step behind [`build_mesh_cache`].
fn plan_meshes(assets: &AssetLibrary) -> Vec<(ModelId, &ModelAsset)> {
    let mut entries: Vec<(ModelId, &ModelAsset)> = assets.models.iter().collect();
    entries.sort_by_key(|(id, _)| id.0);
    entries
}

/// Builds the immutable mesh cache for every loaded model in `assets`:
/// rest vertex buffer, index buffer, and (skinned models with joints) a skin
/// palette storage buffer + bind groups. Infallible GPU resource creation; the
/// caller swaps the returned cache in only after materials validated.
fn build_mesh_cache(
    device: &wgpu::Device,
    skin_layout: &wgpu::BindGroupLayout,
    shadow_skin_layout: &wgpu::BindGroupLayout,
    assets: &AssetLibrary,
) -> GpuMeshCache {
    let mut cache = GpuMeshCache::new(device);
    for (id, model) in plan_meshes(assets) {
        let tangents = model.tangents();
        let vertices: Vec<ModelVertexGpu> = model
            .rest_vertices()
            .iter()
            .enumerate()
            .map(|(index, vertex)| {
                let tangent = tangents.get(index).copied().unwrap_or([1.0, 0.0, 0.0, 1.0]);
                ModelVertexGpu::from_rest(vertex, tangent)
            })
            .collect();
        let vertex_buffer = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("lssmj-model-vertices"),
            contents: bytemuck::cast_slice(&vertices),
            usage: wgpu::BufferUsages::VERTEX,
        });
        let index_buffer = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("lssmj-model-indices"),
            contents: bytemuck::cast_slice(model.indices()),
            usage: wgpu::BufferUsages::INDEX,
        });
        let joint_count = model.skin_joint_count();
        let palette = if model.is_skinned() && joint_count > 0 {
            let buffer = device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("lssmj-skin-palette"),
                size: (joint_count as u64) * SKIN_MATRIX_SIZE * (MAX_SKIN_POSE_GROUPS as u64) * 4,
                usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            });
            let bind_group = create_skin_bind_group(
                device,
                skin_layout,
                0,
                &buffer,
                "lssmj-skin-palette-bind-group",
            );
            let shadow_bind_group = create_skin_bind_group(
                device,
                shadow_skin_layout,
                3,
                &buffer,
                "lssmj-shadow-skin-palette-bind-group",
            );
            Some(GpuSkinPalette {
                buffer,
                bind_group,
                shadow_bind_group,
                joint_count,
            })
        } else {
            None
        };
        cache.models.insert(
            id,
            GpuMesh {
                vertex_buffer,
                index_buffer,
                index_count: model.indices().len() as u32,
                skinned: model.is_skinned(),
                palette,
            },
        );
    }
    cache
}

/// Environment cubemap resources (diffuse irradiance + prefiltered specular
/// mip chain) and the clamped settings they were generated from.
struct EnvironmentGpu {
    settings: EnvironmentSettings,
    _irradiance: wgpu::Texture,
    irradiance_view: wgpu::TextureView,
    _specular: wgpu::Texture,
    specular_view: wgpu::TextureView,
}

/// Uploads one generated cubemap (`Rgba16Float`, 6 faces, all mips) and
/// returns the texture plus a cube-view.
fn create_env_cube(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    label: &str,
    generated: &GeneratedCubemap,
) -> (wgpu::Texture, wgpu::TextureView) {
    let mip_count = generated.mips.len().max(1) as u32;
    let texture = device.create_texture(&wgpu::TextureDescriptor {
        label: Some(label),
        size: wgpu::Extent3d {
            width: generated.size,
            height: generated.size,
            depth_or_array_layers: 6,
        },
        mip_level_count: mip_count,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: ENV_FORMAT,
        usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
        view_formats: &[],
    });
    for (mip, bytes) in generated.mips.iter().enumerate() {
        let size = (generated.size >> mip).max(1);
        let face_len = (size as usize) * (size as usize) * 8;
        for face in 0..6usize {
            let start = face * face_len;
            queue.write_texture(
                wgpu::TexelCopyTextureInfo {
                    texture: &texture,
                    mip_level: mip as u32,
                    origin: wgpu::Origin3d {
                        x: 0,
                        y: 0,
                        z: face as u32,
                    },
                    aspect: wgpu::TextureAspect::All,
                },
                &bytes[start..start + face_len],
                wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(size * 8),
                    rows_per_image: Some(size),
                },
                wgpu::Extent3d {
                    width: size,
                    height: size,
                    depth_or_array_layers: 1,
                },
            );
        }
    }
    let view = texture.create_view(&wgpu::TextureViewDescriptor {
        dimension: Some(wgpu::TextureViewDimension::Cube),
        ..wgpu::TextureViewDescriptor::default()
    });
    (texture, view)
}

impl EnvironmentGpu {
    /// Generates the irradiance + prefiltered specular cubemaps on the CPU
    /// from `settings` and uploads them as `Rgba16Float` cube textures.
    fn new(device: &wgpu::Device, queue: &wgpu::Queue, settings: EnvironmentSettings) -> Self {
        let irradiance = generate_irradiance_cubemap(&settings);
        let specular = generate_specular_cubemap(&settings);
        let (irradiance_texture, irradiance_view) =
            create_env_cube(device, queue, "lssmj-env-irradiance", &irradiance);
        let (specular_texture, specular_view) =
            create_env_cube(device, queue, "lssmj-env-specular", &specular);
        Self {
            settings,
            _irradiance: irradiance_texture,
            irradiance_view,
            _specular: specular_texture,
            specular_view,
        }
    }
}

/// CPU-side TAA history state: Halton frame counter, previous frame's
/// view-projections and camera world/near/far, and whether the history
/// textures hold a valid previous frame.
#[derive(Clone, Debug)]
struct TaaState {
    frame_index: u64,
    /// Previous frame's jittered view-projection (for reprojection into the
    /// previous jittered screen image).
    prev_vp: Option<Mat4>,
    /// Previous frame's unjittered view-projection (camera jump detection).
    prev_unjittered: Option<Mat4>,
    prev_camera_world: [f32; 3],
    prev_near: f32,
    prev_far: f32,
    valid: bool,
}

impl Default for TaaState {
    fn default() -> Self {
        Self {
            frame_index: 0,
            prev_vp: None,
            prev_unjittered: None,
            prev_camera_world: [0.0; 3],
            prev_near: 0.1,
            prev_far: 100.0,
            valid: false,
        }
    }
}

/// Per-frame camera/projection results of [`SceneGpu::write_frame_uniforms`]:
/// CSM data, jittered VP and inverse, TAA reprojection inputs and history
/// validity for the post uniforms and frame hash.
struct FrameUniforms {
    csm: CsmData,
    vp_jittered: Mat4,
    inv_vp: Mat4,
    jitter_px: [f32; 2],
    history_valid: bool,
    camera_world: [f32; 3],
    prev_vp: Mat4,
    prev_camera_world: [f32; 3],
    near_m: f32,
    far_m: f32,
    prev_near_m: f32,
    prev_far_m: f32,
}

/// Device-lifetime scene rendering resources shared by the surface backend and
/// the offscreen test rig: pipelines (opaque/transparent/shadow), CSM shadow
/// maps and uniforms, procedural IBL cubemaps, the material set, the immutable
/// mesh cache, the asset snapshot and TAA history state.
struct SceneGpu {
    globals: wgpu::Buffer,
    globals_bind_group: wgpu::BindGroup,
    shadow_globals: [wgpu::Buffer; geometry::CSM_CASCADE_COUNT],
    shadow_globals_bind_groups: [wgpu::BindGroup; geometry::CSM_CASCADE_COUNT],
    _csm_textures: [wgpu::Texture; geometry::CSM_CASCADE_COUNT],
    csm_views: [wgpu::TextureView; geometry::CSM_CASCADE_COUNT],
    csm_bind_group: wgpu::BindGroup,
    box_pipeline: wgpu::RenderPipeline,
    model_static_pipeline: wgpu::RenderPipeline,
    model_skinned_pipeline: wgpu::RenderPipeline,
    box_transparent_pipeline: wgpu::RenderPipeline,
    model_static_transparent_pipeline: wgpu::RenderPipeline,
    model_skinned_transparent_pipeline: wgpu::RenderPipeline,
    box_shadow_pipeline: wgpu::RenderPipeline,
    model_static_shadow_pipeline: wgpu::RenderPipeline,
    model_skinned_shadow_pipeline: wgpu::RenderPipeline,
    material_layout: wgpu::BindGroupLayout,
    skin_layout: wgpu::BindGroupLayout,
    shadow_skin_layout: wgpu::BindGroupLayout,
    csm_layout: wgpu::BindGroupLayout,
    sampler: wgpu::Sampler,
    env_sampler: wgpu::Sampler,
    env: EnvironmentGpu,
    materials: MaterialSet,
    meshes: GpuMeshCache,
    assets: Option<AssetLibrary>,
    taa: TaaState,
}

impl SceneGpu {
    fn new(
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        shader: &wgpu::ShaderModule,
        hdr_format: wgpu::TextureFormat,
    ) -> Result<Self, String> {
        let globals_layout = globals_layout(device);
        let shadow_globals_layout = shadow_globals_layout(device);
        let material_layout = material_layout(device);
        let csm_layout = csm_shadow_layout(device);
        let skin_layout = skin_layout(device);
        let shadow_skin_layout = shadow_skin_layout(device);

        let main_plain_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("lssmj-main-pipeline-layout"),
            bind_group_layouts: &[
                Some(&globals_layout),
                Some(&material_layout),
                Some(&csm_layout),
            ],
            immediate_size: 0,
        });
        let main_skinned_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("lssmj-main-skinned-pipeline-layout"),
            bind_group_layouts: &[
                Some(&globals_layout),
                Some(&material_layout),
                Some(&csm_layout),
                Some(&skin_layout),
            ],
            immediate_size: 0,
        });
        let shadow_plain_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("lssmj-shadow-pipeline-layout"),
            bind_group_layouts: &[Some(&shadow_globals_layout)],
            immediate_size: 0,
        });
        let shadow_skinned_layout =
            device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                label: Some("lssmj-shadow-skinned-pipeline-layout"),
                bind_group_layouts: &[Some(&shadow_globals_layout), Some(&shadow_skin_layout)],
                immediate_size: 0,
            });

        let cube_buffers = [Some(cube_vertex_layout()), Some(box_instance_layout())];
        let model_buffers = [Some(model_vertex_layout()), Some(model_instance_layout())];

        let box_pipeline = create_main_pipeline(
            device,
            "lssmj-box-pipeline",
            shader,
            &main_plain_layout,
            "vs_box_scene",
            &cube_buffers,
            hdr_format,
            false,
        );
        let model_static_pipeline = create_main_pipeline(
            device,
            "lssmj-model-static-pipeline",
            shader,
            &main_plain_layout,
            "vs_model_static_scene",
            &model_buffers,
            hdr_format,
            false,
        );
        let model_skinned_pipeline = create_main_pipeline(
            device,
            "lssmj-model-skinned-pipeline",
            shader,
            &main_skinned_layout,
            "vs_model_skinned_scene",
            &model_buffers,
            hdr_format,
            false,
        );
        let box_transparent_pipeline = create_main_pipeline(
            device,
            "lssmj-box-transparent-pipeline",
            shader,
            &main_plain_layout,
            "vs_box_scene",
            &cube_buffers,
            hdr_format,
            true,
        );
        let model_static_transparent_pipeline = create_main_pipeline(
            device,
            "lssmj-model-static-transparent-pipeline",
            shader,
            &main_plain_layout,
            "vs_model_static_scene",
            &model_buffers,
            hdr_format,
            true,
        );
        let model_skinned_transparent_pipeline = create_main_pipeline(
            device,
            "lssmj-model-skinned-transparent-pipeline",
            shader,
            &main_skinned_layout,
            "vs_model_skinned_scene",
            &model_buffers,
            hdr_format,
            true,
        );
        let box_shadow_pipeline = create_shadow_pipeline(
            device,
            "lssmj-box-shadow-pipeline",
            shader,
            &shadow_plain_layout,
            "vs_box_shadow",
            &cube_buffers,
        );
        let model_static_shadow_pipeline = create_shadow_pipeline(
            device,
            "lssmj-model-static-shadow-pipeline",
            shader,
            &shadow_plain_layout,
            "vs_model_static_shadow",
            &model_buffers,
        );
        let model_skinned_shadow_pipeline = create_shadow_pipeline(
            device,
            "lssmj-model-skinned-shadow-pipeline",
            shader,
            &shadow_skinned_layout,
            "vs_model_skinned_shadow",
            &model_buffers,
        );

        let globals = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("lssmj-scene-globals"),
            size: GLOBALS_SIZE,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let globals_bind_group = create_globals_bind_group(device, &globals_layout, &globals);

        let shadow_globals = std::array::from_fn(|_cascade| {
            device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("lssmj-shadow-globals"),
                size: SHADOW_GLOBALS_SIZE,
                usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            })
        });
        let shadow_globals_bind_groups = std::array::from_fn(|cascade| {
            create_shadow_globals_bind_group(
                device,
                &shadow_globals_layout,
                &shadow_globals[cascade],
            )
        });

        let mut csm_textures = Vec::with_capacity(geometry::CSM_CASCADE_COUNT);
        let mut csm_views = Vec::with_capacity(geometry::CSM_CASCADE_COUNT);
        for cascade in 0..geometry::CSM_CASCADE_COUNT {
            let (texture, view) = create_csm_shadow_texture(device, cascade);
            csm_textures.push(texture);
            csm_views.push(view);
        }
        let _csm_textures: [wgpu::Texture; geometry::CSM_CASCADE_COUNT] =
            csm_textures
                .try_into()
                .map_err(|_| "csm texture count mismatch".to_owned())?;
        let csm_views: [wgpu::TextureView; geometry::CSM_CASCADE_COUNT] = csm_views
            .try_into()
            .map_err(|_| "csm view count mismatch".to_owned())?;
        let sampler = create_sampler(device);
        let env_sampler = create_env_sampler(device);
        let env = EnvironmentGpu::new(device, queue, EnvironmentSettings::default());
        let csm_bind_group =
            create_csm_shadow_bind_group(device, &csm_layout, &csm_views, &env, &env_sampler);
        let materials = empty_material_set(device, queue, &material_layout, &sampler)?;
        let meshes = GpuMeshCache::new(device);

        Ok(Self {
            globals,
            globals_bind_group,
            shadow_globals,
            shadow_globals_bind_groups,
            _csm_textures,
            csm_views,
            csm_bind_group,
            box_pipeline,
            model_static_pipeline,
            model_skinned_pipeline,
            box_transparent_pipeline,
            model_static_transparent_pipeline,
            model_skinned_transparent_pipeline,
            box_shadow_pipeline,
            model_static_shadow_pipeline,
            model_skinned_shadow_pipeline,
            material_layout,
            skin_layout,
            shadow_skin_layout,
            csm_layout,
            sampler,
            env_sampler,
            env,
            materials,
            meshes,
            assets: None,
            taa: TaaState::default(),
        })
    }

    /// Validates `assets`, builds the material set and immutable mesh cache,
    /// then swaps all three (materials, meshes, snapshot) in atomically. On
    /// error nothing changes.
    fn apply_assets(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        assets: &AssetLibrary,
    ) -> Result<(), String> {
        let plan = plan_assets(assets, device.limits().max_texture_dimension_2d)?;
        let materials =
            build_material_set(device, queue, &self.material_layout, &self.sampler, plan)?;
        let meshes = build_mesh_cache(device, &self.skin_layout, &self.shadow_skin_layout, assets);
        self.materials = materials;
        self.meshes = meshes;
        self.assets = Some(assets.clone());
        Ok(())
    }

    /// Replaces only the material set (test/offscreen helper for plans that do
    /// not come from an `AssetLibrary`).
    #[cfg(test)]
    fn set_material_plan(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        plan: AssetPlan,
    ) -> Result<(), String> {
        let materials =
            build_material_set(device, queue, &self.material_layout, &self.sampler, plan)?;
        self.materials = materials;
        Ok(())
    }

    /// Regenerates the procedural environment cubemaps from `settings`
    /// (clamped by the caller) and swaps the group-4 bind group.
    fn set_environment(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        settings: EnvironmentSettings,
    ) {
        self.env = EnvironmentGpu::new(device, queue, settings);
        self.csm_bind_group = create_csm_shadow_bind_group(
            device,
            &self.csm_layout,
            &self.csm_views,
            &self.env,
            &self.env_sampler,
        );
    }

    fn environment(&self) -> EnvironmentSettings {
        self.env.settings
    }

    fn reset_taa(&mut self) {
        self.taa = TaaState::default();
    }

    fn material_digest(&self) -> u64 {
        self.materials.material_digest
    }

    /// Builds the per-frame instance batches on the CPU, resolving
    /// asset -> model bindings from the stored asset snapshot and using the
    /// material table's UV scales and transparency flags.
    fn batch_scene(
        &self,
        frame: &SceneFrame,
        pose_mixes: &HashMap<u64, PoseMix>,
        animation_time: f32,
    ) -> SceneBatches {
        let assets = self.assets.as_ref();
        let mut model_source = |asset: u64| -> Option<ModelBinding> {
            let library = assets?;
            let model = library.model_for_asset(asset)?;
            let model_id = library.model_id_for_asset(asset)?;
            Some(ModelBinding {
                model: model_id,
                skinned: model.is_skinned(),
            })
        };
        let mut pose_source = |entity_id: u64| -> Option<([f32; 4], [f32; 4])> {
            pose_mixes
                .get(&entity_id)
                .map(|mix| (mix.times_s, mix.weights))
        };
        geometry::batch_scene_with_pose(
            frame,
            &self.materials.batch,
            &mut model_source,
            &mut pose_source,
            animation_time,
        )
    }

    /// Writes the main `Globals` uniform and the three shadow `ShadowGlobals`
    /// uniforms for this frame, advancing the TAA state (jitter sequence,
    /// previous view-projection/camera, history validity, camera-jump reset)
    /// and returning the per-frame camera data used by the post uniforms and
    /// the frame hash.
    #[allow(clippy::too_many_arguments)]
    fn write_frame_uniforms(
        &mut self,
        queue: &wgpu::Queue,
        camera: &CameraState,
        width: u32,
        height: u32,
        camera_world_m: [f32; 3],
        shadows_enabled: bool,
        taa_enabled: bool,
    ) -> FrameUniforms {
        let (near_m, far_m) = geometry::camera_near_far(camera);
        let unjittered = geometry::view_projection(camera, width, height);
        let jitter_px = if taa_enabled {
            geometry::taa_jitter_px(self.taa.frame_index)
        } else {
            [0.0, 0.0]
        };
        let vp = geometry::view_projection_with_jitter(camera, width, height, jitter_px);
        let inv_vp = vp.inverse().unwrap_or(Mat4::IDENTITY);

        let mut history_valid = false;
        let mut prev_vp = unjittered;
        let mut prev_camera_world = camera_world_m;
        let mut prev_near_m = near_m;
        let mut prev_far_m = far_m;
        if taa_enabled
            && self.taa.valid
            && let (Some(saved_vp), Some(saved_unjittered)) =
                (self.taa.prev_vp, self.taa.prev_unjittered)
        {
            let mut matrix_delta = 0.0f32;
            for row in 0..4 {
                for col in 0..4 {
                    matrix_delta = matrix_delta
                        .max((unjittered.rows[row][col] - saved_unjittered.rows[row][col]).abs());
                }
            }
            let translation_delta = ((camera_world_m[0] - self.taa.prev_camera_world[0]).powi(2)
                + (camera_world_m[1] - self.taa.prev_camera_world[1]).powi(2)
                + (camera_world_m[2] - self.taa.prev_camera_world[2]).powi(2))
            .sqrt();
            if matrix_delta <= TAA_CAMERA_JUMP_MATRIX_DELTA
                && translation_delta <= TAA_CAMERA_JUMP_TRANSLATION_M
            {
                history_valid = true;
                prev_vp = saved_vp;
                prev_camera_world = self.taa.prev_camera_world;
                prev_near_m = self.taa.prev_near;
                prev_far_m = self.taa.prev_far;
            }
        }

        let csm = geometry::csm_data(
            camera,
            width.max(1) as f32 / height.max(1) as f32,
            camera_world_m,
        );
        let data = geometry::globals_data(
            &vp,
            &csm,
            camera_world_m,
            shadows_enabled,
            self.env.settings.ibl_strength,
        );
        queue.write_buffer(&self.globals, 0, bytemuck::cast_slice(&data));
        for cascade in 0..geometry::CSM_CASCADE_COUNT {
            let data = geometry::shadow_globals_data(&csm.light_vps[cascade], camera_world_m);
            queue.write_buffer(
                &self.shadow_globals[cascade],
                0,
                bytemuck::cast_slice(&data),
            );
        }

        // Advance history state for the next frame; a camera jump starts a
        // fresh history from this frame.
        self.taa.prev_vp = Some(vp);
        self.taa.prev_unjittered = Some(unjittered);
        self.taa.prev_camera_world = camera_world_m;
        self.taa.prev_near = near_m;
        self.taa.prev_far = far_m;
        self.taa.valid = taa_enabled;
        if taa_enabled {
            self.taa.frame_index = self.taa.frame_index.wrapping_add(1);
        } else {
            self.taa.frame_index = 0;
        }

        FrameUniforms {
            csm,
            vp_jittered: vp,
            inv_vp,
            jitter_px,
            history_valid,
            camera_world: camera_world_m,
            prev_vp,
            prev_camera_world,
            near_m,
            far_m,
            prev_near_m,
            prev_far_m,
        }
    }

    /// Uploads this frame's per-instance buffers (opaque and sorted
    /// transparent) and skin palettes.
    ///
    /// One vertex buffer is created per box/model batch (instance records
    /// only). For every skinned model used this frame, the model's palette
    /// buffer receives one group per distinct four-clock pose key used by its
    /// instances (four palettes per group, up to [`MAX_SKIN_POSE_GROUPS`]
    /// groups); each GPU instance stores the base matrix index of each slot
    /// plus its normalized weight. Static models and box batches never touch a
    /// palette. `skin_frames` records the uploaded combined matrices for the
    /// frame hash.
    fn prepare(
        &self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        batches: &SceneBatches,
        _animation_time: f32,
    ) -> PreparedScene {
        let mut prepared = PreparedScene::default();
        if batches.is_empty() {
            return prepared;
        }
        for batch in &batches.boxes {
            if batch.instances.is_empty() {
                continue;
            }
            let instances = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                label: Some("lssmj-box-instances"),
                contents: bytemuck::cast_slice(&batch.instances),
                usage: wgpu::BufferUsages::VERTEX,
            });
            prepared.box_batches.push(GpuBoxBatch {
                material: batch.material,
                instances,
                instance_count: batch.instances.len() as u32,
            });
        }
        // Collect the distinct four-clock pose keys per skinned model in
        // first-sighting order; each model uploads four palettes per group.
        let mut model_keys: HashMap<ModelId, Vec<[u32; MAX_POSE_BLEND_POSES]>> = HashMap::new();
        {
            let mut collect_keys = |batch: &geometry::ModelBatch| {
                let Some(mesh) = self.meshes.get(batch.model) else {
                    return;
                };
                if !mesh.skinned || mesh.palette.is_none() {
                    return;
                }
                let keys = model_keys.entry(batch.model).or_default();
                for instance in &batch.instances {
                    let (times, _) =
                        geometry::sanitize_pose_mix(instance.pose_times, instance.pose_weights);
                    let key = [
                        pose_time_bits(times[0]),
                        pose_time_bits(times[1]),
                        pose_time_bits(times[2]),
                        pose_time_bits(times[3]),
                    ];
                    if keys.len() < MAX_SKIN_POSE_GROUPS && !keys.contains(&key) {
                        keys.push(key);
                    }
                }
            };
            for batch in &batches.models {
                collect_keys(batch);
            }
            for batch in &batches.transparent {
                if let TransparentBatch::Model(batch) = batch {
                    collect_keys(batch);
                }
            }
        }
        let mut pose_info: HashMap<ModelId, ModelPoseUpload> = HashMap::new();
        for (model, keys) in model_keys {
            let Some(mesh) = self.meshes.get(model) else {
                continue;
            };
            let Some(palette) = mesh.palette.as_ref() else {
                continue;
            };
            let joint_count = palette.joint_count;
            if joint_count == 0 {
                continue;
            }
            let model_asset = self
                .assets
                .as_ref()
                .and_then(|assets| assets.models.get(model));
            let mut combined: Vec<[[f32; 4]; 4]> =
                Vec::with_capacity(keys.len() * MAX_POSE_BLEND_POSES * joint_count);
            let mut valid = true;
            for key in &keys {
                let mut previous_bits: Option<u32> = None;
                let mut previous: Option<Vec<[[f32; 4]; 4]>> = None;
                for &bits in key {
                    if previous_bits == Some(bits)
                        && let Some(frame) = previous.as_ref()
                    {
                        combined.extend_from_slice(frame);
                        continue;
                    }
                    let ok = model_asset
                        .and_then(|asset| asset.gpu_skin_frame(f32::from_bits(bits)))
                        .filter(|matrices| matrices.len() == joint_count);
                    if let Some(frame) = ok {
                        combined.extend_from_slice(&frame);
                        previous_bits = Some(bits);
                        previous = Some(frame);
                    } else if let Some(frame) = previous.as_ref() {
                        combined.extend_from_slice(frame);
                    } else {
                        valid = false;
                        break;
                    }
                }
                if !valid {
                    break;
                }
            }
            if valid && !combined.is_empty() {
                queue.write_buffer(&palette.buffer, 0, bytemuck::cast_slice(&combined));
                prepared.skin_frames.push((model, combined));
                pose_info.insert(
                    model,
                    ModelPoseUpload {
                        ready: true,
                        joint_count,
                        keys,
                    },
                );
            } else {
                pose_info.insert(
                    model,
                    ModelPoseUpload {
                        ready: false,
                        joint_count,
                        keys,
                    },
                );
            }
        }
        let build_instances = |batch: &geometry::ModelBatch| -> (wgpu::Buffer, u32, bool) {
            let upload = pose_info.get(&batch.model);
            let skinned = upload.is_some_and(|upload| upload.ready);
            let gpu_instances: Vec<GpuModelInstance> = batch
                .instances
                .iter()
                .map(|instance| {
                    let mut pose_bases = [0u32; MAX_POSE_BLEND_POSES];
                    let mut pose_weights = [1.0f32, 0.0, 0.0, 0.0];
                    if let Some(upload) = upload.filter(|upload| upload.ready) {
                        let (times, weights) =
                            geometry::sanitize_pose_mix(instance.pose_times, instance.pose_weights);
                        let key = [
                            pose_time_bits(times[0]),
                            pose_time_bits(times[1]),
                            pose_time_bits(times[2]),
                            pose_time_bits(times[3]),
                        ];
                        let group = upload
                            .keys
                            .iter()
                            .position(|existing| *existing == key)
                            .unwrap_or(0) as u32;
                        let joint_count = upload.joint_count as u32;
                        for (slot, base) in pose_bases.iter_mut().enumerate() {
                            *base =
                                (group * MAX_POSE_BLEND_POSES as u32 + slot as u32) * joint_count;
                        }
                        pose_weights = weights;
                    }
                    GpuModelInstance {
                        center: instance.center,
                        tint: instance.tint,
                        rotation: instance.rotation,
                        scale: instance.scale,
                        pose_bases,
                        pose_weights,
                    }
                })
                .collect();
            let instance_count = gpu_instances.len() as u32;
            let instances = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                label: Some("lssmj-model-instances"),
                contents: bytemuck::cast_slice(&gpu_instances),
                usage: wgpu::BufferUsages::VERTEX,
            });
            (instances, instance_count, skinned)
        };
        for batch in &batches.models {
            if batch.instances.is_empty() || self.meshes.get(batch.model).is_none() {
                continue;
            }
            let (instances, instance_count, skinned) = build_instances(batch);
            prepared.model_batches.push(GpuModelBatch {
                material: batch.material,
                model: batch.model,
                instances,
                instance_count,
                skinned,
            });
        }
        // Transparent batches keep their far-to-near order in `transparent`.
        for batch in &batches.transparent {
            match batch {
                TransparentBatch::Box(batch) => {
                    if batch.instances.is_empty() {
                        continue;
                    }
                    let instances = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                        label: Some("lssmj-box-transparent-instances"),
                        contents: bytemuck::cast_slice(&batch.instances),
                        usage: wgpu::BufferUsages::VERTEX,
                    });
                    prepared.transparent.push(GpuTransparentBatch::Box {
                        material: batch.material,
                        instances,
                        instance_count: batch.instances.len() as u32,
                    });
                }
                TransparentBatch::Model(batch) => {
                    if batch.instances.is_empty() || self.meshes.get(batch.model).is_none() {
                        continue;
                    }
                    let (instances, instance_count, skinned) = build_instances(batch);
                    prepared.transparent.push(GpuTransparentBatch::Model {
                        material: batch.material,
                        model: batch.model,
                        instances,
                        instance_count,
                        skinned,
                    });
                }
            }
        }
        prepared
    }
}

/// Per-model pose group table uploaded this frame: distinct `(time_a,
/// time_b)` bit keys and whether the palettes are valid on the GPU.
struct ModelPoseUpload {
    ready: bool,
    joint_count: usize,
    keys: Vec<[u32; MAX_POSE_BLEND_POSES]>,
}

fn pose_time_bits(seconds: f32) -> u32 {
    if seconds == 0.0 { 0 } else { seconds.to_bits() }
}

/// GPU-ready model instance record: logical model-instance fields plus the
/// per-slot palette matrix base indices and normalized blend weights consumed
/// by the skinning shader.
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, bytemuck::Pod, bytemuck::Zeroable)]
struct GpuModelInstance {
    center: [f32; 3],
    tint: [f32; 4],
    rotation: [f32; 4],
    scale: f32,
    pose_bases: [u32; MAX_POSE_BLEND_POSES],
    pose_weights: [f32; MAX_POSE_BLEND_POSES],
}

/// One prepared box batch for this frame: material key, instance buffer and
/// instance count.
struct GpuBoxBatch {
    material: Option<u64>,
    instances: wgpu::Buffer,
    instance_count: u32,
}

/// One prepared model batch for this frame: material key, model id, instance
/// buffer/count and whether the GPU skinning pipeline + uploaded palette apply.
struct GpuModelBatch {
    material: Option<u64>,
    model: ModelId,
    instances: wgpu::Buffer,
    instance_count: u32,
    skinned: bool,
}

/// One prepared transparent batch (already far-to-near sorted): either an
/// instanced box batch or an instanced model batch.
enum GpuTransparentBatch {
    Box {
        material: Option<u64>,
        instances: wgpu::Buffer,
        instance_count: u32,
    },
    Model {
        material: Option<u64>,
        model: ModelId,
        instances: wgpu::Buffer,
        instance_count: u32,
        skinned: bool,
    },
}

/// All per-frame GPU buffers and uploaded skin palettes.
#[derive(Default)]
struct PreparedScene {
    box_batches: Vec<GpuBoxBatch>,
    model_batches: Vec<GpuModelBatch>,
    transparent: Vec<GpuTransparentBatch>,
    skin_frames: Vec<(ModelId, Vec<[[f32; 4]; 4]>)>,
}

impl PreparedScene {
    fn is_empty(&self) -> bool {
        self.box_batches.is_empty() && self.model_batches.is_empty() && self.transparent.is_empty()
    }
}

/// CSM shadow passes: one depth-only pass per cascade, each clearing its own
/// `Depth32Float` map and drawing the whole instanced scene (boxes, static
/// models, GPU-skinned models) with that cascade's light matrix. Skipped when
/// shadows are disabled or the frame has no drawable batches.
fn record_csm_shadow_passes(
    encoder: &mut wgpu::CommandEncoder,
    scene: &SceneGpu,
    prepared: &PreparedScene,
    shadows_enabled: bool,
) {
    if !shadows_enabled || prepared.is_empty() {
        return;
    }
    for cascade in 0..geometry::CSM_CASCADE_COUNT {
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("lssmj-csm-shadow-pass"),
            color_attachments: &[],
            depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                view: &scene.csm_views[cascade],
                depth_ops: Some(wgpu::Operations {
                    load: wgpu::LoadOp::Clear(1.0),
                    store: wgpu::StoreOp::Store,
                }),
                stencil_ops: None,
            }),
            timestamp_writes: None,
            occlusion_query_set: None,
            multiview_mask: None,
        });
        let shadow_globals = &scene.shadow_globals_bind_groups[cascade];

        if !prepared.box_batches.is_empty() {
            pass.set_pipeline(&scene.box_shadow_pipeline);
            pass.set_bind_group(0, shadow_globals, &[]);
            pass.set_vertex_buffer(0, scene.meshes.cube_vertex_buffer.slice(..));
            pass.set_index_buffer(
                scene.meshes.cube_index_buffer.slice(..),
                wgpu::IndexFormat::Uint32,
            );
            for batch in &prepared.box_batches {
                pass.set_vertex_buffer(1, batch.instances.slice(..));
                pass.draw_indexed(0..scene.meshes.cube_index_count, 0, 0..batch.instance_count);
            }
        }

        let mut static_pipeline_set = false;
        for batch in prepared.model_batches.iter().filter(|batch| !batch.skinned) {
            let Some(mesh) = scene.meshes.get(batch.model) else {
                continue;
            };
            if !static_pipeline_set {
                pass.set_pipeline(&scene.model_static_shadow_pipeline);
                pass.set_bind_group(0, shadow_globals, &[]);
                static_pipeline_set = true;
            }
            pass.set_vertex_buffer(0, mesh.vertex_buffer.slice(..));
            pass.set_vertex_buffer(1, batch.instances.slice(..));
            pass.set_index_buffer(mesh.index_buffer.slice(..), wgpu::IndexFormat::Uint32);
            pass.draw_indexed(0..mesh.index_count, 0, 0..batch.instance_count);
        }

        let mut skinned_pipeline_set = false;
        for batch in prepared.model_batches.iter().filter(|batch| batch.skinned) {
            let Some(mesh) = scene.meshes.get(batch.model) else {
                continue;
            };
            let Some(palette) = mesh.palette.as_ref() else {
                continue;
            };
            if !skinned_pipeline_set {
                pass.set_pipeline(&scene.model_skinned_shadow_pipeline);
                pass.set_bind_group(0, shadow_globals, &[]);
                skinned_pipeline_set = true;
            }
            pass.set_bind_group(1, &palette.shadow_bind_group, &[]);
            pass.set_vertex_buffer(0, mesh.vertex_buffer.slice(..));
            pass.set_vertex_buffer(1, batch.instances.slice(..));
            pass.set_index_buffer(mesh.index_buffer.slice(..), wgpu::IndexFormat::Uint32);
            pass.draw_indexed(0..mesh.index_count, 0, 0..batch.instance_count);
        }
    }
}

/// Inputs of the main HDR scene pass (opaque + transparent, MRT output).
struct ScenePassTargets<'a> {
    scene: &'a SceneGpu,
    color_view: &'a wgpu::TextureView,
    indirect_view: &'a wgpu::TextureView,
    normal_view: &'a wgpu::TextureView,
    depth_view: &'a wgpu::TextureView,
    clear_rgba: [f32; 4],
    prepared: &'a PreparedScene,
}

/// Main depth-tested scene pass: clears the offscreen MRT targets (full HDR
/// colour, indirect-only HDR colour, geometric normal) and the depth buffer,
/// draws every opaque batch with depth write on, then draws the globally
/// far-to-near sorted transparent batches with the transparent pipelines
/// (LessEqual depth test, no depth write, straight-alpha blending).
fn record_scene_pass(encoder: &mut wgpu::CommandEncoder, targets: ScenePassTargets<'_>) {
    let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
        label: Some("lssmj-scene-pass"),
        color_attachments: &[
            Some(wgpu::RenderPassColorAttachment {
                view: targets.color_view,
                depth_slice: None,
                resolve_target: None,
                ops: wgpu::Operations {
                    load: wgpu::LoadOp::Clear(clear_color(targets.clear_rgba)),
                    store: wgpu::StoreOp::Store,
                },
            }),
            Some(wgpu::RenderPassColorAttachment {
                view: targets.indirect_view,
                depth_slice: None,
                resolve_target: None,
                ops: wgpu::Operations {
                    load: wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT),
                    store: wgpu::StoreOp::Store,
                },
            }),
            Some(wgpu::RenderPassColorAttachment {
                view: targets.normal_view,
                depth_slice: None,
                resolve_target: None,
                ops: wgpu::Operations {
                    load: wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT),
                    store: wgpu::StoreOp::Store,
                },
            }),
        ],
        depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
            view: targets.depth_view,
            depth_ops: Some(wgpu::Operations {
                load: wgpu::LoadOp::Clear(1.0),
                store: wgpu::StoreOp::Store,
            }),
            stencil_ops: None,
        }),
        timestamp_writes: None,
        occlusion_query_set: None,
        multiview_mask: None,
    });
    let scene = targets.scene;
    let prepared = targets.prepared;
    if prepared.is_empty() {
        return;
    }
    pass.set_bind_group(0, &scene.globals_bind_group, &[]);
    pass.set_bind_group(2, &scene.csm_bind_group, &[]);

    // ---- Opaque: depth write on, depth compare Less ----
    if !prepared.box_batches.is_empty() {
        pass.set_pipeline(&scene.box_pipeline);
        pass.set_vertex_buffer(0, scene.meshes.cube_vertex_buffer.slice(..));
        pass.set_index_buffer(
            scene.meshes.cube_index_buffer.slice(..),
            wgpu::IndexFormat::Uint32,
        );
        for batch in &prepared.box_batches {
            pass.set_bind_group(1, scene.materials.bind_group(batch.material), &[]);
            pass.set_vertex_buffer(1, batch.instances.slice(..));
            pass.draw_indexed(0..scene.meshes.cube_index_count, 0, 0..batch.instance_count);
        }
    }

    let mut static_pipeline_set = false;
    for batch in prepared.model_batches.iter().filter(|batch| !batch.skinned) {
        let Some(mesh) = scene.meshes.get(batch.model) else {
            continue;
        };
        if !static_pipeline_set {
            pass.set_pipeline(&scene.model_static_pipeline);
            static_pipeline_set = true;
        }
        pass.set_bind_group(1, scene.materials.bind_group(batch.material), &[]);
        pass.set_vertex_buffer(0, mesh.vertex_buffer.slice(..));
        pass.set_vertex_buffer(1, batch.instances.slice(..));
        pass.set_index_buffer(mesh.index_buffer.slice(..), wgpu::IndexFormat::Uint32);
        pass.draw_indexed(0..mesh.index_count, 0, 0..batch.instance_count);
    }

    let mut skinned_pipeline_set = false;
    for batch in prepared.model_batches.iter().filter(|batch| batch.skinned) {
        let Some(mesh) = scene.meshes.get(batch.model) else {
            continue;
        };
        let Some(palette) = mesh.palette.as_ref() else {
            continue;
        };
        if !skinned_pipeline_set {
            pass.set_pipeline(&scene.model_skinned_pipeline);
            skinned_pipeline_set = true;
        }
        pass.set_bind_group(1, scene.materials.bind_group(batch.material), &[]);
        pass.set_bind_group(3, &palette.bind_group, &[]);
        pass.set_vertex_buffer(0, mesh.vertex_buffer.slice(..));
        pass.set_vertex_buffer(1, batch.instances.slice(..));
        pass.set_index_buffer(mesh.index_buffer.slice(..), wgpu::IndexFormat::Uint32);
        pass.draw_indexed(0..mesh.index_count, 0, 0..batch.instance_count);
    }

    // ---- Transparent: sorted far-to-near, depth write off, alpha blend ----
    for batch in &prepared.transparent {
        match batch {
            GpuTransparentBatch::Box {
                material,
                instances,
                instance_count,
            } => {
                pass.set_pipeline(&scene.box_transparent_pipeline);
                pass.set_vertex_buffer(0, scene.meshes.cube_vertex_buffer.slice(..));
                pass.set_index_buffer(
                    scene.meshes.cube_index_buffer.slice(..),
                    wgpu::IndexFormat::Uint32,
                );
                pass.set_bind_group(1, scene.materials.bind_group(*material), &[]);
                pass.set_vertex_buffer(1, instances.slice(..));
                pass.draw_indexed(0..scene.meshes.cube_index_count, 0, 0..*instance_count);
            }
            GpuTransparentBatch::Model {
                material,
                model,
                instances,
                instance_count,
                skinned,
            } => {
                let Some(mesh) = scene.meshes.get(*model) else {
                    continue;
                };
                if *skinned {
                    let Some(palette) = mesh.palette.as_ref() else {
                        continue;
                    };
                    pass.set_pipeline(&scene.model_skinned_transparent_pipeline);
                    pass.set_bind_group(3, &palette.bind_group, &[]);
                } else {
                    pass.set_pipeline(&scene.model_static_transparent_pipeline);
                }
                pass.set_bind_group(1, scene.materials.bind_group(*material), &[]);
                pass.set_vertex_buffer(0, mesh.vertex_buffer.slice(..));
                pass.set_vertex_buffer(1, instances.slice(..));
                pass.set_index_buffer(mesh.index_buffer.slice(..), wgpu::IndexFormat::Uint32);
                pass.draw_indexed(0..mesh.index_count, 0, 0..*instance_count);
            }
        }
    }
}

/// Records one fullscreen-triangle pass (no depth, no vertex buffer) that
/// clears `color_view` and lets the fragment shader overwrite every pixel.
fn record_fullscreen_pass(
    encoder: &mut wgpu::CommandEncoder,
    label: &'static str,
    pipeline: &wgpu::RenderPipeline,
    bind_group: &wgpu::BindGroup,
    color_view: &wgpu::TextureView,
) {
    let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
        label: Some(label),
        color_attachments: &[Some(wgpu::RenderPassColorAttachment {
            view: color_view,
            depth_slice: None,
            resolve_target: None,
            ops: wgpu::Operations {
                load: wgpu::LoadOp::Clear(wgpu::Color::BLACK),
                store: wgpu::StoreOp::Store,
            },
        })],
        depth_stencil_attachment: None,
        timestamp_writes: None,
        occlusion_query_set: None,
        multiview_mask: None,
    });
    pass.set_pipeline(pipeline);
    pass.set_bind_group(0, bind_group, &[]);
    pass.draw(0..3, 0..1);
}

/// Records the half-res SSAO pass, its separable H/V blur, and the AO apply
/// pass that multiplies AO into the indirect/IBL term only.
fn record_ssao_passes(
    encoder: &mut wgpu::CommandEncoder,
    post: &PostResources,
    targets: &PostTargets,
) {
    record_fullscreen_pass(
        encoder,
        "lssmj-ssao-pass",
        &post.ssao_pipeline,
        &targets.ssao_bind_group,
        &targets.ao_raw_view,
    );
    record_fullscreen_pass(
        encoder,
        "lssmj-ao-blur-h-pass",
        &post.ao_blur_pipeline,
        &targets.ao_blur_h_bind_group,
        &targets.ao_blur_a_view,
    );
    record_fullscreen_pass(
        encoder,
        "lssmj-ao-blur-v-pass",
        &post.ao_blur_pipeline,
        &targets.ao_blur_v_bind_group,
        &targets.ao_blur_b_view,
    );
    record_fullscreen_pass(
        encoder,
        "lssmj-ao-apply-pass",
        &post.ao_apply_pipeline,
        &targets.ao_apply_bind_group,
        &targets.hdr_ao_view,
    );
}

/// Records the TAA resolve pass into `hdr_resolved_view`; when TAA is enabled
/// copies the resolved colour and current depth into the history textures for
/// the next frame.
fn record_taa_pass(
    encoder: &mut wgpu::CommandEncoder,
    post: &PostResources,
    targets: &PostTargets,
    taa_enabled: bool,
) {
    record_fullscreen_pass(
        encoder,
        "lssmj-taa-pass",
        &post.taa_pipeline,
        &targets.taa_bind_group,
        &targets.hdr_resolved_view,
    );
    if taa_enabled {
        encoder.copy_texture_to_texture(
            targets._hdr_resolved.as_image_copy(),
            targets._hdr_history.as_image_copy(),
            targets.extent,
        );
        encoder.copy_texture_to_texture(
            targets.depth_texture.as_image_copy(),
            targets._prev_depth.as_image_copy(),
            targets.extent,
        );
    }
}

/// Records the post-TAA chain onto `surface_view`: optionally the bloom chain
/// (extract -> blur H -> blur V), then the DOF pass into `hdr_dof_view`, then
/// the composite pass. When `bloom_enabled` is false the bloom passes are
/// skipped entirely; the composite never samples the bloom targets then.
fn record_post_passes(
    encoder: &mut wgpu::CommandEncoder,
    post: &PostResources,
    targets: &PostTargets,
    bloom_enabled: bool,
    composite_pipeline: &wgpu::RenderPipeline,
    surface_view: &wgpu::TextureView,
) {
    if bloom_enabled {
        record_fullscreen_pass(
            encoder,
            "lssmj-bloom-extract-pass",
            &post.extract_pipeline,
            &targets.extract_bind_group,
            &targets.bloom_a_view,
        );
        record_fullscreen_pass(
            encoder,
            "lssmj-bloom-blur-h-pass",
            &post.blur_pipeline,
            &targets.blur_h_bind_group,
            &targets.bloom_b_view,
        );
        record_fullscreen_pass(
            encoder,
            "lssmj-bloom-blur-v-pass",
            &post.blur_pipeline,
            &targets.blur_v_bind_group,
            &targets.bloom_a_view,
        );
    }
    record_fullscreen_pass(
        encoder,
        "lssmj-dof-pass",
        &post.dof_pipeline,
        &targets.dof_bind_group,
        &targets.hdr_dof_view,
    );
    record_fullscreen_pass(
        encoder,
        "lssmj-post-composite-pass",
        composite_pipeline,
        &targets.composite_bind_group,
        surface_view,
    );
}

/// Everything needed to record one full frame chain: CSM shadows -> HDR scene
/// (opaque + sorted transparent) -> SSAO + AO apply -> TAA -> bloom -> DOF ->
/// composite. Shared by the surface backend and the offscreen GPU smoke rig.
struct FramePassInputs<'a> {
    scene: &'a SceneGpu,
    prepared: &'a PreparedScene,
    post: &'a PostResources,
    targets: &'a PostTargets,
    clear_rgba: [f32; 4],
    shadows_enabled: bool,
    taa_enabled: bool,
    bloom_enabled: bool,
    composite_pipeline: &'a wgpu::RenderPipeline,
    target_view: &'a wgpu::TextureView,
}

fn record_frame_passes(encoder: &mut wgpu::CommandEncoder, inputs: FramePassInputs<'_>) {
    let targets = inputs.targets;
    record_csm_shadow_passes(
        encoder,
        inputs.scene,
        inputs.prepared,
        inputs.shadows_enabled,
    );
    record_scene_pass(
        encoder,
        ScenePassTargets {
            scene: inputs.scene,
            color_view: &targets.hdr_full_view,
            indirect_view: &targets.hdr_indirect_view,
            normal_view: &targets.normal_view,
            depth_view: &targets.depth_view,
            clear_rgba: inputs.clear_rgba,
            prepared: inputs.prepared,
        },
    );
    record_ssao_passes(encoder, inputs.post, targets);
    record_taa_pass(encoder, inputs.post, targets, inputs.taa_enabled);
    record_post_passes(
        encoder,
        inputs.post,
        targets,
        inputs.bloom_enabled,
        inputs.composite_pipeline,
        inputs.target_view,
    );
}

/// Writes the composite, SSAO, TAA and DOF uniforms for the frame described
/// by `frame` and the effective (clamped) post settings.
fn write_post_uniforms(
    queue: &wgpu::Queue,
    post: &PostResources,
    frame: &FrameUniforms,
    settings: &PostFxSettings,
    width: u32,
    height: u32,
) {
    let effective = settings.clamp();
    let post_data = geometry::post_uniform_data(&effective, width, height);
    queue.write_buffer(&post.post_uniform, 0, bytemuck::cast_slice(&post_data));
    let ssao = geometry::ssao_uniform_data(
        &frame.vp_jittered,
        &frame.inv_vp,
        width,
        height,
        geometry::SSAO_RADIUS_M,
        geometry::SSAO_BIAS,
        effective.ssao_strength,
    );
    queue.write_buffer(&post.ssao_uniform, 0, bytemuck::cast_slice(&ssao));
    let taa = geometry::taa_uniform_data(
        &frame.inv_vp,
        &frame.prev_vp,
        frame.camera_world,
        frame.prev_camera_world,
        frame.history_valid,
        geometry::TAA_CURRENT_WEIGHT,
        frame.near_m,
        frame.far_m,
        frame.prev_near_m,
        frame.prev_far_m,
    );
    queue.write_buffer(&post.taa_uniform, 0, bytemuck::cast_slice(&taa));
    let dof = geometry::dof_uniform_data(&effective, width, height, frame.near_m, frame.far_m);
    queue.write_buffer(&post.dof_uniform, 0, bytemuck::cast_slice(&dof));
}

fn clear_color(clear_rgba: [f32; 4]) -> wgpu::Color {
    wgpu::Color {
        r: f64::from(clear_rgba[0].clamp(0.0, 1.0)),
        g: f64::from(clear_rgba[1].clamp(0.0, 1.0)),
        b: f64::from(clear_rgba[2].clamp(0.0, 1.0)),
        a: f64::from(clear_rgba[3].clamp(0.0, 1.0)),
    }
}

fn preferred_format(formats: &[wgpu::TextureFormat]) -> Option<wgpu::TextureFormat> {
    formats
        .iter()
        .copied()
        .find(wgpu::TextureFormat::is_srgb)
        .or_else(|| formats.first().copied())
}

fn request_device_blocking(
    adapter: &wgpu::Adapter,
    label: &'static str,
) -> Result<(wgpu::Device, wgpu::Queue), String> {
    pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
        label: Some(label),
        required_features: wgpu::Features::empty(),
        required_limits: wgpu::Limits::default(),
        experimental_features: wgpu::ExperimentalFeatures::disabled(),
        memory_hints: wgpu::MemoryHints::MemoryUsage,
        trace: wgpu::Trace::Off,
    }))
    .map_err(|error| format!("request_device: {error:?}"))
}

/// Group 0 (main pipelines): the `Globals` uniform at binding 0 only, so the
/// shadow pipelines can use a separate layout with `ShadowGlobals` at binding 1
/// without ever referencing the cascade depth maps.
fn globals_layout(device: &wgpu::Device) -> wgpu::BindGroupLayout {
    device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
        label: Some("lssmj-scene-globals-layout"),
        entries: &[wgpu::BindGroupLayoutEntry {
            binding: 0,
            visibility: wgpu::ShaderStages::VERTEX | wgpu::ShaderStages::FRAGMENT,
            ty: wgpu::BindingType::Buffer {
                ty: wgpu::BufferBindingType::Uniform,
                has_dynamic_offset: false,
                min_binding_size: NonZeroU64::new(GLOBALS_SIZE),
            },
            count: None,
        }],
    })
}

/// Group 0 (shadow pipelines): the per-cascade `ShadowGlobals` uniform at
/// binding 1 (vertex stage only).
fn shadow_globals_layout(device: &wgpu::Device) -> wgpu::BindGroupLayout {
    device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
        label: Some("lssmj-shadow-globals-layout"),
        entries: &[wgpu::BindGroupLayoutEntry {
            binding: 1,
            visibility: wgpu::ShaderStages::VERTEX,
            ty: wgpu::BindingType::Buffer {
                ty: wgpu::BufferBindingType::Uniform,
                has_dynamic_offset: false,
                min_binding_size: NonZeroU64::new(SHADOW_GLOBALS_SIZE),
            },
            count: None,
        }],
    })
}

/// Group 1 (main pipelines): per-material uniform, sRGB base-colour texture,
/// shared Repeat/Linear sampler, linear normal texture and normal sampler.
fn material_layout(device: &wgpu::Device) -> wgpu::BindGroupLayout {
    let texture = |binding: u32| wgpu::BindGroupLayoutEntry {
        binding,
        visibility: wgpu::ShaderStages::FRAGMENT,
        ty: wgpu::BindingType::Texture {
            sample_type: wgpu::TextureSampleType::Float { filterable: true },
            view_dimension: wgpu::TextureViewDimension::D2,
            multisampled: false,
        },
        count: None,
    };
    let sampler = |binding: u32| wgpu::BindGroupLayoutEntry {
        binding,
        visibility: wgpu::ShaderStages::FRAGMENT,
        ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
        count: None,
    };
    device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
        label: Some("lssmj-scene-material-layout"),
        entries: &[
            wgpu::BindGroupLayoutEntry {
                binding: 0,
                visibility: wgpu::ShaderStages::FRAGMENT,
                ty: wgpu::BindingType::Buffer {
                    ty: wgpu::BufferBindingType::Uniform,
                    has_dynamic_offset: false,
                    min_binding_size: NonZeroU64::new(MATERIAL_SIZE),
                },
                count: None,
            },
            texture(1),
            sampler(2),
            texture(4),
            sampler(5),
        ],
    })
}

/// Group 2 (main fragment stage): the three CSM depth textures (`textureLoad`
/// PCF, no sampler) plus the procedural IBL cubemaps (irradiance, prefiltered
/// specular) and their clamp/linear sampler at bindings 3..5.
fn csm_shadow_layout(device: &wgpu::Device) -> wgpu::BindGroupLayout {
    let depth = |binding: u32| wgpu::BindGroupLayoutEntry {
        binding,
        visibility: wgpu::ShaderStages::FRAGMENT,
        ty: wgpu::BindingType::Texture {
            sample_type: wgpu::TextureSampleType::Depth,
            view_dimension: wgpu::TextureViewDimension::D2,
            multisampled: false,
        },
        count: None,
    };
    let cube = |binding: u32| wgpu::BindGroupLayoutEntry {
        binding,
        visibility: wgpu::ShaderStages::FRAGMENT,
        ty: wgpu::BindingType::Texture {
            sample_type: wgpu::TextureSampleType::Float { filterable: true },
            view_dimension: wgpu::TextureViewDimension::Cube,
            multisampled: false,
        },
        count: None,
    };
    device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
        label: Some("lssmj-csm-shadow-layout"),
        entries: &[
            depth(0),
            depth(1),
            depth(2),
            cube(3),
            cube(4),
            wgpu::BindGroupLayoutEntry {
                binding: 5,
                visibility: wgpu::ShaderStages::FRAGMENT,
                ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                count: None,
            },
        ],
    })
}

/// Group 3 (main skinned pipelines): read-only skin palette storage buffer.
fn skin_layout(device: &wgpu::Device) -> wgpu::BindGroupLayout {
    device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
        label: Some("lssmj-skin-palette-layout"),
        entries: &[skin_storage_entry(0)],
    })
}

/// Group 1 (skinned shadow pipelines): the same read-only skin palette storage
/// buffer at binding 3 (unique module-wide binding).
fn shadow_skin_layout(device: &wgpu::Device) -> wgpu::BindGroupLayout {
    device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
        label: Some("lssmj-shadow-skin-palette-layout"),
        entries: &[skin_storage_entry(3)],
    })
}

fn skin_storage_entry(binding: u32) -> wgpu::BindGroupLayoutEntry {
    wgpu::BindGroupLayoutEntry {
        binding,
        visibility: wgpu::ShaderStages::VERTEX,
        ty: wgpu::BindingType::Buffer {
            ty: wgpu::BufferBindingType::Storage { read_only: true },
            has_dynamic_offset: false,
            min_binding_size: NonZeroU64::new(SKIN_MATRIX_SIZE),
        },
        count: None,
    }
}

/// Bloom extract bind group layout: binding 0 filterable texture (the
/// full-resolution HDR target), binding 1 filtering sampler (clamp-to-edge).
fn post_extract_layout(device: &wgpu::Device) -> wgpu::BindGroupLayout {
    device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
        label: Some("lssmj-bloom-extract-layout"),
        entries: &[
            wgpu::BindGroupLayoutEntry {
                binding: 0,
                visibility: wgpu::ShaderStages::FRAGMENT,
                ty: wgpu::BindingType::Texture {
                    sample_type: wgpu::TextureSampleType::Float { filterable: true },
                    view_dimension: wgpu::TextureViewDimension::D2,
                    multisampled: false,
                },
                count: None,
            },
            wgpu::BindGroupLayoutEntry {
                binding: 1,
                visibility: wgpu::ShaderStages::FRAGMENT,
                ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                count: None,
            },
        ],
    })
}

/// Bloom blur bind group layout: binding 2 blur uniform (`BlurParams`), binding
/// 3 filterable source texture, binding 4 filtering sampler. Binding numbers
/// are module-unique in `post.wgsl` so no entry point aliases a binding.
fn post_blur_layout(device: &wgpu::Device) -> wgpu::BindGroupLayout {
    device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
        label: Some("lssmj-bloom-blur-layout"),
        entries: &[
            wgpu::BindGroupLayoutEntry {
                binding: 2,
                visibility: wgpu::ShaderStages::FRAGMENT,
                ty: wgpu::BindingType::Buffer {
                    ty: wgpu::BufferBindingType::Uniform,
                    has_dynamic_offset: false,
                    min_binding_size: NonZeroU64::new(BLUR_UNIFORM_SIZE),
                },
                count: None,
            },
            wgpu::BindGroupLayoutEntry {
                binding: 3,
                visibility: wgpu::ShaderStages::FRAGMENT,
                ty: wgpu::BindingType::Texture {
                    sample_type: wgpu::TextureSampleType::Float { filterable: true },
                    view_dimension: wgpu::TextureViewDimension::D2,
                    multisampled: false,
                },
                count: None,
            },
            wgpu::BindGroupLayoutEntry {
                binding: 4,
                visibility: wgpu::ShaderStages::FRAGMENT,
                ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                count: None,
            },
        ],
    })
}

/// Composite bind group layout: binding 5 post uniform (`PostParams`), binding
/// 6 the full-resolution HDR texture, binding 7 the blurred bloom texture,
/// binding 8 the filtering clamp sampler.
fn post_composite_layout(device: &wgpu::Device) -> wgpu::BindGroupLayout {
    let texture = |binding: u32| wgpu::BindGroupLayoutEntry {
        binding,
        visibility: wgpu::ShaderStages::FRAGMENT,
        ty: wgpu::BindingType::Texture {
            sample_type: wgpu::TextureSampleType::Float { filterable: true },
            view_dimension: wgpu::TextureViewDimension::D2,
            multisampled: false,
        },
        count: None,
    };
    device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
        label: Some("lssmj-post-composite-layout"),
        entries: &[
            wgpu::BindGroupLayoutEntry {
                binding: 5,
                visibility: wgpu::ShaderStages::FRAGMENT,
                ty: wgpu::BindingType::Buffer {
                    ty: wgpu::BufferBindingType::Uniform,
                    has_dynamic_offset: false,
                    min_binding_size: NonZeroU64::new(POST_UNIFORM_SIZE),
                },
                count: None,
            },
            texture(6),
            texture(7),
            wgpu::BindGroupLayoutEntry {
                binding: 8,
                visibility: wgpu::ShaderStages::FRAGMENT,
                ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                count: None,
            },
        ],
    })
}

/// SSAO bind group layout: binding 9 `SsaoParams` uniform, binding 10 scene
/// depth texture, binding 11 scene normal texture (unfilterable float, read
/// with `textureLoad` only).
fn post_ssao_layout(device: &wgpu::Device) -> wgpu::BindGroupLayout {
    device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
        label: Some("lssmj-ssao-layout"),
        entries: &[
            wgpu::BindGroupLayoutEntry {
                binding: 9,
                visibility: wgpu::ShaderStages::FRAGMENT,
                ty: wgpu::BindingType::Buffer {
                    ty: wgpu::BufferBindingType::Uniform,
                    has_dynamic_offset: false,
                    min_binding_size: NonZeroU64::new(SSAO_UNIFORM_SIZE),
                },
                count: None,
            },
            wgpu::BindGroupLayoutEntry {
                binding: 10,
                visibility: wgpu::ShaderStages::FRAGMENT,
                ty: wgpu::BindingType::Texture {
                    sample_type: wgpu::TextureSampleType::Depth,
                    view_dimension: wgpu::TextureViewDimension::D2,
                    multisampled: false,
                },
                count: None,
            },
            wgpu::BindGroupLayoutEntry {
                binding: 11,
                visibility: wgpu::ShaderStages::FRAGMENT,
                ty: wgpu::BindingType::Texture {
                    sample_type: wgpu::TextureSampleType::Float { filterable: false },
                    view_dimension: wgpu::TextureViewDimension::D2,
                    multisampled: false,
                },
                count: None,
            },
        ],
    })
}

/// AO apply bind group layout: binding 9 `SsaoParams` uniform (strength),
/// binding 12 blurred AO texture, binding 19 full scene colour, binding 20
/// indirect-only scene colour, binding 8 clamp/linear sampler.
fn post_ao_apply_layout(device: &wgpu::Device) -> wgpu::BindGroupLayout {
    let texture = |binding: u32| wgpu::BindGroupLayoutEntry {
        binding,
        visibility: wgpu::ShaderStages::FRAGMENT,
        ty: wgpu::BindingType::Texture {
            sample_type: wgpu::TextureSampleType::Float { filterable: true },
            view_dimension: wgpu::TextureViewDimension::D2,
            multisampled: false,
        },
        count: None,
    };
    device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
        label: Some("lssmj-ao-apply-layout"),
        entries: &[
            wgpu::BindGroupLayoutEntry {
                binding: 9,
                visibility: wgpu::ShaderStages::FRAGMENT,
                ty: wgpu::BindingType::Buffer {
                    ty: wgpu::BufferBindingType::Uniform,
                    has_dynamic_offset: false,
                    min_binding_size: NonZeroU64::new(SSAO_UNIFORM_SIZE),
                },
                count: None,
            },
            texture(12),
            texture(19),
            texture(20),
            wgpu::BindGroupLayoutEntry {
                binding: 8,
                visibility: wgpu::ShaderStages::FRAGMENT,
                ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                count: None,
            },
        ],
    })
}

/// TAA bind group layout: binding 13 `TaaParams` uniform, binding 14 history
/// colour, binding 15 current AO-applied colour, binding 10 current depth,
/// binding 16 previous depth, binding 8 clamp/linear sampler.
fn post_taa_layout(device: &wgpu::Device) -> wgpu::BindGroupLayout {
    let texture = |binding: u32| wgpu::BindGroupLayoutEntry {
        binding,
        visibility: wgpu::ShaderStages::FRAGMENT,
        ty: wgpu::BindingType::Texture {
            sample_type: wgpu::TextureSampleType::Float { filterable: true },
            view_dimension: wgpu::TextureViewDimension::D2,
            multisampled: false,
        },
        count: None,
    };
    let depth = |binding: u32| wgpu::BindGroupLayoutEntry {
        binding,
        visibility: wgpu::ShaderStages::FRAGMENT,
        ty: wgpu::BindingType::Texture {
            sample_type: wgpu::TextureSampleType::Depth,
            view_dimension: wgpu::TextureViewDimension::D2,
            multisampled: false,
        },
        count: None,
    };
    device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
        label: Some("lssmj-taa-layout"),
        entries: &[
            wgpu::BindGroupLayoutEntry {
                binding: 13,
                visibility: wgpu::ShaderStages::FRAGMENT,
                ty: wgpu::BindingType::Buffer {
                    ty: wgpu::BufferBindingType::Uniform,
                    has_dynamic_offset: false,
                    min_binding_size: NonZeroU64::new(TAA_UNIFORM_SIZE),
                },
                count: None,
            },
            texture(14),
            texture(15),
            depth(10),
            depth(16),
            wgpu::BindGroupLayoutEntry {
                binding: 8,
                visibility: wgpu::ShaderStages::FRAGMENT,
                ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                count: None,
            },
        ],
    })
}

/// DOF bind group layout: binding 17 `DofParams` uniform, binding 18 resolved
/// HDR colour, binding 10 current depth, binding 8 clamp/linear sampler.
fn post_dof_layout(device: &wgpu::Device) -> wgpu::BindGroupLayout {
    device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
        label: Some("lssmj-dof-layout"),
        entries: &[
            wgpu::BindGroupLayoutEntry {
                binding: 17,
                visibility: wgpu::ShaderStages::FRAGMENT,
                ty: wgpu::BindingType::Buffer {
                    ty: wgpu::BufferBindingType::Uniform,
                    has_dynamic_offset: false,
                    min_binding_size: NonZeroU64::new(DOF_UNIFORM_SIZE),
                },
                count: None,
            },
            wgpu::BindGroupLayoutEntry {
                binding: 18,
                visibility: wgpu::ShaderStages::FRAGMENT,
                ty: wgpu::BindingType::Texture {
                    sample_type: wgpu::TextureSampleType::Float { filterable: true },
                    view_dimension: wgpu::TextureViewDimension::D2,
                    multisampled: false,
                },
                count: None,
            },
            wgpu::BindGroupLayoutEntry {
                binding: 10,
                visibility: wgpu::ShaderStages::FRAGMENT,
                ty: wgpu::BindingType::Texture {
                    sample_type: wgpu::TextureSampleType::Depth,
                    view_dimension: wgpu::TextureViewDimension::D2,
                    multisampled: false,
                },
                count: None,
            },
            wgpu::BindGroupLayoutEntry {
                binding: 8,
                visibility: wgpu::ShaderStages::FRAGMENT,
                ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                count: None,
            },
        ],
    })
}

fn create_globals_bind_group(
    device: &wgpu::Device,
    layout: &wgpu::BindGroupLayout,
    globals: &wgpu::Buffer,
) -> wgpu::BindGroup {
    device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("lssmj-scene-globals-bind-group"),
        layout,
        entries: &[wgpu::BindGroupEntry {
            binding: 0,
            resource: globals.as_entire_binding(),
        }],
    })
}

fn create_shadow_globals_bind_group(
    device: &wgpu::Device,
    layout: &wgpu::BindGroupLayout,
    shadow_globals: &wgpu::Buffer,
) -> wgpu::BindGroup {
    device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("lssmj-shadow-globals-bind-group"),
        layout,
        entries: &[wgpu::BindGroupEntry {
            binding: 1,
            resource: shadow_globals.as_entire_binding(),
        }],
    })
}

fn create_skin_bind_group(
    device: &wgpu::Device,
    layout: &wgpu::BindGroupLayout,
    binding: u32,
    buffer: &wgpu::Buffer,
    label: &str,
) -> wgpu::BindGroup {
    device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some(label),
        layout,
        entries: &[wgpu::BindGroupEntry {
            binding,
            resource: buffer.as_entire_binding(),
        }],
    })
}

fn create_csm_shadow_bind_group(
    device: &wgpu::Device,
    layout: &wgpu::BindGroupLayout,
    views: &[wgpu::TextureView; geometry::CSM_CASCADE_COUNT],
    env: &EnvironmentGpu,
    env_sampler: &wgpu::Sampler,
) -> wgpu::BindGroup {
    device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("lssmj-csm-shadow-bind-group"),
        layout,
        entries: &[
            wgpu::BindGroupEntry {
                binding: 0,
                resource: wgpu::BindingResource::TextureView(&views[0]),
            },
            wgpu::BindGroupEntry {
                binding: 1,
                resource: wgpu::BindingResource::TextureView(&views[1]),
            },
            wgpu::BindGroupEntry {
                binding: 2,
                resource: wgpu::BindingResource::TextureView(&views[2]),
            },
            wgpu::BindGroupEntry {
                binding: 3,
                resource: wgpu::BindingResource::TextureView(&env.irradiance_view),
            },
            wgpu::BindGroupEntry {
                binding: 4,
                resource: wgpu::BindingResource::TextureView(&env.specular_view),
            },
            wgpu::BindGroupEntry {
                binding: 5,
                resource: wgpu::BindingResource::Sampler(env_sampler),
            },
        ],
    })
}

/// Vertex attributes of [`CubeVertex`]: unit-cube position, normal, UV and
/// per-face tangent `[x, y, z, w]` (location 7, shared slot for box/model
/// tangents).
const CUBE_ATTRIBUTES: [wgpu::VertexAttribute; 4] = [
    wgpu::VertexAttribute {
        format: wgpu::VertexFormat::Float32x3,
        offset: 0,
        shader_location: 0,
    },
    wgpu::VertexAttribute {
        format: wgpu::VertexFormat::Float32x3,
        offset: 12,
        shader_location: 1,
    },
    wgpu::VertexAttribute {
        format: wgpu::VertexFormat::Float32x2,
        offset: 24,
        shader_location: 2,
    },
    wgpu::VertexAttribute {
        format: wgpu::VertexFormat::Float32x4,
        offset: 32,
        shader_location: 7,
    },
];

fn cube_vertex_layout() -> wgpu::VertexBufferLayout<'static> {
    wgpu::VertexBufferLayout {
        array_stride: std::mem::size_of::<CubeVertex>() as wgpu::BufferAddress,
        step_mode: wgpu::VertexStepMode::Vertex,
        attributes: &CUBE_ATTRIBUTES,
    }
}

/// Per-instance attributes of [`BoxInstance`]: center (location 3), half
/// extents (location 4), tint (location 5), rotation quaternion (location 6,
/// `Float32x4` at offset 40; location 6 is unused by `CubeVertex`, which uses
/// 0, 1, 2 and 7).
const BOX_INSTANCE_ATTRIBUTES: [wgpu::VertexAttribute; 4] = [
    wgpu::VertexAttribute {
        format: wgpu::VertexFormat::Float32x3,
        offset: 0,
        shader_location: 3,
    },
    wgpu::VertexAttribute {
        format: wgpu::VertexFormat::Float32x3,
        offset: 12,
        shader_location: 4,
    },
    wgpu::VertexAttribute {
        format: wgpu::VertexFormat::Float32x4,
        offset: 24,
        shader_location: 5,
    },
    wgpu::VertexAttribute {
        format: wgpu::VertexFormat::Float32x4,
        offset: 40,
        shader_location: 6,
    },
];

fn box_instance_layout() -> wgpu::VertexBufferLayout<'static> {
    wgpu::VertexBufferLayout {
        array_stride: std::mem::size_of::<BoxInstance>() as wgpu::BufferAddress,
        step_mode: wgpu::VertexStepMode::Instance,
        attributes: &BOX_INSTANCE_ATTRIBUTES,
    }
}

/// Vertex attributes of [`ModelVertexGpu`]: rest position/normal/UV, joints
/// (u16x4 -> vec4<u32>), weights (vec4<f32>), tangent `[x, y, z, w]`
/// (location 7).
const MODEL_ATTRIBUTES: [wgpu::VertexAttribute; 6] = [
    wgpu::VertexAttribute {
        format: wgpu::VertexFormat::Float32x3,
        offset: 0,
        shader_location: 0,
    },
    wgpu::VertexAttribute {
        format: wgpu::VertexFormat::Float32x3,
        offset: 12,
        shader_location: 1,
    },
    wgpu::VertexAttribute {
        format: wgpu::VertexFormat::Float32x2,
        offset: 24,
        shader_location: 2,
    },
    wgpu::VertexAttribute {
        format: wgpu::VertexFormat::Uint16x4,
        offset: 32,
        shader_location: 3,
    },
    wgpu::VertexAttribute {
        format: wgpu::VertexFormat::Float32x4,
        offset: 40,
        shader_location: 4,
    },
    wgpu::VertexAttribute {
        format: wgpu::VertexFormat::Float32x4,
        offset: 56,
        shader_location: 7,
    },
];

fn model_vertex_layout() -> wgpu::VertexBufferLayout<'static> {
    wgpu::VertexBufferLayout {
        array_stride: std::mem::size_of::<ModelVertexGpu>() as wgpu::BufferAddress,
        step_mode: wgpu::VertexStepMode::Vertex,
        attributes: &MODEL_ATTRIBUTES,
    }
}

/// Per-instance attributes of [`GpuModelInstance`]: center (location 5), tint
/// (location 6), rotation quaternion (location 8, `Float32x4` at offset 28),
/// uniform model scale (location 9, `Float32` at offset 44), four pose palette
/// base matrix indices (location 10, `Uint32x4` at offset 48) and four
/// normalized blend weights (location 11, `Float32x4` at offset 64).
/// Location 7 is used by `ModelVertex` tangents; location 8 is unused there.
const MODEL_INSTANCE_ATTRIBUTES: [wgpu::VertexAttribute; 6] = [
    wgpu::VertexAttribute {
        format: wgpu::VertexFormat::Float32x3,
        offset: 0,
        shader_location: 5,
    },
    wgpu::VertexAttribute {
        format: wgpu::VertexFormat::Float32x4,
        offset: 12,
        shader_location: 6,
    },
    wgpu::VertexAttribute {
        format: wgpu::VertexFormat::Float32x4,
        offset: 28,
        shader_location: 8,
    },
    wgpu::VertexAttribute {
        format: wgpu::VertexFormat::Float32,
        offset: 44,
        shader_location: 9,
    },
    wgpu::VertexAttribute {
        format: wgpu::VertexFormat::Uint32x4,
        offset: 48,
        shader_location: 10,
    },
    wgpu::VertexAttribute {
        format: wgpu::VertexFormat::Float32x4,
        offset: 64,
        shader_location: 11,
    },
];

fn model_instance_layout() -> wgpu::VertexBufferLayout<'static> {
    wgpu::VertexBufferLayout {
        array_stride: std::mem::size_of::<GpuModelInstance>() as wgpu::BufferAddress,
        step_mode: wgpu::VertexStepMode::Instance,
        attributes: &MODEL_INSTANCE_ATTRIBUTES,
    }
}

#[allow(clippy::too_many_arguments)]
fn create_main_pipeline(
    device: &wgpu::Device,
    label: &str,
    shader: &wgpu::ShaderModule,
    layout: &wgpu::PipelineLayout,
    vertex_entry: &str,
    vertex_buffers: &[Option<wgpu::VertexBufferLayout<'static>>],
    format: wgpu::TextureFormat,
    transparent: bool,
) -> wgpu::RenderPipeline {
    let blend = if transparent {
        Some(scene_blend_state())
    } else {
        None
    };
    device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: Some(label),
        layout: Some(layout),
        vertex: wgpu::VertexState {
            module: shader,
            entry_point: Some(vertex_entry),
            compilation_options: wgpu::PipelineCompilationOptions::default(),
            buffers: vertex_buffers,
        },
        primitive: wgpu::PrimitiveState {
            topology: wgpu::PrimitiveTopology::TriangleList,
            // The LSSMJ camera looks down +Z with x right and y up, a
            // left-handed screen basis, so outward counter-clockwise faces
            // wind clockwise on screen: clockwise is the front face here.
            front_face: wgpu::FrontFace::Cw,
            cull_mode: Some(wgpu::Face::Back),
            ..wgpu::PrimitiveState::default()
        },
        depth_stencil: Some(wgpu::DepthStencilState {
            format: DEPTH_FORMAT,
            // Transparent geometry tests against (but never writes) the
            // opaque depth buffer with LessEqual; opaque writes depth.
            depth_write_enabled: Some(!transparent),
            depth_compare: Some(if transparent {
                wgpu::CompareFunction::LessEqual
            } else {
                wgpu::CompareFunction::Less
            }),
            stencil: wgpu::StencilState::default(),
            bias: wgpu::DepthBiasState::default(),
        }),
        multisample: wgpu::MultisampleState::default(),
        fragment: Some(wgpu::FragmentState {
            module: shader,
            entry_point: Some("fs_scene"),
            compilation_options: wgpu::PipelineCompilationOptions::default(),
            targets: &[
                Some(wgpu::ColorTargetState {
                    // Location 0: full linear HDR colour.
                    format,
                    blend,
                    write_mask: wgpu::ColorWrites::ALL,
                }),
                Some(wgpu::ColorTargetState {
                    // Location 1: indirect (IBL) colour only, for AO apply.
                    format,
                    blend,
                    write_mask: wgpu::ColorWrites::ALL,
                }),
                Some(wgpu::ColorTargetState {
                    // Location 2: geometric world normal for SSAO. Transparent
                    // fragments overwrite it without blending.
                    format: NORMAL_TARGET_FORMAT,
                    blend: None,
                    write_mask: wgpu::ColorWrites::ALL,
                }),
            ],
        }),
        multiview_mask: None,
        cache: None,
    })
}

/// Straight-alpha "source over" blend for transparent 3D geometry (same
/// convention as the HUD blend): colour is `src * src.a + dst * (1 - src.a)`,
/// alpha accumulates as `src.a + dst.a * (1 - src.a)`.
fn scene_blend_state() -> wgpu::BlendState {
    wgpu::BlendState {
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
    }
}

fn create_shadow_pipeline(
    device: &wgpu::Device,
    label: &str,
    shader: &wgpu::ShaderModule,
    layout: &wgpu::PipelineLayout,
    vertex_entry: &str,
    vertex_buffers: &[Option<wgpu::VertexBufferLayout<'static>>],
) -> wgpu::RenderPipeline {
    device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: Some(label),
        layout: Some(layout),
        vertex: wgpu::VertexState {
            module: shader,
            entry_point: Some(vertex_entry),
            compilation_options: wgpu::PipelineCompilationOptions::default(),
            buffers: vertex_buffers,
        },
        primitive: wgpu::PrimitiveState {
            topology: wgpu::PrimitiveTopology::TriangleList,
            front_face: wgpu::FrontFace::Cw,
            // Shadow casters are rasterised without culling: the light view
            // uses a standard right-handed basis while the LSSMJ camera basis
            // is left-handed, so single-sided glTF model triangles may wind
            // either way in light space; closed boxes contribute their
            // light-facing (and back) faces, and the depth test keeps the
            // nearest depth to the light.
            cull_mode: None,
            ..wgpu::PrimitiveState::default()
        },
        depth_stencil: Some(wgpu::DepthStencilState {
            format: DEPTH_FORMAT,
            depth_write_enabled: Some(true),
            depth_compare: Some(wgpu::CompareFunction::Less),
            stencil: wgpu::StencilState::default(),
            // Slope-scaled plus constant bias against acne on box faces; the
            // shader adds a small constant on top.
            bias: wgpu::DepthBiasState {
                constant: 2,
                slope_scale: 2.0,
                clamp: 0.0,
            },
        }),
        multisample: wgpu::MultisampleState::default(),
        fragment: None,
        multiview_mask: None,
        cache: None,
    })
}

/// Fullscreen-triangle pipeline for one post-processing pass: `vs_post` with no
/// vertex buffers, `fragment_entry` from `post.wgsl`, no depth, no blending.
fn create_post_pipeline(
    device: &wgpu::Device,
    shader: &wgpu::ShaderModule,
    label: &str,
    fragment_entry: &str,
    bind_group_layout: &wgpu::BindGroupLayout,
    format: wgpu::TextureFormat,
) -> wgpu::RenderPipeline {
    let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
        label: Some(label),
        bind_group_layouts: &[Some(bind_group_layout)],
        immediate_size: 0,
    });
    device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: Some(label),
        layout: Some(&layout),
        vertex: wgpu::VertexState {
            module: shader,
            entry_point: Some("vs_post"),
            compilation_options: wgpu::PipelineCompilationOptions::default(),
            buffers: &[],
        },
        primitive: wgpu::PrimitiveState {
            topology: wgpu::PrimitiveTopology::TriangleList,
            cull_mode: None,
            ..wgpu::PrimitiveState::default()
        },
        depth_stencil: None,
        multisample: wgpu::MultisampleState::default(),
        fragment: Some(wgpu::FragmentState {
            module: shader,
            entry_point: Some(fragment_entry),
            compilation_options: wgpu::PipelineCompilationOptions::default(),
            targets: &[Some(wgpu::ColorTargetState {
                format,
                blend: None,
                write_mask: wgpu::ColorWrites::ALL,
            })],
        }),
        multiview_mask: None,
        cache: None,
    })
}

fn create_ui_pipeline(
    device: &wgpu::Device,
    shader: &wgpu::ShaderModule,
    format: wgpu::TextureFormat,
) -> wgpu::RenderPipeline {
    let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
        label: Some("lssmj-scene-hud-layout"),
        bind_group_layouts: &[],
        immediate_size: 0,
    });
    let vertex_layout = wgpu::VertexBufferLayout {
        array_stride: std::mem::size_of::<UiVertexGpu>() as wgpu::BufferAddress,
        step_mode: wgpu::VertexStepMode::Vertex,
        attributes: &[
            wgpu::VertexAttribute {
                format: wgpu::VertexFormat::Float32x2,
                offset: 0,
                shader_location: 0,
            },
            wgpu::VertexAttribute {
                format: wgpu::VertexFormat::Float32x4,
                offset: 8,
                shader_location: 1,
            },
        ],
    };
    device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: Some("lssmj-scene-hud-pipeline"),
        layout: Some(&layout),
        vertex: wgpu::VertexState {
            module: shader,
            entry_point: Some("vs_ui"),
            compilation_options: wgpu::PipelineCompilationOptions::default(),
            buffers: &[Some(vertex_layout)],
        },
        primitive: wgpu::PrimitiveState {
            topology: wgpu::PrimitiveTopology::TriangleList,
            ..wgpu::PrimitiveState::default()
        },
        depth_stencil: None,
        multisample: wgpu::MultisampleState::default(),
        fragment: Some(wgpu::FragmentState {
            module: shader,
            entry_point: Some("fs_ui"),
            compilation_options: wgpu::PipelineCompilationOptions::default(),
            targets: &[Some(wgpu::ColorTargetState {
                format,
                blend: Some(ui_blend_state()),
                write_mask: wgpu::ColorWrites::ALL,
            })],
        }),
        multiview_mask: None,
        cache: None,
    })
}

/// Straight-alpha "source over" blend shared by the flat and textured HUD
/// pipelines.
fn ui_blend_state() -> wgpu::BlendState {
    wgpu::BlendState {
        color: wgpu::BlendComponent {
            src_factor: wgpu::BlendFactor::SrcAlpha,
            dst_factor: wgpu::BlendFactor::OneMinusSrcAlpha,
            operation: wgpu::BlendOperation::Add,
        },
        alpha: wgpu::BlendComponent {
            src_factor: wgpu::BlendFactor::SrcAlpha,
            dst_factor: wgpu::BlendFactor::OneMinusSrcAlpha,
            operation: wgpu::BlendOperation::Add,
        },
    }
}

/// Bind group layout of the glyph HUD pass: binding 0 is the filterable R8
/// coverage atlas texture, binding 1 a filtering sampler.
fn glyph_atlas_layout(device: &wgpu::Device) -> wgpu::BindGroupLayout {
    device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
        label: Some("lssmj-scene-glyph-atlas-layout"),
        entries: &[
            wgpu::BindGroupLayoutEntry {
                binding: 0,
                visibility: wgpu::ShaderStages::FRAGMENT,
                ty: wgpu::BindingType::Texture {
                    sample_type: wgpu::TextureSampleType::Float { filterable: true },
                    view_dimension: wgpu::TextureViewDimension::D2,
                    multisampled: false,
                },
                count: None,
            },
            wgpu::BindGroupLayoutEntry {
                binding: 1,
                visibility: wgpu::ShaderStages::FRAGMENT,
                ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                count: None,
            },
        ],
    })
}

/// Clamp-to-edge linear sampler for the glyph atlas: linear magnification and
/// minification (no mip levels) and zero coverage outside the page.
fn create_glyph_sampler(device: &wgpu::Device) -> wgpu::Sampler {
    device.create_sampler(&wgpu::SamplerDescriptor {
        label: Some("lssmj-scene-glyph-sampler"),
        address_mode_u: wgpu::AddressMode::ClampToEdge,
        address_mode_v: wgpu::AddressMode::ClampToEdge,
        address_mode_w: wgpu::AddressMode::ClampToEdge,
        mag_filter: wgpu::FilterMode::Linear,
        min_filter: wgpu::FilterMode::Linear,
        mipmap_filter: wgpu::MipmapFilterMode::Nearest,
        ..wgpu::SamplerDescriptor::default()
    })
}

/// Glyph HUD pipeline: NDC positions from [`UiGlyphVertexGpu`], atlas UV and
/// color, sampling the R8 coverage atlas (`glyph.wgsl`), straight-alpha blend,
/// no depth, drawn after the flat HUD pipeline.
fn create_glyph_pipeline(
    device: &wgpu::Device,
    shader: &wgpu::ShaderModule,
    atlas_layout: &wgpu::BindGroupLayout,
    format: wgpu::TextureFormat,
) -> wgpu::RenderPipeline {
    let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
        label: Some("lssmj-scene-glyph-layout"),
        bind_group_layouts: &[Some(atlas_layout)],
        immediate_size: 0,
    });
    let vertex_layout = wgpu::VertexBufferLayout {
        array_stride: std::mem::size_of::<UiGlyphVertexGpu>() as wgpu::BufferAddress,
        step_mode: wgpu::VertexStepMode::Vertex,
        attributes: &[
            wgpu::VertexAttribute {
                format: wgpu::VertexFormat::Float32x2,
                offset: 0,
                shader_location: 0,
            },
            wgpu::VertexAttribute {
                format: wgpu::VertexFormat::Float32x2,
                offset: 8,
                shader_location: 1,
            },
            wgpu::VertexAttribute {
                format: wgpu::VertexFormat::Float32x4,
                offset: 16,
                shader_location: 2,
            },
        ],
    };
    device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: Some("lssmj-scene-glyph-pipeline"),
        layout: Some(&layout),
        vertex: wgpu::VertexState {
            module: shader,
            entry_point: Some("vs_ui_glyph"),
            compilation_options: wgpu::PipelineCompilationOptions::default(),
            buffers: &[Some(vertex_layout)],
        },
        primitive: wgpu::PrimitiveState {
            topology: wgpu::PrimitiveTopology::TriangleList,
            ..wgpu::PrimitiveState::default()
        },
        depth_stencil: None,
        multisample: wgpu::MultisampleState::default(),
        fragment: Some(wgpu::FragmentState {
            module: shader,
            entry_point: Some("fs_ui_glyph"),
            compilation_options: wgpu::PipelineCompilationOptions::default(),
            targets: &[Some(wgpu::ColorTargetState {
                format,
                blend: Some(ui_blend_state()),
                write_mask: wgpu::ColorWrites::ALL,
            })],
        }),
        multiview_mask: None,
        cache: None,
    })
}

/// Creates an offscreen colour target (HDR scene colour or bloom scratch):
/// renderable, sampleable and copyable (so tests can read pixels back).
fn create_color_target(
    device: &wgpu::Device,
    label: &str,
    format: wgpu::TextureFormat,
    width: u32,
    height: u32,
) -> wgpu::Texture {
    device.create_texture(&wgpu::TextureDescriptor {
        label: Some(label),
        size: wgpu::Extent3d {
            width: width.max(1),
            height: height.max(1),
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT
            | wgpu::TextureUsages::TEXTURE_BINDING
            | wgpu::TextureUsages::COPY_SRC
            | wgpu::TextureUsages::COPY_DST,
        view_formats: &[],
    })
}

/// Main scene depth target (`Depth32Float`): render attachment, sampled with
/// `textureLoad` by SSAO/TAA/DOF, and copy source for TAA's previous depth.
fn create_depth_target(
    device: &wgpu::Device,
    width: u32,
    height: u32,
) -> (wgpu::Texture, wgpu::TextureView) {
    let texture = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("lssmj-scene-depth"),
        size: wgpu::Extent3d {
            width: width.max(1),
            height: height.max(1),
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: DEPTH_FORMAT,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT
            | wgpu::TextureUsages::TEXTURE_BINDING
            | wgpu::TextureUsages::COPY_SRC
            | wgpu::TextureUsages::COPY_DST,
        view_formats: &[],
    });
    let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
    (texture, view)
}

/// Previous-frame depth target for TAA (`Depth32Float`, copy destination +
/// sampled with `textureLoad`).
fn create_prev_depth_target(
    device: &wgpu::Device,
    width: u32,
    height: u32,
) -> (wgpu::Texture, wgpu::TextureView) {
    let texture = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("lssmj-scene-prev-depth"),
        size: wgpu::Extent3d {
            width: width.max(1),
            height: height.max(1),
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: DEPTH_FORMAT,
        usage: wgpu::TextureUsages::TEXTURE_BINDING
            | wgpu::TextureUsages::COPY_SRC
            | wgpu::TextureUsages::COPY_DST,
        view_formats: &[],
    });
    let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
    (texture, view)
}

/// Clamp-to-edge linear sampler with linear mip filtering for the procedural
/// IBL cubemaps (roughness LOD selection).
fn create_env_sampler(device: &wgpu::Device) -> wgpu::Sampler {
    device.create_sampler(&wgpu::SamplerDescriptor {
        label: Some("lssmj-env-sampler"),
        address_mode_u: wgpu::AddressMode::ClampToEdge,
        address_mode_v: wgpu::AddressMode::ClampToEdge,
        address_mode_w: wgpu::AddressMode::ClampToEdge,
        mag_filter: wgpu::FilterMode::Linear,
        min_filter: wgpu::FilterMode::Linear,
        mipmap_filter: wgpu::MipmapFilterMode::Linear,
        ..wgpu::SamplerDescriptor::default()
    })
}

/// One fixed 2048x2048 cascade shadow map (`Depth32Float`), renderable,
/// sampleable (textureLoad in the main pass) and copyable (GPU smoke readback).
/// Created once per cascade, independent of the window size.
fn create_csm_shadow_texture(
    device: &wgpu::Device,
    cascade: usize,
) -> (wgpu::Texture, wgpu::TextureView) {
    let label = format!("lssmj-csm-shadow-map-{cascade}");
    let texture = device.create_texture(&wgpu::TextureDescriptor {
        label: Some(&label),
        size: wgpu::Extent3d {
            width: geometry::SHADOW_MAP_SIZE,
            height: geometry::SHADOW_MAP_SIZE,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: DEPTH_FORMAT,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT
            | wgpu::TextureUsages::TEXTURE_BINDING
            | wgpu::TextureUsages::COPY_SRC,
        view_formats: &[],
    });
    let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
    (texture, view)
}

fn create_sampler(device: &wgpu::Device) -> wgpu::Sampler {
    device.create_sampler(&wgpu::SamplerDescriptor {
        label: Some("lssmj-scene-sampler"),
        address_mode_u: wgpu::AddressMode::Repeat,
        address_mode_v: wgpu::AddressMode::Repeat,
        address_mode_w: wgpu::AddressMode::Repeat,
        mag_filter: wgpu::FilterMode::Linear,
        min_filter: wgpu::FilterMode::Linear,
        mipmap_filter: wgpu::MipmapFilterMode::Linear,
        ..wgpu::SamplerDescriptor::default()
    })
}

/// Clamp-to-edge linear sampler for all post-processing lookups; clamping keeps
/// blur taps at the screen border from wrapping to the opposite edge.
fn create_clamp_sampler(device: &wgpu::Device) -> wgpu::Sampler {
    device.create_sampler(&wgpu::SamplerDescriptor {
        label: Some("lssmj-post-sampler"),
        address_mode_u: wgpu::AddressMode::ClampToEdge,
        address_mode_v: wgpu::AddressMode::ClampToEdge,
        address_mode_w: wgpu::AddressMode::ClampToEdge,
        mag_filter: wgpu::FilterMode::Linear,
        min_filter: wgpu::FilterMode::Linear,
        mipmap_filter: wgpu::MipmapFilterMode::Nearest,
        ..wgpu::SamplerDescriptor::default()
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use lssmj_assets::ModelVertex;
    use lssmj_view::{AssetId, EntityId, FrameId, InstanceView, ShapeView, UiItem, ViewSnapshot};

    fn frame_at(z: f32) -> SceneFrame {
        SceneFrame {
            frame_id: 9,
            snapshot: ViewSnapshot {
                tick: 4,
                frame_id: FrameId::new(4),
                camera: CameraState {
                    frame: FrameId::new(4),
                    yaw_deg: 0.0,
                    pitch_deg: 0.0,
                    fov_y_deg: 60.0,
                    near_m: 0.1,
                    far_m: 100.0,
                },
                instances: vec![InstanceView {
                    id: EntityId::new(3),
                    asset: AssetId::new(10),
                    transform_m: [0.0, 0.0, z],
                    prev_transform_m: None,
                    rotation: None,
                    prev_rotation: None,
                    shape: Some(ShapeView::Box {
                        half_m: [0.5, 0.5, 0.5],
                    }),
                    flags: 0,
                }],
            },
            alpha: 1.0,
            clear_rgba: [0.02, 0.03, 0.05, 1.0],
            ui: vec![UiItem {
                id: 21,
                rect: [8.0, 8.0, 48.0, 16.0],
            }],
        }
    }

    fn instance_at(asset: u64, center: [f32; 3], half_m: f32) -> InstanceView {
        InstanceView {
            id: EntityId::new(asset),
            asset: AssetId::new(asset),
            transform_m: center,
            prev_transform_m: None,
            rotation: None,
            prev_rotation: None,
            shape: Some(ShapeView::Box {
                half_m: [half_m; 3],
            }),
            flags: 0,
        }
    }

    fn frame_with_instances(instances: Vec<InstanceView>) -> SceneFrame {
        let mut frame = frame_at(5.0);
        frame.snapshot.instances = instances;
        frame
    }

    fn red_spec() -> MaterialSpec {
        MaterialSpec {
            base_color: [1.0, 0.1, 0.1, 1.0],
            metallic: 0.0,
            roughness: 0.4,
            ..MaterialSpec::default()
        }
    }

    #[test]
    fn srgb_format_is_preferred() {
        let formats = [
            wgpu::TextureFormat::Bgra8Unorm,
            wgpu::TextureFormat::Rgba8UnormSrgb,
        ];
        assert_eq!(
            preferred_format(&formats),
            Some(wgpu::TextureFormat::Rgba8UnormSrgb)
        );
        assert_eq!(preferred_format(&[]), None);
    }

    #[test]
    fn clear_color_clamps_to_the_unit_range() {
        let color = clear_color([1.5, -0.5, f32::EPSILON, 2.0]);
        assert_eq!(color.r, 1.0);
        assert_eq!(color.g, 0.0);
        assert_eq!(color.a, 1.0);
        assert!(color.b > 0.0);
    }

    #[test]
    fn projection_and_vertices_agree_on_orientation() {
        // A camera-facing face must wind clockwise on screen for the
        // `FrontFace::Cw` pipeline; verify the near face explicitly.
        let frame = frame_at(10.0);
        let camera = &frame.snapshot.camera;
        let vp = geometry::view_projection(camera, 640, 480);
        let near = [
            [-0.5, -0.5, 9.5],
            [-0.5, 0.5, 9.5],
            [0.5, 0.5, 9.5],
            [0.5, -0.5, 9.5],
        ];
        let projected: Vec<[f32; 3]> = near
            .iter()
            .map(|point| geometry::project_ndc(&vp, *point).expect("near face projects"))
            .collect();
        let area = |a: [f32; 3], b: [f32; 3], c: [f32; 3]| {
            (b[0] - a[0]) * (c[1] - a[1]) - (b[1] - a[1]) * (c[0] - a[0])
        };
        // In y-up NDC a negative signed area means clockwise.
        assert!(area(projected[0], projected[1], projected[2]) < 0.0);
        assert!(area(projected[0], projected[2], projected[3]) < 0.0);

        // Sanity: depth increases with distance.
        let near_z = geometry::project_ndc(&vp, [0.0, 0.0, 9.5]).unwrap()[2];
        let far_z = geometry::project_ndc(&vp, [0.0, 0.0, 10.5]).unwrap()[2];
        assert!(near_z < far_z);
    }

    #[test]
    fn hud_hits_are_reported_for_the_frame() {
        let frame = frame_at(10.0);
        let hits = geometry::hits_for(&frame, 640, 480);
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].id, 21);
        assert_eq!(hits[0].rect, [8.0, 8.0, 48.0, 16.0]);
    }

    #[test]
    fn empty_library_plans_the_default_material() {
        let assets = AssetLibrary::new();
        let plan = plan_assets(&assets, 8192).expect("empty library plans");
        assert!(plan.textures.is_empty());
        assert!(plan.materials.is_empty());
        assert_eq!(plan.default_material.base_color, [1.0; 4]);
        assert_eq!(plan.default_material.metallic, 0.0);
        assert_eq!(plan.default_material.roughness, 0.5);
        assert_eq!(plan.default_material.emissive, [0.0; 3]);
        assert_eq!(plan.default_material.emissive_strength, 0.0);
        assert_eq!(plan.default_material.texture, None);
        assert_eq!(plan.default_material.uv_scale_for_vertices(), 1.0);
    }

    #[test]
    fn plan_assets_validates_texture_references_and_limits() {
        let mut assets = AssetLibrary::new();
        assets
            .materials
            .insert(
                7,
                MaterialSpec {
                    base_color_texture: Some(TextureId(1)),
                    uv_scale: 2.0,
                    ..MaterialSpec::default()
                },
            )
            .expect("material insert");
        let error = plan_assets(&assets, 8192).expect_err("missing texture must fail");
        assert!(error.contains("texture#1"), "{error}");

        assets
            .textures
            .insert(
                TextureId(1),
                ImageAsset::new_rgba(2, 2, vec![255; 16]).unwrap(),
            )
            .expect("texture insert");
        assets
            .materials
            .insert(
                8,
                MaterialSpec {
                    base_color_texture: Some(TextureId(1)),
                    ..MaterialSpec::default()
                },
            )
            .expect("material insert");
        let plan = plan_assets(&assets, 8192).expect("valid library plans");
        assert_eq!(
            plan.textures.len(),
            1,
            "referenced textures are deduplicated"
        );
        assert_eq!(plan.textures[0].0, TextureId(1));
        assert_eq!(plan.materials.len(), 2);
        assert_eq!(plan.materials[0].0, 7, "materials are sorted by asset id");
        assert_eq!(plan.materials[0].1.texture, Some(TextureId(1)));
        assert_eq!(plan.materials[0].1.uv_scale_for_vertices(), 2.0);

        // The device texture-dimension limit is enforced per image.
        let error = plan_assets(&assets, 1).expect_err("2x2 exceeds a 1x1 limit");
        assert!(error.contains("texture#1"), "{error}");
    }

    #[test]
    fn plan_assets_rejects_non_finite_material_values() {
        // `MaterialSpec` fields are public; the planner re-clamps defensively.
        let spec = MaterialSpec {
            metallic: 2.0,
            ..MaterialSpec::default()
        };
        let clamped = spec.clamped().expect("finite values are clampable");
        assert_eq!(clamped.metallic, 1.0);
        let nan = MaterialSpec {
            roughness: f32::NAN,
            ..MaterialSpec::default()
        };
        assert!(nan.clamped().is_err());
    }

    #[test]
    fn plan_assets_keeps_normal_textures_separate_and_checks_gpu_limits() {
        let mut assets = AssetLibrary::new();
        let base = ImageAsset::new_rgba(1, 1, vec![255, 128, 0, 255]).expect("base");
        let normal = ImageAsset::new_rgba(2, 2, [128u8, 128, 255, 255].repeat(4)).expect("normal");
        assets
            .textures
            .insert(TextureId(1), base)
            .expect("base insert");
        assets
            .textures
            .insert(TextureId(2), normal)
            .expect("normal insert");
        assets
            .materials
            .insert(
                7,
                MaterialSpec {
                    base_color_texture: Some(TextureId(1)),
                    normal_texture: Some(TextureId(2)),
                    normal_strength: 2.5,
                    alpha: 0.5,
                    ibl_scale: 0.75,
                    ..MaterialSpec::default()
                },
            )
            .expect("material");
        let plan = plan_assets(&assets, 8192).expect("plans");
        assert_eq!(plan.textures.len(), 1, "base textures stay separate");
        assert_eq!(plan.textures[0].0, TextureId(1));
        assert_eq!(
            plan.normal_textures.len(),
            1,
            "normal textures uploaded separately"
        );
        assert_eq!(plan.normal_textures[0].0, TextureId(2));
        let material = &plan.materials[0].1;
        assert_eq!(material.texture, Some(TextureId(1)));
        assert_eq!(material.normal_texture, Some(TextureId(2)));
        assert_eq!(material.normal_strength, 2.5);
        assert_eq!(material.alpha, 0.5);
        assert_eq!(material.ibl_scale, 0.75);
        assert!(material.is_transparent());
        // The device dimension limit applies to normal textures too.
        let error = plan_assets(&assets, 1).expect_err("2x2 normal exceeds 1x1");
        assert!(error.contains("texture#2"), "{error}");
    }

    #[test]
    fn default_material_is_used_when_the_asset_is_absent() {
        // An empty per-asset table means every instance resolves to the
        // `None` batch, i.e. the default material bind group.
        let frame = frame_at(10.0);
        let batches = geometry::batch_scene(&frame, &HashMap::new(), &mut |_asset| None);
        assert_eq!(batches.boxes.len(), 1);
        assert!(batches.models.is_empty());
        assert_eq!(batches.boxes[0].material, None);
        assert_eq!(batches.boxes[0].instances.len(), 1);
        assert_eq!(batches.boxes[0].instances[0].center, [0.0, 0.0, 10.0]);
        assert_eq!(batches.boxes[0].instances[0].half, [0.5; 3]);

        let mut scales = HashMap::new();
        scales.insert(11u64, 1.0);
        let batches = geometry::batch_scene(&frame, &scales, &mut |_asset| None);
        assert_eq!(
            batches.boxes[0].material, None,
            "asset 10 still has no entry"
        );
    }

    #[test]
    fn hdr_format_prefers_rgba16float_when_filterable_and_falls_back_otherwise() {
        let needed = wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING;
        let filterable = wgpu::TextureFormatFeatures {
            allowed_usages: needed | wgpu::TextureUsages::COPY_SRC,
            flags: wgpu::TextureFormatFeatureFlags::FILTERABLE,
        };
        assert_eq!(geometry::HDR_FORMAT, wgpu::TextureFormat::Rgba16Float);
        assert_eq!(
            geometry::HDR_FALLBACK_FORMAT,
            wgpu::TextureFormat::Rgba8Unorm
        );
        assert_eq!(
            choose_hdr_format(&filterable),
            Some(wgpu::TextureFormat::Rgba16Float)
        );

        // Without filterable sampling the bloom/composite linear sampler cannot
        // read the target, so the fallback is used.
        let not_filterable = wgpu::TextureFormatFeatures {
            flags: wgpu::TextureFormatFeatureFlags::empty(),
            ..filterable
        };
        assert_eq!(choose_hdr_format(&not_filterable), None);

        let not_renderable = wgpu::TextureFormatFeatures {
            allowed_usages: wgpu::TextureUsages::TEXTURE_BINDING,
            ..filterable
        };
        assert_eq!(choose_hdr_format(&not_renderable), None);

        let not_sampleable = wgpu::TextureFormatFeatures {
            allowed_usages: wgpu::TextureUsages::RENDER_ATTACHMENT,
            ..filterable
        };
        assert_eq!(choose_hdr_format(&not_sampleable), None);
    }

    #[test]
    fn post_fx_public_api_clamps_and_validates() {
        let settings = PostFxSettings {
            exposure: 99.0,
            bloom_strength: -1.0,
            vignette: f32::NAN,
            grain: 0.5,
            ssao_strength: 9.0,
            dof_strength: 5.0,
            focus_distance_m: 0.01,
            aperture: 99.0,
            taa_enabled: true,
        };
        assert!(settings.validate().is_err());
        // `set_post_fx` stores `settings.clamp()`, so this is what `post_fx()`
        // and the composite uniform see.
        let effective = settings.clamp();
        assert_eq!(
            effective,
            PostFxSettings {
                exposure: 8.0,
                bloom_strength: 0.0,
                vignette: 0.25,
                grain: 0.2,
                ssao_strength: 2.0,
                dof_strength: 1.0,
                focus_distance_m: 0.1,
                aperture: 16.0,
                taa_enabled: true,
            }
        );
        assert!(effective.validate().is_ok());

        let defaults = PostFxSettings::default();
        assert_eq!(defaults.exposure, 1.0);
        assert_eq!(defaults.bloom_strength, 0.25);
        assert_eq!(defaults.vignette, 0.25);
        assert_eq!(defaults.grain, 0.02);
        assert_eq!(defaults.ssao_strength, 0.8);
        assert_eq!(defaults.dof_strength, 0.0);
        assert_eq!(defaults.focus_distance_m, 5.0);
        assert_eq!(defaults.aperture, 1.0);
        assert!(!defaults.taa_enabled);
        assert!(defaults.validate().is_ok());
    }

    #[test]
    fn environment_public_api_clamps_and_validates() {
        let defaults = EnvironmentSettings::default();
        assert_eq!(defaults.ibl_strength, 1.0);
        assert!(defaults.validate().is_ok());
        assert_eq!(defaults.clamp(), defaults);

        let default_fields = EnvironmentSettings {
            ibl_strength: 9.0,
            sky_top: [f32::NAN, -2.0, 0.5],
            sky_horizon: [0.1, 0.2, 0.3],
            ground: [20.0, 0.5, f32::INFINITY],
        };
        assert!(default_fields.validate().is_err());
        let clamped = default_fields.clamp();
        assert_eq!(clamped.ibl_strength, 4.0);
        assert_eq!(clamped.sky_top, [0.22, 0.0, 0.5]);
        assert_eq!(clamped.sky_horizon, [0.1, 0.2, 0.3]);
        assert_eq!(clamped.ground, [16.0, 0.5, 0.10]);
        assert!(clamped.validate().is_ok());
        let error = default_fields.validate().expect_err("out of range");
        assert!(error.contains("environment.ibl_strength"), "{error}");

        let low = EnvironmentSettings {
            ibl_strength: -1.0,
            sky_top: [-1.0; 3],
            sky_horizon: [-1.0; 3],
            ground: [-1.0; 3],
        }
        .clamp();
        assert_eq!(low.ibl_strength, 0.0);
        assert_eq!(low.sky_top, [0.0; 3]);
        assert!(low.validate().is_ok());
    }

    #[test]
    fn csm_splits_public_api_matches_documented_formula() {
        let camera = CameraState {
            frame: FrameId::new(1),
            yaw_deg: 0.0,
            pitch_deg: 0.0,
            fov_y_deg: 60.0,
            near_m: 0.1,
            far_m: 100.0,
        };
        let splits = CsmSplits::for_camera(&camera);
        assert_eq!(splits.shadow_distance, 80.0);
        assert_eq!(splits.splits[2], splits.shadow_distance);
        assert!(splits.splits[0] >= 0.1);
        assert!(splits.splits[0] < splits.splits[1]);
        assert!(splits.splits[1] < splits.splits[2]);
        // Lambda 0.65: first split lies between the log and uniform splits.
        let log_split = 0.1 * (80.0f32 / 0.1).powf(1.0 / 3.0);
        let uniform_split = 0.1 + (80.0 - 0.1) / 3.0;
        assert!(splits.splits[0] > log_split && splits.splits[0] < uniform_split);
    }

    // ---------------------------------------------------------------------
    // CPU tests for model mesh planning / asset bindings
    // ---------------------------------------------------------------------

    fn push_f32(buffer: &mut Vec<u8>, values: &[f32]) {
        for value in values {
            buffer.extend_from_slice(&value.to_le_bytes());
        }
    }

    /// Skinned single-triangle glTF with one joint animated by translation +
    /// rotation (duration 1 s). Joint matrix at t is `T(t * (0.8, 0.4, 0)) * Rz(t * 60°)`.
    fn skinned_triangle_gltf() -> (String, Vec<u8>) {
        let positions = [[-1.5f32, -1.0, 0.0], [-1.5, 1.0, 0.0], [1.5, -1.0, 0.0]];
        let normals = [[0.0f32, 0.0, -1.0]; 3];
        let uvs = [[0.0f32, 0.0], [0.0, 1.0], [1.0, 0.0]];
        let joints = [[0u8, 0, 0, 0]; 3];
        let weights = [[1.0f32, 0.0, 0.0, 0.0]; 3];
        let indices = [0u16, 1, 2];
        let times = [0.0f32, 1.0];
        let translations = [[0.0f32, 0.0, 0.0], [0.8, 0.4, 0.0]];
        let half = 30.0f32.to_radians() * 0.5;
        let rotations = [[0.0f32, 0.0, 0.0, 1.0], [0.0, 0.0, half.sin(), half.cos()]];

        let mut buffer = Vec::new();
        push_f32(
            &mut buffer,
            &positions.iter().flatten().copied().collect::<Vec<_>>(),
        );
        push_f32(
            &mut buffer,
            &normals.iter().flatten().copied().collect::<Vec<_>>(),
        );
        push_f32(
            &mut buffer,
            &uvs.iter().flatten().copied().collect::<Vec<_>>(),
        );
        for joint in joints {
            buffer.extend_from_slice(&joint);
        }
        push_f32(
            &mut buffer,
            &weights.iter().flatten().copied().collect::<Vec<_>>(),
        );
        for index in indices {
            buffer.extend_from_slice(&index.to_le_bytes());
        }
        while buffer.len() % 4 != 0 {
            buffer.push(0);
        }
        push_f32(&mut buffer, &times);
        push_f32(
            &mut buffer,
            &translations.iter().flatten().copied().collect::<Vec<_>>(),
        );
        push_f32(
            &mut buffer,
            &rotations.iter().flatten().copied().collect::<Vec<_>>(),
        );
        let byte_length = buffer.len();

        let json = format!(
            r#"{{
                "asset": {{"version": "2.0"}},
                "scene": 0,
                "scenes": [{{"nodes": [0, 1]}}],
                "nodes": [{{"translation": [0.0, 0.0, 0.0]}}, {{"mesh": 0, "skin": 0}}],
                "skins": [{{"joints": [0]}}],
                "meshes": [{{"primitives": [{{
                    "attributes": {{"POSITION": 0, "NORMAL": 1, "TEXCOORD_0": 2, "JOINTS_0": 3, "WEIGHTS_0": 4}},
                    "indices": 5, "mode": 4
                }}]}}],
                "animations": [{{
                    "samplers": [
                        {{"input": 6, "output": 7, "interpolation": "LINEAR"}},
                        {{"input": 6, "output": 8, "interpolation": "LINEAR"}}
                    ],
                    "channels": [
                        {{"sampler": 0, "target": {{"node": 0, "path": "translation"}}}},
                        {{"sampler": 1, "target": {{"node": 0, "path": "rotation"}}}}
                    ]
                }}],
                "buffers": [{{"byteLength": {byte_length}}}],
                "bufferViews": [
                    {{"buffer": 0, "byteOffset": 0, "byteLength": 36}},
                    {{"buffer": 0, "byteOffset": 36, "byteLength": 36}},
                    {{"buffer": 0, "byteOffset": 72, "byteLength": 24}},
                    {{"buffer": 0, "byteOffset": 96, "byteLength": 12}},
                    {{"buffer": 0, "byteOffset": 108, "byteLength": 48}},
                    {{"buffer": 0, "byteOffset": 156, "byteLength": 6}},
                    {{"buffer": 0, "byteOffset": 164, "byteLength": 8}},
                    {{"buffer": 0, "byteOffset": 172, "byteLength": 24}},
                    {{"buffer": 0, "byteOffset": 196, "byteLength": 32}}
                ],
                "accessors": [
                    {{"bufferView": 0, "componentType": 5126, "count": 3, "type": "VEC3"}},
                    {{"bufferView": 1, "componentType": 5126, "count": 3, "type": "VEC3"}},
                    {{"bufferView": 2, "componentType": 5126, "count": 3, "type": "VEC2"}},
                    {{"bufferView": 3, "componentType": 5121, "count": 3, "type": "VEC4"}},
                    {{"bufferView": 4, "componentType": 5126, "count": 3, "type": "VEC4"}},
                    {{"bufferView": 5, "componentType": 5123, "count": 3, "type": "SCALAR"}},
                    {{"bufferView": 6, "componentType": 5126, "count": 2, "type": "SCALAR"}},
                    {{"bufferView": 7, "componentType": 5126, "count": 2, "type": "VEC3"}},
                    {{"bufferView": 8, "componentType": 5126, "count": 2, "type": "VEC4"}}
                ]
            }}"#
        );
        (json, buffer)
    }

    fn skinned_triangle_model() -> ModelAsset {
        let (json, buffer) = skinned_triangle_gltf();
        ModelAsset::from_gltf_json(json.as_bytes(), &[&buffer]).expect("skinned fixture")
    }

    /// Builds a static glTF whose vertices are `vertices` (with baked normals/UVs),
    /// used as the CPU-LBS reference mesh on the GPU.
    fn baked_static_model(vertices: &[ModelVertex], indices: &[u32]) -> ModelAsset {
        let mut buffer = Vec::new();
        let positions: Vec<f32> = vertices.iter().flat_map(|v| v.position).collect();
        push_f32(&mut buffer, &positions);
        let position_len = buffer.len();
        let normals: Vec<f32> = vertices.iter().flat_map(|v| v.normal).collect();
        push_f32(&mut buffer, &normals);
        let normal_len = buffer.len() - position_len;
        let uvs: Vec<f32> = vertices.iter().flat_map(|v| v.uv).collect();
        push_f32(&mut buffer, &uvs);
        let uv_len = buffer.len() - position_len - normal_len;
        let index_offset = buffer.len();
        for index in indices {
            let value = u16::try_from(*index).expect("small fixture index");
            buffer.extend_from_slice(&value.to_le_bytes());
        }
        let index_len = buffer.len() - index_offset;
        let byte_length = buffer.len();
        let json = format!(
            r#"{{
                "asset": {{"version": "2.0"}},
                "scene": 0,
                "scenes": [{{"nodes": [0]}}],
                "nodes": [{{"mesh": 0}}],
                "meshes": [{{"primitives": [{{
                    "attributes": {{"POSITION": 0, "NORMAL": 1, "TEXCOORD_0": 2}},
                    "indices": 3, "mode": 4
                }}]}}],
                "buffers": [{{"byteLength": {byte_length}}}],
                "bufferViews": [
                    {{"buffer": 0, "byteOffset": 0, "byteLength": {position_len}}},
                    {{"buffer": 0, "byteOffset": {position_len}, "byteLength": {normal_len}}},
                    {{"buffer": 0, "byteOffset": {}, "byteLength": {uv_len}}},
                    {{"buffer": 0, "byteOffset": {index_offset}, "byteLength": {index_len}}}
                ],
                "accessors": [
                    {{"bufferView": 0, "componentType": 5126, "count": {}, "type": "VEC3"}},
                    {{"bufferView": 1, "componentType": 5126, "count": {}, "type": "VEC3"}},
                    {{"bufferView": 2, "componentType": 5126, "count": {}, "type": "VEC2"}},
                    {{"bufferView": 3, "componentType": 5123, "count": {}, "type": "SCALAR"}}
                ]
            }}"#,
            position_len + normal_len,
            vertices.len(),
            vertices.len(),
            vertices.len(),
            indices.len(),
        );
        ModelAsset::from_gltf_json(json.as_bytes(), &[&buffer]).expect("baked static fixture")
    }

    /// Minimal static single-triangle glTF (POSITION + TEXCOORD_0 + indices,
    /// no NORMAL) used by the model-triangles smoke: a large camera-facing
    /// triangle in the local z = 0 plane.
    fn static_big_triangle_gltf() -> (String, Vec<u8>) {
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
        for position in [[-4.0f32, -4.0, 0.0], [-4.0, 4.0, 0.0], [4.0, -2.0, 0.0]] {
            push_f32(&mut buffer, &position);
        }
        for uv in [[0.0f32, 0.0], [0.0, 1.0], [1.0, 0.0]] {
            push_f32(&mut buffer, &uv);
        }
        for index in [0u16, 1, 2] {
            buffer.extend_from_slice(&index.to_le_bytes());
        }
        (json.to_owned(), buffer)
    }

    #[test]
    fn mesh_plan_lists_each_loaded_model_once_and_flags_follow_assets() {
        let (json, buffer) = skinned_triangle_gltf();
        let skinned = ModelAsset::from_gltf_json(json.as_bytes(), &[&buffer]).expect("skinned");
        assert_eq!(skinned.skin_joint_count(), 1);
        let baked = baked_static_model(&skinned.evaluate(0.0), skinned.indices());
        assert!(!baked.is_skinned());

        let mut assets = AssetLibrary::new();
        assets
            .models
            .insert(ModelId(9), skinned.clone())
            .expect("insert");
        assets.models.insert(ModelId(4), baked).expect("insert");
        // Model 4 is bound to asset 11, model 9 to asset 10; asset 12 has no
        // model binding and must keep the box path.
        assets.bind_model(10, ModelId(9)).expect("bind");
        assets.bind_model(11, ModelId(4)).expect("bind");
        assert!(assets.validate().is_ok());

        let planned = plan_meshes(&assets);
        let ids: Vec<u64> = planned.iter().map(|(id, _)| id.0).collect();
        assert_eq!(ids, vec![4, 9], "one mesh per loaded model, sorted by id");
        for (id, model) in &planned {
            let expect_skinned = *id == ModelId(9);
            assert_eq!(model.is_skinned(), expect_skinned);
            let expect_palette = model.is_skinned() && model.skin_joint_count() > 0;
            assert_eq!(expect_palette, expect_skinned);
        }

        // Batching resolves asset -> model ids and routes unbound assets to boxes.
        let frame = frame_with_instances(vec![
            instance_at(10, [0.0, 0.0, 5.0], 0.5),
            instance_at(11, [1.0, 0.0, 5.0], 0.5),
            instance_at(12, [2.0, 0.0, 5.0], 0.5),
        ]);
        let mut model_source = |asset: u64| -> Option<ModelBinding> {
            let model = assets.model_for_asset(asset)?;
            let model_id = assets.model_id_for_asset(asset)?;
            Some(ModelBinding {
                model: model_id,
                skinned: model.is_skinned(),
            })
        };
        let batches = geometry::batch_scene(&frame, &HashMap::new(), &mut model_source);
        assert_eq!(batches.models.len(), 2);
        assert_eq!(batches.models[0].model, ModelId(9));
        assert!(batches.models[0].skinned);
        assert_eq!(batches.models[1].model, ModelId(4));
        assert!(!batches.models[1].skinned);
        assert_eq!(batches.boxes.len(), 1);
        assert_eq!(batches.boxes[0].instances.len(), 1);
        assert_eq!(batches.boxes[0].instances[0].center, [2.0, 0.0, 5.0]);

        // The skinned model's GPU frame matches its CPU pose at t = 0.5.
        let frame_matrices = skinned.gpu_skin_frame(0.5).expect("skin frame");
        assert_eq!(frame_matrices.len(), 1);
        let baked_gpu = baked_static_model(&skinned.evaluate(0.5), skinned.indices());
        assert_eq!(
            baked_gpu.rest_vertices().len(),
            skinned.rest_vertices().len()
        );
    }

    // ---------------------------------------------------------------------
    // Offscreen GPU rig (ignored tests)
    // ---------------------------------------------------------------------

    fn smoke_scene() -> SceneFrame {
        let mut frame = frame_at(5.0);
        frame.snapshot.instances[0].transform_m = [0.0, 0.0, 5.0];
        frame.snapshot.instances.push(InstanceView {
            id: EntityId::new(4),
            asset: AssetId::new(2),
            transform_m: [0.0, 1.1, 5.0],
            prev_transform_m: None,
            rotation: None,
            prev_rotation: None,
            shape: Some(ShapeView::Box {
                half_m: [2.0, 0.15, 2.0],
            }),
            flags: 0,
        });
        frame
    }

    /// Red opaque material for the smoke floor.
    fn smoke_red_material() -> CpuMaterial {
        CpuMaterial {
            base_color: [1.0, 0.1, 0.1, 1.0],
            metallic: 0.0,
            roughness: 0.4,
            ..CpuMaterial::default()
        }
    }

    /// Post settings that leave the tone-mapped image as the scene pass
    /// produced it: unit exposure, no bloom, no vignette, no grain. With these
    /// the composite output equals the old in-scene ACES path (up to f16
    /// rounding of the HDR target).
    fn neutral_post_fx() -> PostFxSettings {
        PostFxSettings {
            exposure: 1.0,
            bloom_strength: 0.0,
            vignette: 0.0,
            grain: 0.0,
            ssao_strength: 0.0,
            dof_strength: 0.0,
            taa_enabled: false,
            ..PostFxSettings::default()
        }
    }

    /// Offscreen render rig: the same `SceneGpu` pipelines, CSM shadow maps,
    /// mesh/material caches and recording helpers as `submit` (CSM shadows ->
    /// HDR scene -> bloom -> composite), rendering into an `Rgba8Unorm`
    /// stand-in for the surface that the test can read back. The HUD pass is
    /// not exercised here.
    struct OffscreenRig {
        device: wgpu::Device,
        queue: wgpu::Queue,
        size: u32,
        target: wgpu::Texture,
        target_view: wgpu::TextureView,
        scene: SceneGpu,
        post: PostResources,
        post_targets: PostTargets,
        glass: glass::GlassRenderer,
    }

    impl OffscreenRig {
        fn new(size: u32) -> Option<Self> {
            let instance = wgpu::Instance::default();
            let adapter = pollster::block_on(
                instance.request_adapter(&wgpu::RequestAdapterOptions::default()),
            )
            .ok()?;
            eprintln!("smoke adapter: {}", adapter.get_info().name);
            let (device, queue) = request_device_blocking(&adapter, "lssmj-scene-smoke").ok()?;
            let format = wgpu::TextureFormat::Rgba8Unorm;
            let hdr_format = select_hdr_format(&adapter);
            eprintln!("smoke hdr format: {hdr_format:?}");
            let shader = device.create_shader_module(wgpu::include_wgsl!("shader.wgsl"));
            let post_shader = device.create_shader_module(wgpu::include_wgsl!("post.wgsl"));
            let scene = SceneGpu::new(&device, &queue, &shader, hdr_format).expect("scene gpu");
            let target = create_color_target(&device, "smoke-target", format, size, size);
            let target_view = target.create_view(&wgpu::TextureViewDescriptor::default());
            let post = PostResources::new(&device, &post_shader, hdr_format, format);
            let post_targets = post.build_targets(&device, &queue, size, size);
            let glass = glass::GlassRenderer::new(&device, format, hdr_format);
            Some(Self {
                device,
                queue,
                size,
                target,
                target_view,
                scene,
                post,
                post_targets,
                glass,
            })
        }

        fn set_materials(&mut self, plan: AssetPlan) {
            self.scene
                .set_material_plan(&self.device, &self.queue, plan)
                .expect("material set");
        }

        fn apply_assets(&mut self, assets: &AssetLibrary) {
            self.scene
                .apply_assets(&self.device, &self.queue, assets)
                .expect("apply assets");
        }

        fn set_environment(&mut self, settings: EnvironmentSettings) {
            let clamped = settings.clamp();
            self.scene
                .set_environment(&self.device, &self.queue, clamped);
        }

        /// Renders one frame through CSM shadows -> HDR (opaque + sorted
        /// transparent) -> SSAO + AO apply -> TAA -> bloom -> DOF -> composite
        /// and returns tightly packed RGBA8 pixels of the LDR target.
        fn render(
            &mut self,
            frame: &SceneFrame,
            camera_world: [f32; 3],
            shadows: bool,
            post_fx: PostFxSettings,
            animation_time: f32,
        ) -> Vec<u8> {
            let width = self.size;
            let height = self.size;
            let frame_uniforms = self.scene.write_frame_uniforms(
                &self.queue,
                &frame.snapshot.camera,
                width,
                height,
                camera_world,
                shadows,
                post_fx.taa_enabled,
            );
            write_post_uniforms(
                &self.queue,
                &self.post,
                &frame_uniforms,
                &post_fx,
                width,
                height,
            );
            let batches = self
                .scene
                .batch_scene(frame, &HashMap::new(), animation_time);
            let prepared = self
                .scene
                .prepare(&self.device, &self.queue, &batches, animation_time);

            let bytes_per_row = (width * 4).div_ceil(256) * 256;
            let readback = self.device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("smoke-readback"),
                size: u64::from(bytes_per_row) * u64::from(height),
                usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
                mapped_at_creation: false,
            });
            let mut encoder = self
                .device
                .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                    label: Some("smoke-encoder"),
                });
            record_frame_passes(
                &mut encoder,
                FramePassInputs {
                    scene: &self.scene,
                    prepared: &prepared,
                    post: &self.post,
                    targets: &self.post_targets,
                    clear_rgba: frame.clear_rgba,
                    shadows_enabled: shadows,
                    taa_enabled: post_fx.taa_enabled,
                    bloom_enabled: post_fx.clamp().bloom_strength > 0.0,
                    composite_pipeline: &self.post.composite_pipeline,
                    target_view: &self.target_view,
                },
            );
            encoder.copy_texture_to_buffer(
                self.target.as_image_copy(),
                wgpu::TexelCopyBufferInfo {
                    buffer: &readback,
                    layout: wgpu::TexelCopyBufferLayout {
                        offset: 0,
                        bytes_per_row: Some(bytes_per_row),
                        rows_per_image: Some(height),
                    },
                },
                wgpu::Extent3d {
                    width,
                    height,
                    depth_or_array_layers: 1,
                },
            );
            self.queue.submit([encoder.finish()]);

            let slice = readback.slice(..);
            let (sender, receiver) = std::sync::mpsc::channel();
            slice.map_async(wgpu::MapMode::Read, move |result| {
                let _ = sender.send(result);
            });
            self.device
                .poll(wgpu::PollType::wait_indefinitely())
                .expect("poll");
            receiver
                .recv_timeout(std::time::Duration::from_secs(20))
                .expect("map callback")
                .expect("buffer map");
            let data = slice.get_mapped_range().expect("mapped range");
            let mut pixels = Vec::with_capacity((width * height * 4) as usize);
            for row in 0..height as usize {
                let start = row * bytes_per_row as usize;
                pixels.extend_from_slice(&data[start..start + (width * 4) as usize]);
            }
            drop(data);
            readback.unmap();
            pixels
        }

        /// Renders one frame through the glass path (compositing into the
        /// offscreen backdrop, blur pyramid, blit and panels) into the LDR
        /// target and returns tightly packed RGBA8 pixels.
        fn render_glass(
            &mut self,
            frame: &SceneFrame,
            canvas: &lssmj_glass::GlassCanvas,
            post_fx: PostFxSettings,
        ) -> Vec<u8> {
            let width = self.size;
            let height = self.size;
            let frame_uniforms = self.scene.write_frame_uniforms(
                &self.queue,
                &frame.snapshot.camera,
                width,
                height,
                [0.0; 3],
                false,
                post_fx.taa_enabled,
            );
            write_post_uniforms(
                &self.queue,
                &self.post,
                &frame_uniforms,
                &post_fx,
                width,
                height,
            );
            let batches = self.scene.batch_scene(frame, &HashMap::new(), 0.0);
            let prepared = self.scene.prepare(&self.device, &self.queue, &batches, 0.0);
            let packed = canvas.packed();
            let vertices = glass::build_glass_vertices(&packed);
            let targets = self.glass.build_targets(&self.device, width, height);
            self.glass.write_globals(&self.queue, width, height);

            let bytes_per_row = (width * 4).div_ceil(256) * 256;
            let readback = self.device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("smoke-glass-readback"),
                size: u64::from(bytes_per_row) * u64::from(height),
                usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
                mapped_at_creation: false,
            });
            let mut encoder = self
                .device
                .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                    label: Some("smoke-glass-encoder"),
                });
            record_frame_passes(
                &mut encoder,
                FramePassInputs {
                    scene: &self.scene,
                    prepared: &prepared,
                    post: &self.post,
                    targets: &self.post_targets,
                    clear_rgba: frame.clear_rgba,
                    shadows_enabled: false,
                    taa_enabled: post_fx.taa_enabled,
                    bloom_enabled: post_fx.clamp().bloom_strength > 0.0,
                    composite_pipeline: &self.post.composite_backdrop_pipeline,
                    target_view: &targets.backdrop_view,
                },
            );
            glass::record_glass_passes(
                &mut encoder,
                &self.device,
                &self.glass,
                &targets,
                &vertices,
                &self.target_view,
            );
            encoder.copy_texture_to_buffer(
                self.target.as_image_copy(),
                wgpu::TexelCopyBufferInfo {
                    buffer: &readback,
                    layout: wgpu::TexelCopyBufferLayout {
                        offset: 0,
                        bytes_per_row: Some(bytes_per_row),
                        rows_per_image: Some(height),
                    },
                },
                wgpu::Extent3d {
                    width,
                    height,
                    depth_or_array_layers: 1,
                },
            );
            self.queue.submit([encoder.finish()]);

            let slice = readback.slice(..);
            let (sender, receiver) = std::sync::mpsc::channel();
            slice.map_async(wgpu::MapMode::Read, move |result| {
                let _ = sender.send(result);
            });
            self.device
                .poll(wgpu::PollType::wait_indefinitely())
                .expect("poll");
            receiver
                .recv_timeout(std::time::Duration::from_secs(20))
                .expect("map callback")
                .expect("buffer map");
            let data = slice.get_mapped_range().expect("mapped range");
            let mut pixels = Vec::with_capacity((width * height * 4) as usize);
            for row in 0..height as usize {
                let start = row * bytes_per_row as usize;
                pixels.extend_from_slice(&data[start..start + (width * 4) as usize]);
            }
            drop(data);
            readback.unmap();
            pixels
        }

        /// Runs only the CSM shadow passes for `frame` and reads back the three
        /// cascade depth maps as flat f32 arrays (1.0 = clear / nothing drawn).
        fn read_csm_depths(
            &mut self,
            frame: &SceneFrame,
            camera_world: [f32; 3],
            animation_time: f32,
        ) -> Vec<Vec<f32>> {
            let width = self.size;
            let height = self.size;
            let _ = self.scene.write_frame_uniforms(
                &self.queue,
                &frame.snapshot.camera,
                width,
                height,
                camera_world,
                true,
                false,
            );
            let batches = self
                .scene
                .batch_scene(frame, &HashMap::new(), animation_time);
            let prepared = self
                .scene
                .prepare(&self.device, &self.queue, &batches, animation_time);
            let mut encoder = self
                .device
                .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                    label: Some("smoke-csm-encoder"),
                });
            record_csm_shadow_passes(&mut encoder, &self.scene, &prepared, true);
            let dims = geometry::SHADOW_MAP_SIZE;
            let bytes_per_row = (dims * 4).div_ceil(256) * 256;
            let byte_size = u64::from(bytes_per_row) * u64::from(dims);
            let mut buffers = Vec::new();
            for cascade in 0..geometry::CSM_CASCADE_COUNT {
                let buffer = self.device.create_buffer(&wgpu::BufferDescriptor {
                    label: Some("smoke-csm-readback"),
                    size: byte_size,
                    usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
                    mapped_at_creation: false,
                });
                encoder.copy_texture_to_buffer(
                    self.scene._csm_textures[cascade].as_image_copy(),
                    wgpu::TexelCopyBufferInfo {
                        buffer: &buffer,
                        layout: wgpu::TexelCopyBufferLayout {
                            offset: 0,
                            bytes_per_row: Some(bytes_per_row),
                            rows_per_image: Some(dims),
                        },
                    },
                    wgpu::Extent3d {
                        width: dims,
                        height: dims,
                        depth_or_array_layers: 1,
                    },
                );
                buffers.push(buffer);
            }
            self.queue.submit([encoder.finish()]);
            let mut depths = Vec::with_capacity(buffers.len());
            for buffer in &buffers {
                let slice = buffer.slice(..);
                let (sender, receiver) = std::sync::mpsc::channel();
                slice.map_async(wgpu::MapMode::Read, move |result| {
                    let _ = sender.send(result);
                });
                self.device
                    .poll(wgpu::PollType::wait_indefinitely())
                    .expect("poll");
                receiver
                    .recv_timeout(std::time::Duration::from_secs(20))
                    .expect("map callback")
                    .expect("buffer map");
                let data = slice.get_mapped_range().expect("mapped range");
                let values: Vec<f32> = data
                    .as_chunks::<4>()
                    .0
                    .iter()
                    .map(|chunk| f32::from_le_bytes(*chunk))
                    .collect();
                drop(data);
                buffer.unmap();
                depths.push(values);
            }
            depths
        }
    }

    /// Reads one RGBA8 pixel (top-left origin) from a packed readback.
    fn pixel_at(pixels: &[u8], width: u32, x: u32, y: u32) -> [u8; 4] {
        let offset = ((y * width + x) * 4) as usize;
        [
            pixels[offset],
            pixels[offset + 1],
            pixels[offset + 2],
            pixels[offset + 3],
        ]
    }

    fn channel_sum(pixel: [u8; 4]) -> u32 {
        u32::from(pixel[0]) + u32::from(pixel[1]) + u32::from(pixel[2])
    }

    /// RGBA8 readback viewed as pixels (the buffers are always width*height*4).
    fn rgba_pixels(pixels: &[u8]) -> &[[u8; 4]] {
        pixels.as_chunks::<4>().0
    }

    /// Maximum per-channel difference and number of differing pixels between
    /// two RGBA8 readbacks.
    fn pixel_diff(a: &[u8], b: &[u8]) -> (i32, usize) {
        let mut max_diff = 0i32;
        let mut differing = 0usize;
        for (pa, pb) in rgba_pixels(a).iter().zip(rgba_pixels(b)) {
            let diff = (0..4)
                .map(|channel| (i32::from(pa[channel]) - i32::from(pb[channel])).abs())
                .max()
                .unwrap_or(0);
            max_diff = max_diff.max(diff);
            if diff > 0 {
                differing += 1;
            }
        }
        (max_diff, differing)
    }

    fn is_red(pixel: [u8; 4], margin: i32) -> bool {
        i32::from(pixel[0]) > i32::from(pixel[1]) + margin
            && i32::from(pixel[0]) > i32::from(pixel[2]) + margin
    }

    #[test]
    #[ignore = "needs a GPU adapter; renders offscreen to check the Liquid Glass backdrop, blur pyramid and panel passes"]
    fn gpu_offscreen_smoke_glass() {
        let Some(mut rig) = OffscreenRig::new(64) else {
            eprintln!("no GPU adapter available; skipping smoke test");
            return;
        };
        let mut frame = smoke_scene();
        frame.snapshot.instances.clear();
        frame.clear_rgba = [0.75, 0.55, 0.25, 1.0];
        let post = neutral_post_fx();
        let baseline = rig.render(&frame, [0.0; 3], false, post, 0.0);
        let baseline_center = pixel_at(&baseline, 64, 32, 32);
        let baseline_below = pixel_at(&baseline, 64, 32, 52);
        assert_eq!(baseline_center[3], 255);

        let mut canvas = lssmj_glass::GlassCanvas::new(64, 64);
        canvas.push(lssmj_glass::GlassSurface {
            id: 1,
            rect_px: [16.0, 16.0, 32.0, 32.0],
            style: lssmj_glass::GlassStyle::default(),
            z: 0,
        });
        let glass = rig.render_glass(&frame, &canvas, post);
        let center = pixel_at(&glass, 64, 32, 32);
        let below = pixel_at(&glass, 64, 32, 52);
        eprintln!(
            "glass smoke: baseline={baseline_center:?} center={center:?} below={below:?} baseline_below={baseline_below:?}"
        );
        assert_eq!(center[3], 255);
        assert_ne!(
            center, baseline_center,
            "panel must change the centre pixels"
        );
        assert!(
            channel_sum(center) < channel_sum(baseline_center),
            "Obsidian tint body should darken the bright backdrop"
        );
        assert!(
            channel_sum(below) < channel_sum(baseline_below),
            "panel shadow should darken the backdrop just below the panel"
        );

        // Opaque accessibility fallback: solid dark body, no backdrop read.
        canvas.set_accessibility(lssmj_glass::GlassAccessibility {
            reduce_transparency: true,
            ..lssmj_glass::GlassAccessibility::default()
        });
        let opaque = rig.render_glass(&frame, &canvas, post);
        let opaque_center = pixel_at(&opaque, 64, 32, 32);
        eprintln!("glass smoke opaque: center={opaque_center:?}");
        assert_eq!(opaque_center[3], 255);
        assert!(
            channel_sum(opaque_center) < 140,
            "opaque fallback should be a dark solid body: {opaque_center:?}"
        );
        assert_ne!(
            channel_sum(opaque_center),
            channel_sum(center),
            "opaque fallback must differ from translucent glass"
        );

        // Preset + quality variations still produce valid frames.
        canvas.set_quality(lssmj_glass::GlassQuality::Low);
        for preset in lssmj_glass::GlassPresetId::ALL {
            let mut preset_canvas = lssmj_glass::GlassCanvas::new(64, 64);
            preset_canvas.push(lssmj_glass::GlassSurface {
                id: 2,
                rect_px: [8.0, 8.0, 48.0, 48.0],
                style: lssmj_glass::GlassStyle::preset(preset),
                z: 0,
            });
            let pixels = rig.render_glass(&frame, &preset_canvas, post);
            assert_eq!(pixels.len(), 64 * 64 * 4);
            let p = pixel_at(&pixels, 64, 32, 32);
            assert_eq!(p[3], 255, "preset {preset:?} centre alpha");
        }
    }

    #[test]
    #[ignore = "needs a GPU adapter; renders offscreen to check the instanced PBR material and CSM shadow paths"]
    fn gpu_offscreen_smoke_material_and_shadow() {
        let Some(mut rig) = OffscreenRig::new(64) else {
            eprintln!("no GPU adapter available; skipping smoke test");
            return;
        };
        let size = rig.size;
        let neutral = neutral_post_fx();

        // Red material on the floor box, default material on the roof.
        rig.set_materials(AssetPlan {
            textures: Vec::new(),
            normal_textures: Vec::new(),
            materials: vec![(10, smoke_red_material())],
            default_material: CpuMaterial::default(),
        });
        let frame = smoke_scene();
        let lit_pixels = rig.render(&frame, [0.0; 3], false, neutral, 0.0);
        let shadowed_pixels = rig.render(&frame, [0.0; 3], true, neutral, 0.0);
        let lit = pixel_at(&lit_pixels, size, size / 2, size / 2);
        let shadowed = pixel_at(&shadowed_pixels, size, size / 2, size / 2);
        eprintln!("smoke pixels: lit={lit:?} shadowed={shadowed:?}");

        // The instanced unit-cube + material path drives the front face red.
        assert!(lit[0] > lit[1] + 20, "material not red: {lit:?}");
        assert!(lit[0] > lit[2] + 20, "material not red: {lit:?}");
        assert!(
            shadowed[0] > shadowed[1],
            "shadowed face not red: {shadowed:?}"
        );
        assert_eq!(shadowed[3], 255, "3D alpha must stay 1: {shadowed:?}");
        // The roof must darken the floor's front face when CSM shadows run.
        assert!(
            lit[0] > shadowed[0] + 30,
            "CSM shadow pass did not darken the floor: lit={lit:?} shadowed={shadowed:?}"
        );

        // Texture path: a blue 2x2 base-colour texture must reach the shader.
        rig.set_materials(AssetPlan {
            textures: vec![(
                TextureId(1),
                ImageAsset::new_rgba(2, 2, [0u8, 0, 255, 255].repeat(4)).expect("image"),
            )],
            normal_textures: Vec::new(),
            materials: vec![(
                10,
                CpuMaterial {
                    base_color: [1.0; 4],
                    texture: Some(TextureId(1)),
                    ..CpuMaterial::default()
                },
            )],
            default_material: CpuMaterial::default(),
        });
        let textured_pixels = rig.render(&frame, [0.0; 3], false, neutral, 0.0);
        let textured = pixel_at(&textured_pixels, size, size / 2, size / 2);
        eprintln!("smoke textured pixel: {textured:?}");
        assert!(
            textured[2] > textured[0] + 20,
            "base-colour texture not sampled: {textured:?}"
        );
    }

    #[test]
    #[ignore = "needs a GPU adapter; renders offscreen to check the HDR post chain (exposure, bloom, vignette, grain)"]
    fn gpu_offscreen_smoke_post_fx() {
        let Some(mut rig) = OffscreenRig::new(64) else {
            eprintln!("no GPU adapter available; skipping smoke test");
            return;
        };
        let size = rig.size;
        let center = size / 2;
        let frame = smoke_scene();
        rig.set_materials(AssetPlan {
            textures: Vec::new(),
            normal_textures: Vec::new(),
            materials: vec![(10, smoke_red_material())],
            default_material: CpuMaterial::default(),
        });

        // Neutral baseline: bloom_strength == 0 skips the bloom passes but the
        // composite still runs, so the material and shadows are intact.
        let base = rig.render(&frame, [0.0; 3], false, neutral_post_fx(), 0.0);
        let base_center = pixel_at(&base, size, center, center);
        let base_corner = pixel_at(&base, size, 1, 1);
        assert!(
            base_center[0] > base_center[1] + 20,
            "composite without bloom lost the material: {base_center:?}"
        );
        assert_eq!(
            base_center[3], 255,
            "composite alpha must stay opaque: {base_center:?}"
        );

        // Exposure multiplies the linear HDR colour before the tone curve.
        let bright = rig.render(
            &frame,
            [0.0; 3],
            false,
            PostFxSettings {
                exposure: 2.0,
                ..neutral_post_fx()
            },
            0.0,
        );
        let bright_center = pixel_at(&bright, size, center, center);
        eprintln!("post smoke: base={base_center:?} exposure2={bright_center:?}");
        assert!(
            channel_sum(bright_center) > channel_sum(base_center),
            "exposure did not brighten: base={base_center:?} bright={bright_center:?}"
        );

        // Vignette darkens the border and leaves the centre untouched.
        let vignetted = rig.render(
            &frame,
            [0.0; 3],
            false,
            PostFxSettings {
                vignette: 1.0,
                ..neutral_post_fx()
            },
            0.0,
        );
        let vig_center = pixel_at(&vignetted, size, center, center);
        let vig_corner = pixel_at(&vignetted, size, 1, 1);
        eprintln!("post smoke: corner base={base_corner:?} vignette={vig_corner:?}");
        assert_eq!(
            vig_center, base_center,
            "vignette must not change the centre pixel"
        );
        assert!(
            channel_sum(vig_corner) < channel_sum(base_corner),
            "vignette did not darken the corner: base={base_corner:?} vig={vig_corner:?}"
        );

        // Grain is deterministic across identical renders and does change pixels.
        let grain_fx = PostFxSettings {
            grain: 0.2,
            ..neutral_post_fx()
        };
        let grain_a = rig.render(&frame, [0.0; 3], false, grain_fx, 0.0);
        let grain_b = rig.render(&frame, [0.0; 3], false, grain_fx, 0.0);
        assert_eq!(grain_a, grain_b, "grain must be deterministic");
        assert_ne!(grain_a, base, "grain did not change any pixel");

        // Bloom: a bright emissive box must glow onto a neighbouring background
        // pixel when bloom runs; with bloom_strength == 0 that pixel stays at
        // the clear colour.
        rig.set_materials(AssetPlan {
            textures: Vec::new(),
            materials: vec![(
                10,
                CpuMaterial {
                    base_color: [0.0, 0.0, 0.0, 1.0],
                    roughness: 0.9,
                    emissive: [1.0, 0.9, 0.7],
                    emissive_strength: 4.0,
                    ..CpuMaterial::default()
                },
            )],
            normal_textures: Vec::new(),
            default_material: CpuMaterial::default(),
        });
        let no_bloom = rig.render(&frame, [0.0; 3], false, neutral_post_fx(), 0.0);
        let with_bloom = rig.render(
            &frame,
            [0.0; 3],
            false,
            PostFxSettings {
                bloom_strength: 1.0,
                ..neutral_post_fx()
            },
            0.0,
        );
        let glow_off = pixel_at(&no_bloom, size, 44, center);
        let glow_on = pixel_at(&with_bloom, size, 44, center);
        eprintln!("post smoke: glow off={glow_off:?} on={glow_on:?}");
        assert!(
            channel_sum(glow_on) > channel_sum(glow_off) + 15,
            "bloom did not spread light onto the neighbour pixel: off={glow_off:?} on={glow_on:?}"
        );
    }

    #[test]
    #[ignore = "needs a GPU adapter; renders a synthetic static model offscreen through the HDR chain"]
    fn gpu_offscreen_smoke_model_triangles() {
        let Some(mut rig) = OffscreenRig::new(64) else {
            eprintln!("no GPU adapter available; skipping smoke test");
            return;
        };
        let size = rig.size;
        let (json, buffer) = static_big_triangle_gltf();
        let model = ModelAsset::from_gltf_json(json.as_bytes(), &[&buffer]).expect("model");
        let mut assets = AssetLibrary::new();
        assets
            .materials
            .insert(10, red_spec())
            .expect("material insert");
        assets
            .models
            .insert(ModelId(1), model)
            .expect("model insert");
        assets.bind_model(10, ModelId(1)).expect("bind model");
        rig.apply_assets(&assets);

        // `frame_at(5.0)` is one asset-10 instance at z = 5.0; the bound model
        // replaces the unit-cube box for that asset. The oversized triangle
        // dwarfs the 0.5 m box shape, so a pixel far from the box centre proves
        // the model path rendered.
        let frame = frame_at(5.0);
        let pixels = rig.render(&frame, [0.0; 3], false, neutral_post_fx(), 0.0);
        let center = pixel_at(&pixels, size, size / 2, size / 2);
        let outside_box = pixel_at(&pixels, size, 10, size / 2);
        eprintln!("model smoke: centre={center:?} outside_box={outside_box:?}");
        for (name, pixel) in [("centre", center), ("outside box", outside_box)] {
            assert!(
                is_red(pixel, 20),
                "{name} pixel not red from the model triangle: {pixel:?}"
            );
        }
    }

    #[test]
    #[ignore = "needs a GPU adapter; checks GPU skinning vertex results against CPU LBS references"]
    fn gpu_offscreen_smoke_skinned_model_matches_cpu_lbs() {
        let Some(mut rig) = OffscreenRig::new(64) else {
            eprintln!("no GPU adapter available; skipping smoke test");
            return;
        };
        let skinned = skinned_triangle_model();
        let rest_reference = baked_static_model(&skinned.evaluate(0.0), skinned.indices());
        let posed_reference = baked_static_model(&skinned.evaluate(0.5), skinned.indices());

        let mut assets = AssetLibrary::new();
        assets
            .models
            .insert(ModelId(1), skinned)
            .expect("skinned model insert");
        assets
            .models
            .insert(ModelId(2), posed_reference)
            .expect("posed reference insert");
        assets
            .models
            .insert(ModelId(3), rest_reference)
            .expect("rest reference insert");
        assets.bind_model(10, ModelId(1)).expect("bind skinned");
        assets.bind_model(20, ModelId(2)).expect("bind posed");
        assets.bind_model(30, ModelId(3)).expect("bind rest");
        rig.apply_assets(&assets);

        let frame =
            |asset: u64| frame_with_instances(vec![instance_at(asset, [0.0, 0.0, 5.0], 0.5)]);
        let neutral = neutral_post_fx();
        let skinned_pose = rig.render(&frame(10), [0.0; 3], false, neutral, 0.5);

        // GPU-skinned model at t = 0.5 must match the static mesh baked from
        // CPU `evaluate(0.5)` (position and normal LBS agree).
        let reference = rig.render(&frame(20), [0.0; 3], false, neutral, 0.0);
        let (max_diff, differing) = pixel_diff(&skinned_pose, &reference);
        let bright_pixels = rgba_pixels(&skinned_pose)
            .iter()
            .filter(|p| channel_sum(**p) > 30)
            .count();
        eprintln!(
            "skin smoke vs CPU LBS t=0.5: max_diff={max_diff} differing={differing} bright={bright_pixels}"
        );
        assert!(
            max_diff <= 3,
            "GPU skinning diverged from CPU LBS reference at t=0.5: max channel diff {max_diff} ({differing} pixels)"
        );
        assert!(bright_pixels > 50, "skinned model did not render visibly");

        // Same skinned asset at t = 0 (rest pose) differs from its t = 0.5 pose.
        let skinned_rest = rig.render(&frame(10), [0.0; 3], false, neutral, 0.0);
        let changed = rgba_pixels(&skinned_pose)
            .iter()
            .zip(rgba_pixels(&skinned_rest))
            .filter(|(a, b)| a != b)
            .count();
        eprintln!("skin smoke pose vs rest differing pixels: {changed}");
        assert!(
            changed > 20,
            "animation time did not change the GPU-skinned model ({changed} pixels)"
        );
        // And t = 0 skinned matches the rest reference too.
        let rest_reference_pixels = rig.render(&frame(30), [0.0; 3], false, neutral, 0.0);
        let (max_rest_diff, _) = pixel_diff(&skinned_rest, &rest_reference_pixels);
        assert!(max_rest_diff <= 3, "rest pose mismatch: {max_rest_diff}");

        // Two instances of the same skinned model merge into one draw call
        // sharing the single uploaded palette and still match the baked CPU
        // reference for both instances.
        let pair = |asset: u64| {
            frame_with_instances(vec![
                instance_at(asset, [-1.2, 0.0, 5.0], 0.5),
                instance_at(asset, [1.2, 0.0, 5.0], 0.5),
            ])
        };
        let two_skinned = rig.render(&pair(10), [0.0; 3], false, neutral, 0.5);
        let two_reference = rig.render(&pair(20), [0.0; 3], false, neutral, 0.0);
        assert_eq!(
            rig.scene
                .batch_scene(&pair(10), &HashMap::new(), 0.0)
                .models[0]
                .instances
                .len(),
            2,
            "both skinned instances share one model batch"
        );
        let (max_pair_diff, _) = pixel_diff(&two_skinned, &two_reference);
        assert!(
            max_pair_diff <= 3,
            "multi-instance GPU skinning diverged from CPU reference: {max_pair_diff}"
        );

        // Exercise the skinned shadow pipeline (skinned vertex shader +
        // shadow-pass skin palette): the posed triangles must rasterise into
        // cascade 0 and the full CSM render must succeed without validation
        // errors.
        let skinned_depths = rig.read_csm_depths(&pair(10), [0.0; 3], 0.5);
        assert!(
            skinned_depths[0].iter().any(|depth| *depth < 0.999),
            "skinned model did not write into the cascade-0 shadow map"
        );
        let skinned_shadowed = rig.render(&pair(10), [0.0; 3], true, neutral, 0.5);
        assert_eq!(skinned_shadowed.len(), two_skinned.len());
    }

    #[test]
    #[ignore = "needs a GPU adapter; renders multiple instances of the same box material and the same model"]
    fn gpu_offscreen_smoke_instanced_batches() {
        let Some(mut rig) = OffscreenRig::new(64) else {
            eprintln!("no GPU adapter available; skipping smoke test");
            return;
        };
        let size = rig.size;
        // Static unit triangle model: right angle at local (-1.5, -1), covering
        // local (-0.5, -0.3) so each instance's sample pixel is unambiguous.
        let skinned = skinned_triangle_model();
        let static_model = baked_static_model(&skinned.evaluate(0.0), skinned.indices());
        let mut assets = AssetLibrary::new();
        assets
            .materials
            .insert(10, red_spec())
            .expect("material 10");
        assets
            .materials
            .insert(30, red_spec())
            .expect("material 30");
        assets
            .models
            .insert(ModelId(1), static_model)
            .expect("model insert");
        assets.bind_model(30, ModelId(1)).expect("bind model");
        assert!(assets.validate().is_ok());
        rig.apply_assets(&assets);

        // Three boxes at z = 5, y = -1.2 (screen y ~ 45) sharing asset 10, plus
        // two instances of the same static model at x = ±1.5. Sampling local
        // (-0.5, -0.3) gives world (-2.0, -0.3) → screen (10, 32) for the left
        // instance and (1.0, -0.3) → screen (43, 32) for the right one.
        let frame = frame_with_instances(vec![
            instance_at(10, [-1.5, -1.2, 5.0], 0.25),
            instance_at(10, [0.0, -1.2, 5.0], 0.25),
            instance_at(10, [1.5, -1.2, 5.0], 0.25),
            instance_at(30, [-1.5, 0.0, 5.0], 0.5),
            instance_at(30, [1.5, 0.0, 5.0], 0.5),
        ]);
        let batches = rig.scene.batch_scene(&frame, &HashMap::new(), 0.0);
        assert_eq!(
            batches.boxes.len(),
            1,
            "three boxes share one material batch"
        );
        assert_eq!(batches.boxes[0].instances.len(), 3);
        assert_eq!(
            batches.models.len(),
            1,
            "two instances share one model batch"
        );
        assert_eq!(batches.models[0].instances.len(), 2);

        let pixels = rig.render(&frame, [0.0; 3], false, neutral_post_fx(), 0.0);
        let samples = [
            ("box left", (15u32, 45u32)),
            ("box middle", (32, 45)),
            ("box right", (49, 45)),
            ("model left", (10, 32)),
            ("model right", (43, 32)),
        ];
        for (name, (x, y)) in samples {
            let pixel = pixel_at(&pixels, size, x, y);
            eprintln!("instanced smoke {name} ({x},{y}): {pixel:?}");
            assert!(
                is_red(pixel, 20),
                "{name} instance not visible/red at ({x},{y}): {pixel:?}"
            );
            assert_eq!(pixel[3], 255, "{name} alpha");
        }
        let background = pixel_at(&pixels, size, 2, 2);
        assert!(
            !is_red(background, 10),
            "background should not be red: {background:?}"
        );

        // Also run the CSM shadow pass over the same instanced batches so the
        // static-model shadow pipeline is exercised (all instances still
        // render red).
        let shadowed = rig.render(&frame, [0.0; 3], true, neutral_post_fx(), 0.0);
        for (name, (x, y)) in samples {
            let pixel = pixel_at(&shadowed, size, x, y);
            assert!(
                is_red(pixel, 10),
                "{name} instance missing with CSM shadows enabled at ({x},{y}): {pixel:?}"
            );
        }
    }

    #[test]
    #[ignore = "needs a GPU adapter; renders 3 CSM cascades and reads back their depth maps"]
    fn gpu_offscreen_smoke_csm_shadows() {
        let Some(mut rig) = OffscreenRig::new(64) else {
            eprintln!("no GPU adapter available; skipping smoke test");
            return;
        };
        let size = rig.size;
        // Casters in all three cascade slices (≈0.1..10, 10..24, 24..80):
        // a box at ~4 m off to the left, a floor + roof pair at 15 m in the
        // middle (roof shadows the floor's camera-facing face in cascade 1),
        // and a large box at 40 m off to the right.
        let mut mid_roof = instance_at(10, [0.0, 1.1, 15.0], 0.15);
        mid_roof.shape = Some(ShapeView::Box {
            half_m: [2.0, 0.15, 2.0],
        });
        let frame = frame_with_instances(vec![
            instance_at(1, [-9.0, 0.0, 4.0], 1.0),
            instance_at(10, [0.0, 0.0, 15.0], 0.5),
            mid_roof,
            instance_at(3, [12.0, 0.0, 40.0], 8.0),
        ]);
        let depths = rig.read_csm_depths(&frame, [0.0; 3], 0.0);
        assert_eq!(depths.len(), geometry::CSM_CASCADE_COUNT);
        let expected_len = (geometry::SHADOW_MAP_SIZE * geometry::SHADOW_MAP_SIZE) as usize;
        for (cascade, depth) in depths.iter().enumerate() {
            assert_eq!(depth.len(), expected_len, "cascade {cascade} readback size");
            let covered = depth.iter().filter(|value| **value < 0.999).count();
            assert!(
                covered > 0,
                "cascade {cascade} depth map is empty (no geometry rasterised)"
            );
            assert!(
                depth.iter().all(|value| (0.0..=1.0).contains(value)),
                "cascade {cascade} has out-of-range depth values"
            );
            eprintln!("csm smoke cascade {cascade}: covered texels = {covered}");
        }

        // The main pass also renders with CSM shadows on and off without
        // validation errors; the scene must not go blank in either mode.
        let neutral = neutral_post_fx();
        let shadowed = rig.render(&frame, [0.0; 3], true, neutral, 0.0);
        let lit = rig.render(&frame, [0.0; 3], false, neutral, 0.0);
        assert_eq!(shadowed.len(), (size * size * 4) as usize);
        assert_eq!(lit.len(), shadowed.len());
        let visible = |pixels: &[u8]| {
            rgba_pixels(pixels)
                .iter()
                .filter(|p| channel_sum(**p) > 30)
                .count()
        };
        eprintln!(
            "csm smoke: visible shadowed={} lit={}",
            visible(&shadowed),
            visible(&lit)
        );
        assert!(visible(&shadowed) > 20, "shadowed frame is blank");
        assert!(visible(&lit) > 20, "unshadowed frame is blank");
        // The mid-distance roof shadows the floor in cascade 1: the centre
        // pixel must be visibly darker with CSM shadows enabled (this is a
        // cascade-1 lookup, beyond the old single near shadow map).
        let center = size / 2;
        let shadowed_center = pixel_at(&shadowed, size, center, center);
        let lit_center = pixel_at(&lit, size, center, center);
        eprintln!("csm smoke: centre shadowed={shadowed_center:?} lit={lit_center:?}");
        let (_, differing) = pixel_diff(&shadowed, &lit);
        eprintln!("csm smoke: shadowed vs lit differing pixels = {differing}");
        assert!(differing > 0, "toggling CSM shadows changed no pixel");
        assert!(
            channel_sum(lit_center) > channel_sum(shadowed_center) + 30,
            "cascade-1 shadow did not darken the floor: shadowed={shadowed_center:?} lit={lit_center:?}"
        );
    }

    /// Offscreen rig for the textured glyph layer: clears an `Rgba8Unorm`
    /// target, syncs an R8 atlas through [`sync_gpu_glyph_atlas`], draws glyph
    /// vertices with [`create_glyph_pipeline`] and reads the pixels back.
    struct GlyphRig {
        device: wgpu::Device,
        queue: wgpu::Queue,
        size: u32,
        layout: wgpu::BindGroupLayout,
        sampler: wgpu::Sampler,
        pipeline: wgpu::RenderPipeline,
        cache: Option<GpuGlyphAtlas>,
    }

    impl GlyphRig {
        fn new(size: u32) -> Option<Self> {
            let instance = wgpu::Instance::default();
            let adapter = pollster::block_on(
                instance.request_adapter(&wgpu::RequestAdapterOptions::default()),
            )
            .ok()?;
            eprintln!("glyph smoke adapter: {}", adapter.get_info().name);
            let (device, queue) =
                request_device_blocking(&adapter, "lssmj-scene-glyph-smoke").ok()?;
            let format = wgpu::TextureFormat::Rgba8Unorm;
            let shader = device.create_shader_module(wgpu::include_wgsl!("glyph.wgsl"));
            let layout = glyph_atlas_layout(&device);
            let sampler = create_glyph_sampler(&device);
            let pipeline = create_glyph_pipeline(&device, &shader, &layout, format);
            Some(Self {
                device,
                queue,
                size,
                layout,
                sampler,
                pipeline,
                cache: None,
            })
        }

        /// Syncs `page` into the cache and renders `glyphs` over `clear`.
        /// Returns the atlas key reported by the sync (`None` when the page is
        /// rejected, in which case the glyph layer is skipped like `submit`).
        fn render(
            &mut self,
            page: &UiAtlasPage,
            glyphs: &[GlyphVertex],
            clear: [f32; 4],
        ) -> (Option<GlyphAtlasKey>, Vec<u8>) {
            let key = sync_gpu_glyph_atlas(
                &self.device,
                &self.queue,
                &self.layout,
                &self.sampler,
                &mut self.cache,
                Some(page),
            );
            let width = self.size;
            let height = self.size;
            let format = wgpu::TextureFormat::Rgba8Unorm;
            let target =
                create_color_target(&self.device, "smoke-glyph-target", format, width, height);
            let view = target.create_view(&wgpu::TextureViewDescriptor::default());
            let converted = geometry::build_glyph_vertices(glyphs, width, height);
            let bytes_per_row = (width * 4).div_ceil(256) * 256;
            let readback = self.device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("smoke-glyph-readback"),
                size: u64::from(bytes_per_row) * u64::from(height),
                usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
                mapped_at_creation: false,
            });
            let mut encoder = self
                .device
                .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                    label: Some("smoke-glyph-encoder"),
                });
            {
                let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                    label: Some("smoke-glyph-pass"),
                    color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                        view: &view,
                        depth_slice: None,
                        resolve_target: None,
                        ops: wgpu::Operations {
                            load: wgpu::LoadOp::Clear(wgpu::Color {
                                r: f64::from(clear[0]),
                                g: f64::from(clear[1]),
                                b: f64::from(clear[2]),
                                a: f64::from(clear[3]),
                            }),
                            store: wgpu::StoreOp::Store,
                        },
                    })],
                    depth_stencil_attachment: None,
                    timestamp_writes: None,
                    occlusion_query_set: None,
                    multiview_mask: None,
                });
                if key.is_some()
                    && let Some(gpu) = self.cache.as_ref()
                {
                    let buffer =
                        self.device
                            .create_buffer_init(&wgpu::util::BufferInitDescriptor {
                                label: Some("smoke-glyph-vertices"),
                                contents: bytemuck::cast_slice(&converted),
                                usage: wgpu::BufferUsages::VERTEX,
                            });
                    pass.set_pipeline(&self.pipeline);
                    pass.set_bind_group(0, &gpu.bind_group, &[]);
                    pass.set_vertex_buffer(0, buffer.slice(..));
                    pass.draw(0..converted.len() as u32, 0..1);
                }
            }
            encoder.copy_texture_to_buffer(
                target.as_image_copy(),
                wgpu::TexelCopyBufferInfo {
                    buffer: &readback,
                    layout: wgpu::TexelCopyBufferLayout {
                        offset: 0,
                        bytes_per_row: Some(bytes_per_row),
                        rows_per_image: Some(height),
                    },
                },
                wgpu::Extent3d {
                    width,
                    height,
                    depth_or_array_layers: 1,
                },
            );
            self.queue.submit([encoder.finish()]);
            let slice = readback.slice(..);
            let (sender, receiver) = std::sync::mpsc::channel();
            slice.map_async(wgpu::MapMode::Read, move |result| {
                let _ = sender.send(result);
            });
            self.device
                .poll(wgpu::PollType::wait_indefinitely())
                .expect("poll");
            receiver
                .recv_timeout(std::time::Duration::from_secs(20))
                .expect("map callback")
                .expect("buffer map");
            let data = slice.get_mapped_range().expect("mapped range");
            let mut pixels = Vec::with_capacity((width * height * 4) as usize);
            for row in 0..height as usize {
                let start = row * bytes_per_row as usize;
                pixels.extend_from_slice(&data[start..start + (width * 4) as usize]);
            }
            drop(data);
            readback.unmap();
            (key, pixels)
        }
    }

    #[test]
    #[ignore = "needs a GPU adapter; renders the textured R8 glyph atlas layer offscreen"]
    fn gpu_offscreen_smoke_glyph_atlas_layer() {
        let Some(mut rig) = GlyphRig::new(48) else {
            eprintln!("no GPU adapter available; skipping glyph smoke test");
            return;
        };
        let size = rig.size;
        // Blue-ish clear color: (0, 64, 255, 255) exactly in Rgba8Unorm.
        let clear = [0.0, 64.0 / 255.0, 1.0, 1.0];
        let clear_pixel = [0, 64, 255, 255];
        let mut page = UiAtlasPage {
            width: 4,
            height: 4,
            r8: vec![255; 16],
            version: 1,
        };
        let quad = |x0: f32, x1: f32, color: [f32; 4]| -> Vec<GlyphVertex> {
            let (y0, y1) = (8.0f32, 24.0f32);
            let a = GlyphVertex {
                pos: [x0, y0],
                uv: [0.0, 0.0],
                color,
            };
            let b = GlyphVertex {
                pos: [x1, y0],
                uv: [1.0, 0.0],
                color,
            };
            let c = GlyphVertex {
                pos: [x1, y1],
                uv: [1.0, 1.0],
                color,
            };
            let d = GlyphVertex {
                pos: [x0, y1],
                uv: [0.0, 1.0],
                color,
            };
            vec![a, b, c, a, c, d]
        };
        // Opaque orange quad [8, 24) and half-alpha red quad [24, 40).
        let mut glyphs = quad(8.0, 24.0, [1.0, 0.5, 0.0, 1.0]);
        glyphs.extend(quad(24.0, 40.0, [1.0, 0.0, 0.0, 0.5]));

        let (key1, pixels) = rig.render(&page, &glyphs, clear);
        let key1 = key1.expect("valid 4x4 atlas page");
        assert_eq!(key1, GlyphAtlasKey::new(&page));
        assert_eq!(
            pixel_at(&pixels, size, 2, 2),
            clear_pixel,
            "outside the quads the clear color stays"
        );
        // Coverage 255 * color [1, 0.5, 0] over the clear color: opaque orange.
        let opaque = pixel_at(&pixels, size, 15, 15);
        eprintln!("glyph smoke opaque: {opaque:?}");
        assert!(opaque[0] > 245, "{opaque:?}");
        assert!((120..=135).contains(&opaque[1]), "{opaque:?}");
        assert!(opaque[2] < 10, "{opaque:?}");
        assert_eq!(opaque[3], 255);
        // Half-alpha red over blue: rgb = 0.5*red + 0.5*clear, alpha = 0.5*0.5 + 0.5*1.
        let blended = pixel_at(&pixels, size, 31, 15);
        eprintln!("glyph smoke blended: {blended:?}");
        assert!((120..=135).contains(&blended[0]), "{blended:?}");
        assert!((25..=40).contains(&blended[1]), "{blended:?}");
        assert!((120..=135).contains(&blended[2]), "{blended:?}");
        assert!((185..=196).contains(&blended[3]), "{blended:?}");

        // Unchanged page: the cached atlas texture and bind group are reused
        // and the frame renders identically.
        let (key2, pixels_again) = rig.render(&page, &glyphs, clear);
        assert_eq!(key2, Some(key1));
        assert_eq!(pixels_again, pixels);

        // New version with zeroed pixels: the atlas is rebuilt and re-uploaded,
        // so the quads contribute zero coverage and the clear color survives.
        page.version = 2;
        page.r8.fill(0);
        let (key3, pixels_zero) = rig.render(&page, &glyphs, clear);
        let key3 = key3.expect("valid 4x4 atlas page");
        assert_ne!(key3, key1);
        assert_eq!(key3, GlyphAtlasKey::new(&page));
        let zeroed = pixel_at(&pixels_zero, size, 15, 15);
        eprintln!("glyph smoke zero coverage: {zeroed:?}");
        assert_eq!(zeroed, clear_pixel, "zero coverage leaves the clear color");

        // Page size change rebuilds the texture and bind group.
        let resized = UiAtlasPage {
            width: 8,
            height: 8,
            r8: vec![255; 64],
            version: 3,
        };
        let (key4, pixels_big) = rig.render(&resized, &glyphs, clear);
        let key4 = key4.expect("valid 8x8 atlas page");
        assert_eq!(key4, GlyphAtlasKey::new(&resized));
        assert_ne!(key4, key3);
        let big = pixel_at(&pixels_big, size, 15, 15);
        eprintln!("glyph smoke resized page: {big:?}");
        assert!(big[0] > 245 && big[1] > 120 && big[1] < 136, "{big:?}");

        // Invalid pages are rejected without panicking and the glyph layer is
        // skipped (only the clear color is present).
        let mismatched = UiAtlasPage {
            width: 4,
            height: 4,
            r8: vec![255; 15],
            version: 9,
        };
        let (none_key, pixels_skip) = rig.render(&mismatched, &glyphs, clear);
        assert!(none_key.is_none());
        assert_eq!(pixel_at(&pixels_skip, size, 15, 15), clear_pixel);
        let zero_sized = UiAtlasPage {
            width: 0,
            height: 0,
            r8: Vec::new(),
            version: 10,
        };
        assert!(
            sync_gpu_glyph_atlas(
                &rig.device,
                &rig.queue,
                &rig.layout,
                &rig.sampler,
                &mut rig.cache,
                Some(&zero_sized),
            )
            .is_none()
        );
        assert!(
            sync_gpu_glyph_atlas(
                &rig.device,
                &rig.queue,
                &rig.layout,
                &rig.sampler,
                &mut rig.cache,
                None,
            )
            .is_none()
        );
    }

    // ---------------------------------------------------------------------
    // New feature GPU smokes: normal maps, transparency, IBL, SSAO, DOF, TAA,
    // CSM cascade blending
    // ---------------------------------------------------------------------

    fn smoke_material(base: [f32; 4], metallic: f32, roughness: f32) -> CpuMaterial {
        CpuMaterial {
            base_color: base,
            metallic,
            roughness,
            ..CpuMaterial::default()
        }
    }

    fn smoke_plan(
        materials: Vec<(u64, CpuMaterial)>,
        base_textures: Vec<(TextureId, ImageAsset)>,
        normal_textures: Vec<(TextureId, ImageAsset)>,
    ) -> AssetPlan {
        AssetPlan {
            textures: base_textures,
            normal_textures,
            materials,
            default_material: CpuMaterial::default(),
        }
    }

    #[test]
    #[ignore = "needs a GPU adapter; checks tangent-space normal map lighting on boxes and models"]
    fn gpu_offscreen_smoke_normal_map() {
        let Some(mut rig) = OffscreenRig::new(64) else {
            eprintln!("no GPU adapter available; skipping smoke test");
            return;
        };
        let size = rig.size;
        let neutral = neutral_post_fx();
        let frame = frame_with_instances(vec![instance_at(10, [0.0, 0.0, 5.0], 1.0)]);
        let grey = smoke_material([0.8, 0.8, 0.8, 1.0], 0.0, 0.55);
        let flat = ImageAsset::new_rgba(2, 2, [128u8, 128, 255, 255].repeat(4)).unwrap();
        let tilt = ImageAsset::new_rgba(2, 2, [128u8, 200, 255, 255].repeat(4)).unwrap();
        let plan = |normal: Option<TextureId>, strength: f32| {
            smoke_plan(
                vec![(
                    10,
                    CpuMaterial {
                        normal_texture: normal,
                        normal_strength: strength,
                        ..grey.clone()
                    },
                )],
                Vec::new(),
                vec![(TextureId(1), flat.clone()), (TextureId(2), tilt.clone())],
            )
        };
        // Without a normal map and with the flat 1x1 fallback the image is
        // unchanged (flat texture decodes to +Z).
        rig.set_materials(plan(None, 1.0));
        let plain = rig.render(&frame, [0.0; 3], false, neutral, 0.0);
        rig.set_materials(plan(Some(TextureId(1)), 1.0));
        let flat_pixels = rig.render(&frame, [0.0; 3], false, neutral, 0.0);
        let (flat_diff, _) = pixel_diff(&plain, &flat_pixels);
        assert!(
            flat_diff <= 1,
            "flat normal map must match the no-normal-map path: {flat_diff}"
        );

        // Tilting the normal towards the overhead light brightens the box.
        rig.set_materials(plan(Some(TextureId(2)), 1.0));
        let weak_pixels = rig.render(&frame, [0.0; 3], false, neutral, 0.0);
        rig.set_materials(plan(Some(TextureId(2)), 4.0));
        let strong_pixels = rig.render(&frame, [0.0; 3], false, neutral, 0.0);
        let centre = |pixels: &[u8]| pixel_at(pixels, size, size / 2, size / 2);
        let flat_p = centre(&flat_pixels);
        let weak_p = centre(&weak_pixels);
        let strong_p = centre(&strong_pixels);
        eprintln!("normal smoke box: flat={flat_p:?} weak={weak_p:?} strong={strong_p:?}");
        assert!(
            channel_sum(strong_p) > channel_sum(flat_p) + 20,
            "normal map did not change box lighting: flat={flat_p:?} strong={strong_p:?}"
        );
        assert!(
            channel_sum(strong_p) > channel_sum(weak_p) + 10,
            "normal_strength did not scale the perturbation: weak={weak_p:?} strong={strong_p:?}"
        );

        // Model path: generated tangents + normal map on a static triangle.
        let (json, buffer) = static_big_triangle_gltf();
        let model = ModelAsset::from_gltf_json(json.as_bytes(), &[&buffer]).expect("model");
        let build = |normal: Option<TextureId>, strength: f32| {
            let mut assets = AssetLibrary::new();
            assets
                .materials
                .insert(
                    10,
                    MaterialSpec {
                        base_color: [0.8, 0.8, 0.8, 1.0],
                        metallic: 0.0,
                        roughness: 0.55,
                        normal_texture: normal,
                        normal_strength: strength,
                        ..MaterialSpec::default()
                    },
                )
                .expect("material");
            assets
                .textures
                .insert(TextureId(2), tilt.clone())
                .expect("normal texture");
            assets
                .models
                .insert(ModelId(1), model.clone())
                .expect("model");
            assets.bind_model(10, ModelId(1)).expect("bind");
            assets.validate().expect("closed");
            assets
        };
        let model_frame = frame_at(5.0);
        rig.apply_assets(&build(None, 1.0));
        let model_flat = rig.render(&model_frame, [0.0; 3], false, neutral, 0.0);
        rig.apply_assets(&build(Some(TextureId(2)), 4.0));
        let model_tilted = rig.render(&model_frame, [0.0; 3], false, neutral, 0.0);
        let mf = centre(&model_flat);
        let mt = centre(&model_tilted);
        eprintln!("normal smoke model: flat={mf:?} tilted={mt:?}");
        assert!(
            channel_sum(mt) > channel_sum(mf) + 15,
            "normal map did not change model lighting: flat={mf:?} tilted={mt:?}"
        );
    }

    #[test]
    #[ignore = "needs a GPU adapter; checks transparent sorting, alpha blending and opaque alpha=1"]
    fn gpu_offscreen_smoke_transparent_blending_and_order() {
        let Some(mut rig) = OffscreenRig::new(64) else {
            eprintln!("no GPU adapter available; skipping smoke test");
            return;
        };
        let size = rig.size;
        let centre = size / 2;
        let neutral = neutral_post_fx();
        let red_half = CpuMaterial {
            alpha: 0.5,
            ..smoke_material([1.0, 0.05, 0.05, 1.0], 0.0, 0.8)
        };
        let green_half = CpuMaterial {
            alpha: 0.5,
            ..smoke_material([0.05, 1.0, 0.05, 1.0], 0.0, 0.8)
        };
        let blue_wall = smoke_material([0.05, 0.2, 1.0, 1.0], 0.0, 0.8);
        let red_opaque = smoke_material([1.0, 0.05, 0.05, 1.0], 0.0, 0.8);
        let wall = || instance_at(30, [0.0, 0.0, 8.0], 3.0);

        // Far-to-near sorting: the nearer transparent box is drawn last and
        // dominates the centre pixel (green over red when green is in front,
        // red over green when red is in front).
        rig.set_materials(smoke_plan(
            vec![
                (10, red_half.clone()),
                (11, green_half.clone()),
                (30, blue_wall.clone()),
            ],
            Vec::new(),
            Vec::new(),
        ));
        let green_front = frame_with_instances(vec![
            wall(),
            instance_at(10, [0.0, 0.0, 6.0], 1.0),
            instance_at(11, [0.0, 0.0, 4.0], 1.0),
        ]);
        let red_front = frame_with_instances(vec![
            wall(),
            instance_at(11, [0.0, 0.0, 6.0], 1.0),
            instance_at(10, [0.0, 0.0, 4.0], 1.0),
        ]);
        let batches = rig.scene.batch_scene(&green_front, &HashMap::new(), 0.0);
        assert_eq!(
            batches.transparent.len(),
            2,
            "two sorted transparent batches"
        );
        match (&batches.transparent[0], &batches.transparent[1]) {
            (TransparentBatch::Box(far), TransparentBatch::Box(near)) => {
                assert_eq!(far.material, Some(10), "farther red box draws first");
                assert_eq!(near.material, Some(11), "nearer green box draws last");
            }
            other => panic!("expected two transparent box batches, got {other:?}"),
        }
        let green_pixels = rig.render(&green_front, [0.0; 3], false, neutral, 0.0);
        let red_pixels = rig.render(&red_front, [0.0; 3], false, neutral, 0.0);
        let green_p = pixel_at(&green_pixels, size, centre, centre);
        let red_p = pixel_at(&red_pixels, size, centre, centre);
        eprintln!("transparent smoke: green-front={green_p:?} red-front={red_p:?}");
        assert!(
            green_p[1] > green_p[0] + 15,
            "nearer green box did not dominate: {green_p:?}"
        );
        assert!(
            red_p[0] > red_p[1] + 15,
            "nearer red box did not dominate: {red_p:?}"
        );

        // Half-alpha red over the blue wall blends both colours; the opaque
        // alpha=1 version is drawn in the opaque pass and hides the wall.
        let blended_frame =
            frame_with_instances(vec![wall(), instance_at(10, [0.0, 0.0, 4.0], 1.0)]);
        let blended_pixels = rig.render(&blended_frame, [0.0; 3], false, neutral, 0.0);
        let blended = pixel_at(&blended_pixels, size, centre, centre);
        rig.set_materials(smoke_plan(
            vec![(10, red_opaque), (11, green_half), (30, blue_wall.clone())],
            Vec::new(),
            Vec::new(),
        ));
        assert!(
            rig.scene
                .batch_scene(&blended_frame, &HashMap::new(), 0.0)
                .transparent
                .is_empty(),
            "alpha == 1 material must stay in the opaque queue"
        );
        let opaque_pixels = rig.render(&blended_frame, [0.0; 3], false, neutral, 0.0);
        let opaque = pixel_at(&opaque_pixels, size, centre, centre);
        eprintln!("transparent smoke: blended={blended:?} opaque={opaque:?}");
        assert!(
            blended[2] > opaque[2] + 15,
            "half-alpha box must let the blue wall show through: blended={blended:?} opaque={opaque:?}"
        );
        assert!(
            opaque[0] > opaque[2] + 20,
            "opaque alpha=1 box must hide the wall: {opaque:?}"
        );
        assert_eq!(blended[3], 255, "composite alpha stays opaque");

        // Background-only frame for the half-alpha blend comparison.
        let wall_only_pixels = rig.render(
            &frame_with_instances(vec![wall()]),
            [0.0; 3],
            false,
            neutral,
            0.0,
        );
        let wall_only = pixel_at(&wall_only_pixels, size, centre, centre);
        assert!(
            blended[0] > wall_only[0] + 10 && blended[2] < wall_only[2],
            "half-alpha red must blend red into the blue wall: wall={wall_only:?} blended={blended:?}"
        );
    }

    #[test]
    #[ignore = "needs a GPU adapter; checks procedural IBL brightness on metallic and rough materials"]
    fn gpu_offscreen_smoke_ibl_environment() {
        let Some(mut rig) = OffscreenRig::new(64) else {
            eprintln!("no GPU adapter available; skipping smoke test");
            return;
        };
        let size = rig.size;
        let centre = size / 2;
        let neutral = neutral_post_fx();
        let metal = smoke_material([0.9, 0.75, 0.5, 1.0], 1.0, 0.25);
        let rough = smoke_material([0.8, 0.8, 0.8, 1.0], 0.0, 0.9);
        rig.set_materials(smoke_plan(
            vec![(10, metal), (11, rough)],
            Vec::new(),
            Vec::new(),
        ));
        let metal_frame = frame_with_instances(vec![instance_at(10, [0.0, 0.0, 5.0], 1.0)]);
        let rough_frame = frame_with_instances(vec![instance_at(11, [0.0, 0.0, 5.0], 1.0)]);
        let centre_of = |pixels: &[u8]| pixel_at(pixels, size, centre, centre);

        rig.set_environment(EnvironmentSettings {
            ibl_strength: 0.0,
            ..EnvironmentSettings::default()
        });
        let metal_off = centre_of(&rig.render(&metal_frame, [0.0; 3], false, neutral, 0.0));
        let rough_off = centre_of(&rig.render(&rough_frame, [0.0; 3], false, neutral, 0.0));
        assert_eq!(rig.scene.environment().ibl_strength, 0.0);

        rig.set_environment(EnvironmentSettings::default());
        let metal_on = centre_of(&rig.render(&metal_frame, [0.0; 3], false, neutral, 0.0));
        let rough_on = centre_of(&rig.render(&rough_frame, [0.0; 3], false, neutral, 0.0));

        rig.set_environment(EnvironmentSettings {
            ibl_strength: 9.0,
            ..EnvironmentSettings::default()
        });
        assert_eq!(
            rig.scene.environment().ibl_strength,
            4.0,
            "getter is clamped"
        );
        let metal_strong = centre_of(&rig.render(&metal_frame, [0.0; 3], false, neutral, 0.0));

        eprintln!(
            "ibl smoke: metal off={metal_off:?} on={metal_on:?} strong={metal_strong:?}; rough off={rough_off:?} on={rough_on:?}"
        );
        assert!(
            channel_sum(metal_on) > channel_sum(metal_off) + 15,
            "IBL did not brighten the metallic material: off={metal_off:?} on={metal_on:?}"
        );
        assert!(
            channel_sum(rough_on) > channel_sum(rough_off) + 15,
            "IBL did not brighten the rough dielectric: off={rough_off:?} on={rough_on:?}"
        );
        assert!(
            channel_sum(metal_strong) > channel_sum(metal_on) + 5,
            "ibl_strength did not scale the IBL: on={metal_on:?} strong={metal_strong:?}"
        );

        // Regenerating the environment cubemaps with warm sky colours changes
        // the indirect light (no crash, red channel dominates on the metal).
        rig.set_environment(EnvironmentSettings {
            ibl_strength: 2.0,
            sky_top: [1.0, 0.15, 0.1],
            sky_horizon: [1.0, 0.2, 0.15],
            ground: [0.2, 0.05, 0.05],
        });
        let metal_red = centre_of(&rig.render(&metal_frame, [0.0; 3], false, neutral, 0.0));
        eprintln!("ibl smoke: metal warm env={metal_red:?}");
        assert!(
            metal_red[0] > metal_red[2] + 20,
            "regenerated warm environment did not tint the metal: {metal_red:?}"
        );
    }

    #[test]
    #[ignore = "needs a GPU adapter; checks SSAO darkens indirect light near occluders"]
    fn gpu_offscreen_smoke_ssao() {
        let Some(mut rig) = OffscreenRig::new(64) else {
            eprintln!("no GPU adapter available; skipping smoke test");
            return;
        };
        let size = rig.size;
        let neutral = neutral_post_fx();
        let wall_material = smoke_material([0.85, 0.85, 0.85, 1.0], 0.0, 0.95);
        let box_material = smoke_material([0.85, 0.85, 0.85, 1.0], 0.0, 0.7);
        rig.set_materials(smoke_plan(
            vec![(10, box_material), (30, wall_material)],
            Vec::new(),
            Vec::new(),
        ));
        // Camera-facing wall A at z = 8.0 with a large box attached to it
        // protruding 0.6 m towards the camera (front face at z = 7.4). Wall
        // pixels around the box silhouette have hemisphere samples whose
        // projected pixels land on the closer box front face -> occlusion.
        let mut wall_a = instance_at(30, [0.0, 0.0, 8.2], 3.0);
        wall_a.shape = Some(ShapeView::Box {
            half_m: [3.0, 3.0, 0.2],
        });
        let mut front_box = instance_at(10, [0.0, 0.0, 7.7], 0.5);
        front_box.shape = Some(ShapeView::Box {
            half_m: [1.5, 1.5, 0.3],
        });
        let frame = frame_with_instances(vec![wall_a, front_box]);
        let off = rig.render(
            &frame,
            [0.0; 3],
            false,
            PostFxSettings {
                ssao_strength: 0.0,
                ..neutral
            },
            0.0,
        );
        let strong = rig.render(
            &frame,
            [0.0; 3],
            false,
            PostFxSettings {
                ssao_strength: 2.0,
                ..neutral
            },
            0.0,
        );
        let centre_px = (size / 2, size / 2);
        let off_centre = pixel_at(&off, size, centre_px.0, centre_px.1);
        let strong_centre = pixel_at(&strong, size, centre_px.0, centre_px.1);
        // Find the largest darkening on the wall ring around the box (the
        // box itself spans roughly pixels 27..37 in both axes).
        let mut best_drop = 0i32;
        let mut best_at = (0u32, 0u32);
        let mut darkened_pixels = 0usize;
        for y in 0..size {
            for x in 0..size {
                let a = pixel_at(&off, size, x, y);
                let b = pixel_at(&strong, size, x, y);
                let drop = channel_sum(a) as i32 - channel_sum(b) as i32;
                if drop > 8 {
                    darkened_pixels += 1;
                }
                if drop > best_drop {
                    best_drop = drop;
                    best_at = (x, y);
                }
            }
        }
        let far_off = pixel_at(&off, size, size - 6, size / 2);
        let far_strong = pixel_at(&strong, size, size - 6, size / 2);
        eprintln!(
            "ssao smoke: centre off={off_centre:?} strong={strong_centre:?}; max darkening {best_drop} at {best_at:?}; darkened>8 px={darkened_pixels}; far off={far_off:?} strong={far_strong:?}"
        );
        let far_diff = pixel_diff(&far_off, &far_strong).0;
        assert!(
            best_drop > 25,
            "SSAO did not darken the wall around the protruding box (best drop {best_drop} at {best_at:?})"
        );
        assert!(
            darkened_pixels >= 10,
            "SSAO darkened too few corner pixels: {darkened_pixels}"
        );
        assert!(
            far_diff <= 3,
            "SSAO darkened a far wall pixel away from the corner: off={far_off:?} strong={far_strong:?}"
        );
    }

    #[test]
    #[ignore = "needs a GPU adapter; checks DOF keeps the focus plane sharp and blurs far geometry"]
    fn gpu_offscreen_smoke_dof() {
        let Some(mut rig) = OffscreenRig::new(64) else {
            eprintln!("no GPU adapter available; skipping smoke test");
            return;
        };
        let size = rig.size;
        let neutral = neutral_post_fx();
        let red = smoke_material([1.0, 0.05, 0.05, 1.0], 0.0, 0.8);
        let blue = smoke_material([0.05, 0.2, 1.0, 1.0], 0.0, 0.8);
        rig.set_materials(smoke_plan(
            vec![(10, red), (11, blue)],
            Vec::new(),
            Vec::new(),
        ));
        // Two red/blue box pairs sharing the x = 0 boundary: the near pair sits
        // at the focus distance (z = 5), the far pair at z = 15.
        let frame = frame_with_instances(vec![
            instance_at(10, [-0.5, 0.75, 5.0], 0.5),
            instance_at(11, [0.5, 0.75, 5.0], 0.5),
            instance_at(10, [-0.5, -0.3, 15.0], 0.5),
            instance_at(11, [0.5, -0.3, 15.0], 0.5),
        ]);
        let sharp = rig.render(&frame, [0.0; 3], false, neutral, 0.0);
        let blurred = rig.render(
            &frame,
            [0.0; 3],
            false,
            PostFxSettings {
                dof_strength: 1.0,
                focus_distance_m: 4.5,
                aperture: 6.0,
                ..neutral
            },
            0.0,
        );
        // Locate the near and far boundary rows by scanning for the largest
        // red/blue transitions in the sharp image.
        let mut near_rows = Vec::new();
        let mut far_rows = Vec::new();
        for y in 0..size {
            let left = pixel_at(&sharp, size, 30, y);
            let right = pixel_at(&sharp, size, 33, y);
            let red_left = is_red(left, 20);
            let blue_right = right[2] > right[0] + 20;
            if red_left && blue_right {
                if y < size / 2 {
                    near_rows.push(y);
                } else {
                    far_rows.push(y);
                }
            }
        }
        let near_row = near_rows[near_rows.len() / 2];
        let far_row = far_rows[far_rows.len() / 2];
        let near_x = 32;
        let sample_near_sharp = pixel_at(&sharp, size, near_x, near_row);
        let sample_near_blur = pixel_at(&blurred, size, near_x, near_row);
        let sample_far_sharp = pixel_at(&sharp, size, far_x(), far_row);
        let sample_far_blur = pixel_at(&blurred, size, far_x(), far_row);
        let near_diff = pixel_diff(&sample_near_sharp, &sample_near_blur);
        let far_diff = pixel_diff(&sample_far_sharp, &sample_far_blur);
        eprintln!(
            "dof smoke: rows near={near_row} far={far_row}; near sharp={sample_near_sharp:?} blurred={sample_near_blur:?}; far sharp={sample_far_sharp:?} blurred={sample_far_blur:?}; near_diff={near_diff:?} far_diff={far_diff:?}"
        );
        assert!(
            far_diff.0 >= 12,
            "DOF did not blur the far red/blue boundary: sharp={sample_far_sharp:?} blurred={sample_far_blur:?}"
        );
        assert!(
            near_diff.0 <= 6,
            "DOF blurred the in-focus plane: sharp={sample_near_sharp:?} blurred={sample_near_blur:?}"
        );
        // dof_strength == 0 must be an exact pass-through regardless of focus.
        let disabled = rig.render(
            &frame,
            [0.0; 3],
            false,
            PostFxSettings {
                dof_strength: 0.0,
                focus_distance_m: 5.0,
                aperture: 6.0,
                ..neutral
            },
            0.0,
        );
        assert_eq!(disabled, sharp, "dof_strength 0 must not alter the image");
    }

    fn far_x() -> u32 {
        32
    }

    #[test]
    #[ignore = "needs a GPU adapter; checks TAA convergence, camera reset and jitter stability"]
    fn gpu_offscreen_smoke_taa() {
        let Some(mut rig) = OffscreenRig::new(64) else {
            eprintln!("no GPU adapter available; skipping smoke test");
            return;
        };
        let size = rig.size;
        let centre = size / 2;
        rig.set_materials(smoke_plan(
            vec![(10, smoke_red_material())],
            Vec::new(),
            Vec::new(),
        ));
        let frame = frame_with_instances(vec![instance_at(10, [0.0, 0.0, 5.0], 1.0)]);
        let neutral = neutral_post_fx();
        let taa_fx = PostFxSettings {
            taa_enabled: true,
            ..neutral
        };
        let untaa = rig.render(&frame, [0.0; 3], false, neutral, 0.0);
        let mut history = Vec::new();
        for _ in 0..5 {
            history.push(rig.render(&frame, [0.0; 3], false, taa_fx, 0.0));
        }
        let first = &history[0];
        let third = &history[2];
        let fifth = &history[4];
        let (first_fifth, first_diff_px) = pixel_diff(first, fifth);
        let (late_diff, late_px) = pixel_diff(third, fifth);
        let (vs_untaa, vs_untaa_px) = pixel_diff(fifth, &untaa);
        let count_over = |a: &[u8], b: &[u8], threshold: i32| {
            rgba_pixels(a)
                .iter()
                .zip(rgba_pixels(b))
                .filter(|(pa, pb)| {
                    (0..3)
                        .map(|c| (i32::from(pa[c]) - i32::from(pb[c])).abs())
                        .max()
                        .unwrap_or(0)
                        > threshold
                })
                .count()
        };
        // Interior of the box (away from the jittered silhouette edges) must
        // be fully stable; edges only show the residual 10% of subpixel
        // jitter.
        let interior = |pixels: &[u8]| -> Vec<u8> {
            let mut out = Vec::new();
            for y in 23..41u32 {
                for x in 23..41u32 {
                    out.extend_from_slice(&pixel_at(pixels, size, x, y));
                }
            }
            out
        };
        let (interior_diff, interior_px) = pixel_diff(&interior(third), &interior(fifth));
        let late_big = count_over(third, fifth, 32);
        let untaa_big = count_over(fifth, &untaa, 32);
        let untaa_diff = pixel_diff(first, &untaa).0;
        eprintln!(
            "taa smoke static: first-vs-fifth max={first_fifth} differing={first_diff_px}; third-vs-fifth max={late_diff} differing={late_px} big={late_big}; third-vs-fifth interior max={interior_diff} px={interior_px}; taa-vs-untjaa max={vs_untaa} differing={vs_untaa_px} big={untaa_big} first-vs-untjaa={untaa_diff}"
        );
        assert!(
            interior_diff <= 2,
            "TAA interior did not converge on a static scene: max {interior_diff}, {interior_px} px"
        );
        assert!(
            late_big <= 90 && late_diff <= 60,
            "TAA static scene still flickers at edges: max {late_diff}, {late_big} px over 32"
        );
        assert!(
            untaa_big <= 140,
            "TAA converged image diverges from the unjittered render at >32 levels: {untaa_big} px (max {vs_untaa})"
        );

        // Large camera rotation (matrix delta > threshold) resets history: the
        // object moves in screen space without leaving a ghost at the old spot.
        let mut moved_frame = frame.clone();
        moved_frame.snapshot.camera.yaw_deg = 20.0;
        let moved = rig.render(&moved_frame, [0.0; 3], false, taa_fx, 0.0);
        let old_centre = pixel_at(&moved, size, centre, centre);
        // Box at z = 5 with yaw 20 deg: ndc x = f * tan(-20 deg) / aspect...
        // scan for the reddest pixel in the left half instead of hardcoding.
        let mut red_x = 0u32;
        let mut red_sum = 0u32;
        for x in 0..size {
            let p = pixel_at(&moved, size, x, centre);
            if p[0] > p[1] + 30 && channel_sum(p) > red_sum {
                red_sum = channel_sum(p);
                red_x = x;
            }
        }
        eprintln!("taa smoke rotate: old centre={old_centre:?} red at x={red_x} sum={red_sum}");
        assert!(
            red_sum > 60,
            "rotated frame lost the red box entirely (history ghosting/crash?)"
        );
        assert!(
            red_x < centre - 5,
            "rotated camera did not move the box left: red_x={red_x}"
        );
        assert!(
            !is_red(old_centre, 20),
            "history ghost left red at the old centre after a camera jump: {old_centre:?}"
        );

        // Small camera-world translation (pan < 2 m) reprojects history
        // without crashing and stays close to a fresh render.
        let panned = rig.render(&moved_frame, [0.4, 0.0, 0.0], false, taa_fx, 0.0);
        let panned_again = rig.render(&moved_frame, [0.4, 0.0, 0.0], false, taa_fx, 0.0);
        let (pan_diff, pan_px) = pixel_diff(&panned, &panned_again);
        let (pan_interior, pan_interior_px) =
            pixel_diff(&interior(&panned), &interior(&panned_again));
        eprintln!(
            "taa smoke pan: max diff={pan_diff} differing={pan_px}; interior max diff={pan_interior} px={pan_interior_px}"
        );
        assert!(
            pan_interior <= 8,
            "reprojected TAA interior unstable across identical panned frames: {pan_interior} ({pan_interior_px} px)"
        );
        let panned_centre = pixel_at(&panned, size, centre, centre);
        assert!(
            !is_red(panned_centre, 20),
            "panned frame kept a red ghost at the old centre: {panned_centre:?}"
        );
        // Switching TAA off restores the exact unjittered image.
        let back_off = rig.render(&frame, [0.0; 3], false, neutral, 0.0);
        assert_eq!(
            back_off, untaa,
            "disabling TAA must restore the unjittered frame"
        );
    }

    #[test]
    #[ignore = "needs a GPU adapter; renders shadows across a cascade boundary with blending enabled"]
    fn gpu_offscreen_smoke_csm_boundary_blend() {
        let Some(mut rig) = OffscreenRig::new(96) else {
            eprintln!("no GPU adapter available; skipping smoke test");
            return;
        };
        let size = rig.size;
        let neutral = neutral_post_fx();
        rig.set_materials(smoke_plan(
            vec![(10, smoke_red_material())],
            Vec::new(),
            Vec::new(),
        ));
        // Floor top at y = -2.0 spanning z = 2..26 (crosses the first cascade
        // split near 10 m); a roof slab above it casts a shadow onto the
        // floor across that split. Camera pitched down 25 deg.
        let mut floor = instance_at(10, [0.0, -2.5, 14.0], 0.5);
        floor.shape = Some(ShapeView::Box {
            half_m: [10.0, 0.5, 12.0],
        });
        let mut roof = instance_at(2, [-0.5, 0.9, 10.0], 0.5);
        roof.shape = Some(ShapeView::Box {
            half_m: [4.0, 0.2, 3.0],
        });
        let mut frame = frame_with_instances(vec![floor, roof]);
        frame.snapshot.camera.pitch_deg = -25.0;
        let lit = rig.render(&frame, [0.0; 3], false, neutral, 0.0);
        let shadowed = rig.render(&frame, [0.0; 3], true, neutral, 0.0);
        assert_eq!(lit.len(), (size * size * 4) as usize);
        assert_eq!(shadowed.len(), lit.len());
        let vp = geometry::view_projection(&frame.snapshot.camera, size, size);
        // Project floor points (x = -2.0, y = -2.0) at several view depths
        // spanning the first split (9.96 m) and its blend band (starts 8.46 m).
        let samples = [
            ("unshadowed", 7.4f32),
            ("cascade0 band start", 8.8),
            ("cascade0 band mid", 9.3),
            ("near split", 9.8),
            ("cascade1", 10.6),
            ("cascade1 far", 12.0),
        ];
        let mut lit_values = Vec::new();
        let mut shadowed_values = Vec::new();
        for (name, z) in samples {
            let point = [-2.0f32, -2.0, z];
            let ndc = geometry::project_ndc(&vp, point).expect("floor sample projects");
            let px = (((ndc[0] * 0.5 + 0.5) * size as f32).floor() as u32).min(size - 1);
            let py = (((0.5 - ndc[1] * 0.5) * size as f32).floor() as u32).min(size - 1);
            let lit_p = pixel_at(&lit, size, px, py);
            let shadowed_p = pixel_at(&shadowed, size, px, py);
            eprintln!(
                "csm blend smoke {name} z={z}: ndc={ndc:?} px=({px},{py}) lit={lit_p:?} shadowed={shadowed_p:?}"
            );
            lit_values.push(channel_sum(lit_p) as i32);
            shadowed_values.push(channel_sum(shadowed_p) as i32);
        }
        let darkening: Vec<i32> = lit_values
            .iter()
            .zip(&shadowed_values)
            .map(|(l, s)| l - s)
            .collect();
        let max_darkening = darkening.iter().copied().max().unwrap_or(0);
        eprintln!("csm blend smoke darkening: {darkening:?} max={max_darkening}");
        assert!(
            max_darkening > 25,
            "CSM shadow across the split did not darken the floor: {darkening:?}"
        );
        // Both cascades must still receive shadow (the blend is between two
        // PCF lookups, not a drop to unshadowed) and the transition must not
        // produce a hard step larger than the total darkening.
        let steps: Vec<i32> = darkening
            .windows(2)
            .map(|pair| (pair[1] - pair[0]).abs())
            .collect();
        let max_step = steps.iter().copied().max().unwrap_or(0);
        eprintln!("csm blend smoke steps: {steps:?} max={max_step}");
        assert!(
            max_step <= max_darkening,
            "hard shadow discontinuity across the cascade split: steps={steps:?} darkening={darkening:?}"
        );
        assert!(
            darkening[1] > 10 && darkening[2] > 10 && darkening[3] > 10 && darkening[4] > 10,
            "blend band / next cascade lost the shadow: {darkening:?}"
        );
    }

    /// Unit quaternion `[x, y, z, w]` for a rotation of `degrees` about Z.
    fn quat_z(degrees: f32) -> [f32; 4] {
        let half = degrees.to_radians() * 0.5;
        [0.0, 0.0, half.sin(), half.cos()]
    }

    #[test]
    #[ignore = "needs a GPU adapter; renders rotated boxes, static and skinned models in the main and CSM shadow passes"]
    fn gpu_offscreen_smoke_instance_rotation() {
        let Some(mut rig) = OffscreenRig::new(64) else {
            eprintln!("no GPU adapter available; skipping smoke test");
            return;
        };
        let size = rig.size;
        let neutral = neutral_post_fx();
        let q_z90 = quat_z(90.0);

        rig.set_materials(smoke_plan(
            vec![(10, smoke_red_material())],
            Vec::new(),
            Vec::new(),
        ));

        // Thin horizontal bar: center [0, 0, 5], half [1.2, 0.2, 0.2]
        // (front face at z = 4.8). Unrotated it covers x in [-1.2, 1.2],
        // y in [-0.2, 0.2]; rotated 90° about Z it covers x in [-0.2, 0.2],
        // y in [-1.2, 1.2]. Front-face samples at |x| = 0.8 / |y| = 0.8 sit
        // well inside one bar and well outside the other on the 64x64 target.
        let mut thin_box = instance_at(10, [0.0, 0.0, 5.0], 0.5);
        thin_box.shape = Some(ShapeView::Box {
            half_m: [1.2, 0.2, 0.2],
        });
        let unrotated_frame = frame_with_instances(vec![thin_box]);
        let mut rotated_box = thin_box;
        rotated_box.rotation = Some(q_z90);
        let rotated_frame = frame_with_instances(vec![rotated_box]);

        let vp = geometry::view_projection(&unrotated_frame.snapshot.camera, size, size);
        let pixel_of = |point: [f32; 3]| -> (u32, u32) {
            let ndc = geometry::project_ndc(&vp, point).expect("sample point projects");
            assert!(
                ndc[0].abs() < 1.0 && ndc[1].abs() < 1.0,
                "sample outside the viewport: {point:?} -> {ndc:?}"
            );
            let x = (((ndc[0] * 0.5 + 0.5) * size as f32).floor() as u32).min(size - 1);
            let y = (((0.5 - ndc[1] * 0.5) * size as f32).floor() as u32).min(size - 1);
            (x, y)
        };
        let horizontal = [
            ("+x", pixel_of([0.8, 0.0, 4.8])),
            ("-x", pixel_of([-0.8, 0.0, 4.8])),
        ];
        let vertical = [
            ("+y", pixel_of([0.0, 0.8, 4.8])),
            ("-y", pixel_of([0.0, -0.8, 4.8])),
        ];
        eprintln!("rotation smoke box samples: horizontal={horizontal:?} vertical={vertical:?}");

        let unrotated_pixels = rig.render(&unrotated_frame, [0.0; 3], false, neutral, 0.0);
        let rotated_pixels = rig.render(&rotated_frame, [0.0; 3], false, neutral, 0.0);
        for (name, (x, y)) in horizontal {
            let before = pixel_at(&unrotated_pixels, size, x, y);
            let after = pixel_at(&rotated_pixels, size, x, y);
            eprintln!(
                "rotation smoke box horizontal {name} ({x},{y}): before={before:?} after={after:?}"
            );
            assert!(
                is_red(before, 20),
                "unrotated horizontal bar missing at {name} ({x},{y}): {before:?}"
            );
            assert_eq!(before[3], 255, "opaque box alpha at {name}");
            assert!(
                !is_red(after, 10),
                "rotated box still covers horizontal sample {name} ({x},{y}): {after:?}"
            );
        }
        for (name, (x, y)) in vertical {
            let before = pixel_at(&unrotated_pixels, size, x, y);
            let after = pixel_at(&rotated_pixels, size, x, y);
            eprintln!(
                "rotation smoke box vertical {name} ({x},{y}): before={before:?} after={after:?}"
            );
            assert!(
                !is_red(before, 10),
                "unrotated thin bar covers vertical sample {name} ({x},{y}): {before:?}"
            );
            assert!(
                is_red(after, 20),
                "rotated vertical bar missing at {name} ({x},{y}): {after:?}"
            );
            assert_eq!(after[3], 255, "opaque box alpha at {name}");
        }
        let (box_diff, box_differing) = pixel_diff(&unrotated_pixels, &rotated_pixels);
        eprintln!("rotation smoke box image diff: max={box_diff} differing={box_differing}");
        assert!(
            box_differing > 50,
            "rotating the box changed too few pixels: {box_differing}"
        );

        // CSM shadow pass: the rotated box rasterises at a different footprint
        // and the shadowed main pass still shows the rotated bar.
        let unrotated_depths = rig.read_csm_depths(&unrotated_frame, [0.0; 3], 0.0);
        let rotated_depths = rig.read_csm_depths(&rotated_frame, [0.0; 3], 0.0);
        for (label, depths) in [
            ("box unrotated", &unrotated_depths),
            ("box rotated", &rotated_depths),
        ] {
            let covered = depths[0].iter().filter(|value| **value < 0.999).count();
            eprintln!("rotation smoke {label} cascade-0 covered texels: {covered}");
            assert!(covered > 0, "{label} did not rasterise into cascade 0");
        }
        let depth_differing = unrotated_depths[0]
            .iter()
            .zip(&rotated_depths[0])
            .filter(|(a, b)| (*a - *b).abs() > 1.0e-4)
            .count();
        eprintln!(
            "rotation smoke box cascade-0 depth texels differing with rotation: {depth_differing}"
        );
        assert!(depth_differing > 0, "shadow pass ignored the box rotation");

        let shadowed_unrotated = rig.render(&unrotated_frame, [0.0; 3], true, neutral, 0.0);
        let shadowed_rotated = rig.render(&rotated_frame, [0.0; 3], true, neutral, 0.0);
        for (name, (x, y)) in horizontal {
            let pixel = pixel_at(&shadowed_unrotated, size, x, y);
            assert!(
                is_red(pixel, 10),
                "shadowed unrotated box missing at {name} ({x},{y}): {pixel:?}"
            );
        }
        for (name, (x, y)) in vertical {
            let pixel = pixel_at(&shadowed_rotated, size, x, y);
            eprintln!("rotation smoke shadowed rotated box {name} ({x},{y}): {pixel:?}");
            assert!(
                is_red(pixel, 10),
                "shadowed rotated box missing at {name} ({x},{y}): {pixel:?}"
            );
        }

        // ---- Static model rotation ------------------------------------------
        // Asymmetric right triangle in the local z = 0 plane: vertices
        // (-2.4, -1.2), (-2.4, 1.2), (2.4, -1.2) (local region x >= -2.4,
        // y >= -1.2, x + 2y <= 0). Rotated 90° about Z, (x, y) -> (-y, x), it
        // covers x <= 1.2, y >= -2.4, y <= 2x: world (-1.8, -0.3) lies only in
        // the unrotated triangle and world (0.3, -1.8) only in the rotated one.
        let triangle_vertex = |position: [f32; 3], uv: [f32; 2]| ModelVertex {
            position,
            normal: [0.0, 0.0, -1.0],
            uv,
            joints: [0; 4],
            weights: [0.0; 4],
        };
        let big_static = baked_static_model(
            &[
                triangle_vertex([-2.4, -1.2, 0.0], [0.0, 0.0]),
                triangle_vertex([-2.4, 1.2, 0.0], [0.0, 1.0]),
                triangle_vertex([2.4, -1.2, 0.0], [1.0, 0.0]),
            ],
            &[0, 1, 2],
        );
        let mut assets = AssetLibrary::new();
        assets
            .materials
            .insert(10, red_spec())
            .expect("material 10 insert");
        assets
            .models
            .insert(ModelId(1), big_static)
            .expect("static model insert");
        assets
            .bind_model(10, ModelId(1))
            .expect("bind static model");
        rig.apply_assets(&assets);

        let model_frame = |rotation: Option<[f32; 4]>| {
            let mut view = instance_at(10, [0.0, 0.0, 5.0], 0.5);
            view.rotation = rotation;
            frame_with_instances(vec![view])
        };
        let model_unrotated = model_frame(None);
        let model_rotated = model_frame(Some(q_z90));
        let model_vp = geometry::view_projection(&model_unrotated.snapshot.camera, size, size);
        let model_pixel = |point: [f32; 3]| -> (u32, u32) {
            let ndc = geometry::project_ndc(&model_vp, point).expect("model sample projects");
            let x = (((ndc[0] * 0.5 + 0.5) * size as f32).floor() as u32).min(size - 1);
            let y = (((0.5 - ndc[1] * 0.5) * size as f32).floor() as u32).min(size - 1);
            (x, y)
        };
        // Triangle lies in the local z = 0 plane, placed at world z = 5.
        let only_unrotated = ("only-unrotated", model_pixel([-1.8, -0.3, 5.0]));
        let only_rotated = ("only-rotated", model_pixel([0.3, -1.8, 5.0]));
        eprintln!("rotation smoke static model samples: {only_unrotated:?} {only_rotated:?}");

        let static_unrotated_pixels = rig.render(&model_unrotated, [0.0; 3], false, neutral, 0.0);
        let static_rotated_pixels = rig.render(&model_rotated, [0.0; 3], false, neutral, 0.0);
        let sample = |pixels: &[u8], (name, (x, y)): (&str, (u32, u32))| {
            let pixel = pixel_at(pixels, size, x, y);
            eprintln!("rotation smoke static model {name} ({x},{y}): {pixel:?}");
            pixel
        };
        assert!(
            is_red(sample(&static_unrotated_pixels, only_unrotated), 20),
            "unrotated static model missing its asymmetric lobe"
        );
        assert!(
            !is_red(sample(&static_unrotated_pixels, only_rotated), 10),
            "unrotated static model unexpectedly covers the rotated-only sample"
        );
        assert!(
            is_red(sample(&static_rotated_pixels, only_rotated), 20),
            "rotated static model missing the rotated lobe"
        );
        assert!(
            !is_red(sample(&static_rotated_pixels, only_unrotated), 10),
            "rotated static model still covers the unrotated-only sample (rotation ignored?)"
        );
        let (static_diff, static_differing) =
            pixel_diff(&static_unrotated_pixels, &static_rotated_pixels);
        eprintln!(
            "rotation smoke static model image diff: max={static_diff} differing={static_differing}"
        );
        assert!(
            static_differing > 50,
            "rotating the static model changed too few pixels: {static_differing}"
        );

        // Static-model CSM shadow pass rotates too.
        let static_depths_unrotated = rig.read_csm_depths(&model_unrotated, [0.0; 3], 0.0);
        let static_depths_rotated = rig.read_csm_depths(&model_rotated, [0.0; 3], 0.0);
        for (label, depths) in [
            ("static unrotated", &static_depths_unrotated),
            ("static rotated", &static_depths_rotated),
        ] {
            let covered = depths[0].iter().filter(|value| **value < 0.999).count();
            eprintln!("rotation smoke {label} cascade-0 covered texels: {covered}");
            assert!(
                covered > 0,
                "{label} model did not rasterise into cascade 0"
            );
        }
        let static_depth_differing = static_depths_unrotated[0]
            .iter()
            .zip(&static_depths_rotated[0])
            .filter(|(a, b)| (*a - *b).abs() > 1.0e-4)
            .count();
        eprintln!(
            "rotation smoke static cascade-0 depth texels differing with rotation: {static_depth_differing}"
        );
        assert!(
            static_depth_differing > 0,
            "shadow pass ignored the static model rotation"
        );
        let static_shadowed = rig.render(&model_rotated, [0.0; 3], true, neutral, 0.0);
        assert!(
            is_red(sample(&static_shadowed, only_rotated), 10),
            "shadowed rotated static model missing its rotated lobe"
        );

        // ---- Skinned model rotation -----------------------------------------
        // The GPU-skinned model at t = 0.5 rotated 90° about Z must match the
        // static mesh baked from CPU `evaluate(0.5)` with the same rotation
        // (LBS first, then instance rotation) and differ from the unrotated
        // skinned pose. The skinned shadow pass must also change its footprint.
        let skinned = skinned_triangle_model();
        let posed_reference = baked_static_model(&skinned.evaluate(0.5), skinned.indices());
        let mut skin_assets = AssetLibrary::new();
        skin_assets
            .models
            .insert(ModelId(1), skinned)
            .expect("skinned model insert");
        skin_assets
            .models
            .insert(ModelId(2), posed_reference)
            .expect("posed reference insert");
        skin_assets
            .bind_model(10, ModelId(1))
            .expect("bind skinned model");
        skin_assets
            .bind_model(20, ModelId(2))
            .expect("bind posed model");
        rig.apply_assets(&skin_assets);

        let skin_frame = |asset: u64, rotation: Option<[f32; 4]>| {
            let mut view = instance_at(asset, [0.0, 0.0, 5.0], 0.5);
            view.rotation = rotation;
            frame_with_instances(vec![view])
        };
        let skinned_plain = rig.render(&skin_frame(10, None), [0.0; 3], false, neutral, 0.5);
        let skinned_rotated =
            rig.render(&skin_frame(10, Some(q_z90)), [0.0; 3], false, neutral, 0.5);
        let baked_rotated = rig.render(&skin_frame(20, Some(q_z90)), [0.0; 3], false, neutral, 0.0);
        let (skin_match_diff, skin_match_differing) = pixel_diff(&skinned_rotated, &baked_rotated);
        let bright_pixels = rgba_pixels(&skinned_rotated)
            .iter()
            .filter(|p| channel_sum(**p) > 30)
            .count();
        eprintln!(
            "rotation smoke skinned vs baked rotated: max_diff={skin_match_diff} differing={skin_match_differing} bright={bright_pixels}"
        );
        assert!(
            skin_match_diff <= 3,
            "rotated GPU skinning diverged from the rotated CPU LBS reference: max channel diff {skin_match_diff} ({skin_match_differing} px)"
        );
        assert!(
            bright_pixels > 50,
            "rotated skinned model did not render visibly"
        );
        let (skin_pose_diff, skin_pose_differing) = pixel_diff(&skinned_plain, &skinned_rotated);
        eprintln!(
            "rotation smoke skinned unrotated vs rotated: max_diff={skin_pose_diff} differing={skin_pose_differing}"
        );
        assert!(
            skin_pose_differing > 20,
            "rotating the skinned model changed too few pixels: {skin_pose_differing}"
        );

        let skin_depths_plain = rig.read_csm_depths(&skin_frame(10, None), [0.0; 3], 0.5);
        let skin_depths_rotated = rig.read_csm_depths(&skin_frame(10, Some(q_z90)), [0.0; 3], 0.5);
        for (label, depths) in [
            ("skinned unrotated", &skin_depths_plain),
            ("skinned rotated", &skin_depths_rotated),
        ] {
            let covered = depths[0].iter().filter(|value| **value < 0.999).count();
            eprintln!("rotation smoke {label} cascade-0 covered texels: {covered}");
            assert!(
                covered > 0,
                "{label} model did not rasterise into cascade 0"
            );
        }
        let skin_depth_differing = skin_depths_plain[0]
            .iter()
            .zip(&skin_depths_rotated[0])
            .filter(|(a, b)| (*a - *b).abs() > 1.0e-4)
            .count();
        eprintln!(
            "rotation smoke skinned cascade-0 depth texels differing with rotation: {skin_depth_differing}"
        );
        assert!(
            skin_depth_differing > 0,
            "shadow pass ignored the skinned model rotation"
        );
        let skinned_shadowed =
            rig.render(&skin_frame(10, Some(q_z90)), [0.0; 3], true, neutral, 0.5);
        assert_eq!(skinned_shadowed.len(), (size * size * 4) as usize);
    }
}
