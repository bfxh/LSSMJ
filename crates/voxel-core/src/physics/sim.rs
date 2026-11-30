//! 载具权威参考真值模拟器（原 physics.rs 主体拆出）：常量与公式与 app
//! `vehicle_physics.rs` / `vehicle.rs` 同源（单一事实复制点，见父模块文档）；
//! 步进/水域/坡度门/纠偏语义的完整注释随实现保留。

use crate::assembly::VehicleId;

/// 重力加速度（与 avian Gravity、app DRIVE_GRAVITY 同值）
pub const SIM_GRAVITY: f32 = 9.81;
/// 驱动加速度（g 的倍数，与质量无关——与 app DRIVE_ACCEL_G 同源）
pub const DRIVE_ACCEL_G: f32 = 0.9;
/// 手刹减速度（m/s²，与 app BRAKE_DECEL 同源）
pub const BRAKE_DECEL: f32 = 6.0;
/// 滑行阻力减速度（m/s²，与 app COAST_DECEL 同源）
pub const COAST_DECEL: f32 = 0.4;
/// 滑行死区（m/s，与 app COAST_DEADZONE 同源）
pub const COAST_DEADZONE: f32 = 0.05;
/// 转向角速度上限（rad/s，与 app vehicle.rs TURN_RATE 同源）
pub const TURN_RATE: f32 = 2.0;
/// yaw 速率趋近混合率（1/s，与 app 指数趋近同源）
pub const TURN_BLEND_RATE: f32 = 8.0;
/// 车底离地间隙 = 轮半径（与 app WHEEL_RADIUS 同源）
pub const RIDE_HEIGHT: f32 = 0.65;
/// 纠偏阈值：水平距离（m）——超过即判定客户端位姿与参考真值分歧
pub const SNAP_DIST: f32 = 8.0;
/// 纠偏阈值：垂直差（m）——飞天/穿地判定
pub const SNAP_HEIGHT: f32 = 5.0;
/// 纠偏阈值：朝向差（rad，90°）
pub const SNAP_YAW: f32 = std::f32::consts::FRAC_PI_2;

/// 速度上限随轮数（与 app vehicle.rs 同源公式）
pub fn max_speed_for(wheel_count: usize) -> f32 {
    2.5 + (wheel_count as f32 - 1.0).max(0.0) * 0.4
}

/// 仅 yaw 的朝向四元数 (x, y, z, w)。yaw=0 朝 -Z（bevy 前向约定），+yaw 左转
pub fn yaw_to_quat(yaw: f32) -> [f32; 4] {
    [0.0, (yaw * 0.5).sin(), 0.0, (yaw * 0.5).cos()]
}

/// 从四元数取 yaw（假设为纯 yaw 旋转；带滚转的帧取其水平朝向投影）
pub fn yaw_from_quat(q: [f32; 4]) -> f32 {
    2.0 * q[1].atan2(q[3])
}

/// 一台载具的权威参考真值状态（服务端独占持有，固定步长积分）。
#[derive(Debug, Clone, PartialEq)]
pub struct VehicleSim {
    pub vehicle: VehicleId,
    /// 车体参考点 = 模块 AABB 中心（与 core `vehicle_center` 同基准）
    pub position: [f32; 3],
    /// 水平朝向角（rad，yaw=0 朝 -Z，+左转）
    pub yaw: f32,
    pub velocity: [f32; 3],
    pub yaw_rate: f32,
    /// 整车质量（Σ 模块质量，驱动力的质量无关性使然——仅记录）
    pub mass: f32,
    /// 轮模块数（速度上限/转向包络的形状参数）
    pub wheel_count: usize,
    /// 半高（模块 AABB 纵向半径，落地贴合用）
    pub half_height: f32,
    /// 显式推进源合计（阶段14，Σ def.drive.thrust_g；0 = 纯轮式，行为与旧版一致）
    pub drive_thrust_g: f32,
    /// 显式推进源速度包络贡献（Σ def.drive.speed，与轮式公式求和叠加）
    pub drive_speed: f32,
    /// 推力缩放（批次4 水域）：深度熄火按浸深线性衰减（1 = 干地，0 = 全浸
    /// 熄火）；调用方逐 tick 经 apply_water 注入，缺省 1 = 无水不变
    pub thrust_scale: f32,
    /// 行驶坡度上限 tan（批次3，自模式 max_climb_deg 换算；默认 45° = 1.0）
    pub max_climb_tan: f32,
    /// 行驶方向地面坡度 tan（批次3，调用方逐 tick 前视 1m 采样注入；
    /// 0 = 平地，缺省时行为与旧版完全一致——金样/基线不受影响）
    pub ground_slope: f32,
    /// 打湿摩擦标度（SPEC-PHYSICS-ENGINE §5 P1，2026-09-09）：1 = 干地，
    /// <1 = 打滑（刹车/滑行阻力按此缩放）。调用方逐 tick 注入；缺省 1 =
    /// 行为与旧版完全一致
    pub wet_scale: f32,
    /// 触地门覆盖（P1c，2026-09-09）：Some 时取代解析触地判定——Rapier 端口
    /// 的接地由轮心射线悬挂给出（物理接地），解析式在悬挂骑高下会误判悬空。
    /// 缺省 None = 现役解析判定（金样/基线不受影响）
    pub grounded_override: Option<bool>,
}

impl VehicleSim {
    pub fn new(
        vehicle: VehicleId,
        position: [f32; 3],
        yaw: f32,
        mass: f32,
        wheel_count: usize,
        half_height: f32,
    ) -> Self {
        Self {
            vehicle,
            position,
            yaw,
            velocity: [0.0; 3],
            yaw_rate: 0.0,
            mass,
            wheel_count,
            half_height,
            // 驱动数据默认零 = 纯轮式语义（server 按注册表数据直接赋值）
            drive_thrust_g: 0.0,
            drive_speed: 0.0,
            thrust_scale: 1.0,
            // 坡度域缺省 = 平地无门（server 每 tick 按模式注入）
            max_climb_tan: 1.0,
            ground_slope: 0.0,
            // 打湿摩擦标度（SPEC-PHYSICS-ENGINE §5 P1）：1 = 干地；server 每
            // tick 按数据面湿度注入（0 雨 = 恒 1 = 旧行为）
            wet_scale: 1.0,
            // 触地门覆盖（P1c）：None = 解析判定（现役/金样语义）
            grounded_override: None,
        }
    }

    pub fn max_speed(&self) -> f32 {
        max_speed_for(self.wheel_count) + self.drive_speed
    }

    /// 单步积分（固定 dt；server 30 tps）。`input = (throttle, steer, brake)`
    /// 与协议 `SetDriveInput` 载荷同形；`ground_y` = 车底参考的世界地形高度。
    ///
    /// 语义：触地才驱动/转向；重力恒在；落地钳制不反弹（底面贴地）；
    /// 刹车 6 m/s²、滑行 0.4 m/s²（0.05 死区）；侧向速度强衰减（参考车
    /// 不漂移）；yaw 速率指数趋近目标（速度比例，与客户端同式）。
    pub fn step(&mut self, dt: f32, input: (f32, f32, bool), ground_y: f32) {
        let (throttle, steer, brake) = input;
        let fwd = [-self.yaw.sin(), 0.0, -self.yaw.cos()];
        let right = [-fwd[2], 0.0, fwd[0]];
        // 触地判定：P1c 起可由调用方覆盖（Rapier 端口的物理接地）；缺省解析式
        let on_ground = self
            .grounded_override
            .unwrap_or(self.position[1] - self.half_height <= ground_y + 0.05);
        let mut v = self.velocity;

        // 垂直：重力 + 落地钳制（穿透回弹到地面，向上速度保留）
        v[1] -= SIM_GRAVITY * dt;
        if self.position[1] + v[1] * dt <= ground_y + self.half_height {
            self.position[1] = ground_y + self.half_height;
            if v[1] < 0.0 {
                v[1] = 0.0;
            }
        } else {
            self.position[1] += v[1] * dt;
        }

        let fwd_speed = v[0] * fwd[0] + v[2] * fwd[2];
        // 坡度重力/牵引模型（2026-09-10，用户：爬坡没有重力、没有重心）：
        // 坡度 tanθ 分解为 sin/cos，两个物理量接管旧「线性衰减 + 固定下滑」：
        // ① **牵引上限** = μ·g·cosθ（μ = max_climb_tan，缺省 tan45° = 1）——
        //    法向力随坡度下降，轮推力被它压住（重心的等效体现：坡越陡越吃不住）；
        // ② **重力沿坡分量** = g·sinθ，恒作用（松油门照滑，上坡恒减速）。
        // 由此 max_climb_deg 获得物理含义：θ = max_climb_deg 处净推力恰好归零
        // （45° 缺省 = 临界），更陡则净下滑——"爬高楼"不再可能（后期陀螺仪
        // 模块可经数据面提高 μ 或另加稳定力）。
        // 平地 sin=0/cos=1 → 与旧版逐位一致（金样安全锚）；显式推进器
        // （悬浮/喷气）不受牵引上限压制（推力矢量自身，见下方合成）。
        let t = self.ground_slope;
        let inv = 1.0 / (1.0 + t * t).sqrt();
        let (sin_t, cos_t) = (t * inv, inv);
        let wheel_thrust_g = if on_ground && self.wheel_count > 0 {
            DRIVE_ACCEL_G.min(self.max_climb_tan.max(0.0) * cos_t)
        } else {
            0.0
        };
        let thrust_g = (wheel_thrust_g + self.drive_thrust_g) * self.thrust_scale.clamp(0.0, 1.0);
        // 驱动：推进源存在 + 速度包络内（与客户端同式：超上限不再加速）
        if thrust_g > 0.0 && throttle != 0.0 {
            let cap_ok = if throttle > 0.0 {
                fwd_speed < self.max_speed()
            } else {
                fwd_speed > -self.max_speed()
            };
            if cap_ok {
                let a = thrust_g * SIM_GRAVITY * throttle;
                v[0] += fwd[0] * a * dt;
                v[2] += fwd[2] * a * dt;
                // 事后钳制：离散步长会过冲上限（单步 Δv≈0.29），钳回包络
                let fs2 = v[0] * fwd[0] + v[2] * fwd[2];
                let cap = self.max_speed();
                let over = if throttle > 0.0 {
                    (fs2 - cap).max(0.0)
                } else {
                    (fs2 + cap).min(0.0)
                };
                v[0] -= fwd[0] * over;
                v[2] -= fwd[2] * over;
            }
        }
        // 重力沿坡分量（恒作用，与油门无关）：坡度沿 fwd 采样为正 = 前方上坡，
        // 沿 fwd 方向的重力分量向后 → 减速；下坡（负）则加速。仅触地有效
        if on_ground && sin_t != 0.0 {
            let g_along = SIM_GRAVITY * sin_t * dt;
            v[0] -= fwd[0] * g_along;
            v[2] -= fwd[2] * g_along;
        }
        // 刹车 / 滑行阻力（水平面，与速度反向）。全域施加：旧 COAST_DEADZONE
        // 门槛在死区下完全不减速——死区迟滞（衰减到 0.05 → 停止减速 → 坡道
        // 微重力重建速度 → 爬出死区 → 再衰减）= 停车蠕行不止（2 分钟滑 15m
        // 实锤）。dv.min(hspeed) 保证单步永不反向（静止不抖）；死区改职
        // 「静停线」：无油门时低于它整段清零
        let hspeed = (v[0] * v[0] + v[2] * v[2]).sqrt();
        if hspeed > 1e-4 {
            let decel = (if brake { BRAKE_DECEL } else { COAST_DECEL }) * self.wet_scale;
            let dv = (decel * dt).min(hspeed);
            v[0] -= v[0] / hspeed * dv;
            v[2] -= v[2] / hspeed * dv;
            let rest = (v[0] * v[0] + v[2] * v[2]).sqrt();
            if rest <= COAST_DEADZONE && throttle == 0.0 {
                v[0] = 0.0;
                v[2] = 0.0;
            }
        }
        // 侧向抑制：参考车不漂移（每步强衰减横向分量）
        let lat = v[0] * right[0] + v[2] * right[2];
        let damp = (dt * 10.0).min(1.0);
        v[0] -= right[0] * lat * damp;
        v[2] -= right[2] * lat * damp;

        // 转向：速度比例 yaw 速率，指数趋近；无输入硬零（与客户端同式）。
        // 带显式推进源的车（悬浮/喷气）离地也可转向（推力矢量自身可产生力矩）
        let target_rate = if steer != 0.0 && (on_ground || self.drive_thrust_g > 0.0) {
            steer * TURN_RATE * (fwd_speed / 2.0).clamp(-1.0, 1.0)
        } else {
            0.0
        };
        let blend = 1.0 - (-TURN_BLEND_RATE * dt).exp();
        self.yaw_rate += (target_rate - self.yaw_rate) * blend;

        self.position[0] += v[0] * dt;
        self.position[2] += v[2] * dt;
        self.yaw += self.yaw_rate * dt;
        // 归一到 (-π, π]，防长跑累积 + atan2 域外
        if self.yaw > std::f32::consts::PI {
            self.yaw -= std::f32::consts::TAU;
        } else if self.yaw <= -std::f32::consts::PI {
            self.yaw += std::f32::consts::TAU;
        }
        self.velocity = v;
    }

    /// 水域效应（批次4，裁决㊻；在 step() **之前**调用——本 tick 算出的
    /// thrust_scale 供 step 的推力消费）。浸深 = 水面 − 车体底面；四效应：
    /// ①深度熄火：thrust_scale 随浸深线性衰减到 0；②浮力：按浸没比例
    /// （底面入水→全浸）抵消重力；③线性阻力：水平+垂直速度逐 tick 衰减；
    /// ④水流漂移：position 直接加 flow·dt（河道推载具，非速度增量——
    /// 出水即停，不残留流速）。出水（depth≤0）复位 thrust_scale = 1
    pub fn apply_water(&mut self, surface_y: f32, water: &crate::water::WaterParams, dt: f32) {
        let bottom = self.position[1] - self.half_height;
        let depth = surface_y - bottom;
        if depth <= 0.0 {
            self.thrust_scale = 1.0;
            return;
        }
        // ①深度熄火：底面入水开始衰减，浸深达 engine_fade_depth 归零
        self.thrust_scale = (1.0 - depth / water.engine_fade_depth.max(1e-3)).clamp(0.0, 1.0);
        // ②浮力：浸没比例（半高 2×half_height 全浸）× 系数抵消重力
        let submerge = (depth / (2.0 * self.half_height).max(1e-3)).min(1.0);
        self.velocity[1] += water.buoyancy * SIM_GRAVITY * submerge * dt;
        // ③线性阻力：水平+垂直一并衰减（水比空气稠密，落地感）
        let drag = (water.linear_drag * dt).min(1.0);
        self.velocity[0] -= self.velocity[0] * drag;
        self.velocity[1] -= self.velocity[1] * drag;
        self.velocity[2] -= self.velocity[2] * drag;
        // ④水流漂移：位置直接偏移（河道语义；浮在水面照漂）
        self.position[0] += water.flow[0] * dt;
        self.position[2] += water.flow[1] * dt;
    }

    /// 步出水域复位（批次4）：采样点未命中**任何**水体区域时由调用方
    /// 调用——apply_water 只在命中时执行，不命中就无从复位，上一 tick
    /// 的推力衰减会残留到陆地上（上岸熄火 bug）。命中但出水（depth≤0）
    /// 的复位在 apply_water 内已做，两路合流 = thrust_scale 恒新鲜
    pub fn reset_water(&mut self) {
        self.thrust_scale = 1.0;
    }

    /// 风推（SPEC-PHYSICS-ENGINE §5 P1，2026-09-09）：水平速度向风矢量
    /// 二次形态趋近——加速度 = push_k × |v_rel|（风暴自动放大、微风近乎无感），
    /// 垂直分量不受影响。在 step() 之前调用；无风（is_calm）不调 = 零行为
    /// 变化。与 apply_water 同型：调用方逐 tick 注入。
    pub fn apply_wind(&mut self, wind: [f32; 2], push_k: f32, dt: f32) {
        let rel = [wind[0] - self.velocity[0], wind[1] - self.velocity[2]];
        let s = (rel[0] * rel[0] + rel[1] * rel[1]).sqrt();
        if s <= 1e-4 {
            return;
        }
        // 一阶稳定钳制：单 tick 的速度增量不越过剩余相对速度
        let step = (push_k.max(0.0) * s * dt).min(s);
        self.velocity[0] += rel[0] / s * step;
        self.velocity[2] += rel[1] / s * step;
    }

    /// 客户端上报位姿与参考真值的分歧判定（纠偏触发条件）。
    /// 水平距离 / 垂直差 / 朝向差任一超阈值即分歧。
    pub fn diverges(&self, position: [f32; 3], yaw: f32) -> bool {
        let dx = position[0] - self.position[0];
        let dz = position[2] - self.position[2];
        if (dx * dx + dz * dz).sqrt() > SNAP_DIST {
            return true;
        }
        if (position[1] - self.position[1]).abs() > SNAP_HEIGHT {
            return true;
        }
        let mut dyaw = yaw - self.yaw;
        if dyaw > std::f32::consts::PI {
            dyaw -= std::f32::consts::TAU;
        } else if dyaw < -std::f32::consts::PI {
            dyaw += std::f32::consts::TAU;
        }
        dyaw.abs() > SNAP_YAW
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const DT: f32 = 1.0 / 30.0;

    #[test]
    fn max_speed_formula_matches_client() {
        assert!((max_speed_for(1) - 2.5).abs() < 1e-5);
        assert!((max_speed_for(4) - 2.5 - 3.0 * 0.4).abs() < 1e-5);
        assert!((max_speed_for(0) - 2.5).abs() < 1e-5, "0 轮按 1 轮下限");
    }

    #[test]
    fn yaw_quat_roundtrip() {
        for yaw in [-2.5f32, -1.0, 0.0, 0.7, 3.0] {
            let q = yaw_to_quat(yaw);
            assert!((yaw_from_quat(q) - yaw).abs() < 1e-4, "yaw {yaw}");
        }
    }

    #[test]
    fn throttle_accelerates_to_speed_cap_then_holds() {
        let mut sim = VehicleSim::new(1, [0.0, RIDE_HEIGHT, 0.0], 0.0, 30.0, 4, 1.5);
        for _ in 0..600 {
            sim.step(DT, (1.0, 0.0, false), 0.0);
        }
        // yaw=0 朝 -Z：前进速度在 -Z 方向
        assert!(sim.velocity[2] < 0.0, "前进方向应为 -Z");
        let cap = sim.max_speed();
        assert!(
            -sim.velocity[2] <= cap + 1e-3,
            "不得超速度上限（实际 {}）",
            -sim.velocity[2]
        );
        assert!(
            -sim.velocity[2] > cap * 0.9,
            "油门应推到接近上限（实际 {}）",
            -sim.velocity[2]
        );
    }

    #[test]
    fn brake_stops_the_car() {
        let mut sim = VehicleSim::new(1, [0.0, RIDE_HEIGHT, 0.0], 0.0, 30.0, 4, 1.5);
        for _ in 0..300 {
            sim.step(DT, (1.0, 0.0, false), 0.0);
        }
        assert!(sim.velocity[2].abs() > 1.0);
        for _ in 0..120 {
            sim.step(DT, (0.0, 0.0, true), 0.0);
        }
        assert!(sim.velocity[2].abs() < 0.05, "刹车后应接近静止");
    }

    #[test]
    fn coasting_decays_to_full_stop() {
        let mut sim = VehicleSim::new(1, [0.0, RIDE_HEIGHT, 0.0], 0.0, 30.0, 4, 1.5);
        sim.velocity = [0.0, 0.0, -3.0];
        for _ in 0..600 {
            sim.step(DT, (0.0, 0.0, false), 0.0);
        }
        // Bug C 回归：滑行必须衰减到完全停止——旧死区门槛（0.05 以下零
        // 减速）让残余速度永久存活 = 停车蠕行 2 分钟 15m 实锤
        assert_eq!(sim.velocity[2], 0.0, "滑行应静停清零");
        // 且停在死区之上永不复活：再滚 600 步位置不变
        let z = sim.position[2];
        for _ in 0..600 {
            sim.step(DT, (0.0, 0.0, false), 0.0);
        }
        assert_eq!(sim.position[2], z, "静停后不得蠕行");
    }

    /// 死区迟滞回归（Bug C 案发链）：0.047 m/s（旧死区内）无油门必须被
    /// 减速清零，而不是永久蠕行
    #[test]
    fn sub_deadzone_residual_velocity_stops() {
        let mut sim = VehicleSim::new(1, [0.0, RIDE_HEIGHT, 0.0], 0.0, 30.0, 4, 1.5);
        sim.velocity = [0.0, 0.0, -0.047];
        for _ in 0..120 {
            sim.step(DT, (0.0, 0.0, false), 0.0);
        }
        assert_eq!(sim.velocity[2], 0.0, "死区内残余速度应清零");
    }

    #[test]
    fn steering_yaws_left_at_speed() {
        let mut sim = VehicleSim::new(1, [0.0, RIDE_HEIGHT, 0.0], 0.0, 30.0, 4, 1.5);
        sim.velocity = [0.0, 0.0, -3.0];
        // 20 步（0.66s）：yaw_rate 趋近 +2 rad/s，yaw 累积约 +0.9——不足一圈不回绕
        for _ in 0..20 {
            sim.step(DT, (0.0, 1.0, false), 0.0);
        }
        assert!(
            sim.yaw > 0.2,
            "左转（+yaw）应产生正朝向角，实际 {}",
            sim.yaw
        );
        assert!(sim.yaw < std::f32::consts::PI, "0.66s 内不应转满半圈");
    }

    #[test]
    fn gravity_pulls_down_and_ground_clamps() {
        let mut sim = VehicleSim::new(1, [0.0, 50.0, 0.0], 0.0, 30.0, 4, 1.5);
        for _ in 0..2000 {
            sim.step(DT, (0.0, 0.0, false), 0.0);
        }
        assert!(
            (sim.position[1] - (0.0 + sim.half_height)).abs() < 1e-3,
            "应落地贴合 ground + half_height"
        );
        assert!(sim.velocity[1] >= 0.0, "落地不反弹");
    }

    #[test]
    fn divergence_thresholds() {
        let sim = VehicleSim::new(1, [10.0, RIDE_HEIGHT + 1.5, 10.0], 0.0, 30.0, 4, 1.5);
        assert!(
            !sim.diverges([12.0, RIDE_HEIGHT + 1.5, 12.0], 0.0),
            "近处不判"
        );
        assert!(
            sim.diverges([10.0 + SNAP_DIST + 1.0, RIDE_HEIGHT + 1.5, 10.0], 0.0),
            "水平超限判"
        );
        assert!(
            sim.diverges([10.0, RIDE_HEIGHT + 1.5 + SNAP_HEIGHT + 1.0, 10.0], 0.0),
            "垂直超限判"
        );
        assert!(
            sim.diverges([10.0, RIDE_HEIGHT + 1.5, 10.0], SNAP_YAW + 0.1),
            "朝向超限判"
        );
        assert!(
            !sim.diverges([10.0, RIDE_HEIGHT + 1.5, 10.0], SNAP_YAW - 0.1),
            "朝向阈值内不判"
        );
    }

    #[test]
    fn engine_only_vehicle_moves_without_wheels() {
        // 阶段14：无轮 + 显式推进源 → 触地推进照常（旧轮数公式下不可能）
        let mut sim = VehicleSim::new(1, [0.0, RIDE_HEIGHT, 0.0], 0.0, 30.0, 0, 1.5);
        sim.drive_thrust_g = DRIVE_ACCEL_G;
        sim.drive_speed = 2.0;
        for _ in 0..300 {
            sim.step(DT, (1.0, 0.0, false), 0.0);
        }
        assert!(sim.velocity[2] < 0.0, "无轮引擎车应能前进");
        let cap = max_speed_for(0) + 2.0;
        assert!(-sim.velocity[2] <= cap + 1e-3, "包络仍生效");
        assert!(-sim.velocity[2] > cap * 0.9, "应推到接近上限");
    }

    #[test]
    fn drive_speed_sums_into_envelope() {
        // 包络叠加：轮式公式 + drive.speed
        let mut sim = VehicleSim::new(1, [0.0, RIDE_HEIGHT, 0.0], 0.0, 30.0, 4, 1.5);
        sim.drive_speed = 3.0;
        assert!((sim.max_speed() - (max_speed_for(4) + 3.0)).abs() < 1e-5);
        // 无数据载具包络不变（向后兼容）
        let plain = VehicleSim::new(1, [0.0, RIDE_HEIGHT, 0.0], 0.0, 30.0, 4, 1.5);
        assert!((plain.max_speed() - max_speed_for(4)).abs() < 1e-5);
    }

    #[test]
    fn explicit_thrust_works_airborne() {
        // 显式推进器不依赖触地：空中水平推进仍生效（悬浮/喷气语义）
        let mut sim = VehicleSim::new(1, [0.0, 50.0, 0.0], 0.0, 30.0, 0, 1.5);
        sim.drive_thrust_g = 0.5;
        for _ in 0..60 {
            sim.step(DT, (1.0, 0.0, false), 0.0);
        }
        assert!(
            sim.velocity[2] < 0.0,
            "空中也应被推进（实际 {}）",
            sim.velocity[2]
        );
        // 纯轮式对照：同状态无轮无推进 → 空中零水平加速
        let mut wheelless = VehicleSim::new(1, [0.0, 50.0, 0.0], 0.0, 30.0, 0, 1.5);
        for _ in 0..60 {
            wheelless.step(DT, (1.0, 0.0, false), 0.0);
        }
        assert!(wheelless.velocity[2].abs() < 1e-4, "无轮无推进不应移动");
    }

    #[test]
    fn deterministic_same_inputs_same_trajectory() {
        let mut a = VehicleSim::new(1, [0.0, RIDE_HEIGHT, 0.0], 0.0, 30.0, 4, 1.5);
        let mut b = VehicleSim::new(1, [0.0, RIDE_HEIGHT, 0.0], 0.0, 30.0, 4, 1.5);
        for i in 0..300 {
            let input = if i % 50 < 25 {
                (1.0, 0.3, false)
            } else {
                (0.0, 0.0, true)
            };
            // 地面恒 0（裁决 92：地形退役后 ground_y 由调用方给常量平面）
            a.step(DT, input, 0.0);
            b.step(DT, input, 0.0);
        }
        assert_eq!(a, b, "同输入必同轨迹（确定性是参考真值的根基）");
    }

    // ── 坡度重力/牵引模型（2026-09-10 取代批次3 的"线性衰减 + 固定下滑"）──

    /// 物理含义：θ = max_climb_deg（缺省 45°）处**净推力恰好归零**；更陡净
    /// 下滑；缓坡爬得动但被重力沿坡分量减速。平地 sin=0/cos=1 → 与旧版逐位
    /// 一致（金样安全锚由 golden 测试独立覆盖）
    #[test]
    fn slope_gravity_and_traction_limit_climb() {
        let run = |deg: f32, throttle: f32, ticks: usize| {
            let mut sim = VehicleSim::new(1, [0.0, RIDE_HEIGHT, 0.0], 0.0, 30.0, 4, 1.5);
            sim.ground_slope = deg.to_radians().tan();
            for _ in 0..ticks {
                sim.step(DT, (throttle, 0.0, false), 0.0);
            }
            -sim.velocity[2] // 前向速度（fwd = -Z）
        };
        // 平地：到包络上限
        let flat = run(0.0, 1.0, 240);
        assert!(flat > 3.0, "平地应到包络: {flat}");
        // 缓坡 20°：仍爬得动（净推力 = min(0.9, cos20°) − sin20° ≈ 0.60g）
        let mild = run(20.0, 1.0, 240);
        assert!(mild > 1.0, "20° 坡应爬得动: {mild}");
        assert!(mild < flat, "上坡应比平地慢: {mild} vs {flat}");
        // 临界 45°（缺省上限）：净推力 ≈ 0 → 4 秒后速度仍近零
        let crit = run(45.0, 1.0, 120);
        assert!(crit.abs() < 0.15, "45° 临界应净推力归零: {crit}");
        // 60°：净下滑（给满油也顶不住）
        let steep = run(60.0, 1.0, 120);
        assert!(steep < -0.3, "60° 给油应净下滑: {steep}");
        // 岩壁（tan=10 ≈ 84°）：松油门沿坡下滑
        let mut wall = VehicleSim::new(1, [0.0, RIDE_HEIGHT, 0.0], 0.0, 30.0, 4, 1.5);
        wall.ground_slope = 10.0;
        for _ in 0..60 {
            wall.step(DT, (0.0, 0.0, false), 0.0);
        }
        assert!(
            -wall.velocity[2] < -0.1,
            "岩壁松油门应下滑: {}",
            -wall.velocity[2]
        );
        // 下坡（-20°）：重力助推，比平地更快达到包络
        let down = run(-20.0, 1.0, 120);
        assert!(down > 3.0, "下坡应更快到包络: {down}");
    }

    /// 显式推进源（悬浮/喷气）不吃坡度门：衰减只乘轮推力，空中推进与
    /// 坡度无关
    #[test]
    fn slope_gate_does_not_touch_thrusters() {
        let mut sim = VehicleSim::new(1, [0.0, 50.0, 0.0], 0.0, 30.0, 0, 1.5);
        sim.drive_thrust_g = 0.9;
        sim.ground_slope = 10.0;
        for _ in 0..60 {
            sim.step(DT, (1.0, 0.0, false), 0.0);
        }
        assert!(
            sim.velocity[2] < 0.0,
            "悬浮推进器不受坡度门: {}",
            sim.velocity[2]
        );
    }

    // ── 批次4 水域效应（SPEC-PHYSICS §3.5：浮力/阻力/熄火/水流）────────

    /// ①深度熄火：浸深越深推力越弱，全浸熄火推不动；干地 thrust_scale 恒 1
    #[test]
    fn water_fades_thrust_with_depth() {
        let params = crate::water::WaterParams::default();
        // 干地（水面在车底下）：thrust_scale 复位 1，行为不变
        let mut dry = VehicleSim::new(1, [0.0, RIDE_HEIGHT, 0.0], 0.0, 30.0, 4, 1.5);
        dry.thrust_scale = 0.3; // 残留脏值，apply_water 应复位
        dry.apply_water(RIDE_HEIGHT - 1.6, &params, DT);
        assert!((dry.thrust_scale - 1.0).abs() < 1e-6, "出水应复位推力缩放");
        // 浸深 = engine_fade_depth 的一半 → 推力减半
        let mut half = VehicleSim::new(1, [0.0, RIDE_HEIGHT, 0.0], 0.0, 30.0, 4, 1.5);
        half.apply_water(
            RIDE_HEIGHT - 1.5 + params.engine_fade_depth * 0.5,
            &params,
            DT,
        );
        assert!(
            (half.thrust_scale - 0.5).abs() < 1e-3,
            "半深应半推力: {}",
            half.thrust_scale
        );
        // 全浸（≥ engine_fade_depth）：推力归零，给油也走不动
        let mut sunk = VehicleSim::new(1, [0.0, RIDE_HEIGHT, 0.0], 0.0, 30.0, 4, 1.5);
        sunk.apply_water(RIDE_HEIGHT + params.engine_fade_depth, &params, DT);
        assert!((sunk.thrust_scale - 0.0).abs() < 1e-6, "全浸应熄火");
        for _ in 0..60 {
            sunk.apply_water(RIDE_HEIGHT + params.engine_fade_depth, &params, DT);
            sunk.step(DT, (1.0, 0.0, false), 0.0);
        }
        assert!(
            sunk.velocity[2].abs() < 0.3,
            "熄火后给油不应推进: {}",
            sunk.velocity[2]
        );
    }

    /// ②浮力：全浸时浮力抵消大部分重力，车在水里下沉显著变慢；
    /// ③线性阻力：水中速度逐 tick 衰减
    #[test]
    fn water_buoyancy_and_drag_resist_motion() {
        let params = crate::water::WaterParams::default();
        let surface = 3.0; // 水面 3m，车底 0（half_height 1.5）→ 全浸
        // 浮力对照：同高同速，水下落明显慢于空气（浮力抵消 0.7g）
        let mut air = VehicleSim::new(1, [0.0, 50.0, 0.0], 0.0, 30.0, 4, 1.5);
        let mut in_water = VehicleSim::new(1, [0.0, surface - 1.5 + 1.0, 0.0], 0.0, 30.0, 4, 1.5);
        // in_water: y=2.5（车底 1.0，浸深 2.0 = 全浸）
        for _ in 0..30 {
            air.step(DT, (0.0, 0.0, false), f32::MIN);
            in_water.apply_water(surface, &params, DT);
            in_water.step(DT, (0.0, 0.0, false), f32::MIN);
            // 步后重置高度免落地钳制干扰（只比垂直速度变化）
            air.position[1] = 50.0;
            in_water.position[1] = surface - 1.5 + 1.0;
        }
        assert!(
            in_water.velocity[1] > air.velocity[1] + 1.0,
            "水中下落应显著慢于空气（浮力）: {} vs {}",
            in_water.velocity[1],
            air.velocity[1]
        );
        // 阻力：水中水平速度指数衰减（同状态空气滑行几乎不衰减）
        let mut coast = VehicleSim::new(1, [0.0, RIDE_HEIGHT, 0.0], 0.0, 30.0, 4, 1.5);
        coast.velocity = [0.0, 0.0, -5.0];
        for _ in 0..30 {
            coast.apply_water(surface, &params, DT);
            coast.step(DT, (0.0, 0.0, false), 0.0);
        }
        assert!(
            -coast.velocity[2] < 2.5,
            "水中滑行应被阻力显著衰减: {}",
            -coast.velocity[2]
        );
    }

    /// ④水流漂移：河道 flow 直接推位置（非速度增量——出水即停不残留）
    #[test]
    fn river_flow_drifts_position_not_velocity() {
        let params = crate::water::WaterParams {
            flow: [1.5, 0.0],
            ..Default::default()
        }; // +X 1.5 m/s
        let mut sim = VehicleSim::new(1, [0.0, RIDE_HEIGHT, 0.0], 0.0, 30.0, 4, 1.5);
        for _ in 0..30 {
            sim.apply_water(RIDE_HEIGHT, &params, DT); // 车底贴水 → 浸深 0? 底=ground
            sim.step(DT, (0.0, 0.0, false), 0.0);
        }
        // 浸深 0（水面=车底）会复位熄火但 flow 照推——漂移生效
        assert!(
            (sim.position[0] - 30.0 * 1.5 * DT).abs() < 1e-3,
            "水流应推位置: {}",
            sim.position[0]
        );
        assert!(
            sim.velocity[0].abs() < 1e-5,
            "漂移不得残留为速度: {}",
            sim.velocity[0]
        );
    }
}
