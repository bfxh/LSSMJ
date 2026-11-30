//! 第 6 格：环境光从哪来 —— splat 场景当"捕获器"，投成 SH9 喂给 mesh。
//!
//! 这一格要回答三个问题，每个都要有数：
//!
//! ① **splat 渲染器能不能当捕获器？** 能，但必须读线性 HDR 缓冲（`Render::linear`）。
//!    走 `Render::img` 那 8bit 的话，辐亮度 26 的太阳和 0.5 的天空都变成"接近 255"，
//!    投出来的 SH9 是一团白噪 —— 这正是"环境光有名无实"的物理起点。
//!
//! ② **9 个系数能把辐照度还原到什么程度？** 跟暴力半球积分比，并且把误差拆成
//!    "捕获分辨率"（64² 立方图直接积分）和"SH 截断"（DC / l≤1 / l≤2）两项。
//!    拆不开的话，"误差 6%"到底该怪谁就说不清。
//!
//! ③ **金属为什么只能是平灰块？** 因为反射要的是**方向性辐射亮度**，不是辐照度。
//!    SH9 把 3.6° 的太阳摊到整个球面上，太阳方向的辐射亮度误差 >90%，
//!    所以 SH9 只配做漫反射环境项；高光必须走 cubemap mip 链。这是两种不同的量，
//!    混用就是"参数都对、看着是塑料"。
//!
//! 全链路闭环：`env_radiance` 这一个解析函数同时是
//!   · 生成 splat 环境的颜色（环境被"拍"成 12000 颗高斯组成的球壳）
//!   · 暴力半球积分的被积函数（辐照度真值）
//!   · 反射方向颜色的真值（金属球的对照）
//! 所以 解析 → splat → 捕获 → SH → 重建 的每一环都能对着解析值量误差，
//! 不需要再跑一遍 PT（那会把 PT 自己的方差混进来）。

use std::f32::consts::PI;

use crate::math::{tangent_basis, Vec3};
use crate::scene::{Camera, Rng, Scene, Splat};
use crate::tiled::render_tiled;

#[inline]
pub fn v3(x: f32, y: f32, z: f32) -> Vec3 {
    Vec3::new(x, y, z)
}

// ============================================================ 解析环境
// 一个"有高频也有低频"的环境，故意的：
//   · 天空渐变 + 暖地面  → 低频，SH9 该抓得住
//   · 地平线的硬跳变      → 中频，SH9 会振铃（Gibbs）
//   · 3.6° 的太阳盘       → 高频，SH9 必然糊掉，金属必须靠 mip
// 缺任何一项，这一格就测不出"SH 到底能干什么、不能干什么"。

/// 太阳方向，和 contact/gi 里那盏灯同一个方向（dir = (-0.40, 0.85, 0.35)）。
pub fn sun_dir() -> Vec3 {
    v3(-0.40, 0.85, 0.35).normalize()
}

/// 太阳盘内的峰值辐亮度。26 是故意的：天空才 0.3~0.6，动态范围 ~50:1。
pub const SUN_PEAK: f32 = 26.0;
pub const SUN_RADIUS_DEG: f32 = 3.6;

/// 天空 + 地面（低频，无太阳）
pub fn env_base(d: Vec3) -> Vec3 {
    let d = d.normalize();
    let sky_h = v3(0.60, 0.66, 0.76); // 地平线附近（偏白偏蓝）
    let sky_z = v3(0.14, 0.22, 0.38); // 天顶（深蓝）
    let ground = v3(0.30, 0.24, 0.19); // 地面（暖褐）
    if d.y >= 0.0 {
        // 地平线很亮、天顶暗：这个梯度就是"天光从上面来"的全部信息
        let t = d.y.powf(0.45);
        sky_h * (1.0 - t) + sky_z * t
    } else {
        let t = (-d.y).powf(0.8);
        ground * (1.0 - 0.45 * t)
    }
}

/// 太阳盘 + 光晕（高频）
pub fn env_sun(d: Vec3) -> Vec3 {
    let d = d.normalize();
    let cs = d.dot(sun_dir());
    let r_in = SUN_RADIUS_DEG.to_radians().cos();
    if cs > r_in {
        let w = ((cs - r_in) / (1.0 - r_in)).clamp(0.0, 1.0);
        v3(1.00, 0.96, 0.88) * (SUN_PEAK * w.sqrt())
    } else if cs > 0.55 {
        let w = ((cs - 0.55) / (r_in - 0.55)).clamp(0.0, 1.0);
        v3(1.00, 0.90, 0.76) * (0.9 * w * w)
    } else {
        v3(0.0, 0.0, 0.0)
    }
}

/// 环境的辐射亮度 L(ω)。线性、HDR、无 tonemap。
pub fn env_radiance(d: Vec3) -> Vec3 {
    env_base(d) + env_sun(d)
}

/// 同一个环境，但**没有太阳** —— 用来验证"太阳到底该不该塞进探针"
pub fn env_radiance_nosun(d: Vec3) -> Vec3 {
    env_base(d)
}

/// 把解析环境"拍"成一圈高斯（球壳，内表面朝球心）。
///
/// 这就是路线 C 里"背景是 splat"的最朴素形态：真实项目里这些高斯是训练出来的，
/// 这里是为了让 捕获→SH 这条链路有一个**已知真值**，所以直接按解析环境染色。
pub fn env_scene(center: Vec3, radius: f32, count: usize, with_sun: bool) -> Scene {
    let mut splats = Vec::with_capacity(count);
    // 每颗高斯该占多大：球面积 / 数量，再乘 0.75 让相邻的叠一点（否则有针孔）
    let sigma = radius * (4.0 * PI / count as f32).sqrt() * 0.75;
    let ga = PI * (1.0 + 5f32.sqrt()); // 黄金角

    for i in 0..count {
        // Fibonacci 球面均匀采样（比经纬网格均匀得多，不会在两极堆积）
        let k = (i as f32 + 0.5) / count as f32;
        let ct = 1.0 - 2.0 * k;
        let st = (1.0 - ct * ct).max(0.0).sqrt();
        let th = ga * i as f32;
        let d = v3(st * th.cos(), ct, st * th.sin());

        splats.push(Splat {
            pos: center + d * radius,
            scale: v3(sigma, sigma, sigma),
            rot: [1.0, 0.0, 0.0, 0.0],
            opacity: 0.95,
            color: if with_sun { env_radiance(d) } else { env_radiance_nosun(d) },
        });
    }

    // bg 必须是黑：球壳是全封闭的，任何"透出来"的像素都说明壳有洞，
    // 黑洞会安静地污染 SH 的低阶系数。
    Scene { tris: Vec::new(), splats, bg: v3(0.0, 0.0, 0.0) }
}

// ============================================================ cubemap
// 6 个面，(fwd, up)。right = up × fwd，和 Camera::basis 完全一致 ——
// 捕获和查表必须共用同一套坐标，否则接缝会错半个角度，而错多少看不出来。

pub const FACE_NAMES: [&str; 6] = ["+x", "-x", "+y", "-y", "+z", "-z"];

pub fn face_basis(face: usize) -> (Vec3, Vec3) {
    match face {
        0 => (v3(1.0, 0.0, 0.0), v3(0.0, 1.0, 0.0)),
        1 => (v3(-1.0, 0.0, 0.0), v3(0.0, 1.0, 0.0)),
        // ±Y 面的 up 不能再用 +Y（和 fwd 平行，叉积退化）
        2 => (v3(0.0, 1.0, 0.0), v3(0.0, 0.0, 1.0)),
        3 => (v3(0.0, -1.0, 0.0), v3(0.0, 0.0, 1.0)),
        4 => (v3(0.0, 0.0, 1.0), v3(0.0, 1.0, 0.0)),
        _ => (v3(0.0, 0.0, -1.0), v3(0.0, 1.0, 0.0)),
    }
}

#[derive(Clone)]
pub struct Cube {
    pub res: usize,
    /// 6 × res×res。**线性 HDR**，不是 8bit。
    pub faces: Vec<Vec<Vec3>>,
}

/// 像素 (x,y) 在面 face 上对应的方向。捕获和查表都走这一个函数，误差只可能来自
/// 双线性插值，不可能来自"两套坐标系对不上"。
pub fn dir_of(face: usize, x: usize, y: usize, res: usize) -> Vec3 {
    let (fwd, up) = face_basis(face);
    let right = up.cross(fwd).normalize();
    let f = res as f32 * 0.5; // 90° 视场 ⇒ focal = h/2（和 Camera::focal 一致）
    let u = (x as f32 - res as f32 * 0.5) / f;
    let v = -(y as f32 - res as f32 * 0.5) / f;
    (fwd + right * u + up * v).normalize()
}

/// 该像素占的立体角。立方图面上的雅可比：(1+u²+v²)^(-3/2)。
pub fn solid_angle(x: usize, y: usize, res: usize) -> f32 {
    let f = res as f32 * 0.5;
    let u = (x as f32 - res as f32 * 0.5) / f;
    let v = -(y as f32 - res as f32 * 0.5) / f;
    (1.0 / (f * f)) * (1.0 + u * u + v * v).powf(-1.5)
}

pub fn capture(scene: &Scene, center: Vec3, res: usize) -> (Cube, f64) {
    let t0 = std::time::Instant::now();
    let mut faces = Vec::with_capacity(6);
    let mut stats = Vec::with_capacity(6);
    for f in 0..6 {
        let (fwd, up) = face_basis(f);
        let mut cam = Camera::new(center, center + fwd, 90.0, 0.05, 1000.0, res, res);
        cam.up = up;
        let (r, st) = render_tiled(scene, &cam, 0.05, 16);
        // 关键：取 linear，不取 img
        faces.push(r.linear);
        stats.push(st.pixel_evals);
    }
    let ms = t0.elapsed().as_secs_f64() * 1000.0;
    let _ = stats;
    (Cube { res, faces }, ms)
}

impl Cube {
    /// 该像素栅格自己的立体角总和 / 4π。像素中心偏了半格，总和不会是整 4π，
    /// 投影时按它归一 —— 报出来，不藏。
    pub fn quad_ratio(&self) -> f32 {
        let mut raw = 0.0f32;
        for y in 0..self.res {
            for x in 0..self.res {
                raw += solid_angle(x, y, self.res);
            }
        }
        raw * 6.0 / (4.0 * PI)
    }

    pub fn max_radiance(&self) -> f32 {
        let mut m = 0.0f32;
        for f in &self.faces {
            for c in f {
                m = m.max(c.x).max(c.y).max(c.z);
            }
        }
        m
    }

    /// 双线性查表
    pub fn sample(&self, d: Vec3) -> Vec3 {
        let (face, u, v) = project_dir(d);
        self.sample_uv(face, u, v)
    }

    fn sample_uv(&self, face: usize, u: f32, v: f32) -> Vec3 {
        let res = self.res;
        let f = res as f32 * 0.5;
        let x = (f + u * f).clamp(0.0, res as f32 - 1.0);
        let y = (f - v * f).clamp(0.0, res as f32 - 1.0);
        let x0 = x.floor() as usize;
        let y0 = y.floor() as usize;
        let x1 = (x0 + 1).min(res - 1);
        let y1 = (y0 + 1).min(res - 1);
        let fx = x - x0 as f32;
        let fy = y - y0 as f32;
        let img = &self.faces[face];
        let a = img[y0 * res + x0] * (1.0 - fx) + img[y0 * res + x1] * fx;
        let b = img[y1 * res + x0] * (1.0 - fx) + img[y1 * res + x1] * fx;
        a * (1.0 - fy) + b * fy
    }

    /// 盒式降采样到指定分辨率（整数倍）。用来把"超采样再降采样"和"直接低分辨率捕获"
    /// 摆在一起 —— 前者是抗锯齿，后者是给高斯壳上点采样，两件事。
    pub fn downsample(&self, target: usize) -> Cube {
        let factor = (self.res / target.max(1)).max(1);
        if factor <= 1 {
            return self.clone();
        }
        let nr = self.res / factor;
        let inv = 1.0 / (factor * factor) as f32;
        let mut faces = Vec::with_capacity(6);
        for face in 0..6 {
            let src = &self.faces[face];
            let mut dst = vec![v3(0.0, 0.0, 0.0); nr * nr];
            for y in 0..nr {
                for x in 0..nr {
                    let mut s = v3(0.0, 0.0, 0.0);
                    for dy in 0..factor {
                        for dx in 0..factor {
                            s = s + src[(y * factor + dy) * self.res + x * factor + dx];
                        }
                    }
                    dst[y * nr + x] = s * inv;
                }
            }
            faces.push(dst);
        }
        Cube { res: nr, faces }
    }

    /// mip 链（2×2 方框下采样）。注意这是**方框**，不是 GGX 预滤波 ——
    /// 它只能证明"高光有形状"，不能证明"高光的宽度物理正确"。
    /// 而且它按**索引**取样，跨面不混 → 粗糙度大时球上能看到立方体的棱（见 `seam_jump`）。
    pub fn mips(&self) -> Vec<Cube> {
        let mut out = vec![self.clone()];
        let mut cur = self.clone();
        while cur.res > 1 {
            let nr = cur.res / 2;
            let mut faces = Vec::with_capacity(6);
            for face in 0..6 {
                let src = &cur.faces[face];
                let mut dst = Vec::with_capacity(nr * nr);
                for y in 0..nr {
                    for x in 0..nr {
                        let i = 2 * y * cur.res + 2 * x;
                        let s = src[i] + src[i + 1] + src[i + cur.res] + src[i + cur.res + 1];
                        dst.push(s * 0.25);
                    }
                }
                faces.push(dst);
            }
            cur = Cube { res: nr, faces };
            out.push(cur.clone());
        }
        out
    }

    /// 跨面无缝的 mip 链：每一级都**从上一级的 padded 版本按方向重采样**，
    /// 于是边界纹素的 2×2 邻域会自动取到相邻面上的纹素。
    /// 返回的是带 1 纹素守卫环的 `Padded`，查表也得用它（见 `sample_lod_pad`）。
    pub fn mips_seamless(&self) -> Vec<Padded> {
        let mut cubes = vec![self.clone()];
        let mut cur = self.clone();
        while cur.res > 1 {
            let nr = cur.res / 2;
            let padded = cur.pad();
            let mut faces = Vec::with_capacity(6);
            for face in 0..6 {
                let mut dst = Vec::with_capacity(nr * nr);
                for y in 0..nr {
                    for x in 0..nr {
                        // 四个**角点**方向（不是四个索引）：角点落在面外时，
                        // sample 会把它们投到邻居面上 —— 这才是真的跨面盒式滤波。
                        let mut s = v3(0.0, 0.0, 0.0);
                        for cy in 0..2 {
                            for cx in 0..2 {
                                let u = -1.0 + (2 * x + cx) as f32 * 2.0 / cur.res as f32;
                                let v = -1.0 + (2 * y + cy) as f32 * 2.0 / cur.res as f32;
                                s = s + padded.sample_uv(face, u, v);
                            }
                        }
                        dst.push(s * 0.25);
                    }
                }
                faces.push(dst);
            }
            cur = Cube { res: nr, faces };
            cubes.push(cur.clone());
        }
        cubes.iter().map(|c| c.pad()).collect()
    }

    /// 给每个面加 1 圈守卫纹素：越界面外**半格**的方向，直接查邻居面。
    /// 有了它，双线性再也不会在棱上"卡住"（卡住就是肉眼看到的那条边）。
    ///
    /// 坐标用**纹素中心约定**（不是角点）：原始纹素 i 的中心在 u = (2i+1)/res - 1，
    /// 于是守卫纹素 p=0 ↔ i=-1、p=res+1 ↔ i=res 都正好落在面外半格，两侧对称。
    /// 用角点约定会退化成"只有左边/上边有守卫，右边/下边的守卫就是棱本身"。
    pub fn pad(&self) -> Padded {
        let res = self.res;
        let pr = res + 2;
        let mut faces = Vec::with_capacity(6);
        for face in 0..6 {
            let mut dst = Vec::with_capacity(pr * pr);
            for y in 0..pr {
                for x in 0..pr {
                    let cu = (2.0 * (x as f32 - 1.0) + 1.0) / res as f32 - 1.0;
                    let cv = -((2.0 * (y as f32 - 1.0) + 1.0) / res as f32 - 1.0);
                    let d = {
                        let (fwd, up) = face_basis(face);
                        let right = up.cross(fwd).normalize();
                        (fwd + right * cu + up * cv).normalize()
                    };
                    dst.push(self.sample(d));
                }
            }
            faces.push(dst);
        }
        Padded { res: pr, faces }
    }
}

/// 带 1 纹素守卫环的立方图
#[derive(Clone)]
pub struct Padded {
    pub res: usize,
    pub faces: Vec<Vec<Vec3>>,
}

impl Padded {
    fn sample_uv(&self, face: usize, u: f32, v: f32) -> Vec3 {
        // 方向 → 原始纹素坐标（中心约定）→ padded 坐标（+1 圈）
        let r = (self.res - 2) as f32;
        let x = (u + 1.0) * r * 0.5 + 0.5;
        let y = (1.0 - v) * r * 0.5 + 0.5;
        let x0 = x.floor().max(0.0) as usize;
        let y0 = y.floor().max(0.0) as usize;
        let x1 = (x0 + 1).min(self.res - 1);
        let y1 = (y0 + 1).min(self.res - 1);
        let fx = (x - x0 as f32).clamp(0.0, 1.0);
        let fy = (y - y0 as f32).clamp(0.0, 1.0);
        let img = &self.faces[face];
        let a = img[y0 * self.res + x0] * (1.0 - fx) + img[y0 * self.res + x1] * fx;
        let b = img[y1 * self.res + x0] * (1.0 - fx) + img[y1 * self.res + x1] * fx;
        a * (1.0 - fy) + b * fy
    }

    pub fn sample(&self, d: Vec3) -> Vec3 {
        let (face, u, v) = project_dir(d);
        self.sample_uv(face, u, v)
    }
}

pub fn sample_lod_pad(mips: &[Padded], d: Vec3, lod: f32) -> Vec3 {
    let max = (mips.len() - 1) as f32;
    let l = lod.clamp(0.0, max);
    let lo = l.floor();
    let hi = (lo + 1.0).min(max);
    let t = l - lo;
    let a = mips[lo as usize].sample(d);
    let b = mips[hi as usize].sample(d);
    a * (1.0 - t) + b * t
}

/// 立方体的 12 条棱上的颜色跳变：(mean, max)。
/// 做法是沿每条棱走一遍，在棱的两侧各取一个"贴近棱"的方向，比它们查出来的颜色。
///
/// **步长必须是纹素单位，不能是固定角度**：固定 1.1°/0.02 rad 在 96² 上还不到一个
/// 纹素（接缝根本进不了采样足迹，指标自带"看不见"），在 6² 上却只有 0.15 个纹素
/// （等于什么都没测到）。所以这里取 ±0.6 纹素（一纹素 ≈ 2/res 弧度）。
pub fn seam_jump(c: &Cube) -> (f32, f32) {
    let dlt = 1.2 / c.res as f32;
    seam_jump_with(|d| c.sample(d), dlt)
}

pub fn seam_jump_pad(p: &Padded) -> (f32, f32) {
    let dlt = 1.2 / (p.res - 2) as f32;
    seam_jump_with(|d| p.sample(d), dlt)
}

fn seam_jump_with<F: Fn(Vec3) -> Vec3>(sample: F, dlt: f32) -> (f32, f32) {
    let mut sum = 0.0f32;
    let mut n = 0usize;
    let mut worst = 0.0f32;
    for a in 0..3usize {
        for b in (a + 1)..3usize {
            let c3 = 3 - a - b;
            for sa in [1.0f32, -1.0] {
                for sb in [1.0f32, -1.0] {
                    for step in 0..17 {
                        let t = -0.96 + 1.92 * step as f32 / 16.0;
                        let ca = slot(a, sa);
                        let cb = slot(b, sb);
                        let cc = slot(c3, t);
                        // 从 a 面一侧贴近棱 / 从 b 面一侧贴近棱
                        let da = (ca + cb * (1.0 - dlt) + cc).normalize();
                        let db = (ca * (1.0 - dlt) + cb + cc).normalize();
                        let j = (sample(da) - sample(db)).length();
                        sum += j;
                        n += 1;
                        if j > worst {
                            worst = j;
                        }
                    }
                }
            }
        }
    }
    (sum / n as f32, worst)
}

fn slot(i: usize, v: f32) -> Vec3 {
    match i {
        0 => v3(v, 0.0, 0.0),
        1 => v3(0.0, v, 0.0),
        _ => v3(0.0, 0.0, v),
    }
}

/// 方向 → (面, u, v)。用点积选面、用基向量反解 u/v，和 `dir_of` 互逆。
pub fn project_dir(d: Vec3) -> (usize, f32, f32) {
    let d = d.normalize();
    let mut best = 0usize;
    let mut bf = f32::MIN;
    for f in 0..6 {
        let (fwd, _) = face_basis(f);
        let dot = d.dot(fwd);
        if dot > bf {
            bf = dot;
            best = f;
        }
    }
    let (fwd, up) = face_basis(best);
    let right = up.cross(fwd).normalize();
    let k = 1.0 / d.dot(fwd);
    (best, d.dot(right) * k, d.dot(up) * k)
}

pub fn sample_lod(mips: &[Cube], d: Vec3, lod: f32) -> Vec3 {
    let max = (mips.len() - 1) as f32;
    let l = lod.clamp(0.0, max);
    let lo = l.floor();
    let hi = (lo + 1.0).min(max);
    let t = l - lo;
    let a = mips[lo as usize].sample(d);
    let b = mips[hi as usize].sample(d);
    a * (1.0 - t) + b * t
}

// ============================================================ SH9
// 实球谐，正交归一，Ramamoorthi & Hanrahan 2001 的次序：
//   [0] DC  [1..3] l=1 (y,z,x)  [4..8] l=2 (xy,yz,3z²-1,xz,x²-y²)
// 多项式里的第三个分量当极轴。这里 (x,y,z) 直接喂进去（极轴 = 世界 z），
// 因为余弦核是旋转对称的，A_l 与基的朝向无关 —— 只要投影和重建用同一套基就成立。

pub fn sh_basis(d: Vec3) -> [f32; 9] {
    let (x, y, z) = (d.x, d.y, d.z);
    [
        0.282_094_8,
        0.488_602_8 * y,
        0.488_602_8 * z,
        0.488_602_8 * x,
        1.092_548_3 * x * y,
        1.092_548_3 * y * z,
        0.315_391_8 * (3.0 * z * z - 1.0),
        1.092_548_3 * x * z,
        0.546_274_2 * (x * x - y * y),
    ]
}

/// 第 i 个系数属于第几阶
pub fn sh_band(i: usize) -> usize {
    match i {
        0 => 0,
        1..=3 => 1,
        _ => 2,
    }
}

/// 余弦核的球谐系数：A_0 = π, A_1 = 2π/3, A_2 = π/4，l>2 为 0（奇数阶全为 0）。
pub fn sh_a(l: usize) -> f32 {
    match l {
        0 => PI,
        1 => 2.0 * PI / 3.0,
        _ => PI / 4.0,
    }
}

pub fn sh_project(cube: &Cube) -> [Vec3; 9] {
    let res = cube.res;
    let k = 1.0 / cube.quad_ratio(); // 像素栅格没盖满整球，归一回去
    let mut c = [v3(0.0, 0.0, 0.0); 9];
    for face in 0..6 {
        for y in 0..res {
            for x in 0..res {
                let dw = solid_angle(x, y, res) * k;
                let d = dir_of(face, x, y, res);
                let l = cube.faces[face][y * res + x];
                let b = sh_basis(d);
                for i in 0..9 {
                    c[i] = c[i] + l * (b[i] * dw);
                }
            }
        }
    }
    c
}

/// 辐照度 E(n)，band 控制截断：0 = 只 DC，1 = l≤1，2 = l≤2（完整 9 系数）
pub fn irradiance_sh(c: &[Vec3; 9], n: Vec3, band: usize) -> Vec3 {
    let n = n.normalize();
    let b = sh_basis(n);
    let mut s = v3(0.0, 0.0, 0.0);
    for i in 0..9 {
        let l = sh_band(i);
        if l > band {
            continue;
        }
        s = s + c[i] * (sh_a(l) * b[i]);
    }
    s
}

/// 辐射亮度 L(d)（**不是辐照度**）。截断到 l≤band。
/// 拿这个当反射源就是"金属平灰"的根因 —— 见 `sh9_smears_the_sun`。
pub fn radiance_sh(c: &[Vec3; 9], d: Vec3, band: usize) -> Vec3 {
    let d = d.normalize();
    let b = sh_basis(d);
    let mut s = v3(0.0, 0.0, 0.0);
    for i in 0..9 {
        if sh_band(i) > band {
            continue;
        }
        s = s + c[i] * b[i];
    }
    s
}

// ============================================================ 三种"真值"
// 同一个环境的三种表达，差多少就是误差来源：
//   · analytic  : env_radiance，无限分辨率（真值）
//   · cube_bf   : 64² 立方图直接积分（捕获分辨率的上限）
//   · sh9       : 9 个系数（截断的上限）

/// 余弦加权半球采样：E ≈ π·mean(L)。方差极低，4096 样本就够。
pub fn irradiance_brute(n: Vec3, samples: usize, seed: u64) -> Vec3 {
    irradiance_brute_fn(env_radiance, n, samples, seed)
}

pub fn irradiance_brute_fn(f: fn(Vec3) -> Vec3, n: Vec3, samples: usize, seed: u64) -> Vec3 {
    let n = n.normalize();
    let (t1, t2) = tangent_basis(n);
    let mut rng = Rng(seed);
    let mut acc = v3(0.0, 0.0, 0.0);
    for _ in 0..samples {
        let u1 = rng.f();
        let u2 = rng.f();
        let r = u1.sqrt();
        let phi = 2.0 * PI * u2;
        let x = r * phi.cos();
        let y = r * phi.sin();
        let z = (1.0 - u1).max(0.0).sqrt();
        acc = acc + f(t1 * x + t2 * y + n * z);
    }
    acc * (PI / samples as f32)
}

/// 立方图里落在太阳盘内的像素数。这个数决定"辐照度能不能积分准"：
/// 太阳只占 1~6 个像素时，任何分辨率都会在太阳能量上抖 —— 不是精度问题，是采样问题。
pub fn sun_pixels(cube: &Cube) -> usize {
    let sd = sun_dir();
    let lim = SUN_RADIUS_DEG.to_radians().cos();
    let res = cube.res;
    let mut n = 0usize;
    for f in 0..6 {
        for y in 0..res {
            for x in 0..res {
                if dir_of(f, x, y, res).dot(sd) > lim {
                    n += 1;
                }
            }
        }
    }
    n
}

/// 64² 立方图直接积分 E(n) = Σ L·max(0,n·d)·dω。不带 SH。
pub fn irradiance_cube(cube: &Cube, n: Vec3) -> Vec3 {
    let n = n.normalize();
    let res = cube.res;
    let k = 1.0 / cube.quad_ratio();
    let mut acc = v3(0.0, 0.0, 0.0);
    for face in 0..6 {
        for y in 0..res {
            for x in 0..res {
                let d = dir_of(face, x, y, res);
                let c = n.dot(d);
                if c <= 0.0 {
                    continue;
                }
                acc = acc + cube.faces[face][y * res + x] * (c * solid_angle(x, y, res) * k);
            }
        }
    }
    acc
}

/// 环境平均辐亮度 L̄（球面平均）。一个"最聪明的常量环境"能给出的辐照度
/// 就该是 π·L̄ —— 拿它当常量环境的上限，不是随便挑一个 0.5。
pub fn mean_radiance(cube: &Cube) -> Vec3 {
    let res = cube.res;
    let k = 1.0 / cube.quad_ratio();
    let mut acc = v3(0.0, 0.0, 0.0);
    for face in 0..6 {
        for y in 0..res {
            for x in 0..res {
                acc = acc + cube.faces[face][y * res + x] * (solid_angle(x, y, res) * k);
            }
        }
    }
    acc * (1.0 / (4.0 * PI))
}

// ============================================================ 金属球
// 一个只有反射项的球：颜色 = F(θ)·L(reflect)。没有漫反射、没有高光模型，
// 这样"环境光错到什么程度"不会被 BRDF 的形状掩盖。

#[derive(Clone, Copy, PartialEq)]
pub enum Metal {
    /// 没有环境，只有 F0 常数 —— 现在那堆 metallic 0.55 的真实处境
    Flat,
    /// 用 SH9 重建的**辐射亮度**当反射源（错误用法）
    Sh,
    /// 用 cubemap mip 当反射源（正确用法）
    Mip,
    /// 解析环境直接当反射源（真值，锐）
    Env,
}

pub const F0: f32 = 0.85; // 铝

/// 渲染一个球。view 方向跟着 base_camera 看过去，roughness 只影响 mip。
pub fn ball(sh: &[Vec3; 9], mips: &[Cube], method: Metal, roughness: f32, size: usize) -> Vec<Vec3> {
    let lod = roughness * 6.0;
    ball_with(sh, method, size, |d| sample_lod(mips, d, lod))
}

/// 同上，但用带守卫环的 mip（跨面双线性，没有立方体的棱）
pub fn ball_pad(sh: &[Vec3; 9], mips: &[Padded], method: Metal, roughness: f32, size: usize) -> Vec<Vec3> {
    let lod = roughness * 6.0;
    ball_with(sh, method, size, |d| sample_lod_pad(mips, d, lod))
}

pub fn ball_with<F: Fn(Vec3) -> Vec3>(sh: &[Vec3; 9], method: Metal, size: usize, env: F) -> Vec<Vec3> {
    let mut img = vec![v3(0.0, 0.0, 0.0); size * size];
    // 观察方向：和 base_camera 同一朝向（eye→target 的反向）
    let fwd = v3(-0.617, -0.090, -0.785).normalize();
    let toward_viewer = -fwd;
    let up = v3(0.0, 1.0, 0.0);
    let right = up.cross(toward_viewer).normalize();
    let up2 = toward_viewer.cross(right).normalize();

    for py in 0..size {
        for px in 0..size {
            let u = (px as f32 + 0.5) / size as f32 * 2.0 - 1.0;
            let v = -((py as f32 + 0.5) / size as f32 * 2.0 - 1.0);
            let rr = u * u + v * v;
            if rr > 1.0 {
                continue;
            }
            let w = (1.0 - rr).max(0.0).sqrt();
            let n = (right * u + up2 * v + toward_viewer * w).normalize();
            let r = n * (2.0 * n.dot(toward_viewer)) - toward_viewer; // reflect
            let ca = n.dot(toward_viewer).clamp(0.0, 1.0);
            let f = F0 + (1.0 - F0) * (1.0 - ca).powi(5);

            let base = match method {
                Metal::Flat => v3(0.5, 0.5, 0.5),
                Metal::Sh => radiance_sh(sh, r, 2),
                Metal::Mip => env(r),
                Metal::Env => env_radiance(r),
            };
            img[py * size + px] = base * f;
        }
    }
    img
}

/// 球面统计：平均亮度、亮度标准差（"看起来是不是一块塑料"最直接的数）、峰值
pub fn ball_stats(img: &[Vec3], size: usize) -> (f32, f32, f32) {
    let mut n = 0.0f32;
    let mut s = 0.0f32;
    let mut s2 = 0.0f32;
    let mut mx = 0.0f32;
    for p in 0..size * size {
        let c = crate::gi::luma(img[p]);
        if img[p].x == 0.0 && img[p].y == 0.0 && img[p].z == 0.0 {
            continue; // 圆外的黑
        }
        n += 1.0;
        s += c;
        s2 += c * c;
        mx = mx.max(c);
    }
    if n <= 0.0 {
        return (0.0, 0.0, 0.0);
    }
    let m = s / n;
    let var = (s2 / n - m * m).max(0.0);
    (m, var.sqrt(), mx)
}

/// 立方图里"黑像素"的比例 —— 壳上有洞的直接证据（洞会安静地压低所有低阶系数）
pub fn hole_ratio(cube: &Cube) -> f32 {
    let mut hole = 0usize;
    let mut n = 0usize;
    for f in &cube.faces {
        for c in f {
            n += 1;
            if c.x.max(c.y).max(c.z) < 0.05 {
                hole += 1;
            }
        }
    }
    hole as f32 / n as f32
}

/// 相对误差 |a-b| / |b|
pub fn rel_err(a: Vec3, b: Vec3) -> f32 {
    (a - b).length() / b.length().max(1e-6)
}

/// 球面上的经纬采样（只为出图，极点有畸变，不参与任何统计）
pub fn latlong_dir(i: usize, j: usize, w: usize, h: usize) -> Vec3 {
    let lon = 2.0 * PI * (i as f32 + 0.5) / w as f32;
    let lat = PI * ((j as f32 + 0.5) / h as f32 - 0.5);
    v3(lat.cos() * lon.cos(), lat.sin(), lat.cos() * lon.sin())
}
