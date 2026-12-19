//! CPU-side Liquid Glass model for LSSMJ.
//!
//! This crate has no renderer dependency: it describes a stack of glass
//! panels as independent, clamped effect layers ([`BlurLayer`], [`LensLayer`],
//! [`TintLayer`], [`RimLayer`], [`ShadowLayer`], [`SurfaceLayer`]), bundles
//! them into a [`GlassStyle`], applies presets ([`GlassPresetId`]) and
//! accessibility/quality overrides ([`GlassAccessibility`], [`GlassQuality`]),
//! and packs every panel into a flat [`PackedGlassSurface`] that the GPU glass
//! pass uploads as vertex attributes.
//!
//! Coordinates are physical pixels with a top-left origin. Colours are linear
//! RGBA in `0..=1` (the glass shader works in display-linear space before the
//! sRGB surface encode). Non-finite inputs never reach the GPU: every layer has
//! a `clamped`/packing path that falls back to defaults and bounds each value.

#![forbid(unsafe_code)]
#![deny(missing_docs)]

pub mod motion;

pub use motion::{
    MotionCurve, MotionEngine, MotionMode, MotionPresetId, MotionSpec, SPRING_SUBSTEP_S,
    SpringState, ease, sample_motion, sample_motion_with,
};

/// Blurred-backdrop layer: how much of the background is softened and graded.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct BlurLayer {
    /// Whether the backdrop is blurred. When off, the sharp backdrop is used.
    pub enabled: bool,
    /// Blur radius in physical pixels (`0..=120`, default 26).
    pub radius_px: f32,
    /// Preferred number of blur pyramid levels (`1..=4`, default 3).
    pub quality: u8,
    /// Saturation multiplier applied to the blurred backdrop (`0..=2`, default 1.0).
    pub saturation: f32,
    /// Additive brightness offset in display-linear units (`-0.5..=0.5`, default 0.0).
    pub brightness: f32,
    /// Contrast multiplier around mid-grey (`0.5..=1.5`, default 1.0).
    pub contrast: f32,
}

impl BlurLayer {
    /// Returns the layer with every field bounded and non-finite values
    /// replaced by defaults.
    pub fn clamped(self) -> Self {
        let fallback = Self::default();
        Self {
            enabled: self.enabled,
            radius_px: clamp_or(self.radius_px, 0.0, 120.0, fallback.radius_px),
            quality: self.quality.clamp(1, 4),
            saturation: clamp_or(self.saturation, 0.0, 2.0, fallback.saturation),
            brightness: clamp_or(self.brightness, -0.5, 0.5, fallback.brightness),
            contrast: clamp_or(self.contrast, 0.5, 1.5, fallback.contrast),
        }
    }
}

impl Default for BlurLayer {
    fn default() -> Self {
        Self {
            enabled: true,
            radius_px: 16.0,
            quality: 3,
            saturation: 1.15,
            brightness: 0.0,
            contrast: 1.0,
        }
    }
}

/// Refractive lens layer: edge bevel bending plus chromatic dispersion.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct LensLayer {
    /// Whether edge refraction is applied.
    pub enabled: bool,
    /// Width of the refracting bevel band in pixels (`0..=64`, default 26).
    pub bevel_px: f32,
    /// Overall refraction displacement strength (`0..=1`, default 0.65).
    pub thickness: f32,
    /// Index of refraction (`1.0..=2.0`, default 1.45); `1.0` does not bend.
    pub ior: f32,
    /// RGB channel separation at the bevel in pixels (`0..=8`, default 1.4).
    pub dispersion_px: f32,
    /// Falloff exponent from the rim inward (`0.5..=4.0`, default 2.0).
    pub falloff: f32,
}

impl LensLayer {
    /// Returns the layer with every field bounded and non-finite values
    /// replaced by defaults.
    pub fn clamped(self) -> Self {
        let fallback = Self::default();
        Self {
            enabled: self.enabled,
            bevel_px: clamp_or(self.bevel_px, 0.0, 64.0, fallback.bevel_px),
            thickness: clamp_or(self.thickness, 0.0, 1.0, fallback.thickness),
            ior: clamp_or(self.ior, 1.0, 2.0, fallback.ior),
            dispersion_px: clamp_or(self.dispersion_px, 0.0, 8.0, fallback.dispersion_px),
            falloff: clamp_or(self.falloff, 0.5, 4.0, fallback.falloff),
        }
    }
}

impl Default for LensLayer {
    fn default() -> Self {
        Self {
            enabled: true,
            bevel_px: 22.0,
            thickness: 0.45,
            ior: 1.42,
            dispersion_px: 0.0,
            falloff: 2.2,
        }
    }
}

/// Body tint layer: colour mixed over the (blurred) backdrop plus luminance
/// adaptation to keep text legible over bright or dark content.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TintLayer {
    /// Whether the body tint is mixed in.
    pub enabled: bool,
    /// Linear RGBA tint colour (default `[0.045, 0.05, 0.065, 0.72]`).
    pub color: [f32; 4],
    /// How strongly the tint replaces the backdrop (`0..=1`, default 0.5).
    pub tint_strength: f32,
    /// Luminance-adaptive darkening/lightening (`0..=1`, default 0.25).
    pub luminance_adapt: f32,
}

impl TintLayer {
    /// Returns the layer with every field bounded and non-finite values
    /// replaced by defaults.
    pub fn clamped(self) -> Self {
        let fallback = Self::default();
        Self {
            enabled: self.enabled,
            color: clamp_color(self.color, fallback.color),
            tint_strength: clamp_or(self.tint_strength, 0.0, 1.0, fallback.tint_strength),
            luminance_adapt: clamp_or(self.luminance_adapt, 0.0, 1.0, fallback.luminance_adapt),
        }
    }
}

impl Default for TintLayer {
    fn default() -> Self {
        Self {
            enabled: true,
            color: [0.045, 0.05, 0.065, 0.72],
            tint_strength: 0.5,
            luminance_adapt: 0.25,
        }
    }
}

/// Rim and specular layer: directional liquid edge highlight, top line and
/// inner glow.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct RimLayer {
    /// Whether the rim highlight is drawn.
    pub enabled: bool,
    /// Rim band width in pixels (`0..=12`, default 1.2).
    pub width_px: f32,
    /// Linear RGBA rim colour (default `[0.82, 0.89, 1.0, 0.9]`).
    pub color: [f32; 4],
    /// Rim intensity multiplier (`0..=2.5`, default 0.85).
    pub intensity: f32,
    /// Screen-space light angle in degrees (`0..360`, default 225 = top-left).
    pub light_deg: f32,
    /// Specular lobe sharpness (`0.2..=8.0`, default 2.4; higher is tighter).
    pub sharpness: f32,
    /// Soft glow bleeding inward from the rim (`0..=1`, default 0.16).
    pub inner_glow: f32,
    /// Strength of the bright top-edge specular line (`0..=1`, default 0.55).
    pub top_line: f32,
}

impl RimLayer {
    /// Returns the layer with every field bounded and non-finite values
    /// replaced by defaults.
    pub fn clamped(self) -> Self {
        let fallback = Self::default();
        let light_deg = if self.light_deg.is_finite() {
            self.light_deg.rem_euclid(360.0)
        } else {
            fallback.light_deg
        };
        Self {
            enabled: self.enabled,
            width_px: clamp_or(self.width_px, 0.0, 12.0, fallback.width_px),
            color: clamp_color(self.color, fallback.color),
            intensity: clamp_or(self.intensity, 0.0, 2.5, fallback.intensity),
            light_deg,
            sharpness: clamp_or(self.sharpness, 0.2, 8.0, fallback.sharpness),
            inner_glow: clamp_or(self.inner_glow, 0.0, 1.0, fallback.inner_glow),
            top_line: clamp_or(self.top_line, 0.0, 1.0, fallback.top_line),
        }
    }
}

impl Default for RimLayer {
    fn default() -> Self {
        Self {
            enabled: true,
            width_px: 1.2,
            color: [0.82, 0.89, 1.0, 0.9],
            intensity: 0.85,
            light_deg: 225.0,
            sharpness: 2.4,
            inner_glow: 0.16,
            top_line: 0.55,
        }
    }
}

/// Drop-shadow layer: ambient and directional key shadows underneath a panel.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ShadowLayer {
    /// Whether the shadow is drawn.
    pub enabled: bool,
    /// Horizontal key-shadow offset in pixels (`-64..=64`, default 0).
    pub offset_x: f32,
    /// Vertical key-shadow offset in pixels (`-64..=64`, default 10).
    pub offset_y: f32,
    /// Shadow softness in pixels (`0..=96`, default 24).
    pub blur_px: f32,
    /// Expands the shadow silhouette in pixels (`0..=48`, default 0).
    pub spread_px: f32,
    /// Opacity of the centered ambient shadow (`0..=1`, default 0.28).
    pub ambient: f32,
    /// Opacity of the offset key shadow (`0..=1`, default 0.42).
    pub key: f32,
}

impl ShadowLayer {
    /// Returns the layer with every field bounded and non-finite values
    /// replaced by defaults.
    pub fn clamped(self) -> Self {
        let fallback = Self::default();
        Self {
            enabled: self.enabled,
            offset_x: clamp_or(self.offset_x, -64.0, 64.0, fallback.offset_x),
            offset_y: clamp_or(self.offset_y, -64.0, 64.0, fallback.offset_y),
            blur_px: clamp_or(self.blur_px, 0.0, 96.0, fallback.blur_px),
            spread_px: clamp_or(self.spread_px, 0.0, 48.0, fallback.spread_px),
            ambient: clamp_or(self.ambient, 0.0, 1.0, fallback.ambient),
            key: clamp_or(self.key, 0.0, 1.0, fallback.key),
        }
    }
}

impl Default for ShadowLayer {
    fn default() -> Self {
        Self {
            enabled: true,
            offset_x: 0.0,
            offset_y: 10.0,
            blur_px: 24.0,
            spread_px: 0.0,
            ambient: 0.28,
            key: 0.42,
        }
    }
}

/// Surface detail layer: deterministic grain and dither.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SurfaceLayer {
    /// Whether grain and dither are applied (off by default: clean glass).
    pub enabled: bool,
    /// Grain amplitude in display-linear luminance (`0..=0.15`, default 0.0).
    pub grain: f32,
    /// Output dither strength (`0..=1`, default 0.0).
    pub dither: f32,
}

impl SurfaceLayer {
    /// Returns the layer with every field bounded and non-finite values
    /// replaced by defaults.
    pub fn clamped(self) -> Self {
        let fallback = Self::default();
        Self {
            enabled: self.enabled,
            grain: clamp_or(self.grain, 0.0, 0.15, fallback.grain),
            dither: clamp_or(self.dither, 0.0, 1.0, fallback.dither),
        }
    }
}

impl Default for SurfaceLayer {
    fn default() -> Self {
        Self {
            enabled: false,
            grain: 0.0,
            dither: 0.0,
        }
    }
}

/// Complete glass style: panel shape plus the six independently editable
/// effect layers.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct GlassStyle {
    /// Corner radius in pixels (`0..=96`, default 22), further limited per
    /// surface to half the smaller panel side.
    pub corner_radius_px: f32,
    /// Optional blend from rounded rectangle (`0`, default) to
    /// superellipse/squircle (`1`) (`0..=1`). Clean Apple-like glass keeps this
    /// at 0 so panels are plain rounded rectangles.
    pub squircle: f32,
    /// Overall panel body opacity (`0..=1`, default 0.86). Lower values let
    /// the sharp backdrop show through.
    pub opacity: f32,
    /// Blurred-backdrop layer.
    pub blur: BlurLayer,
    /// Refractive lens layer.
    pub lens: LensLayer,
    /// Body tint layer.
    pub tint: TintLayer,
    /// Rim/specular layer.
    pub rim: RimLayer,
    /// Drop-shadow layer.
    pub shadow: ShadowLayer,
    /// Surface grain/dither layer.
    pub surface: SurfaceLayer,
}

impl GlassStyle {
    /// Returns the style built from a preset.
    pub fn preset(preset: GlassPresetId) -> Self {
        preset.style()
    }

    /// Returns the style with every field bounded and non-finite values
    /// replaced by defaults.
    pub fn clamped(self) -> Self {
        let fallback = GlassStyle {
            corner_radius_px: 22.0,
            squircle: 0.0,
            opacity: 0.86,
            blur: BlurLayer::default(),
            lens: LensLayer::default(),
            tint: TintLayer::default(),
            rim: RimLayer::default(),
            shadow: ShadowLayer::default(),
            surface: SurfaceLayer::default(),
        };
        Self {
            corner_radius_px: clamp_or(self.corner_radius_px, 0.0, 96.0, fallback.corner_radius_px),
            squircle: clamp_or(self.squircle, 0.0, 1.0, fallback.squircle),
            opacity: clamp_or(self.opacity, 0.0, 1.0, fallback.opacity),
            blur: self.blur.clamped(),
            lens: self.lens.clamped(),
            tint: self.tint.clamped(),
            rim: self.rim.clamped(),
            shadow: self.shadow.clamped(),
            surface: self.surface.clamped(),
        }
    }
}

impl Default for GlassStyle {
    fn default() -> Self {
        GlassPresetId::Regular.style()
    }
}

/// Built-in Liquid Glass UI materials. They are original parameter sets
/// inspired by system glass materials: clean rounded rectangles, smooth
/// frosted backdrop, subtle edge refraction and a crisp rim, with no grain or
/// chromatic noise by default. Every layer stays editable afterwards.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum GlassPresetId {
    /// Standard dark smoked glass: balanced blur, subtle lensing and rim (default).
    Regular,
    /// Clear glass: thinner tint and lighter blur so the backdrop reads sharply.
    Clear,
    /// Tinted glass: deeper colored body for stronger separation from content.
    Tinted,
    /// High-contrast dark body for strict readability and accessibility.
    HighContrast,
}

impl GlassPresetId {
    /// All materials in showcase order.
    pub const ALL: [GlassPresetId; 4] =
        [Self::Regular, Self::Clear, Self::Tinted, Self::HighContrast];

    /// Stable English display label.
    pub fn label(self) -> &'static str {
        match self {
            Self::Regular => "Regular",
            Self::Clear => "Clear",
            Self::Tinted => "Tinted",
            Self::HighContrast => "High Contrast",
        }
    }

    /// Returns the material's clamped style.
    pub fn style(self) -> GlassStyle {
        let regular = GlassStyle {
            corner_radius_px: 22.0,
            squircle: 0.0,
            opacity: 0.86,
            blur: BlurLayer::default(),
            lens: LensLayer::default(),
            tint: TintLayer::default(),
            rim: RimLayer::default(),
            shadow: ShadowLayer::default(),
            surface: SurfaceLayer::default(),
        };
        let style = match self {
            Self::Regular => regular,
            Self::Clear => GlassStyle {
                corner_radius_px: 24.0,
                squircle: 0.0,
                opacity: 0.74,
                blur: BlurLayer {
                    enabled: true,
                    radius_px: 10.0,
                    quality: 2,
                    saturation: 1.1,
                    brightness: 0.0,
                    contrast: 1.0,
                },
                lens: LensLayer {
                    enabled: true,
                    bevel_px: 18.0,
                    thickness: 0.35,
                    ior: 1.38,
                    dispersion_px: 0.0,
                    falloff: 2.2,
                },
                tint: TintLayer {
                    enabled: true,
                    color: [0.04, 0.045, 0.06, 0.5],
                    tint_strength: 0.24,
                    luminance_adapt: 0.15,
                },
                rim: RimLayer {
                    enabled: true,
                    width_px: 1.1,
                    color: [0.88, 0.92, 1.0, 0.85],
                    intensity: 0.72,
                    light_deg: 225.0,
                    sharpness: 2.2,
                    inner_glow: 0.12,
                    top_line: 0.5,
                },
                shadow: ShadowLayer {
                    enabled: true,
                    offset_x: 0.0,
                    offset_y: 8.0,
                    blur_px: 20.0,
                    spread_px: 0.0,
                    ambient: 0.2,
                    key: 0.32,
                },
                surface: SurfaceLayer::default(),
            },
            Self::Tinted => GlassStyle {
                corner_radius_px: 22.0,
                squircle: 0.0,
                opacity: 0.9,
                blur: BlurLayer {
                    enabled: true,
                    radius_px: 20.0,
                    quality: 3,
                    saturation: 1.2,
                    brightness: 0.0,
                    contrast: 1.03,
                },
                lens: LensLayer {
                    enabled: true,
                    bevel_px: 24.0,
                    thickness: 0.5,
                    ior: 1.44,
                    dispersion_px: 0.0,
                    falloff: 2.2,
                },
                tint: TintLayer {
                    enabled: true,
                    color: [0.05, 0.07, 0.14, 0.82],
                    tint_strength: 0.58,
                    luminance_adapt: 0.25,
                },
                rim: RimLayer {
                    enabled: true,
                    width_px: 1.3,
                    color: [0.72, 0.82, 1.0, 0.9],
                    intensity: 0.95,
                    light_deg: 225.0,
                    sharpness: 2.4,
                    inner_glow: 0.18,
                    top_line: 0.6,
                },
                shadow: ShadowLayer::default(),
                surface: SurfaceLayer::default(),
            },
            Self::HighContrast => GlassStyle {
                corner_radius_px: 18.0,
                squircle: 0.0,
                opacity: 0.98,
                blur: BlurLayer {
                    enabled: true,
                    radius_px: 12.0,
                    quality: 2,
                    saturation: 1.05,
                    brightness: 0.0,
                    contrast: 1.05,
                },
                lens: LensLayer {
                    enabled: true,
                    bevel_px: 10.0,
                    thickness: 0.15,
                    ior: 1.2,
                    dispersion_px: 0.0,
                    falloff: 2.2,
                },
                tint: TintLayer {
                    enabled: true,
                    color: [0.025, 0.03, 0.04, 0.95],
                    tint_strength: 0.9,
                    luminance_adapt: 0.05,
                },
                rim: RimLayer {
                    enabled: true,
                    width_px: 1.6,
                    color: [1.0, 1.0, 1.0, 1.0],
                    intensity: 1.25,
                    light_deg: 225.0,
                    sharpness: 1.8,
                    inner_glow: 0.08,
                    top_line: 0.7,
                },
                shadow: ShadowLayer {
                    enabled: true,
                    offset_x: 0.0,
                    offset_y: 12.0,
                    blur_px: 26.0,
                    spread_px: 0.0,
                    ambient: 0.4,
                    key: 0.55,
                },
                surface: SurfaceLayer::default(),
            },
        };
        style.clamped()
    }
}

/// Accessibility overrides applied at packing time without touching the
/// editable style.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct GlassAccessibility {
    /// Replaces translucent glass with an opaque dark body (no backdrop
    /// sampling or refraction).
    pub reduce_transparency: bool,
    /// Strengthens the rim and body tint for readability.
    pub increase_contrast: bool,
    /// Reduced-motion override: glass packing has no animation of its own,
    /// so this is consumed by UI/motion layers such as [`MotionEngine`], and
    /// is still stored in [`GlassCanvas`] state for hosts.
    pub reduce_motion: bool,
}

/// Quality tier. Lower tiers clamp expensive effects (blur radius, dispersion,
/// dither, blur pyramid levels).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum GlassQuality {
    /// Small blur radius, no dispersion, no dither, at most 2 blur levels.
    Low,
    /// Medium blur radius, reduced dispersion, at most 3 blur levels.
    Medium,
    /// Full effects, all 4 blur levels (default).
    #[default]
    High,
    /// Same packed budget as `High`; reserved for future supersampling.
    Ultra,
}

impl GlassQuality {
    /// Stable English label.
    pub fn label(self) -> &'static str {
        match self {
            Self::Low => "Low",
            Self::Medium => "Medium",
            Self::High => "High",
            Self::Ultra => "Ultra",
        }
    }

    /// Encoded quality level (`0..=3`) stored in the packed flags.
    pub fn level(self) -> u8 {
        match self {
            Self::Low => 0,
            Self::Medium => 1,
            Self::High => 2,
            Self::Ultra => 3,
        }
    }

    /// Highest blur pyramid level (`1..=4`) the shader may sample.
    pub fn max_blur_level(self) -> u8 {
        match self {
            Self::Low => 2,
            Self::Medium => 3,
            Self::High | Self::Ultra => 4,
        }
    }
}

/// One glass panel to be drawn by the glass pass.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct GlassSurface {
    /// Caller-owned stable identifier (for tests/diagnostics).
    pub id: u64,
    /// Panel rectangle `[x, y, width, height]` in physical pixels, top-left
    /// origin.
    pub rect_px: [f32; 4],
    /// Complete editable style for this panel.
    pub style: GlassStyle,
    /// Draw order key: lower `z` draws first, equal `z` keeps insertion order.
    pub z: i32,
}

/// Flat GPU-facing panel data (11 `vec4`s including `rect`).
///
/// Field layout matches the `glass.wgsl` vertex attributes: the renderer
/// expands `rect` into a quad with a shadow margin and copies every field to
/// each of the six vertices. Flag bits in `shape[3]`:
///
/// * bit 0: opaque body (accessibility reduce transparency; no backdrop reads)
/// * bit 1: increased contrast
/// * bit 2: blur layer enabled
/// * bit 3: lens layer enabled
/// * bit 4: tint layer enabled
/// * bit 5: rim layer enabled
/// * bit 6: shadow layer enabled
/// * bit 7: surface detail enabled
/// * bits 8..=9: quality level (`GlassQuality::level`)
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PackedGlassSurface {
    /// `[center_x, center_y, half_width, half_height]` in pixels.
    pub rect: [f32; 4],
    /// `[corner_radius_px, squircle, opacity, flags]`.
    pub shape: [f32; 4],
    /// `[radius_px, saturation, brightness, contrast]`.
    pub blur: [f32; 4],
    /// `[bevel_px, thickness, ior, dispersion_px]`.
    pub lens: [f32; 4],
    /// `[falloff, luminance_adapt, tint_strength, top_line]`.
    pub lens2: [f32; 4],
    /// Linear RGBA tint colour.
    pub tint: [f32; 4],
    /// `[width_px, intensity, light_angle_rad, sharpness]`.
    pub rim: [f32; 4],
    /// `[r, g, b, inner_glow]`.
    pub rim_color: [f32; 4],
    /// `[offset_x, offset_y, blur_px, spread_px]`.
    pub shadow: [f32; 4],
    /// `[ambient, key, shadow_enabled, 0]`.
    pub shadow2: [f32; 4],
    /// `[grain, dither, 0, 0]`.
    pub surface: [f32; 4],
}

impl PackedGlassSurface {
    /// All `vec4` fields in vertex-attribute order (after the vertex
    /// position): `rect, shape, blur, lens, lens2, tint, rim, rim_color,
    /// shadow, shadow2, surface`.
    pub fn attributes(&self) -> [[f32; 4]; 11] {
        [
            self.rect,
            self.shape,
            self.blur,
            self.lens,
            self.lens2,
            self.tint,
            self.rim,
            self.rim_color,
            self.shadow,
            self.shadow2,
            self.surface,
        ]
    }

    /// Decoded flag bits from `shape[3]`.
    pub fn flags(&self) -> u32 {
        self.shape[3].max(0.0) as u32
    }

    /// Whether the opaque (reduce transparency) fallback is set.
    pub fn is_opaque(&self) -> bool {
        self.flags() & 1 != 0
    }

    /// Whether the shadow layer is enabled.
    pub fn has_shadow(&self) -> bool {
        self.flags() & 64 != 0
    }

    /// Extra quad margin in pixels needed to contain shadow and antialiasing.
    pub fn shadow_margin_px(&self) -> f32 {
        if !self.has_shadow() {
            return 2.0;
        }
        let offset = self.shadow[0].abs().max(self.shadow[1].abs());
        (self.shadow[2] * 1.6 + self.shadow[3].abs() + offset + 4.0).min(160.0)
    }
}

/// A CPU-side frame of glass panels for one viewport size.
#[derive(Clone, Debug, PartialEq)]
pub struct GlassCanvas {
    width: u32,
    height: u32,
    surfaces: Vec<GlassSurface>,
    quality: GlassQuality,
    accessibility: GlassAccessibility,
    revision: u64,
}

impl GlassCanvas {
    /// Creates an empty canvas for a viewport in physical pixels.
    pub fn new(width: u32, height: u32) -> Self {
        Self {
            width,
            height,
            surfaces: Vec::new(),
            quality: GlassQuality::default(),
            accessibility: GlassAccessibility::default(),
            revision: 1,
        }
    }

    /// Resizes the canvas; a changed size clears nothing but is observable by
    /// the renderer through [`GlassCanvas::width`]/[`GlassCanvas::height`].
    pub fn resize(&mut self, width: u32, height: u32) {
        if self.width != width || self.height != height {
            self.width = width;
            self.height = height;
            self.revision = self.revision.wrapping_add(1);
        }
    }

    /// Removes every panel and bumps the revision.
    pub fn clear(&mut self) {
        self.surfaces.clear();
        self.revision = self.revision.wrapping_add(1);
    }

    /// Appends one panel. Use [`GlassCanvas::clear`] at the start of a frame.
    pub fn push(&mut self, surface: GlassSurface) {
        self.surfaces.push(surface);
        self.revision = self.revision.wrapping_add(1);
    }

    /// Viewport width in pixels.
    pub fn width(&self) -> u32 {
        self.width
    }

    /// Viewport height in pixels.
    pub fn height(&self) -> u32 {
        self.height
    }

    /// Panels in insertion order.
    pub fn surfaces(&self) -> &[GlassSurface] {
        &self.surfaces
    }

    /// Active quality tier.
    pub fn quality(&self) -> GlassQuality {
        self.quality
    }

    /// Sets the quality tier applied when packing.
    pub fn set_quality(&mut self, quality: GlassQuality) {
        if self.quality != quality {
            self.quality = quality;
            self.revision = self.revision.wrapping_add(1);
        }
    }

    /// Active accessibility overrides.
    pub fn accessibility(&self) -> GlassAccessibility {
        self.accessibility
    }

    /// Sets the accessibility overrides applied when packing.
    pub fn set_accessibility(&mut self, accessibility: GlassAccessibility) {
        if self.accessibility != accessibility {
            self.accessibility = accessibility;
            self.revision = self.revision.wrapping_add(1);
        }
    }

    /// Monotonic revision bumped by mutations.
    pub fn revision(&self) -> u64 {
        self.revision
    }

    /// Packs every valid panel (finite, positive-size rectangle) sorted by
    /// ascending `z` with stable insertion order for ties.
    pub fn packed(&self) -> Vec<PackedGlassSurface> {
        let mut ordered: Vec<&GlassSurface> = self.surfaces.iter().collect();
        ordered.sort_by_key(|surface| surface.z);
        ordered
            .into_iter()
            .filter_map(|surface| pack_surface(surface, self.accessibility, self.quality))
            .collect()
    }
}

/// Packs one panel into GPU-facing data, applying bounds, accessibility
/// overrides and quality clamps. Returns `None` for non-finite or non-positive
/// rectangles.
pub fn pack_surface(
    surface: &GlassSurface,
    accessibility: GlassAccessibility,
    quality: GlassQuality,
) -> Option<PackedGlassSurface> {
    let [x, y, width, height] = surface.rect_px;
    if !x.is_finite() || !y.is_finite() || !width.is_finite() || !height.is_finite() {
        return None;
    }
    if width <= 0.0 || height <= 0.0 {
        return None;
    }
    let x = x.clamp(-100_000.0, 100_000.0);
    let y = y.clamp(-100_000.0, 100_000.0);
    let width = width.clamp(1.0, 16_384.0);
    let height = height.clamp(1.0, 16_384.0);
    let half = [width * 0.5, height * 0.5];

    let mut style = surface.style.clamped();

    if accessibility.reduce_transparency {
        style.opacity = 1.0;
        style.lens.enabled = false;
        style.blur.enabled = false;
        style.tint.enabled = true;
        let [r, g, b, _] = style.tint.color;
        style.tint.color = [r * 0.42 + 0.018, g * 0.42 + 0.022, b * 0.42 + 0.028, 1.0];
        style.tint.tint_strength = 1.0;
        style.tint.luminance_adapt = 0.0;
    }
    if accessibility.increase_contrast {
        style.tint.enabled = true;
        style.tint.tint_strength = style.tint.tint_strength.max(0.8);
        style.tint.color[3] = style.tint.color[3].max(0.85);
        style.rim.intensity = (style.rim.intensity * 1.3).min(2.5);
    }
    match quality {
        GlassQuality::Low => {
            style.blur.radius_px = style.blur.radius_px.min(10.0);
            style.lens.dispersion_px = 0.0;
            style.surface.grain = style.surface.grain.min(0.02);
            style.surface.dither = 0.0;
        }
        GlassQuality::Medium => {
            style.blur.radius_px = style.blur.radius_px.min(36.0);
            style.lens.dispersion_px = style.lens.dispersion_px.min(0.8);
        }
        GlassQuality::High | GlassQuality::Ultra => {}
    }

    let mut flags = 0u32;
    if accessibility.reduce_transparency {
        flags |= 1;
    }
    if accessibility.increase_contrast {
        flags |= 2;
    }
    if style.blur.enabled {
        flags |= 4;
    }
    if style.lens.enabled {
        flags |= 8;
    }
    if style.tint.enabled {
        flags |= 16;
    }
    if style.rim.enabled {
        flags |= 32;
    }
    if style.shadow.enabled {
        flags |= 64;
    }
    if style.surface.enabled {
        flags |= 128;
    }
    flags |= u32::from(quality.level()) << 8;

    let corner_radius = style.corner_radius_px.min(half[0].min(half[1]));
    let (ambient, key) = if style.shadow.enabled {
        (style.shadow.ambient, style.shadow.key)
    } else {
        (0.0, 0.0)
    };
    let blur_radius = if style.blur.enabled {
        style.blur.radius_px
    } else {
        0.0
    };
    let (grain, dither) = if style.surface.enabled {
        (style.surface.grain, style.surface.dither)
    } else {
        (0.0, 0.0)
    };
    let top_line = if style.rim.enabled {
        style.rim.top_line
    } else {
        0.0
    };

    Some(PackedGlassSurface {
        rect: [x + half[0], y + half[1], half[0], half[1]],
        shape: [corner_radius, style.squircle, style.opacity, flags as f32],
        blur: [
            blur_radius,
            style.blur.saturation,
            style.blur.brightness,
            style.blur.contrast,
        ],
        lens: [
            style.lens.bevel_px,
            style.lens.thickness,
            style.lens.ior,
            style.lens.dispersion_px,
        ],
        lens2: [
            style.lens.falloff,
            style.tint.luminance_adapt,
            style.tint.tint_strength,
            top_line,
        ],
        tint: style.tint.color,
        rim: [
            style.rim.width_px,
            style.rim.intensity,
            style.rim.light_deg.to_radians(),
            style.rim.sharpness,
        ],
        rim_color: [
            style.rim.color[0],
            style.rim.color[1],
            style.rim.color[2],
            style.rim.inner_glow,
        ],
        shadow: [
            style.shadow.offset_x,
            style.shadow.offset_y,
            style.shadow.blur_px,
            style.shadow.spread_px,
        ],
        shadow2: [
            ambient,
            key,
            if style.shadow.enabled { 1.0 } else { 0.0 },
            0.0,
        ],
        surface: [grain, dither, 0.0, 0.0],
    })
}

/// Stable FNV-1a 64-bit digest over packed panel data, for frame hashing.
pub fn packed_digest(packed: &[PackedGlassSurface]) -> u64 {
    let mut state: u64 = 0xcbf2_9ce4_8422_2325;
    let mix_u32 = |state: &mut u64, value: u32| {
        for byte in value.to_le_bytes() {
            *state ^= u64::from(byte);
            *state = state.wrapping_mul(0x0000_0100_0000_01b3);
        }
    };
    let mix_f32 = |state: &mut u64, value: f32| {
        for byte in value.to_bits().to_le_bytes() {
            *state ^= u64::from(byte);
            *state = state.wrapping_mul(0x0000_0100_0000_01b3);
        }
    };
    mix_u32(&mut state, packed.len() as u32);
    for surface in packed {
        for attribute in surface.attributes() {
            for value in attribute {
                mix_f32(&mut state, value);
            }
        }
    }
    state
}

fn clamp_or(value: f32, min: f32, max: f32, fallback: f32) -> f32 {
    if value.is_finite() {
        value.clamp(min, max)
    } else {
        fallback
    }
}

fn clamp_color(color: [f32; 4], fallback: [f32; 4]) -> [f32; 4] {
    [
        clamp_or(color[0], 0.0, 1.0, fallback[0]),
        clamp_or(color[1], 0.0, 1.0, fallback[1]),
        clamp_or(color[2], 0.0, 1.0, fallback[2]),
        clamp_or(color[3], 0.0, 1.0, fallback[3]),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    fn surface(rect: [f32; 4], z: i32) -> GlassSurface {
        GlassSurface {
            id: 7,
            rect_px: rect,
            style: GlassStyle::default(),
            z,
        }
    }

    #[test]
    fn presets_are_clamped_and_distinct() {
        let mut radii = Vec::new();
        for preset in GlassPresetId::ALL {
            let style = preset.style();
            assert_eq!(style, style.clamped(), "{preset:?} style already clamped");
            radii.push((
                style.blur.radius_px.to_bits(),
                style.tint.color[0].to_bits(),
                style.lens.dispersion_px.to_bits(),
                style.opacity.to_bits(),
            ));
            assert!(!preset.label().is_empty());
        }
        for (i, a) in radii.iter().enumerate() {
            for b in &radii[i + 1..] {
                assert_ne!(a, b, "presets should not share identical key values");
            }
        }
        for quality in [
            GlassQuality::Low,
            GlassQuality::Medium,
            GlassQuality::High,
            GlassQuality::Ultra,
        ] {
            assert!(!quality.label().is_empty());
            assert!(quality.max_blur_level() <= 4);
        }
    }

    #[test]
    fn layer_clamping_replaces_non_finite_and_bounds_values() {
        let style = GlassStyle {
            corner_radius_px: f32::NAN,
            squircle: 9.0,
            opacity: -2.0,
            blur: BlurLayer {
                radius_px: f32::INFINITY,
                quality: 99,
                saturation: 9.0,
                brightness: -9.0,
                contrast: f32::NAN,
                ..BlurLayer::default()
            },
            lens: LensLayer {
                bevel_px: -4.0,
                thickness: 9.0,
                ior: 0.1,
                dispersion_px: 100.0,
                falloff: 0.0,
                ..LensLayer::default()
            },
            tint: TintLayer {
                color: [2.0, f32::NAN, -1.0, 5.0],
                tint_strength: f32::NAN,
                luminance_adapt: 7.0,
                ..TintLayer::default()
            },
            rim: RimLayer {
                width_px: 99.0,
                color: [f32::NAN, 0.5, 2.0, -1.0],
                intensity: 99.0,
                light_deg: -90.0,
                sharpness: 0.0,
                inner_glow: 3.0,
                top_line: -1.0,
                ..RimLayer::default()
            },
            shadow: ShadowLayer {
                offset_x: -999.0,
                offset_y: 999.0,
                blur_px: f32::NAN,
                spread_px: 999.0,
                ambient: -1.0,
                key: 2.0,
                ..ShadowLayer::default()
            },
            surface: SurfaceLayer {
                grain: 99.0,
                dither: f32::NAN,
                ..SurfaceLayer::default()
            },
        }
        .clamped();
        assert_eq!(
            style.corner_radius_px,
            GlassStyle::default().corner_radius_px
        );
        assert_eq!(style.squircle, 1.0);
        assert_eq!(style.opacity, 0.0);
        assert_eq!(style.blur.radius_px, BlurLayer::default().radius_px);
        assert_eq!(style.blur.quality, 4);
        assert_eq!(style.blur.saturation, 2.0);
        assert_eq!(style.blur.brightness, -0.5);
        assert_eq!(style.blur.contrast, BlurLayer::default().contrast);
        assert_eq!(style.lens.bevel_px, 0.0);
        assert_eq!(style.lens.thickness, 1.0);
        assert_eq!(style.lens.ior, 1.0);
        assert_eq!(style.lens.dispersion_px, 8.0);
        assert_eq!(style.lens.falloff, 0.5);
        assert_eq!(
            style.tint.color,
            [1.0, TintLayer::default().color[1], 0.0, 1.0]
        );
        assert_eq!(style.tint.tint_strength, TintLayer::default().tint_strength);
        assert_eq!(style.tint.luminance_adapt, 1.0);
        assert_eq!(style.rim.width_px, 12.0);
        assert_eq!(
            style.rim.color,
            [RimLayer::default().color[0], 0.5, 1.0, 0.0]
        );
        assert_eq!(style.rim.intensity, 2.5);
        assert_eq!(style.rim.light_deg, 270.0);
        assert_eq!(style.rim.sharpness, 0.2);
        assert_eq!(style.rim.inner_glow, 1.0);
        assert_eq!(style.rim.top_line, 0.0);
        assert_eq!(style.shadow.offset_x, -64.0);
        assert_eq!(style.shadow.offset_y, 64.0);
        assert_eq!(style.shadow.blur_px, ShadowLayer::default().blur_px);
        assert_eq!(style.shadow.spread_px, 48.0);
        assert_eq!(style.shadow.ambient, 0.0);
        assert_eq!(style.shadow.key, 1.0);
        assert_eq!(style.surface.grain, 0.15);
        assert_eq!(style.surface.dither, SurfaceLayer::default().dither);
    }

    #[test]
    fn pack_surface_projects_rect_and_shape() {
        let mut s = surface([10.0, 20.0, 300.0, 120.0], 0);
        s.style.corner_radius_px = 200.0;
        s.style.surface.enabled = true;
        let packed = pack_surface(&s, GlassAccessibility::default(), GlassQuality::High)
            .expect("valid rect");
        assert_eq!(packed.rect, [160.0, 80.0, 150.0, 60.0]);
        assert_eq!(
            packed.shape[0], 60.0,
            "radius limited to half the smaller side"
        );
        assert_eq!(packed.shape[1], s.style.squircle);
        assert_eq!(packed.shape[2], s.style.opacity);
        let flags = packed.flags();
        for bit in [4u32, 8, 16, 32, 64, 128] {
            assert_ne!(flags & bit, 0, "layer bit {bit} should be set");
        }
        assert_eq!(flags & 1, 0);
        assert_eq!((flags >> 8) & 3, u32::from(GlassQuality::High.level()));
        let attrs = packed.attributes();
        assert_eq!(attrs[0], packed.rect);
        assert_eq!(attrs[10], packed.surface);

        assert!(
            pack_surface(
                &surface([f32::NAN, 0.0, 10.0, 10.0], 0),
                GlassAccessibility::default(),
                GlassQuality::High
            )
            .is_none()
        );
        assert!(
            pack_surface(
                &surface([0.0, 0.0, 0.0, 10.0], 0),
                GlassAccessibility::default(),
                GlassQuality::High
            )
            .is_none()
        );
        assert!(
            pack_surface(
                &surface([0.0, 0.0, -1.0, 10.0], 0),
                GlassAccessibility::default(),
                GlassQuality::High
            )
            .is_none()
        );
    }

    #[test]
    fn disabled_layers_clear_bits_and_zero_contributions() {
        let mut s = surface([0.0, 0.0, 100.0, 100.0], 0);
        s.style.blur.enabled = false;
        s.style.lens.enabled = false;
        s.style.tint.enabled = false;
        s.style.rim.enabled = false;
        s.style.shadow.enabled = false;
        s.style.surface.enabled = false;
        let packed = pack_surface(&s, GlassAccessibility::default(), GlassQuality::High)
            .expect("valid rect");
        let flags = packed.flags();
        for bit in [4u32, 8, 16, 32, 64, 128] {
            assert_eq!(flags & bit, 0, "layer bit {bit} should be clear");
        }
        assert_eq!(packed.blur[0], 0.0);
        assert_eq!(packed.shadow2, [0.0, 0.0, 0.0, 0.0]);
        assert_eq!(packed.surface[0], 0.0);
        assert_eq!(packed.surface[1], 0.0);
        assert_eq!(packed.lens2[3], 0.0);
        assert_eq!(packed.shadow_margin_px(), 2.0);
    }

    #[test]
    fn accessibility_reduce_transparency_makes_opaque_body() {
        let s = surface([0.0, 0.0, 200.0, 80.0], 0);
        let accessibility = GlassAccessibility {
            reduce_transparency: true,
            ..GlassAccessibility::default()
        };
        let packed = pack_surface(&s, accessibility, GlassQuality::High).expect("valid rect");
        assert!(packed.is_opaque());
        assert_eq!(packed.shape[2], 1.0, "forced opaque opacity");
        assert_eq!(packed.lens2[2], 1.0, "tint strength forced to 1");
        assert_eq!(packed.tint[3], 1.0, "tint alpha forced to 1");
        assert_eq!(packed.lens2[1], 0.0, "luminance adapt disabled");
        let flags = packed.flags();
        assert_eq!(flags & 4, 0, "blur disabled");
        assert_eq!(flags & 8, 0, "lens disabled");
        assert_ne!(flags & 16, 0, "tint enabled for the opaque body");
        assert_eq!(flags & 2, 0);
        // Derived body colour stays dark.
        assert!(packed.tint[0] < 0.1 && packed.tint[1] < 0.1 && packed.tint[2] < 0.1);
    }

    #[test]
    fn accessibility_increase_contrast_strengthens_tint_and_rim() {
        let s = surface([0.0, 0.0, 200.0, 80.0], 0);
        let base = pack_surface(&s, GlassAccessibility::default(), GlassQuality::High).unwrap();
        let accessibility = GlassAccessibility {
            increase_contrast: true,
            ..GlassAccessibility::default()
        };
        let packed = pack_surface(&s, accessibility, GlassQuality::High).unwrap();
        assert_ne!(packed.flags() & 2, 0);
        assert_eq!(base.flags() & 2, 0);
        assert!(packed.lens2[2] >= 0.8);
        assert!(packed.tint[3] >= 0.85);
        assert!(packed.rim[1] > base.rim[1]);
    }

    #[test]
    fn quality_clamps_expensive_effects_and_encodes_level() {
        let mut s = surface([0.0, 0.0, 200.0, 80.0], 0);
        s.style.surface.enabled = true;
        s.style.surface.grain = 0.04;
        s.style.surface.dither = 0.65;
        s.style.lens.dispersion_px = 1.8;
        let low = pack_surface(&s, GlassAccessibility::default(), GlassQuality::Low).unwrap();
        assert!(low.blur[0] <= 10.0);
        assert_eq!(low.lens[3], 0.0, "dispersion off on Low");
        assert_eq!(low.surface[1], 0.0, "dither off on Low");
        assert!(low.surface[0] <= 0.02);
        assert_eq!((low.flags() >> 8) & 3, 0);

        let medium = pack_surface(&s, GlassAccessibility::default(), GlassQuality::Medium).unwrap();
        assert!(medium.blur[0] <= 36.0);
        assert!(medium.lens[3] <= 0.8);
        assert!(medium.surface[1] > 0.0);
        assert_eq!((medium.flags() >> 8) & 3, 1);

        let ultra = pack_surface(&s, GlassAccessibility::default(), GlassQuality::Ultra).unwrap();
        assert_eq!((ultra.flags() >> 8) & 3, 3);
        assert_eq!(ultra.lens[3], 1.8);
    }

    #[test]
    fn canvas_sorts_by_z_stably_and_skips_invalid_surfaces() {
        let mut canvas = GlassCanvas::new(800, 600);
        let mut a = surface([0.0, 0.0, 10.0, 10.0], 5);
        a.id = 1;
        let mut b = surface([20.0, 0.0, 10.0, 10.0], 1);
        b.id = 2;
        let mut c = surface([40.0, 0.0, 10.0, 10.0], 5);
        c.id = 3;
        let mut bad = surface([0.0, 0.0, f32::NAN, 10.0], 0);
        bad.id = 4;
        canvas.push(a);
        canvas.push(b);
        canvas.push(c);
        canvas.push(bad);
        let packed = canvas.packed();
        let ids: Vec<f32> = packed.iter().map(|p| p.rect[0]).collect();
        assert_eq!(
            ids,
            vec![25.0, 5.0, 45.0],
            "z=1 first, z=5 keeps insertion order"
        );
        canvas.resize(1024, 768);
        assert_eq!(canvas.width(), 1024);
        assert_eq!(canvas.height(), 768);
        canvas.clear();
        assert!(canvas.packed().is_empty());
        canvas.push(a);
        assert_eq!(canvas.surfaces().len(), 1);
    }

    #[test]
    fn packed_digest_changes_with_any_visible_change() {
        let mut a = surface([0.0, 0.0, 100.0, 50.0], 0);
        let base = pack_surface(&a, GlassAccessibility::default(), GlassQuality::High).unwrap();
        let digest = packed_digest(&[base]);
        assert_eq!(digest, packed_digest(&[base]));
        assert_ne!(digest, packed_digest(&[]));
        a.style.tint.color[0] += 0.1;
        let changed = pack_surface(&a, GlassAccessibility::default(), GlassQuality::High).unwrap();
        assert_ne!(digest, packed_digest(&[changed]));
        let mut b = surface([0.0, 0.0, 100.0, 50.0], 0);
        b.id = 99;
        let same_visual =
            pack_surface(&b, GlassAccessibility::default(), GlassQuality::High).unwrap();
        assert_eq!(digest, packed_digest(&[same_visual]));
        assert_ne!(
            packed_digest(&[base]),
            packed_digest(&[base, same_visual]),
            "panel count participates"
        );
    }

    #[test]
    fn shadow_margin_covers_offsets_and_softness() {
        let mut s = surface([0.0, 0.0, 100.0, 100.0], 0);
        s.style.shadow.offset_x = 12.0;
        s.style.shadow.offset_y = -20.0;
        s.style.shadow.blur_px = 30.0;
        s.style.shadow.spread_px = 4.0;
        let packed = pack_surface(&s, GlassAccessibility::default(), GlassQuality::High).unwrap();
        assert_eq!(packed.shadow_margin_px(), 30.0 * 1.6 + 4.0 + 20.0 + 4.0);
        s.style.shadow.blur_px = 96.0;
        s.style.shadow.offset_x = 64.0;
        let packed = pack_surface(&s, GlassAccessibility::default(), GlassQuality::High).unwrap();
        assert_eq!(packed.shadow_margin_px(), 160.0, "margin capped");
    }
}
