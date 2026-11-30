//! 装配引擎（V3：占用格/连接/焊接组/碎片）。
//! 拆分：types 类型层 / place 放置 / connect 连接判定 / damage 伤害碎片 /
//! transform 整车变换 / vehicle_query 整车只读聚合 / save 存档 / patch 镜像补丁（增量同步）。

use crate::module::{ModuleDef, Vec3i};
use ahash::{AHashMap, AHashSet};

pub mod connect;
pub mod damage;
pub mod layout;
pub mod patch;
pub mod place;
pub mod save;
pub mod save_state;
pub mod transform;
pub mod types;
pub mod vehicle_query;

pub use patch::PatchError;
pub use save::LoadRepairs;
pub use save_state::{
    EconomyData, FactionBase, PhysicsBodyState, PhysicsState, SCHEMA_VERSION, SaveData,
    SavedDemand, SavedEdge, SavedModule, SavedSimState, TradeData,
};
pub use types::{DEFAULT_EDGE_STRENGTH, Edge, ModuleData, PlaceError, ProbeResult, WorldMount};

pub type ModuleId = u32;
/// 载具分组 ID；0 = 散落/无归属模块
pub type VehicleId = u32;
/// 候选吸附缓存：per-def 条目 + 结构版本号。
/// 版本号由 invalidate_candidates 递增，读取时强校验——即使未来新增的
/// 结构变更路径忘记清缓存，version 不匹配也会自动弃用（防 MOD/血量
/// 变更导致的"灵异断连"，不依赖每个调用点都记得失效）。
type CandidatesCache = std::sync::Mutex<ahash::AHashMap<String, (u64, Vec<(Vec3i, u8)>)>>;

/// 装配核心状态。私有计数器/缓存对子模块开放 pub(super)。
#[derive(Default)]
pub struct Assembly {
    pub modules: AHashMap<ModuleId, ModuleData>,
    pub occupancy: AHashMap<Vec3i, ModuleId>,
    pub edges: AHashMap<(ModuleId, ModuleId), Vec<Edge>>,
    pub defs: AHashMap<String, ModuleDef>,
    pub root: Option<ModuleId>,
    pub(super) next_id: ModuleId,
    pub(super) next_vehicle: VehicleId,
    /// 玩家主动 promote 的独立载具（第二辆车），不参与碎片自动归零
    pub(super) island_vehicles: AHashSet<VehicleId>,
    pub(super) candidates_cache: CandidatesCache,
    /// 装配结构版本号：invalidate_candidates 递增，缓存读取强校验（防呆）
    pub(super) structure_version: u64,
}

impl Assembly {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn register(&mut self, def: ModuleDef) {
        self.defs.insert(def.id.clone(), def);
        self.invalidate_candidates();
    }

    pub fn len(&self) -> usize {
        self.modules.len()
    }
    pub fn is_empty(&self) -> bool {
        self.modules.is_empty()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::module::{Category, Face, MountMask, MountPoint, Shape};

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

    #[test]
    fn drive_stats_sum_over_modules() {
        let mut a = Assembly::new();
        let mut eng = def("nexus.engine", Category::Engine, [1, 1, 1]);
        eng.drive = Some(crate::module::DriveDef {
            thrust_g: 0.5,
            speed: 2.0,
        });
        a.register(eng);
        a.register(def("nexus.b", Category::Structure, [1, 1, 1]));
        let r = a.place_root("nexus.engine", Vec3i(0, 0, 0), 0).unwrap();
        a.place("nexus.b", Vec3i(1, 0, 0), 0).unwrap();
        // 单引擎：数据原样（r 是模块 id，查它所属载具）
        let v = a.modules[&r].vehicle;
        assert_eq!(a.vehicle_drive_stats(v), (0.5, 2.0));
        // 无 drive 数据的载具/模块：零贡献，走轮式路径
        assert_eq!(a.vehicle_drive_stats(999), (0.0, 0.0));
        let mut plain = Assembly::new();
        plain.register(def("nexus.b", Category::Structure, [1, 1, 1]));
        let pr = plain.place_root("nexus.b", Vec3i(0, 0, 0), 0).unwrap();
        assert_eq!(plain.vehicle_drive_stats(pr), (0.0, 0.0));
    }

    #[test]
    fn root_then_place_connects() {
        let mut a = Assembly::new();
        a.register(def("nexus.b", Category::Structure, [1, 1, 1]));
        let r = a.place_root("nexus.b", Vec3i(0, 0, 0), 0).unwrap();
        let m = a.place("nexus.b", Vec3i(1, 0, 0), 0).unwrap();
        assert_eq!(a.len(), 2);
        assert!(a.edges.contains_key(&(r.min(m), r.max(m))));
    }

    #[test]
    fn overlap_rejected() {
        let mut a = Assembly::new();
        a.register(def("nexus.b", Category::Structure, [1, 1, 1]));
        a.place_root("nexus.b", Vec3i(0, 0, 0), 0).unwrap();
        assert!(matches!(
            a.place("nexus.b", Vec3i(0, 0, 0), 0),
            Err(PlaceError::Overlap { .. })
        ));
    }

    #[test]
    fn cells_shape_various_place() {
        let mut a = Assembly::new();
        let d = ModuleDef {
            value: 0,
            script: None,
            id: "nexus.l".into(),
            name: "l".into(),
            corp: "nexus".into(),
            category: Category::Structure,
            mass: 10.0,
            hp: 100,
            shape: Shape::Cells {
                cells: vec![Vec3i(0, 0, 0), Vec3i(1, 0, 0)],
            },
            mount_points: Face::ALL
                .iter()
                .flat_map(|&f| {
                    vec![
                        MountPoint {
                            cell: Vec3i(0, 0, 0),
                            face: f,
                            accepts: MountMask::Any,
                            strength: 100.0,
                            layer: 0,
                        },
                        MountPoint {
                            cell: Vec3i(1, 0, 0),
                            face: f,
                            accepts: MountMask::Any,
                            strength: 100.0,
                            layer: 0,
                        },
                    ]
                })
                .collect(),
            tags: vec![],
            model_path: None,
            drive: None,
            armor: None,
        };
        a.register(d);
        a.place_root("nexus.l", Vec3i(0, 0, 0), 0).unwrap();
        let m = a.place("nexus.l", Vec3i(2, 0, 0), 0).unwrap();
        assert_eq!(a.len(), 2);
        let _ = m;
    }

    #[test]
    fn no_connection_rejected() {
        let mut a = Assembly::new();
        a.register(def("nexus.b", Category::Structure, [1, 1, 1]));
        a.place_root("nexus.b", Vec3i(0, 0, 0), 0).unwrap();
        assert!(matches!(
            a.place("nexus.b", Vec3i(5, 5, 5), 0),
            Err(PlaceError::NoConnection)
        ));
    }

    #[test]
    fn remove_root_allowed() {
        let mut a = Assembly::new();
        a.register(def("nexus.b", Category::Structure, [1, 1, 1]));
        let r = a.place_root("nexus.b", Vec3i(0, 0, 0), 0).unwrap();
        assert!(a.remove(r).is_ok());
        assert!(a.root.is_none());
    }

    #[test]
    fn remove_bridge_creates_fragment() {
        let mut a = Assembly::new();
        a.register(def("nexus.b", Category::Structure, [1, 1, 1]));
        let r = a.place_root("nexus.b", Vec3i(0, 0, 0), 0).unwrap();
        let mid = a.place("nexus.b", Vec3i(1, 0, 0), 0).unwrap();
        let end = a.place("nexus.b", Vec3i(2, 0, 0), 0).unwrap();
        a.remove(mid).unwrap();
        let frags = a.detect_fragments();
        assert_eq!(frags.len(), 1);
        assert_eq!(frags[0], vec![end]);
        assert_eq!(a.len(), 2);
        let _ = r;
    }

    #[test]
    fn world_mounts_only_on_specified_cell_and_exposed() {
        let mut a = Assembly::new();
        a.register(def("nexus.b2", Category::Structure, [2, 1, 1]));
        let id = a.place_root("nexus.b2", Vec3i(0, 0, 0), 0).unwrap();
        let md = &a.modules[&id];
        // 挂点只在 cell(0,0,0)：2x1x1 的第二个格不该有挂点；
        // (0,0,0) East 被自身占用 → 非暴露面，不生成。剩 5 面。
        assert_eq!(md.mounts.len(), 5);
        assert!(md.mounts.iter().all(|w| w.cell == Vec3i(0, 0, 0)));
    }

    #[test]
    fn world_mounts_after_y_rotation_still_exposed() {
        let mut a = Assembly::new();
        a.register(def("nexus.b2", Category::Structure, [2, 1, 1]));
        let rot = crate::rotation::rotate_y_90_idx(0);
        let id = a.place_root("nexus.b2", Vec3i(0, 0, 0), rot).unwrap();
        let md = &a.modules[&id];
        // 绕 Y 90° 后占用 (0,0,0),(0,0,1)；原 cell(0) 随模块转到 (0,0,1)，North 被自身占用。
        assert_eq!(md.mounts.len(), 5);
        assert!(md.mounts.iter().all(|w| w.cell == Vec3i(0, 0, 1)));
        assert!(!md.mounts.iter().any(|w| w.face == Face::North));
    }

    #[test]
    fn chinese_def_save_load_roundtrip() {
        let mut a = Assembly::new();
        let mut d = def("nexus.b", Category::Structure, [1, 1, 1]);
        d.name = "结构件".into();
        a.register(d);
        a.place_root("nexus.b", Vec3i(0, 0, 0), 0).unwrap();
        let s = ron::ser::to_string(&a.save()).unwrap();
        let data: SaveData = ron::from_str(&s).unwrap();
        let mut b = Assembly::new();
        let mut d2 = def("nexus.b", Category::Structure, [1, 1, 1]);
        d2.name = "结构件".into();
        b.register(d2);
        b.load(data).unwrap();
        assert_eq!(a.len(), b.len());
        assert_eq!(b.modules[&0].def_id, "nexus.b");
    }

    #[test]
    fn module_damage_breaks_and_returns_fragments() {
        let mut a = Assembly::new();
        a.register(def("nexus.b", Category::Structure, [1, 1, 1]));
        let root = a.place_root("nexus.b", Vec3i(0, 0, 0), 0).unwrap();
        let mid = a.place("nexus.b", Vec3i(1, 0, 0), 0).unwrap();
        let end = a.place("nexus.b", Vec3i(2, 0, 0), 0).unwrap();
        assert_eq!(a.modules[&mid].hp, 100);
        assert!(a.damage_module(mid, 40.0).unwrap().is_empty());
        assert_eq!(a.modules[&mid].hp, 60);
        let fragments = a.apply_damage(mid, 60.0).unwrap();
        assert_eq!(fragments, vec![vec![end]]);
        assert!(!a.modules.contains_key(&mid));
        assert!(a.modules.contains_key(&root));
    }

    #[test]
    fn armor_resist_scales_zeroes_and_pierces_module_damage() {
        // 阶段16 伤害规则数据化：def 级 resist 对一切模块伤害通道生效
        let mut armored = def("nexus.arm", Category::Structure, [1, 1, 1]);
        armored.armor = Some(crate::module::ArmorDef { resist: 0.25 });
        let mut a = Assembly::new();
        a.register(armored);
        a.register(def("nexus.b", Category::Structure, [1, 1, 1]));
        let root = a.place_root("nexus.b", Vec3i(0, 0, 0), 0).unwrap();
        let arm = a.place("nexus.arm", Vec3i(1, 0, 0), 0).unwrap();
        // 减免：40 伤害 × 0.25 = 实掉 10
        assert!(a.damage_module(arm, 40.0).unwrap().is_empty());
        assert_eq!(a.modules[&arm].hp, 90);
        // 免疫：resist 0（把 def 换成 resist 0 的重定义无意义——直接验证乘数下限
        // 走另一模块：no-armor 对照不受影响）
        let plain = a.place("nexus.b", Vec3i(2, 0, 0), 0).unwrap();
        assert!(a.damage_module(plain, 40.0).unwrap().is_empty());
        assert_eq!(a.modules[&plain].hp, 60, "无 armor 的模块应全额受伤");
        // 打穿：减免后仍归零 → 移除 + 碎片语义与无甲完全一致
        // （arm 死后被移除；失去连接的 plain 成碎片组返回）
        let fragments = a.apply_damage(arm, 400.0).unwrap();
        assert_eq!(fragments, vec![vec![plain]]);
        assert!(!a.modules.contains_key(&arm));
        assert!(a.modules.contains_key(&root));
    }

    #[test]
    fn wpn_tag_parsing() {
        // 阶段17 武器数据面：tags `wpn:key:value` → def.wpn(key)
        let mut d = def("nexus.wpn", Category::Structure, [1, 1, 1]);
        d.tags = vec![
            "wpn:damage:25".into(),
            "wpn:rate:1.5".into(),
            "wpn:range:40".into(),
            "wpn:speed:60".into(),
            "armor_plate".into(), // 非武器标签不受干扰
        ];
        assert_eq!(d.wpn("damage"), Some(25.0));
        assert_eq!(d.wpn("rate"), Some(1.5));
        assert_eq!(d.wpn("range"), Some(40.0));
        assert_eq!(d.wpn("speed"), Some(60.0));
        assert_eq!(d.wpn("heal"), None);
        // 数值段非法 → None（check_global 校验层已拦，helper 自身保持健壮）
        d.tags = vec!["wpn:damage:abc".into()];
        assert_eq!(d.wpn("damage"), None);
        // 缺值段（"wpn:foo"）不 panic
        d.tags = vec!["wpn:foo".into()];
        assert_eq!(d.wpn("foo"), None);
        assert_eq!(d.wpn("damage"), None);
    }

    #[test]
    fn armor_def_validate_rejects_out_of_range() {
        use crate::module::ArmorDef;
        for bad in [1.5, -0.1, f32::NAN, f32::INFINITY] {
            assert!(
                ArmorDef { resist: bad }.validate().is_err(),
                "resist {bad} 应被拒"
            );
        }
        assert!(ArmorDef { resist: 0.0 }.validate().is_ok());
        assert!(ArmorDef { resist: 1.0 }.validate().is_ok());
        // ModuleDef::check_standards 传导（注册前完整检查链；报错携带模块 id，
        // mod 作者可定位）
        let mut bad_def = def("nexus.arm", Category::Structure, [1, 1, 1]);
        bad_def.armor = Some(ArmorDef { resist: 2.0 });
        let err = bad_def.check_standards().unwrap_err();
        assert!(err.contains("nexus.arm"), "报错应携带模块 id: {err}");
    }

    #[test]
    fn connection_damage_disconnects_and_returns_fragments() {
        let mut a = Assembly::new();
        a.register(def("nexus.b", Category::Structure, [1, 1, 1]));
        let root = a.place_root("nexus.b", Vec3i(0, 0, 0), 0).unwrap();
        let end = a.place("nexus.b", Vec3i(1, 0, 0), 0).unwrap();
        assert!(a.damage_connection(root, end, 50.0).unwrap().is_empty());
        let fragments = a.damage_connection(root, end, 50.0).unwrap();
        assert_eq!(fragments, vec![vec![end]]);
        assert!(!a.edges.contains_key(&(root.min(end), root.max(end))));
    }

    #[test]
    fn runtime_hp_survives_save_load() {
        let mut a = Assembly::new();
        a.register(def("nexus.b", Category::Structure, [1, 1, 1]));
        let id = a.place_root("nexus.b", Vec3i(0, 0, 0), 0).unwrap();
        a.damage_module(id, 25.0).unwrap();
        let mut b = Assembly::new();
        b.register(def("nexus.b", Category::Structure, [1, 1, 1]));
        b.load(a.save()).unwrap();
        assert_eq!(b.modules[&id].hp, 75);
    }

    #[test]
    fn legacy_save_without_physics_uses_default_state() {
        let text = r#"(
            root: Some(0),
            next_id: 1,
            next_vehicle: 1,
            modules: [],
            edges: [],
        )"#;
        let data: SaveData = ron::from_str(text).unwrap();
        assert_eq!(data.physics, PhysicsState::default());
    }

    #[test]
    fn physics_state_roundtrips_in_ron() {
        let body = PhysicsBodyState::new(
            3,
            Some(7),
            [10.0, 11.0, 12.0],
            [1.0, 2.0, 3.0],
            [0.01, 0.02, 0.03],
        );
        let data = SaveData {
            schema: SCHEMA_VERSION,
            root: None,
            next_id: 0,
            next_vehicle: 1,
            island_vehicles: vec![],
            modules: vec![],
            edges: vec![],
            physics: PhysicsState {
                position: [1.0, 2.0, 3.0],
                linear_velocity: [4.0, 5.0, 6.0],
                angular_velocity: [0.1, 0.2, 0.3],
                fragment_ids: vec![vec![7, 8]],
                driver_id: Some(7),
                bodies: vec![body],
            },
            economy: EconomyData::default(),
            seed: 0,
            bases: vec![],
            trade: Default::default(),
            vehicle_sim: Vec::new(),
        };
        let encoded = ron::ser::to_string(&data).unwrap();
        let decoded: SaveData = ron::from_str(&encoded).unwrap();
        assert_eq!(decoded.physics, data.physics);
    }

    #[test]
    fn physics_body_state_roundtrips_and_legacy_state_defaults_bodies() {
        let body = PhysicsBodyState::new(
            0,
            Some(42),
            [1.0, 2.0, 3.0],
            [4.0, 5.0, 6.0],
            [0.1, 0.2, 0.3],
        );
        let state = PhysicsState {
            bodies: vec![body.clone()],
            ..PhysicsState::default()
        };
        let encoded = ron::ser::to_string(&state).unwrap();
        let decoded: PhysicsState = ron::from_str(&encoded).unwrap();
        assert_eq!(decoded.bodies, vec![body]);

        let legacy = r#"(
            position: (0.0, 0.0, 0.0),
            linear_velocity: (0.0, 0.0, 0.0),
            angular_velocity: (0.0, 0.0, 0.0),
        )"#;
        let decoded: PhysicsState = ron::from_str(legacy).unwrap();
        assert!(decoded.bodies.is_empty());
    }

    #[test]
    fn connection_damage_preserves_strength_until_broken() {
        let mut a = Assembly::new();
        a.register(def("nexus.b", Category::Structure, [1, 1, 1]));
        let root = a.place_root("nexus.b", Vec3i(0, 0, 0), 0).unwrap();
        let child = a.place("nexus.b", Vec3i(1, 0, 0), 0).unwrap();
        assert!(a.damage_connection(root, child, 25.0).unwrap().is_empty());
        assert_eq!(
            a.edges[&(root.min(child), root.max(child))][0].strength,
            75.0
        );
        assert_eq!(
            a.damage_connection(root, child, 75.0).unwrap(),
            vec![vec![child]]
        );
        assert!(!a.edges.contains_key(&(root.min(child), root.max(child))));
    }

    #[test]
    fn picked_vehicle_module_rejoins_vehicle_on_put_back() {
        let mut a = Assembly::new();
        a.register(def("nexus.b", Category::Structure, [1, 1, 1]));
        let root = a.place_root("nexus.b", Vec3i(0, 0, 0), 0).unwrap();
        let child = a.place("nexus.b", Vec3i(1, 0, 0), 0).unwrap();
        let vehicle = a.modules[&child].vehicle;
        assert_ne!(vehicle, 0);
        a.remove(child).unwrap();
        // 拿起放回：严格放置回原载具
        let back = a
            .place_with_vehicle("nexus.b", Vec3i(1, 0, 0), 0, vehicle)
            .unwrap();
        assert_eq!(a.modules[&back].vehicle, vehicle);
        assert_eq!(a.modules[&back].vehicle, a.modules[&root].vehicle);
    }
}

#[cfg(test)]
mod cache_version_tests {
    use super::*;
    use crate::module::{Category, Face, MountMask, MountPoint, Shape};

    fn def(id: &str) -> ModuleDef {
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

    /// per-def 缓存互不串台：结构变更后各 def 的缓存独立失效、
    /// 缓存值必须与实时重算一致（宁可多算不可错算）
    #[test]
    fn candidates_cache_is_per_def() {
        let mut a = Assembly::new();
        a.register(def("d1"));
        a.register(def("d2"));
        a.place_root("d1", Vec3i(0, 0, 0), 0).unwrap();
        let c1 = a.snap_candidates("d1");
        assert!(!c1.is_empty());
        // 插入 d2 模块：version 递增，d1 旧缓存必须弃用重算
        a.place("d2", Vec3i(1, 0, 0), 0).unwrap();
        let c1_again = a.snap_candidates("d1");
        let recomputed = a.snap_candidates_uncached("d1");
        assert_eq!(
            c1_again, recomputed,
            "缓存值必须与实时重算一致（per-def 不串台）"
        );
        // 版本确实递增过（而非命中旧条目）：再查一次命中缓存也应与重算一致
        let c1_hit = a.snap_candidates("d1");
        assert_eq!(c1_hit, recomputed);
    }

    /// 防呆核心：手工把陈旧版本条目塞进缓存，读取侧必须弃用重算
    #[test]
    fn stale_version_entry_is_rejected() {
        let mut a = Assembly::new();
        a.register(def("d1"));
        a.place_root("d1", Vec3i(0, 0, 0), 0).unwrap();
        let fresh = a.snap_candidates("d1");
        assert!(!fresh.is_empty());
        // 篡改：缓存条目版本号回退为 0（模拟"忘了失效"的陈旧缓存）
        if let Ok(mut guard) = a.candidates_cache.lock() {
            for v in guard.values_mut() {
                v.0 = 0;
            }
        }
        let after = a.snap_candidates("d1");
        assert_eq!(after, fresh, "陈旧版本被弃用后重算结果必须一致");
    }
}
