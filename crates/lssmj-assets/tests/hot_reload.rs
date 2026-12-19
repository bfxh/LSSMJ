//! 热重载：初始加载、内容指纹（含 mtime 不变）、候选/提交、失败保留旧库与重试、路径越界。

mod support;

use std::fs::{self, File, FileTimes};
use std::path::{Path, PathBuf};

use lssmj_assets::{AssetError, AssetHotReload, AssetLibrary, ModelId, TextureId};
use serde_json::json;
use support::glb::GltfBuilder;

const RED: [u8; 4] = [255, 0, 0, 255];
const GREEN: [u8; 4] = [0, 255, 0, 255];
const BLUE: [u8; 4] = [0, 0, 255, 255];

fn png(pixel: [u8; 4]) -> Vec<u8> {
    support::encode_rgba(1, 1, &pixel)
}

/// 3 顶点单三角静态 GLB，整体沿 X 平移 `offset_x`。
fn triangle_glb(offset_x: f32) -> Vec<u8> {
    let mut builder = GltfBuilder::new();
    let positions = builder.add_positions(&[
        [offset_x, 0.0, 0.0],
        [offset_x + 1.0, 0.0, 0.0],
        [offset_x, 1.0, 0.0],
    ]);
    builder.push(
        "meshes",
        json!({"primitives": [{"attributes": {"POSITION": positions}}]}),
    );
    builder.json["nodes"] = json!([{"mesh": 0}]);
    builder.json["scenes"] = json!([{"nodes": [0]}]);
    builder.json["scene"] = json!(0);
    builder.finish()
}

fn manifest_text(uv_scale: f32, with_model: bool) -> String {
    let mut manifest = json!({
        "textures": [{"id": 1, "path": "textures/floor.png"}],
        "materials": [{
            "asset": 1,
            "base_color": [0.72, 0.86, 1.0, 1.0],
            "metallic": 0.15,
            "roughness": 0.82,
            "emissive": [0, 0, 0],
            "emissive_strength": 0.0,
            "texture": 1,
            "model": if with_model { json!(1) } else { json!(null) },
            "uv_scale": uv_scale,
        }],
    });
    if with_model {
        manifest["models"] = json!([{"id": 1, "path": "models/prop.glb"}]);
    }
    manifest.to_string()
}

fn texture_pixel(library: &AssetLibrary) -> Vec<u8> {
    library
        .textures
        .get(TextureId(1))
        .expect("texture 1")
        .rgba8
        .clone()
}

fn model_min_x(library: &AssetLibrary) -> f32 {
    library
        .models
        .get(ModelId(1))
        .expect("model 1")
        .bounds()
        .min[0]
}

struct Fixture {
    temp: support::TempDir,
    root: PathBuf,
}

impl Fixture {
    fn new(label: &str) -> Self {
        let temp = support::TempDir::new(label);
        let root = temp.ensure_root();
        temp.write("root/textures/floor.png", &png(RED));
        temp.write("root/models/prop.glb", &triangle_glb(0.0));
        temp.write("root/manifest.json", manifest_text(8.0, true).as_bytes());
        Self { temp, root }
    }

    fn manifest_path(&self) -> PathBuf {
        self.root.join("manifest.json")
    }

    fn png_path(&self) -> PathBuf {
        self.root.join("textures").join("floor.png")
    }

    fn glb_path(&self) -> PathBuf {
        self.root.join("models").join("prop.glb")
    }
}

#[test]
fn new_loads_initial_state_and_poll_without_changes_returns_none() {
    let fixture = Fixture::new("hot-initial");
    let mut hot = AssetHotReload::new(&fixture.root, "manifest.json").expect("initial load");

    assert_eq!(hot.root(), fixture.root.as_path());
    assert_eq!(hot.manifest_path(), Path::new("manifest.json"));
    assert_eq!(texture_pixel(hot.library()), RED);
    assert_eq!(model_min_x(hot.library()), 0.0);
    assert_eq!(hot.library().models.len(), 1);
    assert_eq!(hot.library().materials.len(), 1);
    assert!(hot.library().model_for_asset(1).is_some());
    assert!((hot.library().materials.get(1).expect("material 1").uv_scale - 8.0).abs() < 1e-6);
    hot.library().validate().expect("initial library valid");
    assert!(hot.last_error().is_none());

    let fingerprint = hot.fingerprint();
    let hex = fingerprint.to_string();
    assert_eq!(hex.len(), 16);
    assert_eq!(hex, format!("{:016x}", fingerprint.digest()));
    assert_eq!(
        u64::from_str_radix(&hex, 16).expect("lowercase hex"),
        fingerprint.digest()
    );

    assert!(hot.poll().expect("first poll").is_none());
    assert!(hot.poll().expect("second poll").is_none());
    assert_eq!(hot.fingerprint(), fingerprint);
    assert!(hot.last_error().is_none());
    assert_eq!(texture_pixel(hot.library()), RED);
}

#[test]
fn png_content_change_is_detected_even_when_mtime_is_unchanged() {
    let fixture = Fixture::new("hot-png-mtime");
    let mut hot = AssetHotReload::new(&fixture.root, "manifest.json").expect("initial load");
    let initial = hot.fingerprint();
    let old_mtime = fs::metadata(fixture.png_path())
        .expect("png metadata")
        .modified()
        .expect("mtime");

    // 写入不同像素后把 mtime 改回旧值：只看 mtime 的轮询会漏报，内容指纹必须识别。
    fs::write(fixture.png_path(), png(GREEN)).expect("write green png");
    File::options()
        .write(true)
        .open(fixture.png_path())
        .expect("open png")
        .set_times(FileTimes::new().set_modified(old_mtime))
        .expect("restore mtime");
    assert_eq!(
        fs::metadata(fixture.png_path())
            .expect("png metadata")
            .modified()
            .expect("mtime"),
        old_mtime,
        "mtime must be identical so only content hashing can detect the change"
    );

    let candidate = hot.poll().expect("poll").expect("candidate");
    assert_ne!(candidate.fingerprint(), initial);
    assert_eq!(texture_pixel(candidate.library()), GREEN);
    // 未 commit：当前库仍为旧像素与旧指纹。
    assert_eq!(texture_pixel(hot.library()), RED);
    assert_eq!(hot.fingerprint(), initial);
    // 未 commit 再 poll：仍返回候选且指纹相同。
    let pending_fp = candidate.fingerprint();
    let again = hot.poll().expect("poll again").expect("candidate again");
    assert_eq!(again.fingerprint(), pending_fp);
    assert_eq!(texture_pixel(again.library()), GREEN);

    hot.commit(again);
    assert_eq!(texture_pixel(hot.library()), GREEN);
    assert_eq!(hot.fingerprint(), pending_fp);
    assert!(hot.last_error().is_none());
    assert!(hot.poll().expect("stable after commit").is_none());
}

#[test]
fn manifest_edit_adding_model_reference_and_material_change_return_candidates() {
    let fixture = Fixture::new("hot-manifest-edit");
    // 初始清单不引用模型（glb 文件已存在但未被清单引用）。
    fs::write(
        fixture.manifest_path(),
        manifest_text(8.0, false).as_bytes(),
    )
    .expect("write initial manifest");
    let mut hot = AssetHotReload::new(&fixture.root, "manifest.json").expect("initial load");
    assert!(hot.library().models.is_empty());
    assert!(hot.library().model_for_asset(1).is_none());
    let initial = hot.fingerprint();
    assert!(hot.poll().expect("stable").is_none());

    // 清单新增模型引用：识别“新增引用”。
    fs::write(fixture.manifest_path(), manifest_text(8.0, true).as_bytes())
        .expect("write manifest with model");
    let candidate = hot.poll().expect("poll add model").expect("candidate");
    assert_ne!(candidate.fingerprint(), initial);
    assert_eq!(candidate.library().models.len(), 1);
    assert!(candidate.library().model_for_asset(1).is_some());
    assert_eq!(model_min_x(candidate.library()), 0.0);
    // 未 commit：当前库仍是旧的（无模型）。
    assert!(hot.library().models.is_empty());
    assert_eq!(hot.fingerprint(), initial);
    let with_model_fp = candidate.fingerprint();
    hot.commit(candidate);
    assert_eq!(hot.library().models.len(), 1);
    assert_eq!(hot.fingerprint(), with_model_fp);
    assert!(hot.poll().expect("stable after commit").is_none());

    // 仅修改材质数值（uv_scale 8 -> 4）也触发重载。
    fs::write(fixture.manifest_path(), manifest_text(4.0, true).as_bytes())
        .expect("write edited manifest");
    let candidate = hot.poll().expect("poll edit").expect("candidate");
    assert_ne!(candidate.fingerprint(), with_model_fp);
    assert!(
        (candidate
            .library()
            .materials
            .get(1)
            .expect("material 1")
            .uv_scale
            - 4.0)
            .abs()
            < 1e-6
    );
    assert_eq!(
        hot.library()
            .materials
            .get(1)
            .expect("current material")
            .uv_scale,
        8.0
    );
    hot.commit(candidate);
    assert_eq!(
        hot.library()
            .materials
            .get(1)
            .expect("committed material")
            .uv_scale,
        4.0
    );
    assert!(hot.poll().expect("stable at end").is_none());
}

#[test]
fn deleted_texture_errors_and_keeps_old_library_until_repaired() {
    let fixture = Fixture::new("hot-delete-png");
    let mut hot = AssetHotReload::new(&fixture.root, "manifest.json").expect("initial load");
    let initial = hot.fingerprint();

    fs::remove_file(fixture.png_path()).expect("remove png");
    assert_eq!(
        hot.poll().expect_err("missing png"),
        AssetError::FileNotFound
    );
    assert_eq!(hot.last_error(), Some(&AssetError::FileNotFound));
    assert_eq!(hot.fingerprint(), initial);
    assert_eq!(texture_pixel(hot.library()), RED);
    hot.library().validate().expect("old library intact");

    // 未修复时每次 poll 都重试并继续报错，旧库不被破坏。
    assert_eq!(
        hot.poll().expect_err("retry still missing"),
        AssetError::FileNotFound
    );
    assert_eq!(texture_pixel(hot.library()), RED);

    // 恢复为相同内容：指纹回到已提交快照，旧库依然与磁盘一致。
    fs::write(fixture.png_path(), png(RED)).expect("restore png");
    assert!(hot.poll().expect("restored same content").is_none());
    assert!(hot.last_error().is_none());
    assert_eq!(hot.fingerprint(), initial);

    // 再次删除 → 报错；恢复为不同内容 → 候选，commit 后生效。
    fs::remove_file(fixture.png_path()).expect("remove png again");
    assert_eq!(
        hot.poll().expect_err("missing again"),
        AssetError::FileNotFound
    );
    fs::write(fixture.png_path(), png(GREEN)).expect("write new png");
    let candidate = hot.poll().expect("poll fixed").expect("candidate");
    assert_ne!(candidate.fingerprint(), initial);
    assert_eq!(texture_pixel(candidate.library()), GREEN);
    // 候选尚未提交：当前库仍旧。
    assert_eq!(texture_pixel(hot.library()), RED);
    let green_fp = candidate.fingerprint();
    hot.commit(candidate);
    assert_eq!(texture_pixel(hot.library()), GREEN);
    assert_eq!(hot.fingerprint(), green_fp);
    assert!(hot.poll().expect("stable").is_none());
}

#[test]
fn glb_content_change_and_corruption_are_detected() {
    let fixture = Fixture::new("hot-glb");
    let mut hot = AssetHotReload::new(&fixture.root, "manifest.json").expect("initial load");
    let initial = hot.fingerprint();
    assert_eq!(model_min_x(hot.library()), 0.0);

    // 删除 GLB：重载失败，旧库保留。
    fs::remove_file(fixture.glb_path()).expect("remove glb");
    assert_eq!(
        hot.poll().expect_err("missing glb"),
        AssetError::FileNotFound
    );
    assert_eq!(model_min_x(hot.library()), 0.0);
    assert_eq!(hot.fingerprint(), initial);

    // 写入另一份合法 GLB（沿 X 平移 5）：候选内容变化。
    fs::write(fixture.glb_path(), triangle_glb(5.0)).expect("write glb v2");
    let candidate = hot.poll().expect("poll glb v2").expect("candidate");
    assert_eq!(model_min_x(candidate.library()), 5.0);
    let second_fp = candidate.fingerprint();
    assert_ne!(second_fp, initial);
    hot.commit(candidate);
    assert_eq!(model_min_x(hot.library()), 5.0);
    assert_eq!(hot.fingerprint(), second_fp);
    assert!(hot.poll().expect("stable").is_none());

    // 内容损坏：GLB 解析失败，旧库与旧指纹保留并记录 last_error。
    fs::write(fixture.glb_path(), b"not a glb").expect("corrupt glb");
    let error = hot.poll().expect_err("corrupt glb");
    assert!(matches!(error, AssetError::GlbFormat(_)), "{error:?}");
    assert!(hot.last_error().is_some());
    assert_eq!(model_min_x(hot.library()), 5.0);
    assert_eq!(hot.fingerprint(), second_fp);

    // 修复为第三份合法 GLB（平移 7）。
    fs::write(fixture.glb_path(), triangle_glb(7.0)).expect("write glb v3");
    let candidate = hot.poll().expect("poll fixed").expect("candidate");
    assert_eq!(model_min_x(candidate.library()), 7.0);
    hot.commit(candidate);
    assert_eq!(model_min_x(hot.library()), 7.0);
    assert!(hot.poll().expect("stable at end").is_none());
}

#[test]
fn candidate_dropped_after_apply_failure_stays_pending() {
    let fixture = Fixture::new("hot-retry");
    let mut hot = AssetHotReload::new(&fixture.root, "manifest.json").expect("initial load");
    let initial = hot.fingerprint();

    // 损坏 PNG：重载失败，旧库/旧指纹保留。
    fs::write(fixture.png_path(), b"not a png").expect("corrupt png");
    let error = hot.poll().expect_err("corrupt png");
    assert!(matches!(error, AssetError::PngFormat(_)), "{error:?}");
    assert_eq!(hot.fingerprint(), initial);
    assert_eq!(texture_pixel(hot.library()), RED);
    assert!(hot.last_error().is_some());

    // 修复为新 PNG：得到候选，模拟后端 apply 失败（不 commit，块结束丢弃候选）。
    fs::write(fixture.png_path(), png(GREEN)).expect("write green png");
    let pending_fp;
    {
        let candidate = hot.poll().expect("poll fixed").expect("candidate");
        pending_fp = candidate.fingerprint();
        assert_ne!(pending_fp, initial);
        assert_eq!(texture_pixel(candidate.library()), GREEN);
        assert!(hot.last_error().is_none());
    }
    // 应用失败没有丢旧库：当前库与指纹保持不变。
    assert_eq!(texture_pixel(hot.library()), RED);
    assert_eq!(hot.fingerprint(), initial);
    hot.library().validate().expect("old library intact");

    // 再次 poll：同一变更仍给出候选（指纹相同），不会丢失待应用变更。
    let candidate = hot.poll().expect("poll again").expect("candidate again");
    assert_eq!(candidate.fingerprint(), pending_fp);
    assert_eq!(texture_pixel(candidate.library()), GREEN);
    hot.commit(candidate);
    assert_eq!(texture_pixel(hot.library()), GREEN);
    assert_eq!(hot.fingerprint(), pending_fp);
    assert!(hot.poll().expect("stable").is_none());
}

#[test]
fn invalid_manifest_json_and_escape_paths_keep_old_library() {
    let fixture = Fixture::new("hot-bad-manifest");
    let mut hot = AssetHotReload::new(&fixture.root, "manifest.json").expect("initial load");
    let initial = hot.fingerprint();

    // 非法 JSON。
    fs::write(fixture.manifest_path(), b"{ not json").expect("broken manifest");
    let error = hot.poll().expect_err("broken manifest");
    assert!(matches!(error, AssetError::ManifestJson(_)), "{error:?}");
    assert_eq!(hot.fingerprint(), initial);
    assert_eq!(texture_pixel(hot.library()), RED);
    assert_eq!(hot.library().materials.len(), 1);

    // 引用越界路径：根外文件确实存在，但不会被读取，重载报 PathEscape。
    fixture.temp.write("outside.png", &png(GREEN));
    let escape = json!({
        "textures": [{"id": 1, "path": "../outside.png"}],
        "models": [{"id": 1, "path": "models/prop.glb"}],
        "materials": [{
            "asset": 1,
            "base_color": [0.72, 0.86, 1.0, 1.0],
            "metallic": 0.15,
            "roughness": 0.82,
            "emissive": [0, 0, 0],
            "emissive_strength": 0.0,
            "texture": 1,
            "model": 1,
            "uv_scale": 8.0
        }]
    });
    fs::write(fixture.manifest_path(), escape.to_string().as_bytes()).expect("escape manifest");
    assert_eq!(hot.poll().expect_err("escape"), AssetError::PathEscape);
    assert_eq!(hot.fingerprint(), initial);
    assert_eq!(texture_pixel(hot.library()), RED);

    // 绝对路径同样拒绝。
    let absolute = json!({
        "textures": [{"id": 1, "path": fixture.temp.base().join("outside.png").to_string_lossy()}]
    });
    fs::write(fixture.manifest_path(), absolute.to_string().as_bytes()).expect("absolute manifest");
    assert_eq!(hot.poll().expect_err("absolute"), AssetError::AbsolutePath);
    assert_eq!(texture_pixel(hot.library()), RED);
    assert_eq!(hot.fingerprint(), initial);

    // 修复清单（改 uv_scale）：候选出现，commit 后生效。
    fs::write(fixture.manifest_path(), manifest_text(4.0, true).as_bytes())
        .expect("fixed manifest");
    let candidate = hot.poll().expect("poll fixed").expect("candidate");
    assert!(
        (candidate
            .library()
            .materials
            .get(1)
            .expect("material 1")
            .uv_scale
            - 4.0)
            .abs()
            < 1e-6
    );
    hot.commit(candidate);
    assert!(hot.last_error().is_none());
    assert!(hot.poll().expect("stable after fix").is_none());
}

#[test]
fn deleted_manifest_errors_and_identical_restore_returns_none() {
    let fixture = Fixture::new("hot-manifest-delete");
    let mut hot = AssetHotReload::new(&fixture.root, "manifest.json").expect("initial load");
    let initial = hot.fingerprint();
    let original = fs::read(fixture.manifest_path()).expect("read manifest");

    fs::remove_file(fixture.manifest_path()).expect("remove manifest");
    assert_eq!(
        hot.poll().expect_err("manifest gone"),
        AssetError::FileNotFound
    );
    assert_eq!(hot.last_error(), Some(&AssetError::FileNotFound));
    assert_eq!(hot.fingerprint(), initial);
    assert_eq!(texture_pixel(hot.library()), RED);

    fs::write(fixture.manifest_path(), &original).expect("restore manifest");
    assert!(hot.poll().expect("restored identical manifest").is_none());
    assert!(hot.last_error().is_none());
    assert_eq!(hot.fingerprint(), initial);
}

#[test]
fn new_rejects_invalid_initial_states() {
    // 缺少清单。
    let fixture = Fixture::new("hot-initial-missing");
    fs::remove_file(fixture.manifest_path()).expect("remove manifest");
    assert_eq!(
        AssetHotReload::new(&fixture.root, "manifest.json").expect_err("missing manifest"),
        AssetError::FileNotFound
    );

    // 清单路径越界。
    let fixture = Fixture::new("hot-initial-escape-manifest");
    assert_eq!(
        AssetHotReload::new(&fixture.root, "../manifest.json").expect_err("manifest escape"),
        AssetError::PathEscape
    );

    // 引用文件缺失。
    let fixture = Fixture::new("hot-initial-missing-png");
    fs::remove_file(fixture.png_path()).expect("remove png");
    assert_eq!(
        AssetHotReload::new(&fixture.root, "manifest.json").expect_err("missing png"),
        AssetError::FileNotFound
    );

    // 引用未闭环（材质引用未声明的纹理）。
    let fixture = Fixture::new("hot-initial-open-ref");
    let open = json!({
        "materials": [{
            "asset": 2, "base_color": [1.0, 1.0, 1.0, 1.0], "metallic": 0.0,
            "roughness": 0.5, "emissive": [0.0, 0.0, 0.0], "emissive_strength": 0.0,
            "texture": 9, "model": null, "uv_scale": 1.0
        }]
    });
    fs::write(fixture.manifest_path(), open.to_string().as_bytes()).expect("open ref manifest");
    assert_eq!(
        AssetHotReload::new(&fixture.root, "manifest.json").expect_err("open ref"),
        AssetError::MissingTexture {
            asset_id: 2,
            texture: TextureId(9),
        }
    );

    // 越界资产路径。
    let fixture = Fixture::new("hot-initial-escape-asset");
    fixture.temp.write("outside.png", &png(BLUE));
    let escape = json!({"textures": [{"id": 1, "path": "../outside.png"}]});
    fs::write(fixture.manifest_path(), escape.to_string().as_bytes()).expect("escape manifest");
    assert_eq!(
        AssetHotReload::new(&fixture.root, "manifest.json").expect_err("escape"),
        AssetError::PathEscape
    );

    // 根不存在。
    let missing_root = fixture.temp.base().join("ghost-root");
    assert_eq!(
        AssetHotReload::new(&missing_root, "manifest.json").expect_err("missing root"),
        AssetError::RootUnavailable
    );
}
