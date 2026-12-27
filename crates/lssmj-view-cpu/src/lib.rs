//! D-03 CPU reference backend.
//!
//! This is the pixel-level golden for the wgpu backend: same `SceneFrame`,
//! same integer draw list, deterministic RGBA output. No GPU dependency.

#![forbid(unsafe_code)]

use lssmj_view::{
    CameraState, FrameOutput, HitEntry, InputEvent, InstanceView, SceneFrame, ViewBackend,
    ViewError, interpolate,
};

/// Integer, viewport-clipped quad in top-left pixel coordinates.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DrawQuad {
    pub x0: u32,
    pub y0: u32,
    pub x1: u32,
    pub y1: u32,
    pub rgba: [u8; 4],
}

pub fn clear_rgba_u8(clear: [f32; 4]) -> [u8; 4] {
    [
        (clear[0].clamp(0.0, 1.0) * 255.0).round() as u8,
        (clear[1].clamp(0.0, 1.0) * 255.0).round() as u8,
        (clear[2].clamp(0.0, 1.0) * 255.0).round() as u8,
        (clear[3].clamp(0.0, 1.0) * 255.0).round() as u8,
    ]
}

fn color_for(id: u64, salt: u64) -> [u8; 4] {
    let mut x = id.wrapping_mul(0x9e37_79b9_7f4a_7c15).wrapping_add(salt);
    x ^= x >> 33;
    x = x.wrapping_mul(0xff51_afd7_ed55_8ccd);
    x ^= x >> 33;
    [x as u8, (x >> 8) as u8, (x >> 16) as u8, 255]
}

/// Project a camera-relative instance to pixel coordinates.
pub fn project_to_pixels(
    instance: &InstanceView,
    camera: &CameraState,
    alpha: f32,
    width: u32,
    height: u32,
) -> Option<[f32; 2]> {
    let p = interpolate(instance, alpha);
    let yaw = camera.yaw_deg.to_radians();
    let pitch = camera.pitch_deg.to_radians();
    let (sin_yaw, cos_yaw) = yaw.sin_cos();
    let (sin_pitch, cos_pitch) = pitch.sin_cos();

    let x1 = p[0] * cos_yaw - p[2] * sin_yaw;
    let z1 = p[0] * sin_yaw + p[2] * cos_yaw;
    let y1 = p[1] * cos_pitch - z1 * sin_pitch;
    let z2 = p[1] * sin_pitch + z1 * cos_pitch;

    if !z2.is_finite() || z2 <= camera.near_m || z2 > camera.far_m {
        return None;
    }
    let f = 1.0 / (camera.fov_y_deg.to_radians() * 0.5).tan();
    let aspect = width as f32 / height as f32;
    let ndc_x = x1 * f / aspect / z2;
    let ndc_y = y1 * f / z2;
    if !ndc_x.is_finite() || !ndc_y.is_finite() {
        return None;
    }
    Some([
        (ndc_x * 0.5 + 0.5) * width as f32,
        (0.5 - ndc_y * 0.5) * height as f32,
    ])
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

/// Build the integer draw list shared by the CPU and wgpu backends.
/// Instances are drawn first, UI last.
pub fn build_draw_list(frame: &SceneFrame, width: u32, height: u32) -> Vec<DrawQuad> {
    let mut quads = Vec::new();
    for instance in &frame.snapshot.instances {
        let Some(center) =
            project_to_pixels(instance, &frame.snapshot.camera, frame.alpha, width, height)
        else {
            continue;
        };
        let half = 3.0;
        if let Some((x0, y0, x1, y1)) = clip_bounds(
            center[0] - half,
            center[1] - half,
            center[0] + half,
            center[1] + half,
            width,
            height,
        ) {
            quads.push(DrawQuad {
                x0,
                y0,
                x1,
                y1,
                rgba: color_for(instance.id.get(), 0x1),
            });
        }
    }
    for item in &frame.ui {
        if let Some((x0, y0, x1, y1)) = clip_bounds(
            item.rect[0],
            item.rect[1],
            item.rect[0] + item.rect[2],
            item.rect[1] + item.rect[3],
            width,
            height,
        ) {
            quads.push(DrawQuad {
                x0,
                y0,
                x1,
                y1,
                rgba: color_for(u64::from(item.id), 0x2),
            });
        }
    }
    quads
}

pub fn render_rgba(frame: &SceneFrame, width: u32, height: u32) -> Result<Vec<u8>, ViewError> {
    frame.validate()?;
    if width == 0 || height == 0 {
        return Err(ViewError::InvalidNumber("viewport"));
    }
    let clear = clear_rgba_u8(frame.clear_rgba);
    let mut pixels = vec![0u8; (width as usize) * (height as usize) * 4];
    for pixel in pixels.as_chunks_mut::<4>().0 {
        pixel.copy_from_slice(&clear);
    }
    for quad in build_draw_list(frame, width, height) {
        for y in quad.y0..quad.y1 {
            let row = (y as usize) * (width as usize) * 4;
            for x in quad.x0..quad.x1 {
                let offset = row + (x as usize) * 4;
                pixels[offset..offset + 4].copy_from_slice(&quad.rgba);
            }
        }
    }
    Ok(pixels)
}

pub fn hash_rgba(width: u32, height: u32, pixels: &[u8]) -> u64 {
    let mut hash = 0xcbf2_9ce4_8422_2325_u64;
    mix_u64(&mut hash, u64::from(width));
    mix_u64(&mut hash, u64::from(height));
    for byte in pixels {
        mix_u64(&mut hash, u64::from(*byte));
    }
    hash
}

/// Scene-level hash for paths that present to a surface and do not read back
/// pixels. Not a substitute for `hash_rgba` in golden comparisons.
pub fn hash_draw_list(frame: &SceneFrame, width: u32, height: u32) -> u64 {
    let mut hash = 0xcbf2_9ce4_8422_2325_u64;
    mix_u64(&mut hash, frame.frame_id);
    mix_u64(&mut hash, frame.snapshot.tick);
    mix_u64(&mut hash, u64::from(frame.alpha.to_bits()));
    for channel in clear_rgba_u8(frame.clear_rgba) {
        mix_u64(&mut hash, u64::from(channel));
    }
    for quad in build_draw_list(frame, width, height) {
        mix_u64(&mut hash, u64::from(quad.x0));
        mix_u64(&mut hash, u64::from(quad.y0));
        mix_u64(&mut hash, u64::from(quad.x1));
        mix_u64(&mut hash, u64::from(quad.y1));
        for channel in quad.rgba {
            mix_u64(&mut hash, u64::from(channel));
        }
    }
    hash
}

fn mix_u64(state: &mut u64, value: u64) {
    *state ^= value;
    *state = state.wrapping_mul(0x100_0000_01b3);
}

pub fn hits_for(frame: &SceneFrame, width: u32, height: u32) -> Vec<HitEntry> {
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

/// CPU reference backend. Output is a deterministic RGBA raster; the hash is
/// over the unpadded pixel buffer.
#[derive(Debug)]
pub struct CpuBackend {
    width: u32,
    height: u32,
    inputs: Vec<InputEvent>,
}

impl CpuBackend {
    pub fn new(width: u32, height: u32) -> Result<Self, ViewError> {
        if width == 0 || height == 0 {
            return Err(ViewError::InvalidNumber("viewport"));
        }
        Ok(Self {
            width,
            height,
            inputs: Vec::new(),
        })
    }

    pub fn with_inputs(mut self, inputs: Vec<InputEvent>) -> Self {
        self.inputs = inputs;
        self
    }

    pub fn width(&self) -> u32 {
        self.width
    }

    pub fn height(&self) -> u32 {
        self.height
    }

    pub fn render(&self, frame: &SceneFrame) -> Result<Vec<u8>, ViewError> {
        render_rgba(frame, self.width, self.height)
    }
}

impl ViewBackend for CpuBackend {
    fn submit(&mut self, frame: &SceneFrame) -> Result<FrameOutput, ViewError> {
        let pixels = self.render(frame)?;
        Ok(FrameOutput {
            frame_id: frame.frame_id,
            width: self.width,
            height: self.height,
            pixels_hash: hash_rgba(self.width, self.height, &pixels),
            hits: hits_for(frame, self.width, self.height),
        })
    }

    fn drain_input(&mut self) -> Vec<InputEvent> {
        std::mem::take(&mut self.inputs)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use lssmj_view::{AssetId, EntityId, FrameId, UiItem};

    fn frame(clear: [f32; 4], instances: Vec<InstanceView>, ui: Vec<UiItem>) -> SceneFrame {
        SceneFrame {
            frame_id: 0,
            snapshot: lssmj_view::ViewSnapshot {
                tick: 1,
                frame_id: FrameId::new(3),
                camera: CameraState {
                    frame: FrameId::new(3),
                    yaw_deg: 0.0,
                    pitch_deg: 0.0,
                    fov_y_deg: 60.0,
                    near_m: 0.1,
                    far_m: 1_000.0,
                },
                instances,
            },
            alpha: 0.5,
            clear_rgba: clear,
            ui,
        }
    }

    fn instance(id: u64, position: [f32; 3]) -> InstanceView {
        InstanceView {
            id: EntityId::new(id),
            asset: AssetId::new(7),
            transform_m: position,
            prev_transform_m: None,
            rotation: None,
            prev_rotation: None,
            shape: None,
            flags: 0,
        }
    }

    #[test]
    fn clear_only_is_uniform() {
        let scene = frame([0.2, 0.4, 0.6, 1.0], vec![], vec![]);
        let pixels = render_rgba(&scene, 8, 8).unwrap();
        let clear = clear_rgba_u8(scene.clear_rgba);
        for pixel in pixels.as_chunks::<4>().0 {
            assert_eq!(pixel, &clear);
        }
        assert_ne!(hash_rgba(8, 8, &pixels), 0);
    }

    #[test]
    fn ui_rect_draws_and_hits() {
        let scene = frame(
            [0.0, 0.0, 0.0, 1.0],
            vec![],
            vec![UiItem {
                id: 5,
                rect: [2.0, 2.0, 4.0, 4.0],
            }],
        );
        let pixels = render_rgba(&scene, 8, 8).unwrap();
        let center = (4 * 8 + 4) * 4;
        assert_ne!(&pixels[center..center + 4], &[0, 0, 0, 255]);
        let hits = hits_for(&scene, 8, 8);
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].id, 5);
        assert_eq!(hits[0].rect, [2.0, 2.0, 4.0, 4.0]);
    }

    #[test]
    fn camera_relative_instance_lands_at_center() {
        let scene = frame(
            [0.0, 0.0, 0.0, 1.0],
            vec![instance(9, [0.0, 0.0, 10.0])],
            vec![],
        );
        let center = project_to_pixels(
            &scene.snapshot.instances[0],
            &scene.snapshot.camera,
            0.5,
            32,
            32,
        )
        .unwrap();
        assert!((center[0] - 16.0).abs() < 1e-4, "{center:?}");
        assert!((center[1] - 16.0).abs() < 1e-4, "{center:?}");
        let pixels = render_rgba(&scene, 32, 32).unwrap();
        let offset = (16 * 32 + 16) * 4;
        assert_ne!(&pixels[offset..offset + 4], &[0, 0, 0, 255]);
    }

    #[test]
    fn backend_is_deterministic() {
        let scene = frame(
            [0.1, 0.2, 0.3, 1.0],
            vec![instance(1, [1.0, 2.0, 3.0])],
            vec![UiItem {
                id: 2,
                rect: [3.0, 4.0, 5.0, 6.0],
            }],
        );
        let mut backend = CpuBackend::new(16, 16).unwrap();
        let first = backend.submit(&scene).unwrap();
        let second = backend.submit(&scene).unwrap();
        assert_eq!(first, second);
        assert_eq!(first.hits.len(), 1);
    }
}
