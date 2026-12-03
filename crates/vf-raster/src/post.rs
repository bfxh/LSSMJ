//! 显影：把 HDR 缓冲变成"一段视频"的 8bit 帧。
//!
//! 顺序按物理来：镜头（畸变/暗角/色差）→ 曝光 → 色域压缩 → ACES → sRGB →
//! 雨痕（镜头附着）→ 颗粒 → 量化。

use glam::{Vec2, Vec3};
use vf_frame::{Distortion, GamutCompress, Grain, LateralCa, Lens, Vignette, aces_fitted, srgb_encode};

use crate::raster::Camera;

pub struct Develop {
    pub lens: Lens,
    pub distortion: Distortion,
    pub vignette: Vignette,
    pub ca: LateralCa,
    pub grain: Option<Grain>,
    pub exposure: f32,
    pub gamut: Option<GamutCompress>,
    pub rain: bool,
    pub bloom: bool,
    pub ssr: bool,
    pub camera: Option<Camera>,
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
            bloom: true,
            ssr: false,
            camera: None,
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

/// 1/4 分辨率的 bloom：先做亮度阈值，再两遍可分离高斯。
fn bloom_buffer(hdr: &[Vec3], w: u32, h: u32, exposure: f32) -> (Vec<Vec3>, u32, u32) {
    let bw = (w / 4).max(1);
    let bh = (h / 4).max(1);
    let mut buf = vec![Vec3::ZERO; (bw * bh) as usize];

    for by in 0..bh {
        for bx in 0..bw {
            let mut acc = Vec3::ZERO;
            let mut n = 0.0;
            for dy in 0..4 {
                for dx in 0..4 {
                    let x = (bx * 4 + dx).min(w - 1);
                    let y = (by * 4 + dy).min(h - 1);
                    acc += hdr[(y * w + x) as usize];
                    n += 1.0;
                }
            }
            let c = acc / n * exposure;
            let lum = 0.2126 * c.x + 0.7152 * c.y + 0.0722 * c.z;
            // 只让明显高过中灰的部分溢出
            if lum > 1.0 {
                buf[(by * bw + bx) as usize] = c * ((lum - 1.0) / lum);
            }
        }
    }

    const K: [f32; 5] = [0.06136, 0.24477, 0.38774, 0.24477, 0.06136];
    let mut tmp = vec![Vec3::ZERO; buf.len()];
    for y in 0..bh {
        for x in 0..bw {
            let mut acc = Vec3::ZERO;
            for (k, wgt) in K.iter().enumerate() {
                let sx = (x as i32 + k as i32 - 2).clamp(0, bw as i32 - 1) as u32;
                acc += buf[(y * bw + sx) as usize] * *wgt;
            }
            tmp[(y * bw + x) as usize] = acc;
        }
    }
    let mut out = vec![Vec3::ZERO; buf.len()];
    for y in 0..bh {
        for x in 0..bw {
            let mut acc = Vec3::ZERO;
            for (k, wgt) in K.iter().enumerate() {
                let sy = (y as i32 + k as i32 - 2).clamp(0, bh as i32 - 1) as u32;
                acc += tmp[(sy * bw + x) as usize] * *wgt;
            }
            out[(y * bw + x) as usize] = acc;
        }
    }
    (out, bw, bh)
}

/// 屏幕空间反射：只对朝上的湿面做，24–40 步，命中就取屏幕颜色。
fn ssr(
    hdr: &[Vec3],
    normal: &[Vec3],
    depth: &[f32],
    cam: Camera,
    lens: Lens,
    w: u32,
    h: u32,
    sx: f32,
    sy: f32,
) -> Option<Vec3> {
    if sx < 0.0 || sy < 0.0 || sx >= w as f32 || sy >= h as f32 {
        return None;
    }
    let f = lens.focal_px(w);
    let cx = w as f32 * 0.5;
    let cy = h as f32 * 0.5;
    let idx = (sy as u32 * w + sx as u32) as usize;
    let d = depth[idx];
    if !d.is_finite() {
        return None;
    }
    let n = normal[idx];
    if n.y <= 0.5 {
        return None;
    }
    let pc = Vec3::new((sx - cx) / f * d, -(sy - cy) / f * d, d);
    let world = cam.pos + cam.right * pc.x + cam.up * pc.y + cam.forward * pc.z;
    let view = (cam.pos - world).normalize_or_zero();
    let mut r = (-view).reflect(n);
    if r.y < 0.05 {
        r.y = 0.05;
        r = r.normalize_or_zero();
    }

    let mut t = 0.2f32;
    while t < 9.0 {
        let q = world + r * t;
        if q.y < 0.02 {
            break;
        }
        let qc = cam.to_cam(q);
        if qc.z <= 0.05 {
            break;
        }
        if let Some(sp) = lens.project(qc, w, h) {
            if sp.x >= 0.0 && sp.y >= 0.0 && sp.x < w as f32 && sp.y < h as f32 {
                let i = (sp.y as u32 * w + sp.x as u32) as usize;
                let dq = depth[i];
                if dq.is_finite() && dq < qc.z && qc.z - dq < 0.9 {
                    return Some(hdr[i]);
                }
            }
        }
        t += 0.22;
    }
    None
}

/// HDR → RGB8。返回 (像素, 每像素的平均采样数=1)。
pub fn develop(
    hdr: &[Vec3],
    normal: &[Vec3],
    depth: &[f32],
    w: u32,
    h: u32,
    p: &Develop,
) -> Vec<u8> {
    let mut out = vec![0u8; (w * h * 3) as usize];
    let f = p.lens.focal_px(w);
    let cx = w as f32 * 0.5;
    let cy = h as f32 * 0.5;
    let half_diag = (cx * cx + cy * cy).sqrt();
    let rain = if p.rain { rain_layer(w, h, p.frame) } else { vec![0.0; (w * h) as usize] };
    let (bloom, bw, bh) = bloom_buffer(hdr, w, h, p.exposure);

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
            if p.ssr {
                if let Some(cam) = p.camera {
                    let sx = cx + ideal.x * f;
                    let sy = cy - ideal.y * f;
                    if let Some(refl) = ssr(hdr, normal, depth, cam, p.lens, w, h, sx, sy) {
                        rgb += refl * 0.35;
                    }
                }
            }
            if p.bloom {
                let bx = ((x / 4) as u32).min(bw - 1);
                let by = ((y / 4) as u32).min(bh - 1);
                rgb += bloom[(by * bw + bx) as usize] * 0.22;
            }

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
        let img = develop(&hdr, &vec![Vec3::Y; 8 * 8], &vec![1.0; 8 * 8], 8, 8, &Develop { rain: false, grain: None, ..Develop::default() });
        assert_eq!(img.len(), 8 * 8 * 3);
        assert!(img.iter().all(|v| *v <= 255));
        assert!(img.iter().any(|v| *v > 0), "画面不该全黑");
    }

    #[test]
    fn black_stays_black() {
        let hdr = vec![Vec3::ZERO; 4 * 4];
        let img = develop(
            &hdr,
            &vec![Vec3::Y; 4 * 4],
            &vec![1.0; 4 * 4],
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

    #[test]
    fn bloom_only_spreads_bright_pixels() {
        let mut hdr = vec![Vec3::ZERO; 16 * 16];
        for y in 8..12 {
            for x in 8..12 {
                hdr[y * 16 + x] = Vec3::splat(4.0);
            }
        }
        let (b, _, _) = bloom_buffer(&hdr, 16, 16, 1.0);
        assert!(b.iter().any(|c| c.length() > 0.0), "亮点应产生 bloom");
        let (d, _, _) = bloom_buffer(&vec![Vec3::ZERO; 16 * 16], 16, 16, 1.0);
        assert!(d.iter().all(|c| c.length() == 0.0), "全黑不该有 bloom");
    }
}
