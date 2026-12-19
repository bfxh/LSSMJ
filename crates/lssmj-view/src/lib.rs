//! D-03 canonical view contract.
//!
//! Owner: LSSMJ. This crate defines the view-facing types only. It must not
//! depend on `trit-engine`; engine code adapts its authoritative snapshot
//! into these types.
//!
//! Version: `view-api/2`.
//!
//! v1 adds the formal shape slot: [`InstanceView::shape`] carries an exact
//! axis-aligned box or vertical capsule in metres. `None` keeps the old
//! asset/envelope path, so a producer that does not know a body's shape can
//! still emit a frame. This replaces the quantized `flags` hint as the
//! authoritative description; the hint remains readable for compatibility.
//!
//! v2 adds [`InstanceView::rotation`] and [`InstanceView::prev_rotation`]:
//! optional local-to-world unit quaternions `[x, y, z, w]`. They describe the
//! orientation of a rotationally symmetric shape (the engine currently emits
//! them only for spheres, where the collider does not change with the spin).
//! A box or capsule with a non-identity rotation would need an oriented
//! collider, which this contract does not claim to provide; producers that do
//! not have one must leave the fields `None`.

#![forbid(unsafe_code)]

use std::error::Error;
use std::fmt;

pub const VIEW_API_VERSION: &str = "view-api/2";

macro_rules! id_type {
    ($name:ident, $prefix:literal) => {
        #[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
        pub struct $name(pub u64);

        impl $name {
            pub const fn new(value: u64) -> Self {
                Self(value)
            }

            pub const fn get(self) -> u64 {
                self.0
            }
        }

        impl fmt::Display for $name {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                write!(f, "{}{}", $prefix, self.0)
            }
        }
    };
}

id_type!(FrameId, "frame:");
id_type!(EntityId, "entity:");
id_type!(AssetId, "asset:");

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum InputKind {
    Pointer,
    Key,
    Text,
    Ime,
    Wheel,
    Focus,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct InputEvent {
    pub frame_id: u64,
    pub kind: InputKind,
    pub hit: Option<u32>,
    pub text: Option<String>,
}

/// Freshest raw pointer delta, readable at any time and never consumed.
///
/// This is the late-latch channel for the camera: instead of waiting for the
/// next `drain_input` batch (which can be a whole tick late), the engine reads
/// this right before a frame is submitted. `sample_ns` is a monotonic
/// nanosecond timestamp on the same clock the host uses for latency markers,
/// so an `Input` marker can be taken straight from it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PointerSample {
    /// Monotonic nanoseconds at which the device produced this delta.
    pub sample_ns: u64,
    /// Horizontal movement in display points since the previous sample.
    pub dx_px: f32,
    /// Vertical movement in display points since the previous sample.
    pub dy_px: f32,
}

impl PointerSample {
    /// Builds a sample.
    pub const fn new(sample_ns: u64, dx_px: f32, dy_px: f32) -> Self {
        Self {
            sample_ns,
            dx_px,
            dy_px,
        }
    }

    /// Whether the deltas can be applied to a camera.
    pub fn is_valid(&self) -> bool {
        self.dx_px.is_finite() && self.dy_px.is_finite()
    }
}

/// Camera is always at the view origin; instance transforms are already
/// camera-relative.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct CameraState {
    pub frame: FrameId,
    pub yaw_deg: f32,
    pub pitch_deg: f32,
    pub fov_y_deg: f32,
    pub near_m: f32,
    pub far_m: f32,
}

/// Exact visible shape of an instance, in metres on the instance's local axes.
///
/// Both variants are axis-aligned: a box is described by its half extents and a
/// capsule by its radius plus the half-height of the segment between the two
/// end caps. The capsule is vertical (its segment runs along local +Y), matching
/// the engine's only capsule orientation. Transform remains the centre.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum ShapeView {
    /// Axis-aligned box half extents, metres.
    Box { half_m: [f32; 3] },
    /// Vertical capsule: radius and half-height of the segment, metres.
    Capsule { radius_m: f32, half_height_m: f32 },
}

impl ShapeView {
    /// Whether every dimension is finite and physically usable.
    pub fn is_valid(&self) -> bool {
        match self {
            Self::Box { half_m } => half_m.iter().all(|half| half.is_finite() && *half > 0.0),
            Self::Capsule {
                radius_m,
                half_height_m,
            } => {
                radius_m.is_finite()
                    && *radius_m > 0.0
                    && half_height_m.is_finite()
                    && *half_height_m >= 0.0
            }
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct InstanceView {
    pub id: EntityId,
    pub asset: AssetId,
    pub transform_m: [f32; 3],
    pub prev_transform_m: Option<[f32; 3]>,
    /// Optional local-to-world orientation, unit quaternion `[x, y, z, w]`.
    ///
    /// `None` means identity. The engine emits it only for a sphere, whose
    /// collider is unchanged by rotation; a renderer may use it for surface
    /// markings. A box or capsule must stay `None` until an oriented collider
    /// exists.
    pub rotation: Option<[f32; 4]>,
    /// Previous tick's orientation, for interpolation. `None` means "same as
    /// `rotation`" (or identity when both are `None`).
    pub prev_rotation: Option<[f32; 4]>,
    /// Exact shape, or `None` for the legacy asset/envelope path.
    pub shape: Option<ShapeView>,
    pub flags: u32,
}

#[derive(Clone, Debug, PartialEq)]
pub struct ViewSnapshot {
    pub tick: u64,
    pub frame_id: FrameId,
    pub camera: CameraState,
    pub instances: Vec<InstanceView>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct UiItem {
    pub id: u32,
    /// `[x, y, width, height]` in display points.
    pub rect: [f32; 4],
}

#[derive(Clone, Debug, PartialEq)]
pub struct SceneFrame {
    pub frame_id: u64,
    pub snapshot: ViewSnapshot,
    /// Interpolation factor in `0.0..=1.0` between previous and current.
    pub alpha: f32,
    pub clear_rgba: [f32; 4],
    pub ui: Vec<UiItem>,
}

impl SceneFrame {
    pub fn validate(&self) -> Result<(), ViewError> {
        if !self.alpha.is_finite() || !(0.0..=1.0).contains(&self.alpha) {
            return Err(ViewError::InvalidAlpha(self.alpha));
        }
        if !self.clear_rgba.iter().all(|channel| channel.is_finite()) {
            return Err(ViewError::InvalidNumber("clear_rgba"));
        }
        if !self.snapshot.camera.yaw_deg.is_finite()
            || !self.snapshot.camera.pitch_deg.is_finite()
            || !self.snapshot.camera.fov_y_deg.is_finite()
            || !self.snapshot.camera.near_m.is_finite()
            || !self.snapshot.camera.far_m.is_finite()
        {
            return Err(ViewError::InvalidNumber("camera"));
        }
        for instance in &self.snapshot.instances {
            if !instance.transform_m.iter().all(|value| value.is_finite()) {
                return Err(ViewError::InvalidNumber("instance.transform_m"));
            }
            if let Some(previous) = instance.prev_transform_m
                && !previous.iter().all(|value| value.is_finite())
            {
                return Err(ViewError::InvalidNumber("instance.prev_transform_m"));
            }
            for rotation in [instance.rotation, instance.prev_rotation]
                .into_iter()
                .flatten()
            {
                if !rotation.iter().all(|value| value.is_finite()) {
                    return Err(ViewError::InvalidNumber("instance.rotation"));
                }
                let norm_sq: f32 = rotation.iter().map(|value| value * value).sum();
                if (norm_sq - 1.0).abs() > 1e-3 {
                    return Err(ViewError::InvalidRotation("instance.rotation"));
                }
            }
            if let Some(shape) = instance.shape
                && !shape.is_valid()
            {
                return Err(ViewError::InvalidShape("instance.shape"));
            }
        }
        for item in &self.ui {
            if !item.rect.iter().all(|value| value.is_finite()) {
                return Err(ViewError::InvalidNumber("ui.rect"));
            }
        }
        Ok(())
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct HitEntry {
    pub id: u32,
    pub rect: [f32; 4],
}

#[derive(Clone, Debug, PartialEq)]
pub struct FrameOutput {
    pub frame_id: u64,
    pub width: u32,
    pub height: u32,
    pub pixels_hash: u64,
    pub hits: Vec<HitEntry>,
}

#[derive(Debug)]
pub enum ViewError {
    InvalidAlpha(f32),
    InvalidNumber(&'static str),
    InvalidRotation(&'static str),
    InvalidShape(&'static str),
    Backend(String),
}

impl fmt::Display for ViewError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidAlpha(alpha) => write!(f, "invalid alpha: {alpha}"),
            Self::InvalidNumber(field) => write!(f, "non-finite number: {field}"),
            Self::InvalidRotation(field) => write!(f, "rotation is not a unit quaternion: {field}"),
            Self::InvalidShape(field) => write!(f, "invalid shape: {field}"),
            Self::Backend(message) => write!(f, "view backend: {message}"),
        }
    }
}

impl Error for ViewError {}

/// Renderer side implements this; the engine only calls it through the
/// adapter. The trait lives here so LSSMJ never depends on the engine.
pub trait ViewBackend {
    fn submit(&mut self, frame: &SceneFrame) -> Result<FrameOutput, ViewError>;
    fn drain_input(&mut self) -> Vec<InputEvent> {
        Vec::new()
    }

    /// Latest pointer delta the device has produced, or `None` without a pointer.
    ///
    /// Unlike [`ViewBackend::drain_input`] this is a snapshot, not a queue:
    /// repeated calls may return the same sample, so callers must de-duplicate
    /// on [`PointerSample::sample_ns`]. Reading it late is the whole point — it
    /// is what lets the camera be sampled after the world tick.
    fn latest_pointer(&self) -> Option<PointerSample> {
        None
    }
}

/// Linear interpolation. Kept in the contract so the engine golden case and a
/// real LSSMJ backend use identical arithmetic.
pub fn interpolate(instance: &InstanceView, alpha: f32) -> [f32; 3] {
    match instance.prev_transform_m {
        Some(previous) => [
            previous[0] + (instance.transform_m[0] - previous[0]) * alpha,
            previous[1] + (instance.transform_m[1] - previous[1]) * alpha,
            previous[2] + (instance.transform_m[2] - previous[2]) * alpha,
        ],
        None => instance.transform_m,
    }
}

/// Normalised linear interpolation of the instance's optional rotation.
///
/// Kept in the contract so the engine golden case and a real backend use the
/// same short-arc blend. `None` stays `None`; a single sample is used as-is.
pub fn interpolate_rotation(instance: &InstanceView, alpha: f32) -> Option<[f32; 4]> {
    let current = instance.rotation?;
    let Some(previous) = instance.prev_rotation else {
        return Some(current);
    };
    let dot: f32 = (0..4).map(|i| previous[i] * current[i]).sum();
    let sign = if dot < 0.0 { -1.0 } else { 1.0 };
    let mut blended = [0.0f32; 4];
    for (slot, i) in blended.iter_mut().zip(0..4) {
        *slot = previous[i] + (current[i] * sign - previous[i]) * alpha;
    }
    let norm_sq: f32 = blended.iter().map(|value| value * value).sum();
    if norm_sq <= f32::EPSILON {
        return Some(current);
    }
    let inv = norm_sq.sqrt().recip();
    for value in &mut blended {
        *value *= inv;
    }
    Some(blended)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn instance(prev: Option<[f32; 3]>) -> InstanceView {
        InstanceView {
            id: EntityId::new(42),
            asset: AssetId::new(7),
            transform_m: [1.0, 2.0, 3.0],
            prev_transform_m: prev,
            rotation: None,
            prev_rotation: None,
            shape: None,
            flags: 0b101,
        }
    }

    fn frame(alpha: f32) -> SceneFrame {
        SceneFrame {
            frame_id: 0,
            snapshot: ViewSnapshot {
                tick: 1,
                frame_id: FrameId::new(3),
                camera: CameraState {
                    frame: FrameId::new(3),
                    yaw_deg: 0.0,
                    pitch_deg: 0.0,
                    fov_y_deg: 60.0,
                    near_m: 0.1,
                    far_m: 10_000.0,
                },
                instances: vec![instance(Some([0.0, 0.0, 0.0]))],
            },
            alpha,
            clear_rgba: [0.0, 0.0, 0.0, 1.0],
            ui: vec![UiItem {
                id: 11,
                rect: [1.0, 2.0, 3.0, 4.0],
            }],
        }
    }

    #[test]
    fn interpolation_is_linear() {
        let view = instance(Some([0.0, 0.0, 0.0]));
        assert_eq!(interpolate(&view, 0.5), [0.5, 1.0, 1.5]);
        assert_eq!(interpolate(&view, 0.0), [0.0, 0.0, 0.0]);
        assert_eq!(interpolate(&view, 1.0), [1.0, 2.0, 3.0]);
    }

    #[test]
    fn rotation_interpolates_on_the_short_arc() {
        let mut view = instance(None);
        view.rotation = Some([0.0, 0.0, 0.707_106_77, 0.707_106_77]);
        view.prev_rotation = Some([0.0, 0.0, 0.0, 1.0]);
        let halfway = interpolate_rotation(&view, 0.5).expect("rotation");
        assert!((halfway[2] - 0.382_683_43).abs() < 1e-5, "{halfway:?}");
        assert!((halfway[3] - 0.923_879_5).abs() < 1e-5, "{halfway:?}");
        assert_quat_unit(halfway);

        view.prev_rotation = Some([0.0, 0.0, 0.0, 1.0]);
        view.rotation = Some([0.0, 0.0, -0.707_106_77, -0.707_106_77]);
        let short = interpolate_rotation(&view, 0.5).expect("rotation");
        assert!((short[2] - 0.382_683_43).abs() < 1e-5, "{short:?}");
        assert!((short[3] - 0.923_879_5).abs() < 1e-5, "{short:?}");
        assert_quat_unit(short);
    }

    #[test]
    fn missing_rotation_stays_missing() {
        let mut view = instance(None);
        assert_eq!(interpolate_rotation(&view, 0.5), None);
        view.rotation = Some([0.0, 0.0, 0.0, 1.0]);
        assert_eq!(interpolate_rotation(&view, 0.5), Some([0.0, 0.0, 0.0, 1.0]));
    }

    #[test]
    fn validate_rejects_a_non_unit_rotation() {
        let mut bad = frame(0.5);
        bad.snapshot.instances[0].rotation = Some([0.0, 0.0, 0.0, 2.0]);
        assert!(matches!(
            bad.validate(),
            Err(ViewError::InvalidRotation("instance.rotation"))
        ));

        bad.snapshot.instances[0].rotation = Some([0.0, 0.0, 0.0, 1.0]);
        bad.snapshot.instances[0].prev_rotation = Some([0.0, 0.0, 0.0, f32::NAN]);
        assert!(matches!(
            bad.validate(),
            Err(ViewError::InvalidNumber("instance.rotation"))
        ));

        bad.snapshot.instances[0].rotation = Some([0.0, 0.0, 0.0, 0.0]);
        bad.snapshot.instances[0].prev_rotation = Some([0.0, 0.0, 0.0, 1.0]);
        assert!(matches!(
            bad.validate(),
            Err(ViewError::InvalidRotation("instance.rotation"))
        ));
    }

    fn assert_quat_unit(q: [f32; 4]) {
        let norm_sq: f32 = q.iter().map(|value| value * value).sum();
        assert!((norm_sq - 1.0).abs() < 1e-5, "{q:?}");
    }

    #[test]
    fn validate_rejects_bad_alpha_and_nan() {
        assert!(matches!(
            frame(1.5).validate(),
            Err(ViewError::InvalidAlpha(_))
        ));
        let mut bad = frame(0.5);
        bad.snapshot.instances[0].transform_m[0] = f32::NAN;
        assert!(matches!(bad.validate(), Err(ViewError::InvalidNumber(_))));
    }

    #[test]
    fn fake_backend_is_deterministic_and_returns_hits() {
        struct Fake;
        impl ViewBackend for Fake {
            fn submit(&mut self, frame: &SceneFrame) -> Result<FrameOutput, ViewError> {
                frame.validate()?;
                Ok(FrameOutput {
                    frame_id: frame.frame_id,
                    width: 640,
                    height: 480,
                    pixels_hash: frame.frame_id ^ frame.snapshot.tick,
                    hits: frame
                        .ui
                        .iter()
                        .map(|item| HitEntry {
                            id: item.id,
                            rect: item.rect,
                        })
                        .collect(),
                })
            }
        }

        let scene = frame(0.5);
        let mut backend = Fake;
        let first = backend.submit(&scene).unwrap();
        let second = backend.submit(&scene).unwrap();
        assert_eq!(first, second);
        assert_eq!(first.hits.len(), 1);
        assert_eq!(first.hits[0].id, 11);
    }

    #[test]
    fn pointer_sample_validates_and_defaults_to_none() {
        struct NoPointer;
        impl ViewBackend for NoPointer {
            fn submit(&mut self, frame: &SceneFrame) -> Result<FrameOutput, ViewError> {
                Ok(FrameOutput {
                    frame_id: frame.frame_id,
                    width: 1,
                    height: 1,
                    pixels_hash: 0,
                    hits: Vec::new(),
                })
            }
        }

        assert!(NoPointer.latest_pointer().is_none());
        assert!(PointerSample::new(1, 0.5, -0.5).is_valid());
        assert!(!PointerSample::new(1, f32::NAN, 0.0).is_valid());
    }

    #[test]
    fn shape_slot_carries_exact_dimensions_and_validates_them() {
        let mut scene = frame(0.5);
        scene.snapshot.instances[0].shape = Some(ShapeView::Box {
            half_m: [20_000.0, 1.0, 1.0],
        });
        assert!(scene.validate().is_ok());

        scene.snapshot.instances[0].shape = Some(ShapeView::Capsule {
            radius_m: 4.0,
            half_height_m: 12.0,
        });
        assert!(scene.validate().is_ok());

        scene.snapshot.instances[0].shape = Some(ShapeView::Box {
            half_m: [1.0, 0.0, 1.0],
        });
        assert!(matches!(
            scene.validate(),
            Err(ViewError::InvalidShape("instance.shape"))
        ));

        scene.snapshot.instances[0].shape = Some(ShapeView::Capsule {
            radius_m: f32::NAN,
            half_height_m: 0.0,
        });
        assert!(matches!(
            scene.validate(),
            Err(ViewError::InvalidShape("instance.shape"))
        ));
    }

    #[test]
    fn ids_and_version_are_stable() {
        assert_eq!(FrameId::new(7).to_string(), "frame:7");
        assert_eq!(EntityId::new(8).to_string(), "entity:8");
        assert_eq!(AssetId::new(9).to_string(), "asset:9");
        assert_eq!(VIEW_API_VERSION, "view-api/2");
    }
}
