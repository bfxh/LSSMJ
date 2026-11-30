//! 场景：相机、三角网格、高斯点云、程序化生成。
//! 相机坐标约定：视空间 x 右 / y 上 / z 前（针孔投影，z 是**线性**深度）。

use crate::math::{Mat3, Vec3, sigma_from};

pub struct Camera {
    pub eye: Vec3,
    pub target: Vec3,
    pub up: Vec3,
    pub fov_y_deg: f32,
    pub near: f32,
    pub far: f32,
    pub w: usize,
    pub h: usize,
}

impl Camera {
    pub fn new(eye: Vec3, target: Vec3, fov_y_deg: f32, near: f32, far: f32, w: usize, h: usize) -> Self {
        Self { eye, target, up: Vec3::new(0.0, 1.0, 0.0), fov_y_deg, near, far, w, h }
    }

    /// (right, up, forward)
    pub fn basis(&self) -> (Vec3, Vec3, Vec3) {
        let fwd = (self.target - self.eye).normalize();
        let right = self.up.cross(fwd).normalize();
        let up = fwd.cross(right).normalize();
        (right, up, fwd)
    }

    pub fn view_matrix(&self) -> Mat3 {
        let (r, u, f) = self.basis();
        Mat3::from_rows(r, u, f)
    }

    pub fn view(&self, p: Vec3) -> Vec3 {
        let (r, u, f) = self.basis();
        let d = p - self.eye;
        Vec3::new(d.dot(r), d.dot(u), d.dot(f))
    }

    /// 焦距（像素）：f = (h/2) / tan(fov_y/2)
    pub fn focal(&self) -> f32 {
        (self.h as f32 * 0.5) / (0.5 * self.fov_y_deg.to_radians()).tan()
    }

    /// 视空间点 → (sx, sy, z)。z <= near 返回 None。
    pub fn project(&self, v: Vec3) -> Option<(f32, f32, f32)> {
        if v.z <= self.near {
            return None;
        }
        let f = self.focal();
        let cx = self.w as f32 * 0.5;
        let cy = self.h as f32 * 0.5;
        Some((cx + f * v.x / v.z, cy - f * v.y / v.z, v.z))
    }
}

#[derive(Clone, Copy)]
pub struct Tri {
    pub p: [Vec3; 3],
    pub n: [Vec3; 3],
    pub c: [Vec3; 3],
}

#[derive(Clone, Copy)]
pub struct Splat {
    pub pos: Vec3,
    pub scale: Vec3,
    pub rot: [f32; 4],
    pub opacity: f32,
    pub color: Vec3,
}

impl Splat {
    pub fn sigma_world(&self) -> Mat3 {
        sigma_from(self.scale, self.rot)
    }
}

pub struct Scene {
    pub tris: Vec<Tri>,
    pub splats: Vec<Splat>,
    pub bg: Vec3,
}

/// 确定性 PRNG（xorshift64*），保证每次跑出来的图逐位一致。
pub struct Rng(pub u64);

impl Rng {
    pub fn next_u64(&mut self) -> u64 {
        let mut x = self.0;
        x ^= x >> 12;
        x ^= x << 25;
        x ^= x >> 27;
        self.0 = x;
        x.wrapping_mul(0x2545_F491_4F6C_DD1D)
    }
    pub fn f(&mut self) -> f32 {
        (self.next_u64() >> 40) as f32 / (1u64 << 24) as f32
    }
    pub fn range(&mut self, a: f32, b: f32) -> f32 {
        a + (b - a) * self.f()
    }
}

fn quad(tris: &mut Vec<Tri>, a: Vec3, b: Vec3, c: Vec3, d: Vec3, n: Vec3, col: Vec3) {
    tris.push(Tri { p: [a, b, c], n: [n, n, n], c: [col, col, col] });
    tris.push(Tri { p: [a, c, d], n: [n, n, n], c: [col, col, col] });
}

/// 轴对齐立方体（中心 + 半边长）
fn cube(tris: &mut Vec<Tri>, center: Vec3, half: f32, col: Vec3) {
    let (x, y, z) = (center.x, center.y, center.z);
    let h = half;
    quad(
        tris,
        Vec3::new(x - h, y - h, z + h),
        Vec3::new(x + h, y - h, z + h),
        Vec3::new(x + h, y + h, z + h),
        Vec3::new(x - h, y + h, z + h),
        Vec3::new(0.0, 0.0, 1.0),
        col,
    );
    quad(
        tris,
        Vec3::new(x + h, y - h, z - h),
        Vec3::new(x - h, y - h, z - h),
        Vec3::new(x - h, y + h, z - h),
        Vec3::new(x + h, y + h, z - h),
        Vec3::new(0.0, 0.0, -1.0),
        col,
    );
    quad(
        tris,
        Vec3::new(x + h, y - h, z + h),
        Vec3::new(x + h, y - h, z - h),
        Vec3::new(x + h, y + h, z - h),
        Vec3::new(x + h, y + h, z + h),
        Vec3::new(1.0, 0.0, 0.0),
        col,
    );
    quad(
        tris,
        Vec3::new(x - h, y - h, z - h),
        Vec3::new(x - h, y - h, z + h),
        Vec3::new(x - h, y + h, z + h),
        Vec3::new(x - h, y + h, z - h),
        Vec3::new(-1.0, 0.0, 0.0),
        col,
    );
    quad(
        tris,
        Vec3::new(x - h, y + h, z + h),
        Vec3::new(x + h, y + h, z + h),
        Vec3::new(x + h, y + h, z - h),
        Vec3::new(x - h, y + h, z - h),
        Vec3::new(0.0, 1.0, 0.0),
        col,
    );
    quad(
        tris,
        Vec3::new(x - h, y - h, z - h),
        Vec3::new(x + h, y - h, z - h),
        Vec3::new(x + h, y - h, z + h),
        Vec3::new(x - h, y - h, z + h),
        Vec3::new(0.0, -1.0, 0.0),
        col,
    );
}

/// 标准验证场景：网格化地面 + 立方体 + 环形背景墙（高斯）+ 骑在两个可见面上的高斯簇。
///
/// 骑脸簇是这次的主角：它们的椭球体横跨立方体的可见面，中心在面外侧几厘米。
/// 任何"用中心深度当整颗深度"的写法都会在这批高斯上露出破绽。
pub fn testbed_scene() -> Scene {
    let mut tris = Vec::new();
    let mut splats = Vec::new();
    let mut rng = Rng(0x1234_5678_9ABC_DEF1);

    // 地面：40×40，切成 20×20 格（避免整块四边形横跨相机近平面被整片剔除）
    let n = 20usize;
    let size = 40.0f32;
    let cell = size / n as f32;
    for i in 0..n {
        for j in 0..n {
            let x0 = -size * 0.5 + i as f32 * cell;
            let z0 = -size * 0.5 + j as f32 * cell;
            let x1 = x0 + cell;
            let z1 = z0 + cell;
            let tint = if (i + j) % 2 == 0 { 0.235 } else { 0.205 };
            let col = Vec3::new(tint, tint * 0.97, tint * 0.92);
            quad(
                &mut tris,
                Vec3::new(x0, 0.0, z1),
                Vec3::new(x1, 0.0, z1),
                Vec3::new(x1, 0.0, z0),
                Vec3::new(x0, 0.0, z0),
                Vec3::new(0.0, 1.0, 0.0),
                col,
            );
        }
    }

    // 立方体：2 m，坐在地面上（y 0..2）
    cube(&mut tris, Vec3::new(0.0, 1.0, 0.0), 1.0, Vec3::new(0.62, 0.62, 0.60));

    // 环形背景墙：绕原点一圈，半径 8.5..11，y 0.3..7.2。
    // 相机在半径 6.5 处，所以这些高斯永远在立方体后面，不会挡在相机与物体之间。
    for _ in 0..2600usize {
        let th = rng.range(0.0, 6.283_185);
        let r = rng.range(8.5, 11.0);
        let y = rng.range(0.3, 7.2);
        let s = rng.range(0.12, 0.30);
        let t = (y / 7.2).clamp(0.0, 1.0);
        let tide = 0.10 * (th * 3.0).sin();
        let color = Vec3::new(
            0.34 + 0.22 * t + tide,
            0.28 + 0.18 * t,
            0.20 + 0.55 * t,
        );
        splats.push(Splat {
            pos: Vec3::new(r * th.cos(), y, r * th.sin()),
            scale: Vec3::new(s, s * 1.2, s * 0.9),
            rot: quat_from_euler(rng.range(-0.3, 0.3), rng.range(0.0, 6.283), rng.range(-0.3, 0.3)),
            opacity: rng.range(0.55, 0.95),
            color,
        });
    }

    // 骑脸簇：沿立方体四条竖棱分布，每颗都横跨"物体轮廓"这个深度断层。
    // 稀疏摆是有意的——每颗的"切一半 / 整颗贴上去 / 渐隐"都要能单独看出来。
    for edge in 0..4 {
        for k in 0..9usize {
            let y = 0.18 + k as f32 * 0.22;
            let jit = rng.range(-0.045, 0.045);
            let pos = match edge {
                0 => Vec3::new(1.0 + jit, y, 1.0 - jit),
                1 => Vec3::new(-1.0 + jit, y, 1.0 + jit),
                2 => Vec3::new(1.0 - jit, y, -1.0 + jit),
                _ => Vec3::new(-1.0 - jit, y, -1.0 - jit),
            };
            let s = rng.range(0.22, 0.34);
            splats.push(Splat {
                pos,
                scale: Vec3::new(s, s, s),
                rot: quat_from_euler(rng.range(-0.5, 0.5), rng.range(0.0, 6.283), rng.range(-0.5, 0.5)),
                opacity: rng.range(0.45, 0.75),
                // 品红：骑脸簇要跟场景其它部分一眼分开
                color: Vec3::new(0.92, 0.10, 0.55),
            });
        }
    }

    Scene {
        tris,
        splats,
        bg: Vec3::new(0.045, 0.055, 0.075),
    }
}

/// 遮挡压力场景（人造）：**相机 ↔ 实体 ↔ 一万四千颗高斯**。
///
/// 这是游戏里最常见的一种构图：角色/掩体在前，体积背景在后。
/// 99% 的高斯整颗都在实体后面 —— 早期剔除该在这里吃掉绝大部分工作量。
/// 只留四角一小批骑棱簇，专门喂给"需要逐像素 CDF"的那条分支。
pub fn occluder_scene() -> Scene {
    let mut tris = Vec::new();
    let mut splats = Vec::new();
    let mut rng = Rng(0x0FED_CBA9_8765_4321);

    // 地面 40×40，粗网格（这里不关心地形细节）
    let n = 8usize;
    let size = 40.0f32;
    let cell = size / n as f32;
    for i in 0..n {
        for j in 0..n {
            let x0 = -size * 0.5 + i as f32 * cell;
            let z0 = -size * 0.5 + j as f32 * cell;
            let x1 = x0 + cell;
            let z1 = z0 + cell;
            let tint = if (i + j) % 2 == 0 { 0.22 } else { 0.18 };
            quad(
                &mut tris,
                Vec3::new(x0, 0.0, z1),
                Vec3::new(x1, 0.0, z1),
                Vec3::new(x1, 0.0, z0),
                Vec3::new(x0, 0.0, z0),
                Vec3::new(0.0, 1.0, 0.0),
                Vec3::new(tint, tint * 0.96, tint * 0.9),
            );
        }
    }

    // 遮挡体：4 m 立方，挡在相机与高斯之间
    cube(&mut tris, Vec3::new(0.0, 2.0, -5.0), 2.0, Vec3::new(0.55, 0.55, 0.58));

    // 背后的高斯墙（14k）：z -11..-8，覆盖整个视野
    for _ in 0..14000usize {
        let x = rng.range(-7.0, 7.0);
        let y = rng.range(-1.0, 7.0);
        let z = rng.range(-11.0, -8.0);
        let s = rng.range(0.10, 0.26);
        let t = ((y + 1.0) / 8.0).clamp(0.0, 1.0);
        splats.push(Splat {
            pos: Vec3::new(x, y, z),
            scale: Vec3::new(s, s * 1.1, s * 0.9),
            rot: quat_from_euler(rng.range(-0.3, 0.3), rng.range(0.0, 6.283), rng.range(-0.3, 0.3)),
            opacity: rng.range(0.5, 0.9),
            color: Vec3::new(0.18 + 0.34 * t, 0.22 + 0.30 * t, 0.46 + 0.30 * t),
        });
    }

    // 骑棱簇：喂"逐像素 CDF"分支，同时保证边界不是干净的切口
    for edge in 0..4 {
        for k in 0..10usize {
            let y = 0.25 + k as f32 * 0.38;
            let jit = rng.range(-0.05, 0.05);
            let pos = match edge {
                0 => Vec3::new(2.0 + jit, y, -3.0 - jit),
                1 => Vec3::new(-2.0 + jit, y, -3.0 + jit),
                2 => Vec3::new(2.0 - jit, y, -7.0 + jit),
                _ => Vec3::new(-2.0 - jit, y, -7.0 - jit),
            };
            let s = rng.range(0.24, 0.36);
            splats.push(Splat {
                pos,
                scale: Vec3::new(s, s, s),
                rot: quat_from_euler(rng.range(-0.5, 0.5), rng.range(0.0, 6.283), rng.range(-0.5, 0.5)),
                opacity: rng.range(0.45, 0.75),
                color: Vec3::new(0.92, 0.10, 0.55),
            });
        }
    }

    Scene {
        tris,
        splats,
        bg: Vec3::new(0.03, 0.035, 0.05),
    }
}

/// 压力场景的机位：正对遮挡体，四周留出高斯可见的边。
pub fn occluder_camera(w: usize, h: usize) -> Camera {
    Camera::new(
        Vec3::new(0.0, 2.0, 3.0),
        Vec3::new(0.0, 2.0, -5.0),
        50.0,
        0.05,
        200.0,
        w,
        h,
    )
}

fn quat_from_euler(yaw: f32, pitch: f32, roll: f32) -> [f32; 4] {
    let (cy, sy) = ((yaw * 0.5).cos(), (yaw * 0.5).sin());
    let (cp, sp) = ((pitch * 0.5).cos(), (pitch * 0.5).sin());
    let (cr, sr) = ((roll * 0.5).cos(), (roll * 0.5).sin());
    [
        cr * cp * cy + sr * sp * sy,
        sr * cp * cy - cr * sp * sy,
        cr * sp * cy + sr * cp * sy,
        cr * cp * sy - sr * sp * cy,
    ]
}

/// 环绕机位
pub fn orbit_camera(angle_deg: f32, w: usize, h: usize) -> Camera {
    let a = angle_deg.to_radians();
    let r = 6.5;
    Camera::new(
        Vec3::new(r * a.sin(), 2.3, r * a.cos()),
        Vec3::new(0.0, 1.0, 0.0),
        50.0,
        0.05,
        200.0,
        w,
        h,
    )
}

/// 贴脸机位：对准立方体的近左竖棱 (-1, 1, +1)，用来放大看"高斯压在实体表面"的边界。
pub fn edge_camera(angle_deg: f32, w: usize, h: usize) -> Camera {
    let a = angle_deg.to_radians();
    let target = Vec3::new(-1.0, 1.0, 1.0);
    let r = 2.6;
    Camera::new(
        Vec3::new(target.x + r * a.sin(), 1.85, target.z + r * a.cos()),
        target,
        32.0,
        0.05,
        200.0,
        w,
        h,
    )
}

/// 接地机位：低角度看立方体的底面与地面交界，阴影朝 +x/−z 铺开。
pub fn base_camera(w: usize, h: usize) -> Camera {
    Camera::new(
        Vec3::new(2.85, 0.92, 2.95),
        Vec3::new(0.10, 0.52, -0.55),
        44.0,
        0.05,
        200.0,
        w,
        h,
    )
}
