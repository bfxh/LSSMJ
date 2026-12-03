//! 天穹参数表（原 SPEC-SKYDOME S0）——视觉天空 / 方向光 / 环境光 / 雾色
//! 的**唯一数据源**。
//!
//! 四个关键帧（t：0 午夜 / 0.25 日出 / 0.5 正午 / 0.75 日落）线性段插值 +
//! smoothstep 缓动；`sun_dir` 复用 `clock::sun_direction_at`——与太阳光同函数，
//! 杜绝两套太阳方向。迁出：Bevy 的 `Vec3` 换成 `glam::Vec3`（同一实现），
//! `Color` 换成 `[f32; 3]`（sRGB 分量）。

use glam::Vec3;

use crate::clock::sun_direction_at;

/// 天穹 + 光照参数（线性 sRGB 色，非 tonemap 后显示值）
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SkyParams {
    /// 天顶色
    pub zenith: Vec3,
    /// 地平线色
    pub horizon: Vec3,
    /// 下半球地面色（防"地平线黑洞"）
    pub ground: Vec3,
    /// 太阳方向（与方向光同一向量）
    pub sun_dir: Vec3,
    /// 太阳盘颜色
    pub sun_color: Vec3,
    /// 太阳照度（lux）
    pub sun_intensity: f32,
    /// 太阳盘角径（相对值：越大盘越大）
    pub sun_disc: f32,
    /// 星空强度 0..1（夜间权重）
    pub stars: f32,
    /// 环境光强度
    pub ambient: f32,
    /// IBL 强度
    pub ibl_intensity: f32,
}

/// 关键帧（与 `GameClock.t` 同一坐标系；区间下标由 `sky_params_at` 从 t 推出）
struct Key {
    zenith: Vec3,
    horizon: Vec3,
    ground: Vec3,
    sun_color: Vec3,
    sun_intensity: f32,
    sun_disc: f32,
    stars: f32,
    ambient: f32,
}

/// 四关键帧常量。设计约束（测试钉住）：
/// - 正午天顶必须 B>G>R；
/// - 午夜天顶暗（lum < 0.05）但 B ≥ R（冷色夜空，不是纯黑）；
/// - 地面色任何时段不为纯黑；
/// - 日出/日落盘大（低角度视觉补偿）、暖色重。
const KEYS: [Key; 4] = [
    // 午夜
    Key {
        zenith: Vec3::new(0.022, 0.034, 0.078),
        horizon: Vec3::new(0.055, 0.075, 0.140),
        ground: Vec3::new(0.020, 0.020, 0.028),
        sun_color: Vec3::new(0.55, 0.62, 0.85), // 月光冷色
        // 满月照度 0.1–1 lux。旧值 300 是白天的 1/66，不是月光；
        // 物理化后按真实量级记账（方向光在午夜本就在地平线下，主要是参数诚实）。
        sun_intensity: 0.3,
        sun_disc: 0.35,
        stars: 1.0,
        ambient: 0.06,
    },
    // 日出
    Key {
        zenith: Vec3::new(0.18, 0.24, 0.42),
        horizon: Vec3::new(0.95, 0.55, 0.28),
        ground: Vec3::new(0.22, 0.18, 0.16),
        sun_color: Vec3::new(1.0, 0.62, 0.34),
        sun_intensity: 9000.0,
        sun_disc: 1.2,
        stars: 0.2,
        ambient: 0.18,
    },
    // 正午
    Key {
        zenith: Vec3::new(0.16, 0.34, 0.72),
        horizon: Vec3::new(0.62, 0.74, 0.86),
        ground: Vec3::new(0.30, 0.28, 0.24),
        sun_color: Vec3::new(1.0, 0.97, 0.92),
        sun_intensity: 20_000.0,
        sun_disc: 0.6,
        stars: 0.0,
        ambient: 0.35,
    },
    // 日落
    Key {
        zenith: Vec3::new(0.16, 0.20, 0.38),
        horizon: Vec3::new(0.92, 0.45, 0.22),
        ground: Vec3::new(0.20, 0.16, 0.14),
        sun_color: Vec3::new(1.0, 0.55, 0.28),
        sun_intensity: 8000.0,
        sun_disc: 1.2,
        stars: 0.25,
        ambient: 0.16,
    },
];

fn smoothstep(x: f32) -> f32 {
    let u = x.clamp(0.0, 1.0);
    u * u * (3.0 - 2.0 * u)
}

/// 关键帧插值（t 任意实数，先回绕到 [0,1)）
pub fn sky_params_at(t: f32) -> SkyParams {
    let t = t.rem_euclid(1.0);
    // 区间 i = floor(t/0.25)：0 午夜→日出 / 1 日出→正午 / 2 正午→日落 / 3 日落→午夜
    let i = ((t / 0.25).floor() as usize) % 4;
    let span = t - 0.25 * i as f32;
    let a = &KEYS[i];
    let b = &KEYS[(i + 1) % 4];
    let w = smoothstep(span / 0.25);
    SkyParams {
        zenith: a.zenith.lerp(b.zenith, w),
        horizon: a.horizon.lerp(b.horizon, w),
        ground: a.ground.lerp(b.ground, w),
        sun_dir: sun_direction_at(t),
        sun_color: a.sun_color.lerp(b.sun_color, w),
        sun_intensity: a.sun_intensity + (b.sun_intensity - a.sun_intensity) * w,
        sun_disc: a.sun_disc + (b.sun_disc - a.sun_disc) * w,
        stars: a.stars + (b.stars - a.stars) * w,
        ambient: a.ambient + (b.ambient - a.ambient) * w,
        ibl_intensity: 0.6 + 0.4 * (1.0 - a.stars.min(b.stars)),
    }
}

/// 距离雾（`air_fog`）颜色：由地平线色派生（sRGB 分量）。
/// 旧值是常量 `srgb(0.62,0.72,0.85)`，与昼夜无关——190m 外 100% 雾色 ⇒
/// 日出日落/午夜远景全是同一块青灰白（"泛青" + 午夜亮天的真身）。
/// 这里让雾色跟着参数表走：正午偏蓝、夜间自然变深，与地平线无缝。
pub fn air_fog_color(p: &SkyParams) -> [f32; 3] {
    let h = p.horizon;
    [
        (h.x * 0.85 + 0.02).min(1.0),
        (h.y * 0.88 + 0.02).min(1.0),
        (h.z * 0.95 + 0.03).min(1.0),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lum(c: Vec3) -> f32 {
        0.2126 * c.x + 0.7152 * c.y + 0.0722 * c.z
    }

    fn lum3(c: [f32; 3]) -> f32 {
        0.2126 * c[0] + 0.7152 * c[1] + 0.0722 * c[2]
    }

    /// P1-7 判据：正午天顶必须蓝分量最高（B>G>R）——泛青就是这条被违反
    #[test]
    fn noon_zenith_is_blue() {
        let p = sky_params_at(0.5);
        assert!(
            p.zenith.z > p.zenith.y && p.zenith.y > p.zenith.x,
            "正午天顶应 B>G>R，实测 {:?}",
            p.zenith
        );
    }

    /// G-10 判据：午夜天顶暗（不是白天亮度）且冷色（B ≥ R）
    #[test]
    fn midnight_zenith_is_dark_and_cool() {
        let p = sky_params_at(0.0);
        assert!(lum(p.zenith) < 0.05, "午夜天顶过亮: {:?}", p.zenith);
        assert!(p.zenith.z >= p.zenith.x, "午夜天顶应偏冷: {:?}", p.zenith);
        assert!(p.stars > 0.5, "午夜应有星空: {}", p.stars);
    }

    /// P2-8 判据：任何时段地面色（下半球）不得为纯黑——地平线黑虚空防线
    #[test]
    fn ground_never_pure_black() {
        for i in 0..40 {
            let t = i as f32 / 40.0;
            let p = sky_params_at(t);
            assert!(
                p.ground.max_element() > 0.005,
                "t={t:.3} 地面色近纯黑: {:?}",
                p.ground
            );
        }
    }

    /// 全时段参数合法：非负、有限；太阳方向单位向量
    #[test]
    fn params_are_sane_everywhere() {
        for i in 0..200 {
            let t = i as f32 / 200.0;
            let p = sky_params_at(t);
            for (name, v) in [
                ("zenith", p.zenith),
                ("horizon", p.horizon),
                ("ground", p.ground),
            ] {
                assert!(
                    v.min_element() >= 0.0 && v.is_finite(),
                    "t={t:.3} {name}={v:?}"
                );
            }
            assert!(
                (p.sun_dir.length() - 1.0).abs() < 1e-4,
                "太阳方向非单位向量"
            );
            assert!((0.0..=1.0).contains(&p.stars), "星强越界: {}", p.stars);
        }
    }

    /// 连续性：相邻采样的参数跳变必须小（无闪烁的结构性防线）
    #[test]
    fn params_are_continuous() {
        let step = 0.002f32;
        let mut prev = sky_params_at(0.0);
        let mut t = step;
        while t < 1.0 {
            let cur = sky_params_at(t);
            let d = (cur.zenith - prev.zenith).length()
                + (cur.horizon - prev.horizon).length()
                + (cur.ground - prev.ground).length();
            assert!(d < 0.35, "t={t:.3} 参数跳变过大 d={d:.3}");
            assert!((cur.stars - prev.stars).abs() < 0.1, "t={t:.3} 星强跳变");
            prev = cur;
            t += step;
        }
    }

    /// 太阳方向必须与 clock 的同一函数一致（两套太阳方向 = G-6 复发）
    #[test]
    fn sun_dir_matches_clock() {
        for i in 0..50 {
            let t = i as f32 / 50.0;
            assert!((sky_params_at(t).sun_dir - sun_direction_at(t)).length() < 1e-6);
        }
    }

    /// 日出/日落低角度盘更大（视觉补偿），正午盘小
    #[test]
    fn sun_disc_is_larger_at_low_angles() {
        assert!(sky_params_at(0.25).sun_disc > sky_params_at(0.5).sun_disc);
        assert!(sky_params_at(0.75).sun_disc > sky_params_at(0.5).sun_disc);
    }

    /// 背景（雾色）必须随昼夜走：正午亮、午夜暗，且午夜不全黑
    #[test]
    fn background_follows_day_night() {
        let noon = air_fog_color(&sky_params_at(0.5));
        let night = air_fog_color(&sky_params_at(0.0));
        assert!(lum3(noon) > lum3(night), "正午背景应比午夜亮");
        assert!(lum3(night) > 0.0, "午夜背景不得全黑（看不见天地）");
    }
}
