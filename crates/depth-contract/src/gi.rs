//! 反弹光：阴影再准也补不上的那一半。
//!
//! 上一格证明了"遮蔽算对了，物体还是像浮着/像贴纸"，缺口在**间接光**：
//! 背光面在只有直射的世界里是纯黑，而真实世界里它会吃到地面的反弹色。
//!
//! 这一格只回答一个问题：**一次弹射够不够，面片法够不够准。**
//!
//! 所以这里有三把尺子，量的是同一件事：
//!   `Direct`   —— 只有直射（= 上一格的现状，背光面死黑）
//!   `Rad1`     —— 一次弹射的面片法（生产候选：不需要任何实时追踪）
//!   `PT{n}`    —— 路径追踪 n 次弹射（刻度本身：n 不够时它自己就偏）
//!
//! 全部用解析求交（场景就是几个 AABB），不依赖深度缓冲也不依赖光栅，
//! 这样"间接光算得对不对"不会被上一格的几何近似污染。

use crate::math::{tangent_basis, Vec3};
use crate::scene::Camera;

const EPS: f32 = 1e-3;

/// 场景里的一块几何：轴对齐盒子 + 漫反射反照率。
#[derive(Clone, Copy)]
pub struct Prim {
    pub bmin: Vec3,
    pub bmax: Vec3,
    pub albedo: Vec3,
}

/// 面片法的最小单位。`l` 是第一次弹射后这片自己的辐亮度。
///
/// `eu`/`ev` 是**半宽向量**（把片的两条边各砍一半），`c ± eu ± ev` 就是四个角。
/// 第 12 格加它们，是为了让"一片到底覆盖了多大面积"变成可积分的量：
/// 有了 `eu/ev` 就能在片内撒子点（面积采样），也能算二阶矩（免采样的修正）。
#[derive(Clone, Copy)]
pub struct Patch {
    pub c: Vec3,
    pub n: Vec3,
    pub area: f32,
    pub eu: Vec3,
    pub ev: Vec3,
    pub albedo: Vec3,
    pub l: Vec3,
}

pub struct GiScene {
    pub prims: Vec<Prim>,
    pub patches: Vec<Patch>,
    /// 指向光源的单位向量（和 `contact::Light::sun()` 同一个方向）
    pub sun_dir: Vec3,
    pub sun_color: Vec3,
    /// 太阳张角余弦（面光源半径/距离，和 contact 那边保持同一套）
    pub sun_cos: f32,
    pub sky: Vec3,
    /// `gather` 的几何剔除门槛（cos_p·cos_q/d²）。0 = 不剔除。
    /// 它是**固定阈值**：面片变细时不变形（所以不能写 ff<const），但它会按
    /// 1/d² 砍掉掠射的远场 —— 竖直接收面最吃这一刀。
    pub gather_cull: f32,
    /// 每片采几个子点（1 = 只用中心；4/16 = 片内 n×n 均匀子采样）。见 `gather_opts`。
    pub samples_per_patch: usize,
    /// 打开二阶矩修正（免采样的偏暗修正）。见 `gather_opts`。
    pub moments: bool,
    /// **源侧**面积采样：一片的直射/环境在片内 n×n 平均（1 = 只用中心）。
    /// 这是第 12 格真正的自变量：核采样做与不做都只有 3 个点，源采样一动就是 9 个点。
    pub patch_area_samples: usize,
    /// 核侧换成**精确形状因子**（Lambert 闭式，零射线）。见 `form_factor_exact`。
    pub shape_factor: bool,
    /// 只在"最近距离 < 该倍数 × 片宽"的片上用形状因子；0 = 全部用（配合 `shape_factor`）。
    pub shape_factor_near: f32,
    /// 只在**整片落在接收面正侧**（四个角 cos_q 全 > 0）的片上用形状因子。
    /// 跨切线（接收点切平面穿过片）的片必须裁域，否则带符号的 cos_q 会把背半片**减掉**。
    pub shape_front_only: bool,
}

/// 二阶矩修正因子的夹取范围。近场（片宽 ~ 距离）时二阶展开会发散，
/// 夹住比让它爆掉诚实：越界的那部分要单独记账，不能假装它是精度。
pub const MOMENT_K_LO: f32 = 0.25;
pub const MOMENT_K_HI: f32 = 4.0;

/// 一次求交的结果
#[derive(Clone, Copy)]
pub struct Hit {
    pub t: f32,
    pub p: Vec3,
    pub n: Vec3,
    pub prim: usize,
}

/// 轴对齐盒子求交，返回 (t, 入射面法线)
pub fn hit_box(o: Vec3, d: Vec3, bmin: Vec3, bmax: Vec3) -> Option<(f32, Vec3)> {
    let mut tnear = f32::NEG_INFINITY;
    let mut tfar = f32::INFINITY;
    let mut axis = 0usize;
    let mut sign = 1.0f32;
    for i in 0..3 {
        if d[i].abs() < 1e-9 {
            if o[i] < bmin[i] || o[i] > bmax[i] {
                return None;
            }
            continue;
        }
        let t1 = (bmin[i] - o[i]) / d[i];
        let t2 = (bmax[i] - o[i]) / d[i];
        let (lo, hi) = if t1 < t2 { (t1, t2) } else { (t2, t1) };
        if lo > tnear {
            tnear = lo;
            axis = i;
            sign = if d[i] > 0.0 { -1.0 } else { 1.0 };
        }
        if hi < tfar {
            tfar = hi;
        }
        if tnear > tfar {
            return None;
        }
    }
    if tfar < 0.0 {
        return None;
    }
    let t = if tnear > 0.0 { tnear } else { 0.0 };
    let mut n = Vec3::new(0.0, 0.0, 0.0);
    n = match axis {
        0 => Vec3::new(sign, 0.0, 0.0),
        1 => Vec3::new(0.0, sign, 0.0),
        _ => Vec3::new(0.0, 0.0, sign),
    };
    Some((t, n))
}

/// 这一格（和上几格）共用的那块几何：地面 + 方块 + 背景墙。
fn corner_prims() -> Vec<Prim> {
    vec![
        // 0 地面（暖色，岩石/沙土）
        Prim {
            bmin: Vec3::new(-7.0, -0.2, -7.0),
            bmax: Vec3::new(7.0, 0.0, 7.0),
            albedo: Vec3::new(0.52, 0.44, 0.34),
        },
        // 1 车/方块（中性）
        Prim {
            bmin: Vec3::new(-1.0, 0.0, -1.0),
            bmax: Vec3::new(1.0, 2.0, 1.0),
            albedo: Vec3::new(0.62, 0.62, 0.60),
        },
        // 2 背景墙（冷色，只在 x=+4.5 一侧；背光，全靠地面反弹点亮）
        Prim {
            bmin: Vec3::new(4.4, 0.0, -7.0),
            bmax: Vec3::new(4.5, 3.2, 7.0),
            albedo: Vec3::new(0.34, 0.38, 0.46),
        },
    ]
}

/// 一块"能铺面片"的平面。均匀细分只是它的特例，自适应细分也从这张表出发。
#[derive(Clone, Copy)]
pub struct Face {
    pub org: Vec3,
    pub u: Vec3,
    pub v: Vec3,
    pub len_u: f32,
    pub len_v: f32,
    pub nu: usize,
    pub nv: usize,
    pub n: Vec3,
    pub albedo: Vec3,
    /// 0 地面 / 1 方块 / 2 墙（只为统计和选色）
    pub kind: usize,
}

/// 自适应细分的账
pub struct AdaptStats {
    pub patches: usize,
    pub by_kind: [usize; 3],
    pub depth_hist: Vec<usize>,
    pub eval_ms: f32,
    pub min_size: f32,
    pub max_size: f32,
}

/// 细分判据。第 10 格量出来的结论：**按"源不匀"切是切错地方**。
#[derive(Clone, Copy)]
pub enum SplitCrit {
    /// 源侧：这一片自己的辐照度不匀（(max−min)/mean > tol）
    Source(f32),
    /// 核侧：离"别的实体"太近 —— `dmin < reach × 格宽`。近场的片-点近似才需要细，
    /// 远处再亮也不需要（它对接收点的贡献被 1/d² 压住）。
    Near(f32),
    /// 并集：两个条件都切
    Both(f32, f32),
}

/// 点到轴对齐盒的距离（在盒内 = 0）
pub fn dist_point_box(p: Vec3, bmin: Vec3, bmax: Vec3) -> f32 {
    let mut d2 = 0.0f32;
    for i in 0..3 {
        let v = if p[i] < bmin[i] {
            bmin[i] - p[i]
        } else if p[i] > bmax[i] {
            p[i] - bmax[i]
        } else {
            0.0
        };
        d2 += v * v;
    }
    d2.sqrt()
}

/// 一格 → 要么自己成为面片，要么裂成 4 个更小的格。
#[allow(clippy::too_many_arguments)]
fn subdiv_cell(
    f: &Face,
    u0: f32,
    v0: f32,
    du: f32,
    dv: f32,
    depth: usize,
    env: &dyn Fn(Vec3, Vec3) -> Vec3,
    crit: SplitCrit,
    max_depth: usize,
    min_size: f32,
    prims: &[Prim],
    out: &mut Vec<Patch>,
    st: &mut AdaptStats,
) {
    let base = f.org + f.u * u0 + f.v * v0;
    let size = du.max(dv);
    // 源侧：5 点（中心 + 4 个四分位角）
    let mut mn = f32::INFINITY;
    let mut mx = f32::NEG_INFINITY;
    let mut sum = 0.0f32;
    for (su, sv) in [(0.5f32, 0.5f32), (0.25, 0.25), (0.75, 0.25), (0.25, 0.75), (0.75, 0.75)] {
        let p = base + f.u * (su * du) + f.v * (sv * dv);
        let l = luma(env(p, f.n));
        if l < mn {
            mn = l;
        }
        if l > mx {
            mx = l;
        }
        sum += l;
    }
    let rel = (mx - mn) / (sum / 5.0).max(0.02);
    // 核侧：到"不属于自己这块面"的实体的最短距离
    let c = base + f.u * (du * 0.5) + f.v * (dv * 0.5);
    let mut dmin = f32::INFINITY;
    for (k, q) in prims.iter().enumerate() {
        if k == f.kind {
            continue;
        }
        let d = dist_point_box(c, q.bmin, q.bmax);
        if d < dmin {
            dmin = d;
        }
    }
    let want = match crit {
        SplitCrit::Source(t) => rel > t,
        SplitCrit::Near(r) => dmin < r * size,
        SplitCrit::Both(t, r) => rel > t || dmin < r * size,
    };
    if want && depth < max_depth && size > min_size * 1.05 {
        let (hu, hv) = (du * 0.5, dv * 0.5);
        for (i, j) in [(0usize, 0usize), (1, 0), (0, 1), (1, 1)] {
            subdiv_cell(
                f,
                u0 + i as f32 * hu,
                v0 + j as f32 * hv,
                hu,
                hv,
                depth + 1,
                env,
                crit,
                max_depth,
                min_size,
                prims,
                out,
                st,
            );
        }
    } else {
        out.push(Patch { c, n: f.n, area: du * dv, eu: f.u * (du * 0.5), ev: f.v * (dv * 0.5), albedo: f.albedo, l: Vec3::new(0.0, 0.0, 0.0) });
        st.by_kind[f.kind] += 1;
        st.depth_hist[depth.min(max_depth)] += 1;
        st.min_size = st.min_size.min(du.min(dv));
        st.max_size = st.max_size.max(size);
    }
}

impl GiScene {
    /// 盒子 + 一块"背景墙" + 地面。墙在相机背后，只做反弹源。
    pub fn corner() -> Self {
        Self::corner_detail(1)
    }

    /// `detail` 只是面片细分的倍率：1 → 221 片，2 → 约 880 片。
    /// 面片粒度是这套方法唯一的精度旋钮，必须能扫。
    pub fn corner_detail(detail: usize) -> Self {
        let detail = detail.max(1);
        let prims = corner_prims();

        let patches = Self::patches_from_faces(&Self::corner_faces(&prims), detail);
        Self::shell(prims, patches)
    }

    /// 场景的公共常数（太阳、天空、剔除门槛）只写一处。
    fn shell(prims: Vec<Prim>, patches: Vec<Patch>) -> Self {
        GiScene {
            prims,
            patches,
            sun_dir: Vec3::new(-0.40, 0.85, 0.35).normalize(),
            sun_color: Vec3::new(1.0, 0.95, 0.86),
            // 和 Light::sun() 的 radius 1.1 / dist 7.0 一致 → 张角 cos≈0.9876
            sun_cos: 0.992_24,
            sky: Vec3::new(0.05, 0.06, 0.08),
            gather_cull: 0.004,
            samples_per_patch: 1,
            moments: false,
            patch_area_samples: 1,
            shape_factor: false,
            shape_factor_near: 0.0,
            shape_front_only: false,
        }
    }

    /// 场景里 7 个"能铺面片"的面：地面顶面、方块 5 面、墙的 −x 面。
    ///
    /// uniform 和 adaptive 共用这一张表 —— 这是第 10 格加的**结构约束**，因为
    /// 以前手写的方块 5 面把**对角线**当成了边（`u-o`、`v-o`），45 片全塌在
    /// 底边上（`c.y` 恒为 0），方块的 20 m² 发光面积被记成 10 m²，法线还全是 +y。
    /// 修完片数不变（221 / 884），但位置、法线、面积全变 —— 上一格的表因此重跑。
    pub fn corner_faces(prims: &[Prim]) -> Vec<Face> {
        let mut f = Vec::new();
        // 地面顶面：12×12 格、每格 1 m
        f.push(Face {
            org: Vec3::new(-6.0, 0.0, -6.0),
            u: Vec3::new(1.0, 0.0, 0.0),
            v: Vec3::new(0.0, 0.0, 1.0),
            len_u: 12.0,
            len_v: 12.0,
            nu: 12,
            nv: 12,
            n: Vec3::new(0.0, 1.0, 0.0),
            albedo: prims[0].albedo,
            kind: 0,
        });
        // 方块 5 面：2 m 见方 → 基准格 3×3（0.667 m）。
        // (org, u, v, n, len_u, len_v)；u/v 都沿真实棱边，n 指向外侧。
        let sides: [(Vec3, Vec3, Vec3, Vec3, f32, f32); 5] = [
            (Vec3::new(1.0, 0.0, -1.0), Vec3::new(0.0, 0.0, 1.0), Vec3::new(0.0, 1.0, 0.0), Vec3::new(1.0, 0.0, 0.0), 2.0, 2.0),
            (Vec3::new(-1.0, 0.0, -1.0), Vec3::new(0.0, 0.0, 1.0), Vec3::new(0.0, 1.0, 0.0), Vec3::new(-1.0, 0.0, 0.0), 2.0, 2.0),
            (Vec3::new(-1.0, 0.0, 1.0), Vec3::new(1.0, 0.0, 0.0), Vec3::new(0.0, 1.0, 0.0), Vec3::new(0.0, 0.0, 1.0), 2.0, 2.0),
            (Vec3::new(-1.0, 0.0, -1.0), Vec3::new(1.0, 0.0, 0.0), Vec3::new(0.0, 1.0, 0.0), Vec3::new(0.0, 0.0, -1.0), 2.0, 2.0),
            (Vec3::new(-1.0, 2.0, -1.0), Vec3::new(1.0, 0.0, 0.0), Vec3::new(0.0, 0.0, 1.0), Vec3::new(0.0, 1.0, 0.0), 2.0, 2.0),
        ];
        for (org, u, v, n, lu, lv) in sides {
            f.push(Face { org, u, v, len_u: lu, len_v: lv, nu: 3, nv: 3, n, albedo: prims[1].albedo, kind: 1 });
        }
        // 墙：只有朝向 −x 的那面，8×4
        f.push(Face {
            org: Vec3::new(4.4, 0.0, -6.0),
            u: Vec3::new(0.0, 0.0, 1.0),
            v: Vec3::new(0.0, 1.0, 0.0),
            len_u: 12.0,
            len_v: 3.2,
            nu: 8,
            nv: 4,
            n: Vec3::new(-1.0, 0.0, 0.0),
            albedo: prims[2].albedo,
            kind: 2,
        });
        f
    }

    pub fn patches_from_faces(faces: &[Face], detail: usize) -> Vec<Patch> {
        let mut v = Vec::new();
        for f in faces {
            let (nu, nv) = (f.nu * detail, f.nv * detail);
            let du = f.len_u / nu as f32;
            let dv = f.len_v / nv as f32;
            for j in 0..nv {
                for i in 0..nu {
                    let c = f.org + f.u * ((i as f32 + 0.5) * du) + f.v * ((j as f32 + 0.5) * dv);
                    v.push(Patch { c, n: f.n, area: du * dv, eu: f.u * (du * 0.5), ev: f.v * (dv * 0.5), albedo: f.albedo, l: Vec3::new(0.0, 0.0, 0.0) });
                }
            }
        }
        v
    }

    /// 自适应细分：从基准格出发递归四等分。判据见 [`SplitCrit`]。
    pub fn corner_adaptive(
        env: &dyn Fn(Vec3, Vec3) -> Vec3,
        crit: SplitCrit,
        max_depth: usize,
        min_size: f32,
    ) -> (Self, AdaptStats) {
        let t0 = std::time::Instant::now();
        let prims = corner_prims();
        let faces = Self::corner_faces(&prims);
        let mut patches = Vec::new();
        let mut st = AdaptStats {
            patches: 0,
            by_kind: [0; 3],
            depth_hist: vec![0; max_depth + 1],
            eval_ms: 0.0,
            min_size: f32::INFINITY,
            max_size: 0.0,
        };
        for f in &faces {
            let du = f.len_u / f.nu as f32;
            let dv = f.len_v / f.nv as f32;
            for j in 0..f.nv {
                for i in 0..f.nu {
                    subdiv_cell(
                        f,
                        i as f32 * du,
                        j as f32 * dv,
                        du,
                        dv,
                        0,
                        env,
                        crit,
                        max_depth,
                        min_size,
                        &prims,
                        &mut patches,
                        &mut st,
                    );
                }
            }
        }
        st.patches = patches.len();
        st.eval_ms = t0.elapsed().as_secs_f32() * 1e3;
        (Self::shell(prims, patches), st)
    }

    pub fn trace(&self, o: Vec3, d: Vec3) -> Option<Hit> {
        let mut best: Option<Hit> = None;
        for (i, prim) in self.prims.iter().enumerate() {
            if let Some((t, n)) = hit_box(o, d, prim.bmin, prim.bmax) {
                if best.map_or(true, |b: Hit| t < b.t) {
                    best = Some(Hit { t, p: o + d * t, n, prim: i });
                }
            }
        }
        best
    }

    /// 是否被挡住（只关心存在性）
    pub fn occluded(&self, o: Vec3, d: Vec3, tmax: f32) -> bool {
        for prim in self.prims.iter() {
            if let Some((t, _)) = hit_box(o, d, prim.bmin, prim.bmax) {
                if t > EPS && t < tmax {
                    return true;
                }
            }
        }
        false
    }

    /// 太阳在 p 点、法线 n 上的直接辐照度（面光源采样，软阴影）
    pub fn sun_irradiance(&self, p: Vec3, n: Vec3, samples: usize, rng: &mut Rng) -> Vec3 {
        let mut e = Vec3::new(0.0, 0.0, 0.0);
        let (t1, t2) = tangent_basis(self.sun_dir);
        let cos_max = self.sun_cos;
        for _ in 0..samples {
            // 在太阳张角内按余弦分布取方向（贴边更密，等价"可见比例"）
            let r = rng.next().sqrt() * (1.0 - cos_max * cos_max).sqrt().min(1.0);
            let a = rng.next() * 6.283_185;
            let d = (self.sun_dir * (1.0 - r * r).max(0.0).sqrt() + t1 * (r * a.cos()) + t2 * (r * a.sin())).normalize();
            let ndl = n.dot(d);
            if ndl <= 0.0 {
                continue;
            }
            if !self.occluded(p + n * EPS, d, 1e4) {
                e = e + self.sun_color * ndl;
            }
        }
        e * (1.0 / samples as f32)
    }

    /// 一片的（直射, 环境）辐照度。`patch_area_samples > 1` 时在片内 n×n 平均 ——
    /// 这是**源侧**面积采样，和 `gather_opts` 的**核侧**采样是两件事。
    ///
    /// 第 12 格的教训：以前整片的辐亮度只由**中心一点**决定，
    /// 于是阴影线跨过 1 m 的片时只能二选一（整片全亮或整片全黑）。
    /// 核侧怎么加采样都补不回来，因为源本身就错了。
    fn patch_first_order(
        &self,
        k: usize,
        samples: usize,
        env: &dyn Fn(Vec3, Vec3) -> Vec3,
        rng: &mut Rng,
    ) -> (Vec3, Vec3) {
        let p = self.patches[k];
        let na = self.patch_area_samples.max(1);
        let mut n = 1usize;
        while (n + 1) * (n + 1) <= na {
            n += 1;
        }
        if n == 1 {
            return (self.sun_irradiance(p.c, p.n, samples, rng), env(p.c, p.n));
        }
        let mut es = Vec3::new(0.0, 0.0, 0.0);
        let mut ee = Vec3::new(0.0, 0.0, 0.0);
        for i in 0..n {
            for j in 0..n {
                let su = 2.0 * (i as f32 + 0.5) / n as f32 - 1.0;
                let sv = 2.0 * (j as f32 + 0.5) / n as f32 - 1.0;
                let q = p.c + p.eu * su + p.ev * sv;
                es = es + self.sun_irradiance(q, p.n, samples, rng);
                ee = ee + env(q, p.n);
            }
        }
        let nn = (n * n) as f32;
        (es * (1.0 / nn), ee * (1.0 / nn))
    }

    /// 面片法第一步：每片自己的直接辐照度 → 辐亮度
    pub fn build_bounce_radiance(&mut self, samples: usize) {
        let mut rng = Rng(0x9E37_79B9);
        for k in 0..self.patches.len() {
            let (c, n, albedo) = (self.patches[k].c, self.patches[k].n, self.patches[k].albedo);
            let e = self.sun_irradiance(c, n, samples, &mut rng);
            self.patches[k].l = Vec3::new(
                albedo.x * e.x / std::f32::consts::PI,
                albedo.y * e.y / std::f32::consts::PI,
                albedo.z * e.z / std::f32::consts::PI,
            );
        }
    }

    /// 多阶弹射的"光源"：每片面片的辐亮度 = 自己接到的（直射 + 环境 + 上一阶的别的面片）
    ///
    /// 第 1 阶就必须带**环境**。第 5/8 格的面片只吃太阳，于是"天空照亮地板、
    /// 地板再把光送到背光面"这一整条通路从来没进过账 —— 而它正是背光面
    /// 那 3.1× 缺口里最粗的一段（环境项只值 0.0086，缺口 0.0266）。
    ///
    /// `orders` = 面片辐亮度的阶数：1 = 直射+环境；2 = 再加一次互相照；3 = 再加一次。
    /// 接收面那边永远只收一次 gather，阶数藏在面片自己身上。
    pub fn build_bounce_env(
        &mut self,
        samples: usize,
        orders: usize,
        env: &dyn Fn(Vec3, Vec3) -> Vec3,
    ) {
        let orders = orders.max(1);
        let mut rng = Rng(0x9E37_79B9);
        let pi = std::f32::consts::PI;
        // 第 1 阶：自己的直接光 + 自己的环境（都是**源侧**面积采样，见 `patch_first_order`）
        for k in 0..self.patches.len() {
            let (n, albedo) = (self.patches[k].n, self.patches[k].albedo);
            let (e, ee) = self.patch_first_order(k, samples, env, &mut rng);
            self.patches[k].l = Vec3::new(
                albedo.x * (e.x + ee.x) / pi,
                albedo.y * (e.y + ee.y) / pi,
                albedo.z * (e.z + ee.z) / pi,
            );
        }
        // 第 2..orders 阶：诺伊曼级数 L_k = L1 + F·L_{k-1}（**底永远是 L1，不是上一阶**）。
        // 写成 l_prev + F·l_prev 会把低阶项重复计一次（第 k 阶里出现 k-1 次一弹射）。
        let l_base: Vec<Vec3> = self.patches.iter().map(|p| p.l).collect();
        for _ in 1..orders {
            let l_prev: Vec<Vec3> = self.patches.iter().map(|p| p.l).collect();
            let g: Vec<Vec3> = (0..self.patches.len())
                .map(|k| self.gather_with(self.patches[k].c, self.patches[k].n, &l_prev))
                .collect();
            for k in 0..self.patches.len() {
                let albedo = self.patches[k].albedo;
                self.patches[k].l = l_base[k]
                    + Vec3::new(
                        albedo.x * g[k].x / pi,
                        albedo.y * g[k].y / pi,
                        albedo.z * g[k].z / pi,
                    );
            }
        }
    }

    /// 面片法第二步：在 q 点、法线 nq 上收集所有面片的辐亮度
    pub fn gather(&self, q: Vec3, nq: Vec3) -> Vec3 {
        let l: Vec<Vec3> = self.patches.iter().map(|p| p.l).collect();
        self.gather_with(q, nq, &l)
    }

    /// 同上，但辐亮度从外面给 —— 多阶弹射要在"读上一阶、写这一阶"之间来回，
    /// 不能边读边写（否则顺序会污染结果）。
    pub fn gather_with(&self, q: Vec3, nq: Vec3, l: &[Vec3]) -> Vec3 {
        self.gather_opts(q, nq, l, self.samples_per_patch, self.moments)
    }

    /// 面片法的"这一片对 q 贡献多少"有两种改法，**都不动面片本身**：
    ///
    /// * `ns > 1`：片内 n×n 均匀子采样，每个子点各算核、各打一条遮挡射线。
    ///   这是**面积采样**，代价是 ns 倍的射线 —— 它把"用中心代表一片"换成"用 ns 个点代表"。
    /// * `moments = true`：**二阶矩修正**，零额外射线。
    ///
    /// 为什么点的近似一定偏暗：核是 `cos_p·cos_q/d² = C·(nq·r)/|r|⁴`，其中
    /// `C = n_p·r/|r|` 在片内因为 `e ⊥ n_p` 只随 `1/|r|` 变。把 `e`（`⟨e⟩=0`、
    /// `⟨eeᵀ⟩=(eu euᵀ+ev evᵀ)/3`，因为均匀分布在半宽 `eu/ev` 的矩形上）展开到二阶：
    ///
    /// ```text
    /// K = 1 − 2 trM/ρ² + 12 (r·M·r)/ρ⁴ − 4 (nq·M·r)/(a ρ²)
    /// M = (eu euᵀ + ev evᵀ)/3，ρ² = |r|²，a = nq·r > 0
    /// ```
    ///
    /// 注意 `1/|r|⁴` 是凸的（Jensen），中心点的值**低于片内均值**，
    /// 所以 `K > 1` 是常态：整幅画面会因此变亮一点点，而且亮在该亮的地方。
    /// 正交轴上验算：边长 w 的方格、距离 ρ → `K = 1 − w²/(3ρ²)`，
    /// 与直接积分 `∫∫ρ²/(ρ²+x²+y²)²dxdy` 的领头项一致。
    pub fn gather_opts(&self, q: Vec3, nq: Vec3, l: &[Vec3], ns: usize, moments: bool) -> Vec3 {
        let mut e = Vec3::new(0.0, 0.0, 0.0);
        let qo = q + nq * EPS;
        // ns 必须能开方；不是完全平方就向下取最近的那个（2→1、9→9、10→9）
        let mut n = 1usize;
        while (n + 1) * (n + 1) <= ns.max(1) {
            n += 1;
        }
        for (k, patch) in self.patches.iter().enumerate() {
            // 中心几何先判一遍：剔除门槛和"背面/掠射"的判据两种模型**口径一致**，
            // 这样前后差多少完全来自"怎么代表这一片"，不掺剔除的差异。
            let v0 = patch.c - qo;
            let d2 = v0.dot(v0);
            if !(d2 > 1e-6) {
                continue;
            }
            let dist = d2.sqrt();
            let dir = v0 * (1.0 / dist);
            let cos_q = nq.dot(dir);
            if cos_q <= 0.0 {
                continue;
            }
            let cos_p = -(patch.n.dot(dir));
            if cos_p <= 0.0 {
                continue;
            }
            // 剔除判据必须是**几何量**（不含 area），否则换面片粒度时它会悄悄变形：
            // 同样一句 `ff < 0.02`，面片缩到 1/4 时等价于把距离门槛砍掉一半。
            // 这里只砍"几何上根本看不见"的（掠射 + 极远）。
            let geo = cos_p * cos_q / d2;
            if geo < self.gather_cull {
                continue;
            }
            let ff = if n == 1 {
                let kk = if moments { moment_factor(v0, nq, patch) } else { 1.0 };
                // 核侧：解析形状因子（只在近场开，或者全开）
                let sf = if self.shape_factor {
                    // 跨切线的片必须裁域才能用闭式；整片在正侧的才敢用
                    if self.shape_front_only && !patch_front_facing(q, nq, patch) {
                        0.0
                    } else {
                        let near = self.shape_factor_near;
                        if near > 0.0 {
                            let w = patch.area.sqrt();
                            if dist_point_patch(q, patch) >= near * w {
                                0.0
                            } else {
                                form_factor_exact(q, nq, patch)
                            }
                        } else {
                            form_factor_exact(q, nq, patch)
                        }
                    }
                } else {
                    0.0
                };
                if self.occluded(qo, dir, dist - EPS) {
                    continue;
                }
                if sf > 0.0 {
                    sf * kk
                } else {
                    geo * patch.area * kk
                }
            } else {
                let mut acc = 0.0f32;
                let nn = (n * n) as f32;
                for i in 0..n {
                    for j in 0..n {
                        let su = 2.0 * (i as f32 + 0.5) / n as f32 - 1.0;
                        let sv = 2.0 * (j as f32 + 0.5) / n as f32 - 1.0;
                        let p = patch.c + patch.eu * su + patch.ev * sv;
                        let v = p - qo;
                        let d2 = v.dot(v);
                        if !(d2 > 1e-6) {
                            continue;
                        }
                        let dist = d2.sqrt();
                        let dir = v * (1.0 / dist);
                        let cq = nq.dot(dir);
                        if cq <= 0.0 {
                            continue;
                        }
                        let cp = -(patch.n.dot(dir));
                        if cp <= 0.0 {
                            continue;
                        }
                        if self.occluded(qo, dir, dist - EPS) {
                            continue;
                        }
                        acc += cp * cq / d2;
                    }
                }
                acc * patch.area / nn
            };
            e = e + Vec3::new(
                l[k].x * ff,
                l[k].y * ff,
                l[k].z * ff,
            );
        }
        e
    }

    /// 诊断用：第 `idx` 片对 `q` 的二阶矩修正因子（未夹取前的值不算，这里给夹后的）。
    pub fn moment_k_at(&self, q: Vec3, nq: Vec3, idx: usize) -> f32 {
        let p = &self.patches[idx];
        moment_factor(p.c - (q + nq * EPS), nq, p)
    }
}

/// 二阶矩修正因子。推导见 [`GiScene::gather_opts`]。
fn moment_factor(r: Vec3, nq: Vec3, p: &Patch) -> f32 {    let rho2 = r.dot(r);
    let a = nq.dot(r);
    if !(rho2 > 1e-8) || a <= 1e-6 {
        return 1.0;
    }
    let reu = r.dot(p.eu);
    let rev = r.dot(p.ev);
    let neu = nq.dot(p.eu);
    let nev = nq.dot(p.ev);
    let trm = (p.eu.dot(p.eu) + p.ev.dot(p.ev)) / 3.0;
    let rmr = (reu * reu + rev * rev) / 3.0;
    let nmr = (neu * reu + nev * rev) / 3.0;
    let k = 1.0 - 2.0 * trm / rho2 + 12.0 * rmr / (rho2 * rho2) - 4.0 * nmr / (a * rho2);
    if !k.is_finite() {
        return 1.0;
    }
    k.clamp(MOMENT_K_LO, MOMENT_K_HI)
}

/// 确定性随机（xorshift32）。可复算比"随便撒点"重要。
pub struct Rng(pub u32);

impl Rng {
    pub fn next(&mut self) -> f32 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 17;
        self.0 ^= self.0 << 5;
        (self.0 >> 8) as f32 / 16_777_216.0
    }
    pub fn two(&mut self) -> (f32, f32) {
        (self.next(), self.next())
    }
}

/// 余弦半球采样
pub fn cosine_dir(n: Vec3, rng: &mut Rng) -> Vec3 {
    let (r1, r2) = rng.two();
    let phi = 6.283_185 * r1;
    let sr = r2.sqrt();
    let cz = (1.0 - r2).max(0.0).sqrt();
    let (t1, t2) = tangent_basis(n);
    (t1 * (sr * phi.cos()) + t2 * (sr * phi.sin()) + n * cz).normalize()
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum GiMode {
    /// 只有直射（现状：背光面死黑）
    Direct,
    /// 直射 + 常量环境项（相当于"挂一个恒定环境光"，现在引擎里常见的那种）
    DirectEnv,
    /// 直射 + 环境项 + 一次弹射的面片法
    Rad1,
    /// 直射 + 环境项 + 面片 k 阶（面片由 `build_bounce_env` 烘好；`k` 只是个标签，
    /// 接收面的算式和 `Rad1` 一模一样 —— 阶数藏在面片身上）
    RadN(usize),
    /// 路径追踪 k 个顶点（k=1 就是直射，k=2 才是"一次弹射"）
    Pt(usize),
}

/// 常量天空的辐照度近似：均匀穹顶 + 余弦项。
/// 竖直面拿到一半，水平面拿到全部。没有遮挡考虑（遮挡是 AO 的活）。
pub fn env_irradiance(sky: Vec3, n: Vec3) -> Vec3 {
    let k = (0.5 + 0.5 * n.y).clamp(0.0, 1.0) * std::f32::consts::PI;
    Vec3::new(sky.x * k, sky.y * k, sky.z * k)
}


pub struct GiImage {
    pub w: usize,
    pub h: usize,
    /// 线性 HDR
    pub rgb: Vec<Vec3>,
    /// 每个像素看到的是哪个 prim 的哪个朝向（用于取"背光面"区域）
    pub prim: Vec<usize>,
    pub normal: Vec<Vec3>,
    /// 主光线打到的世界坐标（第 8 格要按"离方块多远"切掩码）
    pub pos: Vec<Vec3>,
}

/// 主光线求交，返回每像素看到的东西
pub fn trace_primary(scene: &GiScene, cam: &Camera) -> GiImage {
    let (w, h) = (cam.w, cam.h);
    let (r, u, f) = cam.basis();
    let fc = cam.focal();
    let (cx, cy) = (w as f32 * 0.5, h as f32 * 0.5);
    let mut img = GiImage {
        w,
        h,
        rgb: vec![Vec3::new(0.0, 0.0, 0.0); w * h],
        prim: vec![usize::MAX; w * h],
        normal: vec![Vec3::new(0.0, 0.0, 0.0); w * h],
        pos: vec![Vec3::new(0.0, 0.0, 0.0); w * h],
    };
    for y in 0..h {
        for x in 0..w {
            let vx = (x as f32 + 0.5 - cx) / fc;
            let vy = -(y as f32 + 0.5 - cy) / fc;
            let d = (r * vx + u * vy + f).normalize();
            if let Some(hit) = scene.trace(cam.eye, d) {
                img.prim[y * w + x] = hit.prim;
                img.normal[y * w + x] = hit.n;
                img.pos[y * w + x] = hit.p;
            }
        }
    }
    img
}

/// 用给定模式算一张图（低分辨率，GI 天然低频）。
/// 环境项固定是"常量穹顶"（`env_irradiance`），这是引擎里最常见的写法。
pub fn render_gi(scene: &GiScene, cam: &Camera, mode: GiMode, samples: usize, seed: u32) -> GiImage {
    render_gi_env(scene, cam, mode, samples, seed, &|_p: Vec3, n: Vec3| env_irradiance(scene.sky, n))
}

/// 同上，但环境项可插拔：`env(p, n)` 给出 p 点、法线 n 上的**环境辐照度**。
///
/// 常量穹顶只有一个缺点，但它是致命的：**它不知道自己在哪**。墙角、檐下、车底
/// 看到的天空和空地上看到的不是同一片，常量写法一律按"空地"给。把 `probe::Grid::at`
/// 塞进来，环境项就变成"带几何可见性的天空"（AO 已经烘在里面了）。
pub fn render_gi_env(
    scene: &GiScene,
    cam: &Camera,
    mode: GiMode,
    samples: usize,
    seed: u32,
    env: &dyn Fn(Vec3, Vec3) -> Vec3,
) -> GiImage {
    let (w, h) = (cam.w, cam.h);
    let (r, u, f) = cam.basis();
    let fc = cam.focal();
    let (cx, cy) = (w as f32 * 0.5, h as f32 * 0.5);
    let mut img = GiImage {
        w,
        h,
        rgb: vec![Vec3::new(0.0, 0.0, 0.0); w * h],
        prim: vec![usize::MAX; w * h],
        normal: vec![Vec3::new(0.0, 0.0, 0.0); w * h],
        pos: vec![Vec3::new(0.0, 0.0, 0.0); w * h],
    };

    for y in 0..h {
        for x in 0..w {
            let mut acc = Vec3::new(0.0, 0.0, 0.0);
            let mut rng = Rng(seed ^ ((y * w + x) as u32).wrapping_mul(0x85EB_CA6B));
            for s in 0..samples {
                // 亚像素抖动（第 0 个样本不动，保证和 Direct 用的是同一条光线）
                let (jx, jy) = if s == 0 { (0.5, 0.5) } else { (rng.next(), rng.next()) };
                let vx = (x as f32 + jx - cx) / fc;
                let vy = -(y as f32 + jy - cy) / fc;
                let d = (r * vx + u * vy + f).normalize();

                let hit = match scene.trace(cam.eye, d) {
                    Some(h) => h,
                    None => {
                        acc = acc + scene.sky;
                        continue;
                    }
                };
                if s == 0 {
                    img.prim[y * w + x] = hit.prim;
                    img.normal[y * w + x] = hit.n;
                    img.pos[y * w + x] = hit.p;
                }
                let albedo = scene.prims[hit.prim].albedo;
                let brdf = Vec3::new(
                    albedo.x / std::f32::consts::PI,
                    albedo.y / std::f32::consts::PI,
                    albedo.z / std::f32::consts::PI,
                );

                match mode {
                    GiMode::Direct => {
                        let e = scene.sun_irradiance(hit.p, hit.n, 8, &mut rng);
                        acc = acc + Vec3::new(brdf.x * e.x, brdf.y * e.y, brdf.z * e.z);
                    }
                    GiMode::DirectEnv => {
                        let e = scene.sun_irradiance(hit.p, hit.n, 8, &mut rng);
                        let ee = env(hit.p, hit.n);
                        acc = acc
                            + Vec3::new(
                                brdf.x * (e.x + ee.x),
                                brdf.y * (e.y + ee.y),
                                brdf.z * (e.z + ee.z),
                            );
                    }
                    GiMode::Rad1 | GiMode::RadN(_) => {
                        let e = scene.sun_irradiance(hit.p, hit.n, 8, &mut rng);
                        let ee = env(hit.p, hit.n);
                        let ei = scene.gather(hit.p, hit.n);
                        acc = acc
                            + Vec3::new(
                                brdf.x * (e.x + ee.x + ei.x),
                                brdf.y * (e.y + ee.y + ei.y),
                                brdf.z * (e.z + ee.z + ei.z),
                            );
                    }
                    GiMode::Pt(bounces) => {
                        let mut thr = Vec3::new(1.0, 1.0, 1.0);
                        let mut p = hit.p;
                        let mut n = hit.n;
                        let mut prim = hit.prim;
                        for b in 0..bounces {
                            let alb = scene.prims[prim].albedo;
                            // NEE：直接光
                            let e = scene.sun_irradiance(p, n, 8, &mut rng);
                            acc = acc
                                + Vec3::new(
                                    thr.x * alb.x / std::f32::consts::PI * e.x,
                                    thr.y * alb.y / std::f32::consts::PI * e.y,
                                    thr.z * alb.z / std::f32::consts::PI * e.z,
                                );
                            if b + 1 == bounces {
                                break;
                            }
                            // 余弦采样继续：throughput *= albedo
                            thr = Vec3::new(thr.x * alb.x, thr.y * alb.y, thr.z * alb.z);
                            let nd = cosine_dir(n, &mut rng);
                            let o = p + n * EPS;
                            match scene.trace(o, nd) {
                                Some(h2) => {
                                    p = h2.p;
                                    n = h2.n;
                                    prim = h2.prim;
                                }
                                None => {
                                    acc = acc + Vec3::new(
                                        thr.x * scene.sky.x,
                                        thr.y * scene.sky.y,
                                        thr.z * scene.sky.z,
                                    );
                                    break;
                                }
                            }
                        }
                    }
                }
            }
            img.rgb[y * w + x] = acc * (1.0 / samples as f32);
        }
    }
    img
}

/// Reinhard + sRGB，只用于出图；所有变体共用，比较不受影响。
pub fn tonemap(v: Vec3, exposure: f32, out: &mut [u8], i: usize) {
    let f = |c: f32| -> u8 {
        let x = (c * exposure).max(0.0);
        let y = x / (1.0 + x);
        (y.powf(1.0 / 2.2) * 255.0).clamp(0.0, 255.0) as u8
    };
    out[i * 3] = f(v.x);
    out[i * 3 + 1] = f(v.y);
    out[i * 3 + 2] = f(v.z);
}

/// 线性亮度
pub fn luma(v: Vec3) -> f32 {
    0.2126 * v.x + 0.7152 * v.y + 0.0722 * v.z
}

// ---------------------------------------------------------------------------
// 精确形状因子（第 13 格）：矩形面片对微分接收面，Lambert 闭式解
// ---------------------------------------------------------------------------
//
// 要算的量就是 `gather` 里那一条：∫_patch cos_p·cos_q / |r|² dA（和 `geo·area` 同量纲）。
//
// 把片放到它自己的局部坐标系里（ê_u、ê_v 是片的两个单位轴，n_p 是法线），
// 令 U、V 是"从接收点 q 量起"的片内坐标，S = n_p·(q − c) > 0 是 q 到片平面的高度：
//
//   |r|² = U² + V² + S²
//   cos_p·|r| = S
//   cos_q·|r| = n_q·(p − q) = A·U + B·V − S·(n_q·n_p)，  A = n_q·ê_u，B = n_q·ê_v
//
// 所以被积函数 = S·(A·U + B·V + C)/(U² + V² + S²)²，C = −S·(n_q·n_p)。
// 三项各有**初等原函数**（对 U、V 各积一次，全是 atan）：
//   ∫∫ U/(…)² = −atan(V/√(U²+S²)) / (2√(U²+S²))
//   ∫∫ V/(…)² = −atan(U/√(V²+S²)) / (2√(V²+S²))
//   ∫∫ 1/(…)² = [ (U/√(U²+S²))·atan(V/√(U²+S²)) + (V/√(V²+S²))·atan(U/√(V²+S²)) ] / (2S²)
//
// 第三项的常数 2S² 是用 600×600 数值积分核出来的（J0_num = 0.435210 vs 0.5·bracket = 0.435210，
// 比值 3.1416 —— 经典"微分面积到矩形"公式里的 1/2π 是**除以 π 归一化过的 form factor**，
// 不是这个量，抄常数会错 2π 倍；契约 47 会在运行时把三条原函数都对一遍数值积分）。
//
// 一个片对 q 的贡献就是四个角点的**带符号求和**（矩形上的二重积分 = 原函数在角上的交替和）。

/// 一项 ∫∫ U/(U²+V²+S²)² dU dV 的原函数
#[inline]
fn q_u(u: f32, v: f32, s: f32) -> f32 {
    let su = (u * u + s * s).sqrt();
    -v.atan2(su) / (2.0 * su)
}

/// 一项 ∫∫ V/(U²+V²+S²)² dU dV 的原函数
#[inline]
fn q_v(u: f32, v: f32, s: f32) -> f32 {
    let sv = (v * v + s * s).sqrt();
    -u.atan2(sv) / (2.0 * sv)
}

/// 一项 ∫∫ 1/(U²+V²+S²)² dU dV 的原函数
#[inline]
fn q_0(u: f32, v: f32, s: f32) -> f32 {
    let su = (u * u + s * s).sqrt();
    let sv = (v * v + s * s).sqrt();
    (u / su * v.atan2(su) + v / sv * u.atan2(sv)) / (2.0 * s * s)
}

/// 精确形状因子：矩形面片 `p` 对 `q`（法线 `nq`）的 ∫ cos_p·cos_q/|r|² dA。
///
/// 和 `geo * area` 的差别只在**近场**：片宽和距离同量级时，点采样只能从一侧逼近，
/// 而它把边上的 1/d⁴ 奇性积成了一个有限的 atan 项。**零射线**，代价是每条边两次 atan。
pub fn form_factor_exact(q: Vec3, nq: Vec3, p: &Patch) -> f32 {
    let hu = p.eu.dot(p.eu).sqrt();
    let hv = p.ev.dot(p.ev).sqrt();
    if hu <= 1e-6 || hv <= 1e-6 {
        return 0.0;
    }
    let eu = p.eu * (1.0 / hu);
    let ev = p.ev * (1.0 / hv);
    let s = p.n.dot(q - p.c); // q 必须在片的正面，否则这片根本看不见 q（cos_p < 0）
    if s <= 1e-4 {
        return 0.0;
    }
    // 从 q 量起的片内坐标：片中心在 q 的局部坐标里是 (uc, vc)，片跨 ±hu / ±hv
    let uc = (p.c - q).dot(eu);
    let vc = (p.c - q).dot(ev);
    let a = nq.dot(eu);
    let b = nq.dot(ev);
    let c = -s * nq.dot(p.n);
    let (u0, u1) = (uc - hu, uc + hu);
    let (v0, v1) = (vc - hv, vc + hv);
    // 矩形上的二重积分 = 原函数四角交替求和
    let sum = |f: &dyn Fn(f32, f32) -> f32| -> f32 {
        f(u1, v1) - f(u0, v1) - f(u1, v0) + f(u0, v0)
    };
    let ju = sum(&|u, v| q_u(u, v, s));
    let jv = sum(&|u, v| q_v(u, v, s));
    let j0 = sum(&|u, v| q_0(u, v, s));
    let ff = s * (a * ju + b * jv + c * j0);
    if ff.is_finite() && ff > 0.0 {
        ff
    } else {
        0.0
    }
}

/// 接收点到矩形面片的最近距离（近场判据用）。把 q 投到片的局部坐标里 clamp 一下就行。
pub fn dist_point_patch(q: Vec3, p: &Patch) -> f32 {
    let hu = p.eu.dot(p.eu).sqrt();
    let hv = p.ev.dot(p.ev).sqrt();
    if hu <= 1e-6 || hv <= 1e-6 {
        return (q - p.c).length();
    }
    let eu = p.eu * (1.0 / hu);
    let ev = p.ev * (1.0 / hv);
    let d = q - p.c;
    let du = d.dot(eu).clamp(-hu, hu);
    let dv = d.dot(ev).clamp(-hv, hv);
    let r = p.c + eu * du + ev * dv; // 矩形上的最近点
    (q - r).length()
}
/// 整片是否落在接收面的正侧（四个角的 cos_q 全为正）。
///
/// 解析形状因子是**带符号**的 ∫ cos_p·cos_q/r²。若接收点的切平面穿过片，
/// 片里 cos_q<0 的那半部分会被**减掉**而不是剔除 —— 这是闭式唯一会骗人的地方，
/// 而且恰恰发生在近场（墙脚那圈地面片正好被墙的切平面切开）。
#[inline]
pub fn patch_front_facing(q: Vec3, nq: Vec3, p: &Patch) -> bool {
    let hu = p.eu.dot(p.eu).sqrt();
    let hv = p.ev.dot(p.ev).sqrt();
    if hu <= 1e-6 || hv <= 1e-6 {
        return false;
    }
    let eu = p.eu * (1.0 / hu);
    let ev = p.ev * (1.0 / hv);
    let s = p.n.dot(q - p.c);
    if s <= 1e-4 {
        return false;
    }
    let uc = (p.c - q).dot(eu);
    let vc = (p.c - q).dot(ev);
    let a = nq.dot(eu);
    let b = nq.dot(ev);
    let c = -s * nq.dot(p.n);
    // 双线性 → 矩形上的极值在角上
    let mut mins = f32::INFINITY;
    for &(su, sv) in &[(-1.0f32, -1.0f32), (-1.0, 1.0), (1.0, -1.0), (1.0, 1.0)] {
        let u = uc + hu * su;
        let v = vc + hv * sv;
        mins = mins.min(a * u + b * v + c);
    }
    mins > 1e-6
}