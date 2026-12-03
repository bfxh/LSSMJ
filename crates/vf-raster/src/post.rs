//! 显影：把 HDR 缓冲变成"一段视频"的 8bit 帧。
//!
//! 顺序按物理来：镜头（畸变/暗角/色差）→ 曝光 → 色域压缩 → ACES → sRGB →
//! 雨痕（镜头附着）→ 颗粒 → 量化。

use glam::{Vec2, Vec3};
use vf_frame::{Distortion, GamutCompress, Grain, LateralCa, Lens, Vignette, aces_fitted, srgb_encode};

pub struct Develop {
    pub lens: Lens,
    pub distortion: Distortion,
    pub vignette: Vignette,
    pub ca: LateralCa,
    pub grain: Option<Grain>,
    pub exposure: f32,
    pub gamut: Option<GamutCompress>,
    pub rain: bool,
    pub frame: u32,
}

impl Default for Develop {
    fn default() -> Self {
        Self {
            lens: Lens::BODYCAM,
            distortion: Distortion { k1: 0.08, k2: -0.02, k3: 0.0 },
            vignette: Vignette::default(),
            ca: LateralCa { strength: 0.0015 },
            grain: Some(Grain::for_iso(800.0, 0x0404)),
            exposure: 1.0,
            gamut: Some(GamutCompress::ACES_REFERENCE),
            rain: true,
            frame: 0,
        }
    }
}

fn bilinear(hdr: &[Vec3], w: u32, h: u32, x: f32, y: f32, channel: usize) -> f32 {
    let x = x.clamp(0.0, w as f32 - 1.0);
    let y = y.clamp(0.0, h as f32 - 1.0);
    let (x0, y0) = (x.floor() as u32, y.floor() as u32);
    let (x1, y1) = ((x0 + 1).min(w - 1), (y0 + 1).min(h - 1));
    let fx = x - x0 as f32;
    let fy = y - y0 as f32;
    let at = |xx: u32, yy: u32| hdr[(yy * w + xx) as usize][channel];
    let a = at(x0, y0) * (1.0 - fx) + at(x1, y0) * fx;
    let b = at(x0, y1) * (1.0 - fx) + at(x1, y1) * fx;
    a * (1.0 - fy) + b * fy
}

/// 雨痕层：屏幕空间，确定性。
fn rain_layer(w: u32, h: u32, frame: u32) -> Vec<f32> {
    let mut layer = vec![0.0f32; (w * h) as usize];
    let mut state: u32 = 0x1234_5678 ^ frame.wrapping_mul(0x9E37_79B9);
    let mut next = || {
        state = state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        (state >> 8) as f32 / 16_777_216.0
    };
    for _ in 0..160 {
        let x0 = next() * w as f32;
        let y0 = next() * h as f32;
        let len = 6.0 + next() * 18.0;
        let slant = 0.18 + next() * 0.05;
        let alpha = 0.05 + next() * 0.10;
        let mut i = 0.0;
        while i < len {
            let x = x0 + i * slant;
            let y = y0 + i;
            if x >= 0.0 && x < w as f32 && y >= 0.0 && y < h as f32 {
                let idx = (y as u32 * w + x as u32) as usize;
                let fade = 1.0 - i / len;
                layer[idx] = layer[idx].max(alpha * fade);
            }
            i += 1.0;
        }
    }
    layer
}

/// HDR → RGB8。返回 (像素, 每像素的平均采样数=1)。
pub fn develop(hdr: &[Vec3], w: u32, h: u32, p: &Develop) -> Vec<u8> {
    let mut out = vec![0u8; (w * h * 3) as usize];
    let f = p.lens.focal_px(w);
    let cx = w as f32 * 0.5;
    let cy = h as f32 * 0.5;
    let half_diag = ((cx * cx + cy * cy).sqrt());
    let rain = if p.rain { rain_layer(w, h, p.frame) } else { vec![0.0; (w * h) as usize] };

    for y in 0..h {
        for x in 0..w {
            let p_px = Vec2::new(x as f32 + 0.5 - cx, cy - (y as f32 + 0.5));
            let ideal = p.distortion.undistort(Vec2::new(p_px.x / f, p_px.y / f));

            let mut rgb = Vec3::ZERO;
            for ch in 0..3 {
                let s = p.ca.scale(ch);
                let pos = ideal * s;
                rgb[ch] = bilinear(hdr, w, h, cx + pos.x * f, cy - pos.y * f, ch);
            }
            rgb *= p.exposure * p.vignette.transmission(p_px, f, half_diag);

            if let Some(g) = p.gamut {
                let c = g.compress([rgb.x, rgb.y, rgb.z]);
                rgb = Vec3::new(c[0], c[1], c[2]);
            }

            let mapped = aces_fitted([rgb.x, rgb.y, rgb.z]);
            let mut srgb = Vec3::new(
                srgb_encode(mapped[0]),
                srgb_encode(mapped[1]),
                srgb_encode(mapped[2]),
            );

            let idx = (y * w + x) as usize;
            if p.rain {
                let a = rain[idx];
                srgb += Vec3::new(0.50, 0.56, 0.66) * a;
            }
            if let Some(g) = p.grain {
                let n = g.sample(x, y, p.frame);
                srgb += Vec3::splat(n * 0.5);
            }

            srgb = srgb.clamp(Vec3::ZERO, Vec3::ONE);
            let base = idx * 3;
            out[base] = (srgb.x * 255.0).round() as u8;
            out[base + 1] = (srgb.y * 255.0).round() as u8;
            out[base + 2] = (srgb.z * 255.0).round() as u8;
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn output_is_right_size_and_bounded() {
        let hdr = vec![Vec3::new(0.4, 0.2, 0.1); 8 * 8];
        let img = develop(&hdr, 8, 8, &Develop { rain: false, grain: None, ..Develop::default() });
        assert_eq!(img.len(), 8 * 8 * 3);
        assert!(img.iter().all(|v| *v <= 255));
        assert!(img.iter().any(|v| *v > 0), "画面不该全黑");
    }

    #[test]
    fn black_stays_black() {
        let hdr = vec![Vec3::ZERO; 4 * 4];
        let img = develop(
            &hdr,
            4,
            4,
            &Develop {
                rain: false,
                grain: None,
                ..Develop::default()
            },
        );
        assert_eq!(img.iter().copied().max(), Some(0));
    }
}
