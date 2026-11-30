//! 吸附候选集覆盖：面补丁邻候选、相邻放置候选。

use super::*;

/// 周围候选合并后必须覆盖一整圈表面连接点（至少 5 个），供渲染层显示表面区块
#[test]
fn nearby_candidates_cover_surface_patch() {
    let mut a = Assembly::new();
    a.register(def("nexus.b", Category::Structure, [1, 1, 1]));
    a.place_root("nexus.b", Vec3i(0, 0, 0), 0).unwrap();
    let cands = a.snap_candidates("nexus.b");
    assert!(
        cands.len() >= 5,
        "孤立方块周围应有至少 5 个候选，实际 {}",
        cands.len()
    );
    let mut faces = std::collections::HashSet::new();
    for (cell, rot) in cands {
        for (wc, face) in a.snap_targets("nexus.b", cell, rot, 1) {
            faces.insert((wc, face));
        }
    }
    assert!(
        faces.len() >= 5,
        "表面连接点至少 5 个，实际 {}",
        faces.len()
    );
}

/// 候选吸附位置包含所有相邻格，且能通过同载具 probe
#[test]
fn snap_candidates_include_adjacent_placement() {
    let mut a = Assembly::new();
    a.register(def("nexus.b", Category::Structure, [1, 1, 1]));
    a.place_root("nexus.b", Vec3i(0, 0, 0), 0).unwrap();
    let cands = a.snap_candidates("nexus.b");
    let adjacent = vec![
        Vec3i(1, 0, 0),
        Vec3i(-1, 0, 0),
        Vec3i(0, 1, 0),
        Vec3i(0, -1, 0),
        Vec3i(0, 0, 1),
        Vec3i(0, 0, -1),
    ];
    for c in adjacent {
        assert!(cands.iter().any(|(cc, _)| *cc == c), "缺少候选格 {:?}", c);
    }
    let snap_ok = cands.iter().any(|(c, r)| {
        matches!(
            a.probe_place_with_vehicle("nexus.b", *c, *r, 1),
            Ok(voxel_core::assembly::ProbeResult::Snap)
        )
    });
    assert!(snap_ok);
}
