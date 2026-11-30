//! 第 15 格：反射探针（带视差的立方图）。
//!
//! 第 14 格量出 SSR 的结构性失效：正对的竖直镜面 92.8% 的反射线跑出屏幕，
//! 天空 fallback 只顶到 52.6% 真值。这一格回答"拿什么补"。
//!
//! 探针和 SSR 是互补的：SSR 有屏幕上的**精确几何**但没有屏外的内容；
//! 探针有**全方向**的内容但几何是靠"盒投影"猜的。所以这里量的不是"探针好不好看"，
//! 是"探针的视差能把正对镜面补到多少、在哪儿失效"。

use crate::gi::{GiImage, GiScene, Rng};
use crate::ibl::{dir_of, Cube};
use crate::math::Vec3;
use crate::scene::Camera;

/// 捕获阶段的三条数：拍了几条线、打中几个面、花了多久。
pub struct ProbeStats {
    pub res: usize,
    pub rays: usize,
    pub hits: usize,
    pub ms: f64,
}

/// 用 GI 场景拍立方图：每像素一条解析求交 + 同一套 `shade` 着色，打空就用天空辐亮度。
///
/// 注意这里**不走** `ibl::capture`（那条路径渲的是 `Scene`：mesh + 高斯），
/// 因为这一格的参照是解析镜面，探针必须和它用同一个着色器，否则误差里混进两套模型。
pub fn capture_gi(
    s: &GiScene,
    center: Vec3,
    res: usize,
    shade: &mut dyn FnMut(Vec3, Vec3, usize, &mut Rng) -> Vec3,
) -> (Cube, ProbeStats) {
    let t0 = std::time::Instant::now();
    let mut rng = Rng(0x5e15);
    let mut faces = Vec::with_capacity(6);
    let mut hits = 0usize;
    for f in 0..6 {
        let mut pixels = Vec::with_capacity(res * res);
        for y in 0..res {
            for x in 0..res {
                let d = dir_of(f, x, y, res);
                match s.trace(center, d) {
                    Some(h) => {
                        hits += 1;
                        pixels.push(shade(h.p, h.n, h.prim, &mut rng));
                    }
                    None => pixels.push(s.sky),
                }
            }
        }
        faces.push(pixels);
    }
    let ms = t0.elapsed().as_secs_f64() * 1000.0;
    (
        Cube { res, faces },
        ProbeStats {
            res,
            rays: 6 * res * res,
            hits,
            ms,
        },
    )
}

/// 盒投影视差：射线 (p, r) 先打到房间盒的出口点，再从探针中心看向那个点。
///
/// 这是"探针放在房间中间"时最常用的廉价修法。它的假设是**场景被那个盒子包住**，
/// 所以盒子内部有东西（这一格那个方块）时，方向会偏 —— 这一格专门量这个偏。
pub fn parallax_dir(p: Vec3, r: Vec3, c: Vec3, bmin: Vec3, bmax: Vec3) -> Vec3 {
    let mut t_far = f32::INFINITY;
    for k in 0..3 {
        let (o, d) = (p[k], r[k]);
        if d.abs() < 1e-6 {
            if o < bmin[k] || o > bmax[k] {
                return r;
            }
            continue;
        }
        let mut ta = (bmin[k] - o) / d;
        let mut tb = (bmax[k] - o) / d;
        if ta > tb {
            std::mem::swap(&mut ta, &mut tb);
        }
        t_far = t_far.min(tb);
        if ta > 0.0 && t_far < 0.0 {
            return r;
        }
    }
    if !t_far.is_finite() || t_far <= 1e-4 {
        return r;
    }
    let q = p + r * t_far;
    let d = q - c;
    let l = d.length();
    if l < 1e-5 {
        r
    } else {
        d * (1.0 / l)
    }
}

/// 三张"反射通道"图，只填反射面像素，其余为 0。
pub struct MirrorPanels {
    pub w: usize,
    pub h: usize,
    pub truth: Vec<Vec3>,
    pub par: Vec<Vec3>,
    pub raw: Vec<Vec3>,
}

impl MirrorPanels {
    pub fn new(w: usize, h: usize) -> Self {
        MirrorPanels {
            w,
            h,
            truth: vec![Vec3::new(0.0, 0.0, 0.0); w * h],
            par: vec![Vec3::new(0.0, 0.0, 0.0); w * h],
            raw: vec![Vec3::new(0.0, 0.0, 0.0); w * h],
        }
    }
}

/// 反射面的分区统计。
pub struct MirrorStats {
    pub n: usize,
    /// 真值（菲涅耳 × 解析反射辐亮度）的亮度总和
    pub truth_sum: f64,
    /// 视差探针 / 无视差探针：亮度总和 ÷ 真值（%）
    pub par_pct: f64,
    pub raw_pct: f64,
    /// 逐像素相对误差（Σ|差| / Σ真值，%）
    pub par_err: f64,
    pub raw_err: f64,
    /// 按"反射点到探针的距离"分带
    pub near_n: usize,
    pub near_par_err: f64,
    pub mid_n: usize,
    pub mid_par_err: f64,
    pub far_n: usize,
    pub far_par_err: f64,
    /// 探针自己的几何误差：视差方向与真实命中方向的夹角（度，按亮度加权）
    pub ang_deg: f64,
}

/// 量一面镜子：`refl_prim` + 法线朝向 `refl_n` 的像素即反射面。
///
/// 真值与探针共用同一个 `shade`（同一套 Rad1），所以这里的误差**只来自探针**：
/// 捕获分辨率、盒投影视差、以及探针中心离反射点的那段距离。
#[allow(clippy::too_many_arguments)]
pub fn measure_mirror(
    cam: &Camera,
    s: &GiScene,
    gi: &GiImage,
    cube: &Cube,
    c: Vec3,
    bmin: Vec3,
    bmax: Vec3,
    shade: &mut dyn FnMut(Vec3, Vec3, usize, &mut Rng) -> Vec3,
    refl_prim: usize,
    refl_n: Vec3,
    refl_cos: f32,
    f0: f32,
    panels: &mut MirrorPanels,
) -> MirrorStats {
    let mut rng = Rng(0x9a17);
    let mut n = 0usize;
    let mut truth_sum = 0.0f64;
    let mut par_sum = 0.0f64;
    let mut raw_sum = 0.0f64;
    let mut par_abs = 0.0f64;
    let mut raw_abs = 0.0f64;
    let mut ang_w = 0.0f64;
    let mut ang_sum = 0.0f64;
    let mut bands = [(0usize, 0.0f64, 0.0f64); 3]; // (n, Σ|差|, Σ真值)
    for i in 0..gi.w * gi.h {
        let nn = gi.normal[i];
        if gi.prim[i] != refl_prim || nn.dot(refl_n) < refl_cos {
            continue;
        }
        let p = gi.pos[i];
        let v = (p - cam.eye).normalize();
        let cos = v.dot(nn).abs();
        let fr = crate::ssr::fresnel_dielectric(cos, f0);
        let rr = (v - nn * (2.0 * v.dot(nn))).normalize();
        let (truth, ang) = match s.trace(p + nn * 1e-4, rr) {
            Some(h) => {
                let d = (h.p - p).normalize();
                let a = parallax_dir(p, rr, c, bmin, bmax);
                (shade(h.p, h.n, h.prim, &mut rng), a.dot(d).clamp(-1.0, 1.0).acos().to_degrees())
            }
            None => {
                let a = parallax_dir(p, rr, c, bmin, bmax);
                (s.sky, a.dot(rr).clamp(-1.0, 1.0).acos().to_degrees())
            }
        };
        let t = Vec3::new(truth.x * fr, truth.y * fr, truth.z * fr);
        let pd = parallax_dir(p, rr, c, bmin, bmax);
        let par = cube.sample(pd);
        let par = Vec3::new(par.x * fr, par.y * fr, par.z * fr);
        let raw = cube.sample(rr);
        let raw = Vec3::new(raw.x * fr, raw.y * fr, raw.z * fr);
        panels.truth[i] = t;
        panels.par[i] = par;
        panels.raw[i] = raw;

        let tl = crate::gi::luma(t) as f64;
        let pl = crate::gi::luma(par) as f64;
        let rl = crate::gi::luma(raw) as f64;
        let dl = (pl - tl).abs();
        truth_sum += tl;
        par_sum += pl;
        raw_sum += rl;
        par_abs += dl;
        raw_abs += (rl - tl).abs();
        ang_sum += ang as f64 * tl;
        ang_w += crate::gi::luma(t) as f64;
        let dist = (p - c).length();
        let k = if dist < 0.5 {
            0
        } else if dist < 1.5 {
            1
        } else {
            2
        };
        bands[k].0 += 1;
        bands[k].1 += dl;
        bands[k].2 += tl;
        n += 1;
    }
    let pct = |a: f64| if truth_sum > 1e-12 { a / truth_sum * 100.0 } else { 0.0 };
    let band_err = |b: (usize, f64, f64)| if b.2 > 1e-12 { b.1 / b.2 * 100.0 } else { 0.0 };
    MirrorStats {
        n,
        truth_sum,
        par_pct: pct(par_sum),
        raw_pct: pct(raw_sum),
        par_err: pct(par_abs),
        raw_err: pct(raw_abs),
        near_n: bands[0].0,
        near_par_err: band_err(bands[0]),
        mid_n: bands[1].0,
        mid_par_err: band_err(bands[1]),
        far_n: bands[2].0,
        far_par_err: band_err(bands[2]),
        ang_deg: if ang_w > 1e-9 { ang_sum / ang_w } else { 0.0 },
    }
}

// ============================================================ 平面反射（mirror camera）
// 第 16 格：把相机关于镜面反射，渲一帧"镜子里的世界"，然后**按同一像素索引**取值。
//
// 为什么不用视差、不用 march：对于一块**平面**，镜像相机的像素 (x,y) 与主相机
// 同一像素的反射线是**同一条直线**（虚拟相机在镜面背后，它的射线穿过镜面上的 q 点继续走）。
// 所以索引映射是恒等的，方向误差**恒等于 0** —— 这是几何恒等式，不是近似。

/// 把点关于平面 (p0, n) 反射。
pub fn reflect_point(x: Vec3, p0: Vec3, n: Vec3) -> Vec3 {
    x - n * (2.0 * (x - p0).dot(n))
}

/// 镜像相机：eye / target / up 全部反射，投影参数不变。
pub fn mirror_camera(cam: &Camera, p0: Vec3, n: Vec3) -> Camera {
    let mut c = Camera::new(
        reflect_point(cam.eye, p0, n),
        reflect_point(cam.target, p0, n),
        cam.fov_y_deg,
        cam.near,
        cam.far,
        cam.w,
        cam.h,
    );
    c.up = (cam.up - n * (2.0 * cam.up.dot(n))).normalize();
    c
}

/// 斜裁剪射线：跳过落在"镜面背后或镜面上"的命中，直到打进可见侧。
///
/// 虚拟相机在镜面背后，所以第一下必然打到镜子自己的背面（墙的背板、地面的底面）。
/// 真实引擎里这一步是 oblique near-plane clipping；这里用"跳过 + 前移起点"等价实现。
pub fn trace_clipped(
    s: &GiScene,
    o: Vec3,
    d: Vec3,
    p0: Vec3,
    n: Vec3,
    eps: f32,
    skips: &mut usize,
) -> Option<crate::gi::Hit> {
    // 起点先在镜面**之后**：虚拟相机在平面背后，射线必然穿过平面，
    // 直接把它挪到交点之后 1 mm，就绕开了镜子自己的背板。
    // （早先写"命中后再前移"的版本会卡在板内：从内部 trace 返回 t≈0 的自身命中，8 次跑满。）
    let denom = d.dot(n);
    let mut org = o;
    if denom.abs() > 1e-6 {
        let t = (p0 - o).dot(n) / denom;
        if t > 0.0 {
            org = o + d * (t + 1e-3);
            *skips += 1;
        }
    }
    for _ in 0..4 {
        let h = s.trace(org, d)?;
        if (h.p - p0).dot(n) > eps {
            return Some(h);
        }
        // 还有残留（平面附近有厚板）：穿过它再试
        org = h.p + d * 0.02;
        *skips += 1;
    }
    None
}

/// 渲一帧镜像视图：与 `render_gi_env` 同一套着色，但带斜裁剪。
pub fn mirror_image(
    s: &GiScene,
    mcam: &Camera,
    p0: Vec3,
    n: Vec3,
    shade: &mut dyn FnMut(Vec3, Vec3, usize, &mut Rng) -> Vec3,
    out: &mut Vec<Vec3>,
    skips: &mut usize,
) -> f64 {
    let t0 = std::time::Instant::now();
    let mut rng = Rng(0x3c07);
    let (r, u, f) = mcam.basis();
    let fc = mcam.focal();
    for y in 0..mcam.h {
        for x in 0..mcam.w {
            let vx = (x as f32 + 0.5 - mcam.w as f32 * 0.5) / fc;
            let vy = -(y as f32 + 0.5 - mcam.h as f32 * 0.5) / fc;
            let d = (r * vx + u * vy + f).normalize();
            let i = y * mcam.w + x;
            out[i] = match trace_clipped(s, mcam.eye, d, p0, n, 1e-3, skips) {
                Some(h) => shade(h.p, h.n, h.prim, &mut rng),
                None => s.sky,
            };
        }
    }
    t0.elapsed().as_secs_f64() * 1000.0
}

/// 渲一帧平面反射的镜像视图，并按**水平翻**索引对齐到原相机像素 —— 可直接当 fallback 用。
pub fn planar_view(
    cam: &Camera,
    s: &GiScene,
    p0: Vec3,
    n: Vec3,
    shade: &mut dyn FnMut(Vec3, Vec3, usize, &mut Rng) -> Vec3,
) -> (Vec<Vec3>, f64, usize) {
    planar_view_flip(cam, s, p0, n, shade, 1)
}

/// `flip`：0 恒等 / 1 水平翻 / 2 垂直翻 / 3 双翻（对照判定该用哪个）。
pub fn planar_view_flip(
    cam: &Camera,
    s: &GiScene,
    p0: Vec3,
    n: Vec3,
    shade: &mut dyn FnMut(Vec3, Vec3, usize, &mut Rng) -> Vec3,
    flip: u8,
) -> (Vec<Vec3>, f64, usize) {
    let mcam = mirror_camera(cam, p0, n);
    let mut view = vec![Vec3::new(0.0, 0.0, 0.0); cam.w * cam.h];
    let mut skips = 0usize;
    let ms = mirror_image(s, &mcam, p0, n, shade, &mut view, &mut skips);
    let (gw, gh) = (cam.w, cam.h);
    let mut out = vec![Vec3::new(0.0, 0.0, 0.0); gw * gh];
    for y in 0..gh {
        for x in 0..gw {
            let sx = if flip & 1 != 0 { gw - 1 - x } else { x };
            let sy = if flip & 2 != 0 { gh - 1 - y } else { y };
            out[y * gw + x] = view[sy * gw + sx];
        }
    }
    (out, ms, skips)
}

/// 平面反射的分区统计。
pub struct PlanarStats {
    pub n: usize,
    pub truth_sum: f64,
    pub pct: f64,
    pub err: f64,
    /// 渲一帧镜像视图的耗时
    pub ms: f64,
    /// 斜裁剪穿面次数（每张图累计）
    pub skips: usize,
    /// 四种索引映射的误差：恒等 / 水平翻 / 垂直翻 / 双翻（用来判定 up 该怎么处理）
    pub idx_err: [f64; 4],
}

/// 量一面镜子：平面反射 vs 解析真值。`panels.par` 里存镜像视图（已乘菲涅耳）。
#[allow(clippy::too_many_arguments)]
pub fn measure_planar(
    cam: &Camera,
    s: &GiScene,
    gi: &GiImage,
    p0: Vec3,
    n: Vec3,
    shade: &mut dyn FnMut(Vec3, Vec3, usize, &mut Rng) -> Vec3,
    refl_prim: usize,
    refl_n: Vec3,
    refl_cos: f32,
    f0: f32,
    panels: &mut MirrorPanels,
) -> PlanarStats {
    let mcam = mirror_camera(cam, p0, n);
    let mut view = vec![Vec3::new(0.0, 0.0, 0.0); cam.w * cam.h];
    let mut skips = 0usize;
    let ms = mirror_image(s, &mcam, p0, n, shade, &mut view, &mut skips);

    let mut rng = Rng(0x51a3);
    let mut npx = 0usize;
    let mut truth_sum = 0.0f64;
    let mut par_sum = 0.0f64;
    let mut abs = 0.0f64;
    let mut abs4 = [0.0f64; 4];
    let mut sum4 = [0.0f64; 4];
    let (gw, gh) = (gi.w, gi.h);
    for i in 0..gi.w * gi.h {
        let nn = gi.normal[i];
        if gi.prim[i] != refl_prim || nn.dot(refl_n) < refl_cos {
            continue;
        }
        let p = gi.pos[i];
        let v = (p - cam.eye).normalize();
        let cos = v.dot(nn).abs();
        let fr = crate::ssr::fresnel_dielectric(cos, f0);
        let rr = (v - nn * (2.0 * v.dot(nn))).normalize();
        let truth = match s.trace(p + nn * 1e-4, rr) {
            Some(h) => shade(h.p, h.n, h.prim, &mut rng),
            None => s.sky,
        };
        let t = Vec3::new(truth.x * fr, truth.y * fr, truth.z * fr);
        // 恒等索引：这就是平面反射的全部魔法
        let m = view[i];
        // 镜像相机反射了 up ⇒ 屏幕右向翻转 ⇒ 正确的采样索引是**水平镜像**（实测判定，见 idx_err）
        let par = Vec3::new(m.x * fr, m.y * fr, m.z * fr);
        // 四种索引映射：恒等 / 水平翻 / 垂直翻 / 双翻
        let (x, y) = (i % gw, i / gw);
        let flips = [
            i,
            y * gw + (gw - 1 - x),
            (gh - 1 - y) * gw + x,
            (gh - 1 - y) * gw + (gw - 1 - x),
        ];
        for k in 0..4 {
            let mm = view[flips[k]];
            let pp = Vec3::new(mm.x * fr, mm.y * fr, mm.z * fr);
            let l = crate::gi::luma(pp) as f64;
            sum4[k] += l;
            abs4[k] += (l - crate::gi::luma(t) as f64).abs();
        }
        panels.truth[i] = t;
        panels.par[i] = par;
        let tl = crate::gi::luma(t) as f64;
        let pl = crate::gi::luma(par) as f64;
        truth_sum += tl;
        par_sum += pl;
        abs += (pl - tl).abs();
        npx += 1;
    }
    PlanarStats {
        n: npx,
        truth_sum,
        pct: if truth_sum > 1e-12 { sum4[1] / truth_sum * 100.0 } else { 0.0 },
        err: if truth_sum > 1e-12 { abs4[1] / truth_sum * 100.0 } else { 0.0 },
        ms,
        skips,
        idx_err: [
            if truth_sum > 1e-12 { abs4[0] / truth_sum * 100.0 } else { 0.0 },
            if truth_sum > 1e-12 { abs4[1] / truth_sum * 100.0 } else { 0.0 },
            if truth_sum > 1e-12 { abs4[2] / truth_sum * 100.0 } else { 0.0 },
            if truth_sum > 1e-12 { abs4[3] / truth_sum * 100.0 } else { 0.0 },
        ],
    }
}