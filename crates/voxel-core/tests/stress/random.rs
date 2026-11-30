//! 随机压力与高速小件：100x 拿起放置、500 轮随机操作、桥件拆接。

use super::*;

/// 玩家操作流：拿起（remove）→ 尝试各种旋转放回原位，模块不丢（I2）
#[test]
fn pick_place_roundtrip_100x() {
    let mut a = Assembly::new();
    a.register(def("nexus.b", Category::Structure, [1, 1, 1]));
    a.register(def("nexus.b2", Category::Structure, [2, 1, 1]));
    a.place_root("nexus.b", Vec3i(0, 0, 0), 0).unwrap();
    let m1 = a.place("nexus.b", Vec3i(1, 0, 0), 0).unwrap();
    let m2 = a.place("nexus.b2", Vec3i(2, 0, 0), 0).unwrap();
    let _ = m1;

    // 100 次拿起→放回原位（每次旋转变化，失败不丢模块）
    // 注意：remove + place_free 会产生新 id（放回后必须更新跟踪）
    let mut cur = m2;
    for i in 0..100 {
        let md = a.modules.get(&cur).expect("当前模块应在装配中").clone();
        a.remove(cur).unwrap();
        let n_before = a.len();
        // 尝试所有旋转，总有一种能放回原位
        let mut restored = false;
        for rot in 0..24u8 {
            if let Ok(nid) = a.place_free(&md.def_id, md.origin, rot) {
                cur = nid; // 更新为新 id（模拟 app 层 picked.module_id 更新）
                restored = true;
                break;
            }
        }
        assert!(restored, "第{}次拿起后无法放回（模块丢失风险）", i);
        assert_eq!(a.len(), n_before + 1, "第{}次往返后模块数变化", i);
        assert_invariants(&a);
        let _ = i;
    }
}

/// 高速批量：2000 次小方块放置/旋转/移除，只动小方块不动整车
#[test]
fn high_speed_small_block_stress_2000() {
    let mut a = Assembly::new();
    a.register(def("nexus.b", Category::Structure, [1, 1, 1]));
    a.place_root("nexus.b", Vec3i(0, 0, 0), 0).unwrap();
    let mut alive: Option<u32> = None;
    for i in 0..2000i32 {
        let origin = Vec3i(10 + i, 0, 10 + i * 3);
        let id = a.place_free("nexus.b", origin, (i % 24) as u8).unwrap();
        if i % 3 == 0
            && let Some(prev) = alive
        {
            let _ = a.remove(prev);
        }
        alive = Some(id);
        if i % 200 == 0 {
            assert_invariants(&a);
        }
    }
    assert_invariants(&a);
}

/// 随机压力：500 模块随机放置（随机 def/位置/旋转），不变量全程成立
#[test]
fn random_stress_500() {
    let mut a = Assembly::new();
    a.register(def("nexus.b", Category::Structure, [1, 1, 1]));
    a.register(def("nexus.b2", Category::Structure, [2, 1, 1]));
    a.register(def("nexus.w", Category::Wheel, [1, 1, 1]));
    a.register(def_l("nexus.l"));
    a.place_root("nexus.b", Vec3i(0, 0, 0), 0).unwrap();

    let mut rng = 0x12345678u32; // 确定性伪随机
    let mut placed = 0;
    let mut rejected = 0;
    let defs = ["nexus.b", "nexus.b2", "nexus.w", "nexus.l"];
    for i in 0..500 {
        rng = rng.wrapping_mul(1664525).wrapping_add(1013904223);
        let x = (rng >> 8) as i32 % 8 - 4;
        rng = rng.wrapping_mul(1664525).wrapping_add(1013904223);
        let y = (rng >> 8) as i32 % 3;
        rng = rng.wrapping_mul(1664525).wrapping_add(1013904223);
        let z = (rng >> 8) as i32 % 8 - 4;
        rng = rng.wrapping_mul(1664525).wrapping_add(1013904223);
        let rot = ((rng >> 8) % 24) as u8;
        let did = defs[(i % 4) as usize];
        match a.place_free(did, Vec3i(x, y, z), rot) {
            Ok(_) => placed += 1,
            Err(PlaceError::Overlap { .. }) | Err(PlaceError::NoConnection) => rejected += 1,
            Err(e) => panic!("意外错误: {:?} (i={})", e, i),
        }
        if i % 50 == 0 {
            assert_invariants(&a);
        }
    }
    assert!(placed > 100, "应该能放进去至少 100 个（实际 {}）", placed);
    assert_eq!(placed + rejected, 500);
    assert_invariants(&a);
}

/// 桥接移除 → 碎片保留在装配（remove 不删碎片）+ 重连后碎片消除
#[test]
fn bridge_remove_and_reconnect() {
    let mut a = Assembly::new();
    a.register(def("nexus.b", Category::Structure, [1, 1, 1]));
    let root = a.place_root("nexus.b", Vec3i(0, 0, 0), 0).unwrap();
    let mut chain = vec![root];
    for i in 1..5 {
        let id = a.place("nexus.b", Vec3i(i, 0, 0), 0).unwrap();
        chain.push(id);
    }
    // 移除桥接（中间）→ 右侧 2 个成为碎片（仍保留在装配）
    let frags = a.remove(chain[2]).unwrap();
    assert_eq!(frags.len(), 1, "应有一个碎片组");
    assert_eq!(frags[0].len(), 2, "碎片应有 2 个模块");
    assert_eq!(a.len(), 4, "碎片保留在装配（remove 不删碎片）");
    assert_invariants(&a);

    // 重连：碎片已被 core 内聚归零（vehicle=0），贴着散落件的严格放置拒绝——语义诚实；
    // 玩家式重连 = 拿起散落模块再吸附回车体（与游戏内拿起/放下流程一致）
    let mut broken: Vec<(String, Vec3i, u8)> = frags[0]
        .iter()
        .map(|&fid| {
            let md = &a.modules[&fid];
            (md.def_id.clone(), md.origin, md.rotation)
        })
        .collect();
    // 散落件仍在场：贴"车体+散落件"的落点应诚实报 Attach(1)（严格吸附被拒，并入可行）
    assert!(
        matches!(
            a.probe_place_with_vehicle("nexus.b", Vec3i(2, 0, 0), 0, 1),
            Ok(voxel_core::assembly::ProbeResult::Attach(1))
        ),
        "车体+散落件邻接应报 Attach"
    );
    for &fid in &frags[0] {
        a.remove(fid).unwrap();
    }
    assert!(
        matches!(
            a.probe_place_with_vehicle("nexus.b", Vec3i(5, 0, 3), 0, 1),
            Ok(voxel_core::assembly::ProbeResult::Free)
        ),
        "纯散落邻接应报 Free 而非吸附"
    );
    // 补回桥接件（吸附回车体），随后散落模块按依赖顺序重连
    assert!(
        a.place_with_vehicle("nexus.b", Vec3i(2, 0, 0), 0, 1)
            .is_ok()
    );
    while !broken.is_empty() {
        let mut progressed = false;
        for i in 0..broken.len() {
            let (did, origin, rot) = broken[i].clone();
            if a.place_with_vehicle(&did, origin, rot, 1).is_ok() {
                broken.remove(i);
                progressed = true;
                break;
            }
        }
        assert!(progressed, "重连卡死：{:?}", broken);
    }
    let frags2 = a.detect_fragments();
    assert_eq!(frags2.len(), 0, "重连后应无碎片");
    assert_eq!(a.len(), 5);
}
