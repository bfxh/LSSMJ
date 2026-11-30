//! 伤害与碎片：移除、模块/连接伤害、碎片判定与孤岛一致性收尾。
use super::{Assembly, ModuleId, VehicleId};
use ahash::{AHashMap, AHashSet};

impl Assembly {
    /// 一次性邻接表：BFS 前置 O(E) 构建，把"每访问一个节点就全表扫边"
    /// 的 O(V·E) 降为 O(V+E)。大场景碰撞伤害事件的吞吐瓶颈即在此。
    fn adjacency(&self) -> AHashMap<ModuleId, Vec<ModuleId>> {
        let mut adj: AHashMap<ModuleId, Vec<ModuleId>> =
            AHashMap::with_capacity(self.modules.len());
        for &(a, b) in self.edges.keys() {
            adj.entry(a).or_default().push(b);
            adj.entry(b).or_default().push(a);
        }
        adj
    }

    /// 移除模块 → 返回【本次新产生的】碎片组（未连 root 的连通分量；root 允许移除）。
    /// 语义关键：只返回与旧 root 连通、事件后断开的分量——已存在的散落件/孤岛车
    /// 不会被重复列入（否则 app 层标记 Debris 会把它们物理炸落）。
    /// 碎片归零由 core 内聚完成，调用方只需处理返回值（标 Debris）。
    #[allow(clippy::result_unit_err)]
    pub fn remove(&mut self, id: ModuleId) -> Result<Vec<Vec<ModuleId>>, ()> {
        let was_root_car = self.root_component();
        let removed_root = Some(id) == self.root;
        if removed_root {
            self.root = None;
        }
        let Some(md) = self.modules.remove(&id) else {
            return Err(());
        };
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
        // root 被移除（拿起/打毁）≠ 整车解体（SPEC-CAB-AND-DEATH §2.1
        // 用户定案：「舱被打掉车当场瘫在那」——泰拉式语义）。余下车体选举
        // 新 root 接管（最大连通分量内最大 id，与驾驶舱大脑选举同族
        // 「id 最大接管」，零额外记账）；无余件则 root 保持 None。
        // 事故考古（2026-09-10 P0-1/P0-3）：旧实现把余件全部归零为散落件
        // ——「拿起/打毁 root → 整车解体为散件 + 面板未组装」的单点根因，
        // 任何一次误伤 root 的磕碰都会引爆整车。
        if removed_root && let Some(new_root) = self.elect_root_in(&was_root_car) {
            self.root = Some(new_root);
        }
        let mut fragments = self.newly_fragmented(&was_root_car);
        self.reconcile_islands(&mut fragments);
        self.invalidate_candidates();
        Ok(fragments)
    }

    /// 对模块造成伤害；HP 降至零时移除模块，并返回断裂出的碎片组。
    /// 伤害规则数据化（阶段16）：def 级 armor.resist 乘数在此统一生效——
    /// 碰撞/脚本/未来武器全部经此通道，mod 配重甲不用改任何调用方。
    #[allow(clippy::result_unit_err)]
    pub fn damage_module(&mut self, id: ModuleId, damage: f32) -> Result<Vec<Vec<ModuleId>>, ()> {
        if !damage.is_finite() || damage < 0.0 {
            return Err(());
        }
        let resist = self
            .modules
            .get(&id)
            .and_then(|md| self.defs.get(&md.def_id))
            .and_then(|d| d.armor.as_ref())
            .map_or(1.0, |a| a.resist);
        let Some(md) = self.modules.get_mut(&id) else {
            return Err(());
        };
        md.hp = (md.hp as f32 - damage * resist).max(0.0).round() as u32;
        if md.hp == 0 {
            self.remove(id)
        } else {
            // 血量变更同样递增结构版本（缓存防呆要求：任何会改变
            // 游戏判定语义的状态变化都 bump，杜绝陈旧缓存穿帮）
            self.invalidate_candidates();
            Ok(Vec::new())
        }
    }

    /// 对模块间的连接造成伤害；连接强度降至零时断开连接，并返回碎片组。
    #[allow(clippy::result_unit_err)]
    pub fn damage_connection(
        &mut self,
        a: ModuleId,
        b: ModuleId,
        damage: f32,
    ) -> Result<Vec<Vec<ModuleId>>, ()> {
        if !damage.is_finite() || damage < 0.0 {
            return Err(());
        }
        // 快照必须在任何结构变更【之前】——否则断开的模块不在"旧 root 车集合"里，
        // 新碎片判定会把它漏成空集（真碎片凭空消失）
        let was_root_car = self.root_component();
        let key = (a.min(b), a.max(b));
        let Some(edges) = self.edges.get_mut(&key) else {
            return Err(());
        };
        for edge in edges.iter_mut() {
            edge.strength = (edge.strength - damage).max(0.0);
        }
        edges.retain(|edge| edge.strength > 0.0);
        if edges.is_empty() {
            self.edges.remove(&key);
            let mut fragments = self.newly_fragmented(&was_root_car);
            self.reconcile_islands(&mut fragments);
            // 边表变化 = 结构语义变化：缓存防呆要求 bump 版本
            self.invalidate_candidates();
            return Ok(fragments);
        }
        // 强度变化同样改变判定语义（挂点强度进入伤害体系）
        self.invalidate_candidates();
        Ok(Vec::new())
    }

    /// 当前与 root 连通的模块集合（root 不存在时为空——任何事件都不会"新产生"碎片）
    pub(super) fn root_component(&self) -> AHashSet<ModuleId> {
        let Some(r) = self.root else {
            return AHashSet::new();
        };
        let adj = self.adjacency();
        let mut seen = AHashSet::from([r]);
        let mut q = std::collections::VecDeque::from([r]);
        while let Some(cur) = q.pop_front() {
            for nb in adj.get(&cur).into_iter().flatten() {
                if seen.insert(*nb) {
                    q.push_back(*nb);
                }
            }
        }
        seen
    }

    /// 事件后调用：只把"原本连着 root、现在断开"的分量视为新碎片并归零。
    /// 存量散落件与其他孤岛车（从未连 root）永不出现在结果里。
    /// 返回值 = **实际被归零**的分量（岛车豁免项不再进入列表——镜像补丁
    /// 对 fragments 是无条件归零的，旧实现把豁免项也广播出去 = 镜像散掉
    /// 权威仍持有的车，只能等下一次全量自愈；2026-09-10 对齐修复）。
    fn newly_fragmented(&mut self, before_root_car: &AHashSet<ModuleId>) -> Vec<Vec<ModuleId>> {
        let frags: Vec<Vec<ModuleId>> = self
            .connected_components()
            .into_iter()
            .filter(|comp| self.root.is_none_or(|r| !comp.contains(&r)))
            .filter(|comp| comp.iter().any(|m| before_root_car.contains(m)))
            .collect();
        zero_fragment_vehicles(self, frags)
    }

    /// root 被移除后的接管选举：只在「原 root 车」的分量里选——最大连通
    /// 分量内最大 id 者接管（与大脑选举「id 最大接管」同族）；无余件返回
    /// None（世界回到无根态，放置策略照常放行新立根）。
    /// pub(super)：镜像补丁 patch_remove 需同参重演（等价测试背书）。
    pub(super) fn elect_root_in(&self, candidates: &AHashSet<ModuleId>) -> Option<ModuleId> {
        self.connected_components()
            .into_iter()
            .filter(|comp| comp.iter().any(|m| candidates.contains(m)))
            .max_by_key(|comp| (comp.len(), comp.iter().copied().max().unwrap_or(0)))
            .and_then(|comp| comp.into_iter().max())
    }

    /// 岛车一致性收尾：任何岛车若因断边裂成多个【边连通】分量，整体解散
    /// （全部归零、从 island_vehicles 移除）并把解散件并入 fragments。
    /// 判据必须用边连通而非格邻接——两个相邻格子断边后几何上仍贴着，
    /// 但逻辑上已不属一辆车（否则违反 I3 且物理会瞬移拖拽游离半体）。
    fn reconcile_islands(&mut self, fragments: &mut Vec<Vec<ModuleId>>) {
        let islands: Vec<VehicleId> = self.island_vehicles.iter().copied().collect();
        if islands.is_empty() {
            return;
        }
        let adj = self.adjacency();
        for v in islands {
            let members: AHashSet<ModuleId> = self
                .modules
                .iter()
                .filter(|(_, md)| md.vehicle == v)
                .map(|(id, _)| *id)
                .collect();
            if members.is_empty() {
                self.island_vehicles.remove(&v);
                continue;
            }
            // 边连通分量（限定在岛内成员中）；起点任取一个成员即可
            let start = *members.iter().next().unwrap(); // PANIC-OK: 不变量——上方 is_empty 守卫 continue 保证 members 非空
            let mut seen: AHashSet<ModuleId> = AHashSet::from([start]);
            let mut q = std::collections::VecDeque::from([start]);
            while let Some(cur) = q.pop_front() {
                for nb in adj.get(&cur).into_iter().flatten() {
                    if members.contains(nb) && seen.insert(*nb) {
                        q.push_back(*nb);
                    }
                }
            }
            if seen.len() == members.len() {
                continue;
            } // 完整，不动
            // 断裂 → 解散
            self.island_vehicles.remove(&v);
            let dissolved: Vec<ModuleId> = members.into_iter().collect();
            for mid in &dissolved {
                if let Some(md) = self.modules.get_mut(mid) {
                    md.vehicle = 0;
                }
            }
            fragments.push(dissolved);
        }
    }

    /// damage_module 的语义别名，便于调用方表达“受击”。
    #[allow(clippy::result_unit_err)]
    pub fn apply_damage(&mut self, id: ModuleId, damage: f32) -> Result<Vec<Vec<ModuleId>>, ()> {
        self.damage_module(id, damage)
    }

    /// 全图连通分量（BFS，邻接表 O(V+E)）
    fn connected_components(&self) -> Vec<Vec<ModuleId>> {
        let adj = self.adjacency();
        let mut visited: AHashSet<ModuleId> = AHashSet::new();
        let mut out = Vec::new();
        for &start in self.modules.keys() {
            if visited.contains(&start) {
                continue;
            }
            let mut comp = vec![start];
            visited.insert(start);
            let mut q = std::collections::VecDeque::from([start]);
            while let Some(n) = q.pop_front() {
                for nb in adj.get(&n).into_iter().flatten() {
                    if visited.insert(*nb) {
                        comp.push(*nb);
                        q.push_back(*nb);
                    }
                }
            }
            out.push(comp);
        }
        out
    }

    pub fn detect_fragments(&self) -> Vec<Vec<ModuleId>> {
        // 岛车（玩家主动 promote 的第二辆车）不是碎片：与
        // newly_fragmented 的豁免语义保持一致，否则 root=None 时
        // detect_fragments 会把玩家第二辆车整个判成碎片物理炸落
        let not_island = |comp: &Vec<ModuleId>| {
            !comp.iter().any(|&m| {
                self.modules
                    .get(&m)
                    .map(|md| self.island_vehicles.contains(&md.vehicle))
                    .unwrap_or(false)
            })
        };
        match self.root {
            Some(root) => {
                // 与 root 连通的部分是主体；其余每个连通分量都是碎片
                self.connected_components()
                    .into_iter()
                    .filter(|comp| !comp.contains(&root) && not_island(comp))
                    .collect()
            }
            None => {
                // root 已移除（无驾驶舱即无载具）：所有连通分量都转为碎片
                self.connected_components()
                    .into_iter()
                    .filter(not_island)
                    .collect()
            }
        }
    }
    /// 泰拉科技式碰撞伤害：相对速度 × min(双方质量)
    pub fn impact_damage(relative_speed: f32, self_mass: f32, other_mass: f32) -> f32 {
        relative_speed * self_mass.min(other_mass)
    }
}

/// 碎片归属内聚：core 返回碎片组的同时就地归零 vehicle，
/// 断裂部分必然脱离幽灵载具；碎片内部边保留（整块一起散落）。
/// 孤岛载具（island_vehicles，玩家主动 promote 的第二辆车）豁免——
/// 不因别的组件的拆除而被误判成碎片归零。
/// 返回**实际归零**的分量列表（豁免项剔除）：广播与镜像补丁只应看到
/// 真被归零的碎片（2026-09-10 镜像不对称修复）。
fn zero_fragment_vehicles(asm: &mut Assembly, fragments: Vec<Vec<ModuleId>>) -> Vec<Vec<ModuleId>> {
    let mut zeroed = Vec::with_capacity(fragments.len());
    for comp in fragments {
        let island = comp.iter().any(|fid| {
            asm.modules
                .get(fid)
                .map(|md| asm.island_vehicles.contains(&md.vehicle))
                .unwrap_or(false)
        });
        if island {
            continue;
        }
        for fid in &comp {
            if let Some(md) = asm.modules.get_mut(fid) {
                md.vehicle = 0;
            }
        }
        zeroed.push(comp);
    }
    zeroed
}
