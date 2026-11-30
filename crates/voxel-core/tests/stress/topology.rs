//! 拓扑完整性：六向全旋转可连、非法输入拒收、100 格链、叠塔。

use super::*;

/// 24 旋转 × 6 方向全组合放置（每个旋转都该能连上）
#[test]
fn all_rotations_connect_6dirs() {
    let mut a = Assembly::new();
    a.register(def("nexus.b", Category::Structure, [1, 1, 1]));
    a.place_root("nexus.b", Vec3i(0, 0, 0), 0).unwrap();
    for rot in 0..24u8 {
        for face in Face::ALL {
            let d = face.dir();
            let origin = Vec3i(d.0, d.1, d.2);
            let r = a.place("nexus.b", origin, rot);
            assert!(
                r.is_ok(),
                "rot={} face={:?} 连接失败: {:?}",
                rot,
                face,
                r.err()
            );
            let id = r.unwrap();
            a.remove(id).unwrap();
        }
    }
    assert_eq!(a.len(), 1);
}

/// 非法输入拒绝：rot>=24 / 未知 def / 重叠
#[test]
fn invalid_inputs_rejected() {
    let mut a = Assembly::new();
    a.register(def("nexus.b", Category::Structure, [1, 1, 1]));
    a.place_root("nexus.b", Vec3i(0, 0, 0), 0).unwrap();
    assert!(matches!(
        a.place("nexus.b", Vec3i(1, 0, 0), 24),
        Err(PlaceError::InvalidRotation(24))
    ));
    assert!(matches!(
        a.place("nexus.b", Vec3i(1, 0, 0), 255),
        Err(PlaceError::InvalidRotation(_))
    ));
    assert!(matches!(
        a.place("ghost.def", Vec3i(1, 0, 0), 0),
        Err(PlaceError::UnknownDef(_))
    ));
    assert!(matches!(
        a.place_free("nexus.b", Vec3i(0, 0, 0), 0),
        Err(PlaceError::Overlap { .. })
    ));
}

/// 长链 100 模块：移除中间 → 碎片保留 + 完整性
#[test]
fn chain_100_integrity() {
    let mut a = Assembly::new();
    a.register(def("nexus.b", Category::Structure, [1, 1, 1]));
    a.place_root("nexus.b", Vec3i(0, 0, 0), 0).unwrap();
    for i in 1..100 {
        a.place("nexus.b", Vec3i(i, 0, 0), 0).unwrap();
    }
    assert_eq!(a.len(), 100);
    assert_invariants(&a);
    // 移除中间 → 右半碎片（保留在装配）
    let frags = a.remove(50).unwrap();
    assert_eq!(frags.len(), 1);
    assert_eq!(frags[0].len(), 49);
    assert_eq!(a.len(), 99, "碎片保留在装配");
    assert_invariants(&a);
    // 全部移除（除 root）→ 最终只剩 root
    let ids: Vec<u32> = a.modules.keys().copied().filter(|&i| i != 0).collect();
    for id in ids {
        a.remove(id).unwrap();
    }
    assert_eq!(a.len(), 1, "全部移除后只剩 root");
    assert_invariants(&a);
}

/// 堆叠放置：y 方向叠高（多层的占用与连接）
#[test]
fn stack_tower() {
    let mut a = Assembly::new();
    a.register(def("nexus.b", Category::Structure, [1, 1, 1]));
    a.place_root("nexus.b", Vec3i(0, 0, 0), 0).unwrap();
    for y in 1..10 {
        let r = a.place("nexus.b", Vec3i(0, y, 0), 0);
        assert!(r.is_ok(), "y={} 叠放失败: {:?}", y, r.err());
    }
    assert_eq!(a.len(), 10);
    assert_invariants(&a);
    // 移除中间层 → 上层成碎片
    let frags = a.remove(5).unwrap();
    assert_eq!(frags.len(), 1);
    assert_eq!(frags[0].len(), 4, "上层 4 个应成碎片");
    assert_eq!(a.len(), 9);
}

/// place_free 无 root：未连接也能放（V3 需求）+ set_root 提升
#[test]
fn place_free_and_set_root() {
    let mut a = Assembly::new();
    a.register(def("nexus.b", Category::Structure, [1, 1, 1]));
    // 无 root 直接 free 放
    let id = a.place_free("nexus.b", Vec3i(3, 0, 3), 0).unwrap();
    assert_eq!(a.len(), 1);
    assert!(a.root.is_none());
    // 但普通 place 必须拒绝（无 root）
    assert!(matches!(
        a.place("nexus.b", Vec3i(4, 0, 3), 0),
        Err(PlaceError::NoConnection)
    ));
    // set_root：free 模块可提升为 root（D1 修复）
    assert!(a.set_root(id).is_ok());
    assert_eq!(a.root, Some(id));
    // root 保护：不能再 set 别的为 root（已有 root）
    let id2 = a.place("nexus.b", Vec3i(4, 0, 3), 0).unwrap();
    assert!(a.set_root(id2).is_err());
    // root 允许移除（驾驶舱可单独拖动）。R1 泰拉式语义：root 被打掉后同车
    // 剩余模块重新选举新 root（"舱被打掉车当场瘫在那"，不是整车消失）——
    // 原断言 `root.is_none()` 属选举语义落地前的旧约定，2026-09-11 更正
    assert!(a.remove(id).is_ok());
    assert_eq!(a.root, Some(id2), "同车剩余模块应被选举为新 root");
    // 移除最后一个模块 → 彻底无 root
    assert!(a.remove(id2).is_ok());
    assert!(a.root.is_none());
}
