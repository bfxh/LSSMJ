//! `load_png_under` 包根约束测试：`..`、绝对路径、目录、符号链接、缺失根/文件。

mod support;

use std::path::Path;

use lssmj_assets::{AssetError, ImageAsset, ImageLimits, TextureId, TextureLibrary, TextureLimits};

const PIXELS: [u8; 4] = [7, 8, 9, 255];

fn png_bytes() -> Vec<u8> {
    support::encode_rgba(1, 1, &PIXELS)
}

fn library() -> TextureLibrary {
    TextureLibrary::new()
}

#[test]
fn loads_nested_relative_file() {
    let temp = support::TempDir::new("path-ok");
    let root = temp.ensure_root();
    temp.write("root/sub/tex.png", &png_bytes());

    let mut textures = library();
    textures
        .load_png_under(&root, TextureId(1), "sub/tex.png")
        .expect("nested load");
    let image = textures.get(TextureId(1)).expect("texture");
    assert_eq!(image.rgba8, PIXELS);
}

#[test]
fn dot_components_are_allowed() {
    let temp = support::TempDir::new("path-dot");
    let root = temp.ensure_root();
    temp.write("root/sub/tex.png", &png_bytes());

    let mut textures = library();
    textures
        .load_png_under(&root, TextureId(2), "sub/./tex.png")
        .expect("dot component");
    assert!(textures.get(TextureId(2)).is_some());
}

#[test]
fn parent_components_are_rejected() {
    let temp = support::TempDir::new("path-parent");
    let root = temp.ensure_root();
    temp.write("outside.png", &png_bytes());
    temp.write("root/inside.png", &png_bytes());

    let mut textures = library();
    assert_eq!(
        textures
            .load_png_under(&root, TextureId(1), "../outside.png")
            .expect_err("escape"),
        AssetError::PathEscape
    );
    // 即使 `..` 之后仍可能留在根内，也保守拒绝。
    assert_eq!(
        textures
            .load_png_under(&root, TextureId(1), "sub/../inside.png")
            .expect_err("lexical dotdot"),
        AssetError::PathEscape
    );
    assert!(textures.is_empty());
}

#[test]
fn absolute_paths_are_rejected() {
    let temp = support::TempDir::new("path-abs");
    let root = temp.ensure_root();
    let outside = temp.write("outside.png", &png_bytes());

    let mut textures = library();
    assert_eq!(
        textures
            .load_png_under(&root, TextureId(1), &outside)
            .expect_err("absolute"),
        AssetError::AbsolutePath
    );
    assert_eq!(
        textures
            .load_png_under(&root, TextureId(1), Path::new(""))
            .expect_err("empty"),
        AssetError::EmptyPath
    );
}

#[cfg(windows)]
#[test]
fn windows_drive_relative_path_is_rejected() {
    let temp = support::TempDir::new("path-drive");
    let root = temp.ensure_root();

    let mut textures = library();
    assert_eq!(
        textures
            .load_png_under(&root, TextureId(1), "C:escape.png")
            .expect_err("drive relative"),
        AssetError::AbsolutePath
    );
}

#[test]
fn missing_root_is_rejected() {
    let temp = support::TempDir::new("path-noroot");
    let missing_root = temp.root();
    assert!(!missing_root.exists());

    let mut textures = library();
    assert_eq!(
        textures
            .load_png_under(&missing_root, TextureId(1), "tex.png")
            .expect_err("root missing"),
        AssetError::RootUnavailable
    );
}

#[test]
fn root_must_be_directory() {
    let temp = support::TempDir::new("path-rootfile");
    let root_file = temp.write("not-a-dir", b"x");

    let mut textures = library();
    assert_eq!(
        textures
            .load_png_under(&root_file, TextureId(1), "tex.png")
            .expect_err("root is file"),
        AssetError::RootUnavailable
    );
}

#[test]
fn missing_file_is_rejected() {
    let temp = support::TempDir::new("path-nofile");
    let root = temp.ensure_root();

    let mut textures = library();
    assert_eq!(
        textures
            .load_png_under(&root, TextureId(1), "missing.png")
            .expect_err("missing file"),
        AssetError::FileNotFound
    );
}

#[test]
fn directory_target_is_rejected() {
    let temp = support::TempDir::new("path-dir");
    let root = temp.ensure_root();
    std::fs::create_dir_all(root.join("textures")).expect("mkdir");

    let mut textures = library();
    assert_eq!(
        textures
            .load_png_under(&root, TextureId(1), "textures")
            .expect_err("directory"),
        AssetError::NotRegularFile
    );
}

#[test]
fn file_over_size_cap_is_rejected() {
    let temp = support::TempDir::new("path-large");
    let root = temp.ensure_root();
    let png = png_bytes();
    assert!(png.len() > 16);
    temp.write("root/tex.png", &png);

    let mut textures =
        TextureLibrary::with_limits(TextureLimits::new(64, 16, ImageLimits::default()));
    let error = textures
        .load_png_under(&root, TextureId(1), "tex.png")
        .expect_err("file cap");
    assert!(
        matches!(error, AssetError::FileTooLarge { max: 16, .. }),
        "got {error:?}"
    );
}

#[test]
fn direct_load_png_accepts_absolute_path() {
    let temp = support::TempDir::new("path-direct");
    let file = temp.write("direct/tex.png", &png_bytes());

    let mut textures = library();
    textures.load_png(TextureId(9), &file).expect("direct load");
    assert_eq!(textures.get(TextureId(9)).expect("loaded").rgba8, PIXELS);
}

#[test]
fn direct_load_png_rejects_directory() {
    let temp = support::TempDir::new("path-direct-dir");
    let dir = temp.base().join("assets");
    std::fs::create_dir_all(&dir).expect("mkdir");

    let mut textures = library();
    assert_eq!(
        textures
            .load_png(TextureId(1), &dir)
            .expect_err("directory"),
        AssetError::NotRegularFile
    );
}

#[cfg(unix)]
#[test]
fn symlink_escape_is_rejected() {
    use std::os::unix::fs::symlink;

    let temp = support::TempDir::new("path-symlink");
    let root = temp.ensure_root();
    let outside = temp.write("outside.png", &png_bytes());
    symlink(&outside, root.join("link.png")).expect("symlink");

    let mut textures = library();
    assert_eq!(
        textures
            .load_png_under(&root, TextureId(1), "link.png")
            .expect_err("symlink escape"),
        AssetError::PathEscape
    );
    assert!(textures.is_empty());
}

#[cfg(unix)]
#[test]
fn symlink_inside_root_is_allowed() {
    use std::os::unix::fs::symlink;

    let temp = support::TempDir::new("path-symlink-ok");
    let root = temp.ensure_root();
    temp.write("root/real.png", &png_bytes());
    symlink(root.join("real.png"), root.join("alias.png")).expect("symlink");

    let mut textures = library();
    textures
        .load_png_under(&root, TextureId(3), "alias.png")
        .expect("inside symlink");
    assert_eq!(textures.get(TextureId(3)).expect("loaded").rgba8, PIXELS);
}

#[test]
fn resolve_under_root_returns_canonical_inside_path() {
    let temp = support::TempDir::new("path-resolve");
    let root = temp.ensure_root();
    let file = temp.write("root/sub/tex.png", &png_bytes());

    let resolved = lssmj_assets::resolve_under_root(&root, Path::new("sub/tex.png")).expect("ok");
    assert!(resolved.starts_with(std::fs::canonicalize(&root).unwrap()));
    assert_eq!(
        resolved,
        std::fs::canonicalize(file).expect("canonical file")
    );
    assert_eq!(
        ImageAsset::from_png(&std::fs::read(&resolved).unwrap())
            .expect("decode")
            .rgba8,
        PIXELS
    );
}
