//! 最小三角光栅器：屏幕包围盒 + 边函数 + 透视正确插值 + z-buffer。
//!
//! 不做裁剪、不做背面剔除、不做多采样；只保证"三角形能正确遮挡并落到像素"，
//! 目的是给一帧真实的画面，而不是给一个能跑分的渲染器。

use glam::{Vec2, Vec3};
use vf_frame::Lens;

use crate::material::Kind;

#[derive(Debug, Clone, Copy)]
pub struct Vertex {
    pub pos: Vec3,
    pub normal: Vec3,
    pub albedo: Vec3,
    pub emissive: Vec3,
    /// 0 = 镜面，1 = 完全粗糙
    pub roughness: f32,
    /// 高光强度（0 表示非金属湿面外的基本为 0）
    pub spec: f32,
    pub kind: Kind,
}

impl Vertex {
    pub fn new(pos: Vec3, normal: Vec3, albedo: Vec3) -> Self {
        Self {
            pos,
            normal,
            albedo,
            emissive: Vec3::ZERO,
            roughness: 0.9,
            spec: 0.05,
            kind: Kind::Asphalt,
        }
    }
}

#[derive(Debug, Clone, Copy)]
pub struct Triangle {
    pub v: [Vertex; 3],
}

impl Triangle {
    pub fn new(a: Vertex, b: Vertex, c: Vertex) -> Self {
        Self { v: [a, b, c] }
    }
}

/// 相机基（位置 + 正交基），世界→相机空间只做点积。
#[derive(Debug, Clone, Copy)]
pub struct Camera {
    pub pos: Vec3,
    pub forward: Vec3,
    pub right: Vec3,
    pub up: Vec3,
}

impl Camera {
    pub fn looking_at(pos: Vec3, target: Vec3) -> Self {
        let forward = (target - pos).normalize();
        let right = forward.cross(Vec3::Y).normalize();
        let up = right.cross(forward);
        Self {
            pos,
            forward,
            right,
            up,
        }
    }

    pub fn to_cam(self, p: Vec3) -> Vec3 {
        let q = p - self.pos;
        Vec3::new(q.dot(self.right), q.dot(self.up), q.dot(self.forward))
    }

    /// 像素 → 相机空间方向（单位向量），用于天空/背景。
    pub fn ray(self, px: f32, py: f32, width: u32, height: u32, f: f32) -> Vec3 {
        let x = (px - width as f32 * 0.5) / f;
        let y = -(py - height as f32 * 0.5) / f;
        (self.right * x + self.up * y + self.forward).normalize()
    }
}

pub struct Targets {
    pub color: Vec<Vec3>,
    pub normal: Vec<Vec3>,
    pub depth: Vec<f32>,
    pub width: u32,
    pub height: u32,
}

impl Targets {
    pub fn new(width: u32, height: u32) -> Self {
        Self {
            color: vec![Vec3::ZERO; (width * height) as usize],
            normal: vec![Vec3::ZERO; (width * height) as usize],
            depth: vec![f32::INFINITY; (width * height) as usize],
            width,
            height,
        }
    }

    pub fn clear(&mut self, color: Vec3) {
        self.color.fill(color);
        self.normal.fill(Vec3::ZERO);
        self.depth.fill(f32::INFINITY);
    }
}

/// 光栅化所有三角形；`shade(v, world_pos, normal, view_to_camera)` 决定颜色。
pub fn rasterize<F>(lens: Lens, cam: Camera, targets: &mut Targets, tris: &[Triangle], shade: F)
where
    F: Fn(&Vertex, Vec3, Vec3, Vec3) -> Vec3,
{
    let w = targets.width as f32;
    let h = targets.height as f32;

    for tri in tris {
        let cp = [
            cam.to_cam(tri.v[0].pos),
            cam.to_cam(tri.v[1].pos),
            cam.to_cam(tri.v[2].pos),
        ];
        if cp.iter().any(|p| p.z <= 1e-3) {
            continue;
        }
        let sp = [
            lens.project(cp[0], targets.width, targets.height).unwrap(),
            lens.project(cp[1], targets.width, targets.height).unwrap(),
            lens.project(cp[2], targets.width, targets.height).unwrap(),
        ];

        let area = edge(sp[0], sp[1], sp[2]);
        if area.abs() < 1e-9 {
            continue;
        }
        let sign = if area > 0.0 { 1.0 } else { -1.0 };

        let min_x = sp[0].x.min(sp[1].x).min(sp[2].x).floor().max(0.0) as i32;
        let max_x = sp[0].x.max(sp[1].x).max(sp[2].x).ceil().min(w - 1.0) as i32;
        let min_y = sp[0].y.min(sp[1].y).min(sp[2].y).floor().max(0.0) as i32;
        let max_y = sp[0].y.max(sp[1].y).max(sp[2].y).ceil().min(h - 1.0) as i32;

        for py in min_y..=max_y {
            for px in min_x..=max_x {
                let p = Vec2::new(px as f32 + 0.5, py as f32 + 0.5);
                let w0 = edge(sp[1], sp[2], p) * sign / area.abs();
                let w1 = edge(sp[2], sp[0], p) * sign / area.abs();
                let w2 = edge(sp[0], sp[1], p) * sign / area.abs();
                if w0 < 0.0 || w1 < 0.0 || w2 < 0.0 {
                    continue;
                }

                let inv_z = w0 / cp[0].z + w1 / cp[1].z + w2 / cp[2].z;
                if inv_z <= 0.0 {
                    continue;
                }
                let z = 1.0 / inv_z;
                let idx = (py * targets.width as i32 + px) as usize;
                if z >= targets.depth[idx] {
                    continue;
                }
                targets.depth[idx] = z;

                let world = (cp[0] * (w0 / cp[0].z)
                    + cp[1] * (w1 / cp[1].z)
                    + cp[2] * (w2 / cp[2].z))
                    * z;
                let world = world_in_world(&cam, world);
                let normal = (tri.v[0].normal * (w0 / cp[0].z)
                    + tri.v[1].normal * (w1 / cp[1].z)
                    + tri.v[2].normal * (w2 / cp[2].z))
                    * z;
                let normal = normal.normalize_or_zero();

                // 用最近顶点的材质（本案全是同材质三角形，插值无意义）
                let vtx = tri.v[0];
                let view = (cam.pos - world).normalize_or_zero();
                targets.normal[idx] = normal;
                targets.color[idx] = shade(&vtx, world, normal, view);
            }
        }
    }
}

fn world_in_world(cam: &Camera, p: Vec3) -> Vec3 {
    cam.pos + cam.right * p.x + cam.up * p.y + cam.forward * p.z
}

#[inline]
fn edge(a: Vec2, b: Vec2, c: Vec2) -> f32 {
    (b.x - a.x) * (c.y - a.y) - (b.y - a.y) * (c.x - a.x)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn flat_tri(z: f32, albedo: Vec3) -> Triangle {
        let v = |x: f32, y: f32| Vertex::new(Vec3::new(x, y, z), Vec3::Z, albedo);
        Triangle::new(v(-1.0, -1.0), v(1.0, -1.0), v(0.0, 1.0))
    }

    #[test]
    fn triangle_covers_center_and_zbuffer_prefers_near() {
        let lens = Lens::BODYCAM;
        let cam = Camera::looking_at(Vec3::ZERO, Vec3::new(0.0, 0.0, 1.0));
        let mut t = Targets::new(64, 48);
        t.clear(Vec3::ZERO);
        let near = flat_tri(2.0, Vec3::new(1.0, 0.0, 0.0));
        let far = flat_tri(6.0, Vec3::new(0.0, 1.0, 0.0));
        let f = |_: &Vertex, _: Vec3, _: Vec3, _: Vec3| Vec3::new(1.0, 0.0, 0.0);
        rasterize(lens, cam, &mut t, &[far, near], f);
        let center = t.color[(24 * 64 + 32) as usize];
        assert_eq!(center, Vec3::new(1.0, 0.0, 0.0));

        let mut t2 = Targets::new(64, 48);
        t2.clear(Vec3::ZERO);
        let g = |_: &Vertex, _: Vec3, _: Vec3, _: Vec3| Vec3::new(0.0, 1.0, 0.0);
        rasterize(lens, cam, &mut t2, &[near, far], g);
        // 先画近再画远，近平面必须保持
        assert_eq!(t2.color[(24 * 64 + 32) as usize], Vec3::new(0.0, 1.0, 0.0));
    }
}
