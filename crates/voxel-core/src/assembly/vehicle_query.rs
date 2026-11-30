//! 整车只读聚合（代行裁决 87 自 transform.rs 拆出）：质量、轮数、驾驶舱清单、
//! 驱动统计、半高/半宽/质心。全部 `&self`——不改状态，因此也不需要边表或
//! 候选缓存失效，与「平移/旋转/单模块回写」那半边（transform.rs）分家。

use super::{Assembly, ModuleId, VehicleId};
use crate::module::{Category, Vec3i};

impl Assembly {
    /// 整车质量（Σ 模块质量）
    pub fn vehicle_mass(&self, vehicle: VehicleId) -> f32 {
        self.modules
            .values()
            .filter(|m| m.vehicle == vehicle)
            .map(|m| self.defs[&m.def_id].mass)
            .sum()
    }

    /// 整车轮模块数（参考真值速度包络用；取全部轮模块——客户端触地轮判定
    /// 依赖悬挂探测是表现层概念，权威面取上界，纠偏阈值只会更宽松不误判）
    pub fn vehicle_wheel_count(&self, vehicle: VehicleId) -> usize {
        self.modules
            .values()
            .filter(|m| {
                m.vehicle == vehicle
                    && self
                        .defs
                        .get(&m.def_id)
                        .is_some_and(|d| d.category == Category::Wheel)
            })
            .count()
    }

    /// 整车驾驶舱（Category::Cab）模块 id 集（泰拉科技式多舱判定的数据面，
    /// 2026-09-10）。server 拒驾 / 客户端不上推力共用此口径。
    pub fn vehicle_cabs(&self, vehicle: VehicleId) -> Vec<ModuleId> {
        self.modules
            .iter()
            .filter(|(_, md)| {
                md.vehicle == vehicle
                    && self
                        .defs
                        .get(&md.def_id)
                        .is_some_and(|d| d.category == Category::Cab)
            })
            .map(|(id, _)| *id)
            .collect()
    }

    /// 车上有没有驾驶舱：无舱 = 不可驾驶（权威拒收驾驶输入，客户端表现层
    /// 同门不上推力——双端不会为「车该不该动」打架）
    pub fn vehicle_has_cab(&self, vehicle: VehicleId) -> bool {
        !self.vehicle_cabs(vehicle).is_empty()
    }

    /// 大脑驾驶舱：id 最大者 = 最新放置（泰拉科技「新舱接管」替换语义的
    /// 确定性表达——双舱并存时后来者掌舵，旧舱保留为普通模块；大脑被打毁
    /// 自动落到剩余舱，无需重建账）。determinism：不依赖遍历顺序，存读档
    /// 与联机各端选出同一大脑。
    pub fn vehicle_brain_cab(&self, vehicle: VehicleId) -> Option<ModuleId> {
        self.vehicle_cabs(vehicle).into_iter().max()
    }

    /// 整车驱动数据合计（阶段14）：Σ 模块 def.drive 的 (thrust_g, speed)。
    /// 无 drive 数据的载具返回 (0,0)——走原轮式公式路径，行为零变化。
    /// 权威 sim 与客户端推进源共用此口径（公式同源，见 MIGRATION §1.5）。
    pub fn vehicle_drive_stats(&self, vehicle: VehicleId) -> (f32, f32) {
        let mut thrust_g = 0.0f32;
        let mut speed = 0.0f32;
        for m in self.modules.values().filter(|m| m.vehicle == vehicle) {
            if let Some(d) = self.defs.get(&m.def_id).and_then(|d| d.drive.as_ref()) {
                thrust_g += d.thrust_g;
                speed += d.speed;
            }
        }
        (thrust_g, speed)
    }

    /// 整车纵向半高（模块 AABB 中心到顶/底；空车 None。参考真值落地贴合用）
    pub fn vehicle_half_height(&self, vehicle: VehicleId) -> Option<f32> {
        self.vehicle_half_extents(vehicle).map(|e| e[1])
    }

    /// 整车半尺寸（模块 AABB 中心到各轴边界；空车 None。碰撞体/包围盒用，
    /// 与 `vehicle_half_height` 同基准：格数 × 0.5 = 米）
    pub fn vehicle_half_extents(&self, vehicle: VehicleId) -> Option<[f32; 3]> {
        let mut min = Vec3i(i32::MAX, i32::MAX, i32::MAX);
        let mut max = Vec3i(i32::MIN, i32::MIN, i32::MIN);
        for md in self.modules.values().filter(|m| m.vehicle == vehicle) {
            for &c in &md.cells {
                min.0 = min.0.min(c.0);
                min.1 = min.1.min(c.1);
                min.2 = min.2.min(c.2);
                max.0 = max.0.max(c.0);
                max.1 = max.1.max(c.1);
                max.2 = max.2.max(c.2);
            }
        }
        if min.0 > max.0 {
            None
        } else {
            Some([
                (max.0 - min.0 + 1) as f32 * 0.5,
                (max.1 - min.1 + 1) as f32 * 0.5,
                (max.2 - min.2 + 1) as f32 * 0.5,
            ])
        }
    }

    /// 整车质心（世界坐标，模块 AABB 中心加权）
    pub fn vehicle_center(&self, vehicle: VehicleId) -> Option<(f32, f32, f32)> {
        let mut mass_sum = 0.0f32;
        let mut pos = (0.0f32, 0.0f32, 0.0f32);
        for md in self.modules.values().filter(|m| m.vehicle == vehicle) {
            let def = &self.defs[&md.def_id];
            // 防御：非法质量（inf/NaN/负）跳过加权，空 cells 模块跳过——
            // min=MAX/max=MIN 的 (max-min+1) 会 i32 溢出 panic
            if !def.mass.is_finite() || def.mass <= 0.0 || md.cells.is_empty() {
                continue;
            }
            let mut min = Vec3i(i32::MAX, i32::MAX, i32::MAX);
            let mut max = Vec3i(i32::MIN, i32::MIN, i32::MIN);
            for &c in &md.cells {
                min.0 = min.0.min(c.0);
                min.1 = min.1.min(c.1);
                min.2 = min.2.min(c.2);
                max.0 = max.0.max(c.0);
                max.1 = max.1.max(c.1);
                max.2 = max.2.max(c.2);
            }
            let center = (
                min.0 as f32 + (max.0 - min.0 + 1) as f32 * 0.5,
                min.1 as f32 + (max.1 - min.1 + 1) as f32 * 0.5,
                min.2 as f32 + (max.2 - min.2 + 1) as f32 * 0.5,
            );
            pos.0 += center.0 * def.mass;
            pos.1 += center.1 * def.mass;
            pos.2 += center.2 * def.mass;
            mass_sum += def.mass;
        }
        if mass_sum <= 0.0 {
            return None;
        }
        Some((pos.0 / mass_sum, pos.1 / mass_sum, pos.2 / mass_sum))
    }
}
