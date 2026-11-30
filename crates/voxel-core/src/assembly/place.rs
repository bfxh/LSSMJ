//! 放置路径：严格吸附/自由散落/并入载具/根模块/孤岛提升。
use super::types::mount_edge_strength;
use super::{Assembly, Edge, ModuleData, ModuleId, PlaceError, ProbeResult, VehicleId};
use crate::module::{Face, Vec3i};
use crate::rotation::rotated_local_cells;
use ahash::AHashSet;

impl Assembly {
    pub fn place_root(
        &mut self,
        def_id: &str,
        origin: Vec3i,
        rot: u8,
    ) -> Result<ModuleId, PlaceError> {
        if self.root.is_some() {
            return Err(PlaceError::Overlap { cell: origin });
        }
        let id = self.place_inner(def_id, origin, rot, true, true, None)?;
        self.root = Some(id);
        Ok(id)
    }

    pub fn place(&mut self, def_id: &str, origin: Vec3i, rot: u8) -> Result<ModuleId, PlaceError> {
        if self.root.is_none() {
            return Err(PlaceError::NoConnection);
        }
        self.place_inner(def_id, origin, rot, false, false, None)
    }

    /// 以指定载具身份严格吸附放置（V33：同一载具才吸附）
    pub fn place_with_vehicle(
        &mut self,
        def_id: &str,
        origin: Vec3i,
        rot: u8,
        vehicle: VehicleId,
    ) -> Result<ModuleId, PlaceError> {
        if self.root.is_none() {
            return Err(PlaceError::NoConnection);
        }
        self.place_inner(def_id, origin, rot, false, false, Some(vehicle))
    }

    /// 将自由放置的模块提升为 root（无 root 时可设）
    #[allow(clippy::result_unit_err)]
    pub fn set_root(&mut self, id: ModuleId) -> Result<(), ()> {
        if self.root.is_some() {
            return Err(());
        }
        if !self.modules.contains_key(&id) {
            return Err(());
        }
        if self.modules[&id].vehicle == 0 {
            let v = self.next_vehicle.max(1);
            // saturating：恶意存档 next_vehicle=u32::MAX 时 +1 溢出
            // （debug panic / release 回绕 0 与现存载具撞 id 合并）
            self.next_vehicle = v.saturating_add(1);
            self.modules.get_mut(&id).unwrap().vehicle = v; // PANIC-OK: 不变量——上方 contains_key 守卫保证 id 存在
        }
        self.root = Some(id);
        self.invalidate_candidates();
        Ok(())
    }

    /// 把独立组件提升为新载具（不改动现有 root）。
    /// 这是玩法路径上"造第二辆车"的唯一入口：
    /// 散落件群先搭成型（连成一体），再 promote。组件里已含 root 时拒绝。
    /// 组件按"格邻接"计算——散落件间没有边记录，但有真实接触面。
    /// 提升后重建该载具的边表（挂点强度生效），保证悬挂/伤害一致。
    /// 成功返回 (新载具 id, 成员清单)——清单随 `IslandPromoted` 事件下发，
    /// 客户端镜像补丁直应用归属与边表重建（增量同步，阶段 5b 残余 #4）。
    #[allow(clippy::result_unit_err)]
    pub fn promote_island(&mut self, id: ModuleId) -> Result<(VehicleId, Vec<ModuleId>), ()> {
        let comp = self.cell_adjacent_component(id).ok_or(())?;
        if let Some(r) = self.root
            && comp.contains(&r)
        {
            return Err(());
        }
        // 格邻接组件无 vehicle 边界：散件贴着岛车（第二辆车）时会把
        // 整辆岛车吸进组件、全体改 vehicle=新 id——静默吞并相邻载具。
        // 组件里出现任何已归属载具的成员即拒绝。
        if comp.iter().any(|&m| {
            self.modules
                .get(&m)
                .map(|md| md.vehicle != 0)
                .unwrap_or(false)
        }) {
            return Err(());
        }
        let v = self.next_vehicle.max(1);
        self.next_vehicle = v.saturating_add(1);
        self.island_vehicles.insert(v);
        for mid in &comp {
            if let Some(md) = self.modules.get_mut(mid) {
                md.vehicle = v;
            }
        }
        // 组件里的连接此前是散落态（无边），现在以正式载具身份重建。
        // 全员已同属 vehicle v，一次全车重建即等价——旧代码按成员逐个重建
        // 是 N 次 O(V) 幂等重复（O(V²) 冗余，大组件 promote 卡顿元凶之一）
        self.rebuild_edges_for_vehicle(v);
        // 载具归属全变：候选缓存语义已变，必须失效（缓存防呆要求）
        self.invalidate_candidates();
        // 成员清单确定性输出（源自哈希集迭代，顺序不稳定）：IslandPromoted
        // 广播载荷与测试断言都需要规范序
        let mut comp = comp;
        comp.sort_unstable();
        Ok((v, comp))
    }

    /// id 所在的连通分量（按格子 6 邻接触 BFS，与边无关）；id 不存在时返回 None。
    /// 标准格子 BFS：从 frontier 每格只探 6 邻居的 occupancy 哈希查找，
    /// O(V)——旧实现每轮全表扫 occupancy 直到不再增长，最坏 O(N·V)，
    /// 大场景按 B 键成立载具时卡顿（性能尺子 perf_promote_island_bfs_scale 护航）。
    pub(super) fn cell_adjacent_component(&self, id: ModuleId) -> Option<Vec<ModuleId>> {
        let mut seen_cells: AHashSet<Vec3i> =
            self.modules.get(&id)?.cells.iter().copied().collect();
        let mut seen_modules: AHashSet<ModuleId> = AHashSet::from([id]);
        let mut frontier: Vec<Vec3i> = seen_cells.iter().copied().collect();
        let dirs = [
            Vec3i(1, 0, 0),
            Vec3i(-1, 0, 0),
            Vec3i(0, 1, 0),
            Vec3i(0, -1, 0),
            Vec3i(0, 0, 1),
            Vec3i(0, 0, -1),
        ];
        let mut i = 0;
        while i < frontier.len() {
            let cell = frontier[i];
            i += 1;
            for d in dirs {
                let nc = cell + d;
                if seen_cells.contains(&nc) {
                    continue;
                }
                if let Some(&owner) = self.occupancy.get(&nc) {
                    seen_cells.insert(nc);
                    if seen_modules.insert(owner) {
                        frontier.extend(self.modules[&owner].cells.iter().copied());
                    }
                }
            }
        }
        Some(seen_modules.into_iter().collect())
    }

    /// 下一次分配的载具 id（测试/诊断用）
    pub fn peek_next_vehicle(&self) -> VehicleId {
        self.next_vehicle
    }

    /// 自由放置：未连接/无 root 也可放（V3：碎片/未连接模块可随意放）
    pub fn place_free(
        &mut self,
        def_id: &str,
        origin: Vec3i,
        rot: u8,
    ) -> Result<ModuleId, PlaceError> {
        self.place_inner(def_id, origin, rot, false, true, None)
    }

    /// 以指定身份自由放置（散落，不继承载具）
    pub fn place_free_with_vehicle(
        &mut self,
        def_id: &str,
        origin: Vec3i,
        rot: u8,
        _vehicle: VehicleId,
    ) -> Result<ModuleId, PlaceError> {
        self.place_inner(def_id, origin, rot, false, true, None)
    }

    /// 并入相邻载具放置（跨车搬件/新块贴车）：采纳唯一的非零目标载具。
    /// 必须存在真实连接（挂点互认的接触面）——零连接时 Err(NoConnection)，
    /// 绝不静默变成散落（防止"ESC 归队假装成功"）。
    pub fn place_attach(
        &mut self,
        def_id: &str,
        origin: Vec3i,
        rot: u8,
    ) -> Result<ModuleId, PlaceError> {
        if !matches!(
            self.probe_place_with_vehicle(def_id, origin, rot, 0),
            Ok(ProbeResult::Snap | ProbeResult::Attach(_))
        ) {
            return Err(PlaceError::NoConnection);
        }
        self.place_inner(def_id, origin, rot, false, true, None)
    }

    pub(super) fn place_inner(
        &mut self,
        def_id: &str,
        origin: Vec3i,
        rot: u8,
        is_root: bool,
        allow_unconnected: bool,
        incoming_vehicle: Option<VehicleId>,
    ) -> Result<ModuleId, PlaceError> {
        if rot >= 24 {
            return Err(PlaceError::InvalidRotation(rot));
        }
        let def = self
            .defs
            .get(def_id)
            .cloned()
            .ok_or_else(|| PlaceError::UnknownDef(def_id.into()))?;
        let locals = def.shape.local_cells();
        // 空占用格防线：dims>64 等非法 shape 的 local_cells() 静默返回空，
        // 旧实现放行 0 格模块 → vehicle_center 的 (max-min+1) i32 溢出 panic
        if locals.is_empty() {
            return Err(PlaceError::UnknownDef(def_id.into()));
        }
        let cells: Vec<Vec3i> = rotated_local_cells(&locals, rot)
            .into_iter()
            .map(|c| origin + c)
            .collect();
        for &c in &cells {
            if self.occupancy.contains_key(&c) {
                return Err(PlaceError::Overlap { cell: c });
            }
        }

        let mounts = self.compute_world_mounts(&def, origin, rot);

        let conns = self.compute_connections(&def, &cells, &mounts);
        if !is_root && !allow_unconnected && conns.is_empty() {
            return Err(PlaceError::NoConnection);
        }

        let vehicle = if is_root {
            let v = self.next_vehicle.max(1);
            self.next_vehicle = v + 1;
            v
        } else if conns.is_empty() {
            0
        } else {
            // V33：只有同一载具才吸附；散落模块（vehicle=0）不可作为吸附目标
            let mut target: Option<VehicleId> = None;
            let mut ok = true;
            for (_, nb, _) in &conns {
                let nbv = self.modules[nb].vehicle;
                // 自由放置允许贴散落模块（仍按散落放）；严格放置拒绝
                if nbv == 0 {
                    if allow_unconnected {
                        continue;
                    }
                    ok = false;
                    break;
                }
                match incoming_vehicle {
                    // vehicle=0 表示新建/未归属模块，可吸附并继承任一单一目标载具。
                    Some(v) if v != 0 && v != nbv => {
                        ok = false;
                        break;
                    }
                    _ => {}
                }
                match target {
                    Some(t) if t != nbv => {
                        ok = false;
                        break;
                    }
                    None => target = Some(nbv),
                    _ => {}
                }
            }
            if !ok {
                return Err(PlaceError::NoConnection);
            }
            target.unwrap_or(0)
        };

        let id = self.next_id;
        // saturating + 撞 id 守卫：恶意存档 next_id=u32::MAX 时 +1 溢出
        // （debug panic / release 回绕 0 与现存模块撞 id）
        self.next_id = self.next_id.saturating_add(1);
        if self.modules.contains_key(&id) {
            return Err(PlaceError::Overlap { cell: origin });
        }
        self.modules.insert(
            id,
            ModuleData {
                def_id: def_id.into(),
                origin,
                rotation: rot,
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
        self.invalidate_candidates();
        Ok(id)
    }

    /// 新模块的连接边构建（权威 `place_inner` 与镜像补丁
    /// `patch_place` 共享——两条路径必须产出逐条相同的边表，
    /// 这是增量同步等价性的根基）。
    /// 前置：模块已插入 self.modules（vehicle 取自插入后的数据）。
    /// 散落模块（vehicle=0）之间不建立载具边。
    pub(super) fn build_edges_for_new_module(
        &mut self,
        id: ModuleId,
        conns: &[(Face, ModuleId, Vec3i)],
    ) {
        if self.modules[&id].vehicle == 0 {
            return;
        }
        for (face, nb, cell) in conns {
            // 借用而非克隆：strength 算完迭代器即弃，entry 的可变借用不冲突
            let nb_mounts = self.modules[nb].mounts.iter();
            let strength =
                mount_edge_strength(self.modules[&id].mounts.iter(), *face, *cell, nb_mounts);
            // face_a 统一为"小 id 模块朝向大 id 模块的面"，与
            // rebuild_edges_for_vehicle 的既有约定一致。
            // 旧实现恒用新模块视角：新模块 id 更大时（常态），
            // place 与 rebuild 两条路径对同一条边记录的方向相反
            let (fa, fb) = if *nb < id {
                (face.opposite(), *face)
            } else {
                (*face, face.opposite())
            };
            self.edges
                .entry((id.min(*nb), id.max(*nb)))
                .or_default()
                .push(Edge {
                    face_a: fa,
                    face_b: fb,
                    strength,
                });
        }
    }
}
