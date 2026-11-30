//! 整车变换：绕 Y 旋转保结构、旋转重建边面、单模块改原点、质量质心与伤害。

use super::*;

#[test]
fn vehicle_translate_rejected_on_collision() {
    let mut a = Assembly::new();
    a.register(def("nexus.b", Category::Structure, [1, 1, 1]));
    a.place_root("nexus.b", Vec3i(0, 0, 0), 0).unwrap();
    a.place_free("nexus.b", Vec3i(3, 0, 0), 0).unwrap();
    assert!(!a.translate_vehicle(1, Vec3i(3, 0, 0)));
    assert_eq!(a.modules[&a.root.unwrap()].origin, Vec3i(0, 0, 0));
}

/// 整车绕 Y 旋转：root 不动，成员相对位置保持，边保留
#[test]
fn vehicle_rotate_y_keeps_structure() {
    let mut a = Assembly::new();
    a.register(def("nexus.b", Category::Structure, [1, 1, 1]));
    a.place_root("nexus.b", Vec3i(0, 0, 0), 0).unwrap();
    let b = a.place("nexus.b", Vec3i(1, 0, 0), 0).unwrap();
    let before_edges = a.edges.len();
    assert!(a.rotate_vehicle_y(1, true));
    assert_eq!(a.modules[&a.root.unwrap()].origin, Vec3i(0, 0, 0));
    assert_eq!(a.modules[&b].origin, Vec3i(0, 0, -1));
    assert_eq!(a.edges.len(), before_edges);
    assert_invariants(&a);
}

/// 旋转后连接边面方向重建：root 朝 b 的面从 East 变 South
#[test]
fn rotate_vehicle_rebuilds_edge_faces() {
    let mut a = Assembly::new();
    a.register(def("nexus.b", Category::Structure, [1, 1, 1]));
    a.place_root("nexus.b", Vec3i(0, 0, 0), 0).unwrap();
    a.place("nexus.b", Vec3i(1, 0, 0), 0).unwrap();
    let (_, edges) = a.edges.iter().next().unwrap();
    assert!(
        matches!(edges[0].face_a, Face::East | Face::West),
        "旋转前接触面应为东西向，实际 {:?}",
        edges[0].face_a
    );
    assert!(a.rotate_vehicle_y(1, true));
    let (_, edges) = a.edges.iter().next().unwrap();
    assert!(
        matches!(edges[0].face_a, Face::North | Face::South),
        "旋转后接触面应为南北向，实际 {:?}",
        edges[0].face_a
    );
}

/// 单模块坐标回写（物理落地后对齐）：移动/冲突拒绝
#[test]
fn set_module_origin_moves_single_module() {
    let mut a = Assembly::new();
    a.register(def("nexus.b", Category::Structure, [1, 1, 1]));
    a.place_root("nexus.b", Vec3i(0, 0, 0), 0).unwrap();
    let b = a.place("nexus.b", Vec3i(1, 0, 0), 0).unwrap();
    assert!(a.set_module_origin(b, Vec3i(3, 0, 0)));
    assert_eq!(a.modules[&b].origin, Vec3i(3, 0, 0));
    assert!(a.occupancy.contains_key(&Vec3i(3, 0, 0)));
    assert!(!a.occupancy.contains_key(&Vec3i(1, 0, 0)));
    assert_invariants(&a);
    // 与 root 冲突 → 拒绝且不变
    assert!(!a.set_module_origin(b, Vec3i(0, 0, 0)));
    assert_eq!(a.modules[&b].origin, Vec3i(3, 0, 0));
}

/// 整车质量/质心/碰撞伤害
#[test]
fn vehicle_mass_center_and_damage() {
    let mut a = Assembly::new();
    let mut cab = def("nexus.cab", Category::Cab, [1, 1, 1]);
    cab.mass = 30.0;
    a.register(cab);
    a.register(def("nexus.b", Category::Structure, [1, 1, 1]));
    a.place_root("nexus.cab", Vec3i(0, 0, 0), 0).unwrap();
    a.place("nexus.b", Vec3i(1, 0, 0), 0).unwrap();
    assert_eq!(a.vehicle_mass(1), 40.0);
    let c = a.vehicle_center(1).unwrap();
    // 质心 x = (30*0.5 + 10*1.5) / 40 = 0.75
    assert!((c.0 - 0.75).abs() < 0.01, "质心 x={}", c.0);
    assert_eq!(Assembly::impact_damage(10.0, 40.0, 100.0), 400.0);
}

/// 候选吸附缓存：同装配重复查询结果稳定，装配变化后自动失效
#[test]
fn snap_candidates_cache_stable_and_invalidated() {
    let mut a = Assembly::new();
    a.register(def("nexus.b", Category::Structure, [1, 1, 1]));
    a.place_root("nexus.b", Vec3i(0, 0, 0), 0).unwrap();
    let c1 = a.snap_candidates("nexus.b");
    let c2 = a.snap_candidates("nexus.b");
    assert_eq!(c1, c2, "缓存命中应返回相同候选");
    a.place("nexus.b", Vec3i(1, 0, 0), 0).unwrap();
    let c3 = a.snap_candidates("nexus.b");
    assert_ne!(c1.len(), c3.len(), "放置后候选应刷新");
}

/// 质心必须包含形状最小格偏移（Cells 不从 (0,0,0) 开始时）
#[test]
fn vehicle_center_handles_nonzero_min() {
    let mut a = Assembly::new();
    a.register(def_cells("nexus.off", vec![Vec3i(2, 0, 0), Vec3i(3, 0, 0)]));
    a.place_root("nexus.off", Vec3i(0, 0, 0), 0).unwrap();
    let c = a.vehicle_center(1).unwrap();
    // 模块局部占用会归一到最小角，原点始终是模块占用格最小角。
    assert!((c.0 - 1.0).abs() < 0.01, "质心 x={}", c.0);
    assert!((c.1 - 0.5).abs() < 0.01);
}
