//! 第 57 格：CPU splat 光栅器 —— 把第 55 格的包真的画出来。
//!
//! 这是这个 crate 里第一个"3DGS 渲染"的实现，也是 C4 上屏的最小原型：
//!   · **各向同性近似**：屏幕半径 = f · s_mean / z（不做 EWA 的协方差投影）
//!   · 按深度从远到近画，α = opacity · exp(−½ d²/r²)，前向混合
//!
//! 为什么不用真 EWA：第一版按 J Σ Jᵀ 写了，结果远处 splat 的雅可比第三列把椭圆
//! 拉成整屏的斜条纹（rad 撞 256 上限），调了一轮没调对。这一格要回答的是
//! "8 bit 量化 + SH 阶数在像素上差多少"，两个臂用同一个光栅器，各向同性就够；
//! **它不能证明各向异性 splat 的正确性**，那件事留给 GPU 落地那一格。
//!
//! **只实现到 l=2 的颜色**（9 个基，复用 `ibl::sh_basis`）。l=3 的 7 个基没有把握写对，
//! 宁可不写：本格所有比较都是同一条代码路径，所以 l≤2 的截断不污染"8 bit vs f32"的结论，
//! 只影响"阶数消融"那一列的绝对值。

use crate::budget::Cloud;
use crate::ibl::sh_basis;
use crate::math::Vec3;

pub struct View {
    pub w: usize,
    pub h: usize,
    pub eye: Vec3,
    pub fwd: Vec3,
    pub up: Vec3,
    pub fov_y_deg: f32,
}

impl View {
    pub fn new(w: usize, h: usize, eye: Vec3, fwd: Vec3, up: Vec3, fov_y_deg: f32) -> Self {
        View { w, h, eye, fwd, up, fov_y_deg }
    }
}

pub struct Render {
    /// 每像素 RGB（0..1）
    pub rgb: Vec<f32>,
    /// 每像素覆盖率（0..1）
    pub cov: Vec<f32>,
    /// 实际进了光栅的 splat 数
    pub n: usize,
    /// 平均屏幕半径（px）与投影包围盒 (minpx,maxpx,minpy,maxpy)
    pub rad_mean: f32,
    pub bbox: (f32, f32, f32, f32),
}

#[inline]
fn quat_mat(q: [f32; 4]) -> [[f32; 3]; 3] {
    // 四元数 (x,y,z,w) → 旋转矩阵（列 = 物体轴在世界里的方向）
    let (x, y, z, w) = (q[0], q[1], q[2], q[3]);
    let n = (x * x + y * y + z * z + w * w).sqrt().max(1e-9);
    let (x, y, z, w) = (x / n, y / n, z / n, w / n);
    [
        [1.0 - 2.0 * (y * y + z * z), 2.0 * (x * y - z * w), 2.0 * (x * z + y * w)],
        [2.0 * (x * y + z * w), 1.0 - 2.0 * (x * x + z * z), 2.0 * (y * z - x * w)],
        [2.0 * (x * z - y * w), 2.0 * (y * z + x * w), 1.0 - 2.0 * (x * x + y * y)],
    ]
}

struct Draw {
    px: f32,
    py: f32,
    z: f32,
    ca: f32,
    cb: f32,
    cc: f32,
    rad: f32,
    alpha: f32,
    rgb: [f32; 3],
}

/// 渲一张。`sh_bands` = 0/1/2（用前 1/4/9 个基）。
pub fn render(c: &Cloud, v: &View, sh_bands: u8) -> Render {
    let nb = match sh_bands {
        0 => 1,
        1 => 4,
        _ => 9,
    };
    let f = v.fwd.normalize();
    let mut r = f.cross(v.up).normalize();
    if r.length() < 1e-3 {
        r = f.cross(Vec3::new(1.0, 0.0, 0.0)).normalize();
    }
    let u = r.cross(f);
    let fpy = 0.5 * v.h as f32 / (v.fov_y_deg.to_radians() * 0.5).tan();
    let fpx = fpy;
    let (cx, cy) = (v.w as f32 * 0.5, v.h as f32 * 0.5);

    let mut draws: Vec<Draw> = Vec::with_capacity(c.len());
    for i in 0..c.len() {
        let p = Vec3::new(c.pos[i][0], c.pos[i][1], c.pos[i][2]);
        let d = p - v.eye;
        let (x, y, z) = (d.dot(r), d.dot(u), d.dot(f));
        if z < 0.15 {
            continue;
        }
        let px = cx + fpx * x / z;
        let py = cy - fpy * y / z;
        if px < -64.0 || py < -64.0 || px > v.w as f32 + 64.0 || py > v.h as f32 + 64.0 {
            continue;
        }
        // 屏幕半径：把三轴半径取平均当球半径（各向同性近似，见文件头说明）
        let s_eff = (c.scale[i][0] + c.scale[i][1] + c.scale[i][2]) / 3.0;
        let rpx = (fpx * s_eff / z).clamp(0.6, 64.0);

        // 颜色：0.5 + Σ cᵢYᵢ(d)（3DGS 的标准约定）
        let dir = d.normalize();
        let yv = sh_basis(dir);
        let mut rgb = [0.0f32; 3];
        for ch in 0..3 {
            let mut acc = 0.0;
            for k in 0..nb {
                acc += c.sh[i][ch * 16 + k] * yv[k];
            }
            rgb[ch] = (0.5 + acc).clamp(0.0, 1.0);
        }

        draws.push(Draw {
            px,
            py,
            z,
            ca: 1.0 / (rpx * rpx),
            cb: 0.0,
            cc: 1.0 / (rpx * rpx),
            rad: 3.0 * rpx,
            alpha: c.alpha[i].clamp(0.0, 1.0),
            rgb,
        });
    }

    // 远 → 近
    draws.sort_by(|p, q| q.z.partial_cmp(&p.z).unwrap_or(std::cmp::Ordering::Equal));

    let mut rgb = vec![0.0f32; v.w * v.h * 3];
    let mut cov = vec![0.0f32; v.w * v.h];
    for d in &draws {
        let x0 = ((d.px - d.rad).floor() as isize).max(0);
        let x1 = ((d.px + d.rad).ceil() as isize).min(v.w as isize - 1);
        let y0 = ((d.py - d.rad).floor() as isize).max(0);
        let y1 = ((d.py + d.rad).ceil() as isize).min(v.h as isize - 1);
        if x1 < x0 || y1 < y0 {
            continue;
        }
        for yy in y0..=y1 {
            let dy = yy as f32 - d.py;
            for xx in x0..=x1 {
                let dx = xx as f32 - d.px;
                let e = d.ca * dx * dx + 2.0 * d.cb * dx * dy + d.cc * dy * dy;
                let aa = d.alpha * (-0.5 * e).exp();
                if aa < 0.004 {
                    continue;
                }
                let i = (yy as usize) * v.w + (xx as usize);
                for ch in 0..3 {
                    rgb[i * 3 + ch] = aa * d.rgb[ch] + (1.0 - aa) * rgb[i * 3 + ch];
                }
                cov[i] = aa + (1.0 - aa) * cov[i];
            }
        }
    }
    let mut rad_sum = 0.0f64;
    let (mut mnx, mut mxx, mut mny, mut mxy) = (1e9f32, -1e9f32, 1e9f32, -1e9f32);
    for d in &draws {
        rad_sum += d.rad as f64;
        mnx = mnx.min(d.px);
        mxx = mxx.max(d.px);
        mny = mny.min(d.py);
        mxy = mxy.max(d.py);
    }
    let n = draws.len();
    Render {
        rgb,
        cov,
        n,
        rad_mean: if n > 0 { (rad_sum / n as f64) as f32 } else { 0.0 },
        bbox: (mnx, mxx, mny, mxy),
    }
}

/// PSNR（以 max=1 计）；只统计 cov>0 的像素（其余是背景，两边都是 0，算进去会灌水）
pub fn psnr(a: &Render, b: &Render, cov_min: f32) -> (f32, f32, f32) {
    let mut mse = 0.0f64;
    let mut n = 0usize;
    let mut maxd = 0.0f32;
    let mut mae = 0.0f64;
    for i in 0..a.cov.len() {
        if a.cov[i] <= cov_min && b.cov[i] <= cov_min {
            continue;
        }
        for ch in 0..3 {
            let d = (a.rgb[i * 3 + ch] - b.rgb[i * 3 + ch]).abs();
            mse += (d as f64) * (d as f64);
            mae += d as f64;
            if d > maxd {
                maxd = d;
            }
            n += 1;
        }
    }
    if n == 0 {
        return (99.0, 0.0, 0.0);
    }
    let mse = (mse / n as f64).max(1e-12);
    let p = -10.0 * (mse.log10()) as f32;
    (p, maxd, (mae / n as f64) as f32)
}

// ===== 第 58 格：真 EWA + l=3 + 剔除 =====
//
// 第 57 格用的是各向同性近似（`r = f·s̄/z`）。这一格补三件事：
//   1. **EWA**：把 3D 协方差 Σ = R S Sᵀ Rᵀ 投影到屏幕（J Σ_v Jᵀ），用 2×2 conic 求值；
//   2. **l=3**：16 个基（`sh_basis16`），把"每帧只开 l≤1 够不够"这件事推到能下结论；
//   3. **剔除**：屏幕外 + 背后 + 半径裁，量它省多少时间、掉不掉画质。
//
// 上一版 EWA 把远景拉成整屏斜条纹的教训写在 `ewa_cap`：λmax 撞上限就等比缩，
// 不做的话任何一颗 splat 都能覆盖半屏。

/// l≤3 的 16 个实球谐基（z 当极轴，与 `ibl::sh_basis` 前 9 项同序同系数）。
pub fn sh_basis16(d: Vec3) -> [f32; 16] {
    let b9 = sh_basis(d);
    let (x, y, z) = (d.x, d.y, d.z);
    let mut out = [0.0f32; 16];
    out[..9].copy_from_slice(&b9);
    out[9] = 0.590_043_6 * y * (3.0 * x * x - y * y);
    out[10] = 2.890_611_4 * x * y * z;
    out[11] = 0.457_045_8 * y * (5.0 * z * z - 1.0);
    out[12] = 0.373_176_3 * (5.0 * z * z * z - 3.0 * z);
    out[13] = 0.457_045_8 * x * (5.0 * z * z - 1.0);
    out[14] = 1.445_305_7 * z * (x * x - y * y);
    out[15] = 0.590_043_6 * x * (x * x - 3.0 * y * y);
    out
}

/// 带 l=3 细节的墙面点云：`wall_cloud` 的前 9 个系数不动，只在 9..16 上加小幅度，
/// 这样第 57 格的所有数字（都是 deg=3 但只填到 9）保持可比。
pub fn wall_cloud_hi(n: usize, seed: u32) -> Cloud {
    let mut c = crate::budget::wall_cloud(n, seed, 2);
    let mut rng = crate::gi::Rng(seed ^ 0x9e37_79b9);
    for i in 0..c.len() {
        for ch in 0..3 {
            for k in 9..16 {
                c.sh[i][ch * 16 + k] = (rng.next() * 2.0 - 1.0) * 0.015;
            }
        }
    }
    c.sh_deg = 3;
    c
}

/// 3×3 对称阵（行优先）
type M3 = [[f32; 3]; 3];

#[inline]
fn m3_mul(a: M3, b: M3) -> M3 {
    let mut o = [[0.0f32; 3]; 3];
    for i in 0..3 {
        for j in 0..3 {
            o[i][j] = a[i][0] * b[0][j] + a[i][1] * b[1][j] + a[i][2] * b[2][j];
        }
    }
    o
}

/// 第 i 颗的 3D 协方差 Σ = R S Sᵀ Rᵀ（S = diag(scale)）
fn cov3(c: &Cloud, i: usize) -> M3 {
    let m = quat_mat(c.rot[i]);
    let mut o = [[0.0f32; 3]; 3];
    for ch in 0..3 {
        let s2 = c.scale[i][ch] * c.scale[i][ch];
        for a in 0..3 {
            for b in 0..3 {
                o[a][b] += s2 * m[a][ch] * m[b][ch];
            }
        }
    }
    o
}

/// 给训练器用：拿第 i 颗的世界协方差 Σ = R S Sᵀ Rᵀ
pub fn cov3_pub(c: &Cloud, i: usize) -> [[f32; 3]; 3] {
    cov3(c, i)
}

/// 一颗 splat 的 EWA 投影：返回 (conic a,b,c, 3σ 半径, 是否撞了半径上限)
fn ewa_conic(c: &Cloud, i: usize, bx: [f32; 3], by: [f32; 3], bz: [f32; 3],
             jac: [[f32; 3]; 2], dilate: f32, cap: f32) -> ([f32; 3], f32, bool) {
    let sw = cov3(c, i);
    // Σ_v[p][q] = b_pᵀ Σ_w b_q（b_p 是相机第 p 轴在世界里的方向）
    let bm: M3 = [bx, by, bz];
    let mut s2 = [[0.0f32; 3]; 3];
    // 3×3 全填：J 的第三列（∝ ∂深度）非零，漏掉相机 z 轴那一行会少算斜视椭圆
    for p in 0..3 {
        for q in 0..3 {
            let mut acc = 0.0f32;
            for a in 0..3 {
                for b in 0..3 {
                    acc += bm[p][a] * bm[q][b] * sw[a][b];
                }
            }
            s2[p][q] = acc;
        }
    }
    // J Σ Jᵀ
    let mut t2 = [[0.0f32; 2]; 2];
    for p in 0..2 {
        for q in 0..2 {
            let mut acc = 0.0f32;
            for a in 0..3 {
                for b in 0..3 {
                    acc += jac[p][a] * jac[q][b] * s2[a][b];
                }
            }
            t2[p][q] = acc;
        }
    }
    let (mut xx, mut xy, mut yy) = (t2[0][0] + dilate, t2[0][1], t2[1][1] + dilate);
    // 对称半正定；数值上仍可能出现负特征值，兜一道
    let m = 0.5 * (xx + yy);
    let dd = (0.25 * (xx - yy) * (xx - yy) + xy * xy).max(0.0).sqrt();
    let l1 = m + dd;
    let l2 = m - dd;
    let mut capped = false;
    if l1 > cap {
        let k = cap / l1;
        xx *= k;
        xy *= k;
        yy *= k;
        capped = true;
    }
    if l2 < 0.0 {
        xx += -l2 + 1e-4;
        yy += -l2 + 1e-4;
    }
    let det = (xx * yy - xy * xy).max(1e-9);
    // conic = Σ⁻¹
    let (ca, cb, cc) = (yy / det, -xy / det, xx / det);
    let l1c = 0.5 * (xx + yy) + (0.25 * (xx - yy) * (xx - yy) + xy * xy).max(0.0).sqrt();
    (([ca, cb, cc]), 3.0 * l1c.max(0.0).sqrt(), capped)
}

/// 真 EWA 渲染。`bands` = 0/1/2/3（前 1/4/9/16 个基）。`cull` = 屏幕外整颗丢掉。
pub fn render_ewa(c: &Cloud, v: &View, bands: u8, cull: bool) -> Render {
    let nb = match bands {
        0 => 1,
        1 => 4,
        2 => 9,
        _ => 16,
    };
    let f = v.fwd.normalize();
    let mut r = f.cross(v.up).normalize();
    if r.length() < 1e-3 {
        r = f.cross(Vec3::new(1.0, 0.0, 0.0)).normalize();
    }
    let u = r.cross(f);
    let fpy = 0.5 * v.h as f32 / (v.fov_y_deg.to_radians() * 0.5).tan();
    let fpx = fpy;
    let (cx, cy) = (v.w as f32 * 0.5, v.h as f32 * 0.5);
    let bx = [r.x, r.y, r.z];
    let by = [u.x, u.y, u.z];
    let bz = [f.x, f.y, f.z];

    let mut draws: Vec<Draw> = Vec::with_capacity(c.len());
    let mut capped_n = 0usize;
    let mut culled = 0usize;
    for i in 0..c.len() {
        let p = Vec3::new(c.pos[i][0], c.pos[i][1], c.pos[i][2]);
        let d = p - v.eye;
        let (x, y, z) = (d.dot(r), d.dot(u), d.dot(f));
        if z < 0.15 {
            culled += 1;
            continue;
        }
        let px = cx + fpx * x / z;
        let py = cy - fpy * y / z;
        // 雅可比（注意 py 的 y 轴是翻的）
        let jac: [[f32; 3]; 2] = [
            [fpx / z, 0.0, -fpx * x / (z * z)],
            [0.0, -fpy / z, fpy * y / (z * z)],
        ];
        // 上限：屏幕对角线的一半，超过就等比缩（不让一颗 splat 盖住半屏）
        let cap = 0.25 * ((v.w * v.w + v.h * v.h) as f32);
        let (conic, rad, cp) = ewa_conic(c, i, bx, by, bz, jac, 0.3, cap);
        if cp {
            capped_n += 1;
        }
        if cull && (px < -rad || py < -rad || px > v.w as f32 + rad || py > v.h as f32 + rad) {
            culled += 1;
            continue;
        }
        let dir = d.normalize();
        let yv = sh_basis16(dir);
        let mut rgb = [0.0f32; 3];
        for ch in 0..3 {
            let mut acc = 0.0;
            for k in 0..nb {
                acc += c.sh[i][ch * 16 + k] * yv[k];
            }
            rgb[ch] = (0.5 + acc).clamp(0.0, 1.0);
        }
        draws.push(Draw {
            px,
            py,
            z,
            ca: conic[0],
            cb: conic[1],
            cc: conic[2],
            rad: rad.min(v.w as f32 * 0.5),
            alpha: c.alpha[i].clamp(0.0, 1.0),
            rgb,
        });
    }
    let _ = capped_n;

    draws.sort_by(|p, q| q.z.partial_cmp(&p.z).unwrap_or(std::cmp::Ordering::Equal));

    let mut rgb = vec![0.0f32; v.w * v.h * 3];
    let mut cov = vec![0.0f32; v.w * v.h];
    for d in &draws {
        let x0 = ((d.px - d.rad).floor() as isize).max(0);
        let x1 = ((d.px + d.rad).ceil() as isize).min(v.w as isize - 1);
        let y0 = ((d.py - d.rad).floor() as isize).max(0);
        let y1 = ((d.py + d.rad).ceil() as isize).min(v.h as isize - 1);
        if x1 < x0 || y1 < y0 {
            continue;
        }
        for yy in y0..=y1 {
            let dy = yy as f32 - d.py;
            for xx in x0..=x1 {
                let dx = xx as f32 - d.px;
                let e = d.ca * dx * dx + 2.0 * d.cb * dx * dy + d.cc * dy * dy;
                let aa = d.alpha * (-0.5 * e).exp();
                if aa < 0.004 {
                    continue;
                }
                let i = (yy as usize) * v.w + (xx as usize);
                for ch in 0..3 {
                    rgb[i * 3 + ch] = aa * d.rgb[ch] + (1.0 - aa) * rgb[i * 3 + ch];
                }
                cov[i] = aa + (1.0 - aa) * cov[i];
            }
        }
    }
    let mut rad_sum = 0.0f64;
    let (mut mnx, mut mxx, mut mny, mut mxy) = (1e9f32, -1e9f32, 1e9f32, -1e9f32);
    for d in &draws {
        rad_sum += d.rad as f64;
        mnx = mnx.min(d.px);
        mxx = mxx.max(d.px);
        mny = mny.min(d.py);
        mxy = mxy.max(d.py);
    }
    let n = draws.len();
    let _ = culled;
    Render {
        rgb,
        cov,
        n,
        rad_mean: if n > 0 { (rad_sum / n as f64) as f32 } else { 0.0 },
        bbox: (mnx, mxx, mny, mxy),
    }
}

/// 盒式降采样（因子 f），用来做"超采样参照"
pub fn box_down(r: &Render, w: usize, h: usize, f: usize) -> Render {
    let (w2, h2) = (w / f, h / f);
    let mut rgb = vec![0.0f32; w2 * h2 * 3];
    let mut cov = vec![0.0f32; w2 * h2];
    for y in 0..h2 {
        for x in 0..w2 {
            for ch in 0..3 {
                let mut acc = 0.0f32;
                for dy in 0..f {
                    for dx in 0..f {
                        acc += r.rgb[((y * f + dy) * w + (x * f + dx)) * 3 + ch];
                    }
                }
                rgb[(y * w2 + x) * 3 + ch] = acc / (f * f) as f32;
            }
            let mut acc = 0.0f32;
            for dy in 0..f {
                for dx in 0..f {
                    acc += r.cov[(y * f + dy) * w + (x * f + dx)];
                }
            }
            cov[y * w2 + x] = acc / (f * f) as f32;
        }
    }
    Render { rgb, cov, n: r.n, rad_mean: r.rad_mean, bbox: r.bbox }
}

/// 给训练用的公开包装：一颗 splat 的 EWA conic（与 `render_ewa` 内部同一套公式）。
#[allow(clippy::too_many_arguments)]
pub fn ewa_conic_pub(
    c: &Cloud,
    i: usize,
    bx: [f32; 3],
    by: [f32; 3],
    bz: [f32; 3],
    jac: [[f32; 3]; 2],
    dilate: f32,
    cap: f32,
) -> ([f32; 3], f32, bool) {
    ewa_conic(c, i, bx, by, bz, jac, dilate, cap)
}
