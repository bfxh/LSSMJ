//! 驱动数据 [`DriveDef`] 与减伤数据 [`ArmorDef`]：mod 作者填数据即可，
//! 不改物理代码（阶段14 裁决㉚ / 阶段16 写死度第三批）。

use serde::{Deserialize, Serialize};

/// 驱动数据（阶段14，裁决㉚）：模块对载具推进/速度包络的贡献。
/// 数据化取代「轮数公式」写死——引擎/推进器类模块带 drive 数据即可驱动载具，
/// 不再依赖轮模块存在。mod 作者扩展新推进方式只需填数据，无需改物理代码。
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct DriveDef {
    /// 推进加速度（g 倍率，与 core::physics::DRIVE_ACCEL_G 同纲）：
    /// 总推力 = thrust_g × 9.81 × 整车质量（质量守恒，重车同加速度）。
    /// 显式推进器**不依赖触地**（悬浮/喷气语义；平面 sim ≠ 飞行，仍贴地）。
    #[serde(default)]
    pub thrust_g: f32,
    /// 速度上限贡献（m/s）：与轮式包络公式（2.5 + (轮数-1)×0.4）**求和叠加**。
    #[serde(default)]
    pub speed: f32,
}

impl DriveDef {
    pub fn validate(&self) -> Result<(), String> {
        if !self.thrust_g.is_finite() || !(0.0..=10.0).contains(&self.thrust_g) {
            return Err(format!("drive.thrust_g 须在 0..=10: {}", self.thrust_g));
        }
        if !self.speed.is_finite() || !(0.0..=100.0).contains(&self.speed) {
            return Err(format!("drive.speed 须在 0..=100: {}", self.speed));
        }
        Ok(())
    }
}

/// 伤害规则数据（阶段16，mod 化写死度第三批）：该模块受到模块伤害时的
/// 减免乘数。旧数据缺省 None——全额受伤，行为零变化（向后兼容）。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ArmorDef {
    /// 受伤乘数 0..=1：1.0=全额，0.25=只受 25%（重甲），0.0=完全免疫。
    /// 对一切模块伤害来源生效（碰撞/脚本/未来武器）；连接伤害不适用
    /// ——边强度本身已是挂点数据（MountPoint.strength）。
    #[serde(default)]
    pub resist: f32,
}

impl ArmorDef {
    pub fn validate(&self) -> Result<(), String> {
        if !self.resist.is_finite() || !(0.0..=1.0).contains(&self.resist) {
            return Err(format!("armor.resist 须在 0..=1: {}", self.resist));
        }
        Ok(())
    }
}
