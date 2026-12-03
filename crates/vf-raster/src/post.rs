//! 显影：把 HDR 缓冲变成"一段视频"的 8bit 帧。
//!
//! 顺序按物理来：镜头（畸变/暗角/色差）→ 曝光 → 色域压缩 → ACES → sRGB →
//! 雨痕（镜头附着）→ 颗粒 → 4:2:0 色度 → 量化。
//!
//! 从格 9 起，相机与信号参数**只有 `vf_gfx::RenderPlan` 一个来源**：焦距、镜头开关、
//! 畸变/暗角/色差、ISO/颗粒、曝光档位、色域压缩、色度下采样、量化位深、Bloom、SSR
//! 全部从计划读。这个文件里不再写第二套默认值。
//!
//! 从格 10 起，场景也按物理单位记账（坎德拉、cd/m²、lux），`scene_gain` 这座
//! "单位桥"被拆掉：曝光就是 `2^-EV100/1.2`，EV100 由相机设置推出。

use glam::Vec3;
use vf_frame::{
    Distortion, GamutCompress, Grain, LateralCa, Lens, Vignette, aces_fitted, chroma_subsample_420,
    srgb_encode,
};
use vf_gfx::{BloomParams, RenderPlan};

use crate::raster::Camera;

pub struct Develop {
    pub lens: Lens,
    /// `false` = 后端没有镜头模型：跳过畸变/暗角/色差，但曝光与信号照旧
    pub lens_enabled: bool,
    pub distortion: Distortion,
    pub vignette: Vignette,
    pub ca: LateralCa,
    pub grain: Option<Grain>,
    /// 显影倍率（线性，已含 EV100、ISO、曝光补偿与场景单位桥）
    pub exposure: f32,
    pub gamut: Option<GamutCompress>,
    /// 雨痕属于天气，不属于帧计划（见 README 的"计划尚未覆盖"）
    pub rain: bool,
    /// `None` = 该档关闭
    pub bloom: Option<BloomParams>,
    pub ssr: bool,
    pub chroma_420: bool,
    pub quantize_bits: Option<u8>,
    pub camera: Option<Camera>,
    pub frame: u32,
}

impl Default for Develop {
    fn default() -> Self {
        Self {
            lens: Lens::BODYCAM,
            lens_enabled: true,
            distortion: Distortion {
                k1: 0.08,
                k2: -0.02,
                k3: 0.0,
            },
            vignette: Vignette::default(),
            ca: LateralCa { strength: 0.0015 },
            grain: Some(Grain::for_iso(800.0, 0x0404)),
            exposure: 1.0,
            gamut: Some(GamutCompress::ACES_REFERENCE),
            rain: true,
            bloom: Some(BloomParams::NATURAL),
            ssr: false,
            chroma_420: false,
            quantize_bits: Some(8),
            camera: None,
            frame: 0,
        }
    }
}

impl Develop {
    /// 计划 → 显影参数。**这是格 9 的闭环入口**：调用方不再自己拼参数。
    pub fn from_plan(plan: &RenderPlan) -> Self {
        let cam = &plan.camera;
        Self {
            lens: cam.lens,
            lens_enabled: cam.enabled,
            distortion: cam.distortion,
            vignette: cam.vignette,
            ca: cam.ca,
            grain: cam.grain,
            exposure: exposure_for(plan),
            gamut: cam.gamut_compress,
            rain: false,
            bloom: plan.bloom,
            ssr: plan.ssr,
            chroma_420: cam.chroma_420,
            quantize_bits: cam.quantize_bits,
            camera: None,
            frame: 0,
        }
    }
}

/// 物理曝光：`2^-EV100` 是 ISO100 的基准，EV100 已含 ISO 与光圈/快门。
/// 除以 1.2 是 404 一直用的标定（把 3400 cd/m² 压到 tonemapper 中段）。
pub fn exposure_for(plan: &RenderPlan) -> f32 {
    2f32.powf(-plan.exposure_ev100 + plan.camera.exposure_stops) / 1.2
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
///
/// 合成权重取 `BloomParams::intensity`（在 `develop` 里乘）；
/// `low_frequency_boost` / `max_mip_dimension` 是 Bevy mip 链的参数，
/// 这套单级 bloom 没有对应物，未消费（见 README）。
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
            // 物理化后灯头是 2000 cd/m²，曝光后 ~80；不钳位 bloom 会整屏发白。
            // 4.0 是"眩光还没做能量守恒/滚降"的临时上限（见 README 局限 11）。
            let c = c.min(Vec3::splat(4.0));
            let lum = 0.2126 * c.x + 0.7152 * c.y + 0.0722 * c.z;
            // 只让明显高过中灰的部分溢出（阈值 1.0 是这套单级 bloom 的实现常数）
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

/// 由 Y + Cb/Cr 重建 RGB。
///
/// 直接 clamp 会改亮度（负 G 被压到 0 时 Y 就变了）；这里改成"往中性灰收缩"：
/// 只缩色度、保持 Y，直到三通道都落回 [0,1]。这样 4:2:0 只影响颜色，不影响亮度。
fn ycbcr_to_rgb(y: f32, cb: f32, cr: f32) -> Vec3 {
    let r = y + 1.5748 * cr;
    let b = y + 1.8556 * cb;
    let g = (y - 0.2126 * r - 0.0722 * b) / 0.7152;
    let c = Vec3::new(r, g, b);
    if c.min_element() >= 0.0 && c.max_element() <= 1.0 {
        return c;
    }
    let mut k = 1.0f32;
    for v in [r, g, b] {
        let d = v - y;
        if d > 1e-6 {
            k = k.min((1.0 - y) / d);
        } else if d < -1e-6 {
            k = k.min(y / -d);
        }
    }
    let k = k.clamp(0.0, 1.0);
    Vec3::new(y + (r - y) * k, y + (g - y) * k, y + (b - y) * k).clamp(Vec3::ZERO, Vec3::ONE)
}

/// 4:2:0 色度下采样（在显示编码之后做，和视频编码器同序）。
///
/// luma 原样保留，Cb/Cr 按 2×2 块取均值再重建；重建后的 Y 不变，
/// 所以"颜色糊、亮度利"。
fn chroma_420(img: &mut [Vec3], w: usize, h: usize) {
    let n = w * h;
    let mut y = vec![0.0f32; n];
    let mut cb = vec![0.0f32; n];
    let mut cr = vec![0.0f32; n];
    for i in 0..n {
        let c = img[i];
        let yy = 0.2126 * c.x + 0.7152 * c.y + 0.0722 * c.z;
        y[i] = yy;
        cb[i] = (c.z - yy) / 1.8556;
        cr[i] = (c.x - yy) / 1.5748;
    }
    let cb = chroma_subsample_420(&cb, w, h);
    let cr = chroma_subsample_420(&cr, w, h);
    for i in 0..n {
        img[i] = ycbcr_to_rgb(y[i], cb[i], cr[i]);
    }
}

fn quantize_bits(v: Vec3, bits: Option<u8>) -> Vec3 {
    match bits {
        Some(b) if (1..8).contains(&b) => {
            let levels = ((1u32 << b) - 1) as f32;
            (v * levels).round() / levels
        }
        _ => v,
    }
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
    let rain = if p.rain {
        rain_layer(w, h, p.frame)
    } else {
        vec![0.0; (w * h) as usize]
    };
    let n = (w * h) as usize;

    // 第一遍：场景辐亮度 × 曝光，湿面反射在这里加。
    // 必须在 bloom 之前——物理亮度下灯/窗在湿地上反射会到 1+，
    // 若排在 bloom 之后，它就是一个没有眩光的硬边白块（格 9 的低亮度掩盖了这件事）。
    let mut lit = vec![Vec3::ZERO; n];
    for y in 0..h {
        for x in 0..w {
            let p_px = glam::Vec2::new(x as f32 + 0.5 - cx, cy - (y as f32 + 0.5));
            let ideal = if p.lens_enabled {
                p.distortion
                    .undistort(glam::Vec2::new(p_px.x / f, p_px.y / f))
            } else {
                glam::Vec2::new(p_px.x / f, p_px.y / f)
            };

            let mut rgb = Vec3::ZERO;
            for ch in 0..3 {
                let s = if p.lens_enabled { p.ca.scale(ch) } else { 1.0 };
                let pos = ideal * s;
                rgb[ch] = bilinear(hdr, w, h, cx + pos.x * f, cy - pos.y * f, ch);
            }
            let vig = if p.lens_enabled {
                p.vignette.transmission(p_px, f, half_diag)
            } else {
                1.0
            };
            rgb *= p.exposure * vig;
            if p.ssr {
                if let Some(cam) = p.camera {
                    let sx = cx + ideal.x * f;
                    let sy = cy - ideal.y * f;
                    if let Some(refl) = ssr(hdr, normal, depth, cam, p.lens, w, h, sx, sy) {
                        // 反射是辐亮度，必须和直射一样乘曝光；格 9 直接加原始 HDR，
                        // 在旧的低辐亮度场景里看着"刚好"，物理单位下会亮 ~30 倍。
                        // 权重用水面 Fresnel（掠射高、正视低），不再是固定 0.35。
                        let idx = (y * w + x) as usize;
                        let d = depth[idx];
                        if d.is_finite() {
                            let n = normal[idx];
                            let pc = Vec3::new((sx - cx) / f * d, -(sy - cy) / f * d, d);
                            let world =
                                cam.pos + cam.right * pc.x + cam.up * pc.y + cam.forward * pc.z;
                            let view = (cam.pos - world).normalize_or_zero();
                            let fres = 0.02 + 0.98 * (1.0 - n.dot(view).max(0.0)).powi(5);
                            rgb += (refl * (fres * p.exposure)).min(Vec3::splat(4.0));
                        }
                    }
                }
            }
            lit[(y * w + x) as usize] = rgb;
        }
    }

    let bloom = if p.bloom.is_some() {
        // lit 已经是"曝光后"的辐亮度，这里不再乘第二次曝光
        Some(bloom_buffer(&lit, w, h, 1.0))
    } else {
        None
    };
    let bloom_weight = p.bloom.as_ref().map(|b| b.intensity).unwrap_or(0.0);

    let mut img = vec![Vec3::ZERO; n];
    for y in 0..h {
        for x in 0..w {
            let idx = (y * w + x) as usize;
            let mut rgb = lit[idx];
            if let Some((bloom_buf, bw, bh)) = &bloom {
                let bx = ((x / 4) as u32).min(*bw - 1);
                let by = ((y / 4) as u32).min(*bh - 1);
                rgb += bloom_buf[(by * *bw + bx) as usize] * bloom_weight;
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

            if p.rain {
                let a = rain[idx];
                srgb += Vec3::new(0.50, 0.56, 0.66) * a;
            }
            if let Some(g) = p.grain {
                srgb += Vec3::splat(g.sample(x, y, p.frame));
            }

            img[idx] = srgb;
        }
    }

    if p.chroma_420 {
        chroma_420(&mut img, w as usize, h as usize);
    }

    for (idx, c) in img.iter().enumerate() {
        let q = quantize_bits(c.clamp(Vec3::ZERO, Vec3::ONE), p.quantize_bits);
        let base = idx * 3;
        out[base] = (q.x * 255.0).round() as u8;
        out[base + 1] = (q.y * 255.0).round() as u8;
        out[base + 2] = (q.z * 255.0).round() as u8;
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn output_is_right_size_and_bounded() {
        let hdr = vec![Vec3::new(0.4, 0.2, 0.1); 8 * 8];
        let img = develop(
            &hdr,
            &vec![Vec3::Y; 8 * 8],
            &vec![1.0; 8 * 8],
            8,
            8,
            &Develop {
                rain: false,
                grain: None,
                ..Develop::default()
            },
        );
        assert_eq!(img.len(), 8 * 8 * 3);
        assert!(img.iter().all(|v| (*v as u16) <= 255));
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

    /// 格 9/10 判据：曝光只由计划快照决定。+1 档正好 ×2；ISO800 比 ISO100 亮 3 档。
    #[test]
    fn exposure_comes_from_the_plan() {
        let base = RenderPlan::assemble_with_camera(
            0.0,
            vf_gfx::QualityLevel::High,
            1.42,
            None,
            vf_gfx::CameraPlan::bodycam(100.0),
        );
        let mut plus_one = vf_gfx::CameraPlan::bodycam(100.0);
        plus_one.exposure_stops = 1.0;
        let one_stop =
            RenderPlan::assemble_with_camera(0.0, vf_gfx::QualityLevel::High, 1.42, None, plus_one);
        let r = exposure_for(&one_stop) / exposure_for(&base);
        assert!((r - 2.0).abs() < 1e-5, "1 档应 ×2，实测 {r}");

        let iso800 = RenderPlan::assemble_with_camera(
            0.0,
            vf_gfx::QualityLevel::High,
            1.42,
            None,
            vf_gfx::CameraPlan::bodycam(800.0),
        );
        let r = exposure_for(&iso800) / exposure_for(&base);
        assert!((r - 8.0).abs() < 1e-4, "ISO800 应 ×8，实测 {r}");
    }

    /// 格 9 判据：镜头开关只影响几何（角落采样位移），不影响中心像素。
    #[test]
    fn lens_switch_only_moves_edges() {
        let w = 32u32;
        let h = 32u32;
        let mut hdr = vec![Vec3::ZERO; (w * h) as usize];
        for y in 0..h {
            for x in 0..w {
                hdr[(y * w + x) as usize] = Vec3::splat(x as f32 / w as f32);
            }
        }
        let normals = vec![Vec3::Y; (w * h) as usize];
        let depth = vec![1.0; (w * h) as usize];
        let mut dev = Develop {
            rain: false,
            grain: None,
            bloom: None,
            chroma_420: false,
            ..Develop::default()
        };
        let on = develop(&hdr, &normals, &depth, w, h, &dev);
        dev.lens_enabled = false;
        let off = develop(&hdr, &normals, &depth, w, h, &dev);
        let at = |img: &[u8], x: u32, y: u32| img[((y * w + x) * 3) as usize] as i32;
        let corner = (at(&on, 1, 1) - at(&off, 1, 1)).abs();
        let center = (at(&on, 16, 16) - at(&off, 16, 16)).abs();
        assert!(corner >= 3, "角落应因畸变位移而不同，实测 {corner}");
        assert!(center <= 1, "中心不该被镜头开关影响，实测 {center}");
    }

    /// 4:2:0 只糊颜色，不动亮度：重建后的 Y 与原始 Y 完全一致。
    #[test]
    fn chroma_420_blurs_color_keeps_luma() {
        let w = 8usize;
        let h = 4usize;
        let mut img: Vec<Vec3> = vec![Vec3::ZERO; w * h];
        for y in 0..h {
            for x in 0..w {
                img[y * w + x] = if x < 3 {
                    Vec3::new(1.0, 0.0, 0.0)
                } else {
                    Vec3::new(0.0, 0.0, 1.0)
                };
            }
        }
        let y_before: Vec<f32> = img
            .iter()
            .map(|c| 0.2126 * c.x + 0.7152 * c.y + 0.0722 * c.z)
            .collect();
        chroma_420(&mut img, w, h);
        for (i, c) in img.iter().enumerate() {
            let y_after = 0.2126 * c.x + 0.7152 * c.y + 0.0722 * c.z;
            assert!((y_after - y_before[i]).abs() < 1e-5, "亮度被色度下采样动了");
        }
        let edge = img[2 * w + 2];
        assert!(edge.z > 0.05, "跨界像素应被邻块色度染上蓝，实测 {:?}", edge);
    }

    /// 量化位深来自计划：4 bit 只应出现 16 个等级。
    #[test]
    fn quantize_bits_limits_levels() {
        let w = 64u32;
        let h = 8u32;
        let mut hdr = vec![Vec3::ZERO; (w * h) as usize];
        for y in 0..h {
            for x in 0..w {
                hdr[(y * w + x) as usize] = Vec3::splat(x as f32 / w as f32);
            }
        }
        let img = develop(
            &hdr,
            &vec![Vec3::Y; (w * h) as usize],
            &vec![1.0; (w * h) as usize],
            w,
            h,
            &Develop {
                rain: false,
                grain: None,
                bloom: None,
                chroma_420: false,
                quantize_bits: Some(4),
                ..Develop::default()
            },
        );
        let mut levels: Vec<u8> = img.iter().step_by(3).copied().collect();
        levels.sort_unstable();
        levels.dedup();
        assert!(levels.len() <= 16, "4bit 应 ≤16 级，实测 {}", levels.len());
    }
}
