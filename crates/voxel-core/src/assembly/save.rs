//! 存档读写实现（`Assembly::save` / `Assembly::load`）：装配态 ↔ `SaveData`。
//! 数据结构与版本门在 `assembly/save_state.rs`（代行裁决 77 按域拆）。

use super::{
    Assembly, EconomyData, Edge, ModuleData, ModuleId, PhysicsState, SCHEMA_VERSION, SaveData,
    SavedEdge, SavedModule, TradeData, Vec3i, VehicleId,
};
use crate::rotation::rotated_local_cells;

/// 一次 `Assembly::load` 做了多少次**自愈**（AUDIT-V2 P2-14）。
///
/// 为什么要有这个结构：清洗分支（悬空边 / 跨车边 / 幽灵边 / 悬空 root / 死孤岛）
/// 过去全是 `continue` 一句不留痕——「读档后少了几条边、root 换了人」与
/// 「档本来就长这样」在外部完全同形，玩家车少一节、服务端权威变化无人可见。
/// 这里只**计数**，不改变自愈语义（自愈本身是对的：坏档不炸世界）。
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct LoadRepairs {
    /// 端点缺模块的边（存档里引用了不存在的模块 id）
    pub edges_dangling: u32,
    /// 跨车载具或散落（vehicle 0）的边
    pub edges_cross_vehicle: u32,
    /// 幽灵边：两端同车但几何上无 6 邻接触面（会隔空打碎远处的车）
    pub edges_ghost: u32,
    /// 悬空 root 的回退：Some((存档里的坏 id, 实际采用的 id))
    pub root_replaced: Option<(ModuleId, ModuleId)>,
    /// 存档声明但已无模块归属的孤岛 id 数
    pub islands_dropped: u32,
}

impl LoadRepairs {
    /// 一条没动 ⇒ 世界与存档逐字段同形，载入方可以不打日志
    pub fn is_quiet(&self) -> bool {
        *self == Self::default()
    }

    /// 一行摘要（供两个载入入口各自打点：core 无日志依赖，调用方决定打哪儿）
    pub fn summary(&self) -> String {
        let mut parts = Vec::new();
        if self.edges_dangling > 0 {
            parts.push(format!("丢弃悬空边 {}", self.edges_dangling));
        }
        if self.edges_cross_vehicle > 0 {
            parts.push(format!("丢弃跨车/散落边 {}", self.edges_cross_vehicle));
        }
        if self.edges_ghost > 0 {
            parts.push(format!("丢弃幽灵边 {}", self.edges_ghost));
        }
        if let Some((from, to)) = self.root_replaced {
            parts.push(format!("root 悬空，回退到模块 {to}（存档值 {from}）"));
        }
        if self.islands_dropped > 0 {
            parts.push(format!("丢弃无归属孤岛 {}", self.islands_dropped));
        }
        parts.join(" · ")
    }
}

impl Assembly {
    /// 存档数据（模块/边/root/自增 id，模块定义由注册表重建）
    pub fn save(&self) -> SaveData {
        SaveData {
            schema: SCHEMA_VERSION,
            seed: 0,
            bases: Vec::new(),
            trade: TradeData::default(),
            vehicle_sim: Vec::new(),
            root: self.root,
            next_id: self.next_id,
            next_vehicle: self.next_vehicle,
            island_vehicles: self.island_vehicles.iter().copied().collect(),
            modules: self
                .modules
                .iter()
                .map(|(id, m)| SavedModule {
                    id: *id,
                    def_id: m.def_id.clone(),
                    origin: m.origin,
                    rotation: m.rotation,
                    vehicle: m.vehicle,
                    hp: m.hp,
                })
                .collect(),
            edges: self
                .edges
                .iter()
                .flat_map(|((a, b), es)| {
                    es.iter().map(move |e| SavedEdge {
                        a: *a,
                        b: *b,
                        face_a: e.face_a,
                        face_b: e.face_b,
                        strength: e.strength,
                    })
                })
                .collect(),
            physics: PhysicsState::default(),
            // 经济状态不在装配内（属服务端域），save() 只填缺省；
            // Server::world_save() 覆写为当前值
            economy: EconomyData::default(),
        }
    }

    /// 从存档恢复（要求 defs 已注册）。
    /// 原子语义：先在临时结构中完整构建，全部成功后才提交——
    /// 旧实现边构建边写 self，中途失败留下半残废世界且不可恢复。
    /// 返回 [`LoadRepairs`]：本次丢了几条边 / root 是否换了人（P2-14，不再静默）。
    pub fn load(&mut self, data: SaveData) -> Result<LoadRepairs, String> {
        // 版本门兜底（P2-5）：两个载入入口已在动状态前判过一次，这里再钉一次——
        // 未来任何直接调 load 的新路径都绕不开同一条尺。
        data.check_schema()?;
        let mut repairs = LoadRepairs::default();
        self.invalidate_candidates();
        let mut modules: ahash::AHashMap<ModuleId, ModuleData> = ahash::AHashMap::new();
        let mut occupancy: ahash::AHashMap<Vec3i, ModuleId> = ahash::AHashMap::new();
        let mut edges: ahash::AHashMap<(ModuleId, ModuleId), Vec<Edge>> = ahash::AHashMap::new();
        let max_id = data.modules.iter().map(|m| m.id).max().unwrap_or(0);
        let next_id = data.next_id.max(max_id.saturating_add(1));
        let mut next_vehicle = data.next_vehicle.max(1);
        let mut island_vehicles = ahash::AHashSet::new();
        for v in data.island_vehicles {
            island_vehicles.insert(v);
        }
        for m in data.modules {
            // 重复 id：第二个模块覆盖第一个，但第一个的 occupancy 已写入
            // → 幽灵占用格永久残留（place 永远 Overlap、remove 清不掉）
            if modules.contains_key(&m.id) {
                return Err(format!("重复模块 id: {}", m.id));
            }
            if m.rotation >= 24 {
                return Err(format!("非法旋转: {}", m.rotation));
            }
            let def = self
                .defs
                .get(&m.def_id)
                .cloned()
                .ok_or_else(|| format!("未知模块定义: {}", m.def_id))?;
            let locals = def.shape.local_cells();
            if locals.is_empty() {
                return Err(format!("模块定义无占用格: {}", m.def_id));
            }
            let cells: Vec<Vec3i> = rotated_local_cells(&locals, m.rotation)
                .into_iter()
                .map(|c| m.origin + c)
                .collect();
            for &c in &cells {
                if occupancy.contains_key(&c) {
                    return Err(format!("加载重叠: {:?}", c));
                }
            }
            let mounts = self.compute_world_mounts(&def, m.origin, m.rotation);
            modules.insert(
                m.id,
                ModuleData {
                    def_id: m.def_id.clone(),
                    origin: m.origin,
                    rotation: m.rotation,
                    cells: cells.clone(),
                    mounts,
                    vehicle: m.vehicle,
                    // hp was added after the original save format. A missing (or
                    // legacy zero) value means a fresh module at definition HP.
                    // clamp：恶意存档 hp:999999 不允许绕过 def.hp 上限
                    hp: if m.hp == 0 { def.hp } else { m.hp.min(def.hp) },
                },
            );
            for &c in &cells {
                occupancy.insert(c, m.id);
            }
        }
        // ---- 防御性清洗：坏存档/手工编辑不再延迟爆雷 ----
        // 悬空边、跨车边、以及【无真实接触面的幽灵边】全部丢弃。
        // 幽灵边危害：damage_connection 对它造成伤害 → newly_fragmented
        // 把早已分离（仅靠幽灵边"连着"）的模块判为新碎片归零——隔空打碎远处的车。
        for e in data.edges {
            let (Some(ma), Some(mb)) = (modules.get(&e.a), modules.get(&e.b)) else {
                repairs.edges_dangling += 1;
                continue;
            };
            if ma.vehicle != mb.vehicle || ma.vehicle == 0 {
                repairs.edges_cross_vehicle += 1;
                continue;
            }
            // 几何接触校验：两端必须真的存在 6 邻接触格对。
            // 用纯邻接判定而非 face 方向——历史存档里 place/rebuild 两条
            // 路径曾以相反视角记录 face_a，方向校验会误杀合法旧档的边
            let b_cells: ahash::AHashSet<Vec3i> = mb.cells.iter().copied().collect();
            let touching = ma.cells.iter().any(|&ca| {
                b_cells.contains(&(ca + Vec3i(1, 0, 0)))
                    || b_cells.contains(&(ca + Vec3i(-1, 0, 0)))
                    || b_cells.contains(&(ca + Vec3i(0, 1, 0)))
                    || b_cells.contains(&(ca + Vec3i(0, -1, 0)))
                    || b_cells.contains(&(ca + Vec3i(0, 0, 1)))
                    || b_cells.contains(&(ca + Vec3i(0, 0, -1)))
            });
            if !touching {
                repairs.edges_ghost += 1;
                continue;
            }
            edges
                .entry((e.a.min(e.b), e.a.max(e.b)))
                .or_default()
                .push(Edge {
                    face_a: e.face_a,
                    face_b: e.face_b,
                    strength: e.strength,
                });
        }
        // 悬空 root：回退到最小 id 的已归属模块（保持"有 root"不变量，
        // 避免 root=None 时下一次破坏事件把全场判成碎片散落）
        let fallback_root = || {
            modules
                .iter()
                .filter(|(_, m)| m.vehicle != 0)
                .map(|(id, _)| *id)
                .min()
        };
        let root = match data.root {
            Some(rid) if modules.contains_key(&rid) => Some(rid),
            Some(rid) => {
                let fb = fallback_root();
                if let Some(fb) = fb {
                    repairs.root_replaced = Some((rid, fb));
                }
                fb
            }
            None => fallback_root(),
        };
        // next_vehicle 至少高于现存最大载具 id，防止分配出的 id 撞上现存岛屿
        let max_vehicle = modules.values().map(|m| m.vehicle).max().unwrap_or(0);
        next_vehicle = next_vehicle.max(max_vehicle.saturating_add(1)).max(1);
        // 孤岛清洗：只保留现存模块实际归属的孤岛 id（坏存档自愈）
        let live_vehicles: ahash::AHashSet<VehicleId> =
            modules.values().map(|m| m.vehicle).collect();
        let islands_before = island_vehicles.len();
        island_vehicles.retain(|v| live_vehicles.contains(v));
        repairs.islands_dropped = (islands_before - island_vehicles.len()) as u32;
        // ---- 全部校验通过，原子提交 ----
        self.modules = modules;
        self.occupancy = occupancy;
        self.edges = edges;
        self.root = root;
        self.next_id = next_id;
        self.next_vehicle = next_vehicle;
        self.island_vehicles = island_vehicles;
        Ok(repairs)
    }
}
