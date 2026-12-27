//! 内容清单：JSON 解析/默认值/严格字段/上限/重复/路径约束/闭环与原子加载。

mod support;

use std::path::PathBuf;

use lssmj_assets::{
    AssetError, AssetLibrary, AssetManifest, Detail, MaterialEntry, MaterialSpec, ModelEntry,
    ModelId, TextureEntry, TextureId,
};
use serde_json::json;

/// 需求文档中的示例清单（`model: null`）。
const EXAMPLE_JSON: &str = r#"{
  "textures": [{"id": 1, "path": "textures/floor.png"}],
  "models": [{"id": 1, "path": "models/crystal_sentinel.glb"}],
  "materials": [{
    "asset": 1,
    "base_color": [0.72, 0.86, 1.0, 1.0],
    "metallic": 0.15,
    "roughness": 0.82,
    "emissive": [0, 0, 0],
    "emissive_strength": 0.0,
    "texture": 1,
    "model": null,
    "uv_scale": 8.0
  }]
}"#;

const FLOOR_PIXELS: [u8; 4] = [255, 128, 64, 255];

fn floor_png() -> Vec<u8> {
    support::encode_rgba(1, 1, &FLOOR_PIXELS)
}

fn prepare_root(temp: &support::TempDir) -> PathBuf {
    let root = temp.ensure_root();
    temp.write("root/textures/floor.png", &floor_png());
    temp.write(
        "root/models/crystal_sentinel.glb",
        &support::crystal::crystal_sentinel_glb(),
    );
    root
}

/// 最小合法材质 JSON（`texture` / `model` 缺省为 `None`）。
fn material_json(asset: u64) -> serde_json::Value {
    json!({
        "asset": asset,
        "base_color": [1.0, 1.0, 1.0, 1.0],
        "metallic": 0.0,
        "roughness": 0.5,
        "emissive": [0.0, 0.0, 0.0],
        "emissive_strength": 0.0,
        "uv_scale": 1.0
    })
}

#[test]
fn example_manifest_parses_and_loads_closed_library() {
    let manifest = AssetManifest::from_json(EXAMPLE_JSON).expect("example manifest parses");
    assert_eq!(
        manifest.textures,
        vec![TextureEntry {
            id: 1,
            path: "textures/floor.png".to_owned(),
        }]
    );
    assert_eq!(
        manifest.models,
        vec![ModelEntry {
            id: 1,
            path: "models/crystal_sentinel.glb".to_owned(),
        }]
    );
    assert_eq!(manifest.materials.len(), 1);
    let entry = &manifest.materials[0];
    assert_eq!(entry.asset, 1);
    assert_eq!(entry.base_color, [0.72, 0.86, 1.0, 1.0]);
    assert_eq!(entry.metallic, 0.15);
    assert_eq!(entry.roughness, 0.82);
    assert_eq!(entry.emissive, [0.0, 0.0, 0.0]);
    assert_eq!(entry.emissive_strength, 0.0);
    assert_eq!(entry.texture, Some(1));
    assert_eq!(entry.model, None);
    assert_eq!(entry.uv_scale, 8.0);
    assert_eq!(entry.normal_texture, None);
    assert_eq!(entry.normal_strength, 1.0);
    assert_eq!(entry.alpha, 1.0);
    assert_eq!(entry.ibl_scale, 1.0);

    let temp = support::TempDir::new("manifest-example");
    let root = prepare_root(&temp);
    temp.write("root/manifest.json", EXAMPLE_JSON.as_bytes());

    let from_file = AssetManifest::load_under(&root, "manifest.json").expect("load_under");
    let from_struct = AssetLibrary::from_manifest(&root, &manifest).expect("from_manifest");
    for library in [&from_file, &from_struct] {
        assert_eq!(library.textures.len(), 1);
        assert_eq!(
            library.textures.get(TextureId(1)).expect("texture 1").rgba8,
            FLOOR_PIXELS
        );
        assert_eq!(library.models.len(), 1);
        assert_eq!(
            library
                .models
                .get(ModelId(1))
                .expect("model 1")
                .vertices()
                .len(),
            6
        );
        assert_eq!(library.materials.len(), 1);
        assert!(library.contains_material(1));
        assert!(!library.contains_material(2));
        assert_eq!(library.material_ids(), vec![1]);
        assert_eq!(
            library.materials.get(1),
            Some(&MaterialSpec {
                base_color: [0.72, 0.86, 1.0, 1.0],
                metallic: 0.15,
                roughness: 0.82,
                emissive: [0.0, 0.0, 0.0],
                emissive_strength: 0.0,
                base_color_texture: Some(TextureId(1)),
                uv_scale: 8.0,
                normal_texture: None,
                normal_strength: 1.0,
                alpha: 1.0,
                ibl_scale: 1.0,
            })
        );
        assert!(library.model_for_asset(1).is_none());
        library.validate().expect("closed references");
    }
}

#[test]
fn manifest_binds_models_and_lists_material_ids_sorted() {
    let temp = support::TempDir::new("manifest-bind");
    let root = prepare_root(&temp);
    let text = json!({
        "textures": [{"id": 1, "path": "textures/floor.png"}],
        "models": [{"id": 1, "path": "models/crystal_sentinel.glb"}],
        "materials": [
            {
                "asset": 5, "base_color": [1.0, 1.0, 1.0, 1.0], "metallic": 0.0,
                "roughness": 0.5, "emissive": [0.0, 0.0, 0.0], "emissive_strength": 0.0,
                "texture": null, "model": 1, "uv_scale": 1.0
            },
            {
                "asset": 2, "base_color": [1.0, 1.0, 1.0, 1.0], "metallic": 0.0,
                "roughness": 0.5, "emissive": [0.0, 0.0, 0.0], "emissive_strength": 0.0,
                "texture": 1, "model": 1, "uv_scale": 2.0
            }
        ]
    })
    .to_string();
    let manifest = AssetManifest::from_json(&text).expect("parses");
    let library = AssetLibrary::from_manifest(&root, &manifest).expect("loads");
    assert_eq!(library.material_ids(), vec![2, 5]);
    assert!(library.contains_material(2));
    assert!(library.contains_material(5));
    assert!(!library.contains_material(1));
    assert_eq!(library.model_id_for_asset(5), Some(ModelId(1)));
    assert_eq!(library.model_id_for_asset(2), Some(ModelId(1)));
    assert!(library.model_for_asset(5).is_some());
    assert!(library.model_for_asset(2).is_some());
    assert_eq!(
        library
            .materials
            .get(2)
            .expect("material 2")
            .base_color_texture,
        Some(TextureId(1))
    );
    assert_eq!(
        library
            .materials
            .get(5)
            .expect("material 5")
            .base_color_texture,
        None
    );
    library.validate().expect("valid");
}

#[test]
fn manifest_defaults_optional_fields_and_requires_numeric_fields() {
    let empty = AssetManifest::from_json("{}").expect("empty object");
    assert_eq!(empty, AssetManifest::default());
    assert!(empty.textures.is_empty());
    assert!(empty.models.is_empty());
    assert!(empty.materials.is_empty());
    empty.validate().expect("empty manifest valid");

    let bom = AssetManifest::from_json("\u{feff}{}").expect("BOM tolerated");
    assert_eq!(bom, AssetManifest::default());

    let text = json!({
        "materials": [{
            "asset": 7,
            "base_color": [1, 1, 1, 1],
            "metallic": 0,
            "roughness": 0.5,
            "emissive": [0, 0, 0],
            "emissive_strength": 0,
            "uv_scale": 1
        }]
    })
    .to_string();
    let manifest = AssetManifest::from_json(&text).expect("defaults");
    let entry = &manifest.materials[0];
    assert_eq!(entry.texture, None);
    assert_eq!(entry.model, None);
    assert_eq!(entry.normal_texture, None);
    assert_eq!(entry.normal_strength, 1.0);
    assert_eq!(entry.alpha, 1.0);
    assert_eq!(entry.ibl_scale, 1.0);
    assert!(manifest.textures.is_empty());
    assert!(manifest.models.is_empty());

    // 关键数值字段缺失、数组长度不符或类型错误都拒绝为 ManifestJson。
    let invalid_cases = [
        json!({"textures": [{"id": 1}]}),
        json!({"textures": [{"path": "a.png"}]}),
        json!({"models": [{"id": 1}]}),
        json!({"materials": [{
            "asset": 1, "base_color": [1, 1, 1, 1], "roughness": 0.5,
            "emissive": [0, 0, 0], "emissive_strength": 0, "uv_scale": 1
        }]}),
        json!({"materials": [{
            "asset": 1, "base_color": [1, 1, 1, 1], "metallic": 0,
            "emissive": [0, 0, 0], "emissive_strength": 0, "uv_scale": 1
        }]}),
        json!({"materials": [{
            "asset": 1, "base_color": [1, 1, 1, 1], "metallic": 0, "roughness": 0.5,
            "emissive": [0, 0, 0], "uv_scale": 1
        }]}),
        json!({"materials": [{
            "asset": 1, "base_color": [1, 1, 1, 1], "metallic": 0, "roughness": 0.5,
            "emissive": [0, 0, 0], "emissive_strength": 0
        }]}),
        json!({"materials": [{
            "asset": 1, "base_color": [1, 1, 1], "metallic": 0, "roughness": 0.5,
            "emissive": [0, 0, 0], "emissive_strength": 0, "uv_scale": 1
        }]}),
        json!({"materials": [{
            "asset": 1, "base_color": [1, 1, 1, 1], "metallic": 0, "roughness": 0.5,
            "emissive": [0, 0, 0, 0], "emissive_strength": 0, "uv_scale": 1
        }]}),
        json!({"textures": [{"id": "1", "path": "a.png"}]}),
        json!({"textures": [{"id": -1, "path": "a.png"}]}),
        json!({"textures": [{"id": 1.5, "path": "a.png"}]}),
    ];
    for case in invalid_cases {
        let text = case.to_string();
        let error = AssetManifest::from_json(&text).expect_err(&text);
        assert!(
            matches!(error, AssetError::ManifestJson(_)),
            "{text}: {error:?}"
        );
    }
}

#[test]
fn manifest_denies_unknown_fields_and_bounds_json_errors() {
    let mut unknown_material = material_json(1);
    unknown_material["shininess"] = json!(3.0);
    let unknown_cases = [
        json!({"extra": 1}),
        json!({"textures": [{"id": 1, "path": "a.png", "extra": true}]}),
        json!({"models": [{"id": 1, "path": "a.glb", "size": 3}]}),
        json!({"materials": [unknown_material]}),
    ];
    for case in unknown_cases {
        let text = case.to_string();
        let error = AssetManifest::from_json(&text).expect_err(&text);
        assert!(
            matches!(error, AssetError::ManifestJson(_)),
            "{text}: {error:?}"
        );
    }

    // 同一 JSON 对象内重复键。
    let duplicate_key = r#"{"textures":[{"id":1,"id":2,"path":"a.png"}]}"#;
    let error = AssetManifest::from_json(duplicate_key).expect_err("duplicate key");
    assert!(matches!(error, AssetError::ManifestJson(_)), "{error:?}");

    // 超长未知字段名：诊断文本被 Detail 截断，错误整体有界。
    let huge_name = "x".repeat(4096);
    let text = format!(r#"{{"materials":[{{"asset":1,"{huge_name}":1}}]}}"#);
    let error = AssetManifest::from_json(&text).expect_err("huge unknown field");
    match &error {
        AssetError::ManifestJson(detail) => {
            assert!(detail.as_str().len() <= Detail::MAX_BYTES);
            assert!(detail.as_str().is_char_boundary(detail.as_str().len()));
            assert!(!detail.as_str().is_empty());
        }
        other => panic!("expected ManifestJson, got {other:?}"),
    }
    assert!(
        error.to_string().len() < 256,
        "display must stay bounded, got {} bytes",
        error.to_string().len()
    );
}

#[test]
fn manifest_rejects_zero_ids_and_duplicates() {
    let zero_cases = [
        json!({"textures": [{"id": 0, "path": "a.png"}]}),
        json!({"models": [{"id": 0, "path": "a.glb"}]}),
        json!({"materials": [material_json(0)]}),
    ];
    for case in zero_cases {
        let text = case.to_string();
        let error = AssetManifest::from_json(&text).expect_err("zero id");
        assert!(
            matches!(error, AssetError::ManifestInvalid(_)),
            "{text}: {error:?}"
        );
    }

    let duplicate_texture = json!({
        "textures": [
            {"id": 2, "path": "a.png"},
            {"id": 2, "path": "b.png"}
        ]
    });
    assert_eq!(
        AssetManifest::from_json(&duplicate_texture.to_string()).expect_err("duplicate texture"),
        AssetError::ManifestDuplicate {
            what: "texture",
            id: 2,
        }
    );

    let duplicate_model = json!({
        "models": [
            {"id": 1, "path": "a.glb"},
            {"id": 1, "path": "b.glb"}
        ]
    });
    assert_eq!(
        AssetManifest::from_json(&duplicate_model.to_string()).expect_err("duplicate model"),
        AssetError::ManifestDuplicate {
            what: "model",
            id: 1,
        }
    );

    let duplicate_material = json!({
        "materials": [material_json(4), material_json(4)]
    });
    assert_eq!(
        AssetManifest::from_json(&duplicate_material.to_string()).expect_err("duplicate material"),
        AssetError::ManifestDuplicate {
            what: "material",
            id: 4,
        }
    );

    // 同一数值在纹理/模型/材质三个命名空间互不冲突。
    let temp = support::TempDir::new("manifest-cross-kind");
    let root = prepare_root(&temp);
    let text = json!({
        "textures": [{"id": 1, "path": "textures/floor.png"}],
        "models": [{"id": 1, "path": "models/crystal_sentinel.glb"}],
        "materials": [{
            "asset": 1, "base_color": [1.0, 1.0, 1.0, 1.0], "metallic": 0.0,
            "roughness": 0.5, "emissive": [0.0, 0.0, 0.0], "emissive_strength": 0.0,
            "texture": 1, "model": 1, "uv_scale": 1.0
        }]
    });
    let manifest = AssetManifest::from_json(&text.to_string()).expect("cross-kind ids ok");
    let library = AssetLibrary::from_manifest(&root, &manifest).expect("loads");
    assert!(library.contains_material(1));

    // 绕过 from_json 手工构造重复清单：from_manifest 仍拒绝，且先于文件访问。
    let manual = AssetManifest {
        textures: vec![
            TextureEntry {
                id: 3,
                path: "missing.png".to_owned(),
            },
            TextureEntry {
                id: 3,
                path: "other.png".to_owned(),
            },
        ],
        ..AssetManifest::default()
    };
    assert_eq!(
        AssetLibrary::from_manifest(&root, &manual).expect_err("manual duplicate"),
        AssetError::ManifestDuplicate {
            what: "texture",
            id: 3,
        }
    );
}

#[test]
fn manifest_enforces_count_json_byte_and_path_limits() {
    let too_many_textures: Vec<_> = (1..=(AssetManifest::MAX_TEXTURES as u64 + 1))
        .map(|id| json!({"id": id, "path": format!("textures/{id}.png")}))
        .collect();
    assert_eq!(
        AssetManifest::from_json(&json!({ "textures": too_many_textures }).to_string())
            .expect_err("texture count"),
        AssetError::ManifestLimit {
            what: "textures",
            count: 65,
            max: 64,
        }
    );

    let too_many_models: Vec<_> = (1..=(AssetManifest::MAX_MODELS as u64 + 1))
        .map(|id| json!({"id": id, "path": format!("models/{id}.glb")}))
        .collect();
    assert_eq!(
        AssetManifest::from_json(&json!({ "models": too_many_models }).to_string())
            .expect_err("model count"),
        AssetError::ManifestLimit {
            what: "models",
            count: 33,
            max: 32,
        }
    );

    let too_many_materials: Vec<_> = (1..=(AssetManifest::MAX_MATERIALS as u64 + 1))
        .map(material_json)
        .collect();
    let text = json!({ "materials": too_many_materials }).to_string();
    assert!(
        text.len() < AssetManifest::MAX_JSON_BYTES,
        "materials limit case must fit under json byte cap: {}",
        text.len()
    );
    assert_eq!(
        AssetManifest::from_json(&text).expect_err("material count"),
        AssetError::ManifestLimit {
            what: "materials",
            count: 1025,
            max: 1024,
        }
    );

    let oversized = format!(
        "{{\"materials\":[]}}{}",
        " ".repeat(AssetManifest::MAX_JSON_BYTES)
    );
    assert_eq!(
        AssetManifest::from_json(&oversized).expect_err("json bytes"),
        AssetError::ManifestLimit {
            what: "json_bytes",
            count: u64::try_from(oversized.len()).expect("len fits u64"),
            max: AssetManifest::MAX_JSON_BYTES as u64,
        }
    );

    // 路径词法上限：空、超长、含 NUL。
    let long_path = format!("textures/{}.png", "a".repeat(AssetManifest::MAX_PATH_BYTES));
    let invalid_paths = [
        json!({"textures": [{"id": 1, "path": ""}]}),
        json!({"models": [{"id": 1, "path": ""}]}),
        json!({"textures": [{"id": 1, "path": long_path}]}),
        json!({"models": [{"id": 1, "path": "models/a\u{0}.glb"}]}),
    ];
    for case in invalid_paths {
        let text = case.to_string();
        let error = AssetManifest::from_json(&text).expect_err(&text);
        assert!(
            matches!(error, AssetError::ManifestInvalid(_)),
            "{text}: {error:?}"
        );
    }

    // 手工构造同样受限。
    let mut manual = AssetManifest::default();
    manual.textures.push(TextureEntry {
        id: 1,
        path: "a".repeat(AssetManifest::MAX_PATH_BYTES + 1),
    });
    assert!(matches!(
        manual.validate().expect_err("long path"),
        AssetError::ManifestInvalid(_)
    ));
}

#[test]
fn manifest_validates_material_numeric_ranges() {
    let mut out_of_range = Vec::new();

    let mut metallic = material_json(1);
    metallic["metallic"] = json!(1.5);
    out_of_range.push((metallic, "metallic"));

    let mut uv_zero = material_json(1);
    uv_zero["uv_scale"] = json!(0.0);
    out_of_range.push((uv_zero, "uv_scale"));

    let mut uv_huge = material_json(1);
    uv_huge["uv_scale"] = json!(2048.0);
    out_of_range.push((uv_huge, "uv_scale"));

    let mut base_color = material_json(1);
    base_color["base_color"] = json!([1.2, 0.0, 0.0, 1.0]);
    out_of_range.push((base_color, "base_color"));

    let mut emissive = material_json(1);
    emissive["emissive"] = json!([0.0, -0.1, 0.0]);
    out_of_range.push((emissive, "emissive"));

    let mut strength = material_json(1);
    strength["emissive_strength"] = json!(2048.0);
    out_of_range.push((strength, "emissive_strength"));

    for (entry, field) in out_of_range {
        let text = json!({"materials": [entry]}).to_string();
        match AssetManifest::from_json(&text).expect_err("out of range") {
            AssetError::OutOfRangeField {
                field: reported, ..
            } => assert_eq!(reported, field),
            other => panic!("expected OutOfRangeField for {field}, got {other:?}"),
        }
    }

    // 非有限数值：手工构造触发 NonFiniteField。
    let mut manual = AssetManifest::default();
    manual.materials.push(MaterialEntry {
        asset: 1,
        base_color: [1.0, 1.0, 1.0, 1.0],
        metallic: f32::NAN,
        roughness: 0.5,
        emissive: [0.0, 0.0, 0.0],
        emissive_strength: 0.0,
        texture: None,
        model: None,
        uv_scale: 1.0,
        normal_texture: None,
        normal_strength: 1.0,
        alpha: 1.0,
        ibl_scale: 1.0,
    });
    assert_eq!(
        manual.validate().expect_err("NaN"),
        AssetError::NonFiniteField("metallic")
    );
}

#[test]
fn load_under_rejects_bad_manifest_paths_and_content() {
    let temp = support::TempDir::new("manifest-under");
    let root = prepare_root(&temp);

    assert_eq!(
        AssetManifest::load_under(&root, "../manifest.json").expect_err("parent"),
        AssetError::PathEscape
    );
    assert_eq!(
        AssetManifest::load_under(&root, "").expect_err("empty"),
        AssetError::EmptyPath
    );
    temp.write("manifest.json", b"{}");
    let absolute = temp.base().join("manifest.json");
    assert_eq!(
        AssetManifest::load_under(&root, &absolute).expect_err("absolute"),
        AssetError::AbsolutePath
    );
    assert_eq!(
        AssetManifest::load_under(&root, "missing.json").expect_err("missing"),
        AssetError::FileNotFound
    );

    // 目录不是清单文件。
    std::fs::create_dir_all(root.join("manifest-dir")).expect("mkdir");
    assert_eq!(
        AssetManifest::load_under(&root, "manifest-dir").expect_err("dir"),
        AssetError::NotRegularFile
    );

    // 非法 UTF-8 与非法 JSON。
    temp.write("root/bad-utf8.json", &[0xff, 0xfe, 0xfd]);
    let error = AssetManifest::load_under(&root, "bad-utf8.json").expect_err("utf8");
    assert!(matches!(error, AssetError::ManifestJson(_)), "{error:?}");

    temp.write("root/broken.json", b"{ \"textures\": [");
    let error = AssetManifest::load_under(&root, "broken.json").expect_err("broken json");
    assert!(matches!(error, AssetError::ManifestJson(_)), "{error:?}");

    // 清单文件超过 256 KiB。
    let oversized = vec![b' '; AssetManifest::MAX_JSON_BYTES + 1];
    temp.write("root/oversized.json", &oversized);
    assert_eq!(
        AssetManifest::load_under(&root, "oversized.json").expect_err("oversized"),
        AssetError::ManifestLimit {
            what: "json_bytes",
            count: u64::try_from(AssetManifest::MAX_JSON_BYTES + 1).expect("fits"),
            max: AssetManifest::MAX_JSON_BYTES as u64,
        }
    );

    // UTF-8 BOM 可容忍；空清单有效。
    temp.write("root/bom.json", "\u{feff}{}".as_bytes());
    let library = AssetManifest::load_under(&root, "bom.json").expect("bom manifest");
    assert!(library.textures.is_empty());
    assert!(library.models.is_empty());
    assert!(library.materials.is_empty());
    assert!(library.material_ids().is_empty());

    // 根不存在。
    let missing_root = temp.base().join("no-such-root");
    assert_eq!(
        AssetManifest::load_under(&missing_root, "manifest.json").expect_err("root"),
        AssetError::RootUnavailable
    );
}

#[test]
fn manifest_asset_paths_stay_under_root_and_decode() {
    let temp = support::TempDir::new("manifest-paths");
    let root = prepare_root(&temp);
    // 根外合法文件：只用于越界测试，任何情况下都不应被读取。
    temp.write("outside.png", &floor_png());
    temp.write("outside.glb", &support::crystal::crystal_sentinel_glb());

    let escape_manifests = [
        json!({"textures": [{"id": 1, "path": "../outside.png"}]}),
        json!({"textures": [{"id": 1, "path": "textures/../../outside.png"}]}),
        json!({"models": [{"id": 1, "path": "../outside.glb"}]}),
    ];
    for case in escape_manifests {
        let text = case.to_string();
        let manifest = AssetManifest::from_json(&text).expect("parses; escape is a load error");
        assert_eq!(
            AssetLibrary::from_manifest(&root, &manifest).expect_err("escape"),
            AssetError::PathEscape,
            "{text}"
        );
    }

    // 绝对路径同样拒绝（Windows 盘符路径 / Unix 根路径）。
    let absolute_png = temp.base().join("outside.png");
    let absolute_text = json!({
        "textures": [{"id": 1, "path": absolute_png.to_string_lossy()}]
    })
    .to_string();
    let absolute = AssetManifest::from_json(&absolute_text).expect("parses");
    assert_eq!(
        AssetLibrary::from_manifest(&root, &absolute).expect_err("absolute"),
        AssetError::AbsolutePath
    );

    // 引用文件缺失。
    let missing = AssetManifest::from_json(
        &json!({"textures": [{"id": 1, "path": "textures/missing.png"}]}).to_string(),
    )
    .expect("parses");
    assert_eq!(
        AssetLibrary::from_manifest(&root, &missing).expect_err("missing png"),
        AssetError::FileNotFound
    );

    let missing_glb = AssetManifest::from_json(
        &json!({"models": [{"id": 1, "path": "models/missing.glb"}]}).to_string(),
    )
    .expect("parses");
    assert_eq!(
        AssetLibrary::from_manifest(&root, &missing_glb).expect_err("missing glb"),
        AssetError::FileNotFound
    );

    // 目标为目录。
    std::fs::create_dir_all(root.join("textures/dir.png")).expect("mkdir");
    let directory = AssetManifest::from_json(
        &json!({"textures": [{"id": 1, "path": "textures/dir.png"}]}).to_string(),
    )
    .expect("parses");
    assert_eq!(
        AssetLibrary::from_manifest(&root, &directory).expect_err("dir png"),
        AssetError::NotRegularFile
    );

    // 内容损坏。
    temp.write("root/textures/broken.png", b"not a png");
    let corrupt_png = AssetManifest::from_json(
        &json!({"textures": [{"id": 1, "path": "textures/broken.png"}]}).to_string(),
    )
    .expect("parses");
    let error = AssetLibrary::from_manifest(&root, &corrupt_png).expect_err("corrupt png");
    assert!(matches!(error, AssetError::PngFormat(_)), "{error:?}");

    temp.write("root/models/broken.glb", b"not a glb");
    let corrupt_glb = AssetManifest::from_json(
        &json!({"models": [{"id": 1, "path": "models/broken.glb"}]}).to_string(),
    )
    .expect("parses");
    let error = AssetLibrary::from_manifest(&root, &corrupt_glb).expect_err("corrupt glb");
    assert!(matches!(error, AssetError::GlbFormat(_)), "{error:?}");
}

#[test]
fn manifest_load_closes_references_and_fails_atomically() {
    let temp = support::TempDir::new("manifest-closure");
    let root = prepare_root(&temp);

    // 纹理引用缺失：材质先 insert，再由 validate 闭环报 MissingTexture。
    let missing_texture = AssetManifest::from_json(
        &json!({
            "textures": [{"id": 1, "path": "textures/floor.png"}],
            "materials": [{
                "asset": 9, "base_color": [1.0, 1.0, 1.0, 1.0], "metallic": 0.0,
                "roughness": 0.5, "emissive": [0.0, 0.0, 0.0], "emissive_strength": 0.0,
                "texture": 2, "model": null, "uv_scale": 1.0
            }]
        })
        .to_string(),
    )
    .expect("parses");
    assert_eq!(
        AssetLibrary::from_manifest(&root, &missing_texture).expect_err("missing texture"),
        AssetError::MissingTexture {
            asset_id: 9,
            texture: TextureId(2),
        }
    );

    // 多个缺失纹理按 asset_id 升序报告第一个（与清单书写顺序无关）。
    let multiple_missing = AssetManifest::from_json(
        &json!({
            "materials": [
                {
                    "asset": 9, "base_color": [1.0, 1.0, 1.0, 1.0], "metallic": 0.0,
                    "roughness": 0.5, "emissive": [0.0, 0.0, 0.0], "emissive_strength": 0.0,
                    "texture": 8, "model": null, "uv_scale": 1.0
                },
                {
                    "asset": 2, "base_color": [1.0, 1.0, 1.0, 1.0], "metallic": 0.0,
                    "roughness": 0.5, "emissive": [0.0, 0.0, 0.0], "emissive_strength": 0.0,
                    "texture": 5, "model": null, "uv_scale": 1.0
                }
            ]
        })
        .to_string(),
    )
    .expect("parses");
    assert_eq!(
        AssetLibrary::from_manifest(&root, &multiple_missing).expect_err("missing textures"),
        AssetError::MissingTexture {
            asset_id: 2,
            texture: TextureId(5),
        }
    );

    // 模型绑定缺失：材质与绑定都写入后，validate 报 MissingModel。
    let missing_model = AssetManifest::from_json(
        &json!({
            "models": [{"id": 1, "path": "models/crystal_sentinel.glb"}],
            "materials": [{
                "asset": 3, "base_color": [1.0, 1.0, 1.0, 1.0], "metallic": 0.0,
                "roughness": 0.5, "emissive": [0.0, 0.0, 0.0], "emissive_strength": 0.0,
                "texture": null, "model": 7, "uv_scale": 1.0
            }]
        })
        .to_string(),
    )
    .expect("parses");
    assert_eq!(
        AssetLibrary::from_manifest(&root, &missing_model).expect_err("missing model"),
        AssetError::MissingModel {
            asset_id: 3,
            model: ModelId(7),
        }
    );

    // 纹理错误优先于模型错误。
    let both_missing = AssetManifest::from_json(
        &json!({
            "materials": [{
                "asset": 4, "base_color": [1.0, 1.0, 1.0, 1.0], "metallic": 0.0,
                "roughness": 0.5, "emissive": [0.0, 0.0, 0.0], "emissive_strength": 0.0,
                "texture": 6, "model": 5, "uv_scale": 1.0
            }]
        })
        .to_string(),
    )
    .expect("parses");
    assert_eq!(
        AssetLibrary::from_manifest(&root, &both_missing).expect_err("texture first"),
        AssetError::MissingTexture {
            asset_id: 4,
            texture: TextureId(6),
        }
    );
}

#[test]
fn manifest_serializes_and_roundtrips() {
    let manifest = AssetManifest::from_json(EXAMPLE_JSON).expect("parses");
    let encoded = serde_json::to_string(&manifest).expect("serialize");
    assert_eq!(
        AssetManifest::from_json(&encoded).expect("roundtrip"),
        manifest
    );

    let empty = AssetManifest::default();
    let encoded_empty = serde_json::to_string(&empty).expect("serialize empty");
    assert_eq!(
        AssetManifest::from_json(&encoded_empty).expect("roundtrip empty"),
        empty
    );

    // 序列化结果保持约定的字段名。
    let value: serde_json::Value = serde_json::from_str(&encoded).expect("json value");
    assert_eq!(value["textures"][0]["id"], 1);
    assert_eq!(value["materials"][0]["asset"], 1);
    assert_eq!(value["materials"][0]["texture"], 1);
    assert_eq!(value["materials"][0]["model"], serde_json::Value::Null);
}

#[test]
fn manifest_parses_and_validates_material_extensions() {
    let mut extended = material_json(3);
    extended["normal_texture"] = json!(7);
    extended["normal_strength"] = json!(2.5);
    extended["alpha"] = json!(0.4);
    extended["ibl_scale"] = json!(0.5);
    let text = json!({
        "textures": [
            {"id": 7, "path": "textures/normal.png"},
            {"id": 8, "path": "textures/base.png"}
        ],
        "materials": [extended]
    })
    .to_string();
    let manifest = AssetManifest::from_json(&text).expect("extended material parses");
    let entry = &manifest.materials[0];
    assert_eq!(entry.normal_texture, Some(7));
    assert_eq!(entry.normal_strength, 2.5);
    assert_eq!(entry.alpha, 0.4);
    assert_eq!(entry.ibl_scale, 0.5);
    let spec = entry.to_material_spec();
    assert_eq!(spec.normal_texture, Some(TextureId(7)));
    assert_eq!(spec.normal_strength, 2.5);
    assert_eq!(spec.alpha, 0.4);
    assert_eq!(spec.ibl_scale, 0.5);
    assert!(spec.is_transparent());

    // Round-trip through serialization keeps the new fields.
    let encoded = serde_json::to_string(&manifest).expect("serialize");
    assert_eq!(
        AssetManifest::from_json(&encoded).expect("roundtrip"),
        manifest
    );

    // Out-of-range extension fields are rejected just like core fields.
    for (field, value) in [
        ("normal_strength", json!(-0.5)),
        ("normal_strength", json!(4.5)),
        ("alpha", json!(-0.1)),
        ("alpha", json!(1.1)),
        ("ibl_scale", json!(-1.0)),
        ("ibl_scale", json!(5.0)),
    ] {
        let mut bad = material_json(4);
        bad[field] = value;
        let error = AssetManifest::from_json(&json!({"materials": [bad]}).to_string())
            .expect_err("out of range");
        match error {
            AssetError::OutOfRangeField {
                field: reported, ..
            } => assert_eq!(reported, field),
            other => panic!("expected OutOfRangeField for {field}, got {other:?}"),
        }
    }

    // null / omitted normal_texture default to None.
    let mut null_normal = material_json(5);
    null_normal["normal_texture"] = serde_json::Value::Null;
    let manifest = AssetManifest::from_json(&json!({"materials": [null_normal]}).to_string())
        .expect("null normal_texture");
    assert_eq!(manifest.materials[0].normal_texture, None);
}

#[test]
fn manifest_extension_textures_are_loaded_in_linear_and_closed() {
    let temp = support::TempDir::new("manifest-normal");
    let root = temp.ensure_root();
    let normal_pixels = [128u8, 128, 255, 255];
    temp.write(
        "root/textures/normal.png",
        &support::encode_rgba(1, 1, &normal_pixels),
    );
    let text = json!({
        "textures": [{"id": 2, "path": "textures/normal.png"}],
        "materials": [{
            "asset": 1,
            "base_color": [1.0, 1.0, 1.0, 1.0],
            "metallic": 0.0,
            "roughness": 0.5,
            "emissive": [0.0, 0.0, 0.0],
            "emissive_strength": 0.0,
            "uv_scale": 1.0,
            "normal_texture": 2,
            "normal_strength": 1.5,
            "alpha": 0.75
        }]
    })
    .to_string();
    let manifest = AssetManifest::from_json(&text).expect("manifest");
    let library = AssetLibrary::from_manifest(&root, &manifest).expect("loads");
    let spec = library.materials.get(1).expect("material");
    assert_eq!(spec.normal_texture, Some(TextureId(2)));
    assert_eq!(spec.normal_strength, 1.5);
    assert_eq!(spec.alpha, 0.75);
    assert!(spec.is_transparent());

    let missing = text.replace("\"normal_texture\":2", "\"normal_texture\":9");
    assert_ne!(missing, text, "replacement must hit the serialized field");
    let manifest = AssetManifest::from_json(&missing).expect("manifest parses");
    match AssetLibrary::from_manifest(&root, &manifest).expect_err("missing normal texture") {
        AssetError::MissingTexture { asset_id, texture } => {
            assert_eq!(asset_id, 1);
            assert_eq!(texture, TextureId(9));
        }
        other => panic!("expected MissingTexture, got {other:?}"),
    }
}
