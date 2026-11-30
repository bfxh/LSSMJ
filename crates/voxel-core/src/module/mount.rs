//! 六面 / 引擎类别 / 挂点互认掩码 / 连接点 / 占用形状——模块几何与挂接语义。

use serde::{Deserialize, Serialize};

use crate::grid::Vec3i;

/// 六面
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum Face {
    Top,
    Bottom,
    North,
    South,
    East,
    West,
}

impl Face {
    pub const ALL: [Face; 6] = [
        Face::Top,
        Face::Bottom,
        Face::North,
        Face::South,
        Face::East,
        Face::West,
    ];
    pub fn dir(self) -> Vec3i {
        match self {
            Face::Top => Vec3i(0, 1, 0),
            Face::Bottom => Vec3i(0, -1, 0),
            Face::North => Vec3i(0, 0, -1),
            Face::South => Vec3i(0, 0, 1),
            Face::East => Vec3i(1, 0, 0),
            Face::West => Vec3i(-1, 0, 0),
        }
    }
    pub fn opposite(self) -> Face {
        match self {
            Face::Top => Face::Bottom,
            Face::Bottom => Face::Top,
            Face::North => Face::South,
            Face::South => Face::North,
            Face::East => Face::West,
            Face::West => Face::East,
        }
    }
    pub fn neighbor(self, cell: Vec3i) -> Vec3i {
        let d = self.dir();
        Vec3i(cell.0 + d.0, cell.1 + d.1, cell.2 + d.2)
    }
}

/// 模块类别：引擎保留七类（各挂注册标准 check_category + 渲染/物理语义）。
/// mod 扩展分组不进这里——用 ModuleDef.tags + MountMask::OnlyTags/NotTags
/// 自由命名表达（阶段24 类别开放）；category 字段可省略（默认结构）
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
pub enum Category {
    #[default]
    Structure,
    Wheel,
    Cab,
    Engine,
    Weapon,
    FuelTank,
    Light,
}

/// 类别互认掩码：类别臂（Any/Only/Not）作用于引擎七类；tags 臂（阶段24
/// 类别开放）作用于候选模块的 tags——mod 用自由命名分组表达挂点互认，
/// 无需往引擎枚举里加值
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum MountMask {
    /// 缺省互认规则：全放行（挂点规则可选——不写走默认，写了用自定义；
    /// 类别本身永不构成限制）
    #[default]
    Any,
    Only(Vec<Category>),
    Not(Vec<Category>),
    /// 候选模块 tags 任一命中即接受
    OnlyTags(Vec<String>),
    /// 候选模块 tags 任一命中即拒绝
    NotTags(Vec<String>),
}
impl MountMask {
    /// `cat`/`tags` 是候选模块的类别与标签。注册期标准检查传 `&[]`：
    /// 只考类别臂是否放行无标签的典型邻块
    pub fn accepts(&self, cat: Category, tags: &[String]) -> bool {
        match self {
            MountMask::Any => true,
            MountMask::Only(v) => v.contains(&cat),
            MountMask::Not(v) => !v.contains(&cat),
            MountMask::OnlyTags(want) => want.iter().any(|t| tags.contains(t)),
            MountMask::NotTags(banned) => !banned.iter().any(|t| tags.contains(t)),
        }
    }
}

/// 连接点（小方块——用户：连接点应是小方块不是大绿面）
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MountPoint {
    pub cell: Vec3i,
    pub face: Face,
    /// 可省略（缺省 Any 全放行）
    #[serde(default)]
    pub accepts: MountMask,
    #[serde(default = "default_strength")]
    pub strength: f32,
    #[serde(default)]
    pub layer: u8,
}
fn default_strength() -> f32 {
    1.0
}

/// 占用形状（兼容：Block 规则块 / Cells 形状各异）
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum Shape {
    Block { dims: [u32; 3] },
    Cells { cells: Vec<Vec3i> },
}

impl Shape {
    pub fn local_cells(&self) -> Vec<Vec3i> {
        match self {
            Shape::Block { dims } => {
                if dims.iter().any(|&d| d == 0 || d > 64) {
                    return Vec::new();
                }
                let total = dims[0] as usize * dims[1] as usize * dims[2] as usize;
                if total > 4096 {
                    return Vec::new();
                }
                let mut v = Vec::with_capacity(total);
                for x in 0..dims[0] {
                    for y in 0..dims[1] {
                        for z in 0..dims[2] {
                            v.push(Vec3i(x as i32, y as i32, z as i32));
                        }
                    }
                }
                v
            }
            Shape::Cells { cells } => cells.clone(),
        }
    }
    pub fn contains_local(&self, cell: Vec3i) -> bool {
        match self {
            Shape::Block { dims } => {
                cell.0 >= 0
                    && cell.1 >= 0
                    && cell.2 >= 0
                    && (cell.0 as u32) < dims[0]
                    && (cell.1 as u32) < dims[1]
                    && (cell.2 as u32) < dims[2]
            }
            Shape::Cells { cells } => cells.contains(&cell),
        }
    }
}
