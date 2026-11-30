//! 连接判定：世界挂点计算、单面匹配、三态探针、候选吸附缓存。
use super::{Assembly, ModuleData, ModuleId, PlaceError, ProbeResult, VehicleId, WorldMount};
use crate::module::{Face, ModuleDef, Vec3i};
use crate::rotation::{rotated_local_cells, rotated_local_coord, rotations_24};
use ahash::AHashSet;

impl Assembly {
    pub(super) fn compute_world_mounts(
        &self,
        def: &ModuleDef,
        origin: Vec3i,
        rot: u8,
    ) -> Vec<WorldMount> {
        let locals = def.shape.local_cells();
        let m = rotations_24()[(rot % 24) as usize];
        let occ: AHashSet<Vec3i> = rotated_local_cells(&locals, rot)
            .into_iter()
            .map(|c| origin + c)
            .collect();
        let mut out = Vec::new();
        for mp in &def.mount_points {
            let wcell = origin + rotated_local_coord(&locals, mp.cell, rot);
            let wface = m.apply_to_face(mp.face);
            // 连接点只对外暴露面；被本模块占用的相邻面不生成挂点
            if occ.contains(&wface.neighbor(wcell)) {
                continue;
            }
            out.push(WorldMount {
                cell: wcell,
                face: wface,
                accepts: mp.accepts.clone(),
                strength: mp.strength,
                layer: mp.layer,
            });
        }
        out
    }

    /// 单面连接判定：挂点互认（含 MountMask + layer）或无挂点结构件默认连
    pub(super) fn connection_matches(
        &self,
        new_def: &ModuleDef,
        new_mounts: &[WorldMount],
        nb_md: &ModuleData,
        c: Vec3i,
        face: Face,
    ) -> bool {
        let nc = face.neighbor(c);
        let nface = face.opposite();
        let nb_def = &self.defs[&nb_md.def_id];
        let new_here: Vec<&WorldMount> = new_mounts
            .iter()
            .filter(|w| w.cell == c && w.face == face)
            .collect();
        let tgt_here: Vec<&WorldMount> = nb_md
            .mounts
            .iter()
            .filter(|w| w.cell == nc && w.face == nface)
            .collect();
        // 无挂点不允许连接；必须双方都有匹配挂点
        if new_here.is_empty() || tgt_here.is_empty() {
            return false;
        }
        for n in &new_here {
            for t in &tgt_here {
                if n.layer != 0 && t.layer != 0 && n.layer != t.layer {
                    continue;
                }
                if !n.accepts.accepts(nb_def.category, &nb_def.tags) {
                    continue;
                }
                if !t.accepts.accepts(new_def.category, &new_def.tags) {
                    continue;
                }
                return true;
            }
        }
        false
    }

    /// 收集全部有效连接（probe 与 place 共用同一判定，避免预览骗人）
    pub(super) fn compute_connections(
        &self,
        def: &ModuleDef,
        cells: &[Vec3i],
        mounts: &[WorldMount],
    ) -> Vec<(Face, ModuleId, Vec3i)> {
        let mut conns = Vec::new();
        for &c in cells {
            for face in Face::ALL {
                let nc = face.neighbor(c);
                if let Some(&nb) = self.occupancy.get(&nc) {
                    let nb_md = &self.modules[&nb];
                    if self.connection_matches(def, mounts, nb_md, c, face) {
                        conns.push((face, nb, c));
                    }
                }
            }
        }
        conns
    }

    /// 放置校验（不修改状态）：Ok(true)=可吸附，Ok(false)=散落放置，Err=非法
    pub fn probe_place(
        &self,
        def_id: &str,
        origin: Vec3i,
        rot: u8,
    ) -> Result<ProbeResult, PlaceError> {
        self.probe_place_with_vehicle(def_id, origin, rot, 0)
    }

    /// 带载具身份的放置校验：同一载具 Snap，跨载具 Attach(目标)，纯散落 Free。
    /// 判定与 place_inner 完全同源，预览不再骗人。
    pub fn probe_place_with_vehicle(
        &self,
        def_id: &str,
        origin: Vec3i,
        rot: u8,
        vehicle: VehicleId,
    ) -> Result<ProbeResult, PlaceError> {
        if rot >= 24 {
            return Err(PlaceError::InvalidRotation(rot));
        }
        let def = self
            .defs
            .get(def_id)
            .ok_or_else(|| PlaceError::UnknownDef(def_id.into()))?;
        let locals = def.shape.local_cells();
        let cells: Vec<Vec3i> = rotated_local_cells(&locals, rot)
            .into_iter()
            .map(|c| origin + c)
            .collect();
        for &c in &cells {
            if self.occupancy.contains_key(&c) {
                return Err(PlaceError::Overlap { cell: c });
            }
        }
        let mounts = self.compute_world_mounts(def, origin, rot);
        let conns = self.compute_connections(def, &cells, &mounts);
        let mut targets: AHashSet<VehicleId> = AHashSet::new();
        let mut touches_scatter = false;
        for (_, nb, _) in &conns {
            let nbv = self.modules[nb].vehicle;
            if nbv == 0 {
                touches_scatter = true;
            } else {
                targets.insert(nbv);
            }
        }
        // 两个及以上不同目标载具：任何放置路径都无法满足
        if targets.len() >= 2 {
            return Err(PlaceError::NoConnection);
        }
        match targets.into_iter().next() {
            None => Ok(ProbeResult::Free),
            Some(target) => {
                // 仅散落件邻居不算吸附（严格路径拒绝 v0 邻居）
                if !touches_scatter && (vehicle == 0 || vehicle == target) {
                    Ok(ProbeResult::Snap)
                } else {
                    Ok(ProbeResult::Attach(target))
                }
            }
        }
    }

    /// 可吸附目标挂点（世界格+面），供渲染层高亮蓝点/红框
    pub fn snap_targets(
        &self,
        def_id: &str,
        origin: Vec3i,
        rot: u8,
        vehicle: VehicleId,
    ) -> Vec<(Vec3i, Face)> {
        let Some(def) = self.defs.get(def_id) else {
            return Vec::new();
        };
        if rot >= 24 {
            return Vec::new();
        }
        let locals = def.shape.local_cells();
        let cells: Vec<Vec3i> = rotated_local_cells(&locals, rot)
            .into_iter()
            .map(|c| origin + c)
            .collect();
        let mounts = self.compute_world_mounts(def, origin, rot);
        let conns = self.compute_connections(def, &cells, &mounts);
        let mut out = Vec::new();
        let mut seen = std::collections::HashSet::new();
        for (face, nb, c) in conns {
            let nb_md = &self.modules[&nb];
            if nb_md.vehicle == 0 {
                continue;
            }
            if vehicle != 0 && vehicle != nb_md.vehicle {
                continue;
            }
            let nface = face.opposite();
            let target_cell = face.neighbor(c);
            for w in &nb_md.mounts {
                if w.cell == target_cell && w.face == nface && seen.insert((w.cell, w.face)) {
                    out.push((w.cell, w.face));
                }
            }
        }
        out
    }

    /// 全部候选吸附位置（世界格 + 旋转）：只要与装配存在连接（挂点匹配）就生成候选。
    /// per-def 缓存 + 版本号强校验：version 不匹配立即重算，宁可多算不可错算。
    /// 输出顺序确定性：按模块 id 升序遍历——app 层对同分候选"先到先得"，
    /// 随机哈希序会让同一瞄准点跨运行/哈希重排后吸到不同格或不同旋转。
    pub fn snap_candidates(&self, def_id: &str) -> Vec<(Vec3i, u8)> {
        if let Ok(guard) = self.candidates_cache.lock()
            && let Some((version, cached)) = guard.get(def_id)
            && *version == self.structure_version
        {
            return cached.clone();
        }
        let out = self.snap_candidates_uncached(def_id);
        if let Ok(mut guard) = self.candidates_cache.lock() {
            guard.insert(def_id.to_string(), (self.structure_version, out.clone()));
        }
        out
    }

    pub(super) fn snap_candidates_uncached(&self, def_id: &str) -> Vec<(Vec3i, u8)> {
        let Some(def) = self.defs.get(def_id) else {
            return Vec::new();
        };
        let locals = def.shape.local_cells();
        let mut out = Vec::new();
        let mut seen = std::collections::HashSet::new();
        let mut ids: Vec<ModuleId> = self.modules.keys().copied().collect();
        ids.sort_unstable();
        for mid in ids {
            let md = &self.modules[&mid];
            let occ_md: std::collections::HashSet<Vec3i> = md.cells.iter().copied().collect();
            for &wc in &md.cells {
                for wf in Face::ALL {
                    let target = wc + wf.dir();
                    if occ_md.contains(&target) {
                        continue;
                    } // 内部面跳过
                    for rot in 0..24u8 {
                        for &lc in &locals {
                            for face in Face::ALL {
                                if rotations_24()[rot as usize].apply_to_face(face) != wf.opposite()
                                {
                                    continue;
                                }
                                let origin = target - rotated_local_coord(&locals, lc, rot);
                                let mut ok = true;
                                for cl in &locals {
                                    let wcell = origin + rotated_local_coord(&locals, *cl, rot);
                                    if self.occupancy.contains_key(&wcell) {
                                        ok = false;
                                        break;
                                    }
                                }
                                if !ok {
                                    continue;
                                }
                                if self.contact_connects(def, md, lc, face, wc, wf)
                                    && seen.insert((origin, rot))
                                {
                                    out.push((origin, rot));
                                }
                            }
                        }
                    }
                }
            }
        }
        out
    }

    pub(super) fn invalidate_candidates(&mut self) {
        if let Ok(mut guard) = self.candidates_cache.lock() {
            guard.clear();
        }
        // 版本号防呆核心：所有结构变更路径都经由这里递增版本，
        // 即使某处忘了清缓存，读取侧 version 不匹配也会自动弃用
        self.structure_version = self.structure_version.wrapping_add(1);
    }

    /// 单接触面连接判定（与 compute_connections 语义一致）：双方挂点互认，或双方无挂点且都结构件
    #[allow(clippy::too_many_arguments)]
    pub(super) fn contact_connects(
        &self,
        new_def: &ModuleDef,
        nb_md: &ModuleData,
        lc: Vec3i,
        face: Face,
        wc: Vec3i,
        wf: Face,
    ) -> bool {
        // 与 connection_matches 同构的多挂点互判：同一 cell+face 可定义多个
        // 不同 accepts/layer 的挂点，只取首个匹配会让"候选生成判定 ⊂ 放置
        // 判定"——合法吸附位置不出现在 snap_candidates（预览骗人的镜像 bug）
        let new_here: Vec<&crate::module::MountPoint> = new_def
            .mount_points
            .iter()
            .filter(|mp| mp.cell == lc && mp.face == face)
            .collect();
        let tgt_here: Vec<&WorldMount> = nb_md
            .mounts
            .iter()
            .filter(|w| w.cell == wc && w.face == wf)
            .collect();
        if new_here.is_empty() || tgt_here.is_empty() {
            return false;
        }
        let nb = &self.defs[&nb_md.def_id];
        let (nb_category, nb_tags) = (nb.category, nb.tags.as_slice());
        for n in &new_here {
            for t in &tgt_here {
                if n.layer != 0 && t.layer != 0 && n.layer != t.layer {
                    continue;
                }
                if !n.accepts.accepts(nb_category, nb_tags) {
                    continue;
                }
                if !t.accepts.accepts(new_def.category, &new_def.tags) {
                    continue;
                }
                return true;
            }
        }
        false
    }
}

#[cfg(test)]
mod snap_determinism_tests {
    use super::*;
    use crate::module::{Category, MountMask, MountPoint, Shape};

    fn block_def(id: &str) -> ModuleDef {
        ModuleDef {
            value: 0,
            script: None,
            id: id.into(),
            name: id.into(),
            corp: "nexus".into(),
            category: Category::Structure,
            mass: 10.0,
            hp: 100,
            shape: Shape::Block { dims: [1, 1, 1] },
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

    /// 候选序列确定性：旧实现按 AHashMap 随机序遍历模块生成候选，
    /// app 层对同分候选"先到先得"——同一瞄准点跨运行/哈希重排后
    /// 会吸附到不同的格或旋转（"指哪吸哪"漂移的根因之一）。
    #[test]
    fn snap_candidates_order_deterministic() {
        let mut a = Assembly::new();
        a.register(block_def("nexus.b"));
        let _root = a.place_root("nexus.b", Vec3i(0, 0, 0), 0).unwrap();
        let _m1 = a.place("nexus.b", Vec3i(1, 0, 0), 0).unwrap();
        let c1 = a.snap_candidates("nexus.b");
        assert!(!c1.is_empty());
        // 头号候选必须来自 id 最小的 root 模块、按其 cells×Face::ALL
        // 顺序的首个暴露面（Top 邻格，rot 0）——修复前随机时而是 m1 的候选
        assert_eq!(c1[0], (Vec3i(0, 1, 0), 0));
        // 插入+移除无关模块强制 rehash 后，候选序列必须原样复现
        let far = a.place_free("nexus.b", Vec3i(50, 0, 50), 0).unwrap();
        a.remove(far).unwrap();
        let c2 = a.snap_candidates("nexus.b");
        assert_eq!(c1, c2, "候选顺序不得随哈希布局漂移");
    }
}
