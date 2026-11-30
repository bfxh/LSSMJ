//! 审计修复回归测试：每条测试对应一次真实漏洞挖掘的修复，
//! 防止回归。全部为纯逻辑测试（无渲染/物理依赖）。

use voxel_core::assembly::Assembly;
use voxel_core::assembly::{SavedEdge, SavedModule};
use voxel_core::module::{Category, Face, ModuleDef, MountMask, MountPoint, Shape, Vec3i};
use voxel_core::rotation::{rotate_x_90_idx, rotate_y_90_idx, rotated_local_cells};

fn block_def(id: &str) -> ModuleDef {
    ModuleDef {
        value: 0,
        script: None,
        id: id.into(),
        name: id.into(),
        corp: "nexus".into(),
        category: Category::Structure,
        mass: 10.0,
        hp: 100,
        shape: Shape::Block { dims: [1, 1, 1] },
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

/// 2x1x1 模块：多格形状，旋转错误会立刻在 cells/mounts 上露馅
fn bar_def(id: &str) -> ModuleDef {
    ModuleDef {
        value: 0,
        script: None,
        id: id.into(),
        name: id.into(),
        corp: "nexus".into(),
        category: Category::Structure,
        mass: 10.0,
        hp: 100,
        shape: Shape::Block { dims: [2, 1, 1] },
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

/// 不变量：每个模块的 cells 必须能由 (origin, rotation, def) 精确重建——
/// rotation 字段与几何脱钩是 P0 级数据损坏（存档往返车变形的根因）
fn assert_rotation_cells_consistent(a: &Assembly, ctx: &str) {
    for (id, md) in &a.modules {
        let def = &a.defs[&md.def_id];
        let rebuilt: std::collections::HashSet<Vec3i> =
            rotated_local_cells(&def.shape.local_cells(), md.rotation)
                .into_iter()
                .map(|c| md.origin + c)
                .collect();
        let actual: std::collections::HashSet<Vec3i> = md.cells.iter().copied().collect();
        assert_eq!(
            rebuilt, actual,
            "{ctx}: 模块 {id} 的 rotation 与 cells 脱钩（rotation={}）",
            md.rotation
        );
        // 挂点必须落在自身占用格上
        for w in &md.mounts {
            assert!(
                actual.contains(&w.cell),
                "{ctx}: 模块 {id} 挂点 {:?} 不在占用格内",
                w.cell
            );
        }
    }
}

/// P0 回归：整车旋转对"非 Y 幂朝向"的模块（旧实现右复合 + 逆时针方向恒错，
/// 24 态中 20 种 mounts 与 cells 脱钩、连接边被 rebuild 判死 → 整车解体）
#[test]
fn rotate_vehicle_y_keeps_rotation_consistent_for_all_orientations() {
    for start_rot in [0u8, rotate_x_90_idx(0), rotate_y_90_idx(rotate_x_90_idx(0))] {
        for clockwise in [true, false] {
            let mut a = Assembly::new();
            a.register(block_def("nexus.b"));
            let root = a.place_root("nexus.b", Vec3i(0, 0, 0), 0).unwrap();
            let bar = a
                .place("nexus.b", Vec3i(1, 0, 0), start_rot)
                .unwrap_or_else(|e| panic!("rot={start_rot} 放置失败 {e:?}"));
            let v = a.modules[&root].vehicle;
            let before_edges = a.edges.len();
            assert!(
                a.rotate_vehicle_y(v, clockwise),
                "rot={start_rot} cw={clockwise} 旋转被拒"
            );
            let ctx = format!("rot={start_rot} cw={clockwise}");
            assert_rotation_cells_consistent(&a, &ctx);
            // 连接边保留：旧 bug 下 rebuild_edges 用错位 mounts 判不出原连接
            assert_eq!(
                a.edges.len(),
                before_edges,
                "{ctx}: 旋转后连接边丢失（整车会被判碎片解体）"
            );
            // 存档往返几何不变
            let saved = a.save();
            let mut b = Assembly::new();
            b.register(block_def("nexus.b"));
            b.load(saved).unwrap();
            assert_rotation_cells_consistent(&b, &ctx);
            let bar_cells: Vec<Vec3i> = b.modules[&bar].cells.clone();
            let a_cells: Vec<Vec3i> = a.modules[&bar].cells.clone();
            assert_eq!(a_cells, bar_cells, "{ctx}: 存档往返后几何变形");
        }
    }
}

/// P1 回归：set_module_origin 移走模块后幽灵边必须清除
/// （旧实现边表仍声称"相连"，damage_connection 会隔空打碎早已离开的模块）
#[test]
fn set_module_origin_removes_ghost_edges() {
    let mut a = Assembly::new();
    a.register(block_def("nexus.b"));
    let root = a.place_root("nexus.b", Vec3i(0, 0, 0), 0).unwrap();
    let b = a.place("nexus.b", Vec3i(1, 0, 0), 0).unwrap();
    let key = (root.min(b), root.max(b));
    assert!(a.edges.contains_key(&key));
    assert!(a.set_module_origin(b, Vec3i(5, 0, 5)));
    assert!(
        !a.edges.contains_key(&key),
        "模块移走后边必须清除（幽灵边 = 隔空伤害/碎片误判）"
    );
}

/// P1 回归：恶意存档重复模块 id 必须拒绝，且失败不污染当前世界（原子加载）
#[test]
fn load_rejects_duplicate_module_id_and_stays_atomic() {
    let mut a = Assembly::new();
    a.register(block_def("nexus.b"));
    a.place_root("nexus.b", Vec3i(0, 0, 0), 0).unwrap();
    let len_before = a.len();
    let mut bad = a.save();
    bad.modules.push(SavedModule {
        id: 0,
        def_id: "nexus.b".into(),
        origin: Vec3i(9, 0, 9),
        rotation: 0,
        vehicle: 1,
        hp: 100,
    });
    let err = a.load(bad).unwrap_err();
    assert!(err.contains("重复模块 id"), "实际错误: {err}");
    // 原子性：失败后原世界原封不动（旧实现残留半加载状态不可恢复）
    assert_eq!(a.len(), len_before);
    assert!(a.occupancy.contains_key(&Vec3i(0, 0, 0)));
}

/// P1 回归：加载重叠存档失败时，当前世界必须完好（旧实现中途 return 留下残废世界）
#[test]
fn load_failure_keeps_previous_world_intact() {
    let mut a = Assembly::new();
    a.register(block_def("nexus.b"));
    a.place_root("nexus.b", Vec3i(0, 0, 0), 0).unwrap();
    let m1 = a.place("nexus.b", Vec3i(1, 0, 0), 0).unwrap();
    let mut bad = a.save();
    bad.modules.push(SavedModule {
        id: 99,
        def_id: "nexus.b".into(),
        origin: Vec3i(1, 0, 0), // 与 m1 重叠
        rotation: 0,
        vehicle: 1,
        hp: 100,
    });
    assert!(a.load(bad.clone()).is_err());
    assert_eq!(a.len(), 2, "失败后世界不得残留半加载状态");
    assert!(a.modules.contains_key(&m1));
    // 修复后同档重试也应稳定失败
    assert!(a.load(bad).is_err());
    assert_eq!(a.len(), 2);
}

/// P1 回归：幽灵边（无真实接触面的边）加载时必须丢弃
/// （旧实现只查模块存在性+同车——damage_connection 会隔空打碎远处的车）
#[test]
fn load_drops_ghost_edges_without_contact() {
    let mut a = Assembly::new();
    a.register(block_def("nexus.b"));
    let root = a.place_root("nexus.b", Vec3i(0, 0, 0), 0).unwrap();
    let far = a.place_free("nexus.b", Vec3i(50, 0, 50), 0).unwrap();
    let mut data = a.save();
    data.modules.iter_mut().for_each(|m| m.vehicle = 1);
    // 注入幽灵边：root 与远处的 far 之间，两模块根本不相邻
    data.edges.push(SavedEdge {
        a: root,
        b: far,
        face_a: Face::East,
        face_b: Face::West,
        strength: 100.0,
    });
    let mut b = Assembly::new();
    b.register(block_def("nexus.b"));
    b.load(data).unwrap();
    assert!(
        !b.edges.contains_key(&(root.min(far), root.max(far))),
        "无接触面的幽灵边必须丢弃"
    );
}

/// P2 回归：恶意存档 hp 超过 def.hp 必须被 clamp
#[test]
fn load_clamps_hp_to_def_max() {
    let mut a = Assembly::new();
    a.register(block_def("nexus.b"));
    let mut data = a.save();
    data.modules.push(SavedModule {
        id: 7,
        def_id: "nexus.b".into(),
        origin: Vec3i(0, 0, 0),
        rotation: 0,
        vehicle: 1,
        hp: 999_999,
    });
    data.root = Some(7);
    let mut b = Assembly::new();
    b.register(block_def("nexus.b"));
    b.load(data).unwrap();
    assert_eq!(b.modules[&7].hp, 100, "hp 不得绕过 def.hp 上限");
}

/// P1 回归：u32 溢出毒档（next_id/next_vehicle = u32::MAX）不得 panic
#[test]
fn load_huge_counters_do_not_overflow() {
    let mut a = Assembly::new();
    a.register(block_def("nexus.b"));
    let mut data = a.save();
    data.next_id = u32::MAX;
    data.next_vehicle = u32::MAX;
    data.modules.push(SavedModule {
        id: 5,
        def_id: "nexus.b".into(),
        origin: Vec3i(0, 0, 0),
        rotation: 0,
        vehicle: 1,
        hp: 100,
    });
    data.root = Some(5);
    let mut b = Assembly::new();
    b.register(block_def("nexus.b"));
    b.load(data).unwrap();
    // load 后继续操作走满 id 空间：第一次拿到 MAX，第二次撞 id 报错而不是 panic
    let first = b.place("nexus.b", Vec3i(1, 0, 0), 0).unwrap();
    assert_eq!(first, u32::MAX);
    assert!(b.place("nexus.b", Vec3i(2, 0, 0), 0).is_err());
}

/// P1 回归：空占用格 def（dims>64 静默返回空 cells）不得放行
/// （旧实现造出 0 格模块 → vehicle_center 的 (max-min+1) i32 溢出 panic）
#[test]
fn empty_shape_def_rejected_at_place() {
    let mut a = Assembly::new();
    let mut bad = block_def("nexus.bad");
    bad.shape = Shape::Block { dims: [65, 1, 1] };
    a.register(bad);
    assert!(
        a.place_root("nexus.bad", Vec3i(0, 0, 0), 0).is_err(),
        "0 占用格模块必须拒绝（质心计算 i32 溢出 panic 源）"
    );
}

/// P2 回归：promote_island 不得静默吞并相邻岛车（第二辆车）
#[test]
fn promote_island_rejects_swallowing_existing_vehicle() {
    let mut a = Assembly::new();
    a.register(block_def("nexus.b"));
    a.place_root("nexus.b", Vec3i(0, 0, 0), 0).unwrap();
    // 第二辆车（岛车）
    let seed = a.place_free("nexus.b", Vec3i(10, 0, 0), 0).unwrap();
    a.place_free("nexus.b", Vec3i(11, 0, 0), 0).unwrap();
    let (car2, _) = a.promote_island(seed).unwrap();
    // 散件贴着岛车放，promote 它必须拒绝（旧实现把整辆岛车吸进新载具）
    let stray = a.place_free("nexus.b", Vec3i(12, 0, 0), 0).unwrap();
    assert!(
        a.promote_island(stray).is_err(),
        "组件含已归属载具成员时必须拒绝（静默吞并相邻岛车）"
    );
    assert_eq!(a.modules[&seed].vehicle, car2, "岛车归属不得被篡改");
}

/// P2 回归：detect_fragments 不得把岛车（玩家第二辆车）判成碎片
#[test]
fn detect_fragments_exempts_island_vehicles() {
    let mut a = Assembly::new();
    a.register(block_def("nexus.b"));
    let root = a.place_root("nexus.b", Vec3i(0, 0, 0), 0).unwrap();
    a.place("nexus.b", Vec3i(1, 0, 0), 0).unwrap();
    let seed = a.place_free("nexus.b", Vec3i(10, 0, 0), 0).unwrap();
    a.place_free("nexus.b", Vec3i(11, 0, 0), 0).unwrap();
    a.promote_island(seed).unwrap();
    // 拆掉 root 车 → 岛车不是碎片
    a.remove(root).unwrap();
    let frags = a.detect_fragments();
    assert!(
        frags.iter().flatten().all(|&m| a.modules[&m].vehicle == 0),
        "岛车成员不得出现在碎片列表（会被物理炸落）"
    );
}

/// P2 回归：同格同面多挂点时，候选吸附判定必须与放置判定一致
/// （旧实现 contact_connects 只取首个挂点，第二个挂点永远不被候选系统看到）
#[test]
fn multi_mount_same_face_candidates_match_placement() {
    let mut a = Assembly::new();
    a.register(block_def("nexus.b"));
    a.place_root("nexus.b", Vec3i(0, 0, 0), 0).unwrap();
    // 新 def：同一 cell+face 定义两个挂点，第一个只接受轮子，第二个接受任意
    let mut multi = block_def("nexus.multi");
    multi.mount_points = vec![
        MountPoint {
            cell: Vec3i(0, 0, 0),
            face: Face::West,
            accepts: MountMask::Only(vec![Category::Wheel]),
            strength: 100.0,
            layer: 0,
        },
        MountPoint {
            cell: Vec3i(0, 0, 0),
            face: Face::West,
            accepts: MountMask::Any,
            strength: 100.0,
            layer: 0,
        },
    ];
    a.register(multi);
    let target = Vec3i(1, 0, 0); // West 面贴 root 的 East 挂点
    // 放置判定：第二个挂点接受 → 可以放
    assert!(a.place("nexus.multi", target, 0).is_ok());
    a.remove(a.modules.keys().max().copied().unwrap()).unwrap();
    // 候选判定必须同样认可该位置（旧实现 find 只取第一个挂点 → 候选缺失）
    let cands = a.snap_candidates("nexus.multi");
    assert!(
        cands.contains(&(target, 0)),
        "多挂点第二组合法候选不得缺失（候选 ⊂ 放置 = 预览骗人）"
    );
}

/// 边视角一致性回归：place 与 rebuild 两条路径对同一条边记录的
/// face_a 必须同视角（小 id 模块朝向大 id 模块的面）
#[test]
fn place_and_rebuild_record_edge_from_same_perspective() {
    let mut a = Assembly::new();
    a.register(bar_def("nexus.bar"));
    let root = a.place_root("nexus.bar", Vec3i(0, 0, 0), 0).unwrap();
    // 放在 root 上方：bar (2x1x1) 的 East 端贴不到，用 (0,1,0) 底面接触
    let top = a.place("nexus.bar", Vec3i(0, 1, 0), 0).unwrap();
    let key = (root.min(top), root.max(top));
    let placed_face_a = a.edges[&key][0].face_a;
    let placed_face_b = a.edges[&key][0].face_b;
    assert_eq!(
        placed_face_a,
        Face::Top,
        "face_a 应为小 id 模块朝向对方的面"
    );
    assert_eq!(placed_face_b, Face::Bottom);
    a.rebuild_edges_for_vehicle(a.modules[&top].vehicle);
    assert_eq!(
        a.edges[&key][0].face_a, placed_face_a,
        "rebuild 后视角不得翻转（place/rebuild 两路径必须同约定）"
    );
}

/// SPEC-PICK-SNAP-V1 §2#6「轮轴 ⊥ 挂面」的 core 锚（AUDIT-V2 P2-8）。
///
/// 轮 def 的挂点只做在**轮轴侧**（局部 ±X = East/West；模型轮轴就是局部 X，
/// 见 `app/src/vehicle/wheels.rs:163`）——于是 rotations_24 的面配对一生效，
/// 任一合法候选的**连接方向必然与轮轴同向**（这就是「轮轴 ⊥ 挂面」的可测形式）。
/// 反向对照用底挂轮（挂点在 Top）：同一断言在那组候选上必须**不成立**，
/// 否则本测试是恒真式、尺子无效。
///
/// 变异复算：放宽 `connect.rs` 的面配对判据（`apply_to_face(face) != wf.opposite()`
/// 改成恒不 continue）⇒ 出现「连接方向不在轮轴上」的候选 ⇒ 第一条判红。
#[test]
fn axle_side_wheel_candidates_always_connect_along_the_axle() {
    fn wheel_def(id: &str, faces: &[Face]) -> ModuleDef {
        let mut d = block_def(id);
        d.category = Category::Wheel;
        d.mass = 8.0;
        d.mount_points = faces
            .iter()
            .map(|&f| MountPoint {
                cell: Vec3i(0, 0, 0),
                face: f,
                accepts: MountMask::Any,
                strength: 100.0,
                layer: 0,
            })
            .collect();
        d
    }
    let axle_of =
        |rot: u8| voxel_core::rotation::rotations_24()[rot as usize].apply_to_face(Face::East);
    let connects_along_axle = |a: &Assembly, o: &Vec3i, rot: &u8| {
        let axle = axle_of(*rot).dir();
        a.occupancy.contains_key(&(*o + axle)) || a.occupancy.contains_key(&(*o - axle))
    };

    // 现网形态：侧挂轮（挂点在轮轴侧）
    let mut a = Assembly::new();
    a.register(block_def("nexus.s"));
    a.register(wheel_def("nexus.w", &[Face::East, Face::West]));
    a.place_root("nexus.s", Vec3i(0, 0, 0), 0).unwrap();
    let cands = a.snap_candidates("nexus.w");
    assert!(
        !cands.is_empty(),
        "侧挂轮在结构块四周必须有候选（候选集空 = 本尺空转）"
    );
    for (origin, rot) in &cands {
        let axle_face = axle_of(*rot);
        assert!(
            connects_along_axle(&a, origin, rot),
            "候选 (origin {origin:?}, rot {rot}) 的连接方向不在轮轴 {axle_face:?} 上——\
             「轮轴 ⊥ 挂面」被破坏（预览会给出装了就不滚的 rot）"
        );
    }

    // 反向对照：底挂轮的连接沿挂面法向（±Y），轮轴在水平面内 ⇒ 同一条尺必须判不成立
    let mut b = Assembly::new();
    b.register(block_def("nexus.s"));
    b.register(wheel_def("nexus.wt", &[Face::Top]));
    b.place_root("nexus.s", Vec3i(0, 0, 0), 0).unwrap();
    let top = b.snap_candidates("nexus.wt");
    assert!(!top.is_empty(), "底挂轮应有候选（结构块下方等）");
    assert!(
        top.iter().any(|(o, rot)| !connects_along_axle(&b, o, rot)),
        "反向对照失效：底挂轮候选也全落在轮轴方向上 ⇒ 上面的断言是恒真式"
    );
}
