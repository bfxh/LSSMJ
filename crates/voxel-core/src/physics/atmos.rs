//! 物理量纲与大气数据面（SPEC-PHYSICS-ENGINE §3，2026-09-09）：**力/重量/
//! 质量换算的常量单一真源**——重力、空气阻力、地面摩擦、风场全在此。
//! 全参数 serde 缺省：缺省值 = 现役手感（重力 9.81 等），旧档/无文件行为不变。
//! 双端同演：服务端 sim 与客户端表现层消费同一份 [`PhysicsDef`]；风矢量按
//! 时间解析求值（无随机）——确定性、可复算。

use serde::{Deserialize, Serialize};

/// 物理量纲总表：重力 + 空气 + 地面 + 风（mod 只写差异字段）
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PhysicsDef {
    /// 重力加速度（m/s²）——悬挂轮载荷、浮力抵消、驱动推力换算的唯一出处
    #[serde(default = "default_gravity")]
    pub gravity: f32,
    #[serde(default)]
    pub air: AirDef,
    #[serde(default)]
    pub ground: GroundDef,
    /// 降雨（SPEC-PHYSICS-ENGINE §5 P1）：强度随慢周期正弦起伏（确定性）
    #[serde(default)]
    pub rain: RainDef,
    /// 打湿效应：湿度 → 地面摩擦衰减（打滑）
    #[serde(default)]
    pub wet: WetDef,
    #[serde(default)]
    pub wind: WindDef,
}

fn default_gravity() -> f32 {
    9.81
}

impl Default for PhysicsDef {
    fn default() -> Self {
        Self {
            gravity: default_gravity(),
            air: AirDef::default(),
            ground: GroundDef::default(),
            rain: RainDef::default(),
            wet: WetDef::default(),
            wind: WindDef::default(),
        }
    }
}

/// 降雨（P1）：强度 = 峰值 × (0.5 + 0.5·sin(2πt/period))——慢周期起伏，
/// 确定性（无随机），双端按同一时间基准同演
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RainDef {
    /// 峰值降雨强度（0..=1；0 = 不下雨 = 旧行为）
    #[serde(default)]
    pub intensity: f32,
    /// 降雨周期（秒；<=0 视为 240s）
    #[serde(default = "default_rain_period")]
    pub period: f32,
    /// 打湿速率（1/s）：雨淋时湿度上升的时间常数倒数
    #[serde(default = "default_wet_rate")]
    pub wet_rate: f32,
    /// 干燥速率（1/s）：无雨时湿度衰减
    #[serde(default = "default_dry_rate")]
    pub dry_rate: f32,
}

fn default_rain_period() -> f32 {
    240.0
}
fn default_wet_rate() -> f32 {
    0.02
}
fn default_dry_rate() -> f32 {
    0.01
}

impl Default for RainDef {
    fn default() -> Self {
        Self {
            intensity: 0.0,
            period: default_rain_period(),
            wet_rate: default_wet_rate(),
            dry_rate: default_dry_rate(),
        }
    }
}

impl RainDef {
    /// 某时刻的降雨强度（0..=1）
    pub fn intensity_at(&self, t: f32) -> f32 {
        let a = self.intensity.clamp(0.0, 1.0);
        if a == 0.0 {
            return 0.0;
        }
        a * (0.5 + 0.5 * (std::f32::consts::TAU * t / self.period.max(1.0)).sin())
    }

    /// 某时刻的湿度（0..=1）——一阶滞后 `dw/dt = wet_rate·r(t) − dry_rate·w`
    /// 对正弦降雨的**稳态解析解**（无状态、双端同值）：
    /// 均值 `wet_rate·A/(2k)`，振幅 `(wet_rate·A/2)/√(k²+ω²)`，相位 `φ=atan(ω/k)`
    pub fn wetness_at(&self, t: f32) -> f32 {
        let a = self.intensity.clamp(0.0, 1.0);
        if a == 0.0 {
            return 0.0;
        }
        let k = self.dry_rate.max(1e-3);
        let wr = self.wet_rate.max(0.0);
        let omega = std::f32::consts::TAU / self.period.max(1.0);
        let phi = (omega / k).atan();
        let mean = wr * a / (2.0 * k);
        let amp = (wr * a / 2.0) / (k * k + omega * omega).sqrt();
        (mean + amp * (omega * t - phi).sin()).clamp(0.0, 1.0)
    }
}

/// 打湿效应（P1）：湿度 → 地面摩擦/制动衰减
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct WetDef {
    /// 全湿时的摩擦标度（1.0 = 不打滑；0.5 = 刹车距离翻倍）
    #[serde(default = "default_wet_friction")]
    pub friction_scale: f32,
}

fn default_wet_friction() -> f32 {
    0.6
}

impl Default for WetDef {
    fn default() -> Self {
        Self {
            friction_scale: default_wet_friction(),
        }
    }
}

impl PhysicsDef {
    /// 有效地面摩擦标度（1 = 干地）：`1 − 湿度 × (1 − wet.friction_scale)`
    pub fn friction_scale_at(&self, t: f32) -> f32 {
        let w = self.rain.wetness_at(t);
        (1.0 - w * (1.0 - self.wet.friction_scale.clamp(0.0, 1.0))).clamp(0.0, 1.0)
    }
}

impl PhysicsDef {
    /// 解析 RON 文本（去 BOM；空文本 = 缺省）——路径解析留给调用方
    pub fn from_ron(text: &str) -> Result<Self, String> {
        let t = text.trim_start_matches('\u{feff}');
        if t.trim().is_empty() {
            return Ok(Self::default());
        }
        ron::from_str(t).map_err(|e| e.to_string())
    }

    /// 重量（N）= 质量 × 重力——所有"按车重分担"的力都走这里
    pub fn weight(&self, mass: f32) -> f32 {
        mass * self.gravity
    }
}

/// 空气介质（非水环境的阻力/气动）
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AirDef {
    /// 线性空气阻力（1/s）：速度逐 tick 衰减比例
    #[serde(default = "default_air_linear")]
    pub linear_drag: f32,
    /// 二次阻力系数（1/m）：阻力 = k·|v|·v（高速时主导）
    #[serde(default)]
    pub quadratic_drag: f32,
}

fn default_air_linear() -> f32 {
    0.02
}

impl Default for AirDef {
    fn default() -> Self {
        Self {
            linear_drag: default_air_linear(),
            quadratic_drag: 0.0,
        }
    }
}

/// 地面介质（轮胎/滑行阻力）
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct GroundDef {
    /// 地面摩擦标度（1.0 = 现役手感；0 = 冰面）
    #[serde(default = "default_friction")]
    pub friction: f32,
    /// 滚动阻力（m/s²，无油门时的自然减速）
    #[serde(default)]
    pub rolling_resistance: f32,
}

fn default_friction() -> f32 {
    1.0
}

impl Default for GroundDef {
    fn default() -> Self {
        Self {
            friction: default_friction(),
            rolling_resistance: 0.0,
        }
    }
}

/// 风场：定常风 + 正弦阵风（确定性——按时间解析求值，双端同演）
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct WindDef {
    /// 风向（度）：0 = +X（俯视顺时针）
    #[serde(default)]
    pub dir_deg: f32,
    /// 定常风速（m/s）
    #[serde(default)]
    pub speed: f32,
    /// 阵风幅度（m/s；0 = 无阵风）
    #[serde(default)]
    pub gust_amp: f32,
    /// 阵风周期（秒；<=0 视为 10s）
    #[serde(default = "default_gust_period")]
    pub gust_period: f32,
    /// 载具风推系数（1/s）：相对风速二次形态的强度旋钮
    /// （加速度 = push_k × |v_rel|，风暴时自动放大——数据化手感）
    #[serde(default = "default_push_k")]
    pub push_k: f32,
}

fn default_gust_period() -> f32 {
    10.0
}
fn default_push_k() -> f32 {
    0.03
}

impl Default for WindDef {
    fn default() -> Self {
        Self {
            dir_deg: 0.0,
            speed: 0.0,
            gust_amp: 0.0,
            gust_period: default_gust_period(),
            push_k: default_push_k(),
        }
    }
}

impl WindDef {
    /// 某时刻的风矢量（水平，m/s）：定常 + 正弦阵风；确定性（无随机）。
    /// 阵风相位由调用方的时间基准给（服务端 = tick·dt，客户端 = elapsed）
    pub fn velocity_at(&self, t: f32) -> [f32; 2] {
        let gust = if self.gust_amp != 0.0 {
            self.gust_amp * (std::f32::consts::TAU * t / self.gust_period.max(1.0)).sin()
        } else {
            0.0
        };
        let sp = (self.speed + gust).max(0.0);
        let a = self.dir_deg.to_radians();
        [sp * a.cos(), sp * a.sin()]
    }

    /// 是否有风（0 风 = 一切风相关代码走旧路径，零行为变化）
    pub fn is_calm(&self) -> bool {
        self.speed == 0.0 && self.gust_amp == 0.0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn calm_wind_is_zero_and_flagged() {
        let w = WindDef::default();
        assert!(w.is_calm());
        assert_eq!(w.velocity_at(0.0), [0.0, 0.0]);
        assert_eq!(w.velocity_at(12.34), [0.0, 0.0]);
    }

    #[test]
    fn wind_vector_follows_direction() {
        let w = WindDef {
            dir_deg: 90.0,
            speed: 4.0,
            gust_amp: 0.0,
            ..Default::default()
        };
        let v = w.velocity_at(0.0);
        assert!(v[0].abs() < 1e-5, "+90° 应纯 +Z: {v:?}");
        assert!((v[1] - 4.0).abs() < 1e-5);
    }

    /// 阵风是确定性的周期函数：同 t 同值；半周期后反向
    #[test]
    fn gust_is_deterministic_and_periodic() {
        let w = WindDef {
            dir_deg: 0.0,
            speed: 5.0,
            gust_amp: 2.0,
            gust_period: 10.0,
            ..Default::default()
        };
        assert_eq!(w.velocity_at(1.5), w.velocity_at(1.5), "同 t 必须同值");
        let quarter = w.velocity_at(2.5)[0]; // sin(π/2)=1 → 7
        let three_q = w.velocity_at(7.5)[0]; // sin(3π/2)=-1 → 3
        assert!((quarter - 7.0).abs() < 1e-3, "{quarter}");
        assert!((three_q - 3.0).abs() < 1e-3, "{three_q}");
    }

    /// 量纲缺省 = 现役手感：重力 9.81、重量 = 质量 × g
    #[test]
    fn physics_def_defaults_match_live_feel() {
        let p = PhysicsDef::default();
        assert!((p.gravity - 9.81).abs() < 1e-6);
        assert!((p.weight(10.0) - 98.1).abs() < 1e-3);
        assert!((p.air.linear_drag - 0.02).abs() < 1e-6);
        assert!((p.ground.friction - 1.0).abs() < 1e-6);
    }

    /// 降雨/打湿：0 雨 = 0 湿度 = 干地摩擦（旧行为）；有雨时湿度上升、
    /// 摩擦下降；同 t 同值（确定性）
    #[test]
    fn rain_wetness_is_deterministic_and_scales_friction() {
        let dry = PhysicsDef::default();
        assert_eq!(dry.rain.wetness_at(100.0), 0.0);
        assert!((dry.friction_scale_at(100.0) - 1.0).abs() < 1e-6);

        let mut wet = PhysicsDef::default();
        wet.rain.intensity = 1.0;
        wet.rain.period = 240.0;
        wet.rain.wet_rate = 0.05;
        wet.rain.dry_rate = 0.02;
        wet.wet.friction_scale = 0.5;
        assert_eq!(wet.rain.wetness_at(37.5), wet.rain.wetness_at(37.5));
        // 雨峰处湿度接近上界（A/2k = 25 → 夹取 1），摩擦压到 0.5 附近
        let peak = wet.rain.wetness_at(60.0);
        assert!(peak > 0.5, "雨峰湿度应过半: {peak}");
        assert!(wet.friction_scale_at(60.0) < 0.8, "湿地摩擦应下降");
        // 谷处（t=180s 正弦为 0）湿度仍受一阶滞后抬着，但不高于峰值
        let valley = wet.rain.wetness_at(180.0);
        assert!(valley <= peak);
    }
}
