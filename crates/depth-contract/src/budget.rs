//! 第 55 格：C1 的打包预算 —— 一个 splat 到底几字节，量化掉多少，装得下多大的街。
//!
//! 这一格不是"估算表"，而是**真的写了一个量化器 + 打包器**：把 65536 个街景 splat 压成
//! 文件、读回来、量误差。所以下面每个字节数都是 `file.len() / n` 实测，不是抄规格书。
//!
//! 三个量必须分清，混起来就是灾难：
//!   · `packed()`  —— 落盘/传输用（24-bit 定点位置 + 8-bit 缩放/旋转/透明度/SH）
//!   · `ply()`     —— 训练产物（全 f32，INRIA 格式，一度是事实标准）
//!   · `gpu()`     —— 显存常驻（f32 位置 + f16 其余），这个才是"能不能跑 60 fps"的分母
//!
//! 定标不是抄的，是挑的：SH 按阶给不同范围（dc ±2、l=1 ±1、l=2 ±0.5），因为高阶系数的
//! 幅值本来就小一个量级；位置固定点按 ±512 m 定，因为 300 m 街区 + 余量。

use crate::ibl::sh_basis;
use crate::math::Vec3;

// ============================================================ 位宽与定标

pub const POS_RANGE: f32 = 512.0;
pub const SCALE_MIN: f32 = 1e-4;
pub const SCALE_MAX: f32 = 10.0;
pub const LOGIT_RANGE: f32 = 12.0;
/// l=0..3 的量化范围（每个通道、每个系数）
pub const SH_RANGE: [f32; 4] = [2.0, 1.0, 0.5, 0.25];

pub struct Layout {
    pub sh_deg: u8,
    pub pos_range: f32,
    pub sh_range: [f32; 4],
}

impl Layout {
    pub fn new(sh_deg: u8) -> Self {
        Layout { sh_deg, pos_range: POS_RANGE, sh_range: SH_RANGE }
    }

    /// 每个通道的 SH 系数个数：1 / 4 / 9 / 16
    pub fn coeffs(&self) -> usize {
        match self.sh_deg {
            0 => 1,
            1 => 4,
            2 => 9,
            _ => 16,
        }
    }

    /// 三通道一共多少个 SH 系数
    pub fn sh_scalars(&self) -> usize {
        3 * self.coeffs()
    }

    /// 落盘：位置 9 B（3×24 bit）+ 缩放 3 B + 旋转 **4 B**（3 分量 + 被丢的轴号）+ 透明度 1 B
    /// + 每系数 1 B。轴号这一字节省不掉：只存 x,y,z 且假设 w≥0 的方案，遇到大角度姿态直接废。
    pub fn packed(&self) -> usize {
        9 + 3 + 4 + 1 + 3 * self.coeffs()
    }

    /// 训练产物 .ply（不含 normal）：3+3+3+1+3+3+4 = 20 个 f32 头 + SH
    /// 位置 12 / 缩放 12 / 旋转 16 / 透明度 4 / SH 12*coeffs
    pub fn ply(&self) -> usize {
        12 + 12 + 16 + 4 + 12 * self.coeffs()
    }

    /// 显存：f32 位置 + f16 缩放/旋转/透明度 + f16 SH
    pub fn gpu(&self) -> usize {
        12 + 6 + 8 + 2 + 6 * self.coeffs()
    }

    pub fn packed_over_ply(&self) -> f32 {
        self.packed() as f32 / self.ply() as f32
    }
}

// ============================================================ 量化原语

#[inline]
pub fn q_pos(v: f32, range: f32) -> i32 {
    let t = (v / range * 8388607.0).round();
    t.clamp(-8388608.0, 8388607.0) as i32
}

#[inline]
pub fn d_pos(q: i32, range: f32) -> f32 {
    q as f32 / 8388607.0 * range
}

#[inline]
pub fn q_scale(s: f32) -> u8 {
    let lo = SCALE_MIN.ln();
    let hi = SCALE_MAX.ln();
    let t = ((s.max(SCALE_MIN).min(SCALE_MAX).ln() - lo) / (hi - lo)).clamp(0.0, 1.0);
    (t * 255.0).round() as u8
}

#[inline]
pub fn d_scale(q: u8) -> f32 {
    let lo = SCALE_MIN.ln();
    let hi = SCALE_MAX.ln();
    (lo + q as f32 / 255.0 * (hi - lo)).exp()
}

/// 8 bit 的 logit 透明度（比直接量化 α 好得多：α 在两端挤成一堆）
#[inline]
pub fn q_alpha(a: f32) -> u8 {
    let a = a.clamp(1e-6, 1.0 - 1e-6);
    let l = (a / (1.0 - a)).ln();
    (((l + LOGIT_RANGE) / (2.0 * LOGIT_RANGE)).clamp(0.0, 1.0) * 255.0).round() as u8
}

#[inline]
pub fn d_alpha(q: u8) -> f32 {
    let l = q as f32 / 255.0 * 2.0 * LOGIT_RANGE - LOGIT_RANGE;
    1.0 / (1.0 + (-l).exp())
}

/// 四元数：丢掉绝对值最大的那个分量，剩下三个各 8 bit；第四个用 1−Σ 反解。
/// 返回值是 (三个分量, 被丢的轴号)。
///
/// **必须先把这个四元数整体翻号**（q 与 −q 是同一次旋转），否则被丢的分量反解成正根时
/// 会得到"逆旋转"而不是原旋转 —— 实测不翻号会出现 180° 的灾难误差（见 q55 第一版）。
#[inline]
pub fn q_rot(q: [f32; 4]) -> ([u8; 3], u8) {
    let mut om = 0usize;
    for i in 1..4 {
        if q[i].abs() > q[om].abs() {
            om = i;
        }
    }
    let s = if q[om] < 0.0 { -1.0 } else { 1.0 };
    let mut out = [0u8; 3];
    let mut k = 0;
    for i in 0..4 {
        if i == om {
            continue;
        }
        out[k] = (((q[i] * s + 1.0) * 0.5).clamp(0.0, 1.0) * 255.0).round() as u8;
        k += 1;
    }
    (out, om as u8)
}

#[inline]
pub fn d_rot(q3: [u8; 3], om: u8) -> [f32; 4] {
    let mut v = [0.0f32; 4];
    let mut k = 0;
    for i in 0..4 {
        if i as u8 == om {
            continue;
        }
        v[i] = q3[k] as f32 / 255.0 * 2.0 - 1.0;
        k += 1;
    }
    let rest = 1.0 - v[0] * v[0] - v[1] * v[1] - v[2] * v[2] - v[3] * v[3];
    // v[om] 参与 sum，所以先把它当 0 算：
    let s = 1.0 - (v[0] * v[0] + v[1] * v[1] + v[2] * v[2] + v[3] * v[3]);
    v[om as usize] = s.max(0.0).sqrt();
    let n = (v[0] * v[0] + v[1] * v[1] + v[2] * v[2] + v[3] * v[3]).sqrt();
    if n > 1e-9 {
        for x in v.iter_mut() {
            *x /= n;
        }
    }
    let _ = rest;
    v
}

/// SH 系数按阶定标：第 i 个（0..16）属于哪一阶
#[inline]
pub fn sh_band_of(i: usize) -> usize {
    match i {
        0 => 0,
        1..=3 => 1,
        4..=8 => 2,
        _ => 3,
    }
}

#[inline]
pub fn q_sh(c: f32, band: usize, layout: &Layout) -> u8 {
    let r = layout.sh_range[band.min(3)];
    (((c / r) + 1.0) * 0.5 * 255.0).clamp(0.0, 255.0).round() as u8
}

#[inline]
pub fn d_sh(q: u8, band: usize, layout: &Layout) -> f32 {
    let r = layout.sh_range[band.min(3)];
    (q as f32 / 255.0 * 2.0 - 1.0) * r
}

// ============================================================ 点云

#[derive(Clone)]
pub struct Cloud {
    pub pos: Vec<[f32; 3]>,
    pub scale: Vec<[f32; 3]>,
    pub rot: Vec<[f32; 4]>,
    pub alpha: Vec<f32>,
    /// 每 splat 3 通道 × 16 系数（只用前 3*coeffs 个）
    pub sh: Vec<[f32; 48]>,
    pub sh_deg: u8,
}

impl Cloud {
    pub fn len(&self) -> usize {
        self.pos.len()
    }
    pub fn is_empty(&self) -> bool {
        self.pos.is_empty()
    }
}

/// **出图用的点云**：一块 12 × 8 m 的平面墙，摆在 z = 9 m 处，正对相机。
/// 65536 个点 → 683 个/m²，半径 2.5–3 cm；在 640×480、60° 视场、6 m 距离下
/// 一个 splat 约 2 px 半径，正好能把画面铺满又不过度重叠。
/// 颜色用 3DGS 的标准约定（radiance = 0.5 + Σ cᵢYᵢ），所以 dc = (颜色 − 0.5)/0.2821。
/// 墙上有横向色带和一个"海报"矩形，方便肉眼判"量化/阶数"到底改了什么。
pub fn wall_cloud(n: usize, seed: u32, sh_deg: u8) -> Cloud {
    let mut rng = crate::gi::Rng(seed);
    let mut pos = Vec::with_capacity(n);
    let mut scale = Vec::with_capacity(n);
    let mut rot = Vec::with_capacity(n);
    let mut alpha = Vec::with_capacity(n);
    let mut sh = Vec::with_capacity(n);
    for _ in 0..n {
        let x = (rng.next() * 2.0 - 1.0) * 6.0;
        let y = (rng.next() * 2.0 - 1.0) * 4.0;
        pos.push([x, y, 9.0]);
        let s = 0.055 + 0.012 * rng.next();
        scale.push([s, s, s * 0.4]);
        let a = rng.next() * 6.283185;
        let b = rng.next() * 2.0 - 1.0;
        let mag = rng.next() * 0.4;
        rot.push([
            (mag * (1.0 - b * b).sqrt() * a.cos()).min(0.99),
            (mag * (1.0 - b * b).sqrt() * a.sin()).min(0.99),
            mag * b,
            (1.0 - mag * mag).max(0.0).sqrt(),
        ]);
        alpha.push(0.75 + 0.25 * rng.next());
        // 底色：三条横向色带 + 1.8 m 见方的海报 + 细噪声
        let mut base = [0.56f32, 0.57, 0.60];
        if y.abs() < 0.35 {
            base = [0.78, 0.30, 0.24]; // 红带
        } else if (y - 1.6).abs() < 0.35 {
            base = [0.20, 0.42, 0.66]; // 蓝带
        } else if x > 2.0 && x < 4.2 && y > -3.4 && y < -1.2 {
            base = [0.86, 0.74, 0.28]; // 海报
        }
        let mut c = [0.0f32; 48];
        for ch in 0..3 {
            let jitter = 0.02 * (rng.next() * 2.0 - 1.0);
            c[ch * 16] = (base[ch] + jitter - 0.5) / 0.282_094_8;
            if sh_deg >= 1 {
                for k in 1..4 {
                    c[ch * 16 + k] = (rng.next() * 2.0 - 1.0) * 0.06;
                }
            }
            if sh_deg >= 2 {
                for k in 4..9 {
                    c[ch * 16 + k] = (rng.next() * 2.0 - 1.0) * 0.03;
                }
            }
        }
        sh.push(c);
    }
    Cloud { pos, scale, rot, alpha, sh, sh_deg }
}

/// 沿 x 轴的一条街：地面 + 两侧墙 + 一点树冠。尺度/透明度/颜色都按街景的直觉分布取。
pub fn street_cloud(n: usize, seed: u32, sh_deg: u8) -> Cloud {
    let mut rng = crate::gi::Rng(seed);
    let mut pos = Vec::with_capacity(n);
    let mut scale = Vec::with_capacity(n);
    let mut rot = Vec::with_capacity(n);
    let mut alpha = Vec::with_capacity(n);
    let mut sh = Vec::with_capacity(n);
    let half_w = 6.0f32;
    for i in 0..n {
        let u = rng.next();
        let (p, sc) = if i % 7 == 0 && u < 0.35 {
            // 树冠：一团球
            let a = rng.next() * 6.283185;
            let b = rng.next() * 2.0 - 1.0;
            let r = 1.6 * rng.next().cbrt();
            let rr = (1.0 - b * b).sqrt();
            let p = [
                half_w * if u < 0.17 { -1.0 } else { 1.0 } + r * rr * a.cos(),
                4.2 + r * b,
                -40.0 + 80.0 * rng.next(),
            ];
            let p2 = [p[0] + r * rr * a.sin(), p[1], p[2]];
            (p2, 0.035 + 0.02 * rng.next())
        } else if u < 0.62 {
            // 地面：x∈[-6,6]、z∈[-100,100]
            ([
                (rng.next() * 2.0 - 1.0) * half_w,
                0.0,
                (rng.next() * 2.0 - 1.0) * 100.0,
            ], 0.012 + 0.02 * rng.next())
        } else {
            // 墙：x = ±6，高度 0..8
            let side = if u < 0.81 { -1.0 } else { 1.0 };
            let h = rng.next() * 8.0;
            ([
                side * half_w,
                h,
                (rng.next() * 2.0 - 1.0) * 100.0,
            ], 0.01 + 0.015 * rng.next())
        };
        pos.push(p);
        scale.push([sc, sc, sc * 0.5]);
        let a = rng.next() * 6.283185;
        let b = rng.next() * 2.0 - 1.0;
        let mag = rng.next();
        rot.push([
            (mag * (1.0 - b * b).sqrt() * a.cos()).min(0.99),
            (mag * (1.0 - b * b).sqrt() * a.sin()).min(0.99),
            mag * b * 0.4,
            (1.0 - mag * mag).max(0.0).sqrt(),
        ]);
        alpha.push(0.35 + 0.6 * rng.next());
        // 颜色：dc 让亮度落在 0.45..0.85（radiance），高阶系数随阶变小
        let mut c = [0.0f32; 48];
        let base = 0.55 + 0.30 * rng.next();
        c[0] = base * 1.6;
        c[1] = (base * 1.05) * 0.95;
        c[2] = 0.9;
        if sh_deg >= 1 {
            for k in 3..12 {
                c[k] = (rng.next() * 2.0 - 1.0) * 0.22;
            }
        }
        if sh_deg >= 2 {
            for k in 12..27 {
                c[k] = (rng.next() * 2.0 - 1.0) * 0.10;
            }
        }
        sh.push(c);
    }
    Cloud { pos, scale, rot, alpha, sh, sh_deg }
}

// ============================================================ 打包

/// 文件头 16 B：魔数 "VFSP1"(5) + n(4) + sh_deg(1) + 保留(6)
pub const HEADER: usize = 16;

pub fn pack(c: &Cloud, l: &Layout) -> Vec<u8> {
    let mut out = Vec::with_capacity(HEADER + c.len() * l.packed());
    out.extend_from_slice(b"VFSP1");
    out.extend_from_slice(&(c.len() as u32).to_le_bytes());
    out.push(l.sh_deg);
    out.extend_from_slice(&[0u8; 6]);
    let nb = l.coeffs();
    for i in 0..c.len() {
        out.extend_from_slice(&q_pos(c.pos[i][0], l.pos_range).to_le_bytes()[..3]);
        out.extend_from_slice(&q_pos(c.pos[i][1], l.pos_range).to_le_bytes()[..3]);
        out.extend_from_slice(&q_pos(c.pos[i][2], l.pos_range).to_le_bytes()[..3]);
        for k in 0..3 {
            out.push(q_scale(c.scale[i][k]));
        }
        let (r3, om) = q_rot(c.rot[i]);
        out.extend_from_slice(&r3);
        out.push(om);
        out.push(q_alpha(c.alpha[i]));
        for ch in 0..3 {
            for b in 0..nb {
                out.push(q_sh(c.sh[i][ch * 16 + b], sh_band_of(b), l));
            }
        }
    }
    out
}

// ============================================================ 解包

#[inline]
fn rd_i24(b: &[u8]) -> i32 {
    let v = b[0] as i32 | (b[1] as i32) << 8 | (b[2] as i32) << 16;
    if v & 0x0080_0000 != 0 {
        v - 0x0100_0000
    } else {
        v
    }
}

/// `pack` 的逆。返回 None 表示魔数/长度不对。
pub fn unpack(bytes: &[u8], layout: &Layout) -> Option<Cloud> {
    if bytes.len() < HEADER || &bytes[..5] != b"VFSP1" {
        return None;
    }
    let n = u32::from_le_bytes([bytes[5], bytes[6], bytes[7], bytes[8]]) as usize;
    let deg = bytes[9];
    if bytes.len() != HEADER + n * layout.packed() {
        return None;
    }
    let nb = layout.coeffs();
    let mut pos = Vec::with_capacity(n);
    let mut scale = Vec::with_capacity(n);
    let mut rot = Vec::with_capacity(n);
    let mut alpha = Vec::with_capacity(n);
    let mut sh = Vec::with_capacity(n);
    let mut o = HEADER;
    for _ in 0..n {
        let p = [
            d_pos(rd_i24(&bytes[o..o + 3]), layout.pos_range),
            d_pos(rd_i24(&bytes[o + 3..o + 6]), layout.pos_range),
            d_pos(rd_i24(&bytes[o + 6..o + 9]), layout.pos_range),
        ];
        o += 9;
        pos.push(p);
        scale.push([d_scale(bytes[o]), d_scale(bytes[o + 1]), d_scale(bytes[o + 2])]);
        o += 3;
        let r3 = [bytes[o], bytes[o + 1], bytes[o + 2]];
        let om = bytes[o + 3];
        o += 4;
        rot.push(d_rot(r3, om));
        alpha.push(d_alpha(bytes[o]));
        o += 1;
        let mut c = [0.0f32; 48];
        for ch in 0..3 {
            for b in 0..nb {
                c[ch * 16 + b] = d_sh(bytes[o], sh_band_of(b), layout);
                o += 1;
            }
        }
        sh.push(c);
    }
    Some(Cloud { pos, scale, rot, alpha, sh, sh_deg: deg })
}

// ============================================================ 量化误差

#[derive(Clone, Copy, Default)]
pub struct QuantStats {
    pub pos_p50_mm: f32,
    pub pos_p95_mm: f32,
    pub pos_max_mm: f32,
    pub scale_max_rel_pct: f32,
    pub rot_p50_deg: f32,
    pub rot_p95_deg: f32,
    pub rot_max_deg: f32,
    pub alpha_max: f32,
    pub sh_p50_rel_pct: f32,
    pub sh_p95_rel_pct: f32,
    pub sh_max_rel_pct: f32,
    /// 全云平均的 |Δradiance| 与平均 radiance（这两项才是"看起来差多少"）
    pub sh_abs_mean: f32,
    pub sh_mean_rad: f32,
}

fn pct(sorted: &[f32], q: f32) -> f32 {
    if sorted.is_empty() {
        return 0.0;
    }
    let i = ((sorted.len() - 1) as f32 * q).round() as usize;
    sorted[i]
}

/// 16 个方向上的 radiance 相对误差（相对该 splat 的平均 radiance）。
/// 只用 l≤2 的 9 个基（`ibl::sh_basis`），l=3 只算体积不算误差。
pub fn measure(c: &Cloud, l: &Layout, dirs: usize) -> QuantStats {
    let mut st = QuantStats::default();
    let mut dp = Vec::with_capacity(c.len());
    let mut ds = Vec::with_capacity(c.len());
    let mut dr = Vec::with_capacity(c.len());
    let mut da = Vec::with_capacity(c.len());
    let mut dsh = Vec::with_capacity(c.len());
    let mut rot_max: f32 = 0.0;
    let mut alpha_max: f32 = 0.0;
    let mut sh_max: f32 = 0.0;
    let mut abs_all = 0.0f64;
    let mut rad_all = 0.0f64;
    let mut n_abs = 0usize;

    // 方向集：球面均匀（黄金角）
    let mut dirs_v = Vec::with_capacity(dirs);
    for k in 0..dirs {
        let z = 1.0 - 2.0 * (k as f32 + 0.5) / dirs as f32;
        let r = (1.0 - z * z).max(0.0).sqrt();
        let phi = k as f32 * 2.39996323;
        dirs_v.push(Vec3::new(r * phi.cos(), z, r * phi.sin()));
    }

    for i in 0..c.len() {
        // 位置
        let mut e2 = 0.0f32;
        for k in 0..3 {
            let q = q_pos(c.pos[i][k], l.pos_range);
            let d = d_pos(q, l.pos_range);
            let e = (d - c.pos[i][k]).abs();
            if e > e2 {
                e2 = e;
            }
        }
        dp.push(e2 * 1000.0);

        // 缩放
        let mut sr = 0.0f32;
        for k in 0..3 {
            let q = q_scale(c.scale[i][k]);
            let d = d_scale(q);
            let r = ((d - c.scale[i][k]).abs() / c.scale[i][k].max(1e-9)) * 100.0;
            if r > sr {
                sr = r;
            }
        }
        ds.push(sr);

        // 旋转：四元数误差 → 旋转角
        let o = c.rot[i];
        let n = (o[0] * o[0] + o[1] * o[1] + o[2] * o[2] + o[3] * o[3]).sqrt();
        let on = [o[0] / n, o[1] / n, o[2] / n, o[3] / n];
        let (r3, om) = q_rot(on);
        let dq = d_rot(r3, om);
        let dot = (on[0] * dq[0] + on[1] * dq[1] + on[2] * dq[2] + on[3] * dq[3]).abs().min(1.0);
        let ang = 2.0 * dot.acos().to_degrees();
        dr.push(ang);
        if ang > rot_max {
            rot_max = ang;
        }

        // 透明度
        let a = d_alpha(q_alpha(c.alpha[i]));
        let ea = (a - c.alpha[i]).abs();
        da.push(ea);
        if ea > alpha_max {
            alpha_max = ea;
        }

        // SH：16 个方向上的 radiance
        let nb = l.coeffs().min(9);
        let mut se = 0.0f32;
        let mut sm = 0.0f32;
        let mut rel_max: f32 = 0.0;
        let mut sum_exact = 0.0f32;
        let mut n_dir = 0usize;
        for d in &dirs_v {
            let y = sh_basis(*d);
            let (mut ex, mut qx) = (0.0f32, 0.0f32);
            for b in 0..nb {
                let co = c.sh[i][b];
                let qc = d_sh(q_sh(co, sh_band_of(b), l), sh_band_of(b), l);
                ex += co * y[b];
                qx += qc * y[b];
            }
            let e = (qx - ex).abs();
            se += e * e;
            sm += ex.abs();
            sum_exact += ex.abs();
            n_dir += 1;
            abs_all += e as f64;
            rad_all += ex.abs() as f64;
            n_abs += 1;
            if e > rel_max {
                // 只在单方向幅值够大时记相对误差，否则会被 0 附近的除法灌水
                if ex.abs() > 0.02 {
                    rel_max = rel_max.max(e / ex.abs() * 100.0);
                }
            }
        }
        let rms = (se / n_dir as f32).sqrt();
        let mean = sum_exact / n_dir as f32;
        let rel = if mean > 1e-4 { rms / mean * 100.0 } else { 0.0 };
        dsh.push(rel);
        if rel_max > sh_max {
            sh_max = rel_max;
        }
        let _ = sm;
    }

    dp.sort_by(|a, b| a.partial_cmp(b).unwrap());
    ds.sort_by(|a, b| a.partial_cmp(b).unwrap());
    dr.sort_by(|a, b| a.partial_cmp(b).unwrap());
    da.sort_by(|a, b| a.partial_cmp(b).unwrap());
    dsh.sort_by(|a, b| a.partial_cmp(b).unwrap());

    st.pos_p50_mm = pct(&dp, 0.50);
    st.pos_p95_mm = pct(&dp, 0.95);
    st.pos_max_mm = *dp.last().unwrap_or(&0.0);
    st.scale_max_rel_pct = *ds.last().unwrap_or(&0.0);
    st.rot_p50_deg = pct(&dr, 0.50);
    st.rot_p95_deg = pct(&dr, 0.95);
    st.rot_max_deg = rot_max;
    st.alpha_max = alpha_max;
    st.sh_p50_rel_pct = pct(&dsh, 0.50);
    st.sh_p95_rel_pct = pct(&dsh, 0.95);
    st.sh_max_rel_pct = sh_max;
    if n_abs > 0 {
        st.sh_abs_mean = (abs_all / n_abs as f64) as f32;
        st.sh_mean_rad = (rad_all / n_abs as f64) as f32;
    }
    st
}

// ============================================================ 显存 / 采集

/// 1080p 的帧缓冲底噪：颜色 8 B + 深度 4 B + alpha 4 B + 约 4 MB 的其他
pub const FB_1080P_MB: f32 = 1920.0 * 1080.0 * 16.0 / 1048576.0 + 4.0;

/// 常驻显存（MB）：records + 排序索引（8 B: key+payload）+ 帧缓冲 + 每 tile 计数/偏移
pub fn vram_mb(n: usize, l: &Layout, tiles: usize) -> f32 {
    let rec = n * l.gpu() + n * 8 + tiles * 64;
    (rec as f32) / 1048576.0 + FB_1080P_MB
}

pub fn disk_mb(n: usize, l: &Layout) -> f32 {
    (n * l.packed()) as f32 / 1048576.0
}

pub fn ply_mb(n: usize, l: &Layout) -> f32 {
    (n * l.ply()) as f32 / 1048576.0
}

/// 一条街的表面积（m²）：地面 2*w*L + 两侧墙 2*L*h + （不含屋顶）
pub fn street_area_m2(length_m: f32, half_width_m: f32, wall_h_m: f32) -> f32 {
    length_m * (2.0 * half_width_m + 2.0 * wall_h_m)
}

/// 给定 splat 半径，每 m² 需要多少 splat（投影后铺满，无重叠）：1/(2r)²
pub fn splats_per_m2(radius_m: f32) -> f32 {
    1.0 / (2.0 * radius_m) * 1.0 / (2.0 * radius_m)
}
