//! 粗糙度：把"一条镜面反射线"换成 GGX 锥采样，量它到底值多少。
//!
//! 前四格（SSR / 探针 / 平面反射 / 混合器）全部按 `roughness = 0` 的理想镜面测。
//! 真车漆不是镜面：清漆的 GGX 粗糙度 0.03–0.15、金属底漆 0.2–0.4，
//! 在掠射角上一个 0.3 的锥能张开十几度 —— 一条射线代表不了它。
//!
//! 这一格把"真值"定义成**对 GGX 波瓣做面积采样**：
//! 每次按 GGX 分布采一个微表面法线 `m`，反射 `r = v - 2(v·m)m`，追一条线、着一次色，
//! 对 K 个样本取平均。K 大就是真值，K 小就是我们要评估的近似。

use crate::gi::{luma, GiImage, GiScene, Rng};
use crate::math::Vec3;
use crate::reflprobe::MirrorPanels;
use crate::scene::Camera;
use crate::ssr::fresnel_dielectric;

/// 一张反射图（只在"反射面"像素上有值，其余为 0）
pub struct RefImage {
    pub w: usize,
    pub h: usize,
    pub rgb: Vec<Vec3>,
    /// 1 = 该像素属于反射面
    pub mask: Vec<u8>,
    pub ms: f64,
}

pub struct RoughStats {
    /// 反射面像素数
    pub n: usize,
    pub truth_sum: f64,
    pub sum: f64,
    /// 总量比（%）
    pub pct: f64,
    /// 逐像素 |Δ| 的归一化误差（%）
    pub err: f64,
    pub truth_mean: f64,
    pub mean: f64,
    /// 近似本身的耗时
    pub ms: f64,
}

/// 在一个以 `n` 为极轴的正交基里，按 GGX（`alpha = roughness²`）采一个微表面法线 `m`，
/// 再反射视线 `v`。返回 `None` = 采到了背面（重采或退化）。
#[inline]
pub fn ggx_reflect(rng: &mut Rng, n: Vec3, v: Vec3, alpha: f32) -> Option<Vec3> {
    let a2 = alpha * alpha;
    let t1 = if n.x.abs() < 0.9 {
        Vec3::new(0.0, -n.z, n.y).normalize()
    } else {
        Vec3::new(-n.z, 0.0, n.x).normalize()
    };
    let t2 = n.cross(t1);
    for _ in 0..8 {
        let u1 = rng.next().max(1e-6);
        let u2 = rng.next();
        // Walter 2007 的 GGX 极角采样（面积测度）
        let cos_t = ((1.0 - u1) / (1.0 + (a2 - 1.0) * u1)).sqrt().clamp(0.0, 1.0);
        let sin_t = (1.0 - cos_t * cos_t).max(0.0).sqrt();
        let phi = std::f32::consts::TAU * u2;
        let m = (t1 * (sin_t * phi.cos()) + t2 * (sin_t * phi.sin()) + n * cos_t).normalize();
        let vm = v.dot(m);
        if vm <= 1e-4 {
            continue;
        }
        let r = (v - m * (2.0 * vm)).normalize();
        if r.dot(n) >= -1e-4 {
            continue; // 折回表面以上，物理上不可能
        }
        return Some(r);
    }
    None
}

/// 渲染一帧反射：`rough = 0` 就是理想镜面单射线；`rough > 0` 且 `samples = K` 就是 GGX 锥 K 采样。
#[allow(clippy::too_many_arguments)]
pub fn render_reflect(
    cam: &Camera,
    s: &GiScene,
    gi: &GiImage,
    refl_prim: usize,
    refl_n: Vec3,
    refl_cos: f32,
    f0: f32,
    rough: f32,
    samples: usize,
    seed: u32,
    shade: &mut dyn FnMut(Vec3, Vec3, usize, &mut Rng) -> Vec3,
) -> RefImage {
    let t0 = std::time::Instant::now();
    let (w, h) = (gi.w, gi.h);
    let npx = w * h;
    let mut rgb = vec![Vec3::new(0.0, 0.0, 0.0); npx];
    let mut mask = vec![0u8; npx];
    let alpha = (rough * rough).max(1e-4);
    let mut rng = Rng(seed);
    let k = samples.max(1);

    for i in 0..npx {
        let nn = gi.normal[i];
        if gi.prim[i] != refl_prim || nn.dot(refl_n) < refl_cos {
            continue;
        }
        mask[i] = 1;
        let p = gi.pos[i];
        let v = (p - cam.eye).normalize();
        let fr = fresnel_dielectric(v.dot(nn).abs(), f0);
        let o = p + nn * 1e-4;

        let mut acc = Vec3::new(0.0, 0.0, 0.0);
        for _ in 0..k {
            let r = if rough <= 1e-4 {
                (v - nn * (2.0 * v.dot(nn))).normalize()
            } else {
                ggx_reflect(&mut rng, nn, v, alpha)
                    .unwrap_or_else(|| (v - nn * (2.0 * v.dot(nn))).normalize())
            };
            let c = match s.trace(o, r) {
                Some(hit) => shade(hit.p, hit.n, hit.prim, &mut rng),
                None => s.sky,
            };
            acc = acc + c;
        }
        let mean = acc * (1.0 / k as f32);
        rgb[i] = Vec3::new(mean.x * fr, mean.y * fr, mean.z * fr);
    }

    RefImage {
        w,
        h,
        rgb,
        mask,
        ms: t0.elapsed().as_secs_f64() * 1000.0,
    }
}

/// 逐像素比较两张反射图（只在两者都标记为反射面的像素上）
pub fn compare(truth: &RefImage, ap: &RefImage) -> RoughStats {
    let npx = truth.w * truth.h;
    let mut n = 0usize;
    let mut ts = 0.0f64;
    let mut ss = 0.0f64;
    let mut ab = 0.0f64;
    for i in 0..npx {
        if truth.mask[i] == 0 || ap.mask[i] == 0 {
            continue;
        }
        let t = luma(truth.rgb[i]) as f64;
        let a = luma(ap.rgb[i]) as f64;
        ts += t;
        ss += a;
        ab += (a - t).abs();
        n += 1;
    }
    RoughStats {
        n,
        truth_sum: ts,
        sum: ss,
        pct: if ts > 1e-12 { ss / ts * 100.0 } else { 0.0 },
        err: if ts > 1e-12 { ab / ts * 100.0 } else { 0.0 },
        truth_mean: if n > 0 { ts / n as f64 } else { 0.0 },
        mean: if n > 0 { ss / n as f64 } else { 0.0 },
        ms: ap.ms,
    }
}

/// 量一组：`truth_k` 大样本当真值，`approx` 里每项 `(rough, k)` 当作近似。
/// 返回（近似结果列表，真值耗时）；上屏面板装**最后一组**近似。
#[allow(clippy::too_many_arguments)]
pub fn measure_rough(
    cam: &Camera,
    s: &GiScene,
    gi: &GiImage,
    refl_prim: usize,
    refl_n: Vec3,
    refl_cos: f32,
    f0: f32,
    rough: f32,
    truth_k: usize,
    approx: &[(f32, usize)],
    seed: u32,
    shade: &mut dyn FnMut(Vec3, Vec3, usize, &mut Rng) -> Vec3,
    panels: &mut MirrorPanels,
) -> (Vec<RoughStats>, f64) {
    let truth = render_reflect(
        cam, s, gi, refl_prim, refl_n, refl_cos, f0, rough, truth_k, seed, shade,
    );
    let tms = truth.ms;
    let mut out = Vec::new();
    for (idx, &(r, k)) in approx.iter().enumerate() {
        let ap = render_reflect(
            cam, s, gi, refl_prim, refl_n, refl_cos, f0, r, k, seed, shade,
        );
        let st = compare(&truth, &ap);
        if idx == approx.len() - 1 {
            panels.truth = truth.rgb.clone();
            panels.par = ap.rgb.clone();
        }
        out.push(st);
    }
    (out, tms)
}

/// 入射语义的 GGX 采点（第 46 格）。`v_in` 是**入射方向**（由视点指向表面，与 `n` 反向）。
///
/// 与 `ggx_reflect` 的区别只有两条判据，但正是第 45 格查出的病根：
/// - 微表面法线必须朝向入射侧：`v_in·m < 0`（`ggx_reflect` 用的是 `v·m > 0`，那是"v = 出射方向"的语义）；
/// - 反射线必须离开表面：`r·n > 0`（`ggx_reflect` 要求 `r·n < 0`，等于要求射线钻进地面）。
pub fn ggx_reflect_in_tries(rng: &mut Rng, n: Vec3, v_in: Vec3, alpha: f32, tries: usize) -> Option<Vec3> {
    let a2 = alpha * alpha;
    let t1 = if n.x.abs() < 0.9 {
        Vec3::new(0.0, -n.z, n.y).normalize()
    } else {
        Vec3::new(-n.z, 0.0, n.x).normalize()
    };
    let t2 = n.cross(t1);
    for _ in 0..tries.max(1) {
        let u1 = rng.next().max(1e-6);
        let u2 = rng.next();
        let cos_t = ((1.0 - u1) / (1.0 + (a2 - 1.0) * u1)).sqrt().clamp(0.0, 1.0);
        let sin_t = (1.0 - cos_t * cos_t).max(0.0).sqrt();
        let phi = std::f32::consts::TAU * u2;
        let m = (t1 * (sin_t * phi.cos()) + t2 * (sin_t * phi.sin()) + n * cos_t).normalize();
        let vm = v_in.dot(m);
        if vm >= -1e-4 {
            continue; // 微表面背对入射 = 从背面看过去了，物理上不存在
        }
        let r = (v_in - m * (2.0 * vm)).normalize();
        if r.dot(n) <= 1e-4 {
            continue; // 反射线折回表面以下
        }
        return Some(r);
    }
    None
}

/// 入射语义的 GGX 采点（8 次重采上限，与 `ggx_reflect` 同）。
pub fn ggx_reflect_in(rng: &mut Rng, n: Vec3, v_in: Vec3, alpha: f32) -> Option<Vec3> {
    ggx_reflect_in_tries(rng, n, v_in, alpha, 8)
}

/// 入射语义的 GGX 采点，**分层**：u1 在 (0,1) 上按 `(k+0.5)/kn` 均匀铺开、每像素一组随机偏移。
///
/// 第 50 格。第 44 格的"分层只换采样点就买到 5.5 点"是在**旧语义**（v 当作出射方向）上测的，
/// 那套采样器本身是坏的（第 45 格），结论已撤回。这里在修好的入射语义上重做一遍：
/// 分层只改采样点位置、不改期望，所以它买到的是方差缩减，不是偏差。
pub fn ggx_reflect_in_strat(
    rng: &mut Rng,
    n: Vec3,
    v_in: Vec3,
    alpha: f32,
    k: usize,
    kn: usize,
) -> Option<Vec3> {
    let a2 = alpha * alpha;
    let t1 = if n.x.abs() < 0.9 {
        Vec3::new(0.0, -n.z, n.y).normalize()
    } else {
        Vec3::new(-n.z, 0.0, n.x).normalize()
    };
    let t2 = n.cross(t1);
    let o1 = rng.next();
    let o2 = rng.next();
    let kn = kn.max(1);
    for j in 0..8 {
        // 第 j 次重试时把 u1 在 stratum 内部再挪一点，避免背对微表面时永远撞同一个点
        let u1 = (o1 + (k as f32 + 0.5) / kn as f32 + j as f32 * 0.11).fract().max(1e-6);
        let u2 = (o2 + k as f32 * 0.618_033_99).fract();
        let cos_t = ((1.0 - u1) / (1.0 + (a2 - 1.0) * u1)).sqrt().clamp(0.0, 1.0);
        let sin_t = (1.0 - cos_t * cos_t).max(0.0).sqrt();
        let phi = std::f32::consts::TAU * u2;
        let m = (t1 * (sin_t * phi.cos()) + t2 * (sin_t * phi.sin()) + n * cos_t).normalize();
        let vm = v_in.dot(m);
        if vm >= -1e-4 {
            continue;
        }
        let r = (v_in - m * (2.0 * vm)).normalize();
        if r.dot(n) <= 1e-4 {
            continue;
        }
        return Some(r);
    }
    None
}
