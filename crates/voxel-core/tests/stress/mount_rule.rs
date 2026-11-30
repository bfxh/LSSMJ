//! 挂接规则：已装形状的目标查询、轮-舱任意挂点、结构件不得连受限挂点。

use super::*;

/// 带挂点抽象形状：snap_targets 返回真实挂点目标
#[test]
fn snap_targets_works_for_mounted_shapes() {
    let mut a = Assembly::new();
    a.register(def_cells_mounts("nexus.root", vec![Vec3i(0, 0, 0)]));
    a.register(def_cells_mounts(
        "nexus.l",
        vec![Vec3i(0, 0, 0), Vec3i(1, 0, 0), Vec3i(0, 0, 1)],
    ));
    a.place_root("nexus.root", Vec3i(0, 0, 0), 0).unwrap();
    let targets = a.snap_targets("nexus.l", Vec3i(1, 0, 0), 0, 1);
    assert!(!targets.is_empty(), "带挂点抽象形状应有吸附高亮");
    assert!(
        targets.contains(&(Vec3i(0, 0, 0), Face::East)),
        "高亮应指向邻居 East 面"
    );
}

/// 轮子（Any 挂点）应能连到驾驶舱（Any 挂点）
#[test]
fn wheel_connects_to_cab_with_any_mount() {
    let mut a = Assembly::new();
    a.register(def("nexus.cab", Category::Cab, [1, 1, 1]));
    a.register(def("nexus.w", Category::Wheel, [1, 1, 1]));
    a.place_root("nexus.cab", Vec3i(0, 0, 0), 0).unwrap();
    let id = a.place("nexus.w", Vec3i(0, 0, -1), 0).unwrap();
    assert_eq!(a.modules[&id].vehicle, 1);
    assert_eq!(a.edges.len(), 1);
}

/// 挂点类别限制必须生效：结构件也不能连到 Only(Cab) 挂点面
#[test]
fn structure_cannot_connect_to_restricted_mount() {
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
    // 带 Any 挂点的结构件 → 被 Only(Cab) 拒绝
    a.register(def("nexus.s", Category::Structure, [1, 1, 1]));
    assert!(a.place("nexus.s", Vec3i(1, 0, 0), 0).is_err());
    // 无挂点抽象结构件 → 同样被拒绝
    a.register(def_cells("nexus.s2", vec![Vec3i(0, 0, 0)]));
    assert!(a.place("nexus.s2", Vec3i(-1, 0, 0), 0).is_err());
    // Cab 仍能连接
    a.register(def("nexus.cab", Category::Cab, [1, 1, 1]));
    assert!(a.place("nexus.cab", Vec3i(1, 0, 0), 0).is_ok());
}
