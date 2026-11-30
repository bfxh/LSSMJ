//! 存档数据结构域（代行裁决 77 按域拆出，原 `assembly/save.rs` 473 生产行压在
//! 尺二冻结线 447 上）：`SaveData` 字段表 + 版本门 `check_schema` + 物理见证/
//! 经济/交换/基地/逐模块各型。装配侧的读写实现留在 `assembly/save.rs`。
//! 符号面不变：外部一律走 `crate::assembly::*`（mod.rs 整表 re-export）。

use std::collections::HashMap;

use super::{ModuleId, VehicleId};
use crate::module::{Face, Vec3i};
use serde::{Deserialize, Serialize};

/// 存档 schema 版本：物理/几何参数（轮径、悬挂、碰撞箱）变更会改变
/// 同结构存档的物理语义——旧档按新参数模拟会出现"车翻/穿地"等崩坏。
/// 加载时版本不符 → 拒绝（判据单源 [`SaveData::check_schema`]；server `restore`
/// 在动任何状态之前前置判一次，[`Assembly::load`](super::Assembly::load) 再兜底
/// 钉一次——app 快照落镜像走后者，两条路同一条尺）。
/// ⚠ bump 本常数 = 存量存档按设计集体失效：要么同时写迁移，要么在 DECISIONS
/// 明示接受丢档（同 schema 内加字段请靠 `#[serde(default)]`，不要动版本号）。
pub const SCHEMA_VERSION: u32 = 2;

/// 存档数据（serde 可序列化为 RON）。原为收敛桥比对而派生的 PartialEq
/// 已随桥删除（MIGRATION §阶段4）——权威单源后无跨端比对需求。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SaveData {
    /// schema 版本；旧存档无此字段 → 反序列化为 0 → 加载方拒绝
    #[serde(default)]
    pub schema: u32,
    pub root: Option<ModuleId>,
    pub next_id: ModuleId,
    pub next_vehicle: VehicleId,
    /// 孤岛载具 id（旧存档无此字段 → 空集，全部回退散落，不炸）
    #[serde(default)]
    pub island_vehicles: Vec<VehicleId>,
    pub modules: Vec<SavedModule>,
    pub edges: Vec<SavedEdge>,
    /// Optional in the wire format so saves made before physics was added
    /// continue to load.
    #[serde(default)]
    pub physics: PhysicsState,
    /// 经济/制造/进度状态（阶段9）：按玩家名记账。旧存档无此字段 →
    /// 全缺省（creative=true），零行为变化。装配权威不解释此值，存储并
    /// 随存档/快照往返；解释权在 server（裁决：状态变更只经命令入口）。
    #[serde(default)]
    pub economy: EconomyData,
    /// 世界种子（裁决㊳ 势力基地布局与需求轮换的确定性派生源）：世界创建时
    /// 定一次，之后只随存档/快照往返。0 = 未定（加载方据此生成）。
    #[serde(default)]
    pub seed: u64,
    /// 势力基地（物理交易场：接收区 + 输出口，裁决㊳）。世界创建时由 seed
    /// 确定性生成；势力 id 由 content 注册表解释（未知势力 = 基地不运作）。
    #[serde(default)]
    pub bases: Vec<FactionBase>,
    /// 物物交换运行时（裁决㊳）：各势力当前供需清单与轮换游标。
    #[serde(default)]
    pub trade: TradeData,
    /// 权威参考真值状态（P1 存档补全，2026-09-09）：每台载具的 sim 位姿/速度/
    /// 朝向单列——物理见证（[`PhysicsBodyState`]）是客户端上报的 opaque 结构
    /// （无朝向、且无见证时不新增条目），权威状态必须自己随档往返。旧档无此
    /// 字段 → 空表（回退见证/质心锚，行为不变）。按 vehicle id 排序写。
    #[serde(default)]
    pub vehicle_sim: Vec<SavedSimState>,
}

impl SaveData {
    /// 存档版本门（AUDIT-V2 P2-5，代行裁决 77）：判据**单源**在此。两处调用——
    /// `Server::restore` 第一行（动地形/植被/经济/装配之前判，拒了就是原样世界）、
    /// `Assembly::load` 第一行（兜底：app 快照落镜像经此，未来任何新载入路径绕不开）。
    ///
    /// 只认 `schema == SCHEMA_VERSION`：SCHEMA_VERSION 的语义就是「物理/几何参数
    /// 变更会改变同结构存档的模拟语义」（见其注释），版本不符的档按本加载器硬跑
    /// = 车翻/穿地，且读一次再把新版语义写成旧版格式 → 丢数据。同版本内后加的字段
    /// 一律 `#[serde(default)]`，旧档零破坏由那条机制负责，不归版本门。
    pub fn check_schema(&self) -> Result<(), String> {
        if self.schema != SCHEMA_VERSION {
            return Err(format!(
                "存档版本 v{} 与本加载器支持的 v{SCHEMA_VERSION} 不符，拒绝加载（缺版本标记 = v0）",
                self.schema
            ));
        }
        Ok(())
    }
}

/// 一台载具的权威参考真值快照（[`SaveData::vehicle_sim`] 条目）
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SavedSimState {
    pub vehicle: VehicleId,
    pub position: [f32; 3],
    pub velocity: [f32; 3],
    pub yaw: f32,
    pub yaw_rate: f32,
    /// 存档瞬间的物理触地门（P1c：Rapier 端口的悬挂接地）。读档首个 tick 的
    /// sim.step 在悬挂回填之前就消费它——不随档往返，骑行高度（轮底贴地，
    /// 车底悬解析面上方）会被缺省解析式误判成悬空，丢一 tick 牵引（水平
    /// 速度漂 ~0.03 m/s，读档侧轨迹永久偏移）。旧档无此字段 → None（回退
    /// 解析判定，行为与改前一致）
    #[serde(default)]
    pub grounded: Option<bool>,
}

/// 势力基地（裁决㊳）：接收区是一个逻辑格 AABB 竖井（覆盖地形起伏），
/// 模块锚定格落在区内即视为送达；输出口是报酬模块的弹出格。
/// 装配权威不解释势力语义，存储并随存档/快照往返。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct FactionBase {
    /// 势力 id（content 注册表 factions 解释）
    pub faction: String,
    /// 接收区最小角（格坐标）
    pub origin: Vec3i,
    /// 接收区尺寸（格，x/y/z）
    pub size: Vec3i,
    /// 输出口格（报酬模块弹出点，紧贴接收区）
    pub output: Vec3i,
}

/// 物物交换运行时（裁决㊳，随存档与快照往返）。
/// - `rotation`：势力 id → 需求池轮换游标（确定性抽取 seed+游标+槽位）。
/// - `active`：势力 id → 当前供需清单。已交进度（got）不入档——验货 =
///   接收区实时扫描，读档后按物理世界现况重算。
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct TradeData {
    #[serde(default)]
    pub rotation: HashMap<String, u32>,
    #[serde(default)]
    pub active: HashMap<String, Vec<SavedDemand>>,
}

/// 一条生效中的供需条目（裁决㊳）。`item` 为 `tag:xxx`（def 的 tags 任一
/// 匹配）或 def id；`reward` 为 (def id, 数量)；`standing` 为成交关系增量。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SavedDemand {
    pub item: String,
    pub want: u32,
    #[serde(default)]
    pub reward: Vec<(String, u32)>,
    #[serde(default = "default_demand_standing")]
    pub standing: i32,
}

fn default_demand_standing() -> i32 {
    10
}

/// 经济/制造/进度数据（随存档与快照往返）。
/// - `creative`：创造模式开关（默认 true）。false = 生存：放置从库存扣件、
///   拿起返还、制造消耗材料。
/// - `standing`：玩家名 → (势力 id → 关系值)（裁决㊳ 物物交换）。
///   用名字而非会话 id——会话 id 随重连漂移。
/// - `stock`：玩家名 → (def id → 库存件数)。
/// - `learned`：玩家名 → 已研得配方 id 列表（进度骨架 = 配方前置链 DAG）。
/// - `vehicle_owner`：载具 id → 玩家名（死亡回库存的记账键，2026-09-10）：
///   载具模块被打毁时按 def 回车主库存——「死了要在物品栏里拿出驾驶舱
///   重建」是用户定案。旧档无此字段 → 空表（无主车载具毁件不回账）。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EconomyData {
    #[serde(default = "default_creative")]
    pub creative: bool,
    #[serde(default)]
    pub standing: HashMap<String, HashMap<String, i32>>,
    #[serde(default)]
    pub stock: HashMap<String, HashMap<String, u32>>,
    #[serde(default)]
    pub learned: HashMap<String, Vec<String>>,
    #[serde(default)]
    pub vehicle_owner: HashMap<u32, String>,
}

impl Default for EconomyData {
    fn default() -> Self {
        Self {
            creative: true,
            standing: HashMap::new(),
            stock: HashMap::new(),
            learned: HashMap::new(),
            vehicle_owner: HashMap::new(),
        }
    }
}

fn default_creative() -> bool {
    true
}

/// Runtime physical state persisted alongside an assembly.
/// Arrays keep the save format stable without coupling it to a math crate.
/// （保留 PartialEq：core 存档往返测试有相等断言）
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PhysicsState {
    pub position: [f32; 3],
    pub linear_velocity: [f32; 3],
    pub angular_velocity: [f32; 3],
    #[serde(default)]
    pub fragment_ids: Vec<Vec<ModuleId>>,
    #[serde(default)]
    pub driver_id: Option<ModuleId>,
    #[serde(default)]
    pub bodies: Vec<PhysicsBodyState>,
}

/// State for one dynamic vehicle or detached fragment body.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PhysicsBodyState {
    pub vehicle_id: VehicleId,
    #[serde(default)]
    pub fragment_id: Option<ModuleId>,
    pub position: [f32; 3],
    pub linear_velocity: [f32; 3],
    pub angular_velocity: [f32; 3],
}

impl PhysicsBodyState {
    pub fn new(
        vehicle_id: VehicleId,
        fragment_id: Option<ModuleId>,
        position: [f32; 3],
        linear_velocity: [f32; 3],
        angular_velocity: [f32; 3],
    ) -> Self {
        Self {
            vehicle_id,
            fragment_id,
            position,
            linear_velocity,
            angular_velocity,
        }
    }
}

impl PhysicsState {
    /// Creates a state containing one rigid body while retaining the legacy
    /// top-level representation used by older callers.
    pub fn with_body(body: PhysicsBodyState) -> Self {
        Self {
            bodies: vec![body],
            ..Self::default()
        }
    }
}

impl Default for PhysicsState {
    fn default() -> Self {
        Self {
            bodies: Vec::new(),
            position: [0.0; 3],
            linear_velocity: [0.0; 3],
            angular_velocity: [0.0; 3],
            fragment_ids: Vec::new(),
            driver_id: None,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SavedModule {
    pub id: ModuleId,
    pub def_id: String,
    pub origin: Vec3i,
    pub rotation: u8,
    pub vehicle: VehicleId,
    /// Optional for backwards-compatible loading of old saves.
    #[serde(default)]
    pub hp: u32,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SavedEdge {
    pub a: ModuleId,
    pub b: ModuleId,
    pub face_a: Face,
    pub face_b: Face,
    pub strength: f32,
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::assembly::Assembly;

    fn save_at(schema: u32) -> SaveData {
        let mut data = Assembly::new().save();
        data.schema = schema;
        data
    }

    /// 版本门真值表（P2-5）：只认 SCHEMA_VERSION 那一点——0（缺标记）、
    /// 更旧、更新三侧全拒。变异复算：判据由 `!=` 改 `<`（放行旧档）→
    /// `SCHEMA_VERSION-1` 那一格红；改 `>`（放行新档）→ `+1` 那一格红。
    #[test]
    fn schema_gate_accepts_only_current_version() {
        assert!(save_at(SCHEMA_VERSION).check_schema().is_ok());
        for bad in [0, SCHEMA_VERSION + 1, SCHEMA_VERSION - 1] {
            let err = save_at(bad)
                .check_schema()
                .err()
                .unwrap_or_else(|| panic!("v{bad} 必须拒"));
            assert!(
                err.contains("版本") && err.contains(&bad.to_string()),
                "{err}"
            );
        }
    }

    /// 兜底判点：`Assembly::load` 自己也拒——app 快照落镜像经此，
    /// 未来任何新载入路径绕不开同一条尺。变异复算：删掉 load 首行 → 红。
    #[test]
    fn assembly_load_refuses_foreign_schema_itself() {
        let mut a = Assembly::new();
        assert!(
            a.load(save_at(SCHEMA_VERSION)).is_ok(),
            "同版本空档必须放行"
        );
        let mut b = Assembly::new();
        assert!(b.load(save_at(SCHEMA_VERSION + 1)).is_err());
    }
}
