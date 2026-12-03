//! `vf-gfx` —— 404 渲染层的**参数核**（零 bevy、零 GPU）。
//!
//! 从游戏仓 `crates/app/src/gfx`（Bevy 0.19）逐字段抽出：天穹参数表、昼夜时钟、
//! 画质四档、材质配方、水下雾/调色。**只回答"数值是多少"**：
//!
//! * 不提 `StandardMaterial`、`DistanceFog`、`ColorGrading`、`Bloom` 这些引擎类型；
//! * 不做 mesh / texture / 资源句柄；不做 Plugin / System / Resource；
//! * 输出的是纯数据（`MatParams` / `SkyParams` / `FogSpec` / `GradingParams`），
//!   由未来的自研渲染器适配到自己的材质/雾/后期。
//!
//! 口径（自游戏仓原样继承）：线性 sRGB 值、太阳 2 万 lux 的物理光照单位、
//! t ∈ [0,1) 的一天（0 午夜 / 0.25 日出 / 0.5 正午 / 0.75 日落）。
//!
//! 2026-12-01 抽取。游戏仓对应代码将随引擎替换退役，数值在这里继续被测试钉住。

pub mod backend;
pub mod clock;
pub mod materials;
pub mod plan;
pub mod quality;
pub mod sky;
pub mod water;

pub use backend::{RenderBackend, material_table};
pub use clock::{GameClock, sun_direction_at, tick_t};
pub use plan::{BackendCaps, CameraPlan, RenderPlan, ShadowSpec};
pub use materials::{MatKey, MatParams, build_material, cat_base, key_for_category};
pub use quality::{
    AntiAlias, BloomParams, EXPOSURE_EV100, FogSpec, GradingParams, GradingSection, QualityLevel,
    QualityProfile, SmaaPreset, SsaoLevel, Tonemap, air_fog, air_grading, underwater_fog,
    underwater_grading,
};
pub use sky::{SkyParams, air_fog_color, sky_params_at};
pub use water::{WaterState, select_view_fx, underwater_at};
