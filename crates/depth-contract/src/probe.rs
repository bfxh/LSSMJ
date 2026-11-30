//! 第 7 格：探针不是一张图，是一套**带位置和可见性**的查询。
//!
//! 第 6 格把"环境光从哪来"解决了：从 splat 场景里捕获一张立方图，投成 9 个系数，
//! 对辐照度的误差 3.13%（贴着捕获地板）。但那张立方图是在**一个点**上抓的。
//! 一旦它被贴到离那个点几米的表面上，两个毛病立刻出现：
//!
//! ① **视差**：表面以为自己在探针的位置。近处遮挡物（车体、雨棚、柱子）的
//!    遮挡角完全错位 —— 檐下地面本该暗，却按"房间中央"的天光算。
//! ② **自身几何的身份**：捕获时那个物体本身在不在图里？
//!    · 藏起来（Hide）→ 它不遮挡自己，檐下地面偏亮
//!    · 当黑遮挡体（Black）→ 只保留遮挡、不发光，这是"自身"该有的身份
//!    · 当发光体（Lit）→ 自己照亮自己，能量凭空多一份
//!
//! 这一格把这三件事都量出来，并把"多探针 + 三线性插值"的成本/收益摆平：
//! 单探针 vs 栅格 vs 每点一个探针（理想），三个数一起看才知道该买哪一档。
//!
//! 参考真值 = **解析环境 + 局部几何遮挡**（`irradiance_occl`），一级环境光，
//! 不含面间反弹（那是第 5 格已经量过的 73% 那一摊，这里刻意不混进来）。

use std::f32::consts::PI;

use crate::ibl::{self, v3, Cube};
use crate::math::{ray_hits_box, tangent_basis, Vec3};
use crate::scene::{Rng, Scene, Tri};

#[derive(Clone, Copy)]
pub struct Aabb {
    pub bmin: Vec3,
    pub bmax: Vec3,
}

impl Aabb {
    pub fn hits(&self, o: Vec3, d: Vec3) -> bool {
        ray_hits_box(o, d, self.bmin, self.bmax, 1e-3, 60.0)
    }
}

/// 点是否落在（或贴着）这个盒子 —— 采样点/探针落在实体里，余弦积分会全被挡，
/// 真值≈0，任何相对误差都会爆成百分之几千。必须先剔除这类点。
pub fn inside(a: Aabb, p: Vec3, margin: f32) -> bool {
    p.x > a.bmin.x - margin
        && p.x < a.bmax.x + margin
        && p.y > a.bmin.y - margin
        && p.y < a.bmax.y + margin
        && p.z > a.bmin.z - margin
        && p.z < a.bmax.z + margin
}

/// 长方体 → 12 个三角形（光栅器不剔除背面，绕序随意）
pub fn box_mesh(a: Aabb, color: Vec3) -> Vec<Tri> {
    let mut out = Vec::new();
    let (lo, hi) = (a.bmin, a.bmax);
    let c = [color; 3];

    let quads: [(Vec3, Vec3, Vec3, Vec3, Vec3); 6] = [
        // (p0, p1, p2, p3, n)
        (
            v3(lo.x, hi.y, lo.z),
            v3(hi.x, hi.y, lo.z),
            v3(hi.x, hi.y, hi.z),
            v3(lo.x, hi.y, hi.z),
            v3(0.0, 1.0, 0.0),
        ),
        (
            v3(lo.x, lo.y, hi.z),
            v3(hi.x, lo.y, hi.z),
            v3(hi.x, lo.y, lo.z),
            v3(lo.x, lo.y, lo.z),
            v3(0.0, -1.0, 0.0),
        ),
        (
            v3(lo.x, lo.y, lo.z),
            v3(lo.x, hi.y, lo.z),
            v3(hi.x, hi.y, lo.z),
            v3(hi.x, lo.y, lo.z),
            v3(0.0, 0.0, -1.0),
        ),
        (
            v3(hi.x, lo.y, hi.z),
            v3(hi.x, hi.y, hi.z),
            v3(lo.x, hi.y, hi.z),
            v3(lo.x, lo.y, hi.z),
            v3(0.0, 0.0, 1.0),
        ),
        (
            v3(lo.x, lo.y, hi.z),
            v3(lo.x, lo.y, lo.z),
            v3(lo.x, hi.y, lo.z),
            v3(lo.x, hi.y, hi.z),
            v3(-1.0, 0.0, 0.0),
        ),
        (
            v3(hi.x, lo.y, lo.z),
            v3(hi.x, lo.y, hi.z),
            v3(hi.x, hi.y, hi.z),
            v3(hi.x, hi.y, lo.z),
            v3(1.0, 0.0, 0.0),
        ),
    ];

    for (p0, p1, p2, p3, n) in quads {
        out.push(Tri { p: [p0, p1, p2], n: [n; 3], c });
        out.push(Tri { p: [p0, p2, p3], n: [n; 3], c });
    }
    out
}

/// 这一格的"房间"：地面 + 一块雨棚 + 一根柱子。
/// 雨棚存在的唯一理由：它能在**同一张探针图里**同时制造"遮挡"和"自身"两个问题。
pub struct Room {
    pub occl: Vec<Aabb>,
    pub tris: Vec<Tri>,
    pub albedo: Vec3,
}

pub fn room() -> Room {
    let floor = Aabb { bmin: v3(-6.0, -0.25, -6.0), bmax: v3(6.0, 0.0, 6.0) };
    let canopy = Aabb { bmin: v3(-1.6, 2.0, -1.6), bmax: v3(1.6, 2.2, 1.6) };
    let pillar = Aabb { bmin: v3(2.4, 0.0, 2.4), bmax: v3(2.8, 1.8, 2.8) };
    // 地面的暖色就是"反弹源"的颜色，当 Lit 用时会亮出来
    let albedo = v3(0.55, 0.47, 0.36);
    let mut tris = box_mesh(floor, albedo);
    tris.extend(box_mesh(canopy, v3(0.62, 0.62, 0.60)));
    tris.extend(box_mesh(pillar, v3(0.50, 0.48, 0.45)));
    Room { occl: vec![floor, canopy, pillar], tris, albedo }
}

#[derive(Clone, Copy, PartialEq)]
pub enum Variant {
    /// 捕获里不存在自身几何：不遮挡、不发光
    Hide,
    /// 只当遮挡体（黑色）：保留遮挡、不发光 —— "自身"该有的身份
    Black,
    /// 正常发光：自己照亮自己
    Lit,
}

fn blacken(tris: &[Tri]) -> Vec<Tri> {
    tris.iter()
        .map(|t| Tri { p: t.p, n: t.n, c: [v3(0.0, 0.0, 0.0); 3] })
        .collect()
}

/// 在 p 点用给定"自身几何身份"捕获一张立方图
pub fn capture_at(env: &Scene, room_tris: &[Tri], p: Vec3, res: usize, var: Variant) -> Cube {
    let tris = match var {
        Variant::Hide => Vec::new(),
        Variant::Black => blacken(room_tris),
        Variant::Lit => room_tris.to_vec(),
    };
    let scene = Scene { tris, splats: env.splats.clone(), bg: env.bg };
    ibl::capture(&scene, p, res).0
}

/// 真值：解析环境 + 局部几何遮挡（余弦加权，被挡的方向直接丢）
pub fn irradiance_occl(p: Vec3, n: Vec3, occl: &[Aabb], samples: usize, seed: u64) -> Vec3 {
    irradiance_occl_fn(p, n, occl, samples, seed, |d| ibl::env_radiance(d))
}

/// 同上，但辐亮度可插拔 —— 第 8 格要把"均匀天空"当环境（和 `gi.rs` 的 sky 同一个物理量），
/// 不能再用那条带太阳的解析环境去比。
pub fn irradiance_occl_fn<F: Fn(Vec3) -> Vec3>(
    p: Vec3,
    n: Vec3,
    occl: &[Aabb],
    samples: usize,
    seed: u64,
    rad: F,
) -> Vec3 {
    let n = n.normalize();
    let (t1, t2) = tangent_basis(n);
    let mut rng = Rng(seed);
    let o = p + n * 1e-3; // 抬离表面，免得自己挡自己
    let mut acc = v3(0.0, 0.0, 0.0);
    let mut open = 0usize;
    for _ in 0..samples {
        let u1 = rng.f();
        let u2 = rng.f();
        let r = u1.sqrt();
        let phi = 2.0 * PI * u2;
        let d = (t1 * (r * phi.cos()) + t2 * (r * phi.sin()) + n * (1.0 - u1).max(0.0).sqrt()).normalize();
        if occl.iter().any(|b| b.hits(o, d)) {
            continue;
        }
        open += 1;
        acc = acc + rad(d);
    }
    let _ = open;
    // 余弦加权：E = π·mean(L)，被挡的方向贡献 0
    acc * (PI / samples as f32)
}

/// 一个探针栅格：每个节点存 9 个系数（引擎里就是一张 3D 纹理或一组 L2 SH）
/// Möller–Trumbore（只要 t>0 的命中，用来判"这条射线有没有撞到东西"）
pub fn ray_tri(o: Vec3, d: Vec3, t: &Tri) -> Option<f32> {
    let (a, b, c) = (t.p[0], t.p[1], t.p[2]);
    let e1 = b - a;
    let e2 = c - a;
    let pv = d.cross(e2);
    let det = e1.dot(pv);
    if det.abs() < 1e-8 {
        return None;
    }
    let inv = 1.0 / det;
    let tv = o - a;
    let u = tv.dot(pv) * inv;
    if u < 0.0 || u > 1.0 {
        return None;
    }
    let qv = tv.cross(e1);
    let w = d.dot(qv) * inv;
    if w < 0.0 || u + w > 1.0 {
        return None;
    }
    let s = e2.dot(qv) * inv;
    if s > 1e-4 {
        Some(s)
    } else {
        None
    }
}

/// 6 条轴向射线全中 = 这个点被实体包住。与形状无关，任意三角网都成立。
pub fn entombed(tris: &[Tri], p: Vec3) -> bool {
    const DIRS: [[f32; 3]; 6] = [
        [1.0, 0.0, 0.0],
        [-1.0, 0.0, 0.0],
        [0.0, 1.0, 0.0],
        [0.0, -1.0, 0.0],
        [0.0, 0.0, 1.0],
        [0.0, 0.0, -1.0],
    ];
    DIRS.iter().all(|a| {
        let d = v3(a[0], a[1], a[2]);
        tris.iter().any(|t| ray_tri(p, d, t).is_some())
    })
}

/// 三角面上离 p 最近、且**朝外可站**的点，返回 (点, 插值法线, 距离)。
///
/// "最近"不够：方块坐在地面上时，方块内部节点的最近面是**埋在地板里的底面**，
/// 投影过去等于从地底看天，捕出来一片黑。所以要沿法线抬 `eps` 再判一次
/// "是否还在实体里"，被埋的面直接跳过，取下一张可站的面。
pub fn nearest_surface(tris: &[Tri], p: Vec3, eps: f32) -> Option<(Vec3, Vec3, f32)> {
    let mut best_any: Option<(Vec3, Vec3, f32)> = None;
    let mut best_live: Option<(Vec3, Vec3, f32)> = None;
    for t in tris {
        let (q, w) = closest_on_tri(p, t.p[0], t.p[1], t.p[2]);
        let d = (q - p).length();
        let mut n = t.n[0] * w[0] + t.n[1] * w[1] + t.n[2] * w[2];
        if n.length() < 1e-6 {
            n = (t.p[1] - t.p[0]).cross(t.p[2] - t.p[0]);
        }
        let n = n.normalize();
        if best_any.map_or(true, |(_, _, bd)| d < bd) {
            best_any = Some((q, n, d));
        }
        // 只有"抬出去之后不在实体里"的面才算可站
        if !entombed(tris, q + n * eps) && best_live.map_or(true, |(_, _, bd)| d < bd) {
            best_live = Some((q, n, d));
        }
    }
    best_live.or(best_any)
}

/// Ericson《Real-Time Collision Detection》5.1.3 的最近点：先按特征区域
/// （顶点/边/内部）分流，再算重心坐标。返回值是三个顶点的插值权重。
fn closest_on_tri(p: Vec3, a: Vec3, b: Vec3, c: Vec3) -> (Vec3, [f32; 3]) {
    let ab = b - a;
    let ac = c - a;
    let ap = p - a;
    let d1 = ab.dot(ap);
    let d2 = ac.dot(ap);
    if d1 <= 0.0 && d2 <= 0.0 {
        return (a, [1.0, 0.0, 0.0]);
    }
    let bp = p - b;
    let d3 = ab.dot(bp);
    let d4 = ac.dot(bp);
    if d3 >= 0.0 && d4 <= d3 {
        return (b, [0.0, 1.0, 0.0]);
    }
    let vc = d1 * d4 - d3 * d2;
    if vc <= 0.0 && d1 >= 0.0 && d3 <= 0.0 {
        let v = (d1 / (d1 - d3)).clamp(0.0, 1.0);
        return (a + ab * v, [1.0 - v, v, 0.0]);
    }
    let cp = p - c;
    let d5 = ab.dot(cp);
    let d6 = ac.dot(cp);
    if d6 >= 0.0 && d5 <= d6 {
        return (c, [0.0, 0.0, 1.0]);
    }
    let vb = d5 * d2 - d1 * d6;
    if vb <= 0.0 && d2 >= 0.0 && d6 <= 0.0 {
        let w = (d2 / (d2 - d6)).clamp(0.0, 1.0);
        return (a + ac * w, [1.0 - w, 0.0, w]);
    }
    let va = d3 * d6 - d5 * d4;
    if va <= 0.0 && (d4 - d3) >= 0.0 && (d5 - d6) >= 0.0 {
        let w = ((d4 - d3) / ((d4 - d3) + (d5 - d6))).clamp(0.0, 1.0);
        return (b + (c - b) * w, [0.0, 1.0 - w, w]);
    }
    let den = 1.0 / (va + vb + vc);
    let v = (vb * den).clamp(0.0, 1.0);
    let w = (vc * den).clamp(0.0, 1.0);
    (a + ab * v + ac * w, [1.0 - v - w, v, w])
}

#[derive(Clone)]
pub struct Grid {
    pub org: Vec3,
    pub cell: Vec3,
    pub dims: [usize; 3],
    pub sh: Vec<[Vec3; 9]>,
    pub build_ms: f64,
    /// 插值时用来判“这个节点和查询点是否在同一天空可见区”
    pub occl: Vec<Aabb>,
}

impl Grid {
    pub fn build(
        env: &Scene,
        tris: &[Tri],
        org: Vec3,
        cell: Vec3,
        dims: [usize; 3],
        res: usize,
        var: Variant,
    ) -> Grid {
        Self::build_with_occl(env, tris, org, cell, dims, res, var, &[])
    }

    pub fn build_with_occl(
        env: &Scene,
        tris: &[Tri],
        org: Vec3,
        cell: Vec3,
        dims: [usize; 3],
        res: usize,
        var: Variant,
        occl: &[Aabb],
    ) -> Grid {
        let t0 = std::time::Instant::now();
        let mut sh = Vec::with_capacity(dims[0] * dims[1] * dims[2]);
        for k in 0..dims[2] {
            for j in 0..dims[1] {
                for i in 0..dims[0] {
                    let p = org + v3(i as f32 * cell.x, j as f32 * cell.y, k as f32 * cell.z);
                    let c = capture_at(env, tris, p, res, var);
                    sh.push(ibl::sh_project(&c));
                }
            }
        }
        Grid {
            org,
            cell,
            dims,
            sh,
            build_ms: t0.elapsed().as_secs_f64() * 1000.0,
            occl: occl.to_vec(),
        }
    }

    fn idx(&self, i: usize, j: usize, k: usize) -> usize {
        (k * self.dims[1] + j) * self.dims[0] + i
    }

    /// 修"落在实体内部的节点"。
    ///
    /// 这类节点是**最脏的一种错**：它四周全黑，SH9 ≈ 0，看起来"没问题"，
    /// 一旦被三线性权重采到，表面附近的 AO 就被整块拉黑 —— 而表面恰恰是唯一
    /// 会被看见的地方。实测（第 8 格）：不进这一步，方块背光面的环境项偏低 34%。
    ///
    /// 判据必须与几何形状无关（引擎里拿到的是任意三角网，不是 AABB）：
    /// **6 条轴向射线全中 = 被包住**。修法用邻域均值（辐照度场是低频的，
    /// 一个被包住的点"应该"等于它四周那一圈的平均）。返回修了几个。
    pub fn fix_entombed(&mut self, tris: &[Tri]) -> usize {
        let n = self.dims[0] * self.dims[1] * self.dims[2];
        let mut bad = vec![false; n];
        for k in 0..self.dims[2] {
            for j in 0..self.dims[1] {
                for i in 0..self.dims[0] {
                    let p = self.org
                        + v3(i as f32 * self.cell.x, j as f32 * self.cell.y, k as f32 * self.cell.z);
                    bad[self.idx(i, j, k)] = entombed(tris, p);
                }
            }
        }
        let found = bad.iter().filter(|b| **b).count();
        let mut fixed = 0usize;
        // 邻域也可能被包住，迭代几轮把洞补满（正常情况下 1–2 轮就够）
        for _ in 0..6 {
            let mut changed = 0usize;
            for k in 0..self.dims[2] {
                for j in 0..self.dims[1] {
                    for i in 0..self.dims[0] {
                        let id = self.idx(i, j, k);
                        if !bad[id] {
                            continue;
                        }
                        let mut acc = [v3(0.0, 0.0, 0.0); 9];
                        let mut w = 0.0f32;
                        for (di, dj, dk) in [
                            (-1i32, 0i32, 0i32),
                            (1, 0, 0),
                            (0, -1, 0),
                            (0, 1, 0),
                            (0, 0, -1),
                            (0, 0, 1),
                        ] {
                            let (ii, jj, kk) = (i as i32 + di, j as i32 + dj, k as i32 + dk);
                            if ii < 0
                                || jj < 0
                                || kk < 0
                                || ii as usize >= self.dims[0]
                                || jj as usize >= self.dims[1]
                                || kk as usize >= self.dims[2]
                            {
                                continue;
                            }
                            let ni = self.idx(ii as usize, jj as usize, kk as usize);
                            if bad[ni] {
                                continue;
                            }
                            let s = self.sh[ni];
                            for t in 0..9 {
                                acc[t] = acc[t] + s[t];
                            }
                            w += 1.0;
                        }
                        if w > 0.0 {
                            for t in 0..9 {
                                self.sh[id][t] = acc[t] * (1.0 / w);
                            }
                            bad[id] = false;
                            changed += 1;
                            fixed += 1;
                        }
                    }
                }
            }
            if changed == 0 {
                break;
            }
        }
        let _ = found;
        fixed
    }

    /// 体内节点的第二种修法：**投影到最近表面，用该表面的法线重新捕获**。
    ///
    /// 邻域均值只能保证"不是一块黑"，它给的是四周节点的平均天空；但一个埋在
    /// 方块里的节点，它"应该"代表的是方块表面那一点的环境 —— 表面朝哪、开着
    /// 多少度天，只有投影知道。第 10 格实测：邻域均值把背光面 34% 收到 12%，
    /// 投影再收到个位数（数字见 README）。
    ///
    /// 代价是每个坏节点一次立方图捕获（本场景 27 个），构建期一次性的；
    /// 换来的是**近距离的 AO 不会被"体内的平均值"抬高**。
    pub fn fix_entombed_snap(
        &mut self,
        env: &Scene,
        tris: &[Tri],
        res: usize,
        var: Variant,
    ) -> usize {
        let mut fixed = 0usize;
        for k in 0..self.dims[2] {
            for j in 0..self.dims[1] {
                for i in 0..self.dims[0] {
                    let p = self.node_pos(i, j, k);
                    if !entombed(tris, p) {
                        continue;
                    }
                    if let Some((q, n, _)) = nearest_surface(tris, p, 2e-3) {
                        // 贴面 1 mm 起跳：捕获从表面外半球看出去，自身是黑遮挡体
                        let c = capture_at(env, tris, q + n * 1e-3, res, var);
                        let sh = ibl::sh_project(&c);
                        let id = self.idx(i, j, k);
                        self.sh[id] = sh;
                        fixed += 1;
                    }
                }
            }
        }
        fixed
    }

    pub fn node_pos(&self, i: usize, j: usize, k: usize) -> Vec3 {
        self.org + v3(i as f32 * self.cell.x, j as f32 * self.cell.y, k as f32 * self.cell.z)
    }

    fn sky_blocked(&self, p: Vec3) -> bool {
        self.occl.iter().any(|b| b.hits(p, v3(0.0, 1.0, 0.0)))
    }

    /// 三线性插值**系数**，再对法线做 SH 卷积（引擎里的标准做法）。
    /// 插值的是 L2 SH，不是插值辐照度 —— 后者会把方向信息插没。
    /// 雨棚把空间切成“见天/不见天”两块；跨边界插值会把阴影抹平，
    /// 所以只采与查询点同一可见区的节点（否则 2 m 网格会明显漏光）。
    pub fn at(&self, p: Vec3, n: Vec3) -> Vec3 {
        let mut c = [v3(0.0, 0.0, 0.0); 9];
        let mut wsum = 0.0f32;
        let (i0, fi) = axis_cell(self, p.x, 0);
        let (j0, fj) = axis_cell(self, p.y, 1);
        let (k0, fk) = axis_cell(self, p.z, 2);
        let blocked = self.sky_blocked(p);
        for (di, wi) in [(0usize, 1.0 - fi), (1usize, fi)] {
            for (dj, wj) in [(0usize, 1.0 - fj), (1usize, fj)] {
                for (dk, wk) in [(0usize, 1.0 - fk), (1usize, fk)] {
                    let i = (i0 + di).min(self.dims[0] - 1);
                    let j = (j0 + dj).min(self.dims[1] - 1);
                    let k = (k0 + dk).min(self.dims[2] - 1);
                    let np = self.org + v3(
                        i as f32 * self.cell.x,
                        j as f32 * self.cell.y,
                        k as f32 * self.cell.z,
                    );
                    if self.sky_blocked(np) != blocked {
                        continue;
                    }
                    let w = wi * wj * wk;
                    if w <= 0.0 {
                        continue;
                    }
                    let s = self.sh[self.idx(i, j, k)];
                    for t in 0..9 {
                        c[t] = c[t] + s[t] * w;
                    }
                    wsum += w;
                }
            }
        }
        if wsum > 1e-6 {
            for t in 0..9 {
                c[t] = c[t] * (1.0 / wsum);
            }
            return ibl::irradiance_sh(&c, n, 2);
        }
        // 极端情况：8 个角全在另一侧（查询点贴着可见区边界）。
        // 退回最近节点，绝不能让探针把这里当成"全黑"。
        let i = (i0 + if fi >= 0.5 { 1 } else { 0 }).min(self.dims[0] - 1);
        let j = (j0 + if fj >= 0.5 { 1 } else { 0 }).min(self.dims[1] - 1);
        let k = (k0 + if fk >= 0.5 { 1 } else { 0 }).min(self.dims[2] - 1);
        ibl::irradiance_sh(&self.sh[self.idx(i, j, k)], n, 2)
    }
}

fn axis_cell(g: &Grid, v: f32, axis: usize) -> (usize, f32) {
    let org = [g.org.x, g.org.y, g.org.z][axis];
    let cell = [g.cell.x, g.cell.y, g.cell.z][axis];
    let dim = g.dims[axis];
    if dim <= 1 || cell.abs() < 1e-6 {
        return (0, 0.0);
    }
    let t = ((v - org) / cell).clamp(0.0, (dim - 1) as f32);
    let i = (t.floor() as usize).min(dim - 2);
    (i, (t - i as f32).clamp(0.0, 1.0))
}
