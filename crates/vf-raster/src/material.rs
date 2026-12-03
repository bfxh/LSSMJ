//! 程序化表面：不做贴图，只用世界坐标噪声调制 albedo 与 roughness。
//!
//! 目的不是"好看"，是让同一块沥青在路上有湿有干、让水洼边界不整齐——
//! 常数 albedo 是"游戏感"最明显的来源之一。

use glam::Vec3;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Asphalt,
    Puddle,
    Wall,
    Metal,
    Emissive,
    Pole,
}

#[inline]
fn hash(mut x: u32) -> f32 {
    x ^= x >> 16;
    x = x.wrapping_mul(0x7FEB_352D);
    x ^= x >> 15;
    x = x.wrapping_mul(0x846C_A68B);
    x ^= x >> 16;
    (x >> 8) as f32 / 16_777_216.0
}

#[inline]
fn lattice(x: i32, y: i32, z: i32, seed: u32) -> f32 {
    let h = (x as u32).wrapping_mul(0x9E37_79B9)
        ^ (y as u32).wrapping_mul(0x85EB_CA6B)
        ^ (z as u32).wrapping_mul(0xC2B2_AE35)
        ^ seed;
    hash(h)
}

/// 三维 value noise（三线性插值），频率以"米"为单位。
pub fn noise(p: Vec3, cell: f32, seed: u32) -> f32 {
    let q = p / cell;
    let i = q.floor();
    let f = q - i;
    let u = f * f * (3.0 - 2.0 * f);
    let (x, y, z) = (i.x as i32, i.y as i32, i.z as i32);
    let c = |dx, dy, dz| lattice(x + dx, y + dy, z + dz, seed);
    let x00 = c(0, 0, 0) * (1.0 - u.x) + c(1, 0, 0) * u.x;
    let x10 = c(0, 1, 0) * (1.0 - u.x) + c(1, 1, 0) * u.x;
    let x01 = c(0, 0, 1) * (1.0 - u.x) + c(1, 0, 1) * u.x;
    let x11 = c(0, 1, 1) * (1.0 - u.x) + c(1, 1, 1) * u.x;
    let y0 = x00 * (1.0 - u.y) + x10 * u.y;
    let y1 = x01 * (1.0 - u.y) + x11 * u.y;
    y0 * (1.0 - u.z) + y1 * u.z
}

/// GGX 高光（Cook-Torrance 的 D*G*F/(4 NdotL NdotV)），返回 BRDF 值。
pub fn ggx_spec(ndl: f32, ndv: f32, ndh: f32, rough: f32, f0: f32) -> f32 {
    if ndl <= 1e-4 || ndv <= 1e-4 {
        return 0.0;
    }
    let a = rough * rough;
    let a2 = a * a;
    let dd = ndh * ndh * (a2 - 1.0) + 1.0;
    let d = a2 / (std::f32::consts::PI * dd * dd);
    let k = (rough + 1.0) * (rough + 1.0) / 8.0;
    let gv = ndv / (ndv * (1.0 - k) + k);
    let gl = ndl / (ndl * (1.0 - k) + k);
    let f = f0 + (1.0 - f0) * (1.0 - ndv).powi(5);
    (d * gv * gl * f / (4.0 * ndv * ndl)).min(6.0)
}

/// 返回该点的 (albedo, roughness)。
pub fn surface(kind: Kind, p: Vec3, base: Vec3, base_rough: f32) -> (Vec3, f32) {
    match kind {
        Kind::Asphalt => {
            let wet = noise(p, 0.45, 0x51A5);
            let grain = noise(p, 1.8, 0x77E1);
            let albedo = base * (0.70 + 0.45 * wet) * (0.88 + 0.24 * grain);
            // 湿处更光：roughness 从 0.08 到 0.62
            let rough = (0.08 + 0.58 * wet * wet).clamp(0.08, 0.75);
            (albedo, rough)
        }
        Kind::Puddle => {
            let ripple = noise(p, 0.6, 0x2C09);
            let albedo = base * (0.86 + 0.22 * ripple);
            (albedo, (0.015 + 0.045 * ripple).clamp(0.01, 0.09))
        }
        Kind::Wall => {
            let brick = noise(p * Vec3::new(1.0, 1.0, 0.35), 0.35, 0x13D7);
            let soot = noise(p, 2.2, 0x9E4B);
            let albedo = base * (0.55 + 0.55 * brick) * (0.85 + 0.2 * soot);
            let rough = (0.62 + 0.3 * soot).clamp(0.55, 0.98);
            (albedo, rough)
        }
        Kind::Metal => {
            let n = noise(p, 0.5, 0x6B21);
            (base * (0.82 + 0.3 * n), (base_rough * (0.7 + 0.6 * n)).clamp(0.08, 0.6))
        }
        Kind::Emissive => (base, base_rough),
        Kind::Pole => {
            let n = noise(p, 0.3, 0x4F11);
            (base * (0.8 + 0.3 * n), base_rough)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn asphalt_varies_but_stays_near_base() {
        let base = Vec3::new(0.055, 0.055, 0.062);
        let a = surface(Kind::Asphalt, Vec3::new(1.0, 0.0, 3.0), base, 0.3);
        let b = surface(Kind::Asphalt, Vec3::new(4.2, 0.0, 9.7), base, 0.3);
        assert!((a.0 - b.0).length() > 1e-4, "两点反照率应不同");
        for (c, _) in [a, b] {
            assert!(c.x > base.x * 0.5 && c.x < base.x * 1.8, "反照率漂移过远：{c}");
        }
    }

    #[test]
    fn wet_asphalt_is_smoother_than_dry_extremes() {
        let base = Vec3::splat(0.055);
        let mut lo = 2.0f32;
        let mut hi = 0.0f32;
        for i in 0..200 {
            let p = Vec3::new(i as f32 * 0.31, 0.0, i as f32 * 0.17);
            let (_, r) = surface(Kind::Asphalt, p, base, 0.3);
            lo = lo.min(r);
            hi = hi.max(r);
        }
        assert!(lo < 0.15, "应有很湿的点，实测 {lo}");
        assert!(hi > 0.45, "应有很干的点，实测 {hi}");
    }

    #[test]
    fn puddles_are_nearly_mirror_smooth() {
        let base = Vec3::splat(0.03);
        for i in 0..50 {
            let p = Vec3::new(i as f32, 0.01, i as f32 * 0.7);
            let (_, r) = surface(Kind::Puddle, p, base, 0.06);
            assert!(r <= 0.10, "水洼粗糙度过高：{r}");
        }
    }

    #[test]
    fn smooth_mirror_peaks_far_harder_than_rough_surface() {
        let peak = |r| ggx_spec(1.0, 1.0, 1.0, r, 0.04);
        let smooth = peak(0.02);
        let rough = peak(0.6);
        assert!(smooth > rough * 20.0, "smooth={smooth} rough={rough}");
        assert!(smooth <= 6.0, "峰值被 clamp 到 {smooth}");
    }
}
