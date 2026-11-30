//! 接触感：物体"站没站住"是可量的。
//!
//! 先把结构说清楚：3DGS 的光是烘死的，**不能重新打光**。
//! 所以遮蔽只能在**合成之后**乘上去 —— 用深度缓冲算一个 visibility，
//! 再把整帧乘暗。这也意味着：**没有深度的像素拿不到任何遮蔽**。
//! splat 层要么补一张自己的深度（本仓 `Render::splat_depth`），要么永远"浮着"。
//!
//! 本模块提供三样东西，用来回答"暗得对不对"：
//!   `ground_truth` —— 解析真值：面光源圆盘上撒点，逐个判与遮挡盒的相交（无近似）
//!   `ss_contact`   —— 屏幕空间接触阴影：沿光源方向在深度缓冲上步进
//!   `ssao`         —— 半球采样 AO：只看邻域深度褶皱，不看光源方向
//!
//! 三者共用同一张线性视空间深度，所以差异全部来自算法本身。

use crate::math::{ray_hits_box, tangent_basis, Vec3};
use crate::scene::Camera;

#[derive(Clone, Copy, Debug)]
pub struct Light {
    /// 指向光源的单位向量（世界空间）
    pub dir: Vec3,
    /// 面光源半径（米）。半径越大，半影越宽 —— 这是"软硬"的唯一物理来源
    pub radius: f32,
    /// 光源到场景的代表距离（米）
    pub dist: f32,
}

impl Light {
    /// 与 `render.rs` 里 `lit_color` 用的是同一个方向，保证明暗和阴影不打架
    pub fn sun() -> Self {
        Light {
            dir: Vec3::new(-0.40, 0.85, 0.35).normalize(),
            radius: 1.10,
            dist: 7.0,
        }
    }

    /// 面光源圆盘上的第 i 个采样方向（以接收点为原点，圆盘垂直于 `dir`）
    pub fn sample_dir(&self, i: usize, n: usize) -> Vec3 {
        let a = (i as f32 + 0.5) * 2.399_963_2; // 黄金角，避免同心环
        let r = (((i as f32 + 0.5) / n as f32).sqrt()) * self.radius;
        let (t1, t2) = tangent_basis(self.dir);
        (self.dir * self.dist + t1 * (r * a.cos()) + t2 * (r * a.sin())).normalize()
    }

    pub fn view_dir(&self, cam: &Camera) -> Vec3 {
        let zero = cam.view(cam.eye);
        (cam.view(cam.eye + self.dir) - zero).normalize()
    }
}

/// 视空间点 → 世界空间点
pub fn world_pos(cam: &Camera, x: usize, y: usize, z: f32) -> Vec3 {
    let (r, u, f) = cam.basis();
    let fc = cam.focal();
    let cx = cam.w as f32 * 0.5;
    let cy = cam.h as f32 * 0.5;
    let vx = (x as f32 + 0.5 - cx) / fc;
    let vy = -(y as f32 + 0.5 - cy) / fc;
    cam.eye + r * (vx * z) + u * (vy * z) + f * z
}

/// 解析真值：面光源圆盘上 N 个采样点，逐个判是否被盒子挡住。
///
/// 这不是"另一种近似"，这是这道题的答案本身（直接光的可见比例）。
pub fn gt_visibility(p: Vec3, light: &Light, bmin: Vec3, bmax: Vec3, samples: usize) -> f32 {
    let mut seen = 0.0f32;
    for i in 0..samples {
        let d = light.sample_dir(i, samples);
        if !ray_hits_box(p, d, bmin, bmax, 1e-3, light.dist * 1.5) {
            seen += 1.0;
        }
    }
    seen / samples as f32
}

/// 整张图的解析真值。`depth` 是线性视空间深度；无表面处记 1.0（不受遮蔽）。
pub fn ground_truth(
    depth: &[f32],
    cam: &Camera,
    light: &Light,
    bmin: Vec3,
    bmax: Vec3,
    samples: usize,
) -> Vec<f32> {
    let (w, h) = (cam.w, cam.h);
    let mut out = vec![1.0f32; w * h];
    for y in 0..h {
        for x in 0..w {
            let z = depth[y * w + x];
            if !z.is_finite() {
                continue;
            }
            out[y * w + x] = gt_visibility(world_pos(cam, x, y, z), light, bmin, bmax, samples);
        }
    }
    out
}

/// 从深度缓冲估出朝向相机的法线（视空间里 `n.z < 0`）。
/// 屏幕空间遮蔽类算法都靠它做偏移，否则掠射面上会自遮挡。
pub fn normal_at(depth: &[f32], cam: &Camera, x: usize, y: usize) -> Option<Vec3> {
    let (w, h) = (cam.w, cam.h);
    if x == 0 || y == 0 || x + 1 >= w || y + 1 >= h {
        return None;
    }
    let i = y * w + x;
    let z = depth[i];
    if !z.is_finite() {
        return None;
    }
    let zl = depth[i - 1];
    let zr = depth[i + 1];
    let zu = depth[i - w];
    let zd = depth[i + w];
    if !zl.is_finite() || !zr.is_finite() || !zu.is_finite() || !zd.is_finite() {
        return None;
    }
    let fc = cam.focal();
    let (cx, cy) = (w as f32 * 0.5, h as f32 * 0.5);
    let px = |x: usize, y: usize, z: f32| {
        Vec3::new(
            (x as f32 + 0.5 - cx) / fc * z,
            -(y as f32 + 0.5 - cy) / fc * z,
            z,
        )
    };
    let dx = px(x + 1, y, zr) - px(x - 1, y, zl);
    let dy = px(x, y + 1, zd) - px(x, y - 1, zu);
    let len = dx.cross(dy).length();
    if !(len > 1e-9) {
        return None;
    }
    let mut n = dx.cross(dy).normalize();
    if n.z > 0.0 {
        n = n * -1.0;
    }
    Some(n)
}

/// 屏幕空间接触阴影：从接收点沿光源方向在深度缓冲上步进，撞到更近的面就算被挡。
///
/// `max_dist` 是"接触"的范围：只做近场，远处交给贴图/预计算。
/// `min_gap` / `max_gap` 是**厚度带**，这个参数是这类算法的成败关键：
///   如果只判"前面有东西"（`zd < q.z`），那么远处的背景会因为「物体挡在相机
///   和它之间」被判成被遮挡 —— 屏幕上糊出一片假阴影。
///   物理上正确的说法是：遮挡物必须**贴着**这根射线，gap 落在 [min_gap, max_gap] 内。
pub fn ss_contact(
    depth: &[f32],
    cam: &Camera,
    light: &Light,
    max_dist: f32,
    steps: usize,
    min_gap: f32,
    max_gap: f32,
) -> Vec<f32> {
    let (w, h) = (cam.w, cam.h);
    let fc = cam.focal();
    let (cx, cy) = (w as f32 * 0.5, h as f32 * 0.5);
    let lv = light.view_dir(cam);
    let mut out = vec![1.0f32; w * h];

    for y in 0..h {
        for x in 0..w {
            let z = depth[y * w + x];
            if !z.is_finite() {
                continue;
            }
            let vx = (x as f32 + 0.5 - cx) / fc;
            let vy = -(y as f32 + 0.5 - cy) / fc;
            let mut p = Vec3::new(vx * z, vy * z, z);
            // 法线偏移：把一个像素的世界尺度当作偏置，避免掠射面自己遮自己
            if let Some(n) = normal_at(depth, cam, x, y) {
                let px_world = z / fc * 2.0;
                p = p + n * px_world.max(0.01);
            }

            let mut occ = 0.0f32;
            for s in 1..=steps {
                // 指数步长：近处密、远处疏
                let t = max_dist * (s as f32 / steps as f32).powi(2);
                let q = p + lv * t;
                if q.z <= cam.near {
                    break;
                }
                let sx = cx + fc * q.x / q.z;
                let sy = cy - fc * q.y / q.z;
                let ix = sx.floor() as i32;
                let iy = sy.floor() as i32;
                if ix < 0 || iy < 0 || ix >= w as i32 || iy >= h as i32 {
                    break;
                }
                let zd = depth[iy as usize * w + ix as usize];
                if !zd.is_finite() {
                    continue;
                }
                let gap = q.z - zd;
                if gap > min_gap && gap < max_gap {
                    // 末端软衰减：只在最后 15% 淡出。
                    // 注意不能全程按 t 衰减 —— 那样会把接触带本身（t≈0.2–0.4 m）
                    // 一起调淡，0–0.25 m 的接地暗带就不成立了。
                    let start = 0.85 * max_dist;
                    let span = (max_dist - start).max(1e-6);
                    let fade = 1.0 - ((t - start) / span).clamp(0.0, 1.0);
                    occ = occ.max(fade);
                    if occ >= 0.999 {
                        break;
                    }
                }
            }
            out[y * w + x] = 1.0 - occ;
        }
    }
    out
}

/// 半球采样 AO：不从光源出发，只看邻域里有没有"更近的面"。
///
/// 法线由深度的中心差分估出来（不需要 G-buffer 也能跑）。
pub fn ssao(depth: &[f32], cam: &Camera, radius: f32, samples: usize) -> Vec<f32> {
    let (w, h) = (cam.w, cam.h);
    let fc = cam.focal();
    let (cx, cy) = (w as f32 * 0.5, h as f32 * 0.5);
    let mut out = vec![1.0f32; w * h];
    let px = |x: usize, y: usize, z: f32| {
        let vx = (x as f32 + 0.5 - cx) / fc;
        let vy = -(y as f32 + 0.5 - cy) / fc;
        Vec3::new(vx * z, vy * z, z)
    };

    for y in 1..h.saturating_sub(1) {
        for x in 1..w.saturating_sub(1) {
            let i = y * w + x;
            let z = depth[i];
            if !z.is_finite() {
                continue;
            }
            let p = px(x, y, z);
            // 法线：深度中心差分（左右、上下两条切向）
            let zl = depth[i - 1];
            let zr = depth[i + 1];
            let zu = depth[i - w];
            let zd = depth[i + w];
            if !zl.is_finite() || !zr.is_finite() || !zu.is_finite() || !zd.is_finite() {
                continue;
            }
            let dx = px(x + 1, y, zr) - px(x - 1, y, zl);
            let dy = px(x, y + 1, zd) - px(x, y - 1, zu);
            let mut n = dx.cross(dy).normalize();
            if n.z > 0.0 {
                n = n * -1.0; // 朝向相机（视空间里 -z 才对着镜头）
            }
            let (t1, t2) = tangent_basis(n);

            let mut occ = 0.0f32;
            for s in 0..samples {
                let a = (s as f32 + 0.5) * 2.399_963_2;
                let rr = (((s as f32 + 0.5) / samples as f32).sqrt()) * radius;
                let q = p + n * (rr * 0.35) + t1 * (rr * a.cos()) + t2 * (rr * a.sin());
                if q.z <= cam.near {
                    continue;
                }
                let sx = cx + fc * q.x / q.z;
                let sy = cy - fc * q.y / q.z;
                let ix = sx.floor() as i32;
                let iy = sy.floor() as i32;
                if ix < 1 || iy < 1 || ix >= w as i32 - 1 || iy >= h as i32 - 1 {
                    continue;
                }
                let zn = depth[iy as usize * w + ix as usize];
                if !zn.is_finite() {
                    continue; // 背景：不知道多近，不能算遮蔽
                }
                // 采样点落在几何后面 → 被挡住
                if zn + 0.01 < q.z {
                    let wgt = 1.0 - (rr / radius).min(1.0);
                    occ += wgt;
                }
            }
            out[i] = 1.0 - (occ / samples as f32).min(1.0);
        }
    }
    out
}

/// 可分离模糊（3 趟盒式近似高斯）。屏幕空间的遮蔽天然噪，必须柔化再比较。
pub fn blur(mask: &[f32], w: usize, h: usize, r: usize) -> Vec<f32> {
    if r == 0 {
        return mask.to_vec();
    }
    let mut a = mask.to_vec();
    let mut b = vec![0.0f32; w * h];
    for _ in 0..2 {
        for y in 0..h {
            for x in 0..w {
                let mut s = 0.0;
                let mut c = 0.0;
                for k in -(r as i32)..=(r as i32) {
                    let xx = x as i32 + k;
                    if xx < 0 || xx >= w as i32 {
                        continue;
                    }
                    s += a[y * w + xx as usize];
                    c += 1.0;
                }
                b[y * w + x] = s / c;
            }
        }
        for x in 0..w {
            for y in 0..h {
                let mut s = 0.0;
                let mut c = 0.0;
                for k in -(r as i32)..=(r as i32) {
                    let yy = y as i32 + k;
                    if yy < 0 || yy >= h as i32 {
                        continue;
                    }
                    s += b[yy as usize * w + x];
                    c += 1.0;
                }
                a[y * w + x] = s / c;
            }
        }
    }
    a
}

/// 把 visibility 乘到画面上：`k = 1 - strength * (1 - vis)`。
pub fn shade(rgb: &mut [u8], vis: &[f32], strength: f32) {
    for i in 0..vis.len() {
        let k = 1.0 - strength * (1.0 - vis[i]);
        for c in 0..3 {
            rgb[i * 3 + c] = (rgb[i * 3 + c] as f32 * k).clamp(0.0, 255.0) as u8;
        }
    }
}

/// 误差统计（只在"接收面"上算：floor 或 splat）。
pub struct ShadowErr {
    pub mae: f64,
    /// 真值说被遮蔽（<0.5），方案说亮（>0.7）—— 该暗没暗，就是"浮"
    pub missed: f64,
    /// 方案说被遮蔽，真值说亮 —— 脏
    pub false_shadow: f64,
    pub n: usize,
}

pub fn compare(est: &[f32], gt: &[f32], mask: &[bool]) -> ShadowErr {
    let mut mae = 0.0f64;
    let mut missed = 0usize;
    let mut false_sh = 0usize;
    let mut n = 0usize;
    for i in 0..est.len() {
        if !mask[i] {
            continue;
        }
        n += 1;
        mae += (est[i] - gt[i]).abs() as f64;
        if gt[i] < 0.5 && est[i] > 0.7 {
            missed += 1;
        }
        if est[i] < 0.5 && gt[i] > 0.7 {
            false_sh += 1;
        }
    }
    ShadowErr {
        mae: mae / n.max(1) as f64,
        missed: missed as f64 / n.max(1) as f64,
        false_shadow: false_sh as f64 / n.max(1) as f64,
        n,
    }
}
