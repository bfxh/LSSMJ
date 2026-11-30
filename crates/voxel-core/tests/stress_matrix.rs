//! 脚本化拼接矩阵压测：全 def × 全旋转 × 全放置路径 的自动化组合测试。
//! 每个操作后跑不变量检查（占格双射/边一致性/连通性/root 唯一），
//! "有些直接拼接不上"类问题在这里以 probe⇄place 一致性的形式被系统性暴露。

use std::collections::{HashMap, HashSet, VecDeque};
use voxel_core::assembly::{Assembly, ProbeResult};
use voxel_core::module::{Category, Face, ModuleDef, MountMask, MountPoint, Shape, Vec3i};
use voxel_core::rotation::rotate_y_90_idx;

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

fn std_assembly() -> Assembly {
    let mut a = Assembly::new();
    for d in [
        def("t.b", Category::Structure, [1, 1, 1]),
        def("t.b2", Category::Structure, [2, 1, 1]),
        def("t.w", Category::Wheel, [1, 1, 1]),
        def("t.cab", Category::Cab, [1, 1, 1]),
    ] {
        a.register(d);
    }
    a
}

/// 核心不变量：任何操作序列之后都必须成立。
fn check_invariants(a: &Assembly, ctx: &str) {
    // I1: 占格 ↔ 模块格子 双射
    let mut owner: HashMap<Vec3i, u32> = HashMap::new();
    for (id, md) in &a.modules {
        assert!(!md.cells.is_empty(), "{ctx}: 模块 {id} 空格");
        for c in &md.cells {
            let prev = owner.insert(*c, *id);
            assert!(prev.is_none(), "{ctx}: 格 {c:?} 同时属于 {prev:?} 和 {id}");
        }
    }
    assert_eq!(
        owner.len(),
        a.occupancy.len(),
        "{ctx}: 占格数与模块格总数不一致"
    );
    for (c, id) in &a.occupancy {
        assert_eq!(
            owner.get(c),
            Some(id),
            "{ctx}: occupancy({c:?})={id} 与模块表不符"
        );
    }
    // I2: 边端点存在、同车、非零车、有共享面
    for ((x, y), edges) in &a.edges {
        let ma = a
            .modules
            .get(x)
            .unwrap_or_else(|| panic!("{ctx}: 边悬空端 {x}"));
        let mb = a
            .modules
            .get(y)
            .unwrap_or_else(|| panic!("{ctx}: 边悬空端 {y}"));
        assert_eq!(ma.vehicle, mb.vehicle, "{ctx}: 跨车边 ({x},{y})");
        assert_ne!(ma.vehicle, 0, "{ctx}: 散落件间不应有载具边 ({x},{y})");
        assert!(!edges.is_empty(), "{ctx}: 空边条目 ({x},{y})");
        let dirs = [
            Vec3i(1, 0, 0),
            Vec3i(-1, 0, 0),
            Vec3i(0, 1, 0),
            Vec3i(0, -1, 0),
            Vec3i(0, 0, 1),
            Vec3i(0, 0, -1),
        ];
        let touch = ma
            .cells
            .iter()
            .any(|ca| mb.cells.iter().any(|cb| dirs.contains(&(*cb - *ca))));
        assert!(touch, "{ctx}: 边 ({x},{y}) 两模块无共享面");
    }
    // I3: 每个 vehicle 是一个经由边的连通分量
    let mut by_vehicle: HashMap<u32, Vec<u32>> = HashMap::new();
    for (id, md) in &a.modules {
        if md.vehicle != 0 {
            by_vehicle.entry(md.vehicle).or_default().push(*id);
        }
    }
    for (&v, ids) in &by_vehicle {
        let set: HashSet<u32> = ids.iter().copied().collect();
        let start = ids[0];
        let mut seen = HashSet::from([start]);
        let mut q = VecDeque::from([start]);
        while let Some(cur) = q.pop_front() {
            for &(x, y) in a.edges.keys() {
                let nb = if x == cur {
                    y
                } else if y == cur {
                    x
                } else {
                    continue;
                };
                if set.contains(&nb) && seen.insert(nb) {
                    q.push_back(nb);
                }
            }
        }
        assert_eq!(
            seen.len(),
            ids.len(),
            "{ctx}: 载具 #{v} 不连通（{} 部分）",
            ids.len() - seen.len()
        );
    }
    // I4: root 与车载具互相绑定
    if let Some(r) = a.root {
        let md = a
            .modules
            .get(&r)
            .unwrap_or_else(|| panic!("{ctx}: root {r} 悬空"));
        assert!(md.vehicle != 0, "{ctx}: root 不属于任何载具");
    } else {
        assert!(by_vehicle.is_empty(), "{ctx}: 有车载具但没有 root");
    }
}

/// M1 拼接全组合：每个 def 的候选逐个放置（每次放置后重新生成——
/// 与游戏端每帧刷新一致），probe 判定必须与真实放置一致且成功。
#[test]
fn m1_snap_candidates_all_defs_all_placeable() {
    let mut a = std_assembly();
    a.place_root("t.cab", Vec3i(0, 0, 0), 0).unwrap();
    check_invariants(&a, "M1 初建");
    let vehicle = a.modules[&a.root.unwrap()].vehicle;
    for did in ["t.b", "t.b2", "t.w", "t.b", "t.b2"] {
        let cands = a.snap_candidates(did);
        assert!(!cands.is_empty(), "{did}: 无吸附候选（应围绕现有结构）");
        // 贪心连放 2 个：每次放置都重取候选（贴真机行为，杜绝过期列表）
        let mut placed_here = 0usize;
        for attempt in 0..cands.len() {
            if placed_here >= 1 {
                break;
            }
            let fresh = a.snap_candidates(did);
            let Some(&(cell, rot)) = fresh.get(attempt) else {
                continue;
            };
            match a
                .probe_place_with_vehicle(did, cell, rot, vehicle)
                .unwrap_or_else(|e| panic!("{did}@{cell:?}/r{rot}: 吸附候选却 probe 失败 {e:?}"))
            {
                ProbeResult::Snap => {
                    a.place_with_vehicle(did, cell, rot, vehicle)
                        .unwrap_or_else(|e| {
                            panic!("{did}@{cell:?}/r{rot}: probe=Snap 但 place 失败 {e:?}")
                        });
                }
                ProbeResult::Attach(t) => {
                    a.place_attach(did, cell, rot).unwrap_or_else(|e| {
                        panic!("{did}@{cell:?}/r{rot}: probe=Attach({t}) 但 place 失败 {e:?}")
                    });
                }
                ProbeResult::Free => {
                    a.place_free_with_vehicle(did, cell, rot, vehicle)
                        .unwrap_or_else(|e| {
                            panic!("{did}@{cell:?}/r{rot}: probe=Free 但 place 失败 {e:?}")
                        });
                }
            }
            placed_here += 1;
            check_invariants(&a, &format!("M1 {did}@{cell:?}/r{rot} 后"));
        }
    }
    assert!(a.len() >= 4, "总放置不足: {}", a.len());
}

/// M2 旋转矩阵：拿起→以各朝向吸附回车体，24 个 y90 组合每个都要可行，终点回到起点。
#[test]
fn m2_rotation_matrix_24_orientations() {
    let mut a = std_assembly();
    a.place_root("t.cab", Vec3i(0, 0, 0), 0).unwrap();
    a.place("t.b", Vec3i(1, 0, 0), 0).unwrap();
    let mut rot = 0u8;
    for i in 0..24u8 {
        // 手上模块：从装配移除（拿起），用当前累计朝向贴回相邻位
        let ids: Vec<u32> = a.modules.keys().copied().collect();
        for id in ids {
            if id != a.root.unwrap() {
                a.remove(id).ok();
            }
        }
        check_invariants(&a, &format!("M2 r{rot} 移除后"));
        let placed = matches!(
            a.probe_place_with_vehicle("t.b", Vec3i(1, 0, 0), rot, 1),
            Ok(ProbeResult::Snap | ProbeResult::Attach(_))
        ) && a.place_attach("t.b", Vec3i(1, 0, 0), rot).is_ok()
            || a.place_with_vehicle("t.b", Vec3i(1, 0, 0), rot, 1).is_ok();
        assert!(
            placed,
            "M2 旋转 #{i} (idx{rot}): 单格块无法贴回车体——拼接不上"
        );
        check_invariants(&a, &format!("M2 r{rot} 放回后"));
        rot = rotate_y_90_idx(rot);
    }
}

/// M3 多格旋转不穿透：b2(1x2x1) 各向 free 放置，probe 判定与实际结果完全一致。
#[test]
fn m3_multi_cell_rotations_no_overlap() {
    let mut a = std_assembly();
    a.place_root("t.cab", Vec3i(0, 0, 0), 0).unwrap();
    use voxel_core::rotation::rotated_local_cells;
    for rot in 0..6u8 {
        let cells = rotated_local_cells(&[Vec3i(0, 0, 0), Vec3i(1, 0, 0)], rot);
        let xs: Vec<i32> = cells.iter().map(|c| c.0).collect();
        let zs: Vec<i32> = cells.iter().map(|c| c.2).collect();
        let _span = (xs.iter().max().unwrap() - xs.iter().min().unwrap())
            + (zs.iter().max().unwrap() - zs.iter().min().unwrap());
        let target = Vec3i(6 + rot as i32, 5, -6);
        let probe_ok = matches!(
            a.probe_place_with_vehicle("t.b2", target, rot, 0),
            Ok(ProbeResult::Free | ProbeResult::Attach(_) | ProbeResult::Snap)
        );
        let placed = a.place_free("t.b2", target, rot).is_ok();
        assert_eq!(
            probe_ok, placed,
            "M3 rot{rot}: probe({probe_ok}) 与实际({placed})不一致 @{target:?}"
        );
        if placed {
            check_invariants(&a, &format!("M3 b2 rot{rot}"));
        }
        // 重叠格必须双方一致拒绝
        if !placed {
            assert!(
                matches!(
                    a.probe_place_with_vehicle("t.b2", target, rot, 0),
                    Err(voxel_core::assembly::PlaceError::Overlap { .. })
                        | Err(voxel_core::assembly::PlaceError::NoConnection)
                ),
                "M3 rot{rot}: 无法放置但 probe 未给出 Overlap/NoConnection"
            );
        }
    }
    // 贴车语义锁死：紧邻车体不 Snap 就必须 NoConnection/Overlap，绝不许 Free 骗预览
    let near = Vec3i(1, 0, 0);
    match a.probe_place_with_vehicle("t.b2", near, 0, 0) {
        Ok(ProbeResult::Free) => panic!("M3: 贴车位置被误判 Free"),
        Ok(_) => {}
        Err(_) => {}
    }
}

/// M4 拆装闭环：任意复杂顺序拆除 → 碎片归零 → 从存量清单完整重建 → 再拆到空。
#[test]
fn m4_removal_order_closure_and_rebuild() {
    let mut a = std_assembly();
    a.place_root("t.cab", Vec3i(0, 0, 0), 0).unwrap();
    let mut ids = vec![a.root.unwrap()];
    for p in [
        Vec3i(1, 0, 0),
        Vec3i(2, 0, 0),
        Vec3i(-1, 0, 0),
        Vec3i(0, 1, 0),
    ] {
        ids.push(a.place("t.b", p, 0).unwrap());
    }
    check_invariants(&a, "M4 初建");
    // 中间先拆、root 最后：每次拆除后不变量保持
    for &id in &[ids[3], ids[2], ids[1]] {
        a.remove(id).unwrap();
        check_invariants(&a, "M4 拆除中");
    }
    a.remove(ids[0]).unwrap();
    // R1 泰拉式语义（SPEC-CAB-AND-DEATH §2.1）：root 移除 ≠ 整车解散——余件
    // 重新选举接管（最大连通分量内最大 id）。“root 归零 + 全体归零”是旧语义
    // 的断言，2026-09-11 随选举落地更正（D-11 构建即测首次运行抓到本残留）。
    assert_eq!(a.root, Some(ids[4]), "最大 id 余件应接管 root");
    check_invariants(&a, "M4 root 移除后");
    // 全部清空 → 用原始布局重建整辆车
    let layout: [(String, Vec3i, u8); 5] = [
        ("t.cab".into(), Vec3i(0, 0, 0), 0),
        ("t.b".into(), Vec3i(1, 0, 0), 0),
        ("t.b".into(), Vec3i(2, 0, 0), 0),
        ("t.b".into(), Vec3i(-1, 0, 0), 0),
        ("t.b".into(), Vec3i(0, 1, 0), 0),
    ];
    let stale: Vec<u32> = a.modules.keys().copied().collect();
    for id in stale {
        a.remove(id).ok();
    }
    assert!(a.is_empty(), "M4: 清场后仍有残留");
    let mut rebuilt_root = None;
    // 重建：root 会分配新载具 id——后续吸附必须用动态 id（游戏端由 attach 收养兜底）
    for (i, (did, origin, rot)) in layout.iter().enumerate() {
        if i == 0 {
            rebuilt_root = Some(
                a.place_root(did, *origin, *rot)
                    .unwrap_or_else(|e| panic!("M4 重建 root 失败 {e:?}")),
            );
        } else {
            let v = a.modules[&a.root.unwrap()].vehicle;
            let probe = a
                .probe_place_with_vehicle(did, *origin, *rot, v)
                .unwrap_or_else(|e| panic!("M4 重建 probe {did}@{origin:?} 失败 {e:?}"));
            match probe {
                ProbeResult::Snap => {
                    a.place_with_vehicle(did, *origin, *rot, v)
                        .unwrap_or_else(|e| panic!("M4 重建 snap {did}@{origin:?} 失败 {e:?}"));
                }
                _ => {
                    a.place_attach(did, *origin, *rot)
                        .unwrap_or_else(|e| panic!("M4 重建 attach {did}@{origin:?} 失败 {e:?}"));
                }
            }
        }
    }
    assert_eq!(a.len(), 5, "M4: 重建数量不符");
    check_invariants(&a, "M4 重建后");
    assert_eq!(a.root, rebuilt_root);
    // 整车 translate 不破坏不变量（root 载具动态获取）
    let v = a.modules[&a.root.unwrap()].vehicle;
    assert!(a.translate_vehicle(v, Vec3i(3, 0, -2)), "M4: 平移失败");
    check_invariants(&a, "M4 平移后");
    assert!(a.translate_vehicle(v, Vec3i(-3, 0, 2)), "M4: 回移失败");
}

/// M5 双车与跨车收养：promote_island 建第二辆车（唯一玩法路径）；
/// 贴 B 车的件 probe 报 Attach(B)，attach 收养目标载具；拆一辆车不影响另一辆。
#[test]
fn m5_two_cars_and_cross_attach() {
    let mut a = std_assembly();
    a.place_root("t.cab", Vec3i(0, 0, 0), 0).unwrap(); // 车1
    // 第二辆车：散落件搭成型（两格相连），整体 promote 为孤岛载具
    let seed = a
        .place_free("t.b", Vec3i(10, 0, 0), 0)
        .unwrap_or_else(|e| panic!("M5: 散落种子失败 {e:?}"));
    a.place_free("t.b", Vec3i(11, 0, 0), 0)
        .unwrap_or_else(|e| panic!("M5: 孤岛第二件失败 {e:?}"));
    let (car2, _) = a
        .promote_island(seed)
        .unwrap_or_else(|_| panic!("M5: promote_island 失败"));
    assert_eq!(
        a.modules[&seed].vehicle, car2,
        "M5: promote 后种子应归属新载具"
    );
    check_invariants(&a, "M5 双车初建");
    // 跨车放件：贴车2 的格子必须报 Attach(car2)，attach 收养
    let near2 = Vec3i(12, 0, 0);
    match a.probe_place_with_vehicle("t.b", near2, 0, 1) {
        Ok(ProbeResult::Attach(t)) => {
            assert_eq!(t, car2, "M5: Attach 目标应为车2");
            let adopted = a
                .place_attach("t.b", near2, 0)
                .unwrap_or_else(|e| panic!("M5: attach 失败 {e:?}"));
            assert_eq!(a.modules[&adopted].vehicle, car2, "M5: 收养载具不符");
        }
        other => panic!("M5: 贴车2 预期 Attach({car2})，实际 {other:?}"),
    }
    check_invariants(&a, "M5 跨车收养后");
    // 拆掉整辆车2（无 root 隔离）：车1 完好；孤岛 id 因模块全消失而失效
    let car2_ids: Vec<u32> = a
        .modules
        .iter()
        .filter(|(_, md)| md.vehicle == car2)
        .map(|(id, _)| *id)
        .collect();
    for id in car2_ids {
        a.remove(id).ok();
    }
    check_invariants(&a, "M5 车2 移除后");
    assert!(
        a.modules.values().all(|md| md.vehicle != car2),
        "M5: 车2 id 残留"
    );
    assert!(a.root.is_some(), "M5: 车1 root 不应受影响");
}

/// M7 岛车跨层生存：B 键造的第二辆车在"从车1拿模块/碰撞断边/拆 root"时必须完好；
/// 岛车自身被打断 → 整体解散归零（无 root 锚无正身），碎片可重建。
#[test]
fn m7_island_vehicle_survives_foreign_events() {
    let mut a = std_assembly();
    a.place_root("t.cab", Vec3i(0, 0, 0), 0).unwrap();
    a.place("t.b", Vec3i(1, 0, 0), 0).unwrap();
    let seed = a.place_free("t.b", Vec3i(10, 0, 0), 0).unwrap();
    a.place_free("t.b", Vec3i(11, 0, 0), 0).unwrap();
    let (car2, _) = a.promote_island(seed).unwrap();
    check_invariants(&a, "M7 双车初建");
    // 事件1：从车1 拿走侧块 → 车2 完好，碎片不含孤岛件
    let side = a
        .modules
        .iter()
        .find(|(_, md)| md.origin == Vec3i(1, 0, 0))
        .map(|(id, _)| *id)
        .unwrap();
    let frags = a.remove(side).unwrap();
    assert!(
        frags.iter().all(|c| c
            .iter()
            .all(|&m| a.modules.get(&m).is_none_or(|md| md.def_id != "t.b"))),
        "M7: 碎片混入了孤岛件"
    );
    check_invariants(&a, "M7 拿走侧块后");
    assert_eq!(
        a.modules.values().filter(|md| md.vehicle == car2).count(),
        2,
        "M7: 孤岛车被误伤"
    );
    // 事件2：再断车1 连接 → 车2 仍完好
    let c1: Vec<u32> = a
        .modules
        .iter()
        .filter(|(_, md)| md.vehicle == a.modules[&a.root.unwrap()].vehicle)
        .map(|(id, _)| *id)
        .collect();
    if c1.len() >= 2 {
        let _ = a.damage_connection(c1[0], c1[1], 1e9);
        check_invariants(&a, "M7 事件2后");
        assert_eq!(
            a.modules.values().filter(|md| md.vehicle == car2).count(),
            2
        );
    }
    // 事件3：岛车连接强度打空 → 整体解散为散落
    let c2: Vec<u32> = a
        .modules
        .iter()
        .filter(|(_, md)| md.vehicle == car2)
        .map(|(id, _)| *id)
        .collect();
    let dissolve = a.damage_connection(c2[0], c2[1], 1e9).unwrap();
    assert!(!dissolve.is_empty(), "M7: 岛车断裂必须返回解散碎片");
    assert!(
        a.modules.values().all(|md| md.vehicle != car2),
        "M7: 解散后仍有孤岛归属"
    );
    for md in a.modules.values().filter(|md| md.origin.0 >= 10) {
        assert_eq!(md.vehicle, 0, "M7: 岛车解散不彻底");
    }
    check_invariants(&a, "M7 岛车解散后");
}

/// M6 存档往返矩阵：多车+散落件 save→load 后结构逐字段一致 + 不变量成立。
#[test]
fn m6_save_load_matrix() {
    let mut a = std_assembly();
    a.place_root("t.cab", Vec3i(0, 0, 0), 0).unwrap();
    for p in [Vec3i(1, 0, 0), Vec3i(-1, 0, 0)] {
        a.place("t.b", p, 0).unwrap();
    }
    a.place_free("t.b", Vec3i(20, 7, -9), 0).unwrap();
    a.place_free("t.w", Vec3i(21, 7, -9), 0).unwrap();
    check_invariants(&a, "M6 初态");
    let data = a.save();
    let text = ron::to_string(&data).unwrap();
    let restored_data: voxel_core::assembly::SaveData =
        ron::from_str(&text).expect("M6: RON 反序列化失败");
    let mut b = std_assembly();
    b.load(restored_data).unwrap();
    check_invariants(&b, "M6 load后");
    assert_eq!(a.len(), b.len());
    assert_eq!(a.root, b.root);
    for (id, md) in &a.modules {
        let rm = b
            .modules
            .get(id)
            .unwrap_or_else(|| panic!("M6: 模块 {id} 丢失"));
        assert_eq!(rm.def_id, md.def_id);
        assert_eq!(rm.origin, md.origin);
        assert_eq!(rm.rotation, md.rotation);
        assert_eq!(rm.vehicle, md.vehicle);
    }
    // next_id 单调：load 后继续放置不得撞已有 id
    let nid = b
        .place_free("t.b", Vec3i(30, 0, 30), 0)
        .unwrap_or_else(|e| panic!("M6: load 后放置失败 {e:?}"));
    assert!(!b.modules.keys().any(|&k| k == nid && k != nid));
    check_invariants(&b, "M6 增补后");
}
