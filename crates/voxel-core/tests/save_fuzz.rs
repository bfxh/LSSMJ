//! 毒档投喂（adversarial save fuzz）：tests 全绿≠健康，主动构造坏存档验证 load 防御。
use voxel_core::assembly::Assembly;
use voxel_core::module::{Category, ModuleDef, Shape, Vec3i};

fn defn(id: &str, category: Category, mass: f32) -> ModuleDef {
    ModuleDef {
        value: 0,
        script: None,
        id: id.to_string(),
        name: id.to_string(),
        corp: "t".into(),
        category,
        mass,
        hp: 100,
        shape: Shape::Block { dims: [1, 1, 1] },
        mount_points: vec![],
        tags: vec![],
        model_path: None,
        drive: None,
        armor: None,
    }
}

fn asm() -> Assembly {
    let mut a = Assembly::new();
    for d in [
        defn("nexus.b", Category::Structure, 10.0),
        defn("nexus.cab", Category::Cab, 30.0),
        defn("nexus.w", Category::Wheel, 8.0),
    ] {
        a.register(d);
    }
    a
}

/// 工具：直接构造 SaveData 字段的 RON，反序列化后投喂 load
fn feed(ron_body: &str) -> Result<voxel_core::assembly::LoadRepairs, String> {
    use voxel_core::assembly::{SCHEMA_VERSION, SaveData};
    // 版本门（P2-5，代行裁决 77）之后，毒档必须**先过版本、再喂结构毒**——
    // 否则三条防御测试全被版本门提前拒掉，测的就不再是 load 的清洗逻辑。
    // schema 由这里统一注入，正文里不写。
    let body = format!("schema:{SCHEMA_VERSION},");
    let ron_body = if ron_body.contains("schema:") {
        ron_body.to_string()
    } else {
        format!("{body}{ron_body}")
    };
    let full = format!("({ron_body})");
    let data: SaveData = ron::from_str(&full).map_err(|e| format!("parse: {e}"))?;
    let mut a = asm();
    a.load(data)
}

#[test]
fn poison_dangling_root_recovers() {
    // root 指向不存在的 id → 必须自愈为 Some(有效模块) 而非 None/panic
    let r = feed(
        "root:Some(99),next_id:2,next_vehicle:1,island_vehicles:[],\
modules:[(id:1,def_id:\"nexus.b\",origin:(0,0,0),rotation:0,vehicle:1,hp:100)],edges:[],\
physics:(position:(0,0,0),linear_velocity:(0,0,0),angular_velocity:(0,0,0),fragment_ids:[],driver_id:None,bodies:[])",
    );
    let rep = r.expect("悬空 root 应回退而非报错");
    // 自愈必须留痕（P2-14）：静默换 root 与「档本来就长这样」要分得开
    assert_eq!(
        rep.root_replaced,
        Some((99, 1)),
        "报告要点名「存档值 99 → 回退值 1」，实得 {:?}（全貌 {rep:?}）",
        rep.root_replaced
    );
    assert_eq!(rep.summary(), "root 悬空，回退到模块 1（存档值 99）");
    assert_eq!(rep.edges_ghost, 0, "边表本为空，不得虚报");
}

#[test]
fn poison_edge_to_missing_dropped() {
    // 边指向不存在模块 → load 后边表不得含悬空边
    let r = feed(
        "root:Some(1),next_id:3,next_vehicle:1,island_vehicles:[],\
modules:[(id:1,def_id:\"nexus.b\",origin:(0,0,0),rotation:0,vehicle:1,hp:100),(id:2,def_id:\"nexus.w\",origin:(1,0,0),rotation:0,vehicle:1,hp:60)],\
edges:[(a:1,b:77,face_a:North,face_b:South,strength:100.0)],\
physics:(position:(0,0,0),linear_velocity:(0,0,0),angular_velocity:(0,0,0),fragment_ids:[],driver_id:None,bodies:[])",
    );
    let rep = r.expect("悬空边应丢弃而非拒整档");
    assert_eq!(
        rep.edges_dangling, 1,
        "指向不存在模块的边必须逐条计数上报，实得 {rep:?}"
    );
    assert_eq!(rep.root_replaced, None, "root 合法时不得虚报回退");
}

#[test]
fn poison_unknown_def_rejected() {
    // 未知 def_id → 必须报错拒绝（不允许静默吞掉）
    let r = feed(
        "root:Some(1),next_id:2,next_vehicle:1,island_vehicles:[],\
modules:[(id:1,def_id:\"nonexistent.mod\",origin:(0,0,0),rotation:0,vehicle:0,hp:100)],edges:[],\
physics:(position:(0,0,0),linear_velocity:(0,0,0),angular_velocity:(0,0,0),fragment_ids:[],driver_id:None,bodies:[])",
    );
    assert!(r.is_err(), "未知定义必须被拒");
}

#[test]
fn poison_overlapping_cells_rejected() {
    // 两模块同格 → 必须报错
    let r = feed(
        "root:Some(1),next_id:3,next_vehicle:2,island_vehicles:[],\
modules:[(id:1,def_id:\"nexus.b\",origin:(0,0,0),rotation:0,vehicle:1,hp:100),(id:2,def_id:\"nexus.cab\",origin:(0,0,0),rotation:0,vehicle:2,hp:250)],edges:[],\
physics:(position:(0,0,0),linear_velocity:(0,0,0),angular_velocity:(0,0,0),fragment_ids:[],driver_id:None,bodies:[])",
    );
    assert!(r.is_err(), "重叠占格必须被拒");
}

#[test]
fn poison_huge_next_vehicle_capped_by_max() {
    // next_vehicle 拉到天文数字 → load 自愈到 max+1（防 id 无界增长）
    let r = feed(
        "root:Some(1),next_id:2,next_vehicle:4294967295,island_vehicles:[],\
modules:[(id:1,def_id:\"nexus.b\",origin:(0,0,0),rotation:0,vehicle:1,hp:100)],edges:[],\
physics:(position:(0,0,0),linear_velocity:(0,0,0),angular_velocity:(0,0,0),fragment_ids:[],driver_id:None,bodies:[])",
    );
    assert!(r.is_ok());
}

/// 版本毒档（AUDIT-V2 P2-5，代行裁决 77）：schema 不符 = **拒**，不是"清洗后放行"。
/// 变异复算：删掉 `Assembly::load` 首行 `check_schema` → 两条全绿放行 → 本测试红。
#[test]
fn poison_foreign_schema_rejected_not_sanitized() {
    use voxel_core::assembly::SCHEMA_VERSION;
    let base = "root:None,next_id:1,next_vehicle:1,island_vehicles:[],modules:[],edges:[],\
physics:(position:(0,0,0),linear_velocity:(0,0,0),angular_velocity:(0,0,0),fragment_ids:[],driver_id:None,bodies:[])";
    for bad in [0u32, SCHEMA_VERSION - 1, SCHEMA_VERSION + 1] {
        let r = feed(&format!("schema:{bad},{base}"));
        assert!(
            r.is_err(),
            "v{bad} 与 v{SCHEMA_VERSION} 不符必须拒，实得: {r:?}"
        );
        assert!(
            r.unwrap_err().contains("版本"),
            "拒因要点名「版本」（玩家据此换版本，而非以为档坏了）"
        );
    }
    // 正向对照：同版本空档放行（证明上面三条不是"一切皆拒"）
    let ok = feed(&format!("schema:{SCHEMA_VERSION},{base}"));
    assert!(ok.is_ok(), "同版本空档应放行: {ok:?}");
}

/// 三类坏边/孤岛**分列**计数 + 干净档零虚报（AUDIT-V2 P2-14）。
/// 变异复算：删掉任一分支的计数增量 ⇒ 对应那格判红；把三类合并成一个计数器 ⇒
/// 「跨车边 1」那格判红；把 is_quiet 写成恒 false ⇒ 干净档那格判红。
#[test]
fn poison_edge_kinds_are_counted_separately() {
    let rep = feed(
        r##"root:Some(1),next_id:4,next_vehicle:3,island_vehicles:[1,7],
modules:[(id:1,def_id:"nexus.b",origin:(0,0,0),rotation:0,vehicle:1,hp:100),
(id:2,def_id:"nexus.b",origin:(2,0,0),rotation:0,vehicle:1,hp:100),
(id:3,def_id:"nexus.b",origin:(9,0,9),rotation:0,vehicle:2,hp:100)],
edges:[(a:1,b:2,face_a:East,face_b:West,strength:100.0),
(a:1,b:3,face_a:East,face_b:West,strength:100.0)],
physics:(position:(0,0,0),linear_velocity:(0,0,0),angular_velocity:(0,0,0),fragment_ids:[],driver_id:None,bodies:[])"##,
    )
    .expect("坏边应逐条丢弃而不是拒整档");
    assert_eq!(
        rep.edges_ghost, 1,
        "1↔2 隔一格无接触面 ⇒ 幽灵边 1，实得 {rep:?}"
    );
    assert_eq!(
        rep.edges_cross_vehicle, 1,
        "1↔3 跨载具 ⇒ 跨车边 1，实得 {rep:?}"
    );
    assert_eq!(
        rep.islands_dropped, 1,
        "孤岛 7 已无模块归属 ⇒ 丢 1（孤岛 1 仍属 1/2 号模块）"
    );

    // 正向对照：干净档不得虚报（否则「有自愈」的日志会常年刷屏）
    let mut a = Assembly::new();
    a.register(defn("nexus.b", Category::Structure, 10.0));
    a.register(defn("nexus.cab", Category::Cab, 30.0));
    let r0 = a.place_root("nexus.b", Vec3i(0, 0, 0), 0).unwrap();
    // defn() 的挂点表为空，无法产生连接 —— 用散落放置造一份「干净但有两只模块」的档
    a.place_free("nexus.cab", Vec3i(5, 0, 0), 0).unwrap();
    let clean = a.save();
    let mut b = Assembly::new();
    b.register(defn("nexus.b", Category::Structure, 10.0));
    b.register(defn("nexus.cab", Category::Cab, 30.0));
    let rep = b.load(clean).expect("干净档必须放行");
    assert!(rep.is_quiet(), "干净档不得报出自愈: {rep:?}");
    assert_eq!(rep.summary(), "");
    assert_eq!(b.root, Some(r0), "干净档的 root 必须原样保留");
}
