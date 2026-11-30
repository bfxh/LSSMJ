//! 渲染：mesh 深度预通道 + 高斯 EWA 投影 + 四种深度策略。
//!
//! 两条正交的轴，才是这件事的全貌：
//!   遮挡判定用「中心深度」还是「逐像素射线深度」   ← 几何是否正确
//!   遮挡是「二值丢弃」还是「沿射线截断 alpha」     ← 视觉是否连续
//!
//! - `Naive`     center + 二值（最常见写法）
//! - `PerSplat`  center + 整颗判定（HERA 的做法）
//! - `RayBinary` ray    + 二值（几何对了，边界硬）
//! - `Clip`      ray    + CDF 截断（推荐）
//!
//! 物理参考（ground truth）：一颗高斯在某个像素上的正确贡献 =
//!   alpha2d × ∫_{-∞}^{t_mesh} N(t; t*, σ_t) dt = alpha2d × Φ((t_mesh - t*)/σ_t)
//! 也就是"沿这条视线，落在遮挡面之前的质量占比"。二值方法都是它的粗近似。

use crate::math::{erf, Mat3, Vec3};
use crate::scene::{Camera, Scene, Splat, Tri};

const SQRT2: f32 = std::f32::consts::SQRT_2;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Mode {
    Naive,
    PerSplat,
    RayBinary,
    Clip,
}

impl Mode {
    pub fn label(self) -> &'static str {
        match self {
            Mode::Naive => "naive",
            Mode::PerSplat => "per-splat",
            Mode::RayBinary => "ray-binary",
            Mode::Clip => "clip",
        }
    }
    pub fn all() -> [Mode; 4] {
        [Mode::Naive, Mode::PerSplat, Mode::RayBinary, Mode::Clip]
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Dec {
    Front,
    Back,
    Ambig,
}

#[derive(Default, Clone, Copy, Debug)]
pub struct Metrics {
    pub splats_total: usize,
    pub splats_drawn: usize,
    /// 多画了的光量（把面后的质量当成可见）
    pub leak_alpha: f64,
    /// 少画了的光量（把面前的质量丢掉）
    pub lost_alpha: f64,
    /// 大部分几何可见却被整体抹掉 —— 空洞
    pub hole_splats: usize,
    /// 只画出一部分（逐像素判定的正常现象，仅作参考）
    pub partial_splats: usize,
    /// 落在实体表面上、相邻像素覆盖率突变 > 0.35 的像素数。
    /// 这就是"锯齿"的量化形式，也是转镜头时爬行的源头。
    pub hard_edges: usize,
    pub drawn_pixels: usize,
}

pub struct Img {
    pub w: usize,
    pub h: usize,
    pub rgb: Vec<u8>,
}

pub struct Render {
    pub img: Img,
    pub depth: Vec<f32>,
    /// 每像素被高斯盖住的比例（累加到 1）。跨帧比较它，才是"表面在爬"的直接度量。
    pub cov: Vec<f32>,
    /// 高斯层自己的深度（覆盖率加权）。没有它，splat 像素就是"没有位置"的，
    /// 接收不到任何接触遮蔽 —— 这是背景"浮着"的结构性原因。
    /// `render_with`（逐 splat 版）不填，全是 INFINITY；只有 `tiled` 版填。
    pub splat_depth: Vec<f32>,
    pub metrics: Metrics,
    /// 每颗高斯被画出来的比例（drawn/ellipse），够小的高斯记 NaN。
    /// 用来跨帧比"同一颗高斯这一帧还在不在"——这才是肉眼看到的闪烁。
    pub splat_frac: Vec<f32>,
    /// 合成后的**线性 HDR** 颜色（未 clamp、未 gamma）。`img` 是它 clamp 到 [0,1] 再
    /// 8bit 的结果，所以 `img` 不能拿来当环境光用——太阳那点辐亮度在 8bit 里永远是 255，
    /// 提亮 10× 也还是 255。IBL 捕获必须读这一份。
    pub linear: Vec<Vec3>,
}

pub(crate) struct Projected {
    pub(crate) idx: usize,
    pub(crate) sx: f32,
    pub(crate) sy: f32,
    pub(crate) z_center: f32,
    pub(crate) mu: Vec3,
    pub(crate) inv: Mat3,
    pub(crate) cos_t: f32,
    pub(crate) sin_t: f32,
    pub(crate) l1: f32,
    pub(crate) l2: f32,
    pub(crate) radius: f32,
}
fn lit_color(n: Vec3, base: Vec3) -> Vec3 {
    let l = Vec3::new(-0.40, 0.85, 0.35).normalize();
    let k = 0.22 + 0.78 * n.dot(l).max(0.0);
    base * k
}

fn edge(a: (f32, f32), b: (f32, f32), p: (f32, f32)) -> f32 {
    (b.0 - a.0) * (p.1 - a.1) - (b.1 - a.1) * (p.0 - a.0)
}

/// 近平面**裁剪**（Sutherland–Hodgman，只切一个平面）。
///
/// 这里曾经是"只要有一个顶点越过近平面就丢掉整个三角形"，在背景时代看不出来，
/// 一旦摄像机贴着一个大面（探针贴在雨棚底下 2 cm、镜头贴着地面），
/// 那个面就从所有侧向视图中整块消失 —— 它挡不住的光全漏进来。
fn clip_near(v: &[Vec3; 3], near: f32) -> Vec<Vec3> {
    let mut out: Vec<Vec3> = Vec::with_capacity(4);
    for i in 0..3 {
        let a = v[i];
        let b = v[(i + 1) % 3];
        let da = a.z - near;
        let db = b.z - near;
        if da >= 0.0 {
            out.push(a);
        }
        if (da >= 0.0) != (db >= 0.0) {
            let t = da / (da - db);
            out.push(a + (b - a) * t);
        }
    }
    out
}

/// mesh 预通道：线性相机深度 + 着色。depth=INFINITY 表示无表面。
pub fn raster_mesh(scene: &Scene, cam: &Camera) -> (Vec<f32>, Vec<Vec3>) {
    let (w, h) = (cam.w, cam.h);
    let mut depth = vec![f32::INFINITY; w * h];
    let mut color = vec![scene.bg; w * h];

    for tri in &scene.tris {
        let v = [cam.view(tri.p[0]), cam.view(tri.p[1]), cam.view(tri.p[2])];
        // 裁剪面要略微**越过**近平面：`Camera::project` 判的是 `z <= near` 就返回 None，
        // 正好切在 near 上的顶点会被它再拒一次，于是整个三角形又白裁了。
        let poly = clip_near(&v, cam.near * 1.002);
        if poly.len() < 3 {
            continue;
        }
        for k in 1..(poly.len() - 1) {
            raster_tri(tri, [poly[0], poly[k], poly[k + 1]], cam, &mut depth, &mut color);
        }
    }
    (depth, color)
}

fn raster_tri(
    tri: &Tri,
    v: [Vec3; 3],
    cam: &Camera,
    depth: &mut [f32],
    color: &mut [Vec3],
) {
    let (w, h) = (cam.w, cam.h);
    let s = match (
        cam.project(v[0]),
        cam.project(v[1]),
        cam.project(v[2]),
    ) {
        (Some(a), Some(b), Some(c)) => [a, b, c],
        _ => return,
    };
    let area = edge((s[0].0, s[0].1), (s[1].0, s[1].1), (s[2].0, s[2].1));
    if area.abs() < 1e-6 {
        return;
    }
    let x0 = s.iter().map(|p| p.0).fold(f32::INFINITY, f32::min).floor().max(0.0) as usize;
    let x1 = s.iter().map(|p| p.0).fold(f32::NEG_INFINITY, f32::max).ceil().min(w as f32 - 1.0) as usize;
    let y0 = s.iter().map(|p| p.1).fold(f32::INFINITY, f32::min).floor().max(0.0) as usize;
    let y1 = s.iter().map(|p| p.1).fold(f32::NEG_INFINITY, f32::max).ceil().min(h as f32 - 1.0) as usize;
    if x1 < x0 || y1 < y0 {
        return;
    }

    let z = [s[0].2, s[1].2, s[2].2];
    let invz = [1.0 / z[0], 1.0 / z[1], 1.0 / z[2]];
    let sx = [(s[0].0, s[0].1), (s[1].0, s[1].1), (s[2].0, s[2].1)];

    for y in y0..=y1 {
        for x in x0..=x1 {
            let p = (x as f32 + 0.5, y as f32 + 0.5);
            let b0 = edge(sx[1], sx[2], p) / area;
            let b1 = edge(sx[2], sx[0], p) / area;
            let b2 = edge(sx[0], sx[1], p) / area;
            if b0 < 0.0 || b1 < 0.0 || b2 < 0.0 {
                continue;
            }
            let iz = b0 * invz[0] + b1 * invz[1] + b2 * invz[2];
            if iz <= 0.0 {
                continue;
            }
            let zz = 1.0 / iz;
            let i = y * w + x;
            if zz >= depth[i] {
                continue;
            }
            let ww = [b0 * invz[0] * zz, b1 * invz[1] * zz, b2 * invz[2] * zz];
            let n = (tri.n[0] * ww[0] + tri.n[1] * ww[1] + tri.n[2] * ww[2]).normalize();
            let base = tri.c[0] * ww[0] + tri.c[1] * ww[1] + tri.c[2] * ww[2];
            depth[i] = zz;
            color[i] = lit_color(n, base);
        }
    }
}

pub(crate) fn project_splats(scene: &Scene, cam: &Camera) -> Vec<Projected> {
    let f = cam.focal();
    let w3 = cam.view_matrix();
    let mut out = Vec::with_capacity(scene.splats.len());
    for (idx, s) in scene.splats.iter().enumerate() {
        let mu = cam.view(s.pos);
        if mu.z <= cam.near {
            continue;
        }
        let (sx, sy, z) = match cam.project(mu) {
            Some(v) => v,
            None => continue,
        };
        let sigma_w: Mat3 = s.sigma_world();
        let sigma_v = w3.mul_mat(&sigma_w).mul_mat(&w3.transpose());
        let inv = match sigma_v.inverse() {
            Some(m) => m,
            None => continue,
        };

        let invz = 1.0 / z;
        let j00 = f * invz;
        let j02 = -f * mu.x * invz * invz;
        let j11 = -f * invz;
        let j12 = f * mu.y * invz * invz;
        let a = (j00 * j00 * sigma_v.r[0].x
            + 2.0 * j00 * j02 * sigma_v.r[0].z
            + j02 * j02 * sigma_v.r[2].z)
            + 1e-8;
        let b = j00 * j11 * sigma_v.r[0].y
            + j00 * j12 * sigma_v.r[0].z
            + j02 * j11 * sigma_v.r[1].z
            + j02 * j12 * sigma_v.r[2].z;
        let c = (j11 * j11 * sigma_v.r[1].y
            + 2.0 * j11 * j12 * sigma_v.r[1].z
            + j12 * j12 * sigma_v.r[2].z)
            + 1e-8;

        let theta = 0.5 * (2.0 * b).atan2(a - c);
        let (ct, st) = (theta.cos(), theta.sin());
        let mut l1 = a * ct * ct + 2.0 * b * ct * st + c * st * st;
        let mut l2 = a * st * st - 2.0 * b * ct * st + c * ct * ct;
        let (mut ct2, mut st2) = (ct, st);
        if l1 < l2 {
            std::mem::swap(&mut l1, &mut l2);
            ct2 = -st;
            st2 = ct;
        }
        let radius = (3.0 * l1.max(l2).sqrt()).clamp(0.5, 400.0);

        out.push(Projected {
            idx,
            sx,
            sy,
            z_center: z,
            mu,
            inv,
            cos_t: ct2,
            sin_t: st2,
            l1,
            l2,
            radius,
        });
    }
    out
}

fn sample_depth(depth: &[f32], w: usize, h: usize, x: f32, y: f32) -> f32 {
    let x0 = x.floor();
    let y0 = y.floor();
    let fx = x - x0;
    let fy = y - y0;
    let mut acc = 0.0f32;
    let mut wsum = 0.0f32;
    for (dx, dy, wt) in [
        (0i32, 0i32, (1.0 - fx) * (1.0 - fy)),
        (1, 0, fx * (1.0 - fy)),
        (0, 1, (1.0 - fx) * fy),
        (1, 1, fx * fy),
    ] {
        let xi = x0 as i32 + dx;
        let yi = y0 as i32 + dy;
        if xi < 0 || yi < 0 || xi >= w as i32 || yi >= h as i32 {
            continue;
        }
        let v = depth[yi as usize * w + xi as usize];
        if v.is_finite() {
            acc += v * wt;
            wsum += wt;
        }
    }
    if wsum > 1e-6 { acc / wsum } else { f32::INFINITY }
}

fn decide(z_splat: f32, z_ref: f32, lambda: f32) -> Dec {
    if !z_ref.is_finite() {
        return Dec::Front;
    }
    let dz = z_splat - z_ref;
    if dz > lambda {
        Dec::Back
    } else if dz < -lambda {
        Dec::Front
    } else {
        Dec::Ambig
    }
}

pub fn render(scene: &Scene, cam: &Camera, mode: Mode, lambda: f32) -> Render {
    render_with(scene, cam, mode, lambda, None)
}

/// `quant_bits`：把 mesh 深度量化到这么多位的反向 Z 缓冲，模拟 D24 / D16。
pub fn render_with(
    scene: &Scene,
    cam: &Camera,
    mode: Mode,
    lambda: f32,
    quant_bits: Option<u32>,
) -> Render {
    let (w, h) = (cam.w, cam.h);
    let (mut depth, mut color) = raster_mesh(scene, cam);
    if let Some(bits) = quant_bits {
        for d in depth.iter_mut() {
            if d.is_finite() {
                *d = crate::math::quantize_depth(*d, cam.near, cam.far, bits);
            }
        }
    }
    let mut proj = project_splats(scene, cam);
    proj.sort_by(|a, b| b.z_center.partial_cmp(&a.z_center).unwrap_or(std::cmp::Ordering::Equal));

    let f = cam.focal();
    let (cx, cy) = (w as f32 * 0.5, h as f32 * 0.5);

    let mut m = Metrics {
        splats_total: scene.splats.len(),
        ..Default::default()
    };
    let mut splat_frac = vec![f32::NAN; scene.splats.len()];
    let mut cov = vec![0.0f32; w * h];

    for p in &proj {
        let s: &Splat = &scene.splats[p.idx];
        let refc = sample_depth(&depth, w, h, p.sx, p.sy);
        let gdec = decide(p.z_center, refc, lambda);
        let cull = mode == Mode::PerSplat && gdec == Dec::Back;
        if !cull {
            m.splats_drawn += 1;
        }

        let x0 = (p.sx - p.radius).floor().max(0.0) as usize;
        let x1 = (p.sx + p.radius).ceil().min(w as f32 - 1.0) as usize;
        let y0 = (p.sy - p.radius).floor().max(0.0) as usize;
        let y1 = (p.sy + p.radius).ceil().min(h as f32 - 1.0) as usize;
        if x1 < x0 || y1 < y0 {
            continue;
        }

        let inv_mu = p.inv.mul_vec(p.mu);
        let mut ellipse_px = 0usize;
        let mut visible_px = 0usize;
        let mut drawn_px = 0usize;

        for y in y0..=y1 {
            for x in x0..=x1 {
                let sxp = x as f32 + 0.5;
                let syp = y as f32 + 0.5;
                let dx = sxp - p.sx;
                let dy = syp - p.sy;
                let u = p.cos_t * dx + p.sin_t * dy;
                let v = -p.sin_t * dx + p.cos_t * dy;
                let q = (u * u) / p.l1 + (v * v) / p.l2;
                if q > 9.0 {
                    continue;
                }
                let wt = (-0.5 * q).exp();
                if wt <= 0.01 {
                    continue;
                }
                ellipse_px += 1;

                let i = y * w + x;
                let z_mesh = depth[i];

                // 该像素的视线方向（视空间）
                let d = Vec3::new((sxp - cx) / f, -(syp - cy) / f, 1.0).normalize();
                let inv_d = p.inv.mul_vec(d);
                let denom = d.dot(inv_d);
                if denom <= 1e-9 {
                    continue;
                }
                let t = d.dot(inv_mu) / denom; // 射线与高斯密度峰的最近点（沿射线距离）
                if t <= 0.0 {
                    continue;
                }
                let sigma_t = (1.0 / denom).sqrt();
                let z_ray = t * d.z; // 同一条射线上的视空间深度

                let alpha2d = (s.opacity * wt).clamp(0.0, 1.0);
                // 物理参考：面之前的那部分质量
                let frac = if !z_mesh.is_finite() {
                    1.0
                } else {
                    let t_mesh = z_mesh / d.z;
                    0.5 * (1.0 + erf((t_mesh - t) / (sigma_t * SQRT2)))
                };
                let physical = alpha2d * frac;
                if frac > 0.15 {
                    visible_px += 1;
                }

                let drawn = if cull {
                    0.0
                } else {
                    match mode {
                        Mode::Naive => {
                            if p.z_center > z_mesh { 0.0 } else { alpha2d }
                        }
                        Mode::PerSplat => alpha2d,
                        Mode::RayBinary => {
                            if z_ray > z_mesh - lambda { 0.0 } else { alpha2d }
                        }
                        Mode::Clip => physical,
                    }
                };

                let delta = drawn - physical;
                if delta > 0.0 {
                    m.leak_alpha += delta as f64;
                } else {
                    m.lost_alpha += (-delta) as f64;
                }

                if drawn <= 0.002 {
                    continue;
                }
                color[i] = s.color * drawn + color[i] * (1.0 - drawn);
                cov[i] = (cov[i] + drawn).min(1.0);
                drawn_px += 1;
                m.drawn_pixels += 1;
            }
        }

        if ellipse_px >= 30 {
            splat_frac[p.idx] = drawn_px as f32 / ellipse_px as f32;
            if drawn_px > 0 && (drawn_px as f32) < 0.85 * ellipse_px as f32 {
                m.partial_splats += 1;
            }
            if (visible_px as f32) > 0.25 * ellipse_px as f32
                && (drawn_px as f32) < 0.05 * ellipse_px as f32
            {
                m.hole_splats += 1;
            }
        }
    }

    // 实体表面上的硬边：只看"两个相邻像素都落在 mesh 上"的位置，
    // 排除物体自己的轮廓（那里本来就是断层）。
    for y in 0..h.saturating_sub(1) {
        for x in 0..w.saturating_sub(1) {
            let i = y * w + x;
            if !depth[i].is_finite() || !depth[i + 1].is_finite() || !depth[i + w].is_finite() {
                continue;
            }
            let gx = (cov[i] - cov[i + 1]).abs();
            let gy = (cov[i] - cov[i + w]).abs();
            if gx.max(gy) > 0.35 {
                m.hard_edges += 1;
            }
        }
    }

    let mut rgb = Vec::with_capacity(w * h * 3);
    for c in &color {
        rgb.push(to_u8(c.x));
        rgb.push(to_u8(c.y));
        rgb.push(to_u8(c.z));
    }

    Render {
        img: Img { w, h, rgb },
        depth,
        cov,
        splat_depth: vec![f32::INFINITY; w * h],
        metrics: m,
        splat_frac,
        linear: color,
    }
}

/// 跨帧"表面爬行"：两帧之间，落在实体上且覆盖率跳变超过 threshold 的像素数。
/// 注意必须两帧都在实体上（depth 有限），否则物体轮廓本身会被算成爬行。
pub fn crawl(a: &Render, b: &Render, threshold: f32) -> usize {
    debug_assert_eq!(a.img.w, b.img.w);
    let n = a.depth.len().min(b.depth.len()).min(a.cov.len());
    let mut c = 0usize;
    for i in 0..n {
        if !a.depth[i].is_finite() || !b.depth[i].is_finite() {
            continue;
        }
        if (a.cov[i] - b.cov[i]).abs() > threshold {
            c += 1;
        }
    }
    c
}

/// 跨帧稳定性：同两颗相机之间，每颗高斯"被画出来的比例"变了多少。
/// 返回 (平均绝对变化, 突变高斯数 |Δ|>0.25)。这就是肉眼看到的闪烁。
pub fn flicker(a: &Render, b: &Render) -> (f32, usize) {
    assert_eq!(a.splat_frac.len(), b.splat_frac.len());
    let mut sum = 0.0f32;
    let mut n = 0usize;
    let mut jumps = 0usize;
    for (x, y) in a.splat_frac.iter().zip(b.splat_frac.iter()) {
        if !x.is_finite() || !y.is_finite() {
            continue; // 这一帧或那一帧太小，不参与统计
        }
        let d = (x - y).abs();
        sum += d;
        n += 1;
        if d > 0.25 {
            jumps += 1;
        }
    }
    if n == 0 { (0.0, 0) } else { (sum / n as f32, jumps) }
}

/// 两张图的平均绝对误差（0..255 单位）
pub fn l1(a: &Img, b: &Img) -> f32 {
    assert_eq!(a.rgb.len(), b.rgb.len());
    let mut s = 0f64;
    for (x, y) in a.rgb.iter().zip(b.rgb.iter()) {
        s += (*x as f64 - *y as f64).abs();
    }
    (s / a.rgb.len() as f64) as f32
}

fn to_u8(v: f32) -> u8 {
    (v.clamp(0.0, 1.0) * 255.0 + 0.5) as u8
}
