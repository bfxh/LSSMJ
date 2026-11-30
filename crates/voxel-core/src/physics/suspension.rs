//! 悬挂弹簧模型（P1c 自 app `vehicle_physics.rs` 迁入——常数单源铁律：
//! 客户端表现与权威求解器必须同式同值，否则"看着一回事开着两回事"）。
//!
//! 语义：悬挂力作用在**轮中心**（格中心 = 模型几何中心），射线自轮中心向下
//! 探测；静止轮底贴地时射线距地 = 轮半径，此处弹簧恰好支撑该轮（既不埋地
//! 也不悬空，接触求解器与弹簧不打架）。力全有界——任何质量/冲击下不弹飞、
//! 不穿地（见各常数注释的实机案由）。

/// 悬挂压缩比（**公式唯一落点**）：射线从轮中心向下打到地面的距离 `toi` → 压缩比。
/// 三处消费：app 悬挂射线（`vehicle/wheels.rs`，含冻结/接触判定）、客户端 Rapier 桥
/// （`physics_bridge.rs`）、服务端权威 solver（`solver/vehicles.rs`）。
/// AUDIT-V2 P1-1：此前 app 那份带 `clamp`、两个 Rapier 世界各写一份且不带，
/// 换后端时同一个悬挂会在三处各自漂移——新后端只许调用本函数。
#[inline]
pub fn compression(toi: f32) -> f32 {
    (1.0 - toi / MAX_SUSPENSION_DISTANCE).clamp(0.0, 1.0)
}

/// 阻尼系数（N·s/m 量纲上的斜率项，与 `DAMPING_SAG` 共同封顶）
pub const DAMPING_RATE: f32 = 150.0;
/// 悬挂射线最大探测距离（米）
pub const MAX_SUSPENSION_DISTANCE: f32 = 1.6;
/// 轮半径：**大于格半宽 0.5**——轮子必须是唯一触地点，车体格底（−0.5）高于
/// 轮底（−0.65）车才能"站"在轮上（旧 0.374 时车跪在车身格底上滑行）
pub const WHEEL_RADIUS: f32 = 0.65;
/// 静止压缩比 = 1 − 轮半径/最大探测距离：弹簧恰支撑该轮
pub const REST_COMPRESSION: f32 = 1.0 - WHEEL_RADIUS / MAX_SUSPENSION_DISTANCE;
/// 轮宽（碰撞圆柱总宽）：外扩半格后覆盖轮胎格片的可见侧面（P4 实锤——侧面
/// 留无碰撞区时他车/障碍会视觉穿进轮胎）。仍 ⊆ 整体网格（0.66 < 1.0）
pub const WHEEL_WIDTH: f32 = 0.66;
/// 阻尼力上界（×每轮分担车重）：旧实现 clamp ±900N 绝对值，轻车过坎时单轮
/// 900N = 5.6g 直接弹飞；按车重归一后阻尼贡献恒有界
pub const DAMPING_SAG: f32 = 2.0;
/// 硬限位行程：压缩超过 REST + 剩余行程 70%（compression 0.78）后刚度递增
/// （软弹簧被压穿 = 轮子视觉入地）
pub const LIMIT_TRAVEL: f32 = 0.78;
pub const LIMIT_GAIN: f32 = 8.0;
/// 单轮悬挂总力上限（×每轮分担车重）：3w = 静止支撑 1w + 2g 缓冲，
/// 够接住落地又不发射（旧叠加满 ≈ 11.7w = 跳坡落地整车弹飞）
pub const MAX_FORCE_FACTOR: f32 = 3.0;

/// 悬挂解算结果（诊断/视觉上收共用）
#[derive(Debug, Clone, Copy, Default)]
pub struct SuspensionResult {
    pub force: f32,
    pub compression: f32,
    pub damping: f32,
}

/// 计算弹簧与阻尼稳定力；负的垂直速度代表压缩，会增加支撑力。
/// 弹簧刚度按每轮分担的车重自适应：静止压缩 [`REST_COMPRESSION`] 时恰好
/// 支撑该轮。力全有界：spring ≤ weight/REST，damping ≤ DAMPING_SAG×weight，
/// 限位 ≤ LIMIT_GAIN×weight，**总力 ≤ MAX_FORCE_FACTOR×weight**。
pub fn suspension_response(
    compression: f32,
    vertical_speed: f32,
    per_wheel_weight: f32,
) -> SuspensionResult {
    // NaN/Inf 防线：任何非有限输入退化为零力——Transform 一旦 NaN 整个物理
    // 世界连锁失控（compound 质心同款先例），力系统必须自己保证有限
    if !compression.is_finite() || !vertical_speed.is_finite() || !per_wheel_weight.is_finite() {
        return SuspensionResult::default();
    }
    let compression = compression.clamp(0.0, 1.0);
    let w = per_wheel_weight.max(0.0);
    let spring = (w / REST_COMPRESSION) * compression;
    let damping = (-vertical_speed * DAMPING_RATE).clamp(-DAMPING_SAG * w, DAMPING_SAG * w);
    // 硬限位：行程末端刚度递增（progressive bump stop）
    let over = ((compression - LIMIT_TRAVEL) / (1.0 - LIMIT_TRAVEL)).clamp(0.0, 1.0);
    let limit = over * LIMIT_GAIN * w;
    // 总力封顶：分量各自有界但叠加可达 ~11.7w，落地瞬间整车被弹射
    let force = (spring + damping + limit)
        .max(0.0)
        .min(MAX_FORCE_FACTOR * w);
    SuspensionResult {
        compression,
        damping,
        force,
    }
}

/// 只取支撑力（客户端力系统与权威求解器共用入口）
pub fn suspension_force(compression: f32, vertical_speed: f32, per_wheel_weight: f32) -> f32 {
    suspension_response(compression, vertical_speed, per_wheel_weight).force
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 静止平衡：compression = REST 时弹簧力恰等于该轮分担车重
    #[test]
    fn rest_compression_supports_exactly_one_wheel_weight() {
        let w = 400.0;
        let f = suspension_force(REST_COMPRESSION, 0.0, w);
        assert!((f - w).abs() < 1e-3, "静止压缩应恰支撑车重: {f} vs {w}");
    }

    /// 力恒有界：深压缩 + 大速度也不超过 MAX_FORCE_FACTOR × 车重
    #[test]
    fn force_is_bounded_by_max_factor() {
        let w = 400.0;
        let f = suspension_force(1.0, -50.0, w);
        assert!(f <= MAX_FORCE_FACTOR * w + 1e-3, "力上界: {f}");
        let f2 = suspension_force(f32::NAN, 0.0, w);
        assert_eq!(f2, 0.0, "非有限输入零力");
    }
}
