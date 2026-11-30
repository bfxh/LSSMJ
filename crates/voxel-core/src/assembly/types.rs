//! 装配核心类型：模块数据/边/挂点/放置错误与探针结果。
use super::VehicleId;
use crate::module::{Face, MountMask, Vec3i};
use serde::{Deserialize, Serialize};
pub const DEFAULT_EDGE_STRENGTH: f32 = 100.0;
/// 边强度 = 连接双方挂点强度的较小值（挂点 strength 进入血量体系，
/// 美术配"易断挂点"不再静默无效）；任一方缺挂点时取有值方，都没有用默认值。
pub(super) fn mount_edge_strength<'a>(
    new_mounts: impl Iterator<Item = &'a WorldMount>,
    face: Face,
    cell: Vec3i,
    nb_mounts: impl Iterator<Item = &'a WorldMount>,
) -> f32 {
    let n_face = face.opposite();
    let nc = n_face.neighbor(cell);
    let a = new_mounts
        .into_iter()
        .find(|w| w.cell == cell && w.face == face)
        .map(|w| w.strength);
    let b = nb_mounts
        .into_iter()
        .find(|w| w.cell == nc && w.face == n_face)
        .map(|w| w.strength);
    match (a, b) {
        (Some(x), Some(y)) => x.min(y),
        (s, t) => s.or(t).unwrap_or(DEFAULT_EDGE_STRENGTH),
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Edge {
    pub face_a: Face,
    pub face_b: Face,
    pub strength: f32,
}

#[derive(Debug, Clone)]
pub struct WorldMount {
    pub cell: Vec3i,
    pub face: Face,
    pub accepts: MountMask,
    pub strength: f32,
    pub layer: u8,
}

#[derive(Debug, Clone)]
pub struct ModuleData {
    pub def_id: String,
    pub origin: Vec3i,
    pub rotation: u8,
    pub cells: Vec<Vec3i>,
    pub mounts: Vec<WorldMount>,
    pub vehicle: VehicleId,
    /// Runtime hit points.  This is intentionally kept separate from ModuleDef.hp,
    /// which is the maximum HP supplied by the module definition.
    pub hp: u32,
}

#[derive(Debug, Clone, PartialEq)]
pub enum PlaceError {
    Overlap { cell: Vec3i },
    NoConnection,
    InvalidRotation(u8),
    UnknownDef(String),
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum ProbeResult {
    Snap,        // 可吸附（连接点匹配，同一载具）
    Attach(u32), // 可并入其他载具（落到对方挂点上会收养为目标载具）
    Free,        // 可散落放置（没有非零载具连接点匹配，也不重叠）
}
