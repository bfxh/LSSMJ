//! 镜像补丁（阶段 5b 残余 #4：增量同步）。
//! 客户端镜像 Assembly 按权威 [`WorldEvent`](voxel_protocol 无法反向依赖——
//! 载荷语义见协议文档) 盲应用：不做任何裁决（连接性/载具归属/碎片判定
//! 全以事件载荷为准），只做与镜像现状的【一致性校验】——占位冲突/
//! 未知 id/未知定义 = 镜像与权威漂移，返回 `Err(PatchError)`，
//! 调用方（app net 泵）回退全量快照自愈。
//!
//! 正确性根基：TCP 有序可靠 ⇒ 事件流即权威操作日志；补丁与权威路径
//! 共享同一实现（边构建 `build_edges_for_new_module` / 边重建
//! `rebuild_edges_for_vehicle`），`patch_sequence_matches_authoritative`
//! 等价测试锁定「权威操作序列 + 补丁应用 ⇒ SaveData 逐字段一致」。
//!
//! 已知边界：连接伤害只磨边强度不断开时服务端不产生事件（`Fragmented`
//! 仅在真实断裂时发射）——镜像的边强度在两次快照之间可能偏旧，仅影响
//! HUD 显示，不影响结构正确性。
use super::{Assembly, ModuleData, ModuleId, VehicleId};
use crate::module::Vec3i;
use crate::rotation::rotated_local_cells;

/// 补丁与镜像现状冲突（= 漂移信号，调用方应回退全量快照）
#[derive(Debug, Clone, PartialEq)]
pub enum PatchError {
    /// 目标格已被其他模块占用
    Occupied(Vec3i),
    /// 目标模块不存在
    UnknownModule(ModuleId),
    /// 目标载具不存在（无任何成员模块）
    UnknownVehicle(VehicleId),
    /// 模块 id 已存在
    DuplicateModule(ModuleId),
    /// 未知模块定义（内容协商漂移）
    UnknownDef(String),
}

impl Assembly {
    /// ModulePlaced 直应用：按事件载荷盲插入模块。边表按镜像现状重推
    /// （与权威 place_inner 共享 `build_edges_for_new_module`），vehicle /
    /// 计数器按事件归账；不校验连接性/归属合法性（那是权威的裁决权）。
    pub fn patch_place(
        &mut self,
        id: ModuleId,
        def_id: &str,
        origin: Vec3i,
        rotation: u8,
        vehicle: VehicleId,
    ) -> Result<(), PatchError> {
        if self.modules.contains_key(&id) {
            return Err(PatchError::DuplicateModule(id));
        }
        let def = self
            .defs
            .get(def_id)
            .cloned()
            .ok_or_else(|| PatchError::UnknownDef(def_id.into()))?;
        let locals = def.shape.local_cells();
        if locals.is_empty() {
            return Err(PatchError::UnknownDef(def_id.into()));
        }
        let cells: Vec<Vec3i> = rotated_local_cells(&locals, rotation)
            .into_iter()
            .map(|c| origin + c)
            .collect();
        for &c in &cells {
            if self.occupancy.contains_key(&c) {
                return Err(PatchError::Occupied(c));
            }
        }
        let mounts = self.compute_world_mounts(&def, origin, rotation);
        let conns = self.compute_connections(&def, &cells, &mounts);
        // root 启发：place_root 会新分配载具 id（== 入账前的 next_vehicle），
        // 继承/并入放置不会——事件不带 is_root 标志，以此区分。镜像 root
        // 只服务本端 HUD 与拿取提示，非权威面；漂移由快照自愈。
        let fresh_vehicle = vehicle != 0 && vehicle >= self.next_vehicle.max(1);
        self.modules.insert(
            id,
            ModuleData {
                def_id: def_id.into(),
                origin,
                rotation,
                cells: cells.clone(),
                mounts,
                vehicle,
                hp: def.hp,
            },
        );
        for &c in &cells {
            self.occupancy.insert(c, id);
        }
        self.build_edges_for_new_module(id, &conns);
        self.next_id = self.next_id.max(id.saturating_add(1));
        if vehicle != 0 {
            self.next_vehicle = self.next_vehicle.max(vehicle.saturating_add(1));
        }
        if self.root.is_none() && fresh_vehicle {
            self.root = Some(id);
        }
        self.invalidate_candidates();
        Ok(())
    }

    /// ModuleRemoved 直应用：移除模块 + 碎片组归零。碎片清单来自权威
    /// （core `remove` 内聚产出，含岛车解散），镜像按单归账。
    /// 部分应用后遇 Err 不回滚——调用方的全量快照会整体替换镜像。
    pub fn patch_remove(
        &mut self,
        id: ModuleId,
        fragments: &[Vec<ModuleId>],
    ) -> Result<(), PatchError> {
        // root 被移除时的接管选举必须与权威 remove 同参重演（2026-09-10
        // 修复；等价测试 patch_sequence_matches_authoritative_save 背书）：
        // 快照必须取在移除之前，removed_root 才拿得到「原 root 车」集合
        let removed_root = Some(id) == self.root;
        let was_root_car = if removed_root {
            self.root_component()
        } else {
            Default::default()
        };
        let Some(md) = self.modules.remove(&id) else {
            return Err(PatchError::UnknownModule(id));
        };
        if removed_root {
            self.root = self.elect_root_in(&was_root_car);
        }
        for &c in &md.cells {
            self.occupancy.remove(&c);
        }
        let keys: Vec<(ModuleId, ModuleId)> = self
            .edges
            .keys()
            .copied()
            .filter(|(a, b)| *a == id || *b == id)
            .collect();
        for k in keys {
            self.edges.remove(&k);
        }
        for comp in fragments {
            for &fid in comp {
                let Some(fmd) = self.modules.get_mut(&fid) else {
                    return Err(PatchError::UnknownModule(fid));
                };
                let old = fmd.vehicle;
                fmd.vehicle = 0;
                if old != 0 {
                    // 岛车解散归零时权威同步移除 island_vehicles（damage.rs
                    // reconcile_islands）；root 车碎片归零时该 remove 是
                    // 无害 no-op——两条权威路径共用此归账
                    self.island_vehicles.remove(&old);
                }
            }
        }
        self.invalidate_candidates();
        Ok(())
    }

    /// VehicleMoved 直应用：整车逻辑格平移（两阶段——先全量预校验再落键，
    /// 避免半途冲突留下半移状态）。mounts 随格平移，边表不动（相对几何
    /// 不变，与权威 `translate_vehicle` 一致）。
    pub fn patch_translate(&mut self, vehicle: VehicleId, delta: Vec3i) -> Result<(), PatchError> {
        if delta == Vec3i(0, 0, 0) {
            return Ok(());
        }
        let members: Vec<ModuleId> = self
            .modules
            .iter()
            .filter(|(_, md)| md.vehicle == vehicle)
            .map(|(id, _)| *id)
            .collect();
        if members.is_empty() {
            return Err(PatchError::UnknownVehicle(vehicle));
        }
        // 预校验：新格不得被非成员占用（整车刚移，成员之间不冲突）
        for &id in &members {
            for &c in &self.modules[&id].cells {
                let nc = c + delta;
                if let Some(&owner) = self.occupancy.get(&nc)
                    && owner != id
                    && !members.contains(&owner)
                {
                    return Err(PatchError::Occupied(nc));
                }
            }
        }
        for &id in &members {
            let md = self.modules.get_mut(&id).unwrap(); // PANIC-OK: 不变量——成员 id 派生自 occupancy，必在 self.modules
            for &c in &md.cells {
                self.occupancy.remove(&c);
            }
            md.origin = md.origin + delta;
            for c in md.cells.iter_mut() {
                *c = *c + delta;
            }
            for w in md.mounts.iter_mut() {
                w.cell = w.cell + delta;
            }
        }
        // 借用结束后统一重插（与权威 translate 同为两段式）
        for &id in &members {
            let cells = self.modules[&id].cells.clone();
            for c in cells {
                self.occupancy.insert(c, id);
            }
        }
        self.invalidate_candidates();
        Ok(())
    }

    /// ModuleDamaged 直应用：权威已算好剩余 hp，镜像照抄。
    pub fn patch_damage(&mut self, id: ModuleId, hp: u32) -> Result<(), PatchError> {
        let Some(md) = self.modules.get_mut(&id) else {
            return Err(PatchError::UnknownModule(id));
        };
        md.hp = hp;
        // 血量变更同样 bump（与 damage_module 的缓存防呆语义一致）
        self.invalidate_candidates();
        Ok(())
    }

    /// ConnectionDamaged 直应用（残余 #4 已知边界闭环）：同键下每条
    /// 平行边的剩余强度按事件 `strengths` 序赋值（权威 damage_connection
    /// 对整键统一磨损后 retain 保序，镜像边序与权威共享构建实现，逐条
    /// 对位）。边键缺失 / 条数不符 = 漂移信号，按错误返回触发全量兜底。
    pub fn patch_connection_damaged(
        &mut self,
        a: ModuleId,
        b: ModuleId,
        strengths: &[f32],
    ) -> Result<(), PatchError> {
        let key = (a.min(b), a.max(b));
        let Some(edges) = self.edges.get_mut(&key) else {
            return Err(PatchError::UnknownModule(key.0));
        };
        if edges.len() != strengths.len() {
            return Err(PatchError::UnknownModule(key.0));
        }
        for (edge, &s) in edges.iter_mut().zip(strengths) {
            edge.strength = s;
        }
        // 强度变化改变判定语义（挂点强度进入伤害体系），与 damage_connection
        // 的缓存防呆一致
        self.invalidate_candidates();
        Ok(())
    }

    /// Fragmented 直应用：连接断裂碎片组归零（无模块死亡）+ 移除断开的
    /// 边键。清单来自权威 newly_fragmented/reconcile_islands 的产出；
    /// `broken` 来自事件（断边两端几何上仍贴着，镜像无法靠几何重推，
    /// 必须显式携带；(0,0) 缺省值按 no-op 处理——该键不可能真实存在）。
    pub fn patch_fragment(
        &mut self,
        broken: (ModuleId, ModuleId),
        fragments: &[Vec<ModuleId>],
    ) -> Result<(), PatchError> {
        if broken.0 != 0 || broken.1 != 0 {
            self.edges
                .remove(&(broken.0.min(broken.1), broken.0.max(broken.1)));
        }
        for comp in fragments {
            for &fid in comp {
                let Some(md) = self.modules.get_mut(&fid) else {
                    return Err(PatchError::UnknownModule(fid));
                };
                let old = md.vehicle;
                md.vehicle = 0;
                if old != 0 {
                    self.island_vehicles.remove(&old);
                }
            }
        }
        if !fragments.is_empty() || broken != (0, 0) {
            self.invalidate_candidates();
        }
        Ok(())
    }

    /// IslandPromoted 直应用：成员归属新载具 + island_vehicles 入账 +
    /// 边表全车重建（成员此前是散落态无边，与权威 `promote_island` 一致）。
    pub fn patch_island_promoted(
        &mut self,
        vehicle: VehicleId,
        modules: &[ModuleId],
    ) -> Result<(), PatchError> {
        if modules.is_empty() {
            return Err(PatchError::UnknownVehicle(vehicle));
        }
        for &mid in modules {
            let Some(md) = self.modules.get_mut(&mid) else {
                return Err(PatchError::UnknownModule(mid));
            };
            md.vehicle = vehicle;
        }
        self.island_vehicles.insert(vehicle);
        self.rebuild_edges_for_vehicle(vehicle);
        self.next_vehicle = self.next_vehicle.max(vehicle.saturating_add(1));
        self.invalidate_candidates();
        Ok(())
    }

    /// ModuleMoved 直应用：散落模块逻辑格平移（权威仅对 vehicle=0 发射；
    /// 补丁按 `set_module_origin` 同语义处理两种归属以保持对称）。
    pub fn patch_module_moved(&mut self, id: ModuleId, origin: Vec3i) -> Result<(), PatchError> {
        let Some(md) = self.modules.get(&id) else {
            return Err(PatchError::UnknownModule(id));
        };
        let vehicle = md.vehicle;
        let delta = origin - md.origin;
        if delta == Vec3i(0, 0, 0) {
            return Ok(());
        }
        let new_cells: Vec<Vec3i> = md.cells.iter().map(|&c| c + delta).collect();
        for &c in &new_cells {
            if let Some(&owner) = self.occupancy.get(&c)
                && owner != id
            {
                return Err(PatchError::Occupied(c));
            }
        }
        let md = self.modules.get_mut(&id).unwrap(); // PANIC-OK: 不变量——入参 id 由调用方 contains_key 守卫
        for &c in &md.cells {
            self.occupancy.remove(&c);
        }
        md.origin = origin;
        md.cells = new_cells;
        for w in md.mounts.iter_mut() {
            w.cell = w.cell + delta;
        }
        for &c in &md.cells {
            self.occupancy.insert(c, id);
        }
        if vehicle != 0 {
            self.rebuild_edges_for_vehicle(vehicle);
        } else {
            // 散落件之间本无边；清一次是幂等防御（与 set_module_origin 对齐）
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
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::module::{Category, Face, MountMask, MountPoint, Shape};
    use crate::rotation::rotated_local_cells;

    fn def(id: &str, dims: [u32; 3]) -> crate::module::ModuleDef {
        crate::module::ModuleDef {
            value: 0,
            script: None,
            id: id.into(),
            name: id.into(),
            corp: "nexus".into(),
            category: Category::Structure,
            mass: 10.0,
            hp: 100,
            shape: Shape::Block { dims },
            mount_points: Face::ALL
                .iter()
                .map(|&f| MountPoint {
                    cell: Vec3i(0, 0, 0),
                    face: f,
                    accepts: MountMask::Any,
                    strength: 100.0,
                    layer: 0,
                })
                .collect(),
            tags: vec![],
            model_path: None,
            drive: None,
            armor: None,
        }
    }

    fn register_all(a: &mut Assembly) {
        a.register(def("nexus.b", [1, 1, 1]));
    }

    /// 权威操作 → 事件（与 server 发射逻辑同构）→ 镜像补丁，全序列跑完
    /// 后比较权威与镜像的 SaveData 全字段（模块/边按规范序）。
    /// 规范化终态（SaveData 全字段，模块/边按序排列）——AHashMap 迭代序
    /// 跨实例不稳定，比较前必须排序
    type Canonical = (
        Vec<(u32, String, Vec3i, u8, u32, u32)>,
        Vec<(u32, u32, u8, u8, u32)>,
        Option<ModuleId>,
        u32,
        u32,
        Vec<u32>,
    );

    fn canonical(a: &Assembly) -> Canonical {
        let s = a.save();
        let mut modules: Vec<_> = s
            .modules
            .iter()
            .map(|m| {
                (
                    m.id,
                    m.def_id.clone(),
                    m.origin,
                    m.rotation,
                    m.vehicle,
                    m.hp,
                )
            })
            .collect();
        modules.sort_by_key(|m| m.0);
        let mut edges: Vec<_> = s
            .edges
            .iter()
            .map(|e| {
                (
                    e.a,
                    e.b,
                    e.face_a as u8,
                    e.face_b as u8,
                    e.strength.to_bits(),
                )
            })
            .collect();
        edges.sort_by_key(|e| (e.0, e.1, e.2, e.4));
        let mut islands: Vec<u32> = s.island_vehicles.clone();
        islands.sort_unstable();
        (modules, edges, s.root, s.next_id, s.next_vehicle, islands)
    }

    /// 断言权威与镜像终态逐字段一致（等价测试核心）
    fn assert_mirror_eq(auth: &Assembly, mirror: &Assembly) {
        assert_eq!(
            canonical(auth),
            canonical(mirror),
            "镜像补丁终态与权威 SaveData 不一致"
        );
    }

    #[test]
    fn patch_sequence_matches_authoritative_save() {
        let mut auth = Assembly::new();
        register_all(&mut auth);
        let mut mirror = Assembly::new();
        register_all(&mut mirror);
        let patch = |mirror: &mut Assembly, ev: Ev| apply(mirror, ev);

        // 1. root + 吸附 + 散落放置
        let r = auth.place_root("nexus.b", Vec3i(0, 0, 0), 0).unwrap();
        patch(&mut mirror, Ev::Placed(r, "nexus.b", Vec3i(0, 0, 0), 0, 1));
        let m = auth.place("nexus.b", Vec3i(1, 0, 0), 0).unwrap();
        patch(&mut mirror, Ev::Placed(m, "nexus.b", Vec3i(1, 0, 0), 0, 1));
        let f = auth.place_free("nexus.b", Vec3i(10, 10, 10), 0).unwrap();
        patch(
            &mut mirror,
            Ev::Placed(f, "nexus.b", Vec3i(10, 10, 10), 0, 0),
        );
        assert_mirror_eq(&auth, &mirror);

        // 2. 整车平移 + 散落件对齐 + 伤害
        assert!(auth.translate_vehicle(1, Vec3i(2, 0, 0)));
        patch(&mut mirror, Ev::Moved(1, Vec3i(2, 0, 0)));
        assert!(auth.set_module_origin(f, Vec3i(12, 10, 10)));
        patch(&mut mirror, Ev::ModuleMovedTo(f, Vec3i(12, 10, 10)));
        assert!(auth.damage_module(m, 30.0).unwrap().is_empty());
        patch(&mut mirror, Ev::Damaged(m, 70));
        // 2b. 连接磨损（未断开）：ConnectionDamaged 携带逐边剩余强度
        //（服务端广播侧就是从权威边表读剩余强度——测试同样读取）
        let wear_key = (r.min(m), r.max(m));
        assert!(
            auth.damage_connection(wear_key.0, wear_key.1, 5.0)
                .unwrap()
                .is_empty()
        );
        let strengths: Vec<f32> = auth
            .edges
            .get(&wear_key)
            .map(|es| es.iter().map(|e| e.strength).collect())
            .expect("未断开的边键必须仍在");
        patch(&mut mirror, Ev::ConnectionWorn(wear_key, strengths));
        assert_mirror_eq(&auth, &mirror);

        // 3. 桥接拆除 → 碎片归零（ModuleRemoved）。桥接对放 y=1 层，
        //    避免碎片 b2 贴住下一步 tail 的放置位（严格 place 拒绝贴散落件）
        let b1 = auth.place("nexus.b", Vec3i(3, 1, 0), 0).unwrap();
        patch(&mut mirror, Ev::Placed(b1, "nexus.b", Vec3i(3, 1, 0), 0, 1));
        let b2 = auth.place("nexus.b", Vec3i(3, 2, 0), 0).unwrap();
        patch(&mut mirror, Ev::Placed(b2, "nexus.b", Vec3i(3, 2, 0), 0, 1));
        let frags = auth.remove(b1).unwrap();
        patch(&mut mirror, Ev::Removed(b1, frags));
        assert_mirror_eq(&auth, &mirror);

        // 4. 散落件群 promote 成第二辆车（IslandPromoted）+ 岛车平移
        let i1 = auth.place_free("nexus.b", Vec3i(20, 0, 0), 0).unwrap();
        patch(
            &mut mirror,
            Ev::Placed(i1, "nexus.b", Vec3i(20, 0, 0), 0, 0),
        );
        let i2 = auth.place_free("nexus.b", Vec3i(21, 0, 0), 0).unwrap();
        patch(
            &mut mirror,
            Ev::Placed(i2, "nexus.b", Vec3i(21, 0, 0), 0, 0),
        );
        let (v2, comp) = auth.promote_island(i1).unwrap();
        patch(&mut mirror, Ev::Promoted(v2, comp));
        assert!(auth.translate_vehicle(v2, Vec3i(0, 3, 0)));
        patch(&mut mirror, Ev::Moved(v2, Vec3i(0, 3, 0)));
        assert_mirror_eq(&auth, &mirror);

        // 5. 边断开 → Fragmented（root 车尾整块脱落归零）
        let tail = auth.place("nexus.b", Vec3i(4, 0, 0), 0).unwrap();
        patch(
            &mut mirror,
            Ev::Placed(tail, "nexus.b", Vec3i(4, 0, 0), 0, 1),
        );
        let (key_a, key_b) = (m.min(tail), m.max(tail));
        let frags = auth.damage_connection(key_a, key_b, 100.0).unwrap();
        assert!(!frags.is_empty(), "断边应产生碎片");
        patch(&mut mirror, Ev::Fragmented((key_a, key_b), frags));
        assert_mirror_eq(&auth, &mirror);

        // 6. root 移除（root=None；root 车余部经碎片清单归零，与权威一致）
        let frags = auth.remove(r).unwrap();
        patch(&mut mirror, Ev::Removed(r, frags));
        assert_mirror_eq(&auth, &mirror);
    }

    /// 测试用事件载荷（与 voxel_protocol::WorldEvent 同构，core 不依赖协议）
    enum Ev {
        Placed(ModuleId, &'static str, Vec3i, u8, VehicleId),
        Removed(ModuleId, Vec<Vec<ModuleId>>),
        Moved(VehicleId, Vec3i),
        ModuleMovedTo(ModuleId, Vec3i),
        Damaged(ModuleId, u32),
        ConnectionWorn((ModuleId, ModuleId), Vec<f32>),
        Fragmented((ModuleId, ModuleId), Vec<Vec<ModuleId>>),
        Promoted(VehicleId, Vec<ModuleId>),
    }

    fn apply(a: &mut Assembly, ev: Ev) {
        match ev {
            Ev::Placed(id, d, o, r, v) => a.patch_place(id, d, o, r, v).unwrap(),
            Ev::Removed(id, frags) => a.patch_remove(id, &frags).unwrap(),
            Ev::Moved(v, delta) => a.patch_translate(v, delta).unwrap(),
            Ev::ModuleMovedTo(id, o) => a.patch_module_moved(id, o).unwrap(),
            Ev::Damaged(id, hp) => a.patch_damage(id, hp).unwrap(),
            Ev::ConnectionWorn(key, strengths) => a
                .patch_connection_damaged(key.0, key.1, &strengths)
                .unwrap(),
            Ev::Fragmented(broken, frags) => a.patch_fragment(broken, &frags).unwrap(),
            Ev::Promoted(v, modules) => a.patch_island_promoted(v, &modules).unwrap(),
        }
    }

    #[test]
    fn patch_place_rejects_overlap_duplicate_unknown_def() {
        let mut a = Assembly::new();
        register_all(&mut a);
        a.patch_place(0, "nexus.b", Vec3i(0, 0, 0), 0, 1).unwrap();
        // 占位冲突
        assert_eq!(
            a.patch_place(1, "nexus.b", Vec3i(0, 0, 0), 0, 1),
            Err(PatchError::Occupied(Vec3i(0, 0, 0)))
        );
        // id 重复
        assert_eq!(
            a.patch_place(0, "nexus.b", Vec3i(9, 9, 9), 0, 1),
            Err(PatchError::DuplicateModule(0))
        );
        // 未知定义（内容漂移信号）
        assert_eq!(
            a.patch_place(2, "mod.unknown", Vec3i(9, 9, 9), 0, 1),
            Err(PatchError::UnknownDef("mod.unknown".into()))
        );
    }

    #[test]
    fn patch_rejects_drifted_targets() {
        let mut a = Assembly::new();
        register_all(&mut a);
        // 未知模块/载具
        assert_eq!(a.patch_remove(7, &[]), Err(PatchError::UnknownModule(7)));
        assert_eq!(a.patch_damage(7, 50), Err(PatchError::UnknownModule(7)));
        assert_eq!(
            a.patch_translate(3, Vec3i(1, 0, 0)),
            Err(PatchError::UnknownVehicle(3))
        );
        assert_eq!(
            a.patch_module_moved(7, Vec3i(1, 1, 1)),
            Err(PatchError::UnknownModule(7))
        );
        assert_eq!(
            a.patch_island_promoted(3, &[7]),
            Err(PatchError::UnknownModule(7))
        );
        assert_eq!(
            a.patch_island_promoted(3, &[]),
            Err(PatchError::UnknownVehicle(3))
        );
        // 建两个独立散落件后：平移撞格 = 漂移信号
        a.patch_place(0, "nexus.b", Vec3i(0, 0, 0), 0, 0).unwrap();
        a.patch_place(1, "nexus.b", Vec3i(5, 0, 0), 0, 0).unwrap();
        assert_eq!(
            a.patch_module_moved(0, Vec3i(5, 0, 0)),
            Err(PatchError::Occupied(Vec3i(5, 0, 0)))
        );
    }

    #[test]
    fn patch_translate_rejects_foreign_overlap() {
        let mut a = Assembly::new();
        register_all(&mut a);
        // 载具 1（两格）与散落件（挡路）
        a.patch_place(0, "nexus.b", Vec3i(0, 0, 0), 0, 1).unwrap();
        a.patch_place(1, "nexus.b", Vec3i(1, 0, 0), 0, 1).unwrap();
        a.patch_place(2, "nexus.b", Vec3i(2, 0, 0), 0, 0).unwrap();
        assert_eq!(
            a.patch_translate(1, Vec3i(1, 0, 0)),
            Err(PatchError::Occupied(Vec3i(2, 0, 0)))
        );
        // 校验失败不动手：原状态原封不动（两阶段语义）
        assert_eq!(a.modules[&0].origin, Vec3i(0, 0, 0));
        assert_eq!(a.modules[&1].origin, Vec3i(1, 0, 0));
        // 反向平移畅通
        a.patch_translate(1, Vec3i(0, 0, -2)).unwrap();
        assert_eq!(a.modules[&0].origin, Vec3i(0, 0, -2));
    }

    #[test]
    fn patch_place_edges_match_authoritative_shape() {
        // 边构建共享实现的直接验证：同一几何，权威 place 与 patch_place
        // 产出的边表逐条相同（面方向约定/强度/归并键）
        let mut auth = Assembly::new();
        register_all(&mut auth);
        let mut mirror = Assembly::new();
        register_all(&mut mirror);
        let r = auth.place_root("nexus.b", Vec3i(0, 0, 0), 0).unwrap();
        mirror
            .patch_place(r, "nexus.b", Vec3i(0, 0, 0), 0, 1)
            .unwrap();
        let m = auth.place("nexus.b", Vec3i(1, 0, 0), 2).unwrap();
        mirror
            .patch_place(m, "nexus.b", Vec3i(1, 0, 0), 2, 1)
            .unwrap();
        assert_eq!(auth.edges, mirror.edges);
        // 散落件之间不建边
        let f = auth.place_free("nexus.b", Vec3i(10, 0, 0), 0).unwrap();
        mirror
            .patch_place(f, "nexus.b", Vec3i(10, 0, 0), 0, 0)
            .unwrap();
        assert!(auth.edges.len() == 1 && mirror.edges.len() == 1);
    }

    #[test]
    fn patch_place_derives_cells_like_rotation_pipeline() {
        // 非 1x1x1 + 非零旋转：cells 必须与权威 rotated_local_cells 管线一致
        let mut a = Assembly::new();
        a.register(def("nexus.l2", [2, 1, 1]));
        let mut mirror = Assembly::new();
        mirror.register(def("nexus.l2", [2, 1, 1]));
        let locals = mirror.defs["nexus.l2"].shape.local_cells();
        let want: Vec<Vec3i> = rotated_local_cells(&locals, 6)
            .into_iter()
            .map(|c| Vec3i(3, 4, 5) + c)
            .collect();
        mirror
            .patch_place(0, "nexus.l2", Vec3i(3, 4, 5), 6, 1)
            .unwrap();
        assert_eq!(mirror.modules[&0].cells, want);
        assert_eq!(mirror.root, Some(0), "新分配载具 id 的首个放置应立 root");
        assert_eq!(mirror.next_id, 1);
        assert_eq!(mirror.next_vehicle, 2);
    }

    #[test]
    fn patch_connection_damaged_rejects_drift() {
        // 边键缺失 / 条数不符 = 漂移信号 → 错误触发全量兜底（不得静默）
        let mut a = Assembly::new();
        a.register(def("nexus.b", [1, 1, 1]));
        let r = a.place_root("nexus.b", Vec3i(0, 0, 0), 0).unwrap();
        let m = a.place("nexus.b", Vec3i(1, 0, 0), 0).unwrap();
        let key = (r.min(m), r.max(m));
        // 条数不符（镜像边数与事件不符）
        assert_eq!(
            a.patch_connection_damaged(key.0, key.1, &[10.0, 20.0]),
            Err(PatchError::UnknownModule(key.0))
        );
        // 正常磨损后强度逐边照抄
        a.patch_connection_damaged(key.0, key.1, &[42.5]).unwrap();
        assert_eq!(a.edges[&key][0].strength, 42.5);
        // 边键缺失（已断开/未同步）
        a.edges.remove(&key);
        assert_eq!(
            a.patch_connection_damaged(key.0, key.1, &[42.5]),
            Err(PatchError::UnknownModule(key.0))
        );
    }
}
