//! `module` 域测试：驱动数据边界、挂点/形状/类别的注册标准拒收面。

use super::*;
fn block(dims: [u32; 3]) -> ModuleDef {
    ModuleDef {
        value: 0,
        script: None,
        id: "nexus.b".into(),
        name: "b".into(),
        corp: "nexus".into(),
        category: Category::Structure,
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
#[test]
fn drive_validate_bounds() {
    let ok = DriveDef {
        thrust_g: 0.9,
        speed: 2.0,
    };
    assert!(ok.validate().is_ok());
    assert!(
        DriveDef {
            thrust_g: -0.1,
            speed: 0.0
        }
        .validate()
        .is_err(),
        "负推力拒"
    );
    assert!(
        DriveDef {
            thrust_g: 10.1,
            speed: 0.0
        }
        .validate()
        .is_err(),
        "超上限拒"
    );
    assert!(
        DriveDef {
            thrust_g: f32::NAN,
            speed: 0.0
        }
        .validate()
        .is_err(),
        "NaN 拒"
    );
    assert!(
        DriveDef {
            thrust_g: 0.0,
            speed: 100.1
        }
        .validate()
        .is_err(),
        "速度超限拒"
    );
}

#[test]
fn drive_serde_default_none() {
    // 旧数据（无 drive 字段）必须反序列化为 None——向后兼容锚点
    let ron = "(id:\"t.e\",name:\"e\",corp:\"t\",category:Engine,mass:1.0,hp:10,shape:Block(dims:(1,1,1)),mount_points:[],tags:[])";
    let d: ModuleDef = ron::from_str(ron).unwrap();
    assert!(d.drive.is_none());
    assert!(d.validate().is_ok());
}

#[test]
fn wpn_tags_parse_and_validate() {
    // `wpn:key:value` 命名空间标签：解析 / 缺省 / 三类非法拒。
    // （`dig:`/`chop:` 两支随裁决 92 地形退役删除；这条锁保住的是共用体
    // `tag_num` 与武器属性校验——它们仍然承重。）
    let mut d = block([1, 1, 1]);
    d.tags = vec!["wpn:damage:8".into(), "wpn:rate:2".into()];
    assert_eq!(d.wpn("damage"), Some(8.0));
    assert_eq!(d.wpn("rate"), Some(2.0));
    assert_eq!(d.wpn("nope"), None, "无该键 → None（调用方定缺省语义）");
    assert!(d.check_standards().is_ok());
    d.tags = vec!["wpn:depth:1.0".into()];
    assert!(d.check_standards().is_err(), "未知武器属性拒");
    d.tags = vec!["wpn:damage:-1".into()];
    assert!(d.check_standards().is_err(), "负数值拒");
    d.tags = vec!["wpn:damage".into()];
    assert!(d.check_standards().is_err(), "缺数值段拒");
}

#[test]
fn category_serde_default_structure() {
    // 阶段24 类别开放：category 字段可省略（mod 最低门槛）——默认结构
    let ron = "(id:\"t.b\",name:\"b\",corp:\"t\",mass:1.0,hp:10,shape:Block(dims:(1,1,1)),mount_points:[],tags:[])";
    let d: ModuleDef = ron::from_str(ron).unwrap();
    assert_eq!(d.category, Category::Structure);
    assert!(d.validate().is_ok());
}

#[test]
fn mount_mask_tags_arms() {
    // 阶段24 类别开放：挂点互认可按 mod 自由命名的 tags 判定
    let heavy = vec!["hover".to_string(), "heavy".to_string()];
    assert!(MountMask::OnlyTags(vec!["hover".into()]).accepts(Category::Structure, &heavy));
    assert!(!MountMask::OnlyTags(vec!["light".into()]).accepts(Category::Wheel, &heavy));
    assert!(!MountMask::NotTags(vec!["heavy".into()]).accepts(Category::Structure, &heavy));
    assert!(MountMask::NotTags(vec!["light".into()]).accepts(Category::Structure, &heavy));
    // 类别臂照旧；空 tags 下 tags 臂的接受/拒绝语义
    assert!(MountMask::Only(vec![Category::Wheel]).accepts(Category::Wheel, &heavy));
    assert!(!MountMask::Only(vec![Category::Wheel]).accepts(Category::Structure, &heavy));
    assert!(!MountMask::OnlyTags(vec!["hover".into()]).accepts(Category::Structure, &[]));
    assert!(MountMask::NotTags(vec!["x".into()]).accepts(Category::Structure, &[]));
}

/// 挂点规则可省略：RON 缺 accepts 字段解析为 Any（默认全放行），
/// 写了自定义规则则原样生效
#[test]
fn mount_accepts_field_defaults_to_any() {
    let mp: MountPoint = ron::from_str("MountPoint(cell: (0, 0, 0), face: Top)").unwrap();
    assert_eq!(mp.accepts, MountMask::Any);
    let mp2: MountPoint =
        ron::from_str("MountPoint(cell: (0, 0, 0), face: Top, accepts: OnlyTags([\"hover\"]))")
            .unwrap();
    assert_eq!(mp2.accepts, MountMask::OnlyTags(vec!["hover".into()]));
}

#[test]
fn block_local_cells() {
    assert_eq!(block([2, 1, 2]).shape.local_cells().len(), 4);
}
#[test]
fn cells_shape_various() {
    let s = Shape::Cells {
        cells: vec![Vec3i(0, 0, 0), Vec3i(1, 0, 0), Vec3i(0, 0, 1)],
    };
    assert_eq!(s.local_cells().len(), 3);
    assert!(s.contains_local(Vec3i(1, 0, 0)));
    assert!(!s.contains_local(Vec3i(1, 1, 0)));
}
#[test]
fn validate_rejects_bad() {
    let mut d = block([1, 1, 1]);
    d.mount_points[0].cell = Vec3i(5, 5, 5);
    assert!(d.validate().is_err());
}
#[test]
fn validate_rejects_internal_mount() {
    let mut d = block([2, 1, 1]);
    d.mount_points = vec![MountPoint {
        cell: Vec3i(0, 0, 0),
        face: Face::East,
        accepts: MountMask::Any,
        strength: 100.0,
        layer: 0,
    }];
    assert!(d.validate().unwrap_err().contains("模块内部"));
}
#[test]
fn face_neighbor_opposite() {
    assert_eq!(Face::Top.opposite(), Face::Bottom);
    assert_eq!(Face::East.neighbor(Vec3i(1, 2, 3)), Vec3i(2, 2, 3));
}

#[test]
fn chinese_names_ron_roundtrip() {
    let mut d = block([1, 1, 1]);
    d.name = "结构件 1x1".into();
    d.corp = "轩辕重工".into();
    d.tags = vec!["中文标签".into()];
    let s = ron::ser::to_string(&d).unwrap();
    let back: ModuleDef = ron::from_str(&s).unwrap();
    assert_eq!(d, back);
}
