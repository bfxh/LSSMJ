//! 同车吸附与挂点掩码：车组互吸、异车不吸、accepts 强制、邻挂点查询。

use super::*;

/// V33：同一载具才吸附；不同载具/散落模块不作为吸附目标
#[test]
fn vehicle_group_same_vehicle_snaps() {
    let mut a = Assembly::new();
    a.register(def("nexus.b", Category::Structure, [1, 1, 1]));
    a.place_root("nexus.b", Vec3i(0, 0, 0), 0).unwrap();
    let m1 = a.place("nexus.b", Vec3i(1, 0, 0), 0).unwrap();
    assert_eq!(a.modules[&m1].vehicle, 1);

    // 同载具身份可吸附
    let probe = a.probe_place_with_vehicle("nexus.b", Vec3i(2, 0, 0), 0, 1);
    assert!(matches!(probe, Ok(voxel_core::assembly::ProbeResult::Snap)));
    let m2 = a
        .place_with_vehicle("nexus.b", Vec3i(2, 0, 0), 0, 1)
        .unwrap();
    assert_eq!(a.modules[&m2].vehicle, 1);
}

#[test]
fn different_vehicle_not_snap() {
    let mut a = Assembly::new();
    a.register(def("nexus.b", Category::Structure, [1, 1, 1]));
    a.place_root("nexus.b", Vec3i(0, 0, 0), 0).unwrap();

    // 另一载具身份：预览诚实报"可并入目标载具"，严格放置拒绝，并入放置采纳对方
    let probe = a.probe_place_with_vehicle("nexus.b", Vec3i(1, 0, 0), 0, 99);
    assert!(matches!(
        probe,
        Ok(voxel_core::assembly::ProbeResult::Attach(1))
    ));
    assert!(
        a.place_with_vehicle("nexus.b", Vec3i(1, 0, 0), 0, 99)
            .is_err()
    );
    let adopted = a.place_attach("nexus.b", Vec3i(1, 0, 0), 0).unwrap();
    assert_eq!(a.modules[&adopted].vehicle, 1, "并入放置应收养相邻载具");
    // 散落模块（vehicle=0）不是吸附目标
    a.place_free("nexus.b", Vec3i(5, 0, 0), 0).unwrap();
    let probe2 = a.probe_place_with_vehicle("nexus.b", Vec3i(6, 0, 0), 0, 1);
    assert!(matches!(
        probe2,
        Ok(voxel_core::assembly::ProbeResult::Free)
    ));
    assert!(
        a.place_with_vehicle("nexus.b", Vec3i(6, 0, 0), 0, 1)
            .is_err()
    );
}

/// MountMask 类别互认必须参与连接判定
#[test]
fn mount_mask_accepts_enforced() {
    let mut a = Assembly::new();
    let mut root = def("nexus.mount", Category::Structure, [1, 1, 1]);
    root.mount_points = Face::ALL
        .iter()
        .map(|&f| MountPoint {
            cell: Vec3i(0, 0, 0),
            face: f,
            accepts: MountMask::Only(vec![Category::Cab]),
            strength: 100.0,
            layer: 0,
        })
        .collect();
    a.register(root);
    a.place_root("nexus.mount", Vec3i(0, 0, 0), 0).unwrap();

    // Wheel 不被 Only([Cab]) 接受 → 不能连接
    a.register(def("nexus.w", Category::Wheel, [1, 1, 1]));
    assert!(a.place("nexus.w", Vec3i(1, 0, 0), 0).is_err());

    // Cab 被接受 → 可以连接
    a.register(def("nexus.cab", Category::Cab, [1, 1, 1]));
    let id = a.place("nexus.cab", Vec3i(1, 0, 0), 0).unwrap();
    assert_eq!(a.len(), 2);
    let _ = id;
}

/// snap_targets 返回可吸附目标挂点（用于渲染层蓝点高亮）
#[test]
fn snap_targets_reports_neighbor_mount() {
    let mut a = Assembly::new();
    a.register(def("nexus.b", Category::Structure, [1, 1, 1]));
    a.place_root("nexus.b", Vec3i(0, 0, 0), 0).unwrap();
    // 新模块放 (1,0,0)，吸附目标是 root 的 East 挂点 (0,0,0)
    let targets = a.snap_targets("nexus.b", Vec3i(1, 0, 0), 0, 1);
    assert_eq!(targets.len(), 1);
    assert_eq!(targets[0], (Vec3i(0, 0, 0), Face::East));

    // 异载具身份 → 无吸附目标
    let other = a.snap_targets("nexus.b", Vec3i(1, 0, 0), 0, 99);
    assert!(other.is_empty());
}

/// 新建模块 vehicle=0 是未归属通配身份，应能吸附驾驶舱并继承其载具。
#[test]
fn unassigned_module_can_snap_to_vehicle() {
    let mut a = Assembly::new();
    a.register(def("nexus.cab", Category::Cab, [1, 1, 1]));
    a.register(def("nexus.b", Category::Structure, [1, 1, 1]));
    a.place_root("nexus.cab", Vec3i(0, 0, 0), 0).unwrap();
    assert!(matches!(
        a.probe_place_with_vehicle("nexus.b", Vec3i(1, 0, 0), 0, 0),
        Ok(voxel_core::assembly::ProbeResult::Snap)
    ));
    let id = a
        .place_with_vehicle("nexus.b", Vec3i(1, 0, 0), 0, 0)
        .unwrap();
    assert_eq!(a.modules[&id].vehicle, 1);
}

/// 高亮只能返回实际接触的目标挂点，不能把同方向的其它挂点一起点亮。
#[test]
fn snap_targets_only_reports_contacted_mount() {
    let mut a = Assembly::new();
    a.register(def_b2_edge("nexus.b2e"));
    a.register(def("nexus.b", Category::Structure, [1, 1, 1]));
    a.place_root("nexus.b2e", Vec3i(0, 0, 0), 0).unwrap();
    let targets = a.snap_targets("nexus.b", Vec3i(2, 0, 0), 0, 1);
    assert_eq!(targets, vec![(Vec3i(1, 0, 0), Face::East)]);
}
