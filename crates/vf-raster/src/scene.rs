//! 夜雨街头：几何 + 光照 + 雾。只够撑起一张能看的图，不追求物理准确。

use glam::Vec3;

use crate::material::{self, Kind};
use crate::raster::{Camera, Triangle, Vertex};

pub struct PointLight {
    pub pos: Vec3,
    pub color: Vec3, // 已含强度
}

#[derive(Debug, Clone, Copy)]
pub struct Occluder {
    pub center: Vec3,
    pub half: Vec3,
}

impl Occluder {
    fn contains(&self, p: Vec3) -> bool {
        (p - self.center).abs().cmple(self.half + Vec3::splat(0.02)).all()
    }

    /// 线段 p→q 是否穿过盒子（slab 法，t ∈ (eps, 1-eps)）。
    fn hit_segment(&self, p: Vec3, q: Vec3) -> bool {
        let d = q - p;
        let mut tmin = 0.001f32;
        let mut tmax = 0.999f32;
        for axis in 0..3 {
            let o = p[axis] - self.center[axis];
            let dd = d[axis];
            if dd.abs() < 1e-9 {
                if o.abs() > self.half[axis] {
                    return false;
                }
                continue;
            }
            let mut t1 = (-self.half[axis] - o) / dd;
            let mut t2 = (self.half[axis] - o) / dd;
            if t1 > t2 {
                std::mem::swap(&mut t1, &mut t2);
            }
            tmin = tmin.max(t1);
            tmax = tmax.min(t2);
            if tmin > tmax {
                return false;
            }
        }
        true
    }
}

pub struct Scene {
    pub tris: Vec<Triangle>,
    pub occluders: Vec<Occluder>,
    pub lights: Vec<PointLight>,
    pub ambient: Vec3,
    pub fog_color: Vec3,
    pub fog_density: f32,
    pub camera: Camera,
}

/// 夜街调试场景的**单位桥**：这套场景的灯是按"灯头 95"写的，不是 20000 cd，
/// 辐亮度不按 cd/m² 记账。物理曝光公式和它之间需要一个换算系数。
///
/// 标定方式：冻结 2026-12-03 的成片亮度（旧 `Develop::default` 的 exposure = 2.6，
/// ISO800），令 `2^-11.6/1.2 × 8 × gain = 2.6`，得 1210.63。
///
/// **它不是曝光旋钮**：改它等于改场景单位。等场景按 cd/m² 重写后，这个常数必须
/// 回到 1；`exposure_comes_from_the_plan` 那条测试会抓住"是否把它当第二个曝光源"。
pub const NIGHT_STREET_GAIN: f32 = 1210.63;

fn mat(kind: Kind, pos: Vec3, normal: Vec3, albedo: Vec3, roughness: f32, spec: f32) -> Vertex {
    let mut v = Vertex::new(pos, normal, albedo);
    v.roughness = roughness;
    v.spec = spec;
    v.kind = kind;
    v
}

fn quad(out: &mut Vec<Triangle>, a: Vec3, b: Vec3, c: Vec3, d: Vec3, n: Vec3, m: Vertex) {
    let m = Vertex { normal: n, ..m };
    let mk = |p: Vec3| Vertex { pos: p, ..m };
    out.push(Triangle::new(mk(a), mk(b), mk(c)));
    out.push(Triangle::new(mk(a), mk(c), mk(d)));
}

fn add_box(out: &mut Vec<Triangle>, occs: &mut Vec<Occluder>, center: Vec3, half: Vec3, m: Vertex) {
    occs.push(Occluder { center, half });
    let (c, h) = (center, half);
    let p = |x: f32, y: f32, z: f32| c + Vec3::new(x * h.x, y * h.y, z * h.z);
    // -Z / +Z
    quad(out, p(-1., -1., -1.), p(1., -1., -1.), p(1., 1., -1.), p(-1., 1., -1.), Vec3::NEG_Z, m);
    quad(out, p(-1., -1., 1.), p(-1., 1., 1.), p(1., 1., 1.), p(1., -1., 1.), Vec3::Z, m);
    // -X / +X
    quad(out, p(-1., -1., -1.), p(-1., -1., 1.), p(-1., 1., 1.), p(-1., 1., -1.), Vec3::NEG_X, m);
    quad(out, p(1., -1., -1.), p(1., 1., -1.), p(1., 1., 1.), p(1., -1., 1.), Vec3::X, m);
    // -Y / +Y
    quad(out, p(-1., -1., -1.), p(-1., -1., 1.), p(1., -1., 1.), p(1., -1., -1.), Vec3::NEG_Y, m);
    quad(out, p(-1., 1., -1.), p(1., 1., -1.), p(1., 1., 1.), p(-1., 1., 1.), Vec3::Y, m);
}

impl Scene {
    pub fn night_street() -> Self {
        let mut tris = Vec::new();
        let mut occs = Vec::new();

        let asphalt = mat(Kind::Asphalt, Vec3::ZERO, Vec3::Y, Vec3::new(0.055, 0.055, 0.062), 0.33, 0.35);
        let puddle = mat(Kind::Puddle, Vec3::ZERO, Vec3::Y, Vec3::new(0.030, 0.034, 0.042), 0.06, 1.0);
        let wall = mat(Kind::Wall, Vec3::ZERO, Vec3::Y, Vec3::new(0.085, 0.08, 0.072), 0.92, 0.02);
        let body = mat(Kind::Metal, Vec3::ZERO, Vec3::Y, Vec3::new(0.11, 0.12, 0.14), 0.28, 0.55);
        let pole = mat(Kind::Pole, Vec3::ZERO, Vec3::Y, Vec3::new(0.05, 0.05, 0.052), 0.7, 0.15);

        // 地面
        quad(
            &mut tris,
            Vec3::new(-60.0, 0.0, -12.0),
            Vec3::new(60.0, 0.0, -12.0),
            Vec3::new(60.0, 0.0, 90.0),
            Vec3::new(-60.0, 0.0, 90.0),
            Vec3::Y,
            asphalt,
        );

        // 水洼（抬高 8mm 防 z-fight）
        for (x, z, sx, sz) in [(-1.8, 6.5, 1.8, 1.0), (2.4, 10.0, 2.2, 1.2), (0.2, 18.0, 1.2, 0.8)] {
            let y = 0.008;
            quad(
                &mut tris,
                Vec3::new(x - sx, y, z - sz),
                Vec3::new(x + sx, y, z - sz),
                Vec3::new(x + sx, y, z + sz),
                Vec3::new(x - sx, y, z + sz),
                Vec3::Y,
                puddle,
            );
        }

        // 两侧楼体（只做剪影，远处用雾吃掉）
        add_box(&mut tris, &mut occs, Vec3::new(-9.0, 5.0, 12.0), Vec3::new(3.0, 5.0, 18.0), wall);
        add_box(&mut tris, &mut occs, Vec3::new(9.5, 6.5, 16.0), Vec3::new(3.5, 6.5, 22.0), wall);
        add_box(&mut tris, &mut occs, Vec3::new(-12.0, 8.0, 45.0), Vec3::new(6.0, 8.0, 30.0), wall);

        // 楼上的窗（自发光小块，给黑面一点尺度感）
        let mut win = mat(Kind::Emissive, Vec3::ZERO, Vec3::X, Vec3::ZERO, 1.0, 0.0);
        win.emissive = Vec3::new(0.32, 0.25, 0.15);
        for (x, side, ys, zs) in [
            (-5.96f32, 1.0f32, [3.2f32, 5.6, 7.4], [3.0f32, 9.0, 15.0, 21.0]),
            (5.94f32, -1.0f32, [4.4f32, 6.6, 8.2], [4.0f32, 11.0, 18.0, 26.0]),
        ] {
            for y in ys {
                for z in zs {
                    let mut m = win;
                    m.normal = Vec3::new(-side, 0.0, 0.0);
                    add_box(&mut tris, &mut occs, Vec3::new(x, y, z), Vec3::new(0.02, 0.30, 0.45), m);
                }
            }
        }


        // 路灯：杆 + 灯头（灯头自发光）
        add_box(&mut tris, &mut occs, Vec3::new(5.4, 2.6, 12.0), Vec3::new(0.06, 2.6, 0.06), pole);
        let mut lamp = mat(Kind::Emissive, Vec3::ZERO, Vec3::Y, Vec3::new(0.0, 0.0, 0.0), 1.0, 0.0);
        lamp.emissive = Vec3::new(1.0, 0.72, 0.42);
        add_box(&mut tris, &mut occs, Vec3::new(5.4, 5.3, 12.0), Vec3::new(0.32, 0.09, 0.22), lamp);

        // 灯的辉光（无 bloom pass，用一个自发光面片顶替）
        let mut glow = mat(Kind::Emissive, Vec3::ZERO, Vec3::NEG_Z, Vec3::ZERO, 1.0, 0.0);
        glow.emissive = Vec3::new(1.0, 0.72, 0.40) * 0.9;
        add_box(&mut tris, &mut occs, Vec3::new(5.4, 5.30, 11.70), Vec3::new(0.30, 0.16, 0.02), glow);

        // 前方车辆（车身 + 车顶 + 尾灯）
        add_box(&mut tris, &mut occs, Vec3::new(0.4, 0.55, 17.0), Vec3::new(0.95, 0.42, 2.1), body);
        add_box(&mut tris, &mut occs, Vec3::new(0.4, 1.12, 17.4), Vec3::new(0.82, 0.30, 1.2), body);
        let mut tail = mat(Kind::Emissive, Vec3::ZERO, Vec3::NEG_Z, Vec3::ZERO, 1.0, 0.0);
        tail.emissive = Vec3::new(1.0, 0.05, 0.02);
        add_box(&mut tris, &mut occs, Vec3::new(-0.35, 0.62, 14.86), Vec3::new(0.16, 0.09, 0.02), tail);
        add_box(&mut tris, &mut occs, Vec3::new(1.15, 0.62, 14.86), Vec3::new(0.16, 0.09, 0.02), tail);

        // 远处霓虹条（给湿地面一点可反射的东西）
        let mut neon = mat(Kind::Emissive, Vec3::ZERO, Vec3::Z, Vec3::ZERO, 1.0, 0.0);
        neon.emissive = Vec3::new(0.15, 0.5, 1.0);
        add_box(&mut tris, &mut occs, Vec3::new(8.9, 3.2, 6.0), Vec3::new(0.04, 1.4, 0.9), neon);

        Self {
            tris,
            occluders: occs,
            lights: vec![
                PointLight {
                    pos: Vec3::new(5.4, 5.22, 12.0),
                    color: Vec3::new(1.0, 0.80, 0.50) * 95.0,
                },
                PointLight {
                    pos: Vec3::new(-4.0, 4.5, 8.0),
                    color: Vec3::new(0.35, 0.45, 0.65) * 9.0,
                },
                PointLight {
                    pos: Vec3::new(0.4, 0.62, 14.8),
                    color: Vec3::new(1.0, 0.05, 0.02) * 4.0,
                },
            ],
            ambient: Vec3::new(0.012, 0.016, 0.026),
            fog_color: Vec3::new(0.012, 0.016, 0.028),
            fog_density: 0.030,
            camera: Camera::looking_at(Vec3::new(0.0, 1.42, 0.0), Vec3::new(0.0, 0.55, 20.0)),
        }
    }

    /// 天空：天顶深蓝 → 地平线偏暖的城市光。
    pub fn sky(&self, dir: Vec3) -> Vec3 {
        let y = dir.y.max(0.0);
        let zenith = Vec3::new(0.0035, 0.0055, 0.012);
        let horizon = Vec3::new(0.020, 0.022, 0.030);
        let glow = Vec3::new(0.030, 0.020, 0.010) * (-y * 9.0).exp();
        horizon.lerp(zenith, y.powf(0.55)) + glow
    }

    /// 4 采样软阴影：灯是一个有面积的盒子，不是数学点。
    fn visibility(&self, p: Vec3, light_pos: Vec3) -> f32 {
        const OFFS: [(f32, f32); 4] = [(0.22, 0.0), (-0.22, 0.0), (0.0, 0.14), (0.0, -0.14)];
        let mut lit = 0.0f32;
        for (dx, dz) in OFFS {
            let target = Vec3::new(light_pos.x + dx, light_pos.y, light_pos.z + dz);
            let blocked = self
                .occluders
                .iter()
                .any(|o| !o.contains(p) && !o.contains(target) && o.hit_segment(p, target));
            if !blocked {
                lit += 0.25;
            }
        }
        lit
    }

    pub fn shade(&self, v: &Vertex, p: Vec3, n: Vec3, view: Vec3) -> Vec3 {
        // 程序化表面：albedo 与 roughness 随世界坐标变化
        let (albedo, rough) = material::surface(v.kind, p, v.albedo, v.roughness);
        let ambient = self.ambient * (0.55 + 0.45 * n.y.max(0.0));
        let mut color = albedo * ambient + v.emissive;
        let lamp_vis = self
            .lights
            .first()
            .map(|l| self.visibility(p, l.pos))
            .unwrap_or(1.0);

        for (i, light) in self.lights.iter().enumerate() {
            let vis = if i == 0 { lamp_vis } else { 1.0 };
            let l = light.pos - p;
            let d2 = l.length_squared();
            let atten = 1.0 / (d2 + 0.35);
            let ldir = l.normalize_or_zero();
            let ndl = n.dot(ldir).max(0.0);
            let ndv = n.dot(view).max(0.0);
            color += albedo * light.color * (ndl * atten * vis);

            // GGX 微表面：D * G * F / (4 NdotL NdotV)，再乘 NdotL
            if ndl > 1e-4 && ndv > 1e-4 {
                let h = (ldir + view).normalize_or_zero();
                let ndh = n.dot(h).max(0.0);
                let f0 = 0.04 + 0.12 * v.spec;
                let spec = material::ggx_spec(ndl, ndv, ndh, rough, f0);
                color += light.color * (spec * ndl * atten * vis);
            }
        }

        // 湿地面反射天空（只对朝上的面，且越光滑越明显）
        if n.y > 0.55 {
            let r = (-view).reflect(n);
            let fres = 0.02 + 0.98 * (1.0 - n.dot(view).max(0.0)).powi(5);
            color += self.sky(r) * (v.spec * fres * 2.2 * (1.0 - rough));

            // 灯的镜面拉丝：把点光源镜像到地面下，按 x 窄 / z 宽的高斯拉长。
            // 这是对"湿地面反射"的低成本近似，不是 SSR。
            if let Some(l) = self.lights.first() {
                let mirror = Vec3::new(l.pos.x, -l.pos.y, l.pos.z);
                let to_m = (mirror - p).normalize_or_zero();
                let dx = r.x - to_m.x;
                let dz = r.z - to_m.z;
                let streak = (-(dx * dx) / 0.004 - (dz * dz) / 0.30).exp();
                color += l.color * (streak * 0.045 * v.spec * lamp_vis * (1.0 - rough));
            }
        }

        let dist = (p - self.camera.pos).length();
        let t = (-self.fog_density * dist).exp();
        self.fog_color * (1.0 - t) + color * t
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn car_casts_a_shadow_and_open_road_is_lit() {
        let s = Scene::night_street();
        let lamp = s.lights[0].pos;
        let under_car = s.visibility(Vec3::new(0.4, 0.01, 15.2), lamp);
        assert!(under_car < 0.3, "车下应被遮挡，实测 {under_car}");
        let open = s.visibility(Vec3::new(-3.0, 0.01, 6.0), lamp);
        assert!(open > 0.9, "开阔地应全亮，实测 {open}");
    }

    #[test]
    fn asphalt_shading_varies_across_the_road() {
        let s = Scene::night_street();
        let mut v = Vertex::new(Vec3::ZERO, Vec3::Y, Vec3::new(0.055, 0.055, 0.062));
        v.spec = 0.35;
        let p1 = Vec3::new(-3.0, 0.001, 6.0);
        let p2 = Vec3::new(-2.4, 0.001, 6.6);
        let c1 = s.shade(&v, p1, Vec3::Y, (s.camera.pos - p1).normalize());
        let c2 = s.shade(&v, p2, Vec3::Y, (s.camera.pos - p2).normalize());
        assert!((c1 - c2).length() > 1e-4, "相邻路面不该完全同色");
    }
}
