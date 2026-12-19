//! Procedural image-based lighting environment: settings, deterministic
//! environment radiance, diffuse irradiance cubemap, specular prefiltered
//! cubemap mip chain, and f32 -> f16 conversion for `Rgba16Float` uploads.
//!
//! No external HDR files are needed. Every cubemap is generated on the CPU
//! from the [`EnvironmentSettings`] gradient (sky top / horizon / ground) plus
//! a fixed sun lobe along [`crate::geometry::LIGHT_DIR_TOWARD`], and uploaded
//! as `Rgba16Float` cube textures at backend construction and on
//! [`crate::SceneWgpuBackend::set_environment`].
//!
//! The raw procedural environment radiance `environment_radiance(dir)` is
//! evaluated on the CPU; it is baked into two GPU cubemaps (no raw
//! environment texture is kept on the GPU):
//! - **Irradiance cubemap** (`16x16x6`): cosine-weighted hemisphere average
//!   around each direction (diffuse IBL term, already divided by pi so the
//!   diffuse response is `albedo * irradiance`).
//! - **Prefiltered specular cubemap** (`64x64x6`, 5 mips): mip `m` stores the
//!   environment convolved with a cone whose width grows with roughness
//!   `r = m / (mip_count - 1)`, sampled by the PBR shader at
//!   `lod = roughness * (mip_count - 1)`; mip 0 is the raw environment.

use crate::geometry::LIGHT_DIR_TOWARD;

/// Base resolution of the procedural environment / specular cube.
pub(crate) const ENV_CUBE_SIZE: u32 = 64;
/// Resolution of the diffuse irradiance cube.
pub(crate) const ENV_IRRADIANCE_SIZE: u32 = 16;
/// Number of mip levels in the prefiltered specular cube.
pub(crate) const ENV_SPECULAR_MIPS: u32 = 5;
/// Deterministic hemisphere / cone sample counts.
const IRRADIANCE_SAMPLES: u32 = 24;
const SPECULAR_SAMPLES: u32 = 16;
/// Warm sun colour multiplied into the procedural sun lobe.
const SUN_COLOR: [f32; 3] = [1.0, 0.95, 0.85];

/// Upper bound for the IBL strength multiplier.
pub(crate) const ENV_IBL_STRENGTH_MAX: f32 = 4.0;
/// Upper bound for individual environment colour channels (linear HDR).
pub(crate) const ENV_COLOR_MAX: f32 = 16.0;

/// Image-based lighting environment used by the PBR scene shader.
///
/// The backend generates a procedural `Rgba16Float` environment cubemap from
/// these colours (no external HDR files): `sky_top` at the zenith,
/// `sky_horizon` at the horizon, `ground` at the nadir, blended smoothly, plus
/// a fixed warm sun lobe along the directional light. From it an irradiance
/// cubemap and a specular prefiltered mip chain are derived at construction
/// and whenever [`SceneWgpuBackend::set_environment`](crate::SceneWgpuBackend::set_environment)
/// is called.
///
/// [`SceneWgpuBackend::set_environment`](crate::SceneWgpuBackend::set_environment)
/// stores the clamped value, so the backend getter always returns the
/// effective in-range settings.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct EnvironmentSettings {
    /// Multiplier applied to the indirect (IBL) lighting term in the scene
    /// shader, `0.0..=4.0` (default `1.0`). `0.0` disables IBL entirely.
    pub ibl_strength: f32,
    /// Sky colour at the zenith (linear RGB, each channel `0.0..=16.0`; default
    /// `[0.22, 0.32, 0.55]`).
    pub sky_top: [f32; 3],
    /// Sky colour at the horizon (linear RGB, default `[0.60, 0.65, 0.72]`).
    pub sky_horizon: [f32; 3],
    /// Ground colour at the nadir (linear RGB, default `[0.12, 0.11, 0.10]`).
    pub ground: [f32; 3],
}

impl Default for EnvironmentSettings {
    fn default() -> Self {
        Self {
            ibl_strength: 1.0,
            sky_top: [0.22, 0.32, 0.55],
            sky_horizon: [0.60, 0.65, 0.72],
            ground: [0.12, 0.11, 0.10],
        }
    }
}

impl EnvironmentSettings {
    /// Checks that every field is finite and inside its documented range.
    ///
    /// Returns a message naming the first offending field, e.g.
    /// `environment.ibl_strength is not finite: NaN` or
    /// `environment.sky_top[1]=20 is outside 0..=16`.
    pub fn validate(&self) -> Result<(), String> {
        if !self.ibl_strength.is_finite() {
            return Err(format!(
                "environment.ibl_strength is not finite: {}",
                self.ibl_strength
            ));
        }
        if !(0.0..=ENV_IBL_STRENGTH_MAX).contains(&self.ibl_strength) {
            return Err(format!(
                "environment.ibl_strength={} is outside 0..={ENV_IBL_STRENGTH_MAX}",
                self.ibl_strength
            ));
        }
        for (name, color) in [
            ("sky_top", self.sky_top),
            ("sky_horizon", self.sky_horizon),
            ("ground", self.ground),
        ] {
            for (channel, value) in color.into_iter().enumerate() {
                if !value.is_finite() {
                    return Err(format!(
                        "environment.{name}[{channel}] is not finite: {value}"
                    ));
                }
                if !(0.0..=ENV_COLOR_MAX).contains(&value) {
                    return Err(format!(
                        "environment.{name}[{channel}]={value} is outside 0..={ENV_COLOR_MAX}"
                    ));
                }
            }
        }
        Ok(())
    }

    /// Returns a copy with every field clamped into its documented range;
    /// non-finite values fall back to that field's default. The result always
    /// passes [`EnvironmentSettings::validate`].
    pub fn clamp(&self) -> Self {
        let defaults = Self::default();
        let scalar = |value: f32, min: f32, max: f32, fallback: f32| {
            if value.is_finite() {
                value.clamp(min, max)
            } else {
                fallback
            }
        };
        let color = |value: [f32; 3], fallback: [f32; 3]| -> [f32; 3] {
            std::array::from_fn(|channel| {
                scalar(value[channel], 0.0, ENV_COLOR_MAX, fallback[channel])
            })
        };
        Self {
            ibl_strength: scalar(
                self.ibl_strength,
                0.0,
                ENV_IBL_STRENGTH_MAX,
                defaults.ibl_strength,
            ),
            sky_top: color(self.sky_top, defaults.sky_top),
            sky_horizon: color(self.sky_horizon, defaults.sky_horizon),
            ground: color(self.ground, defaults.ground),
        }
    }
}

fn normalize3(v: [f32; 3]) -> [f32; 3] {
    let length = (v[0] * v[0] + v[1] * v[1] + v[2] * v[2]).sqrt();
    if !length.is_finite() || length <= 1.0e-12 {
        return [0.0, 1.0, 0.0];
    }
    [v[0] / length, v[1] / length, v[2] / length]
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

fn fract(value: f32) -> f32 {
    value - value.floor()
}

/// Column-major-free basis: two unit vectors orthogonal to `dir`.
fn tangent_basis(dir: [f32; 3]) -> ([f32; 3], [f32; 3]) {
    let up = if dir[1].abs() > 0.99 {
        [1.0, 0.0, 0.0]
    } else {
        [0.0, 1.0, 0.0]
    };
    let tangent = normalize3(cross3(up, dir));
    let bitangent = cross3(dir, tangent);
    (tangent, bitangent)
}

/// Direction of texel `(x, y)` on cubemap face `face` (`+X, -X, +Y, -Y, +Z,
/// -Z`), using the standard cube-map face mapping shared with wgpu sampling.
pub(crate) fn cube_face_direction(face: usize, size: u32, x: u32, y: u32) -> [f32; 3] {
    let size = size.max(1) as f32;
    let u = 2.0 * (x as f32 + 0.5) / size - 1.0;
    let v = 2.0 * (y as f32 + 0.5) / size - 1.0;
    let raw = match face {
        0 => [1.0, -v, -u],
        1 => [-1.0, -v, u],
        2 => [u, 1.0, v],
        3 => [u, -1.0, -v],
        4 => [u, -v, 1.0],
        _ => [-u, -v, -1.0],
    };
    normalize3(raw)
}

/// Converts one finite `f32` to IEEE 754 binary16 bits (round to nearest,
/// saturating to the largest finite half on overflow, signed zero on
/// underflow). Non-finite inputs saturate to the largest finite half as well,
/// keeping generated HDR cubemap data finite.
pub(crate) fn f32_to_f16(value: f32) -> u16 {
    let bits = value.to_bits();
    let sign = ((bits >> 16) & 0x8000) as u16;
    let exponent = ((bits >> 23) & 0xff) as i32;
    let mantissa = bits & 0x007f_ffff;
    if exponent == 0xff {
        return sign | 0x7bff;
    }
    let unbiased = exponent - 127;
    if unbiased > 15 {
        return sign | 0x7bff;
    }
    if unbiased < -24 {
        return sign;
    }
    if unbiased < -14 {
        let shift = (-14 - unbiased) as u32 + 13;
        let kept = (mantissa | 0x0080_0000) >> shift;
        let remainder = (mantissa | 0x0080_0000) & ((1u32 << shift) - 1);
        let halfway = 1u32 << (shift - 1);
        let round_up = remainder > halfway || (remainder == halfway && (kept & 1) == 1);
        return sign | (kept + u32::from(round_up)) as u16;
    }
    let exp_bits = ((unbiased + 15) as u32) << 10;
    let kept = mantissa >> 13;
    let remainder = mantissa & 0x1fff;
    let mut half = exp_bits | kept;
    if remainder > 0x1000 || (remainder == 0x1000 && (half & 1) == 1) {
        half += 1;
    }
    sign | half as u16
}

/// Raw procedural environment radiance for one direction: sky/horizon/ground
/// gradient plus a warm sun disc/glow along `LIGHT_DIR_TOWARD`.
pub(crate) fn environment_radiance(
    settings: &EnvironmentSettings,
    direction: [f32; 3],
) -> [f32; 3] {
    let dir = normalize3(direction);
    let y = dir[1];
    let blend = |a: [f32; 3], b: [f32; 3], t: f32| -> [f32; 3] {
        [
            a[0] + (b[0] - a[0]) * t,
            a[1] + (b[1] - a[1]) * t,
            a[2] + (b[2] - a[2]) * t,
        ]
    };
    let base = if y >= 0.0 {
        let t = y.clamp(0.0, 1.0).powf(0.65);
        blend(settings.sky_horizon, settings.sky_top, t)
    } else {
        let t = (-y).clamp(0.0, 1.0).powf(0.65);
        blend(settings.sky_horizon, settings.ground, t)
    };
    let sun_dir = normalize3(LIGHT_DIR_TOWARD);
    let cos_sun = dot3(dir, sun_dir).max(0.0);
    let sun = cos_sun.powf(512.0) * 24.0 + cos_sun.powf(24.0) * 0.35;
    [
        base[0] + SUN_COLOR[0] * sun,
        base[1] + SUN_COLOR[1] * sun,
        base[2] + SUN_COLOR[2] * sun,
    ]
}

/// Cosine-weighted hemisphere average of [`environment_radiance`] around
/// `direction` (diffuse irradiance divided by pi).
pub(crate) fn irradiance(settings: &EnvironmentSettings, direction: [f32; 3]) -> [f32; 3] {
    let n = normalize3(direction);
    let (t, b) = tangent_basis(n);
    let mut sum = [0.0f32; 3];
    for sample in 0..IRRADIANCE_SAMPLES {
        let xi1 = (sample as f32 + 0.5) / IRRADIANCE_SAMPLES as f32;
        let xi2 = fract(sample as f32 * 0.618_033_95);
        let radius = xi1.sqrt();
        let phi = std::f32::consts::TAU * xi2;
        let x = radius * phi.cos();
        let y = radius * phi.sin();
        let z = (1.0 - xi1).max(0.0).sqrt();
        let local = [
            t[0] * x + b[0] * y + n[0] * z,
            t[1] * x + b[1] * y + n[1] * z,
            t[2] * x + b[2] * y + n[2] * z,
        ];
        let radiance = environment_radiance(settings, local);
        for channel in 0..3 {
            sum[channel] += radiance[channel];
        }
    }
    sum.map(|value| value / IRRADIANCE_SAMPLES as f32)
}

/// Cone-convolved specular radiance around reflection direction `direction`
/// for `roughness` in `0..=1` (`0` returns the raw environment).
pub(crate) fn prefiltered_specular(
    settings: &EnvironmentSettings,
    direction: [f32; 3],
    roughness: f32,
) -> [f32; 3] {
    let r = normalize3(direction);
    let roughness = roughness.clamp(0.0, 1.0);
    if roughness <= 1.0e-3 {
        return environment_radiance(settings, r);
    }
    let (t, b) = tangent_basis(r);
    let cone = roughness * roughness * 1.2;
    let mut sum = [0.0f32; 3];
    let mut total_weight = 0.0f32;
    for sample in 0..SPECULAR_SAMPLES {
        let xi1 = (sample as f32 + 0.5) / SPECULAR_SAMPLES as f32;
        let xi2 = fract(sample as f32 * 0.618_033_95 + roughness * 0.37);
        let radius = xi1.sqrt();
        let phi = std::f32::consts::TAU * xi2;
        let x = radius * phi.cos() * cone;
        let y = radius * phi.sin() * cone;
        let sample_dir = normalize3([
            r[0] + t[0] * x + b[0] * y,
            r[1] + t[1] * x + b[1] * y,
            r[2] + t[2] * x + b[2] * y,
        ]);
        let weight = 1.0 - 0.6 * radius;
        let radiance = environment_radiance(settings, sample_dir);
        for channel in 0..3 {
            sum[channel] += radiance[channel] * weight;
        }
        total_weight += weight;
    }
    sum.map(|value| value / total_weight)
}

/// A generated cubemap: base size and per-mip face-contiguous `Rgba16Float`
/// bytes (`mips[mip]` holds 6 faces of `size_mip * size_mip * 8` bytes).
pub(crate) struct GeneratedCubemap {
    pub size: u32,
    pub mips: Vec<Vec<u8>>,
}

fn push_texel(bytes: &mut Vec<u8>, rgb: [f32; 3]) {
    for channel in [rgb[0], rgb[1], rgb[2], 1.0] {
        bytes.extend_from_slice(&f32_to_f16(channel).to_le_bytes());
    }
}

/// Generates the diffuse irradiance cubemap (`ENV_IRRADIANCE_SIZE`, 1 mip).
pub(crate) fn generate_irradiance_cubemap(settings: &EnvironmentSettings) -> GeneratedCubemap {
    let size = ENV_IRRADIANCE_SIZE;
    let mut bytes = Vec::with_capacity((size * size * 6 * 8) as usize);
    for face in 0..6 {
        for y in 0..size {
            for x in 0..size {
                let dir = cube_face_direction(face, size, x, y);
                push_texel(&mut bytes, irradiance(settings, dir));
            }
        }
    }
    GeneratedCubemap {
        size,
        mips: vec![bytes],
    }
}

/// Generates the prefiltered specular cubemap mip chain
/// (`ENV_CUBE_SIZE`, `ENV_SPECULAR_MIPS` mips).
pub(crate) fn generate_specular_cubemap(settings: &EnvironmentSettings) -> GeneratedCubemap {
    let mut mips = Vec::with_capacity(ENV_SPECULAR_MIPS as usize);
    for mip in 0..ENV_SPECULAR_MIPS {
        let size = (ENV_CUBE_SIZE >> mip).max(1);
        let roughness = mip as f32 / (ENV_SPECULAR_MIPS - 1) as f32;
        let mut bytes = Vec::with_capacity((size * size * 6 * 8) as usize);
        for face in 0..6 {
            for y in 0..size {
                for x in 0..size {
                    let dir = cube_face_direction(face, size, x, y);
                    push_texel(&mut bytes, prefiltered_specular(settings, dir, roughness));
                }
            }
        }
        mips.push(bytes);
    }
    GeneratedCubemap {
        size: ENV_CUBE_SIZE,
        mips,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn f32_to_f16_matches_known_half_values() {
        assert_eq!(f32_to_f16(0.0), 0x0000);
        assert_eq!(f32_to_f16(-0.0), 0x8000);
        assert_eq!(f32_to_f16(0.5), 0x3800);
        assert_eq!(f32_to_f16(1.0), 0x3c00);
        assert_eq!(f32_to_f16(2.0), 0x4000);
        assert_eq!(f32_to_f16(-2.0), 0xc000);
        assert_eq!(f32_to_f16(65504.0), 0x7bff);
        // Overflow and non-finite values saturate to the largest finite half.
        assert_eq!(f32_to_f16(1.0e9), 0x7bff);
        assert_eq!(f32_to_f16(f32::INFINITY), 0x7bff);
        assert_eq!(f32_to_f16(f32::NAN), 0x7bff);
        // Smallest subnormal and an exact subnormal value 2^-15.
        assert_eq!(f32_to_f16(2.0f32.powi(-24)), 0x0001);
        assert_eq!(f32_to_f16(2.0f32.powi(-15)), 0x0200);
        // Underflow to signed zero.
        assert_eq!(f32_to_f16(1.0e-12), 0x0000);
    }

    #[test]
    fn environment_gradient_sun_and_filtering_behave() {
        let settings = EnvironmentSettings::default();
        let top = environment_radiance(&settings, [0.0, 1.0, 0.0]);
        let horizon = environment_radiance(&settings, [0.0, 0.0, 1.0]);
        let ground = environment_radiance(&settings, [0.0, -1.0, 0.0]);
        assert!(
            top[2] - top[0] > horizon[2] - horizon[0],
            "zenith should be relatively bluer than the horizon"
        );
        assert!(
            horizon[0] > ground[0] + 0.2,
            "horizon should be brighter than ground"
        );
        assert!(top[0] < 1.0);

        // Sky/horizon/ground colours come straight from the settings.
        let custom = EnvironmentSettings {
            sky_top: [0.9, 0.1, 0.1],
            sky_horizon: [0.1, 0.9, 0.1],
            ground: [0.1, 0.1, 0.9],
            ..EnvironmentSettings::default()
        };
        let top = environment_radiance(&custom, [0.0, 1.0, 0.0]);
        let horizon = environment_radiance(&custom, [0.0, 0.0, 1.0]);
        let ground = environment_radiance(&custom, [0.0, -1.0, 0.0]);
        assert!(top[0] > 0.85 && top[1] < 0.2);
        assert!(horizon[1] > 0.85 && horizon[0] < 0.2);
        assert!(ground[2] > 0.85 && ground[0] < 0.2);

        // Sun lobe along the light direction.
        let sun = environment_radiance(&settings, LIGHT_DIR_TOWARD);
        let anti_sun = environment_radiance(
            &settings,
            [
                -LIGHT_DIR_TOWARD[0],
                -LIGHT_DIR_TOWARD[1],
                -LIGHT_DIR_TOWARD[2],
            ],
        );
        assert!(sun[0] > anti_sun[0] + 10.0, "sun lobe missing: {sun:?}");

        // Diffuse irradiance: up-facing receives more light than down-facing.
        let up = irradiance(&settings, [0.0, 1.0, 0.0]);
        let down = irradiance(&settings, [0.0, -1.0, 0.0]);
        let sum = |c: [f32; 3]| c[0] + c[1] + c[2];
        assert!(up.iter().all(|v| v.is_finite() && *v >= 0.0));
        assert!(sum(up) > sum(down) + 0.2, "up={up:?} down={down:?}");

        // Specular prefilter: roughness 0 is the raw environment, higher
        // roughness blurs it (different, still finite/non-negative).
        let sharp = prefiltered_specular(&settings, [0.0, 1.0, 0.0], 0.0);
        assert_eq!(sharp, environment_radiance(&settings, [0.0, 1.0, 0.0]));
        let blurred = prefiltered_specular(&settings, [0.0, 1.0, 0.0], 1.0);
        assert!(blurred.iter().all(|v| v.is_finite() && *v >= 0.0));
        assert_ne!(sharp, blurred);
        // A rough surface spreads the sun lobe: much dimmer than the sharp sun.
        let sharp_sun = prefiltered_specular(&settings, LIGHT_DIR_TOWARD, 0.0);
        let rough_sun = prefiltered_specular(&settings, LIGHT_DIR_TOWARD, 1.0);
        assert!(sharp_sun[0] > rough_sun[0] + 1.0);
    }

    #[test]
    fn generated_cubemaps_have_expected_sizes_and_finite_halfs() {
        let settings = EnvironmentSettings::default();
        let irradiance = generate_irradiance_cubemap(&settings);
        assert_eq!(irradiance.size, ENV_IRRADIANCE_SIZE);
        assert_eq!(irradiance.mips.len(), 1);
        assert_eq!(
            irradiance.mips[0].len(),
            (ENV_IRRADIANCE_SIZE * ENV_IRRADIANCE_SIZE * 6 * 8) as usize
        );
        let specular = generate_specular_cubemap(&settings);
        assert_eq!(specular.size, ENV_CUBE_SIZE);
        assert_eq!(specular.mips.len(), ENV_SPECULAR_MIPS as usize);
        for (mip, bytes) in specular.mips.iter().enumerate() {
            let size = (specular.size >> mip).max(1);
            assert_eq!(bytes.len(), (size * size * 6 * 8) as usize, "mip {mip}");
            assert_eq!((size * size * 6) as usize * 4, bytes.len() / 2);
        }
        for cubemap in [&irradiance, &specular] {
            for bytes in &cubemap.mips {
                for chunk in bytes.as_chunks::<2>().0 {
                    let bits = u16::from_le_bytes(*chunk);
                    assert_ne!(bits & 0x7c00, 0x7c00, "inf/NaN in generated cubemap");
                }
            }
        }
        for face in 0..6 {
            let dir = cube_face_direction(face, 8, 3, 5);
            assert!(
                (dot3(dir, dir) - 1.0).abs() < 1.0e-5,
                "face {face} not unit"
            );
        }
        // Opposite faces point in opposite directions.
        let plus_x = cube_face_direction(0, 8, 4, 4);
        let minus_x = cube_face_direction(1, 8, 4, 4);
        assert!(dot3(plus_x, minus_x) < -0.9);
    }

    #[test]
    fn environment_settings_validate_and_clamp_fields() {
        let defaults = EnvironmentSettings::default();
        assert!(defaults.validate().is_ok());
        assert_eq!(defaults.clamp(), defaults);

        let bad = EnvironmentSettings {
            ibl_strength: 5.0,
            sky_top: [1.0, -0.1, 0.5],
            sky_horizon: [f32::NAN, 0.5, 0.5],
            ground: [0.1, 0.2, 20.0],
        };
        assert!(bad.validate().is_err());
        let clamped = bad.clamp();
        assert_eq!(clamped.ibl_strength, 4.0);
        assert_eq!(clamped.sky_top, [1.0, 0.0, 0.5]);
        assert_eq!(
            clamped.sky_horizon,
            [defaults.sky_horizon[0], 0.5, 0.5],
            "only the non-finite channel falls back to the default"
        );
        assert_eq!(clamped.ground, [0.1, 0.2, 16.0]);
        assert!(clamped.validate().is_ok());
        let error = bad.validate().expect_err("bad environment");
        assert!(error.contains("ibl_strength"), "{error}");
    }
}
