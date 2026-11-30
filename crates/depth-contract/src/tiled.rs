//! 生产形态：把 `clip` 写成 tile 循环 + 早期剔除。
//!
//! 和 `render.rs` 里的逐 splat 版本**数学等价**，差别只在执行顺序：
//!
//!   1. 分桶 —— 按全局深度序（back-to-front）把每颗高斯放进它覆盖的 tile。
//!      桶内顺序天然有序，不需要每 tile 再排一次。
//!   2. 包络 —— 每个 tile 记录 mesh 线性的 [min, max]。
//!   3. 剔除 —— 整颗都在 tile 最远面之后 → 不画；整颗都在最近面之前 → 免 erf。
//!   4. 展开 —— 3×3 二次型在 tile 内化成屏幕空间多项式，每像素只剩几次乘加。
//!
//! 第 4 条是关键：原来每像素要 `normalize(ray)` + 一次 3×3 矩阵向量乘，
//! 现在同一个 tile 内的所有像素共用一组系数。

use crate::math::{erf, Vec3};
use crate::render::{project_splats, raster_mesh, Img, Metrics, Projected, Render};
use crate::scene::{Camera, Scene};
use std::time::Instant;

/// 4σ 以内的质量可以忽略（< 6.3e-5），所以"完全在前 / 完全在后"可以免算。
const NSIGMA: f32 = 4.0;

#[derive(Default, Debug, Clone)]
pub struct TileStats {
    pub tile_px: usize,
    pub tiles_total: usize,
    pub tiles_touched: usize,
    /// (高斯, tile) 对的总数 —— 也是"高斯记录被重复读取"的次数
    pub pairs: u64,
    /// 整对剔除：全在面后
    pub pairs_culled: u64,
    /// 整对免 erf：全在面前
    pub pairs_cheap: u64,
    /// 需要逐像素 CDF
    pub pairs_mixed: u64,
    /// 真正执行了高斯求值的像素次数
    pub pixel_evals: u64,
    /// 真正调用的 erf 次数
    pub erf_calls: u64,
    pub buffer_bytes: u64,
    /// 每个 tile 的剔除率（row-major），用来出热力图
    pub tile_cull: Vec<f32>,
    pub raster_us: u128,
    pub prep_us: u128,
    pub tile_us: u128,
    pub total_us: u128,
}

impl TileStats {
    pub fn pairs_kept(&self) -> u64 {
        self.pairs_cheap + self.pairs_mixed
    }
    /// 剔除率
    pub fn cull_ratio(&self) -> f64 {
        if self.pairs == 0 {
            0.0
        } else {
            self.pairs_culled as f64 / self.pairs as f64
        }
    }
}

/// 每颗高斯在屏幕空间展开后的一组系数（q = 二次型，L = 线性项）。
struct Kernel {
    // q = cxx*sx² + cxy*sx*sy + cyy*sy² + cx*sx + cy*sy + c0
    cxx: f32,
    cxy: f32,
    cyy: f32,
    cx: f32,
    cy: f32,
    c0: f32,
    // L = r·Σ⁻¹·μ = mx*sx + my*sy + mz
    mx: f32,
    my: f32,
    mz: f32,
}

impl Kernel {
    fn new(p: &Projected, f: f32) -> Self {
        let a = p.inv;
        let im = p.inv.mul_vec(p.mu);
        // r = (sx/f, -sy/f, 1)
        let ff = f * f;
        Kernel {
            cxx: a.r[0].x / ff,
            cxy: -2.0 * a.r[0].y / ff,
            cyy: a.r[1].y / ff,
            cx: 2.0 * a.r[0].z / f,
            cy: -2.0 * a.r[1].z / f,
            c0: a.r[2].z,
            mx: im.x / f,
            my: -im.y / f,
            mz: im.z,
        }
    }
    /// 返回 (q, L)。q 必须 > 0。
    #[inline]
    fn eval(&self, sx: f32, sy: f32) -> (f32, f32) {
        let q = self.cxx * sx * sx
            + self.cxy * sx * sy
            + self.cyy * sy * sy
            + self.cx * sx
            + self.cy * sy
            + self.c0;
        let l = self.mx * sx + self.my * sy + self.mz;
        (q, l)
    }
}

pub fn render_tiled(scene: &Scene, cam: &Camera, lambda: f32, tile_px: usize) -> (Render, TileStats) {
    render_tiled_with(
        scene,
        cam,
        lambda,
        TileOpts {
            tile_px,
            ..Default::default()
        },
    )
}

#[derive(Clone, Copy, Debug)]
pub struct TileOpts {
    pub tile_px: usize,
    /// 关掉"整对在面后 → 不画"
    pub cull: bool,
    /// 关掉"整对在面前 → 免 erf"
    pub fast: bool,
}

impl Default for TileOpts {
    fn default() -> Self {
        TileOpts {
            tile_px: 16,
            cull: true,
            fast: true,
        }
    }
}

pub fn render_tiled_with(
    scene: &Scene,
    cam: &Camera,
    lambda: f32,
    opts: TileOpts,
) -> (Render, TileStats) {
    let tile_px = opts.tile_px;
    let t0 = Instant::now();
    let (w, h) = (cam.w, cam.h);
    let f = cam.focal();
    let (cx, cy) = (w as f32 * 0.5, h as f32 * 0.5);

    // --- mesh 预通道 ---
    let (depth, mut color) = raster_mesh(scene, cam);
    let raster_us = t0.elapsed().as_micros();

    // --- 投影 + 排序（全局 back-to-front）---
    let t1 = Instant::now();
    let mut proj = project_splats(scene, cam);
    proj.sort_by(|a, b| {
        b.z_center
            .partial_cmp(&a.z_center)
            .unwrap_or(std::cmp::Ordering::Equal)
    });

    let cols = w.div_ceil(tile_px);
    let rows = h.div_ceil(tile_px);
    let ntiles = cols * rows;

    // 每个 tile 的 mesh 深度包络
    // 关键：只要 tile 里有一个像素没有 mesh（背景），这个 tile 的"最远面"就是无穷远 ——
    // 否则高斯会在轮廓上被描一圈边（因为背景像素是全可见的，不可能被"面"挡住）。
    let mut zmin = vec![f32::INFINITY; ntiles];
    let mut zmax = vec![f32::NEG_INFINITY; ntiles];
    let mut hole = vec![false; ntiles];
    for y in 0..h {
        let ty = (y / tile_px) * cols;
        for x in 0..w {
            let t = ty + x / tile_px;
            let d = depth[y * w + x];
            if d.is_finite() {
                if d < zmin[t] {
                    zmin[t] = d;
                }
                if d > zmax[t] {
                    zmax[t] = d;
                }
            } else {
                hole[t] = true;
            }
        }
    }
    for t in 0..ntiles {
        if hole[t] {
            zmax[t] = f32::INFINITY;
        }
    }

    // 分桶：保持全局顺序，桶内即 back-to-front
    let mut buckets: Vec<Vec<usize>> = vec![Vec::new(); ntiles];
    for (pi, p) in proj.iter().enumerate() {
        let x0 = (p.sx - p.radius).floor().max(0.0);
        let x1 = (p.sx + p.radius).ceil().min(w as f32 - 1.0);
        let y0 = (p.sy - p.radius).floor().max(0.0);
        let y1 = (p.sy + p.radius).ceil().min(h as f32 - 1.0);
        if x1 < x0 || y1 < y0 {
            continue;
        }
        let (ix0, ix1) = (x0 as usize, x1 as usize);
        let (iy0, iy1) = (y0 as usize, y1 as usize);
        for ty in iy0 / tile_px..=iy1 / tile_px {
            for tx in ix0 / tile_px..=ix1 / tile_px {
                buckets[ty * cols + tx].push(pi);
            }
        }
    }
    let prep_us = t1.elapsed().as_micros();

    let t2 = Instant::now();
    let mut st = TileStats {
        tile_px,
        tiles_total: ntiles,
        tiles_touched: buckets.iter().filter(|b| !b.is_empty()).count(),
        buffer_bytes: (w * h * 16) as u64, // color(12) + cov(4)
        ..Default::default()
    };
    let mut m = Metrics {
        splats_total: scene.splats.len(),
        ..Default::default()
    };
    let mut cov = vec![0.0f32; w * h];
    let mut sum_a = vec![0.0f32; w * h];
    let mut sum_az = vec![0.0f32; w * h];
    let mut drawn_per_splat = vec![0u32; scene.splats.len()];
    let mut tile_cull = vec![0.0f32; ntiles];

    for ty in 0..rows {
        for tx in 0..cols {
            let t = ty * cols + tx;
            if buckets[t].is_empty() {
                continue;
            }
            let tzmin = zmin[t];
            let tzmax = zmax[t];
            let px0 = tx * tile_px;
            let px1 = ((tx + 1) * tile_px).min(w) - 1;
            let py0 = ty * tile_px;
            let py1 = ((ty + 1) * tile_px).min(h) - 1;
            let mut pairs_here = 0u64;
            let mut culled_here = 0u64;

            for &pi in &buckets[t] {
                let p = &proj[pi];
                let s = &scene.splats[p.idx];
                st.pairs += 1;
                pairs_here += 1;

                let bx0 = (p.sx - p.radius).floor().max(0.0) as usize;
                let bx1 = (p.sx + p.radius).ceil().min(w as f32 - 1.0) as usize;
                let by0 = (p.sy - p.radius).floor().max(0.0) as usize;
                let by1 = (p.sy + p.radius).ceil().min(h as f32 - 1.0) as usize;

                let x0 = bx0.max(px0);
                let x1 = bx1.min(px1);
                let y0 = by0.max(py0);
                let y1 = by1.min(py1);
                if x1 < x0 || y1 < y0 {
                    continue;
                }

                let k = Kernel::new(p, f);

                // --- 早期剔除：用裁剪后区域的四角做保守包络 ---
                let mut lo = f32::INFINITY;
                let mut hi = f32::NEG_INFINITY;
                for &(x, y) in &[
                    (x0, y0),
                    (x1, y0),
                    (x0, y1),
                    (x1, y1),
                ] {
                    let sx = x as f32 + 0.5 - cx;
                    let sy = y as f32 + 0.5 - cy;
                    let (q, l) = k.eval(sx, sy);
                    if q <= 1e-12 {
                        continue;
                    }
                    let sq = q.sqrt();
                    let sz = 1.0 / sq;
                    let zg = l / q;
                    lo = lo.min(zg - NSIGMA * sz);
                    hi = hi.max(zg + NSIGMA * sz);
                }
                if !lo.is_finite() || !hi.is_finite() {
                    continue;
                }

                if opts.cull && tzmax.is_finite() && lo > tzmax {
                    // 整颗都在这个 tile 的最远面之后：一像素都不用算
                    st.pairs_culled += 1;
                    culled_here += 1;
                    continue;
                }
                let fully_front = opts.fast && (!tzmin.is_finite() || hi < tzmin);
                if fully_front {
                    st.pairs_cheap += 1;
                } else {
                    st.pairs_mixed += 1;
                }

                let mut ellipse_px = 0usize;
                let mut drawn_px = 0usize;

                for y in y0..=y1 {
                    for x in x0..=x1 {
                        let sxp = x as f32 + 0.5;
                        let syp = y as f32 + 0.5;
                        let dx = sxp - p.sx;
                        let dy = syp - p.sy;
                        let u = p.cos_t * dx + p.sin_t * dy;
                        let v = -p.sin_t * dx + p.cos_t * dy;
                        let q2 = (u * u) / p.l1 + (v * v) / p.l2;
                        if q2 > 9.0 {
                            continue;
                        }
                        let wt = (-0.5 * q2).exp();
                        if wt <= 0.01 {
                            continue;
                        }
                        ellipse_px += 1;
                        st.pixel_evals += 1;

                        let i = y * w + x;
                        let z_mesh = depth[i];
                        let alpha2d = (s.opacity * wt).clamp(0.0, 1.0);

                        let drawn = if fully_front || !z_mesh.is_finite() {
                            alpha2d
                        } else {
                            let sx = sxp - cx;
                            let sy = syp - cy;
                            let (q, l) = k.eval(sx, sy);
                            if q <= 1e-12 {
                                continue;
                            }
                            st.erf_calls += 1;
                            let sq = q.sqrt();
                            let zg = l / q;
                            let sz = 1.0 / sq;
                            // (z_mesh - zg) / sz，等价于 (t_mesh - t)/σ_t
                            let a = (z_mesh - zg) / sz;
                            0.5 * (1.0 + erf(a / std::f32::consts::SQRT_2)) * alpha2d
                        };

                        if drawn <= 0.002 {
                            continue;
                        }
                        color[i] = s.color * drawn + color[i] * (1.0 - drawn);
                        cov[i] = (cov[i] + drawn).min(1.0);
                        sum_a[i] += drawn;
                        sum_az[i] += drawn * p.z_center;
                        drawn_px += 1;
                        m.drawn_pixels += 1;
                    }
                }
                drawn_per_splat[p.idx] += drawn_px as u32;
                if drawn_px > 0 {
                    m.splats_drawn += 1;
                }
                let _ = ellipse_px;
            }
            if pairs_here > 0 {
                tile_cull[t] = culled_here as f32 / pairs_here as f32;
            }
        }
    }
    let tile_us = t2.elapsed().as_micros();

    // 面上的硬边（定义同 render.rs）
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
    let _ = lambda;

    let mut rgb = Vec::with_capacity(w * h * 3);
    for c in &color {
        rgb.push(to_u8(c.x));
        rgb.push(to_u8(c.y));
        rgb.push(to_u8(c.z));
    }

    st.total_us = t0.elapsed().as_micros();
    st.raster_us = raster_us;
    st.prep_us = prep_us;
    st.tile_us = tile_us;
    st.tile_cull = tile_cull;

    let splat_depth = sum_a
        .iter()
        .zip(sum_az.iter())
        .map(|(a, az)| if *a > 1e-4 { az / a } else { f32::INFINITY })
        .collect();

    (
        Render {
            img: Img { w, h, rgb },
            depth,
            cov,
            splat_depth,
            metrics: m,
            splat_frac: vec![f32::NAN; scene.splats.len()],
            linear: color,
        },
        st,
    )
}

#[inline]
fn to_u8(v: f32) -> u8 {
    let x = (v.clamp(0.0, 1.0) * 255.0).round();
    if x <= 0.0 {
        0
    } else if x >= 255.0 {
        255
    } else {
        x as u8
    }
}

#[allow(dead_code)]
fn _unused(_: Vec3) {}
