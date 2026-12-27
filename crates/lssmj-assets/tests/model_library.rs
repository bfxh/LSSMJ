//! 模型库、AssetLibrary 绑定/校验、load_glb_under 路径与大小约束。

mod support;

use std::collections::HashSet;
use std::path::Path;

use lssmj_assets::{
    AssetError, AssetLibrary, ImageAsset, MaterialSpec, ModelAsset, ModelId, ModelLibrary,
    ModelLibraryLimits, ModelLimits, TextureId,
};
use serde_json::json;
use support::glb::GltfBuilder;

/// 3 顶点单三角静态 GLB，整体沿 X 平移 `offset_x`。
fn triangle_glb(offset_x: f32) -> Vec<u8> {
    let mut b = GltfBuilder::new();
    let pos = b.add_positions(&[
        [offset_x, 0.0, 0.0],
        [offset_x + 1.0, 0.0, 0.0],
        [offset_x, 1.0, 0.0],
    ]);
    b.push(
        "meshes",
        json!({ "primitives": [{ "attributes": { "POSITION": pos } }] }),
    );
    b.json["nodes"] = json!([{ "mesh": 0 }]);
    b.json["scenes"] = json!([{ "nodes": [0] }]);
    b.json["scene"] = json!(0);
    b.finish()
}

fn triangle_model(offset_x: f32) -> ModelAsset {
    ModelAsset::from_glb(&triangle_glb(offset_x)).expect("triangle glb")
}

#[test]
fn model_id_is_copy_eq_hash_and_display() {
    let id = ModelId(7);
    let copied = id;
    assert_eq!(id, copied);
    assert_eq!(id.to_string(), "model#7");
    let mut set = HashSet::new();
    assert!(set.insert(id));
    assert!(!set.insert(copied));
    assert!(set.insert(ModelId(8)));
    assert_eq!(set.len(), 2);
}

#[test]
fn model_library_insert_get_remove_and_no_overwrite() {
    let mut library = ModelLibrary::new();
    assert!(library.is_empty());
    assert_eq!(library.len(), 0);
    assert_eq!(library.total_vertices(), 0);
    assert!(library.get(ModelId(1)).is_none());

    library
        .insert(ModelId(1), triangle_model(0.0))
        .expect("insert 1");
    library
        .insert(ModelId(2), triangle_model(10.0))
        .expect("insert 2");
    assert_eq!(library.len(), 2);
    assert!(!library.is_empty());
    assert_eq!(library.total_vertices(), 6);
    assert_eq!(
        library.get(ModelId(1)).expect("model 1").bounds.max,
        [1.0, 1.0, 0.0]
    );
    assert_eq!(
        library.get(ModelId(2)).expect("model 2").bounds.min,
        [10.0, 0.0, 0.0]
    );

    // 重复 ID 不覆盖。
    match library.insert(ModelId(1), triangle_model(99.0)) {
        Err(AssetError::ModelExists(id)) => assert_eq!(id, ModelId(1)),
        other => panic!("expected ModelExists, got {other:?}"),
    }
    assert_eq!(library.len(), 2);
    assert_eq!(library.total_vertices(), 6);
    assert_eq!(
        library.get(ModelId(1)).expect("model 1").bounds.max,
        [1.0, 1.0, 0.0],
        "original model untouched"
    );

    // 移除并更新总顶点数；之后可重新插入。
    let removed = library.remove(ModelId(2)).expect("removed");
    assert_eq!(removed.bounds.min, [10.0, 0.0, 0.0]);
    assert_eq!(library.len(), 1);
    assert_eq!(library.total_vertices(), 3);
    assert!(library.remove(ModelId(2)).is_none());
    assert!(library.get(ModelId(2)).is_none());
    library
        .insert(ModelId(2), triangle_model(20.0))
        .expect("reinsert");
    assert_eq!(library.total_vertices(), 6);
}

#[test]
fn model_library_count_and_total_vertex_limits() {
    let defaults = ModelLibraryLimits::default();
    assert_eq!(defaults.max_models, 32);
    assert_eq!(defaults.max_total_vertices, 1_000_000);
    assert_eq!(ModelLibraryLimits::DEFAULT_MAX_MODELS, 32);
    assert_eq!(ModelLibraryLimits::DEFAULT_MAX_TOTAL_VERTICES, 1_000_000);
    assert_eq!(defaults.model_limits, ModelLimits::default());

    // 模型数量上限。
    let mut library = ModelLibrary::with_limits(ModelLibraryLimits {
        max_models: 1,
        ..ModelLibraryLimits::default()
    });
    assert_eq!(library.limits().max_models, 1);
    library
        .insert(ModelId(1), triangle_model(0.0))
        .expect("first");
    match library.insert(ModelId(2), triangle_model(1.0)) {
        Err(AssetError::ModelCountLimit { max }) => assert_eq!(max, 1),
        other => panic!("expected ModelCountLimit, got {other:?}"),
    }
    // 满库时重复 ID 优先报“已存在”。
    match library.insert(ModelId(1), triangle_model(1.0)) {
        Err(AssetError::ModelExists(id)) => assert_eq!(id, ModelId(1)),
        other => panic!("expected ModelExists at capacity, got {other:?}"),
    }
    assert_eq!(library.len(), 1);

    // 总顶点上限。
    let mut library = ModelLibrary::with_limits(ModelLibraryLimits {
        max_total_vertices: 5,
        ..ModelLibraryLimits::default()
    });
    library
        .insert(ModelId(1), triangle_model(0.0))
        .expect("3 verts");
    assert_eq!(library.total_vertices(), 3);
    match library.insert(ModelId(2), triangle_model(1.0)) {
        Err(AssetError::ModelLibraryVertexLimit { vertices, max }) => {
            assert_eq!(vertices, 6);
            assert_eq!(max, 5);
        }
        other => panic!("expected ModelLibraryVertexLimit, got {other:?}"),
    }
    assert_eq!(library.len(), 1);
    assert_eq!(library.total_vertices(), 3);

    // 移除后腾出配额。
    library.remove(ModelId(1)).expect("remove");
    assert_eq!(library.total_vertices(), 0);
    library
        .insert(ModelId(2), triangle_model(1.0))
        .expect("fits again");
    assert_eq!(library.total_vertices(), 3);
}

#[test]
fn model_library_load_glb_under_enforces_root_and_size() {
    let temp = support::TempDir::new("model-under");
    let root = temp.ensure_root();
    temp.write("root/model.glb", &triangle_glb(0.0));
    temp.write("root/ok2.glb", &triangle_glb(2.0));
    temp.write("outside.glb", &triangle_glb(5.0));
    temp.write("root/bad.glb", b"not a glb at all");
    std::fs::create_dir_all(root.join("sub")).expect("create sub dir");

    let mut library = ModelLibrary::new();
    library
        .load_glb_under(&root, ModelId(1), "model.glb")
        .expect("load under root");
    assert_eq!(library.len(), 1);
    assert_eq!(
        library.get(ModelId(1)).expect("model").bounds.max,
        [1.0, 1.0, 0.0]
    );

    // 各种路径违规均拒绝且不入册。
    for (path, expected) in [
        ("../outside.glb", "escape"),
        ("sub/../model.glb", "lexical dotdot"),
        ("", "empty"),
        ("missing.glb", "missing"),
    ] {
        let error = library
            .load_glb_under(&root, ModelId(9), path)
            .expect_err(path);
        match expected {
            "escape" | "lexical dotdot" => assert_eq!(error, AssetError::PathEscape, "{path}"),
            "empty" => assert_eq!(error, AssetError::EmptyPath, "{path}"),
            _ => assert_eq!(error, AssetError::FileNotFound, "{path}"),
        }
    }
    let absolute = root.join("model.glb");
    assert_eq!(
        library
            .load_glb_under(&root, ModelId(9), &absolute)
            .expect_err("absolute"),
        AssetError::AbsolutePath
    );
    let missing_root = temp.base().join("no-such-root");
    assert_eq!(
        library
            .load_glb_under(&missing_root, ModelId(9), "model.glb")
            .expect_err("root"),
        AssetError::RootUnavailable
    );
    assert_eq!(
        library
            .load_glb_under(&root, ModelId(9), "sub")
            .expect_err("directory"),
        AssetError::NotRegularFile
    );
    assert!(matches!(
        library
            .load_glb_under(&root, ModelId(9), "bad.glb")
            .expect_err("bad glb"),
        AssetError::GlbFormat(_)
    ));
    // 重复 ID 不覆盖。
    assert_eq!(
        library
            .load_glb_under(&root, ModelId(1), "ok2.glb")
            .expect_err("duplicate"),
        AssetError::ModelExists(ModelId(1))
    );
    assert_eq!(library.len(), 1);

    // 文件大小上限（默认 64 MiB；用更小上限验证）。
    let mut tiny = ModelLibrary::with_limits(ModelLibraryLimits {
        model_limits: ModelLimits {
            max_file_bytes: 32,
            ..ModelLimits::default()
        },
        ..ModelLibraryLimits::default()
    });
    let glb = triangle_glb(0.0);
    match tiny.load_glb_under(&root, ModelId(1), "model.glb") {
        Err(AssetError::FileTooLarge { bytes, max }) => {
            assert_eq!(bytes, glb.len() as u64);
            assert_eq!(max, 32);
        }
        other => panic!("expected FileTooLarge, got {other:?}"),
    }
    assert!(tiny.is_empty(), "failed load must not occupy the library");

    // 无法路径约束的 load_glb（任意路径）也可用。
    let mut direct = ModelLibrary::new();
    direct
        .load_glb(ModelId(3), root.join("ok2.glb"))
        .expect("load_glb direct");
    assert_eq!(
        direct.get(ModelId(3)).expect("model").bounds.min,
        [2.0, 0.0, 0.0]
    );
    assert_eq!(
        direct
            .load_glb(ModelId(4), root.join("bad.glb"))
            .expect_err("bad"),
        AssetError::GlbFormat(lssmj_assets::Detail::new("bad magic"))
    );
}

#[test]
fn asset_library_bind_model_and_validate() {
    let mut assets = AssetLibrary::new();
    assert!(assets.models.is_empty());
    assert!(assets.model_bindings.is_empty());
    assets.validate().expect("empty library is valid");
    assert!(assets.model_for_asset(10).is_none());
    assert!(assets.model_id_for_asset(10).is_none());

    // 允许先绑定后加载模型，validate 报告缺失引用。
    assets.bind_model(10, ModelId(1)).expect("bind before load");
    assert_eq!(assets.model_id_for_asset(10), Some(ModelId(1)));
    assert!(assets.model_for_asset(10).is_none());
    assert_eq!(
        assets.validate().expect_err("model not loaded"),
        AssetError::MissingModel {
            asset_id: 10,
            model: ModelId(1),
        }
    );

    // 同一绑定幂等；绑定到不同模型不覆盖。
    assets
        .bind_model(10, ModelId(1))
        .expect("idempotent rebind");
    assert_eq!(
        assets.bind_model(10, ModelId(2)).expect_err("conflict"),
        AssetError::ModelBindingExists {
            asset_id: 10,
            model: ModelId(1),
        }
    );
    assert_eq!(assets.model_id_for_asset(10), Some(ModelId(1)));

    // 加载模型后闭环。
    assets
        .models
        .insert(ModelId(1), triangle_model(0.0))
        .expect("insert model");
    assets.validate().expect("binding resolved");
    let model = assets.model_for_asset(10).expect("resolved model");
    assert_eq!(model.vertices().len(), 3);
    assert_eq!(model.bounds.max, [1.0, 1.0, 0.0]);

    // 解绑。
    assert_eq!(assets.unbind_model(10), Some(ModelId(1)));
    assert!(assets.unbind_model(10).is_none());
    assert!(assets.model_id_for_asset(10).is_none());
    assert!(assets.model_for_asset(10).is_none());
    assets.validate().expect("still valid");

    // 多个缺失绑定按 asset_id 升序报告第一个。
    assets.bind_model(30, ModelId(7)).expect("bind 30");
    assets.bind_model(20, ModelId(8)).expect("bind 20");
    assets.bind_model(10, ModelId(9)).expect("bind 10");
    assert_eq!(
        assets.validate().expect_err("missing 9"),
        AssetError::MissingModel {
            asset_id: 10,
            model: ModelId(9),
        }
    );
    assets
        .models
        .insert(ModelId(9), triangle_model(1.0))
        .expect("insert 9");
    assert_eq!(
        assets.validate().expect_err("missing 8"),
        AssetError::MissingModel {
            asset_id: 20,
            model: ModelId(8),
        }
    );
    assets
        .models
        .insert(ModelId(8), triangle_model(2.0))
        .expect("insert 8");
    assert_eq!(
        assets.validate().expect_err("missing 7"),
        AssetError::MissingModel {
            asset_id: 30,
            model: ModelId(7),
        }
    );
    assets
        .models
        .insert(ModelId(7), triangle_model(3.0))
        .expect("insert 7");
    assets.validate().expect("all bindings resolved");
    assert_eq!(assets.model_bindings.len(), 3);
}

#[test]
fn asset_library_validate_reports_material_errors_before_model_errors() {
    let mut assets = AssetLibrary::new();
    assets
        .materials
        .insert(
            1,
            MaterialSpec {
                base_color_texture: Some(TextureId(5)),
                ..MaterialSpec::default()
            },
        )
        .expect("material");
    assets.bind_model(2, ModelId(3)).expect("bind");
    assert_eq!(
        assets.validate().expect_err("material first"),
        AssetError::MissingTexture {
            asset_id: 1,
            texture: TextureId(5),
        }
    );
    assets
        .textures
        .insert(
            TextureId(5),
            ImageAsset::new_rgba(1, 1, vec![1, 2, 3, 255]).expect("1x1"),
        )
        .expect("insert texture");
    assert_eq!(
        assets.validate().expect_err("then model"),
        AssetError::MissingModel {
            asset_id: 2,
            model: ModelId(3),
        }
    );
    assets
        .models
        .insert(ModelId(3), triangle_model(0.0))
        .expect("insert model");
    assets.validate().expect("all resolved");
}

#[test]
fn asset_library_load_glb_under_binds_and_evaluates_fixture() {
    let temp = support::TempDir::new("asset-glb");
    let root = temp.ensure_root();
    let crystal = support::crystal::crystal_sentinel_glb();
    temp.write("root/models/crystal.glb", &crystal);
    temp.write("outside.glb", &crystal);

    let mut assets = AssetLibrary::new();
    assets
        .load_glb_under(&root, ModelId(7), "models/crystal.glb")
        .expect("load crystal");
    assets.bind_model(100, ModelId(7)).expect("bind");
    assets
        .bind_model(101, ModelId(7))
        .expect("two assets may share a model");
    assets.validate().expect("valid");

    let model = assets.model_for_asset(100).expect("bound model");
    assert!(model.is_skinned());
    assert_eq!(model.vertices().len(), 6);
    assert_eq!(model.indices().len(), 24);
    assert!((model.animation_seconds() - 2.0).abs() < 1e-6);
    let posed = model.evaluate(0.5);
    assert!(
        (posed[0].position[0] - model.vertices()[0].position[0]).abs() > 0.05,
        "fixture animation moves top vertex"
    );
    assert_eq!(
        assets.model_id_for_asset(101),
        Some(ModelId(7)),
        "second asset shares binding"
    );

    // 路径逃逸与重复 ID。
    assert_eq!(
        assets
            .load_glb_under(&root, ModelId(8), "../outside.glb")
            .expect_err("escape"),
        AssetError::PathEscape
    );
    assert_eq!(
        assets
            .load_glb_under(&root, ModelId(7), "models/crystal.glb")
            .expect_err("duplicate"),
        AssetError::ModelExists(ModelId(7))
    );
    assert!(assets.models.get(ModelId(8)).is_none());
    assert_eq!(assets.models.len(), 1);
}

#[test]
fn debug_output_for_model_library_is_bounded() {
    let mut library = ModelLibrary::new();
    library
        .insert(
            ModelId(1),
            ModelAsset::from_glb(&support::crystal::crystal_sentinel_glb()).expect("fixture"),
        )
        .expect("insert");
    let debug = format!("{library:?}");
    assert!(debug.contains("ModelLibrary"));
    assert!(debug.contains("models: 1"));
    assert!(debug.contains("total_vertices: 6"));
    assert!(
        debug.len() < 512,
        "model library debug too long: {} bytes",
        debug.len()
    );
    assert!(
        !debug.contains("position: ["),
        "vertex data must not be dumped"
    );

    let mut assets = AssetLibrary::new();
    assets
        .models
        .insert(
            ModelId(1),
            ModelAsset::from_glb(&support::crystal::crystal_sentinel_glb()).expect("fixture"),
        )
        .expect("insert");
    assets.bind_model(5, ModelId(1)).expect("bind");
    let debug = format!("{assets:?}");
    assert!(debug.len() < 2048);
    assert!(!debug.contains("rgba8"));
    let path = Path::new("models/crystal.glb");
    assert!(path.is_relative());
}
