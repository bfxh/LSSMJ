//! 水域数据域（SPEC-PHYSICS 批次4，裁决㊻/㊼）：水体与地形**平级、独立
//! 演进**——绝不嵌进地形模式表（「放到地形下面是有超级大的问题」；裁决 92 之后
//! 地形整域退役，这条独立性正好让水活下来）。
//! 分**海/河流/积水**三类各自参数（「这些你都要分情况啊」）；水对载具的
//! 机动效应（浮力/阻力/深度熄火/水流漂移）与伤害门控（淹到驾驶舱才掉血）
//! 全部数据驱动，mod 可增删改水体（data/water.ron 独立清单，serde 全缺省
//! ——mod 只写差异字段）。

use serde::{Deserialize, Serialize};

/// 内置海平面（原 app `WATER_LEVEL` 常量语义迁入数据面——单一真源，app
/// gfx re-export 消费）。水面必须低于出生点（-0.5）且高于虚空底板（-9）
pub const VANILLA_SEA_LEVEL: f32 = -1.6;

/// 水体类别（裁决㊻ 分情况）：**海** = 全球水面；**河流** = 带流速的河道
/// （持续推载具漂移）；**积水** = 局部浅水面（阻力/减速为主）
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub enum WaterKind {
    #[default]
    Sea,
    River,
    Puddle,
}

/// 水域覆盖形状：Global 全图（海）/ Circle 圆域（积水）/ Rect 矩形 /
/// Polyline 带宽折线（河道）
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub enum WaterRegion {
    #[default]
    Global,
    Circle {
        x: f32,
        z: f32,
        radius: f32,
    },
    Rect {
        min: [f32; 2],
        max: [f32; 2],
    },
    Polyline {
        points: Vec<[f32; 2]>,
        width: f32,
    },
}

impl WaterRegion {
    /// (x, z) 是否落在水域内（水平命中判定；浸深由调用方按 surface_y 算）
    pub fn contains(&self, x: f32, z: f32) -> bool {
        match self {
            Self::Global => true,
            Self::Circle {
                x: cx,
                z: cz,
                radius,
            } => {
                let dx = x - *cx;
                let dz = z - *cz;
                radius.is_finite() && *radius >= 0.0 && dx * dx + dz * dz <= radius * radius
            }
            Self::Rect { min, max } => x >= min[0] && x <= max[0] && z >= min[1] && z <= max[1],
            Self::Polyline { points, width } => {
                let half = (width * 0.5).max(0.0);
                points
                    .windows(2)
                    .any(|w| point_seg_dist(x, z, w[0], w[1]) <= half)
            }
        }
    }

    pub fn validate(&self) -> Result<(), String> {
        match self {
            Self::Global => Ok(()),
            Self::Circle { radius, .. } => {
                if !radius.is_finite() || *radius <= 0.0 {
                    return Err(format!("Circle radius 须为正有限数: {radius}"));
                }
                Ok(())
            }
            Self::Rect { min, max } => {
                if !min.iter().all(|v| v.is_finite()) || !max.iter().all(|v| v.is_finite()) {
                    return Err("Rect 含非有限值".into());
                }
                if min[0] > max[0] || min[1] > max[1] {
                    return Err("Rect min 须 ≤ max".into());
                }
                Ok(())
            }
            Self::Polyline { points, width } => {
                if points.len() < 2 {
                    return Err("Polyline 至少 2 个点".into());
                }
                if !width.is_finite() || *width <= 0.0 {
                    return Err(format!("Polyline width 须为正有限数: {width}"));
                }
                if points.iter().any(|p| !p.iter().all(|v| v.is_finite())) {
                    return Err("Polyline 含非有限值".into());
                }
                Ok(())
            }
        }
    }
}

/// 点到线段的最短距离（河道命中判定；退化线段 = 点距）
fn point_seg_dist(x: f32, z: f32, a: [f32; 2], b: [f32; 2]) -> f32 {
    let (ax, az) = (a[0], a[1]);
    let (bx, bz) = (b[0], b[1]);
    let dx = bx - ax;
    let dz = bz - az;
    let len2 = dx * dx + dz * dz;
    if len2 <= 1e-12 {
        return ((x - ax).powi(2) + (z - az).powi(2)).sqrt();
    }
    let t = (((x - ax) * dx + (z - az) * dz) / len2).clamp(0.0, 1.0);
    let px = ax + t * dx;
    let pz = az + t * dz;
    ((x - px).powi(2) + (z - pz).powi(2)).sqrt()
}

/// 水效应参数（全数据化，serde default = mod 只写差异字段）
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct WaterParams {
    /// 浮力系数：0 = 无浮力，1 = 完全抵消重力（按浸没比例线性生效）
    #[serde(default = "default_buoyancy")]
    pub buoyancy: f32,
    /// 线性阻力（1/秒）：速度按 `1 - min(drag·dt, 1)` 逐 tick 衰减
    #[serde(default = "default_linear_drag")]
    pub linear_drag: f32,
    /// 深度熄火（米）：浸深到此值推力归零，线性衰减到此（「水会影响载具的
    /// 速度等等各种的东西」——半浸半推力，全浸熄火）
    #[serde(default = "default_engine_fade_depth")]
    pub engine_fade_depth: f32,
    /// 河流流速矢量（m/s，水平推载具漂移）；海/积水为 0
    #[serde(default)]
    pub flow: [f32; 2],
    /// 淹没驾驶舱后的每秒伤害（裁决㊼：水面不到驾驶舱不掉血）
    #[serde(default = "default_drown_dps")]
    pub drown_dps: f32,
    /// 浮体随波漂移系数（SPEC-WATER-V2，2026-09-09；0 = 不随波）——散落件
    /// 沿风向的定常漂移倍率（客户端浮体系统消费，基速 0.35 m/s）
    #[serde(default = "default_wave_drift")]
    pub wave_drift: f32,
}
fn default_buoyancy() -> f32 {
    0.7
}
fn default_linear_drag() -> f32 {
    0.8
}
fn default_engine_fade_depth() -> f32 {
    1.2
}
/// 淹舱伤害默认 **0**（「水不杀车」铁律，SPEC-DESIGN-RULES §4.2 用户裁决
/// 2026-09-10）：淹没 = 熄火 + 失机动 + 卡在水里，不得直接造成 HP 伤害；
/// 数据面保留参数，mod 做酸湖/熔岩湖自行开（不写死、参数数据化）。
fn default_drown_dps() -> f32 {
    0.0
}
fn default_wave_drift() -> f32 {
    1.0
}
impl Default for WaterParams {
    fn default() -> Self {
        Self {
            buoyancy: default_buoyancy(),
            linear_drag: default_linear_drag(),
            engine_fade_depth: default_engine_fade_depth(),
            flow: [0.0; 2],
            drown_dps: default_drown_dps(),
            wave_drift: default_wave_drift(),
        }
    }
}

/// 一个水体：id 命名空间化（如 "vanilla.ocean"）；surface_y 水面世界高度；
/// region 覆盖形状；params 效应参数
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct WaterBodyDef {
    pub id: String,
    #[serde(default)]
    pub kind: WaterKind,
    pub surface_y: f32,
    #[serde(default)]
    pub region: WaterRegion,
    #[serde(default)]
    pub params: WaterParams,
}

impl WaterBodyDef {
    pub fn validate(&self) -> Result<(), String> {
        crate::lang::check_player_language("水体 id", &self.id)?;
        if !self.id.contains('.') {
            return Err(format!(
                "id 未命名空间化（须如 vanilla.ocean）: {:?}",
                self.id
            ));
        }
        if !self.surface_y.is_finite() {
            return Err(format!("水面高度非有限: {}", self.surface_y));
        }
        if !(0.0..=1.0).contains(&self.params.buoyancy) {
            return Err(format!("buoyancy 须在 0..=1: {}", self.params.buoyancy));
        }
        if !self.params.linear_drag.is_finite() || self.params.linear_drag < 0.0 {
            return Err(format!(
                "linear_drag 须为非负有限数: {}",
                self.params.linear_drag
            ));
        }
        if !self.params.engine_fade_depth.is_finite() || self.params.engine_fade_depth <= 0.0 {
            return Err(format!(
                "engine_fade_depth 须为正有限数: {}",
                self.params.engine_fade_depth
            ));
        }
        if !self.params.drown_dps.is_finite() || self.params.drown_dps < 0.0 {
            return Err(format!(
                "drown_dps 须为非负有限数: {}",
                self.params.drown_dps
            ));
        }
        if !self.params.flow.iter().all(|v| v.is_finite()) {
            return Err("flow 含非有限值".into());
        }
        if !self.params.wave_drift.is_finite() || self.params.wave_drift < 0.0 {
            return Err(format!(
                "wave_drift 须为非负有限数: {}",
                self.params.wave_drift
            ));
        }
        self.region.validate()
    }
}

/// 同一坐标多水体取**最上层**命中（surface_y 最高者——同一区域内的积水优先
/// 于下方的海；纯函数，server sim 与 app 采样同源）。
///
/// ⚠ 裁决 92（2026-10-16）：**地理水位线门控退役**。旧判据是「海是全球水位面，
/// 只认天然地表低于水面的低地」（防挖穿的矿坑凭空灌海），其输入是地形噪声场。
/// 地形整域退场后没有「天然地表」可问 ⇒ 海改由**数据面显式定义**：表里有 Sea
/// 且区域命中就生效。含义随之变化——`surface_y` 高于地面（常量 0）就是全域
/// 水世界，低于地面就是旱地（vanilla 的 -1.6 即旱地）。"洼地成湖 / 矿坑不灌海"
/// 这类地形派生语义随地形一起退场，水面不再由地表高度隐式决定。
pub fn water_at(bodies: &[WaterBodyDef], x: f32, z: f32) -> Option<&WaterBodyDef> {
    bodies
        .iter()
        .filter(|b| b.region.contains(x, z))
        .max_by(|a, b| {
            a.surface_y
                .partial_cmp(&b.surface_y)
                .unwrap_or(std::cmp::Ordering::Equal)
        })
}

/// 内置水体兜底（水表为空/缺文件时运行时回退）：vanilla 全球海——水面
/// 即 VANILLA_SEA_LEVEL，参数全缺省（浅海可趟，深水熄火+淹舱掉血）
pub fn builtin_water() -> Vec<WaterBodyDef> {
    vec![WaterBodyDef {
        id: "vanilla.ocean".into(),
        kind: WaterKind::Sea,
        surface_y: VANILLA_SEA_LEVEL,
        region: WaterRegion::Global,
        params: WaterParams::default(),
    }]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn region_contains_shapes() {
        assert!(WaterRegion::Global.contains(0.0, 0.0));
        let c = WaterRegion::Circle {
            x: 10.0,
            z: 0.0,
            radius: 3.0,
        };
        assert!(c.contains(13.0, 0.0), "圆边界内命中");
        assert!(!c.contains(13.1, 0.0), "圆外不命中");
        let r = WaterRegion::Rect {
            min: [-2.0, -2.0],
            max: [2.0, 2.0],
        };
        assert!(r.contains(0.0, 0.0) && r.contains(2.0, 2.0));
        assert!(!r.contains(2.1, 0.0));
        let p = WaterRegion::Polyline {
            points: vec![[0.0, 0.0], [10.0, 0.0]],
            width: 4.0,
        };
        assert!(p.contains(5.0, 1.5), "带宽折线内命中（半宽 2）");
        assert!(!p.contains(5.0, 2.5), "折线外不命中");
        assert!(p.contains(-1.0, 0.0), "端点延伸段命中（t 钳位）");
    }

    #[test]
    fn water_at_takes_uppermost_body() {
        let sea = builtin_water().remove(0);
        let puddle = WaterBodyDef {
            id: "vanilla.pond".into(),
            kind: WaterKind::Puddle,
            surface_y: 2.0,
            region: WaterRegion::Circle {
                x: 0.0,
                z: 0.0,
                radius: 5.0,
            },
            params: WaterParams::default(),
        };
        let bodies = vec![sea, puddle];
        // 积水在上，优先于下方的海（多水体取最上层，恒成立）
        assert_eq!(water_at(&bodies, 0.0, 0.0).unwrap().id, "vanilla.pond");
        // 积水域外只剩海
        assert_eq!(water_at(&bodies, 10.0, 0.0).unwrap().id, "vanilla.ocean");
        // 空表无命中
        assert!(water_at(&[], 0.0, 0.0).is_none());
    }

    /// 裁决 92（2026-10-16）之后的水面语义：**命中只看数据面**（类别 + 区域 +
    /// 水面高度），不再问天然地表。三条边界都得钉住——
    /// ① Sea 区域命中即生效（旱地/水世界的差别只剩 `surface_y` 与常量地面 0 的关系）；
    /// ② vanilla 缺省海仍低于地面（旱地，别一不小心把开局泡在水里）；
    /// ③ 多水体叠放仍取最上层（高架水渠压在海上时取渠）。
    #[test]
    fn water_hits_are_data_driven_not_geography_gated() {
        let sea = builtin_water().remove(0);
        let hit = water_at(std::slice::from_ref(&sea), 0.0, 0.0).expect("Sea 区域命中即生效");
        assert_eq!(hit.id, "vanilla.ocean");
        assert!(
            hit.surface_y < 0.0,
            "旱地语义：缺省海面必须低于常量地面 0，否则开局就泡在水里"
        );
        // 抬高到地面之上 = 水世界（同一条判据的反面，靠数据不靠地表）
        let mut flood = sea.clone();
        flood.surface_y = 1.5;
        assert!(water_at(std::slice::from_ref(&flood), 0.0, 0.0).is_some());
        // 积水上叠海：取最上层
        let aqueduct = WaterBodyDef {
            id: "mod.aqueduct".into(),
            kind: WaterKind::Puddle,
            surface_y: 1.0,
            region: WaterRegion::Global,
            params: WaterParams::default(),
        };
        assert_eq!(
            water_at(&[sea, aqueduct], 0.0, 0.0).unwrap().id,
            "mod.aqueduct",
            "高架水渠是合法局部水体"
        );
    }

    /// serde 全缺省（mod 兼容锚）：只写必填字段也能解析，参数回落缺省
    #[test]
    fn water_body_serde_defaults() {
        #[derive(serde::Serialize)]
        struct Minimal<'a> {
            id: &'a str,
            surface_y: f32,
        }
        let text = ron::ser::to_string(&Minimal {
            id: "mod.lake",
            surface_y: -2.0,
        })
        .unwrap();
        let def: WaterBodyDef = ron::from_str(&text).unwrap();
        assert_eq!(def.kind, WaterKind::Sea, "kind 缺省 = Sea");
        assert_eq!(def.region, WaterRegion::Global);
        assert!((def.params.buoyancy - 0.7).abs() < 1e-5);
        assert_eq!(def.params.flow, [0.0, 0.0]);
        assert!(def.validate().is_ok());
    }

    #[test]
    fn water_body_validate_gates_bad_params() {
        let ok = builtin_water().remove(0);
        assert!(ok.validate().is_ok());
        let mut bad = ok.clone();
        bad.id = "ocean".into();
        assert!(bad.validate().is_err(), "未命名空间化应被拒");
        bad = ok.clone();
        bad.params.buoyancy = 1.5;
        assert!(bad.validate().is_err(), "浮力越界应被拒");
        bad = ok.clone();
        bad.params.engine_fade_depth = 0.0;
        assert!(bad.validate().is_err(), "零熄火深度应被拒");
        bad = ok.clone();
        bad.region = WaterRegion::Circle {
            x: 0.0,
            z: 0.0,
            radius: -1.0,
        };
        assert!(bad.validate().is_err(), "负半径应被拒");
        bad = ok.clone();
        bad.region = WaterRegion::Polyline {
            points: vec![[0.0, 0.0]],
            width: 2.0,
        };
        assert!(bad.validate().is_err(), "单点折线应被拒");
    }

    #[test]
    fn builtin_sea_level_is_playable() {
        let sea = builtin_water().remove(0);
        assert!(
            sea.surface_y < -0.5,
            "水面太高会淹出生点: {}",
            sea.surface_y
        );
        assert!(sea.surface_y > -9.0, "水面低于虚空底板: {}", sea.surface_y);
    }
}
