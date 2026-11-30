//! 存读档：往返、脏 next_id 与损坏存档清洗、散落件读档保形。

use super::*;

/// 保存 → 加载往返：模块/边/载具归属/不变量全部还原
#[test]
fn save_load_roundtrip() {
    let mut a = Assembly::new();
    a.register(def("nexus.b", Category::Structure, [1, 1, 1]));
    a.place_root("nexus.b", Vec3i(0, 0, 0), 0).unwrap();
    a.place("nexus.b", Vec3i(1, 0, 0), 0).unwrap();
    a.place_free("nexus.b", Vec3i(5, 0, 5), 0).unwrap();

    let saved = a.save();
    let mut b = Assembly::new();
    b.register(def("nexus.b", Category::Structure, [1, 1, 1]));
    b.load(saved).unwrap();

    assert_eq!(a.len(), b.len());
    assert_eq!(a.root, b.root);
    assert_eq!(a.edges.len(), b.edges.len());
    for (id, md) in &a.modules {
        let bmd = &b.modules[id];
        assert_eq!(md.def_id, bmd.def_id);
        assert_eq!(md.origin, bmd.origin);
        assert_eq!(md.rotation, bmd.rotation);
        assert_eq!(md.vehicle, bmd.vehicle);
    }
    assert_invariants(&b);
}

/// 存档 next_id 过小/缺失时，加载后自增 id 必须跳过已用 id
#[test]
fn load_sanitizes_next_id() {
    use voxel_core::assembly::{SaveData, SavedModule};
    let mut a = Assembly::new();
    a.register(def("nexus.b", Category::Structure, [1, 1, 1]));
    let data = SaveData {
        schema: voxel_core::assembly::SCHEMA_VERSION,
        root: Some(5),
        next_id: 0,
        next_vehicle: 1,
        island_vehicles: vec![],
        modules: vec![SavedModule {
            id: 5,
            def_id: "nexus.b".into(),
            origin: Vec3i(0, 0, 0),
            rotation: 0,
            vehicle: 1,
            hp: 100,
        }],
        edges: vec![],
        physics: Default::default(),
        economy: voxel_core::assembly::EconomyData::default(),
        seed: 0,
        bases: vec![],
        trade: Default::default(),
        vehicle_sim: Vec::new(),
    };
    a.load(data).unwrap();
    let new_id = a.place_free("nexus.b", Vec3i(3, 0, 0), 0).unwrap();
    assert_eq!(new_id, 6, "next_id 应跳过已用 id 5");
}

/// 坏存档防御：悬空 root / 悬空边 / next_vehicle 落后现存载具，加载即清洗不延迟爆雷
#[test]
fn load_sanitizes_corrupt_save() {
    use voxel_core::assembly::{SaveData, SavedEdge, SavedModule};
    let mut b = Assembly::new();
    b.register(def("nexus.b", Category::Structure, [1, 1, 1]));
    let data = SaveData {
        schema: voxel_core::assembly::SCHEMA_VERSION,
        root: Some(9999), // 悬空 root：不清洗会在下一次破坏事件把全场判成碎片散落
        next_id: 10,
        next_vehicle: 1,
        island_vehicles: vec![],
        modules: vec![
            SavedModule {
                id: 1,
                def_id: "nexus.b".into(),
                origin: Vec3i(0, 0, 0),
                rotation: 0,
                vehicle: 2,
                hp: 100,
            },
            SavedModule {
                id: 2,
                def_id: "nexus.b".into(),
                origin: Vec3i(1, 0, 0),
                rotation: 0,
                vehicle: 2,
                hp: 100,
            },
        ],
        edges: vec![
            SavedEdge {
                a: 1,
                b: 2,
                face_a: Face::East,
                face_b: Face::West,
                strength: 100.0,
            },
            SavedEdge {
                a: 1,
                b: 8888,
                face_a: Face::East,
                face_b: Face::West,
                strength: 100.0,
            }, // 悬空边
        ],
        physics: Default::default(),
        economy: voxel_core::assembly::EconomyData::default(),
        seed: 0,
        bases: vec![],
        trade: Default::default(),
        vehicle_sim: Vec::new(),
    };
    b.load(data).unwrap();
    assert!(
        b.root.is_some_and(|r| b.modules.contains_key(&r)),
        "悬空 root 必须回退到现存模块"
    );
    assert!(
        b.edges
            .keys()
            .all(|(x, y)| b.modules.contains_key(x) && b.modules.contains_key(y)),
        "悬空边必须丢弃"
    );
    assert!(
        b.peek_next_vehicle() > b.modules.values().map(|m| m.vehicle).max().unwrap(),
        "next_vehicle 必须高于现存最大载具 id（防撞岛）"
    );
}
