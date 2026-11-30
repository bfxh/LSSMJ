//! 昼夜时钟：时钟 → 太阳方向。
//!
//! 数据驱动边界（原样继承）：`GameClock` 是唯一时钟状态（t ∈ [0,1)，
//! 0 午夜 / 0.25 日出 / 0.5 正午 / 0.75 日落），`day_seconds` 可被 UI / 存档 / mod
//! 运行期改写；这里只做"时钟 → 方向"，不反向依赖任何玩法系统。
//!
//! 迁出：Bevy 的 `Resource` / `Time` / `advance_clock` 系统（引擎适配层负责驱动）。

use glam::Vec3;

/// 游戏时钟。t ∈ [0,1)：0 午夜 / 0.25 日出 / 0.5 正午 / 0.75 日落。
/// `day_seconds` = 一个游戏日的真实秒数（默认 600 = 10 分钟）。
/// 起点 0.36（上午）：太阳高度与退役前的常量 `SUN_DIRECTION` 最接近。
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct GameClock {
    pub t: f32,
    pub day_seconds: f32,
}

impl Default for GameClock {
    fn default() -> Self {
        Self {
            t: 0.36,
            day_seconds: 600.0,
        }
    }
}

impl GameClock {
    /// 按真实秒数推进并回绕（原 `advance_clock` 的纯逻辑部分）。
    pub fn advance(&mut self, dt_secs: f32) {
        self.t = tick_t(self.t, dt_secs, self.day_seconds);
    }
}

/// 太阳方向（从场景指向太阳，单位向量）。固定弧面：东 (0.85,0,0.35) 升、
/// 西 (-0.85,0,0.35) 落，正午接近头顶；z 恒正避免旋转轴退化。
pub fn sun_direction_at(t: f32) -> Vec3 {
    let theta = (t - 0.25) * std::f32::consts::TAU;
    Vec3::new(theta.cos() * 0.85, theta.sin(), 0.35).normalize()
}

/// 单步推时钟：按真实秒数推进并回绕。
pub fn tick_t(t: f32, dt_secs: f32, day_seconds: f32) -> f32 {
    (t + dt_secs / day_seconds) % 1.0
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 太阳方向对任意时刻都是单位向量
    #[test]
    fn direction_is_unit() {
        for i in 0..24 {
            let t = i as f32 / 24.0;
            let d = sun_direction_at(t);
            assert!((d.length() - 1.0).abs() < 1e-5, "t={t} 长度 {}", d.length());
        }
    }

    /// 弧线几何：正午近头顶、午夜在地平线下、日出/日落正好在地平线
    #[test]
    fn sun_path_geometry() {
        assert!(sun_direction_at(0.5).y > 0.9, "正午太阳应接近头顶");
        assert!(sun_direction_at(0.0).y < -0.8, "午夜太阳应在地平线下");
        assert!(
            sun_direction_at(0.25).y.abs() < 0.02,
            "日出太阳应在地平线: y={}",
            sun_direction_at(0.25).y
        );
        assert!(sun_direction_at(0.75).y.abs() < 0.02, "日落同理");
    }

    /// 时钟推进：dt/day_seconds 线性推进并回绕
    #[test]
    fn clock_wraps() {
        let t = tick_t(0.999, 1.2, 600.0);
        assert!(t < 0.01, "应回绕到次日清晨: {t}");
        let half = tick_t(0.0, 300.0, 600.0);
        assert!((half - 0.5).abs() < 1e-6, "半日 = 0.5: {half}");

        let mut c = GameClock::default();
        let t0 = c.t;
        c.advance(0.0);
        assert!((c.t - t0).abs() < 1e-6);
    }
}
