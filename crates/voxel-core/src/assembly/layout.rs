//! 载具碰撞布局单源（P2 前置：客户端/服务端共用的纯数据布局）。
//!
//! 背景（P2 试点实测）：10k 逐格 collider 贴地 29.5ms/步、单 compound 10k 子
//! 形状 17.5ms/步、**盒合并后 1w 平板 1 子形状 0.004ms/步**——布局必须
//! 共享同一实现，避免"服务端修了客户端还在付代价"。
//!
//! 本模块只产出**纯数据**（偏移/半尺寸/是否轮格），不含任何物理引擎类型：
//! - 服务端 `voxel_server::solver` 直接消费（Rapier `ColliderBuilder::compound`）；
//! - 客户端（avian）消费同一布局构造 `Collider::compound`（P2 C1 起）。
//!
//! 几何约定：格坐标 (i,j,k) 占 [i,i+1]×[j,j+1]×[k,k+1]，格中心 (i+0.5, …)；
//! 本地偏移 = 格中心 − 逐格质量质心（客户端实体位姿 = sim.position 同基准）。

use super::Assembly;
use crate::module::{Category, Vec3i};

/// 碰撞部件形状（纯数据）
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum PartShape {
    /// 半尺寸（米）
    Box { half: [f32; 3] },
    /// 触地轮：圆柱（半径 = `WHEEL_RADIUS`、宽 = `WHEEL_WIDTH`，轴沿车身 X）——
    /// 用立方体会让轮格底伸到接触点下方 0.15m，悬挂一抬起就与地形互穿
    Wheel,
}

/// 一个碰撞部件：本地偏移 + 形状
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ColliderPart {
    pub offset: [f32; 3],
    pub shape: PartShape,
}

/// 载具碰撞布局（盒合并 + 轮圆柱 + 悬挂点）
#[derive(Debug, Clone, PartialEq)]
pub struct VehicleLayout {
    /// 碰撞部件（盒合并后的盒 + 每触地轮一个圆柱）
    pub parts: Vec<ColliderPart>,
    /// 总质量（Σ def.mass）
    pub mass: f32,
    /// 逐格质量质心（格坐标；调用方以此为刚体原点基准）
    pub center: [f32; 3],
    /// 触地轮本地偏移（悬挂射线起点）
    pub wheels: Vec<[f32; 3]>,
}

/// 载具碰撞布局（空载具 None）。见模块文档的几何约定。
pub fn vehicle_collision_layout(assembly: &Assembly, vehicle: u32) -> Option<VehicleLayout> {
    let mut cells: Vec<Vec3i> = Vec::new();
    let mut wheels_cells: Vec<Vec3i> = Vec::new();
    let mut mass_sum = 0.0f32;
    for md in assembly.modules.values().filter(|m| m.vehicle == vehicle) {
        let def = assembly.defs.get(&md.def_id);
        let def_mass = def.map_or(1.0, |d| d.mass);
        mass_sum += def_mass;
        let is_wheel = def.is_some_and(|d| d.category == Category::Wheel);
        for &c in &md.cells {
            if is_wheel {
                wheels_cells.push(c);
            } else {
                cells.push(c);
            }
        }
    }
    if cells.is_empty() && wheels_cells.is_empty() {
        return None;
    }
    let mass = if mass_sum > f32::EPSILON {
        mass_sum
    } else {
        1.0
    };
    // 逐格质量质心（每格均摊所属模块质量）
    let mut weighted: Vec<([f32; 3], f32)> = Vec::new();
    for md in assembly.modules.values().filter(|m| m.vehicle == vehicle) {
        let def_mass = assembly.defs.get(&md.def_id).map_or(1.0, |d| d.mass);
        let per_cell = def_mass / md.cells.len().max(1) as f32;
        for &c in &md.cells {
            weighted.push((c.center(), per_cell));
        }
    }
    let mut center = [0.0f32; 3];
    for (p, m) in &weighted {
        for i in 0..3 {
            center[i] += p[i] * m / mass;
        }
    }
    let mut parts: Vec<ColliderPart> = Vec::new();
    for (min, max) in merge_boxes(&cells) {
        let c = [
            (min.0 as f32 + max.0 as f32 + 1.0) * 0.5,
            (min.1 as f32 + max.1 as f32 + 1.0) * 0.5,
            (min.2 as f32 + max.2 as f32 + 1.0) * 0.5,
        ];
        parts.push(ColliderPart {
            offset: [c[0] - center[0], c[1] - center[1], c[2] - center[2]],
            shape: PartShape::Box {
                half: [
                    (max.0 - min.0 + 1) as f32 * 0.5,
                    (max.1 - min.1 + 1) as f32 * 0.5,
                    (max.2 - min.2 + 1) as f32 * 0.5,
                ],
            },
        });
    }
    for c in &wheels_cells {
        let cc = c.center();
        parts.push(ColliderPart {
            offset: [cc[0] - center[0], cc[1] - center[1], cc[2] - center[2]],
            shape: PartShape::Wheel,
        });
    }
    // 触地轮 = 轮格下方无同车模块（判据唯一落点 = 本文件
    // [`is_ground_wheel_cell`]，客户端 `sync::is_ground_wheel_cell` 委托到这里）
    let mut wheels = Vec::new();
    for &c in &wheels_cells {
        if is_ground_wheel_cell(assembly, vehicle, c) {
            let cc = c.center();
            wheels.push([cc[0] - center[0], cc[1] - center[1], cc[2] - center[2]]);
        }
    }
    Some(VehicleLayout {
        parts,
        mass,
        center,
        wheels,
    })
}

/// 触地轮判定（全仓唯一落点）：轮格正下方一格没有**同车**模块 ⇒ 该轮触地。
/// 悬挂射线、轮化圆柱碰撞体、视觉下沉三处都吃这条判据；客户端与 app 侧
/// 曾经各写一份同判据（AUDIT-V2 P1-3），现统一到这里。
pub fn is_ground_wheel_cell(assembly: &Assembly, vehicle: u32, c: Vec3i) -> bool {
    let below = Vec3i(c.0, c.1 - 1, c.2);
    !assembly.occupancy.get(&below).is_some_and(|&id| {
        assembly
            .modules
            .get(&id)
            .is_some_and(|md| md.vehicle == vehicle)
    })
}

/// 贪心盒合并：反复取字典序最小格，先沿 +x 生长，再沿 +z 铺满整行，最后沿 +y
/// 叠整层——**盒集与格集严格相等**（形状精确，不是近似）。1w 平板 → 1 盒；
/// 棋盘式离散格集退化为逐格（不比逐格实现差）。返回 [(min, max)] 闭区间。
fn merge_boxes(cells: &[Vec3i]) -> Vec<(Vec3i, Vec3i)> {
    use std::collections::HashSet;
    let mut remain: HashSet<Vec3i> = cells.iter().copied().collect();
    let mut out = Vec::new();
    // 字典序推进：HashMap/HashSet 迭代序不定，先排序保证确定性
    let mut ordered: Vec<Vec3i> = cells.to_vec();
    ordered.sort_by_key(|c| (c.2, c.1, c.0));
    for &start in &ordered {
        if !remain.contains(&start) {
            continue;
        }
        let mut max = start;
        while remain.contains(&Vec3i(max.0 + 1, start.1, start.2)) {
            max.0 += 1;
        }
        'grow_z: loop {
            for x in start.0..=max.0 {
                if !remain.contains(&Vec3i(x, start.1, max.2 + 1)) {
                    break 'grow_z;
                }
            }
            max.2 += 1;
        }
        'grow_y: loop {
            for x in start.0..=max.0 {
                for z in start.2..=max.2 {
                    if !remain.contains(&Vec3i(x, max.1 + 1, z)) {
                        break 'grow_y;
                    }
                }
            }
            max.1 += 1;
        }
        for x in start.0..=max.0 {
            for y in start.1..=max.1 {
                for z in start.2..=max.2 {
                    remain.remove(&Vec3i(x, y, z));
                }
            }
        }
        out.push((start, max));
    }
    out
}

/// 盒合并的暴露入口（测试/诊断：验证"盒集 = 格集"）
pub fn merge_boxes_public(cells: &[Vec3i]) -> Vec<(Vec3i, Vec3i)> {
    merge_boxes(cells)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::module::{Face, ModuleDef, MountMask, MountPoint, Shape};

    fn def(id: &str, cat: Category, mass: f32) -> ModuleDef {
        ModuleDef {
            value: 0,
            script: None,
            id: id.into(),
            name: id.into(),
            corp: "t".into(),
            category: cat,
            mass,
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

    fn asm_with(cells: &[(i32, i32, i32)]) -> Assembly {
        let mut a = Assembly::new();
        a.register(def("t.b", Category::Structure, 10.0));
        a.register(def("t.w", Category::Wheel, 8.0));
        for (i, &c) in cells.iter().enumerate() {
            let id = a
                .place_free("t.b", Vec3i(c.0, c.1, c.2), 0)
                .unwrap_or_else(|_| panic!("放置 {i} 失败"));
            let _ = id;
        }
        a
    }

    /// 盒合并正确性：盒集与格集**严格相等**（覆盖不漏不重）
    #[test]
    fn merged_boxes_cover_cells_exactly() {
        use std::collections::HashSet;
        for cells in [
            vec![
                Vec3i(0, 0, 0),
                Vec3i(1, 0, 0),
                Vec3i(0, 0, 1),
                Vec3i(1, 0, 1),
            ],
            vec![
                Vec3i(0, 0, 0),
                Vec3i(1, 0, 0),
                Vec3i(2, 0, 0),
                Vec3i(0, 1, 0),
                Vec3i(1, 1, 0),
                Vec3i(2, 1, 0),
            ],
            // 棋盘：退化为逐格
            vec![
                Vec3i(0, 0, 0),
                Vec3i(2, 0, 0),
                Vec3i(0, 0, 2),
                Vec3i(2, 0, 2),
            ],
        ] {
            let boxes = merge_boxes_public(&cells);
            let mut covered: HashSet<Vec3i> = HashSet::new();
            for (min, max) in &boxes {
                for x in min.0..=max.0 {
                    for y in min.1..=max.1 {
                        for z in min.2..=max.2 {
                            assert!(
                                covered.insert(Vec3i(x, y, z)),
                                "盒集重叠：{:?}",
                                Vec3i(x, y, z)
                            );
                        }
                    }
                }
            }
            let want: HashSet<Vec3i> = cells.iter().copied().collect();
            assert_eq!(covered, want, "盒集必须与格集严格相等");
        }
    }

    /// 1w 平板 → 1 个盒（合并的意义：试点实测 0.004ms/步）
    #[test]
    fn flat_plate_merges_into_single_box() {
        let cells: Vec<Vec3i> = (0..10)
            .flat_map(|x| (0..10).map(move |z| Vec3i(x, 0, z)))
            .collect();
        let boxes = merge_boxes_public(&cells);
        assert_eq!(boxes.len(), 1, "10×10 平板应合并为 1 盒");
        let (min, max) = boxes[0];
        assert_eq!((min, max), (Vec3i(0, 0, 0), Vec3i(9, 0, 9)));
    }

    /// 布局：两格直线 → 1 盒（半尺寸 1.0×0.5×0.5，中心 = 质心）；质量 = Σ def
    #[test]
    fn layout_merges_line_and_reports_mass() {
        let a = asm_with(&[(0, 0, 0), (1, 0, 0)]);
        let vehicle = a.modules.values().next().expect("有模块").vehicle;
        let layout = vehicle_collision_layout(&a, vehicle).expect("有布局");
        assert!(
            (layout.mass - 20.0).abs() < 1e-4,
            "质量 Σ def: {}",
            layout.mass
        );
        assert_eq!(layout.parts.len(), 1, "两格直线合并为 1 盒");
        match layout.parts[0].shape {
            PartShape::Box { half } => {
                assert!(
                    (half[0] - 1.0).abs() < 1e-4
                        && (half[1] - 0.5).abs() < 1e-4
                        && (half[2] - 0.5).abs() < 1e-4,
                    "半尺寸 (1.0,0.5,0.5): {half:?}"
                );
            }
            PartShape::Wheel => panic!("结构格不应是轮"),
        }
        assert!(
            layout.parts[0].offset.iter().all(|v| v.abs() < 1e-4),
            "盒中心 = 质心: {:?}",
            layout.parts[0].offset
        );
    }
}
