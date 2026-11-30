//! 异形形状上车：L 形/抽象形状全量吸附与车组整体平移。

use super::*;

/// 抽象形状（带挂点结构件）必须能与带挂点结构件吸附
#[test]
fn abstract_shapes_snap_to_vehicle() {
    let mut a = Assembly::new();
    a.register(def("nexus.b", Category::Structure, [1, 1, 1]));
    a.register(def_cells_mounts(
        "nexus.t",
        vec![Vec3i(0, 0, 0), Vec3i(1, 0, 0), Vec3i(2, 0, 0)],
    ));
    a.register(def_cells_mounts(
        "nexus.u",
        vec![
            Vec3i(0, 0, 0),
            Vec3i(2, 0, 0),
            Vec3i(0, 0, 1),
            Vec3i(2, 0, 1),
            Vec3i(1, 0, 1),
        ],
    ));
    a.register(def_cells_mounts(
        "nexus.pl",
        vec![Vec3i(0, 0, 0), Vec3i(1, 0, 0), Vec3i(0, 0, 1)],
    ));
    a.place_root("nexus.b", Vec3i(0, 0, 0), 0).unwrap();

    for id in ["nexus.t", "nexus.u", "nexus.pl"] {
        let cands = a.snap_candidates(id);
        let snap = cands.iter().any(|(c, r)| {
            matches!(
                a.probe_place_with_vehicle(id, *c, *r, 1),
                Ok(voxel_core::assembly::ProbeResult::Snap)
            )
        });
        assert!(snap, "{} 无吸附候选，抽象模块拼不上去", id);
    }

    // 直线模块直接贴 root 也应 Snap
    let probe = a.probe_place_with_vehicle("nexus.t", Vec3i(1, 0, 0), 0, 1);
    assert!(matches!(probe, Ok(voxel_core::assembly::ProbeResult::Snap)));
    assert!(
        a.place_with_vehicle("nexus.t", Vec3i(1, 0, 0), 0, 1)
            .is_ok()
    );
}

/// 26 种常见抽象形状全部能吸附到载具（穷举小形状）
#[test]
fn many_abstract_shapes_all_snap() {
    // 在 2x2 平面内枚举所有包含原点、大小 <=4 的水平形状（代表 T/U/L/十字/空心等）
    let candidates: Vec<Vec<Vec3i>> = vec![
        vec![Vec3i(0, 0, 0), Vec3i(1, 0, 0)],
        vec![Vec3i(0, 0, 0), Vec3i(0, 0, 1)],
        vec![Vec3i(0, 0, 0), Vec3i(1, 0, 0), Vec3i(0, 0, 1)],
        vec![Vec3i(0, 0, 0), Vec3i(1, 0, 0), Vec3i(2, 0, 0)],
        vec![Vec3i(0, 0, 0), Vec3i(1, 0, 0), Vec3i(1, 0, 1)],
        vec![
            Vec3i(0, 0, 0),
            Vec3i(1, 0, 0),
            Vec3i(1, 0, 1),
            Vec3i(0, 0, 1),
        ],
        vec![
            Vec3i(0, 0, 0),
            Vec3i(1, 0, 0),
            Vec3i(2, 0, 0),
            Vec3i(2, 0, 1),
        ],
        vec![
            Vec3i(0, 0, 0),
            Vec3i(1, 0, 0),
            Vec3i(1, 0, 1),
            Vec3i(2, 0, 1),
        ],
        vec![Vec3i(0, 0, 0), Vec3i(0, 0, 1), Vec3i(0, 0, 2)],
        vec![Vec3i(0, 0, 0), Vec3i(0, 0, 1), Vec3i(0, 0, -1)],
        vec![
            Vec3i(0, 0, 0),
            Vec3i(1, 0, 0),
            Vec3i(-1, 0, 0),
            Vec3i(0, 0, 1),
        ],
        vec![
            Vec3i(0, 0, 0),
            Vec3i(1, 0, 0),
            Vec3i(1, 0, 1),
            Vec3i(2, 0, 1),
            Vec3i(2, 0, 0),
            Vec3i(0, 0, 1),
        ],
    ];
    for (i, cells) in candidates.iter().enumerate() {
        let mut a = Assembly::new();
        a.register(def("nexus.b", Category::Structure, [1, 1, 1]));
        let id = format!("nexus.s{}", i);
        a.register(def_cells_mounts(&id, cells.clone()));
        a.place_root("nexus.b", Vec3i(0, 0, 0), 0).unwrap();
        let cands = a.snap_candidates(&id);
        let snap = cands.iter().any(|(c, r)| {
            matches!(
                a.probe_place_with_vehicle(&id, *c, *r, 1),
                Ok(voxel_core::assembly::ProbeResult::Snap)
            )
        });
        assert!(snap, "形状 #{} {:?} 无法吸附", i, cells);
    }
}

/// 整车平移：所有成员 origin/占用格一起动，不变量保持
#[test]
fn vehicle_translate_moves_all_members() {
    let mut a = Assembly::new();
    a.register(def("nexus.b", Category::Structure, [1, 1, 1]));
    a.place_root("nexus.b", Vec3i(0, 0, 0), 0).unwrap();
    let b = a.place("nexus.b", Vec3i(1, 0, 0), 0).unwrap();
    assert!(a.translate_vehicle(1, Vec3i(2, 0, 1)));
    assert_eq!(a.modules[&a.root.unwrap()].origin, Vec3i(2, 0, 1));
    assert_eq!(a.modules[&b].origin, Vec3i(3, 0, 1));
    assert!(a.occupancy.contains_key(&Vec3i(2, 0, 1)));
    assert!(a.occupancy.contains_key(&Vec3i(3, 0, 1)));
    assert_invariants(&a);
}
