//! 高压测试：模拟玩家操作流 + 随机压力 + 不变量验证（挖逻辑漏洞）。
//!
//! 核心不变量：
//!   I1: occupancy 与 modules.cells 一一对应（无重叠、无幽灵占用）
//!   I2: 模块数守恒（拿起→放置往返不丢模块）
//!   I3: 碎片检测正确（断开的连通分量 != 0 个）
//!   I4: 非法输入被拒（rot>=24 / 未知 def / 重叠）

use voxel_core::assembly::{Assembly, PlaceError};
use voxel_core::module::{Category, Face, ModuleDef, MountMask, MountPoint, Shape, Vec3i};

fn def(id: &str, cat: Category, dims: [u32; 3]) -> ModuleDef {
    ModuleDef {
        value: 0,
        script: None,
        id: id.into(),
        name: id.into(),
        corp: "nexus".into(),
        category: cat,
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

fn def_l(id: &str) -> ModuleDef {
    ModuleDef {
        value: 0,
        script: None,
        id: id.into(),
        name: id.into(),
        corp: "nexus".into(),
        category: Category::Structure,
        mass: 10.0,
        hp: 100,
        shape: Shape::Cells {
            cells: vec![Vec3i(0, 0, 0), Vec3i(1, 0, 0), Vec3i(0, 0, 1)],
        },
        mount_points: vec![],
        tags: vec![],
        model_path: None,
        drive: None,
        armor: None,
    }
}

/// 2x1 模块，每个占用格都定义 6 面挂点（用于边缘挂点测试）
fn def_b2_edge(id: &str) -> ModuleDef {
    let mut mps = Vec::new();
    for x in 0..2 {
        for f in Face::ALL {
            mps.push(MountPoint {
                cell: Vec3i(x, 0, 0),
                face: f,
                accepts: MountMask::Any,
                strength: 100.0,
                layer: 0,
            });
        }
    }
    ModuleDef {
        value: 0,
        script: None,
        id: id.into(),
        name: "2x1 边缘挂点".into(),
        corp: "nexus".into(),
        category: Category::Structure,
        mass: 20.0,
        hp: 200,
        shape: Shape::Block { dims: [2, 1, 1] },
        mount_points: mps,
        tags: vec![],
        model_path: None,
        drive: None,
        armor: None,
    }
}

/// 抽象形状结构件（无挂点）
fn def_cells(id: &str, cells: Vec<Vec3i>) -> ModuleDef {
    ModuleDef {
        value: 0,
        script: None,
        id: id.into(),
        name: "抽象结构件".into(),
        corp: "nexus".into(),
        category: Category::Structure,
        mass: 10.0,
        hp: 100,
        shape: Shape::Cells { cells },
        mount_points: vec![],
        tags: vec![],
        model_path: None,
        drive: None,
        armor: None,
    }
}

/// 验证不变量 I1：每个模块的占用格都与 occupancy 表一致且不重叠
fn assert_invariants(a: &Assembly) {
    let mut seen: std::collections::HashSet<Vec3i> = std::collections::HashSet::new();
    for (mid, md) in &a.modules {
        let def = &a.defs[&md.def_id];
        for lc in voxel_core::rotation::rotated_local_cells(&def.shape.local_cells(), md.rotation) {
            let wc = md.origin + lc;
            assert!(seen.insert(wc), "重叠占用: cell={:?} mid={}", wc, mid);
            assert_eq!(
                a.occupancy.get(&wc),
                Some(mid),
                "occupancy 与模块不一致: cell={:?}",
                wc
            );
        }
    }
    assert_eq!(
        seen.len(),
        a.modules.values().map(|m| m.cells.len()).sum::<usize>(),
        "占用格总数不一致"
    );
}

/// 每格 6 面挂点的形状定义（用于批量形状测试）
fn def_cells_mounts(id: &str, cells: Vec<Vec3i>) -> ModuleDef {
    let mut mps = Vec::new();
    for &c in &cells {
        for f in Face::ALL {
            mps.push(MountPoint {
                cell: c,
                face: f,
                accepts: MountMask::Any,
                strength: 100.0,
                layer: 0,
            });
        }
    }
    ModuleDef {
        value: 0,
        script: None,
        id: id.into(),
        name: "挂点形状".into(),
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

/// 暴露挂点期望数 = 6*格数 - 2*相邻面对数
fn expected_exposed_mounts(cells: &[Vec3i]) -> usize {
    let mut pairs = 0;
    for i in 0..cells.len() {
        for j in (i + 1)..cells.len() {
            let d = cells[i] - cells[j];
            if d.0.abs() + d.1.abs() + d.2.abs() == 1 {
                pairs += 1;
            }
        }
    }
    6 * cells.len() - 2 * pairs
}

macro_rules! shape_tests {
    ($($idx:literal => $cells:expr;)*) => {
        paste::paste! {
            $(
                #[test]
                fn [<shape_mounts_ $idx>]() {
                    let cells: Vec<Vec3i> = $cells;
                    for rot in 0..24u8 {
                        let mut b = Assembly::new();
                        b.register(def_cells_mounts("nexus.s", cells.clone()));
                        let id = b.place_root("nexus.s", Vec3i(0, 0, 0), rot).unwrap();
                        let md = &b.modules[&id];
                        assert_eq!(md.mounts.len(), expected_exposed_mounts(&cells), "rot={} 暴露挂点数", rot);
                        for w in &md.mounts {
                            assert!(!md.cells.contains(&w.face.neighbor(w.cell)), "rot={} 内部挂点不应出现", rot);
                        }
                        assert_invariants(&b);
                    }
                }

                #[test]
                fn [<shape_snap_ $idx>]() {
                    let cells: Vec<Vec3i> = $cells;
                    let mut a = Assembly::new();
                    a.register(def("nexus.b", Category::Structure, [1, 1, 1]));
                    a.register(def_cells_mounts("nexus.s", cells.clone()));
                    a.place_root("nexus.b", Vec3i(0, 0, 0), 0).unwrap();
                    let cands = a.snap_candidates("nexus.s");
                    let snap = cands.iter().any(|(c, r)| {
                        matches!(a.probe_place_with_vehicle("nexus.s", *c, *r, 1), Ok(voxel_core::assembly::ProbeResult::Snap))
                    });
                    assert!(snap, "形状 #{} 应有吸附候选", $idx);
                }
            )*
        }
    };
}

shape_tests! {
    1 => vec![Vec3i(0,0,0), Vec3i(1,0,0)];
    2 => vec![Vec3i(0,0,0), Vec3i(1,0,0), Vec3i(2,0,0)];
    3 => vec![Vec3i(0,0,0), Vec3i(1,0,0), Vec3i(0,0,1)];
    4 => vec![Vec3i(0,0,0), Vec3i(1,0,0), Vec3i(0,0,1), Vec3i(1,0,1)];
    5 => vec![Vec3i(0,0,0), Vec3i(1,0,0), Vec3i(2,0,0), Vec3i(1,0,1)];
    6 => vec![Vec3i(0,0,0), Vec3i(1,0,0), Vec3i(-1,0,0), Vec3i(0,0,1), Vec3i(0,0,-1)];
    7 => vec![Vec3i(0,0,0), Vec3i(2,0,0), Vec3i(0,0,1), Vec3i(1,0,1), Vec3i(2,0,1)];
    8 => vec![Vec3i(0,0,0), Vec3i(1,0,0), Vec3i(1,0,1), Vec3i(2,0,1)];
    9 => vec![Vec3i(0,0,0), Vec3i(1,0,0), Vec3i(2,0,0), Vec3i(0,0,1), Vec3i(0,0,2)];
    10 => vec![Vec3i(0,0,0), Vec3i(1,0,0), Vec3i(-1,0,0), Vec3i(0,0,1), Vec3i(0,0,-1), Vec3i(0,1,0)];
    11 => vec![Vec3i(0,0,0), Vec3i(1,0,0), Vec3i(2,0,0), Vec3i(0,0,1), Vec3i(2,0,1), Vec3i(0,0,2), Vec3i(1,0,2), Vec3i(2,0,2)];
    12 => vec![Vec3i(0,0,0), Vec3i(1,0,0), Vec3i(2,0,0), Vec3i(0,0,1), Vec3i(1,0,1)];
}

// ---- 域拆分（代行裁决 68 尺三：单文件测试总行 <=600）----
#[path = "stress/candidates.rs"]
mod candidates;
#[path = "stress/edge_mounts.rs"]
mod edge_mounts;
#[path = "stress/mount_rule.rs"]
mod mount_rule;
#[path = "stress/perf.rs"]
mod perf;
#[path = "stress/random.rs"]
mod random;
#[path = "stress/save.rs"]
mod save;
#[path = "stress/scattered.rs"]
mod scattered;
#[path = "stress/shape.rs"]
mod shape;
#[path = "stress/topology.rs"]
mod topology;
#[path = "stress/transform.rs"]
mod transform;
#[path = "stress/vehicle_snap.rs"]
mod vehicle_snap;
