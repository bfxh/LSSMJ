//! 整车变换：平移/旋转/单模块回写 + 边表重建。
//! 只读聚合在 `vehicle_query.rs`，碰撞伤害公式在 `damage.rs`（2026-10-12 拆出，
//! 本文件生产行 417 → 拆后回到尺二门槛之内）。
use super::types::mount_edge_strength;
use super::{Assembly, Edge, ModuleId, VehicleId, WorldMount};
use crate::module::{Face, Vec3i};
use crate::rotation::rotations_24;

impl Assembly {
    /// 平移整辆载具（vehicle>0 的所有模块），冲突则不动
    pub fn translate_vehicle(&mut self, vehicle: VehicleId, delta: Vec3i) -> bool {
        if vehicle == 0 || delta == Vec3i(0, 0, 0) {
            return true;
        }
        let ids: Vec<ModuleId> = self
            .modules
            .iter()
            .filter(|(_, m)| m.vehicle == vehicle)
            .map(|(id, _)| *id)
            .collect();
        if ids.is_empty() {
            return false;
        }
        let self_set: std::collections::HashSet<ModuleId> = ids.iter().copied().collect();
        let mut plan: ahash::AHashMap<ModuleId, Vec<Vec3i>> =
            ahash::AHashMap::with_capacity(ids.len());
        for &id in &ids {
            let md = &self.modules[&id];
            let new_cells: Vec<Vec3i> = md.cells.iter().map(|&c| c + delta).collect();
            for &c in &new_cells {
                if let Some(&owner) = self.occupancy.get(&c)
                    && !self_set.contains(&owner)
                {
                    return false;
                }
            }
            plan.insert(id, new_cells);
        }
        for &id in &ids {
            let old_cells = self.modules[&id].cells.clone();
            for &c in &old_cells {
                self.occupancy.remove(&c);
            }
            let md = self.modules.get_mut(&id).unwrap(); // PANIC-OK: 不变量——ids 派生自 self.modules 键集
            md.origin = md.origin + delta;
            md.cells = plan[&id].clone();
            md.mounts = md
                .mounts
                .iter()
                .map(|w| WorldMount {
                    cell: w.cell + delta,
                    ..w.clone()
                })
                .collect();
        }
        for (id, cells) in plan {
            for c in cells {
                self.occupancy.insert(c, id);
            }
        }
        self.invalidate_candidates();
        true
    }

    /// 绕 Y 轴旋转整辆载具（clockwise=true 顺时针 90°），冲突则不动
    pub fn rotate_vehicle_y(&mut self, vehicle: VehicleId, clockwise: bool) -> bool {
        if vehicle == 0 {
            return false;
        }
        let ids: Vec<ModuleId> = self
            .modules
            .iter()
            .filter(|(_, m)| m.vehicle == vehicle)
            .map(|(id, _)| *id)
            .collect();
        if ids.is_empty() {
            return false;
        }
        // 锚点必须确定：ids 来自 AHashMap 随机序，无 root 的岛车
        // 每次旋转会选到不同锚点模块（旋转结果跨运行漂移）
        let mut ids = ids;
        ids.sort_unstable();
        let root_id = if let Some(r) = self.root
            && self.modules.get(&r).map(|m| m.vehicle) == Some(vehicle)
        {
            r
        } else {
            ids[0]
        };
        let root_origin = self.modules[&root_id].origin;
        let mut r = crate::rotation::rotate_y_90_idx(0) as usize;
        if !clockwise {
            r = crate::rotation::rotate_y_90_idx(r as u8) as usize;
            r = crate::rotation::rotate_y_90_idx(r as u8) as usize;
        }
        let m = rotations_24()[r];
        let self_set: std::collections::HashSet<ModuleId> = ids.iter().copied().collect();
        let mut plan: ahash::AHashMap<ModuleId, (Vec3i, Vec<Vec3i>)> =
            ahash::AHashMap::with_capacity(ids.len());
        for &id in &ids {
            let md = &self.modules[&id];
            let new_cells: Vec<Vec3i> = md
                .cells
                .iter()
                .map(|&c| root_origin + m.apply_to_coord(c - root_origin))
                .collect();
            let new_origin =
                new_cells
                    .iter()
                    .fold(Vec3i(i32::MAX, i32::MAX, i32::MAX), |mut min, c| {
                        min.0 = min.0.min(c.0);
                        min.1 = min.1.min(c.1);
                        min.2 = min.2.min(c.2);
                        min
                    });
            for &c in &new_cells {
                if let Some(&owner) = self.occupancy.get(&c)
                    && !self_set.contains(&owner)
                {
                    return false;
                }
            }
            plan.insert(id, (new_origin, new_cells));
        }
        for &id in &ids {
            let old_cells = self.modules[&id].cells.clone();
            for &c in &old_cells {
                self.occupancy.remove(&c);
            }
            let (new_origin, new_cells) = plan[&id].clone();
            {
                let md = self.modules.get_mut(&id).unwrap(); // PANIC-OK: 不变量——plan 键派生自 self.modules 键集
                md.origin = new_origin;
                md.cells = new_cells;
                // P0 修复：整车旋转是【世界系左复合】新朝向 = m ∘ R[rot]，
                // 且方向必须跟随 clockwise（旧实现恒用 +90° 的右复合，
                // 逆时针时方向错、非 Y 幂朝向时复合序错——mounts 与 cells 脱钩，
                // rebuild_edges 判不出原连接 → 整车被判碎片解体、存档往返变形）
                md.rotation = crate::rotation::rotate_idx_prepend(md.rotation, m);
            }
            let def = self.defs[&self.modules[&id].def_id].clone();
            let origin = self.modules[&id].origin;
            let rotation = self.modules[&id].rotation;
            let mounts = self.compute_world_mounts(&def, origin, rotation);
            self.modules.get_mut(&id).unwrap().mounts = mounts; // PANIC-OK: 不变量——id 派生自 self.modules 键集
        }
        for (id, (_, cells)) in plan {
            for c in cells {
                self.occupancy.insert(c, id);
            }
        }
        self.rebuild_edges_for_vehicle(vehicle);
        self.invalidate_candidates();
        true
    }

    /// 把单个模块平移到新 origin（物理回写/对齐用），冲突则不动
    pub fn set_module_origin(&mut self, id: ModuleId, origin: Vec3i) -> bool {
        let Some(md) = self.modules.get(&id) else {
            return false;
        };
        let vehicle = md.vehicle;
        let delta = origin - md.origin;
        if delta == Vec3i(0, 0, 0) {
            return true;
        }
        let new_cells: Vec<Vec3i> = md.cells.iter().map(|&c| c + delta).collect();
        for &c in &new_cells {
            if let Some(&owner) = self.occupancy.get(&c)
                && owner != id
            {
                return false;
            }
        }
        let old_cells = md.cells.clone();
        for &c in &old_cells {
            self.occupancy.remove(&c);
        }
        let md = self.modules.get_mut(&id).unwrap(); // PANIC-OK: 不变量——入参 id 由调用方守卫（md 已在上方解引用）
        md.origin = origin;
        md.cells = new_cells;
        md.mounts = md
            .mounts
            .iter()
            .map(|w| WorldMount {
                cell: w.cell + delta,
                ..w.clone()
            })
            .collect();
        for &c in &md.cells {
            self.occupancy.insert(c, id);
        }
        // 幽灵边修复：模块移走后与原邻居不再接触，但旧边仍保留——
        // 边表声称"相连"而格子早已分离，后续 damage_connection 会
        // 隔空打碎早已离开的模块。移动成功后必须重建（或清除）它的边。
        if vehicle != 0 {
            self.rebuild_edges_for_vehicle(vehicle);
        } else {
            let keys: Vec<(ModuleId, ModuleId)> = self
                .edges
                .keys()
                .copied()
                .filter(|(a, b)| *a == id || *b == id)
                .collect();
            for k in keys {
                self.edges.remove(&k);
            }
        }
        self.invalidate_candidates();
        true
    }

    /// 重建某载具内部连接边（旋转/平移后保证面语义正确）。
    /// O(V) 几何寻邻：每模块每占用格向 6 邻查 occupancy 命中同车模块再测匹配——
    /// 旧实现按模块两两配对全量扫格 O(V²)，B 键成立大载具时的真瓶颈。
    /// 语义保持：每对模块仍只记第一条匹配接触面（与旧 break 行为一致）。
    pub fn rebuild_edges_for_vehicle(&mut self, vehicle: VehicleId) {
        if vehicle == 0 {
            return;
        }
        let keys: Vec<(ModuleId, ModuleId)> = self
            .edges
            .keys()
            .copied()
            .filter(|(a, b)| {
                self.modules.get(a).map(|m| m.vehicle) == Some(vehicle)
                    || self.modules.get(b).map(|m| m.vehicle) == Some(vehicle)
            })
            .collect();
        for k in keys {
            self.edges.remove(&k);
        }
        let mut ids: Vec<ModuleId> = self
            .modules
            .iter()
            .filter(|(_, m)| m.vehicle == vehicle)
            .map(|(id, _)| *id)
            .collect();
        ids.sort_unstable();
        let id_set: ahash::AHashSet<ModuleId> = ids.iter().copied().collect();
        let mut done_pairs: ahash::AHashSet<(ModuleId, ModuleId)> = ahash::AHashSet::new();
        for &a in &ids {
            let ma = self.modules[&a].clone();
            let def_a = self.defs[&ma.def_id].clone();
            for &c in &ma.cells {
                for face in Face::ALL {
                    let Some(&b) = self.occupancy.get(&face.neighbor(c)) else {
                        continue;
                    };
                    // 只从小 id 一侧发现配对：同一接触面双侧都能扫到，
                    // "先到先记"会依赖哈希随机序——多接触面对记哪条边
                    // （强度/朝向进入伤害与存档语义）随运行漂移
                    if b <= a || !id_set.contains(&b) {
                        continue;
                    }
                    let pair = (a, b);
                    if done_pairs.contains(&pair) {
                        continue;
                    }
                    let mb = self.modules[&b].clone();
                    if self.connection_matches(&def_a, &ma.mounts, &mb, c, face)
                        && done_pairs.insert(pair)
                    {
                        let strength =
                            mount_edge_strength(ma.mounts.iter(), face, c, mb.mounts.iter());
                        self.edges.entry(pair).or_default().push(Edge {
                            face_a: face,
                            face_b: face.opposite(),
                            strength,
                        });
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod rebuild_determinism_tests {
    use super::*;
    use crate::module::{Category, ModuleDef, MountMask, MountPoint, Shape};

    fn mount(cell: Vec3i, face: Face, strength: f32) -> MountPoint {
        MountPoint {
            cell,
            face,
            accepts: MountMask::Any,
            strength,
            layer: 0,
        }
    }

    fn vertical_def(id: &str, cells: Vec<Vec3i>) -> ModuleDef {
        let mut mps = Vec::new();
        for &c in &cells {
            for &f in Face::ALL.iter() {
                let s = if f == Face::East && c == Vec3i(0, 0, 0) {
                    30.0
                } else if f == Face::East && c == Vec3i(0, 1, 0) {
                    90.0
                } else {
                    100.0
                };
                mps.push(mount(c, f, s));
            }
        }
        ModuleDef {
            value: 0,
            script: None,
            id: id.into(),
            name: id.into(),
            corp: "nexus".into(),
            category: Category::Structure,
            mass: 10.0,
            hp: 100,
            shape: Shape::Cells { cells },
            mount_points: mps,
            tags: vec![],
            model_path: None,
            drive: None,
            armor: None,
        }
    }

    /// 多接触面对的边必须确定：旧实现双侧都可作为发现方，
    /// AHashSet 随机序决定记哪条接触面 → 边强度（伤害/存档语义）
    /// 随运行漂移。修复后固定从小 id 一侧、按其 cells×Face::ALL
    /// 顺序记第一条匹配面（下格 East，强度 30）。
    #[test]
    fn rebuild_edges_picks_smaller_side_first_contact() {
        let mut a = Assembly::new();
        a.register(vertical_def("x", vec![Vec3i(0, 0, 0), Vec3i(0, 1, 0)]));
        // y 的 cells 存储顺序倒置：从 y 侧发现时先扫到上格接触（90），
        // 从 x 侧发现是下格（30）——两种哈希序给出不同边强度
        a.register(vertical_def("y", vec![Vec3i(0, 1, 0), Vec3i(0, 0, 0)]));
        let x = a.place_root("x", Vec3i(0, 0, 0), 0).unwrap();
        let y = a.place("y", Vec3i(1, 0, 0), 0).unwrap();
        assert_eq!(a.modules[&y].vehicle, a.modules[&x].vehicle);
        a.rebuild_edges_for_vehicle(a.modules[&y].vehicle);
        let key = (x.min(y), x.max(y));
        let edges = a.edges.get(&key).unwrap();
        assert_eq!(edges.len(), 1, "每对仍只记第一条匹配接触面");
        assert_eq!(edges[0].face_a, Face::East, "必须从小 id 一侧的视角记录");
        assert_eq!(edges[0].face_b, Face::West);
        assert_eq!(edges[0].strength, 30.0);
    }
}
