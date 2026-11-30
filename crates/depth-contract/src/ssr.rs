// 第 14 格：屏幕空间反射（SSR）
//
// GI 那一路已经收口：221 片 91.5%、884 片 101%，核侧再怎么积也只值半点。
// 但「写实感」在车体上还有一块完全没做的东西：**金属和清漆要反射别的东西进来**。
// IBL（第 7 格）给的是"环境"，它只知道自己朝向哪，不知道视野里有什么 ——
// 一辆车停在墙边，车身反射里该有那堵墙和地面，IBL 给不出来。
//
// SSR 的做法是：拿**这一帧已经渲好的颜色 + 深度**当反射源，沿反射方向在屏幕空间里 march。
// 它是所有实时引擎里金属感的来源，也是所有实时引擎里伪影的来源。这一格把它能有多准、
// 在哪里必然错，量出来。
//
// 参照（truth）不近似：反射方向是解析的（`GiScene::trace`），打到哪块面、那点上多亮，
// 全部用**同一套**辐射度模型算（太阳 + 环境 + 弹射），和屏幕里那一帧同一个口径。
// 所以这一格测的是"屏幕空间 vs 解析光线"的差，不是"GI 模型准不准"的差。

use crate::gi::GiImage;
use crate::math::Vec3;
use crate::scene::Camera;

/// SSR 的旋钮。全部可关，便于逐个量化。
#[derive(Clone, Copy, Debug)]
pub struct SsrParams {
    /// 一级 march 的步数（几何步长，近密远疏）
    pub steps: usize,
    /// 最远距离（m）。超过就放弃
    pub max_dist: f32,
    /// 命中厚度带（m）：射线钻到表面后面多少以内算"打到"
    pub thickness: f32,
    /// 命中后二分细化的次数
    pub refine: usize,
    /// 跳过"反射面自己反射自己"（共面命中）。关掉它就能看到掠射带那一片假命中。
    pub skip_coplanar: bool,
}

impl Default for SsrParams {
    fn default() -> Self {
        SsrParams { steps: 48, max_dist: 40.0, thickness: 0.05, refine: 5, skip_coplanar: true }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SsrMiss {
    /// 射线走出了屏幕（这是 SSR 的**结构性**缺陷：屏幕外的东西它看不见）
    OffScreen,
    /// 走满步数/距离还没打到
    Exhausted,
}

#[derive(Clone, Copy, Debug)]
pub struct SsrHit {
    /// 命中的像素下标
    pub idx: usize,
    /// 沿反射方向的命中距离
    pub t: f32,
    /// 该像素的颜色（双线性）
    pub color: Vec3,
}

/// 把一个世界点投到屏幕：返回 (像素 x, 像素 y, 视空间深度)。
/// `z <= 0` 表示在相机背后，返回 None。
pub fn project(cam: &Camera, p: Vec3) -> Option<(f32, f32, f32)> {
    let (r, u, f) = cam.basis();
    let fc = cam.focal();
    let d = p - cam.eye;
    let z = d.dot(f);
    if z <= 1e-4 {
        return None;
    }
    let cx = cam.w as f32 * 0.5;
    let cy = cam.h as f32 * 0.5;
    Some((d.dot(r) / z * fc + cx, -d.dot(u) / z * fc + cy, z))
}

/// 视空间深度（不做投影，纯标量）
#[inline]
pub fn view_depth(cam: &Camera, p: Vec3) -> f32 {
    let (_r, _u, f) = cam.basis();
    (p - cam.eye).dot(f)
}

/// 在 `buf` 上取颜色（双线性；越界取最近）。
pub fn sample_bilinear(buf: &GiImage, x: f32, y: f32) -> Vec3 {
    let w = buf.w as f32;
    let h = buf.h as f32;
    let x = x.clamp(0.0, w - 1.001);
    let y = y.clamp(0.0, h - 1.001);
    let (x0, y0) = (x.floor() as usize, y.floor() as usize);
    let (fx, fy) = (x - x0 as f32, y - y0 as f32);
    let at = |ix: usize, iy: usize| buf.rgb[iy * buf.w + ix];
    let a = at(x0, y0);
    let b = at(x0 + 1, y0);
    let c = at(x0, y0 + 1);
    let d = at(x0 + 1, y0 + 1);
    let ab = Vec3::new(
        a.x * (1.0 - fx) + b.x * fx,
        a.y * (1.0 - fx) + b.y * fx,
        a.z * (1.0 - fx) + b.z * fx,
    );
    let cd = Vec3::new(
        c.x * (1.0 - fx) + d.x * fx,
        c.y * (1.0 - fx) + d.y * fx,
        c.z * (1.0 - fx) + d.z * fx,
    );
    Vec3::new(
        ab.x * (1.0 - fy) + cd.x * fy,
        ab.y * (1.0 - fy) + cd.y * fy,
        ab.z * (1.0 - fy) + cd.z * fy,
    )
}

/// 屏幕空间 march。
///
/// `v` 是"眼睛 → 反射点"的单位方向，`n` 是反射面法线。反射方向 `r = v − 2(v·n)n`。
///
/// 判据用**深度穿越 + 厚度带**：
/// 射线从"表面之前"跨到"表面之后"，且越过的深度不超过 `thickness`，才算打到；
/// 越过太深就当成从物体背后擦过去了（单层深度图分不清"薄片"和"实心"）。
/// 这条判据是 SSR 那批伪影（拉伸、贴着轮廓的亮边、看不见的背面）的总闸门。
pub fn trace_ssr(
    cam: &Camera,
    buf: &GiImage,
    p: Vec3,
    n: Vec3,
    v: Vec3,
    prm: &SsrParams,
) -> Result<SsrHit, SsrMiss> {
    let rr = (v - n * (2.0 * v.dot(n))).normalize();
    trace_ssr_dir(cam, buf, p, n, rr, prm)
}

/// 同上，但**直接给反射方向** —— 粗糙度锥采样时每一根射线都有自己的方向。
pub fn trace_ssr_dir(
    cam: &Camera,
    buf: &GiImage,
    p: Vec3,
    n: Vec3,
    rr: Vec3,
    prm: &SsrParams,
) -> Result<SsrHit, SsrMiss> {
    let w = buf.w;
    let h = buf.h;
    // 从反射面上抬起一点，别立刻打到自己
    let t0 = 0.01f32;
    let steps = prm.steps.max(4) as f32;
    // 几何步长：近处细、远处粗，正好在 steps 步内覆盖 t0 → max_dist
    let ratio = (prm.max_dist / t0).powf(1.0 / steps);
    let mut t = t0;
    let mut prev_t = t0;
    let mut prev_behind = false;
    for _ in 0..prm.steps {
        t *= ratio;
        if t > prm.max_dist {
            return Err(SsrMiss::Exhausted);
        }
        let q = p + rr * t;
        let (px, py, z_ray) = match project(cam, q) {
            Some(v) => v,
            None => return Err(SsrMiss::OffScreen),
        };
        if px < 0.0 || py < 0.0 || px >= w as f32 || py >= h as f32 {
            return Err(SsrMiss::OffScreen);
        }
        let ix = px as usize;
        let iy = py as usize;
        let z_buf = view_depth(cam, buf.pos[iy * w + ix]);
        if buf.prim[iy * w + ix] == usize::MAX {
            // 这个像素看到的是天空：没有深度可撞，继续走
            prev_behind = false;
            prev_t = t;
            continue;
        }
        let behind = z_ray > z_buf;
        if behind && !prev_behind {
            // 从前面跨到后面：在 [prev_t, t] 之间二分找交点
            let (mut a, mut b) = (prev_t, t);
            for _ in 0..prm.refine {
                let m = 0.5 * (a + b);
                let qq = p + rr * m;
                let (qx, qy, qz) = match project(cam, qq) {
                    Some(v) => v,
                    None => break,
                };
                if qx < 0.0 || qy < 0.0 || qx >= w as f32 || qy >= h as f32 {
                    break;
                }
                let zi = view_depth(cam, buf.pos[(qy as usize) * w + qx as usize]);
                if qz > zi {
                    b = m;
                } else {
                    a = m;
                }
            }
            let t_hit = 0.5 * (a + b);
            let qq = p + rr * t_hit;
            let (hx, hy, hz) = match project(cam, qq) {
                Some(v) => v,
                None => return Err(SsrMiss::OffScreen),
            };
            if hx < 0.0 || hy < 0.0 || hx >= w as f32 || hy >= h as f32 {
                return Err(SsrMiss::OffScreen);
            }
            let zi = view_depth(cam, buf.pos[(hy as usize) * w + hx as usize]);
            // 厚度带：钻太深 → 认为是从薄片背后穿过去了
            if (hz - zi).abs() <= prm.thickness {
                let idx = (hy as usize) * w + (hx as usize);
                // **共面自反射**：反射面自己在反射自己。
                // 平面镜的反射线是往上走的，可掠射时它会贴着平面滑很远，
                // 沿途每个像素的深度都和射线差不到一个厚度 —— 于是"命中"了一整片地面，
                // 采样到的就是地面自己（通常更亮）。这是 SSR 最经典的一类伪影，
                // 判据是"命中面的法线和反射面几乎一样，且射线还在反射面这一层里"。
                let hn = buf.normal[idx];
                if prm.skip_coplanar && hn.dot(n) > 0.98 && (qq - p).dot(n).abs() < prm.thickness.max(0.02) {
                    prev_behind = false;
                    prev_t = t;
                    continue;
                }
                return Ok(SsrHit { idx, t: t_hit, color: sample_bilinear(buf, hx, hy) });
            }
            // 太深：继续走（可能是同一条视线穿过两层表面）
        }
        prev_behind = behind;
        prev_t = t;
    }
    Err(SsrMiss::Exhausted)
}

/// Schlick 菲涅耳（介质）：F0 = 0.04 的抛光地砖/清漆。
///
/// 金属感的一半来自这里：正入射只反 4%，掠射反 100%。少了它，反射是"贴纸"；
/// 有了它，地板近处几乎看不见反射、远处整片像镜子 —— 这才是肉眼认得的写实。
#[inline]
pub fn fresnel_dielectric(cos_theta: f32, f0: f32) -> f32 {
    let c = cos_theta.clamp(0.0, 1.0);
    f0 + (1.0 - f0) * (1.0 - c).powi(5)
}

/// 纯金属（F0 由 albedo 给）：Schlick 的金属版，掠射也趋近 1。
#[inline]
pub fn fresnel_metal(cos_theta: f32, f0: Vec3) -> Vec3 {
    let c = cos_theta.clamp(0.0, 1.0);
    let k = (1.0 - c).powi(5);
    Vec3::new(
        f0.x + (1.0 - f0.x) * k,
        f0.y + (1.0 - f0.y) * k,
        f0.z + (1.0 - f0.z) * k,
    )
}

// ---------------------------------------------------------------------------
// 测量：给一台相机和一帧，返回反射的分区统计（主程序与契约共用）
// ---------------------------------------------------------------------------

/// 真值分两类再统计，否则口径会错：
/// A = 反射线打到几何（"走满步数"是失败），B = 反射线本来就出到天空（走满是正确答案）。
#[derive(Clone, Copy, Debug, Default)]
pub struct SsrStats {
    pub refl_px: usize,
    pub a_n: usize,
    pub a_hit: usize,
    pub a_off: usize,
    pub a_exh: usize,
    pub a_geo_bad: usize,
    pub a_geo_tot: usize,
    pub a_truth_sum: f64,
    pub a_err_nofb: f64,
    pub a_err_sky: f64,
    pub a_sum_nofb: f64,
    pub a_sum_sky: f64,
    pub b_n: usize,
    pub b_wrong: usize,
    pub b_truth_sum: f64,
    pub b_err_sky: f64,
    pub b_sum_sky: f64,
}

/// `shade(q, nq, prim)` 由调用方给，必须是**和上屏那一帧相同**的辐射度模型。
#[allow(clippy::too_many_arguments)]
pub fn measure(
    cam: &Camera,
    scene: &crate::gi::GiScene,
    gi: &GiImage,
    shade: &mut dyn FnMut(Vec3, Vec3, usize, &mut crate::gi::Rng) -> Vec3,
    sky: Vec3,
    prm: &SsrParams,
    refl_prim: usize,
    refl_n: Vec3,
    f0: f32,
) -> SsrStats {
    let mut st = SsrStats::default();
    let mut rng = crate::gi::Rng(7);
    for i in 0..gi.w * gi.h {
        if !(gi.prim[i] == refl_prim && gi.normal[i].dot(refl_n) > 0.9) {
            continue;
        }
        st.refl_px += 1;
        let p = gi.pos[i];
        let n = gi.normal[i];
        let v = (p - cam.eye).normalize();
        let fr = fresnel_dielectric(v.dot(n), f0);
        let rr = (v - n * (2.0 * v.dot(n))).normalize();
        let (truth_p, truth_rad) = match scene.trace(p + n * 1e-4, rr) {
            Some(h) if h.t < prm.max_dist => (Some(h.p), shade(h.p, h.n, h.prim, &mut rng)),
            _ => (None, sky),
        };
        let truth_c = Vec3::new(truth_rad.x * fr, truth_rad.y * fr, truth_rad.z * fr);
        let sky_c = Vec3::new(sky.x * fr, sky.y * fr, sky.z * fr);
        let r = trace_ssr(cam, gi, p, n, v, prm);
        let (miss, ssr_c) = match r {
            Ok(h) => (None, Vec3::new(h.color.x * fr, h.color.y * fr, h.color.z * fr)),
            Err(k) => (Some(k), Vec3::new(0.0, 0.0, 0.0)),
        };
        let skyfb = if miss.is_none() { ssr_c } else { sky_c };
        match truth_p {
            Some(tp) => {
                st.a_n += 1;
                st.a_truth_sum += crate::gi::luma(truth_c) as f64;
                match miss {
                    None => {
                        st.a_hit += 1;
                        st.a_geo_tot += 1;
                        if let Ok(h) = r {
                            if (gi.pos[h.idx] - tp).length() > 0.2 {
                                st.a_geo_bad += 1;
                            }
                        }
                    }
                    Some(SsrMiss::OffScreen) => st.a_off += 1,
                    Some(SsrMiss::Exhausted) => st.a_exh += 1,
                }
                st.a_sum_nofb += crate::gi::luma(ssr_c) as f64;
                st.a_err_nofb += (crate::gi::luma(ssr_c) - crate::gi::luma(truth_c)).abs() as f64;
                st.a_sum_sky += crate::gi::luma(skyfb) as f64;
                st.a_err_sky += (crate::gi::luma(skyfb) - crate::gi::luma(truth_c)).abs() as f64;
            }
            None => {
                st.b_n += 1;
                st.b_truth_sum += crate::gi::luma(sky_c) as f64;
                if miss.is_none() {
                    st.b_wrong += 1;
                }
                st.b_sum_sky += crate::gi::luma(skyfb) as f64;
                st.b_err_sky += (crate::gi::luma(skyfb) - crate::gi::luma(truth_c)).abs() as f64;
            }
        }
    }
    st
}