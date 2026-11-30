//! 水下雾/调色切换（原 `water.rs` 的渲染半段）。
//!
//! 原文件同时管"入水判定 + 写相机雾/调色"；这里保留**判定与状态机**，
//! 把"写相机"换成"返回该戴哪副雾/调色"（`select_view_fx`）。
//!
//! 迁出：Bevy 的 `Resource` / `Query<GlobalTransform>` / `DistanceFog` /
//! `ColorGrading`。水面高度由调用方传入（游戏仓来自 `water_data::water_at`，
//! 属于建模核 `water` 模块）。

use crate::quality::{FogSpec, GradingParams, air_fog, air_grading, underwater_fog, underwater_grading};
use crate::sky::air_fog_color;

/// 相机是否在水下。`surface_y` = 该 (x,z) 处的水面高度；None = 此处没有水
/// （挖穿海平面的干坑不算水下）。
pub fn underwater_at(cam_y: f32, surface_y: Option<f32>) -> bool {
    surface_y.is_some_and(|b| cam_y < b)
}

/// 水体运行时状态。
///
/// `generation` 让"画质切换"和"出入水"共用同一套写入逻辑：换档时 bump 一下，
/// 下一帧就会用新档位的雾/调色重写，两个系统不会互相覆盖。
#[derive(Debug, Default)]
pub struct WaterState {
    pub underwater: bool,
    /// 上次真正写入相机的状态
    applied: Option<bool>,
    /// 上次写入时对应的世代
    applied_generation: u32,
    generation: u32,
    /// 上次写进相机的空气雾色（用于检测昼夜漂移）
    last_air: Option<[f32; 3]>,
}

impl WaterState {
    /// 画质档位变化时调用：强制下一次重写雾/调色
    pub fn bump_generation(&mut self) {
        self.generation = self.generation.wrapping_add(1);
    }

    /// 是否需要重写相机效果。`air_color` 为当下的空气雾色（随昼夜漂移）。
    ///
    /// 只在状态真变化、换档、或雾色漂移超过阈值时返回 true——避免每帧无谓重写。
    pub fn needs_rewrite(&self, underwater: bool, air_color: [f32; 3]) -> bool {
        if self.applied != Some(underwater) || self.applied_generation != self.generation {
            return true;
        }
        self.last_air.map_or(1.0, |c| {
            (c[0] - air_color[0]).abs() + (c[1] - air_color[1]).abs() + (c[2] - air_color[2]).abs()
        }) >= 0.02
    }

    /// 提交一次写入：记录状态、世代与空气雾色。
    pub fn commit(&mut self, underwater: bool, air_color: [f32; 3]) {
        self.underwater = underwater;
        self.applied = Some(underwater);
        self.applied_generation = self.generation;
        self.last_air = Some(air_color);
    }
}

/// 该戴哪副雾/调色：水下 = 浓青绿雾 + 压暗调色；水上 = 距离雾（颜色随昼夜）+ 轻调色。
pub fn select_view_fx(underwater: bool, air_color: [f32; 3]) -> (FogSpec, GradingParams) {
    if underwater {
        (underwater_fog(), underwater_grading())
    } else {
        (air_fog(air_color), air_grading())
    }
}

/// 一步到位：判定 → 是否需要重写 → 返回雾/调色。
/// 返回 `None` 表示"状态没变且雾色没漂，跳过这一帧"。
pub fn tick(
    state: &mut WaterState,
    cam_y: f32,
    surface_y: Option<f32>,
    t: f32,
) -> Option<(FogSpec, GradingParams)> {
    let underwater = underwater_at(cam_y, surface_y);
    let air_color = air_fog_color(&crate::sky::sky_params_at(t));
    if !state.needs_rewrite(underwater, air_color) {
        return None;
    }
    state.commit(underwater, air_color);
    Some(select_view_fx(underwater, air_color))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 世代机制：换档后必须重写一次，否则新档位的雾/调色不会生效
    #[test]
    fn bump_generation_forces_a_rewrite() {
        let mut w = WaterState::default();
        let air = [0.10, 0.20, 0.30];
        assert!(w.needs_rewrite(false, air), "首次必须写");
        w.commit(false, air);
        assert!(!w.needs_rewrite(false, air), "稳定态应跳过");
        w.bump_generation();
        assert!(w.needs_rewrite(false, air), "换档后世代变了，必须重写");
    }

    /// 昼夜漂移超过阈值也要重写：190m 外 100% 雾色，不跟随就是"午夜亮天"
    #[test]
    fn fog_color_drift_triggers_rewrite() {
        let mut w = WaterState::default();
        let noon = [0.55, 0.66, 0.84];
        let night = [0.06, 0.08, 0.15];
        w.commit(false, noon);
        assert!(!w.needs_rewrite(false, noon));
        assert!(w.needs_rewrite(false, night), "雾色大漂移必须重写");
    }

    /// 入水判定：只有水面存在且相机低于水面才算水下（干坑不算）
    #[test]
    fn underwater_needs_actual_water() {
        assert!(underwater_at(1.0, Some(2.0)));
        assert!(!underwater_at(3.0, Some(2.0)));
        assert!(!underwater_at(1.0, None), "没有水的地方不是水下");
    }

    /// 水下雾必须比空气雾浓（选路不能反）
    #[test]
    fn select_returns_denser_fog_underwater() {
        let air = [0.5, 0.6, 0.7];
        let (fog_air, _) = select_view_fx(false, air);
        let (fog_water, _) = select_view_fx(true, air);
        let FogSpec::Linear { end, .. } = fog_air else {
            panic!("水上应是线性雾");
        };
        let FogSpec::Exponential { density, .. } = fog_water else {
            panic!("水下应是指数雾");
        };
        assert!(end > 100.0 && density > 0.05);
    }
}
