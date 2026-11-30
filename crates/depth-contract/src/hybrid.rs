//! 第 17 格：反射混合器（SSR 命中 → 屏幕空间；SSR 出屏/走满 → 反射探针）。
//!
//! 前两格把三种机制的失效区量清楚了：
//! - SSR：正对镜面 92.8% 出屏（但掠射只要 7%）；
//! - 探针：掠射镜面 81%（但正对只要 4.6%）；
//! - 平面反射：两个都对，但只对"真的平的面"成立且每面一帧。
//!
//! 真实引擎不会只用一种。这一格做最常用的一种拼法：**SSR 优先，miss 了查探针**
//! （第 14 格的 fallback 是天空常数，误差 52.1%；这一格换成探针）。
//! 量的不是"平均误差"，而是两件事：整体误差，以及**接缝处有没有可见跳变**。

use crate::gi::{GiImage, GiScene, Rng};
use crate::ibl::Cube;
use crate::math::Vec3;
use crate::reflprobe::{parallax_dir, MirrorPanels};
use crate::scene::Camera;
use crate::ssr::{fresnel_dielectric, trace_ssr, SsrParams};

/// 混合器的分区统计。
pub struct HybridStats {
    pub n: usize,
    pub truth_sum: f64,
    pub sum: f64,
    pub pct: f64,
    pub err: f64,
    /// SSR 命中 / 出屏 / 走满 的像素数，以及判天给了天空的像素数
    pub ssr_hit: usize,
    pub ssr_off: usize,
    pub ssr_exh: usize,
    pub sky_px: usize,
    /// 接缝（SSR 区与探针区相邻的像素对）：混合结果的 |ΔL| p95 / p99
    pub seam_p95: f64,
    pub seam_p99: f64,
    /// 同一批接缝位置上，**真值自己**的 |ΔL| p95 —— 判"缝是否可见"的分母
    pub truth_seam_p95: f64,
    pub seams: usize,
    /// 本帧近似本身的耗时（mixed 的 ms 也只算近似）
    pub ms: f64,
    /// 真值那一路的耗时（只为成本口径透明，不参与判据）
    pub truth_ms: f64,
    /// 本帧平均羽化半径（像素；常数羽化时就是 feather_px，自适应时是 rough·tanθ 的均值）
    pub sigma_mean: f64,
    /// 第 29 格：误差按覆盖率分桶 —— 纯命中像素（frac≥0.99）的相对误差
    pub err_hit: f64,
    /// 纯兜底像素（frac≤0.01）的相对误差
    pub err_fb: f64,
    /// 混合像素（0.01<frac<0.99）的相对误差
    pub err_mix: f64,
    /// 三个桶的像素数
    pub n_hit: usize,
    pub n_fb: usize,
    pub n_mix: usize,
}

/// 第 18 格：软过渡的两个旋钮。
pub struct SoftParams {
    /// SSR 命中点离屏幕边缘小于这么多像素时，按"离边缘的距离"线性降权（0 = 硬切）
    pub feather_px: f32,
    /// 反射方向 y 分量落在 [0, band) 内时，把"天空"和"探针"按 smoothstep 混合（0 = 硬切）
    pub sky_band: f32,
}

impl Default for SoftParams {
    fn default() -> Self {
        SoftParams { feather_px: 0.0, sky_band: 0.0 }
    }
}

fn smoothstep01(x: f32) -> f32 {
    let t = x.clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

/// 量一帧**软过渡**混合反射：同样的真值/权重，只是机制交界处不再硬切。
///
/// 第 18 格实测：**屏幕边缘羽化 / 地平线软混对"走满 vs 命中"这条缝完全无效**
/// （地面镜 1.72× 一个点都没动）—— 因为那条缝离屏幕边缘很远，也不在地平线上。
///
/// 真正有效的是**按机制掩码做空间加权**：把 SSR 命中的颜色与掩码一起做可分离高斯模糊，
/// 归一化卷积（`G*(m·c) / G*m`）得到"局部 SSR 估计"，再按 `alpha = G*m / G*反射区`
/// 混进兜底色。交界带自然过渡 2–3 px，代价是两次可分离模糊（160×120 上 <5 ms）。
#[allow(clippy::too_many_arguments)]
pub fn measure_blend(
    cam: &Camera,
    s: &GiScene,
    gi: &GiImage,
    cube: &Cube,
    probe_c: Vec3,
    bmin: Vec3,
    bmax: Vec3,
    shade: &mut dyn FnMut(Vec3, Vec3, usize, &mut Rng) -> Vec3,
    refl_prim: usize,
    refl_n: Vec3,
    refl_cos: f32,
    f0: f32,
    prm: &SsrParams,
    sky_if_up: bool,
    soft: &SoftParams,
    panels: &mut MirrorPanels,
) -> HybridStats {
    let t0 = std::time::Instant::now();
    let mut rng = Rng(0x71c5);
    let w = gi.w;
    let h = gi.h;
    let npx = w * h;

    let mut truth = vec![Vec3::new(0.0, 0.0, 0.0); npx];
    let mut raw = vec![Vec3::new(0.0, 0.0, 0.0); npx];
    let mut frv = vec![0.0f32; npx];
    let mut fbr = vec![Vec3::new(0.0, 0.0, 0.0); npx];
    let mut tag = vec![0u8; npx];
    let mut ssr_hit = 0usize;
    let mut ssr_off = 0usize;
    let mut ssr_exh = 0usize;
    let mut sky_px = 0usize;
    let mut n = 0usize;

    for i in 0..npx {
        let nn = gi.normal[i];
        if gi.prim[i] != refl_prim || nn.dot(refl_n) < refl_cos {
            continue;
        }
        let p = gi.pos[i];
        let v = (p - cam.eye).normalize();
        let cos = v.dot(nn).abs();
        let fr = fresnel_dielectric(cos, f0);
        let rr = (v - nn * (2.0 * v.dot(nn))).normalize();

        let t = match s.trace(p + nn * 1e-4, rr) {
            Some(hit) => shade(hit.p, hit.n, hit.prim, &mut rng),
            None => s.sky,
        };

        // 兜底色（探针 / 天空，按 sky_band 软混）
        let probe_col = cube.sample(parallax_dir(p, rr, probe_c, bmin, bmax));
        let fb = if sky_if_up && rr.y > 0.0 {
            sky_px += 1;
            if soft.sky_band > 0.0 {
                let k = smoothstep01(rr.y / soft.sky_band);
                probe_col * (1.0 - k) + s.sky * k
            } else {
                s.sky
            }
        } else {
            probe_col
        };

        let (col, is_ssr) = match trace_ssr(cam, gi, p, nn, v, prm) {
            Ok(hit) => {
                ssr_hit += 1;
                (hit.color, 1u8)
            }
            Err(crate::ssr::SsrMiss::OffScreen) => {
                ssr_off += 1;
                (fb, 2u8)
            }
            Err(crate::ssr::SsrMiss::Exhausted) => {
                ssr_exh += 1;
                (fb, 2u8)
            }
        };

        truth[i] = Vec3::new(t.x * fr, t.y * fr, t.z * fr);
        raw[i] = col;
        fbr[i] = fb;
        frv[i] = fr;
        tag[i] = is_ssr;
        panels.truth[i] = truth[i];
        n += 1;
    }

    // ---- 软过渡：对 (掩码, SSR 颜色) 做归一化卷积 ----
    let mut hybrid = vec![Vec3::new(0.0, 0.0, 0.0); npx];
    for i in 0..npx {
        if tag[i] == 0 {
            continue;
        }
        hybrid[i] = Vec3::new(raw[i].x * frv[i], raw[i].y * frv[i], raw[i].z * frv[i]);
    }

    if soft.feather_px > 0.0 {
        let sigma: f32 = soft.feather_px.max(0.5);
        let rad = (3.0 * sigma).ceil() as isize;
        let mut kern = Vec::new();
        let mut ks = 0.0f32;
        for d in -rad..=rad {
            let wgt = (-(d * d) as f32 / (2.0 * sigma * sigma)).exp();
            kern.push(wgt);
            ks += wgt;
        }
        for v in kern.iter_mut() {
            *v /= ks;
        }

        let blur1 = |src: &Vec<f32>| -> Vec<f32> {
            let mut tmp = vec![0.0f32; npx];
            for y in 0..h {
                for x in 0..w {
                    let mut acc = 0.0f32;
                    for (ki, d) in (-rad..=rad).enumerate() {
                        let xx = x as isize + d;
                        if xx < 0 || xx >= w as isize {
                            continue;
                        }
                        acc += kern[ki] * src[y * w + xx as usize];
                    }
                    tmp[y * w + x] = acc;
                }
            }
            let mut out = vec![0.0f32; npx];
            for y in 0..h {
                for x in 0..w {
                    let mut acc = 0.0f32;
                    for (ki, d) in (-rad..=rad).enumerate() {
                        let yy = y as isize + d;
                        if yy < 0 || yy >= h as isize {
                            continue;
                        }
                        acc += kern[ki] * tmp[yy as usize * w + x];
                    }
                    out[y * w + x] = acc;
                }
            }
            out
        };

        // 掩码：m = SSR 命中，rf = 反射面
        let m: Vec<f32> = (0..npx).map(|i| if tag[i] == 1 { 1.0 } else { 0.0 }).collect();
        let rf: Vec<f32> = (0..npx).map(|i| if tag[i] != 0 { 1.0 } else { 0.0 }).collect();
        let mb = blur1(&m);
        let rfb = blur1(&rf);

        // 三个通道分别模糊 SSR 颜色（只在命中像素上有值）
        let mut scb = vec![Vec3::new(0.0, 0.0, 0.0); npx];
        for c in 0..3usize {
            let comp: Vec<f32> = (0..npx)
                .map(|i| {
                    if tag[i] != 1 {
                        return 0.0;
                    }
                    let val = raw[i];
                    if c == 0 {
                        val.x
                    } else if c == 1 {
                        val.y
                    } else {
                        val.z
                    }
                })
                .collect();
            let cb = blur1(&comp);
            for i in 0..npx {
                let val = cb[i];
                if c == 0 {
                    scb[i].x = val;
                } else if c == 1 {
                    scb[i].y = val;
                } else {
                    scb[i].z = val;
                }
            }
        }

        for i in 0..npx {
            if tag[i] == 0 {
                continue;
            }
            let alpha = if rfb[i] > 1e-6 { (mb[i] / rfb[i]).clamp(0.0, 1.0) } else { 0.0 };
            let ssr_soft = if mb[i] > 1e-9 {
                Vec3::new(scb[i].x / mb[i], scb[i].y / mb[i], scb[i].z / mb[i])
            } else {
                Vec3::new(0.0, 0.0, 0.0)
            };
            let fb = fbr[i];
            let mixed = fb * (1.0 - alpha) + ssr_soft * alpha;
            hybrid[i] = Vec3::new(mixed.x * frv[i], mixed.y * frv[i], mixed.z * frv[i]);
            panels.par[i] = hybrid[i];
        }
    } else {
        for i in 0..npx {
            if tag[i] != 0 {
                panels.par[i] = hybrid[i];
            }
        }
    }

    // ---- 统计 ----
    let mut truth_sum = 0.0f64;
    let mut sum = 0.0f64;
    let mut abs = 0.0f64;
    for i in 0..npx {
        if tag[i] == 0 {
            continue;
        }
        let tl = crate::gi::luma(truth[i]) as f64;
        let hl = crate::gi::luma(hybrid[i]) as f64;
        truth_sum += tl;
        sum += hl;
        abs += (hl - tl).abs();
    }

    // 接缝：左右/上下相邻、两者都是反射面、机制不同的像素对
    let mut seam_h = Vec::new();
    let mut seam_t = Vec::new();
    for y in 0..h {
        for x in 0..w {
            let i = y * w + x;
            if tag[i] == 0 {
                continue;
            }
            for (dx, dy) in [(1usize, 0usize), (0, 1)] {
                let j = (y + dy) * w + (x + dx);
                if j >= npx || tag[j] == 0 || tag[i] == tag[j] {
                    continue;
                }
                seam_h.push((crate::gi::luma(hybrid[i]) - crate::gi::luma(hybrid[j])).abs() as f64);
                seam_t.push((crate::gi::luma(truth[i]) - crate::gi::luma(truth[j])).abs() as f64);
            }
        }
    }
    let seams = seam_h.len();
    let ms = t0.elapsed().as_secs_f64() * 1000.0;

    HybridStats {
        n,
        truth_sum,
        sum,
        pct: if truth_sum > 1e-12 { sum / truth_sum * 100.0 } else { 0.0 },
        err: if truth_sum > 1e-12 { abs / truth_sum * 100.0 } else { 0.0 },
        ssr_hit,
        ssr_off,
        ssr_exh,
        sky_px,
        seam_p95: pct_of(&seam_h, 0.95),
        seam_p99: pct_of(&seam_h, 0.99),
        truth_seam_p95: pct_of(&seam_t, 0.95),
        seams,
        ms,
        truth_ms: 0.0,
        err_hit: 0.0,
        err_fb: 0.0,
        err_mix: 0.0,
        n_hit: 0,
        n_fb: 0,
        n_mix: 0,
        sigma_mean: 0.0,
    }
}

/// 第 20 格：**粗糙表面上的机制拼接**。
///
/// 第 18 格的软过渡按"机制掩码"做归一化卷积，但掩码是二值的（命中=1 / 兜底=0）。
/// 一旦把镜面换成 GGX 锥，每个像素的 K 根射线**各自**可能命中或被屏幕裁掉，
/// 于是"机制覆盖率"天然是连续量 `frac = 命中数 / K` —— 不需要再靠模糊去造 alpha。
/// 这一格就量：这个免费的 alpha 够不够，加不加 1 px 羽化，以及锥采样值不值那个成本。
#[derive(Clone, Copy)]
/// 第 20 格：**粗糙表面上的机制拼接**。
///
/// 第 18 格的软过渡按"机制掩码"做归一化卷积，但掩码是二值的（命中=1 / 兜底=0）。
/// 一旦把镜面换成 GGX 锥，每个像素的 K 根射线**各自**可能命中或被屏幕裁掉，
/// 于是"机制覆盖率"天然是连续量 `frac = 命中数 / K` —— 不需要再靠模糊去造 alpha。
/// 这一格就量：这个免费的 alpha 够不够，加不加 1 px 羽化，以及锥采样值不值那个成本。
pub struct MixParams {
    /// GGX 粗糙度（`alpha = rough²`）
    pub rough: f32,
    /// 每像素的 SSR 锥采样根数（1 = 镜面单射线，与第 18 格一致）
    pub cone: usize,
    /// 归一化卷积的羽化半径（0 = 直接用 `frac` 当 alpha）
    pub feather_px: f32,
    /// 真值的 GGX 采样数
    pub truth_cone: usize,
    /// SSR miss 时按反射方向判天
    pub sky_if_up: bool,
    /// 对照：把 `frac` 二值化（≥0.5 → 1），模拟"没有连续覆盖率可用"的硬掩码
    pub binary_mask: bool,
    /// 自适应羽化：`σ_i = feather_px + sigma_gain · rough · tanθ_i`（0 = 关闭，用常数 feather_px）
    pub sigma_gain: f32,
    /// σ 上限（像素）
    pub sigma_max: f32,
    /// SSR miss 时用哪个兜底估计器
    pub fb: Fb,
    /// 平面接管的权重：0 = 全探针，1 = 全平面（只有给了 planar 视图才生效）
    pub planar_w: f32,
    /// 逐像素自动权重：w = clamp((0.20 − rough)/0.05)，清漆交给平面、底漆交给探针
    pub auto_w: bool,
    /// 逐像素 albedo 权重：w = clamp((0.30 − alb)/0.10)，暗件交给平面、亮件交给探针
    pub alb_w: bool,
    /// 联合权重：w = max(alb 项, rough 项)，rough 项 = clamp((0.15 − rough)/0.05)
    pub joint_w: bool,
    /// 第 33 格：SSR 命中后**补环境项**（`buf.color + albedo/π × 探针环境(命中点)`）。
    /// 屏上缓冲渲染时 ambient 给 0，缺的就是这一项（第 32 格量出占 15% 里的 8.5 点）。
    pub reshade: bool,
    /// 命中重着色是否**整项重算**（太阳+gather 在命中点算，不只补环境项）。第 36 格。
    pub full_shade: bool,
    /// 兜底是否**关掉视差校正**（直接用 r 采 cube）。第 37 格。
    pub no_parallax: bool,
    /// 掠射天空项：|r.y|<0.40 时按 w=((0.40-r.y)/0.40)^1 * graze_mix 掺入额外源。第 41 格。
    pub graze_mix: f32,
    /// 掠射额外源：false=cube 采样（辐亮度），true=探针辐照度×albedo/π。
    pub graze_env: bool,
    /// 多方向兜底：>0 时，rough ≥ fb_switch 的像素在 miss 时改追 fb_n 条几何射线。第 43 格。
    pub fb_n: usize,
    /// 多方向兜底的启用粗糙度阈值。
    pub fb_switch: f32,
    /// 多方向兜底是否用**分层采样**（u1 分层 + 每像素随机偏移）。第 44 格。
    pub fb_strat: bool,
    /// 采样种子：真值用 `seed`、近似用 `seed+0x311c`。第 44 格做种子方差，默认 0x20a7。
    pub seed: u32,
    /// 锥采样每次的方向重采上限（默认 8，与 `rough::ggx_reflect` 一致）。第 45 格查拒绝截断。
    pub fb_tries: usize,
    /// 8 次重采都失败时：false=兜回镜面方向 r（现状），true=直接用探针值 fb。第 45 格。
    pub fb_fail_probe: bool,
    /// **真值锥与 SSR 锥**是否用入射语义的 GGX 采点（`rough::ggx_reflect_in`）。第 46 格。
    pub truth_fix: bool,
    /// **兜底锥**是否用入射语义。第 46 格。
    pub fb_fix: bool,
    /// `full_shade` 里命中点太阳辐照度的采样数（默认 8）。第 48 格。
    pub full_sun: usize,
    /// `full_shade` 的求值点：false=命中点（现状），true=命中像素中心。第 48 格。
    pub full_px_center: bool,
    /// **命中桶归因（诊断臂，不可上线）**：0=关；1=位置+法线+图元全换成真几何；
    /// 2=只换位置；3=只换法线+图元；4=真几何 + **真着色函数**。第 49 格。
    pub full_oracle: u8,
    /// **同随机流对照**：近似端改用与真值同一个种子。配合 `truth_cone == cone` 与
    /// `full_sun == 1` 时，两端抽到的方向逐像素完全相同 —— 误差归零就说明机器是自洽的，
    /// 剩下的全是蒙特卡洛。第 49 格。
    pub same_stream: bool,
    /// **入射语义分层采样**：0=关（随机 ggx_reflect_in）；1=真值锥与 SSR 锥都用；
    /// 2=只有 SSR 锥用（真值仍随机，用来判断噪声到底在哪一端）。第 50 格。
    pub strat_mode: u8,
    /// **羽化写法**：0=归一化卷积 `blur(ssr·frac)/blur(frac)`（现状，会把 ssr 图重糊一遍）；
    /// 1=只糊权重（`alpha=blur(frac)`，颜色不糊）；2=糊结果（先按 frac 混，再 blur 整张）。
    /// 第 52 格。
    pub feather_mode: u8,
}

/// 兜底估计器：探针（默认）/ 平面反射（只对真的平的面）
#[derive(Clone, Copy, PartialEq)]
pub enum Fb {
    Probe,
    Planar,
}

thread_local! {
    /// 命中桶归因：SSR 命中点与真几何命中点的距离（米）
    static ORACLE_D: std::cell::RefCell<Vec<f32>> = std::cell::RefCell::new(Vec::new());
    /// 真几何与 SSR 给的图元不一致的射线数
    static ORACLE_BAD: std::cell::Cell<usize> = std::cell::Cell::new(0);
    /// 参与统计的射线数（SSR 命中且真几何也命中）
    static ORACLE_N: std::cell::Cell<usize> = std::cell::Cell::new(0);
    /// SSR 说命中、真几何说不命中的射线数（SSR 假阳性）
    static ORACLE_FALSE: std::cell::Cell<usize> = std::cell::Cell::new(0);
}

fn oracle_reset() {
    ORACLE_D.with(|v| v.borrow_mut().clear());
    ORACLE_BAD.with(|c| c.set(0));
    ORACLE_N.with(|c| c.set(0));
    ORACLE_FALSE.with(|c| c.set(0));
}

/// 第 49 格的读数：`(位置误差 p50 mm, p95 mm, 图元不一致 %, SSR 假阳性数, 样本数)`。
pub fn oracle_stats() -> (f64, f64, f64, usize, usize) {
    let mut d = ORACLE_D.with(|v| v.borrow().clone());
    d.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
    let n = ORACLE_N.with(|c| c.get());
    let bad = ORACLE_BAD.with(|c| c.get());
    let fp = ORACLE_FALSE.with(|c| c.get());
    let pick = |q: f64| -> f64 {
        if d.is_empty() {
            return 0.0;
        }
        let i = ((d.len() - 1) as f64 * q).round() as usize;
        d[i] as f64 * 1000.0
    };
    (
        pick(0.50),
        pick(0.95),
        if n > 0 { bad as f64 / n as f64 * 100.0 } else { 0.0 },
        fp,
        n,
    )
}

impl MixParams {
    /// **定稿配置**（第 54 格）。反射混合器这条线（第 14–53 格）的结论全压在这一组数上：
    ///
    /// - 入射语义的 GGX 锥（`truth_fix` + `fb_fix`）：第 46 格，兜底桶 15.6% → 0.50%
    /// - 命中后**整项重算**（`reshade` + `full_shade`）：第 47 格，命中桶 14 点 → 1.5
    /// - 多方向兜底 `fb_n=8` 在 rough ≥ 0.15 上接管：第 43 格
    /// - 羽化**只糊权重**（`feather_mode=1`）：第 52 格，8 帧累积下边界 1.20% → 0.49%
    /// - 锥 8 根、真值 256 根：第 49 格（8 根已是边际拐点）
    ///
    /// 配 8 帧累积（每帧换种子）时：`.10/.20/.35 = 0.50 / 0.87 / 1.82%`。
    /// 这个构造函数是唯一真源 —— 报告里的数字都该能由它复现。
    pub fn finalized(rough: f32) -> MixParams {
        let mut m = MixParams::default();
        m.rough = rough;
        m.cone = 8;
        m.feather_px = 1.0;
        m.feather_mode = 1;
        m.truth_cone = 256;
        m.joint_w = true;
        m.fb_n = 8;
        m.fb_switch = 0.15;
        m.truth_fix = true;
        m.fb_fix = true;
        m.reshade = true;
        m.full_shade = true;
        m.full_sun = 8;
        m
    }
}

impl Default for MixParams {
    fn default() -> Self {
        MixParams {
            rough: 0.0,
            cone: 1,
            feather_px: 0.0,
            truth_cone: 1,
            sky_if_up: true,
            binary_mask: false,
            sigma_gain: 0.0,
            sigma_max: 4.0,
            fb: Fb::Probe,
            planar_w: 0.0,
            reshade: false,
            full_shade: false,
            no_parallax: false,
            graze_mix: 0.0,
            graze_env: false,
            fb_n: 0,
            fb_switch: 0.15,
            fb_strat: false,
            seed: 0x20a7,
            fb_tries: 8,
            fb_fail_probe: false,
            truth_fix: false,
            fb_fix: false,
            full_sun: 8,
            full_px_center: false,
            full_oracle: 0,
            same_stream: false,
            strat_mode: 0,
            feather_mode: 0,
            auto_w: false,
            alb_w: false,
            joint_w: false,
        }
    }
}

/// 量一帧"粗糙 + 机制拼接"：真值 = GGX 锥解析追线，近似 = SSR 锥 + 探针/天空兜底。
/// 返还的 `ms` 只算近似（真值耗时在 `truth_ms`），这样不同锥数的成本可以直接比。
#[allow(clippy::too_many_arguments)]
pub fn measure_rough_mix(
    cam: &Camera,
    s: &GiScene,
    gi: &GiImage,
    cube: &Cube,
    probe_c: Vec3,
    bmin: Vec3,
    bmax: Vec3,
    shade: &mut dyn FnMut(Vec3, Vec3, usize, &mut Rng) -> Vec3,
    refl_prim: usize,
    refl_n: Vec3,
    refl_cos: f32,
    f0: f32,
    prm: &SsrParams,
    mix: &MixParams,
    panels: &mut MirrorPanels,
) -> HybridStats {
    measure_rough_mix_fb(
        cam, s, gi, cube, probe_c, bmin, bmax, shade, refl_prim, refl_n, refl_cos, f0, prm, mix,
        None, None, panels,
    )
}

#[allow(clippy::too_many_arguments)]
pub fn measure_rough_mix_fb(
    cam: &Camera,
    s: &GiScene,
    gi: &GiImage,
    cube: &Cube,
    probe_c: Vec3,
    bmin: Vec3,
    bmax: Vec3,
    shade: &mut dyn FnMut(Vec3, Vec3, usize, &mut Rng) -> Vec3,
    refl_prim: usize,
    refl_n: Vec3,
    refl_cos: f32,
    f0: f32,
    prm: &SsrParams,
    mix: &MixParams,
    planar: Option<&[Vec3]>,
    rough_map: Option<&[f32]>,
    panels: &mut MirrorPanels,
) -> HybridStats {
    measure_rough_mix_impl(
        cam, s, gi, cube, probe_c, bmin, bmax, shade, refl_prim, refl_n, refl_cos, f0, prm, mix,
        planar, rough_map, None, panels, None,
    )
}

/// 第 27 格：多带一张**逐像素 albedo 图**（相当于 G-buffer 的 albedo 通道）。
/// `mix.alb_w` 打开时，`w = clamp((0.30 − alb)/0.10)` 逐像素决定"这一颗像素交给平面还是探针"。
#[allow(clippy::too_many_arguments)]
pub fn measure_rough_mix_alb(
    cam: &Camera,
    s: &GiScene,
    gi: &GiImage,
    cube: &Cube,
    probe_c: Vec3,
    bmin: Vec3,
    bmax: Vec3,
    shade: &mut dyn FnMut(Vec3, Vec3, usize, &mut Rng) -> Vec3,
    refl_prim: usize,
    refl_n: Vec3,
    refl_cos: f32,
    f0: f32,
    prm: &SsrParams,
    mix: &MixParams,
    planar: Option<&[Vec3]>,
    rough_map: Option<&[f32]>,
    alb_map: Option<&[f32]>,
    panels: &mut MirrorPanels,
) -> HybridStats {
    measure_rough_mix_impl(
        cam, s, gi, cube, probe_c, bmin, bmax, shade, refl_prim, refl_n, refl_cos, f0, prm, mix,
        planar, rough_map, alb_map, panels, None,
    )
}

#[allow(clippy::too_many_arguments)]
pub fn measure_rough_mix_alb_env(
    cam: &Camera,
    s: &GiScene,
    gi: &GiImage,
    cube: &Cube,
    probe_c: Vec3,
    bmin: Vec3,
    bmax: Vec3,
    shade: &mut dyn FnMut(Vec3, Vec3, usize, &mut Rng) -> Vec3,
    refl_prim: usize,
    refl_n: Vec3,
    refl_cos: f32,
    f0: f32,
    prm: &SsrParams,
    mix: &MixParams,
    planar: Option<&[Vec3]>,
    rough_map: Option<&[f32]>,
    alb_map: Option<&[f32]>,
    panels: &mut MirrorPanels,
    env: &dyn Fn(Vec3, Vec3) -> Vec3,
) -> HybridStats {
    measure_rough_mix_impl(
        cam, s, gi, cube, probe_c, bmin, bmax, shade, refl_prim, refl_n, refl_cos, f0, prm, mix,
        planar, rough_map, alb_map, panels, Some(env),
    )
}

#[allow(clippy::too_many_arguments)]
pub fn measure_rough_mix_impl(
    cam: &Camera,
    s: &GiScene,
    gi: &GiImage,
    cube: &Cube,
    probe_c: Vec3,
    bmin: Vec3,
    bmax: Vec3,
    shade: &mut dyn FnMut(Vec3, Vec3, usize, &mut Rng) -> Vec3,
    refl_prim: usize,
    refl_n: Vec3,
    refl_cos: f32,
    f0: f32,
    prm: &SsrParams,
    mix: &MixParams,
    planar: Option<&[Vec3]>,
    rough_map: Option<&[f32]>,
    alb: Option<&[f32]>,
    panels: &mut MirrorPanels,
    renv: Option<&dyn Fn(Vec3, Vec3) -> Vec3>,
) -> HybridStats {
    let (w, h) = (gi.w, gi.h);
    let npx = w * h;
    let alpha0 = (mix.rough * mix.rough).max(1e-4);
    let rpx = |i: usize| -> f32 { rough_map.map_or(mix.rough, |m| m[i]) };
    let k = mix.cone.max(1);
    let tk = mix.truth_cone.max(1);

    let mut truth = vec![Vec3::new(0.0, 0.0, 0.0); npx];
    let mut fbr = vec![Vec3::new(0.0, 0.0, 0.0); npx];
    let mut ssr = vec![Vec3::new(0.0, 0.0, 0.0); npx];
    let mut frac = vec![0.0f32; npx];
    let mut frv = vec![0.0f32; npx];
    let mut cospx = vec![0.0f32; npx];
    let mut n = 0usize;

    // ---- 第一遍：真值（GGX 锥解析追线）----
    let tt = std::time::Instant::now();
    let mut rng = Rng(mix.seed);
    for i in 0..npx {
        let nn = gi.normal[i];
        if gi.prim[i] != refl_prim || nn.dot(refl_n) < refl_cos {
            continue;
        }
        let p = gi.pos[i];
        let v = (p - cam.eye).normalize();
        let cos = v.dot(nn).abs();
        cospx[i] = cos;
        let fr = fresnel_dielectric(cos, f0);
        frv[i] = fr;
        let o = p + nn * 1e-4;
        let rp = rpx(i);
        let alpha_g = if rough_map.is_some() {
            (rp * rp).max(1e-4)
        } else {
            alpha0
        };
        let mut tacc = Vec3::new(0.0, 0.0, 0.0);
        for si in 0..tk {
            let r = if rp <= 1e-4 {
                (v - nn * (2.0 * v.dot(nn))).normalize()
            } else if mix.strat_mode == 1 {
                crate::rough::ggx_reflect_in_strat(&mut rng, nn, v, alpha_g, si, tk)
                    .unwrap_or_else(|| (v - nn * (2.0 * v.dot(nn))).normalize())
            } else if mix.truth_fix {
                crate::rough::ggx_reflect_in(&mut rng, nn, v, alpha_g)
                    .unwrap_or_else(|| (v - nn * (2.0 * v.dot(nn))).normalize())
            } else {
                crate::rough::ggx_reflect(&mut rng, nn, v, alpha_g)
                    .unwrap_or_else(|| (v - nn * (2.0 * v.dot(nn))).normalize())
            };
            let c = match s.trace(o, r) {
                Some(hi) => shade(hi.p, hi.n, hi.prim, &mut rng),
                None => s.sky,
            };
            tacc = tacc + c;
        }
        truth[i] = tacc * (fr / tk as f32);
        n += 1;
    }
    let truth_ms = tt.elapsed().as_secs_f64() * 1000.0;

    // ---- 第二遍：近似（SSR 锥 + 兜底）----
    let ta = std::time::Instant::now();
    let mut rng = Rng(if mix.same_stream {
        mix.seed
    } else {
        mix.seed.wrapping_add(0x311c)
    });
    if mix.full_oracle > 0 {
        oracle_reset();
    }
    let mut hit = 0usize;
    let mut off = 0usize;
    let mut exh = 0usize;
    let mut sky_px = 0usize;
    for i in 0..npx {
        if frv[i] <= 0.0 {
            continue;
        }
        let nn = gi.normal[i];
        let p = gi.pos[i];
        let v = (p - cam.eye).normalize();
        let rp = rpx(i);
        let alpha_g: f32 = if rough_map.is_some() {
            (rp * rp).max(1e-4)
        } else {
            alpha0
        };
        let fallback = |r: Vec3| -> (Vec3, bool) {
            if mix.fb == Fb::Planar {
                // 平面反射：同一屏幕像素的镜像视图就是这条射线的答案（与方向无关）
                if let Some(pv) = planar {
                    return (pv[i], r.y > 0.0);
                }
            }
            let dq = if mix.no_parallax {
                r
            } else {
                parallax_dir(p, r, probe_c, bmin, bmax)
            };
            let mut pc = if mix.sky_if_up && r.y > 0.0 {
                s.sky
            } else {
                cube.sample(dq)
            };
            if mix.graze_mix > 0.0 && r.y > 0.0 {
                let wg = ((0.40 - r.y) / 0.40).clamp(0.0, 1.0) * mix.graze_mix;
                if wg > 0.0 {
                    let extra = if mix.graze_env {
                        let e = renv.map_or(Vec3::new(0.0, 0.0, 0.0), |f| f(p, nn));
                        let a = s.prims[0].albedo;
                        Vec3::new(
                            a.x / std::f32::consts::PI * e.x,
                            a.y / std::f32::consts::PI * e.y,
                            a.z / std::f32::consts::PI * e.z,
                        )
                    } else {
                        cube.sample(dq)
                    };
                    pc = pc * (1.0 - wg) + extra * wg;
                }
            }
            // 按权重掺平面视图：w=1 退化成纯平面接管，w=0 退化成纯探针
            if let Some(pv) = planar {
                let w = if mix.joint_w {
                    let wa = alb.map_or(0.0, |m| ((0.30 - m[i]) / 0.10).clamp(0.0, 1.0));
                    let wr = ((0.15 - rp) / 0.05).clamp(0.0, 1.0);
                    wa.max(wr)
                } else if mix.alb_w {
                    alb.map_or(0.0, |m| ((0.30 - m[i]) / 0.10).clamp(0.0, 1.0))
                } else if mix.auto_w {
                    ((0.20 - rp) / 0.05).clamp(0.0, 1.0)
                } else {
                    mix.planar_w.clamp(0.0, 1.0)
                };
                if w > 0.0 {
                    return (pc * (1.0 - w) + pv[i] * w, r.y > 0.0);
                }
            }
            (pc, r.y > 0.0)
        };
        let mut hsum = Vec3::new(0.0, 0.0, 0.0);
        let mut fsum = Vec3::new(0.0, 0.0, 0.0);
        let mut hn = 0usize;
        let mut fn_ = 0usize;
        let mut first_r = Vec3::new(0.0, 0.0, 0.0);
        for si in 0..k {
            let r = if rp <= 1e-4 {
                (v - nn * (2.0 * v.dot(nn))).normalize()
            } else if mix.strat_mode >= 1 {
                crate::rough::ggx_reflect_in_strat(&mut rng, nn, v, alpha_g, si, k)
                    .unwrap_or_else(|| (v - nn * (2.0 * v.dot(nn))).normalize())
            } else if mix.truth_fix {
                crate::rough::ggx_reflect_in(&mut rng, nn, v, alpha_g)
                    .unwrap_or_else(|| (v - nn * (2.0 * v.dot(nn))).normalize())
            } else {
                crate::rough::ggx_reflect(&mut rng, nn, v, alpha_g)
                    .unwrap_or_else(|| (v - nn * (2.0 * v.dot(nn))).normalize())
            };
            if si == 0 {
                first_r = r;
            }
    // 多方向兜底（第 43 格）：rough ≥ fb_switch 时，miss 不再用探针/平面，而是追 fb_n 条锥方向取平均
    let fbv = |_i: usize, rp: f32, mix: &MixParams, s: &GiScene, p: Vec3, nn: Vec3, vv: Vec3,
               rng: &mut Rng, sh: &mut dyn FnMut(Vec3, Vec3, usize, &mut Rng) -> Vec3,
               r: Vec3, fb: Vec3| -> Vec3 {
        if mix.fb_n == 0 || rp < mix.fb_switch {
            return fb;
        }
        let alpha = (rp * rp).max(1e-4);
        let mut acc = Vec3::new(0.0, 0.0, 0.0);
        for kk in 0..mix.fb_n {
            let rr = if mix.fb_fix {
                crate::rough::ggx_reflect_in_tries(rng, nn, vv, alpha, mix.fb_tries)
            } else if mix.fb_strat {
                ggx_reflect_strat(rng, nn, vv, alpha, kk, mix.fb_n)
            } else {
                ggx_reflect_tries(rng, nn, vv, alpha, mix.fb_tries)
            };
            let rr = match rr {
                Some(d) => d,
                // 重采全失败：现状兜回镜面方向 r；第 45 格可改成直接用探针值（不掺假射线）
                None if mix.fb_fail_probe => return fb,
                None => r,
            };
            let c = match s.trace(p + nn * 1e-4, rr) {
                Some(h) => sh(h.p, h.n, h.prim, rng),
                None => s.sky,
            };
            acc = acc + c;
        }
        acc * (1.0 / mix.fb_n as f32)
    };
            let (fb, is_sky) = fallback(r);
            if is_sky {
                sky_px += 1;
            }
            match crate::ssr::trace_ssr_dir(cam, gi, p, nn, r, prm) {
                Ok(t) => {
                    hit += 1;
                    let mut c = t.color;
                    if mix.reshade {
                        let hp = gi.prim[t.idx];
                        if hp < s.prims.len() {
                            let hpos = if mix.full_px_center { gi.pos[t.idx] } else { p + r * t.t };
                            let hn2 = gi.normal[t.idx];
                            // 只认探针辐照度（SH9）。cube 存的是辐亮度，π·L 会严重过冲（实测 43.8%）。
                            let _ = (probe_c, bmin, bmax);
                            if let Some(f) = renv {
                                let e = f(hpos, hn2);
                                let a = s.prims[hp].albedo;
                                if mix.full_shade {
                                    let e0 = s.sun_irradiance(hpos, hn2, mix.full_sun.max(1), &mut rng);
                                    let ei = s.gather(hpos, hn2);
                                    c = Vec3::new(
                                        a.x / std::f32::consts::PI * (e0.x + ei.x + e.x),
                                        a.y / std::f32::consts::PI * (e0.y + ei.y + e.y),
                                        a.z / std::f32::consts::PI * (e0.z + ei.z + e.z),
                                    );
                                } else {
                                    c = c
                                        + Vec3::new(
                                            a.x / std::f32::consts::PI * e.x,
                                            a.y / std::f32::consts::PI * e.y,
                                            a.z / std::f32::consts::PI * e.z,
                                        );
                                }
                            }
                        }
                    }
                    // ---- 第 49 格：命中桶归因（诊断臂，不可上线）----
                    // `full_shade` 本来就是"每条锥射线在自己的命中点着色"（不是镜像点），
                    // 所以剩下的差异只有三处：命中点位置、命中面法线、命中面图元（决定 albedo）。
                    // 这里逐项把这三样换成真几何，量出各自占多少。
                    if mix.full_oracle > 0 && mix.full_shade {
                        let hs = p + r * t.t;
                        let hp_buf = gi.prim[t.idx];
                        let hn_buf = gi.normal[t.idx];
                        match s.trace(p + nn * 1e-4, r) {
                            Some(hh) if mix.full_oracle == 4 => {
                                // 模式 4：几何换真、**着色函数也换真**（直调用真值那条 `shade`）。
                                // 这样与真值只剩"射线方向不同"一项差异。
                                ORACLE_D.with(|v| v.borrow_mut().push((hh.p - (p + r * t.t)).length()));
                                ORACLE_N.with(|c| c.set(c.get() + 1));
                                if gi.prim[t.idx] != hh.prim {
                                    ORACLE_BAD.with(|c| c.set(c.get() + 1));
                                }
                                c = shade(hh.p, hh.n, hh.prim, &mut rng);
                            }
                            Some(hh) => {
                                let op = if mix.full_oracle == 2 { hp_buf } else { hh.prim };
                                let on = if mix.full_oracle == 2 { hn_buf } else { hh.n };
                                let opos = if mix.full_oracle == 3 { hs } else { hh.p };
                                ORACLE_D.with(|v| v.borrow_mut().push((hh.p - hs).length()));
                                ORACLE_N.with(|c| c.set(c.get() + 1));
                                if hp_buf != hh.prim {
                                    ORACLE_BAD.with(|c| c.set(c.get() + 1));
                                }
                                if op < s.prims.len() {
                                    let a = s.prims[op].albedo;
                                    let e0 = s.sun_irradiance(opos, on, mix.full_sun.max(1), &mut rng);
                                    let ei = s.gather(opos, on);
                                    let ee = renv.map_or(Vec3::new(0.0, 0.0, 0.0), |f| f(opos, on));
                                    c = Vec3::new(
                                        a.x / std::f32::consts::PI * (e0.x + ei.x + ee.x),
                                        a.y / std::f32::consts::PI * (e0.y + ei.y + ee.y),
                                        a.z / std::f32::consts::PI * (e0.z + ei.z + ee.z),
                                    );
                                }
                            }
                            None => {
                                ORACLE_FALSE.with(|c| c.set(c.get() + 1));
                            }
                        }
                    }
                    hsum = hsum + c;
                    hn += 1;
                }
                Err(crate::ssr::SsrMiss::OffScreen) => {
                    off += 1;
                    fsum = fsum + fbv(i, rp, mix, s, p, nn, v, &mut rng, shade, r, fb);
                    fn_ += 1;
                }
                Err(crate::ssr::SsrMiss::Exhausted) => {
                    exh += 1;
                    fsum = fsum + fbv(i, rp, mix, s, p, nn, v, &mut rng, shade, r, fb);
                    fn_ += 1;
                }
            }
        }
        let fb_mean = if fn_ > 0 {
            fsum * (1.0 / fn_ as f32)
        } else {
            fallback(first_r).0
        };
        let ssr_mean = if hn > 0 {
            hsum * (1.0 / hn as f32)
        } else {
            fb_mean
        };
        let mut f = hn as f32 / k as f32;
        if mix.binary_mask {
            f = if f >= 0.5 { 1.0 } else { 0.0 };
        }
        fbr[i] = fb_mean;
        ssr[i] = ssr_mean;
        frac[i] = f;
    }
    let approx_ms = ta.elapsed().as_secs_f64() * 1000.0;

    // ---- 机制权重：直接用 frac（feather=0）或对 frac 做归一化卷积 ----
    let mut alpha = frac.clone();
    let mut soft_ssr = ssr.clone();
    // 自适应羽化：σ 随锥的屏幕投影扩张（掠射时 tanθ 很大 → σ 大）
    let sig: Vec<f32> = (0..npx)
        .map(|i| {
            if mix.sigma_gain > 0.0 && cospx[i] > 1e-3 {
                let tan =
                    (1.0 - cospx[i] * cospx[i]).max(0.0).sqrt() / cospx[i].max(1e-3);
                (mix.feather_px + mix.sigma_gain * mix.rough * tan)
                    .clamp(0.5, mix.sigma_max.max(0.5))
            } else {
                mix.feather_px
            }
        })
        .collect();

    let mut preblur: Option<Vec<Vec3>> = None;
    if mix.feather_px > 0.0 || mix.sigma_gain > 0.0 {
        // σ 量化到 0.25 一档，预计算归一化核（避免每像素都算 exp）
        const NB: usize = 40;
        let mut table: Vec<(isize, Vec<f32>)> = Vec::new();
        for b in 0..NB {
            let sg = 0.25 * (b + 1) as f32;
            let rad = (3.0 * sg).ceil() as isize;
            let mut ks = 0.0f32;
            let mut wts = Vec::new();
            for d in -rad..=rad {
                let v = (-(d * d) as f32 / (2.0 * sg * sg)).exp();
                wts.push(v);
                ks += v;
            }
            for v in wts.iter_mut() {
                *v /= ks;
            }
            table.push((rad, wts));
        }
        let pick = |sg: f32| -> usize {
            (((sg.max(0.25) / 0.25).round() as usize).clamp(1, NB)) - 1
        };

        let blur = |src: &Vec<Vec3>| -> Vec<Vec3> {
            let mut tmp = vec![Vec3::new(0.0, 0.0, 0.0); npx];
            for y in 0..h {
                for x in 0..w {
                    let i = y * w + x;
                    let (rad, k) = &table[pick(sig[i])];
                    let mut acc = Vec3::new(0.0, 0.0, 0.0);
                    for (ki, d) in (-*rad..=*rad).enumerate() {
                        let xx = x as isize + d;
                        if xx < 0 || xx >= w as isize {
                            continue;
                        }
                        acc = acc + src[y * w + xx as usize] * k[ki];
                    }
                    tmp[i] = acc;
                }
            }
            let mut out = vec![Vec3::new(0.0, 0.0, 0.0); npx];
            for y in 0..h {
                for x in 0..w {
                    let i = y * w + x;
                    let (rad, k) = &table[pick(sig[i])];
                    let mut acc = Vec3::new(0.0, 0.0, 0.0);
                    for (ki, d) in (-*rad..=*rad).enumerate() {
                        let yy = y as isize + d;
                        if yy < 0 || yy >= h as isize {
                            continue;
                        }
                        acc = acc + tmp[yy as usize * w + x] * k[ki];
                    }
                    out[i] = acc;
                }
            }
            out
        };

        let sc: Vec<Vec3> = (0..npx).map(|i| ssr[i] * frac[i]).collect();
        let mm = blur(&(0..npx).map(|i| Vec3::new(frac[i], 0.0, 0.0)).collect::<Vec<_>>());
        let rf = blur(&(0..npx)
            .map(|i| {
                if frv[i] > 0.0 {
                    Vec3::new(1.0, 0.0, 0.0)
                } else {
                    Vec3::new(0.0, 0.0, 0.0)
                }
            })
            .collect::<Vec<_>>());
        let cc = blur(&sc);
        for i in 0..npx {
            if frv[i] <= 0.0 {
                continue;
            }
            let mb = mm[i].x;
            let rb = rf[i].x.max(1e-6);
            alpha[i] = (mb / rb).clamp(0.0, 1.0);
            soft_ssr[i] = match mix.feather_mode {
                // 1：只糊权重，颜色一点不动（软过渡还在，但不再把 ssr 图重糊一遍）
                1 => ssr[i],
                // 2：颜色按 frac 先混，最后整张再糊（当纯去噪器用）
                2 => ssr[i],
                _ => {
                    if mb > 1e-6 {
                        cc[i] * (1.0 / mb)
                    } else {
                        fbr[i]
                    }
                }
            };
        }
        if mix.feather_mode == 2 {
            // 标准 masked blur：先乘掩码再除回去，否则会把掩码外的 0 糊进来（第一版就踩了这个坑，边界 29%）
            let pre: Vec<Vec3> = (0..npx)
                .map(|i| (fbr[i] * (1.0 - frac[i]) + ssr[i] * frac[i]) * frv[i])
                .collect();
            let mb2 = blur(&(0..npx).map(|i| Vec3::new(frv[i], 0.0, 0.0)).collect::<Vec<_>>());
            let bl = blur(&pre);
            let out: Vec<Vec3> = (0..npx)
                .map(|i| {
                    let d = mb2[i].x.max(1e-6);
                    bl[i] * (1.0 / d)
                })
                .collect();
            preblur = Some(out);
            for i in 0..npx {
                alpha[i] = frac[i];
            }
        }
        // 记录平均 σ，供报告用（放在 stats 里没有字段，先打进 panels 的忽略位）
        let _ = &sig;
    }

    let mut hybrid = vec![Vec3::new(0.0, 0.0, 0.0); npx];
    for i in 0..npx {
        if frv[i] <= 0.0 {
            continue;
        }
        let a = alpha[i];
        let mixed = if let Some(pb) = preblur.as_ref() {
            pb[i]
        } else {
            fbr[i] * (1.0 - a) + soft_ssr[i] * a
        };
        hybrid[i] = Vec3::new(mixed.x * frv[i], mixed.y * frv[i], mixed.z * frv[i]);
    }

    // ---- 统计 ----
    let mut truth_sum = 0.0f64;
    let mut sum = 0.0f64;
    let mut abs = 0.0f64;
    let (mut th_h, mut ab_h) = (0.0f64, 0.0f64);
    let (mut th_f, mut ab_f) = (0.0f64, 0.0f64);
    let (mut th_m, mut ab_m) = (0.0f64, 0.0f64);
    let (mut n_hit, mut n_fb, mut n_mix) = (0usize, 0usize, 0usize);
    for i in 0..npx {
        if frv[i] <= 0.0 {
            continue;
        }
        let tl = crate::gi::luma(truth[i]) as f64;
        let hl = crate::gi::luma(hybrid[i]) as f64;
        truth_sum += tl;
        sum += hl;
        abs += (hl - tl).abs();
        let d = (hl - tl).abs();
        if frac[i] >= 0.99 {
            n_hit += 1;
            th_h += tl;
            ab_h += d;
        } else if frac[i] <= 0.01 {
            n_fb += 1;
            th_f += tl;
            ab_f += d;
        } else {
            n_mix += 1;
            th_m += tl;
            ab_m += d;
        }
    }
    let pct3 = |a: f64, t: f64| if t > 1e-12 { a / t * 100.0 } else { 0.0 };

    // 接缝：相邻像素之间"机制覆盖率"差 ≥0.5 的位置（边界定义从"掩码不同"改成"覆盖率跳变"）
    let mut seam_h = Vec::new();
    let mut seam_t = Vec::new();
    for y in 0..h {
        for x in 0..w {
            let i = y * w + x;
            if frv[i] <= 0.0 {
                continue;
            }
            for (dx, dy) in [(1usize, 0usize), (0, 1)] {
                let j = (y + dy) * w + (x + dx);
                if j >= npx || frv[j] <= 0.0 {
                    continue;
                }
                if (frac[i] - frac[j]).abs() < 0.5 {
                    continue;
                }
                seam_h.push((crate::gi::luma(hybrid[i]) - crate::gi::luma(hybrid[j])).abs() as f64);
                seam_t.push((crate::gi::luma(truth[i]) - crate::gi::luma(truth[j])).abs() as f64);
            }
        }
    }
    let seams = seam_h.len();

    panels.truth = truth.clone();
    panels.par = hybrid.clone();

    HybridStats {
        n,
        truth_sum,
        sum,
        pct: if truth_sum > 1e-12 { sum / truth_sum * 100.0 } else { 0.0 },
        err: if truth_sum > 1e-12 { abs / truth_sum * 100.0 } else { 0.0 },
        ssr_hit: hit,
        ssr_off: off,
        ssr_exh: exh,
        sky_px,
        seam_p95: pct_of(&seam_h, 0.95),
        seam_p99: pct_of(&seam_h, 0.99),
        truth_seam_p95: pct_of(&seam_t, 0.95),
        seams,
        ms: approx_ms,
        truth_ms,
        err_hit: pct3(ab_h, th_h),
        err_fb: pct3(ab_f, th_f),
        err_mix: pct3(ab_m, th_m),
        n_hit,
        n_fb,
        n_mix,
        sigma_mean: {
            let cnt = sig.iter().filter(|v| **v > 0.0).count().max(1);
            sig.iter().filter(|v| **v > 0.0).map(|v| *v as f64).sum::<f64>() / cnt as f64
        },
    }
}

fn pct_of(v: &[f64], q: f64) -> f64 {
    if v.is_empty() {
        return 0.0;
    }
    let mut s = v.to_vec();
    s.sort_by(|a, b| a.partial_cmp(b).unwrap());
    let k = ((s.len() - 1) as f64 * q).round() as usize;
    s[k]
}

/// 量一帧混合反射：真值（解析）+ 混合（SSR → 探针）。
#[allow(clippy::too_many_arguments)]
pub fn measure_hybrid(
    cam: &Camera,
    s: &GiScene,
    gi: &GiImage,
    cube: &Cube,
    probe_c: Vec3,
    bmin: Vec3,
    bmax: Vec3,
    shade: &mut dyn FnMut(Vec3, Vec3, usize, &mut Rng) -> Vec3,
    refl_prim: usize,
    refl_n: Vec3,
    refl_cos: f32,
    f0: f32,
    prm: &SsrParams,
    // 走满/出屏时按反射方向判天：朝上就给天空，否则查探针。
    // 关掉它 = 一律查探针（会在掠射镜面上整体偏亮，这一格量出来给 142%）
    sky_if_up: bool,
    panels: &mut MirrorPanels,
) -> HybridStats {
    let t0 = std::time::Instant::now();
    let mut rng = Rng(0x71c5);
    let w = gi.w;
    let mut n = 0usize;
    let mut truth_sum = 0.0f64;
    let mut sum = 0.0f64;
    let mut abs = 0.0f64;
    let mut ssr_hit = 0usize;
    let mut ssr_off = 0usize;
    let mut ssr_exh = 0usize;
    let mut sky_px = 0usize;
    // 机制标签：0 = 非反射面，1 = SSR，2 = 探针
    let mut tag = vec![0u8; w * gi.h];
    let mut hybrid = vec![Vec3::new(0.0, 0.0, 0.0); w * gi.h];
    let mut truth = vec![Vec3::new(0.0, 0.0, 0.0); w * gi.h];

    for i in 0..w * gi.h {
        let nn = gi.normal[i];
        if gi.prim[i] != refl_prim || nn.dot(refl_n) < refl_cos {
            continue;
        }
        let p = gi.pos[i];
        let v = (p - cam.eye).normalize();
        let cos = v.dot(nn).abs();
        let fr = fresnel_dielectric(cos, f0);
        let rr = (v - nn * (2.0 * v.dot(nn))).normalize();

        let t = match s.trace(p + nn * 1e-4, rr) {
            Some(h) => shade(h.p, h.n, h.prim, &mut rng),
            None => s.sky,
        };
        let tr = Vec3::new(t.x * fr, t.y * fr, t.z * fr);

        let (col, is_ssr) = match trace_ssr(cam, gi, p, nn, v, prm) {
            Ok(h) => {
                ssr_hit += 1;
                (h.color, 1u8)
            }
            Err(crate::ssr::SsrMiss::OffScreen) => {
                ssr_off += 1;
                if sky_if_up && rr.y > 0.0 {
                    sky_px += 1;
                    (s.sky, 3u8)
                } else {
                    (cube.sample(parallax_dir(p, rr, probe_c, bmin, bmax)), 2u8)
                }
            }
            Err(crate::ssr::SsrMiss::Exhausted) => {
                ssr_exh += 1;
                if sky_if_up && rr.y > 0.0 {
                    sky_px += 1;
                    (s.sky, 3u8)
                } else {
                    (cube.sample(parallax_dir(p, rr, probe_c, bmin, bmax)), 2u8)
                }
            }
        };
        let hc = Vec3::new(col.x * fr, col.y * fr, col.z * fr);

        hybrid[i] = hc;
        truth[i] = tr;
        tag[i] = is_ssr;
        panels.truth[i] = tr;
        panels.par[i] = hc;

        let tl = crate::gi::luma(tr) as f64;
        truth_sum += tl;
        sum += crate::gi::luma(hc) as f64;
        abs += (crate::gi::luma(hc) as f64 - tl).abs();
        n += 1;
    }

    // 接缝：左右/上下相邻、两者都是反射面、机制不同的像素对
    let mut seam_h = Vec::new();
    let mut seam_t = Vec::new();
    for y in 0..gi.h {
        for x in 0..w {
            let i = y * w + x;
            if tag[i] == 0 {
                continue;
            }
            for (dx, dy) in [(1usize, 0usize), (0, 1)] {
                let j = (y + dy) * w + (x + dx);
                if j >= w * gi.h || tag[j] == 0 {
                    continue;
                }
                if tag[i] == tag[j] {
                    continue;
                }
                let a = crate::gi::luma(hybrid[i]);
                let b = crate::gi::luma(hybrid[j]);
                seam_h.push((a - b).abs() as f64);
                let a2 = crate::gi::luma(truth[i]);
                let b2 = crate::gi::luma(truth[j]);
                seam_t.push((a2 - b2).abs() as f64);
            }
        }
    }
    let seams = seam_h.len();
    let ms = t0.elapsed().as_secs_f64() * 1000.0;
    HybridStats {
        n,
        truth_sum,
        sum,
        pct: if truth_sum > 1e-12 { sum / truth_sum * 100.0 } else { 0.0 },
        err: if truth_sum > 1e-12 { abs / truth_sum * 100.0 } else { 0.0 },
        ssr_hit,
        ssr_off,
        ssr_exh,
        sky_px,
        seam_p95: pct_of(&seam_h, 0.95),
        seam_p99: pct_of(&seam_h, 0.99),
        truth_seam_p95: pct_of(&seam_t, 0.95),
        seams,
        ms,
        truth_ms: 0.0,
        err_hit: 0.0,
        err_fb: 0.0,
        err_mix: 0.0,
        n_hit: 0,
        n_fb: 0,
        n_mix: 0,
        sigma_mean: 0.0,
    }
}

/// 分层 GGX 采样（第 44 格）：把 `u1`（极角）切成 `kn` 份、第 `k` 份取中点，再叠一个
/// 每像素随机偏移（Cranley–Patterson 旋转）；方位角走黄金比序列。与 `ggx_reflect` 同分布，
/// 但同一像素的 `kn` 条射线在极角上互不重叠 —— 方差显著低于纯随机，均值不变。
pub fn ggx_reflect_strat(rng: &mut Rng, n: Vec3, v: Vec3, alpha: f32, k: usize, kn: usize) -> Option<Vec3> {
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
    for _ in 0..8 {
        let u1 = (o1 + (k as f32 + 0.5) / kn as f32).fract().max(1e-6);
        let u2 = (o2 + k as f32 * 0.618_033_99).fract();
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
            continue;
        }
        return Some(r);
    }
    None
}

/// 与 `rough::ggx_reflect` 同算法，但重采上限可调（第 45 格查"拒绝截断"）。
pub fn ggx_reflect_tries(rng: &mut Rng, n: Vec3, v: Vec3, alpha: f32, tries: usize) -> Option<Vec3> {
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
        let vm = v.dot(m);
        if vm <= 1e-4 {
            continue;
        }
        let r = (v - m * (2.0 * vm)).normalize();
        if r.dot(n) >= -1e-4 {
            continue;
        }
        return Some(r);
    }
    None
}

/// 拒绝统计（第 45 格）：一次采样尝试里，`vm<=0`（背面微表面）/`r 折回表面上方`/成功 各占多少，
/// 以及 `tries` 次全失败的比例。纯诊断，不参与渲染。
pub fn ggx_reject_counts(rng: &mut Rng, n: Vec3, v: Vec3, alpha: f32, calls: usize, tries: usize) -> (u64, u64, u64, u64) {
    let a2 = alpha * alpha;
    let t1 = if n.x.abs() < 0.9 {
        Vec3::new(0.0, -n.z, n.y).normalize()
    } else {
        Vec3::new(-n.z, 0.0, n.x).normalize()
    };
    let t2 = n.cross(t1);
    let (mut att, mut rej_vm, mut rej_up, mut fails) = (0usize, 0usize, 0usize, 0usize);
    for _ in 0..calls {
        let mut done = false;
        for _ in 0..tries.max(1) {
            att += 1;
            let u1 = rng.next().max(1e-6);
            let u2 = rng.next();
            let cos_t = ((1.0 - u1) / (1.0 + (a2 - 1.0) * u1)).sqrt().clamp(0.0, 1.0);
            let sin_t = (1.0 - cos_t * cos_t).max(0.0).sqrt();
            let phi = std::f32::consts::TAU * u2;
            let m = (t1 * (sin_t * phi.cos()) + t2 * (sin_t * phi.sin()) + n * cos_t).normalize();
            let vm = v.dot(m);
            if vm <= 1e-4 {
                rej_vm += 1;
                continue;
            }
            let r = (v - m * (2.0 * vm)).normalize();
            if r.dot(n) >= -1e-4 {
                rej_up += 1;
                continue;
            }
            done = true;
            break;
        }
        if !done {
            fails += 1;
        }
    }
    (att as u64, rej_vm as u64, rej_up as u64, fails as u64)
}

/// 拒绝统计的百分比包装（(平均尝试, 背面%, 折回%, 全失败%)）。
pub fn ggx_reject_stats(rng: &mut Rng, n: Vec3, v: Vec3, alpha: f32, calls: usize, tries: usize) -> (f64, f64, f64, f64) {
    let (att, rvm, rup, fails) = ggx_reject_counts(rng, n, v, alpha, calls, tries);
    let f = |x: u64| x as f64 / att.max(1) as f64 * 100.0;
    (att as f64 / calls.max(1) as f64, f(rvm), f(rup), fails as f64 / calls.max(1) as f64 * 100.0)
}
