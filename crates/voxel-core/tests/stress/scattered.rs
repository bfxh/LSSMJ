//! 散落件生命周期：贴车吸附、缓存失效、set_root 后移除、多格平移保边、旋转重建挂点。

use super::*;

/// 自由放置贴着载具 → 吸附并继承载具、生成边
#[test]
fn place_free_adjacent_to_vehicle_snaps() {
    let mut a = Assembly::new();
    a.register(def("nexus.b", Category::Structure, [1, 1, 1]));
    a.place_root("nexus.b", Vec3i(0, 0, 0), 0).unwrap();
    let id = a.place_free("nexus.b", Vec3i(1, 0, 0), 0).unwrap();
    assert_eq!(a.modules[&id].vehicle, 1);
    assert_eq!(a.edges.len(), 1);
}

/// 整车平移后候选缓存必须刷新
#[test]
fn translate_vehicle_invalidates_snap_cache() {
    let mut a = Assembly::new();
    a.register(def("nexus.b", Category::Structure, [1, 1, 1]));
    a.place_root("nexus.b", Vec3i(0, 0, 0), 0).unwrap();
    let c1 = a.snap_candidates("nexus.b");
    assert!(a.translate_vehicle(1, Vec3i(3, 0, 2)));
    let c2 = a.snap_candidates("nexus.b");
    assert_ne!(c1, c2, "平移后候选应刷新");
}

/// 存档加载后散落归属保持 vehicle=0 且无边
#[test]
fn save_load_preserves_scattered_vehicle0() {
    let mut a = Assembly::new();
    a.register(def("nexus.b", Category::Structure, [1, 1, 1]));
    a.place_root("nexus.b", Vec3i(0, 0, 0), 0).unwrap();
    let id = a.place_free("nexus.b", Vec3i(5, 0, 5), 0).unwrap();
    let data = a.save();
    let mut b = Assembly::new();
    b.register(def("nexus.b", Category::Structure, [1, 1, 1]));
    b.load(data).unwrap();
    assert_eq!(b.modules[&id].vehicle, 0);
    assert_eq!(b.edges.len(), 0);
}

/// set_root 提升后 root 允许移除
#[test]
fn set_root_then_remove_allowed() {
    let mut a = Assembly::new();
    a.register(def("nexus.b", Category::Structure, [1, 1, 1]));
    let id = a.place_free("nexus.b", Vec3i(3, 0, 3), 0).unwrap();
    a.set_root(id).unwrap();
    assert!(a.remove(id).is_ok());
    assert!(a.root.is_none());
}

/// 多格模块整车平移后连接边保持
#[test]
fn multi_cell_translate_keeps_edges() {
    let mut a = Assembly::new();
    a.register(def_b2_edge("nexus.b2e"));
    a.place_root("nexus.b2e", Vec3i(0, 0, 0), 0).unwrap();
    let id = a.place("nexus.b2e", Vec3i(2, 0, 0), 0).unwrap();
    let before = a.edges.len();
    assert!(a.translate_vehicle(1, Vec3i(1, 0, 1)));
    assert_eq!(a.edges.len(), before);
    assert_eq!(a.modules[&id].origin, Vec3i(3, 0, 1));
    assert_invariants(&a);
}

/// 旋转后模块挂点必须与占用格一致（挂点格在模块内、面朝外）
#[test]
fn rotate_rebuilds_consistent_mounts() {
    let mut a = Assembly::new();
    a.register(def_b2_edge("nexus.b2e"));
    a.place_root("nexus.b2e", Vec3i(0, 0, 0), 0).unwrap();
    assert!(a.rotate_vehicle_y(1, true));
    for md in a.modules.values() {
        for w in &md.mounts {
            assert!(md.cells.contains(&w.cell), "挂点格必须在模块内");
            assert!(!md.cells.contains(&w.face.neighbor(w.cell)), "挂点必须朝外");
        }
    }
}

/// place_free 放置的散落模块：vehicle=0、不生成边
#[test]
fn place_free_creates_scattered_vehicle0() {
    let mut a = Assembly::new();
    a.register(def("nexus.b", Category::Structure, [1, 1, 1]));
    a.place_free("nexus.b", Vec3i(5, 0, 5), 0).unwrap();
    let id = a.place_free("nexus.b", Vec3i(6, 0, 6), 0).unwrap();
    assert_eq!(a.modules[&id].vehicle, 0, "散落模块必须是 vehicle=0");
    assert!(a.edges.is_empty(), "散落模块之间不生成边");
}

/// set_root 提升散落模块：分配载具 id，之后能正常吸附
#[test]
fn set_root_promotes_and_assigns_vehicle() {
    let mut a = Assembly::new();
    a.register(def("nexus.b", Category::Structure, [1, 1, 1]));
    let id = a.place_free("nexus.b", Vec3i(3, 0, 3), 0).unwrap();
    assert_eq!(a.modules[&id].vehicle, 0);
    assert!(a.set_root(id).is_ok());
    assert_ne!(a.modules[&id].vehicle, 0, "提升后必须有载具 id");
    let id2 = a.place("nexus.b", Vec3i(4, 0, 3), 0).unwrap();
    assert_eq!(a.modules[&id2].vehicle, a.modules[&id].vehicle);
    assert_eq!(a.edges.len(), 1);
}
