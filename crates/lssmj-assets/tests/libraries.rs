//! 纹理库/材质库/组合资产库：容量、字节上限、重复、移除与 Debug 有界性。

mod support;

use lssmj_assets::{
    AssetError, AssetLibrary, ImageAsset, ImageLimits, MaterialSpec, TextureId, TextureLibrary,
    TextureLimits,
};

fn rgba_1x1(value: u8) -> ImageAsset {
    ImageAsset::new_rgba(1, 1, vec![value, value, value, 255]).expect("1x1")
}

fn rgba_2x2() -> ImageAsset {
    ImageAsset::new_rgba(2, 2, vec![3u8; 16]).expect("2x2")
}

#[test]
fn texture_insert_get_len_and_bytes() {
    let mut textures = TextureLibrary::new();
    assert!(textures.is_empty());
    assert_eq!(textures.bytes(), 0);

    textures.insert(TextureId(1), rgba_1x1(10)).expect("insert");
    textures.insert(TextureId(2), rgba_2x2()).expect("insert");
    assert_eq!(textures.len(), 2);
    assert!(!textures.is_empty());
    assert_eq!(textures.bytes(), 4 + 16);
    assert_eq!(textures.get(TextureId(1)).expect("1x1").width, 1);
    assert_eq!(textures.get(TextureId(2)).expect("2x2").height, 2);
    assert!(textures.get(TextureId(3)).is_none());
}

#[test]
fn duplicate_texture_insert_is_rejected_without_overwrite() {
    let mut textures = TextureLibrary::new();
    let original = rgba_1x1(10);
    textures
        .insert(TextureId(1), original.clone())
        .expect("first");
    let before = textures.bytes();

    assert_eq!(
        textures
            .insert(TextureId(1), rgba_2x2())
            .expect_err("duplicate"),
        AssetError::TextureExists(TextureId(1))
    );
    assert_eq!(textures.len(), 1);
    assert_eq!(textures.bytes(), before);
    assert_eq!(textures.get(TextureId(1)), Some(&original));
}

#[test]
fn texture_capacity_limit() {
    let mut textures = TextureLibrary::with_limits(TextureLimits::new(
        1,
        TextureLimits::DEFAULT_MAX_TOTAL_BYTES,
        ImageLimits::default(),
    ));
    textures.insert(TextureId(1), rgba_1x1(1)).expect("first");

    assert_eq!(
        textures
            .insert(TextureId(2), rgba_1x1(2))
            .expect_err("full"),
        AssetError::TextureCountLimit { max: 1 }
    );
    // 重复 ID 优先报“已存在”，与容量无关。
    assert_eq!(
        textures
            .insert(TextureId(1), rgba_1x1(3))
            .expect_err("dup at capacity"),
        AssetError::TextureExists(TextureId(1))
    );
}

#[test]
fn texture_byte_limit() {
    let mut textures =
        TextureLibrary::with_limits(TextureLimits::new(64, 20, ImageLimits::default()));
    textures.insert(TextureId(1), rgba_1x1(1)).expect("4 bytes");
    textures
        .insert(TextureId(2), rgba_2x2())
        .expect("total exactly 20");

    assert_eq!(
        textures
            .insert(TextureId(3), rgba_1x1(2))
            .expect_err("over byte cap"),
        AssetError::TextureByteLimit { bytes: 24, max: 20 }
    );
    assert_eq!(textures.len(), 2);
    assert_eq!(textures.bytes(), 20);
}

#[test]
fn texture_remove_updates_bytes_and_allows_reinsert() {
    let mut textures = TextureLibrary::new();
    textures.insert(TextureId(1), rgba_1x1(1)).expect("a");
    textures.insert(TextureId(2), rgba_2x2()).expect("b");

    let removed = textures.remove(TextureId(2)).expect("removed");
    assert_eq!(removed.rgba8.len(), 16);
    assert_eq!(textures.bytes(), 4);
    assert_eq!(textures.len(), 1);
    assert!(textures.remove(TextureId(2)).is_none());

    textures
        .insert(TextureId(2), rgba_2x2())
        .expect("reinsert after remove");
    assert_eq!(textures.bytes(), 20);
}

#[test]
fn inconsistent_public_image_is_rejected_on_insert() {
    let mut textures = TextureLibrary::new();
    let malformed = ImageAsset {
        width: 2,
        height: 2,
        rgba8: vec![0; 4],
    };
    assert_eq!(
        textures
            .insert(TextureId(1), malformed)
            .expect_err("inconsistent"),
        AssetError::LengthMismatch {
            expected: 16,
            actual: 4
        }
    );
    assert!(textures.is_empty());
}

#[test]
fn asset_library_defaults_are_empty_and_valid() {
    let assets = AssetLibrary::new();
    assert!(assets.textures.is_empty());
    assert!(assets.materials.is_empty());
    assert_eq!(assets.textures.bytes(), 0);
    assets.validate().expect("empty library valid");

    assert_eq!(
        assets.materials.default_material(),
        &MaterialSpec::default()
    );
    assets
        .materials
        .default_material()
        .validate()
        .expect("default material valid");
}

#[test]
fn asset_library_load_png_closes_material_reference() {
    let temp = support::TempDir::new("lib-compose");
    let file = temp.write("tex.png", &support::encode_rgba(1, 1, &[255, 128, 0, 255]));

    let mut assets = AssetLibrary::new();
    assets
        .materials
        .insert(
            100,
            MaterialSpec {
                base_color_texture: Some(TextureId(1)),
                ..MaterialSpec::default()
            },
        )
        .expect("material first");
    assert!(assets.validate().is_err(), "texture not loaded yet");

    assets.load_png(TextureId(1), &file).expect("load png");
    assets.validate().expect("reference resolved");
    assert_eq!(
        assets.textures.get(TextureId(1)).expect("texture").rgba8,
        vec![255, 128, 0, 255]
    );
    assert_eq!(assets.textures.bytes(), 4);
}

#[test]
fn asset_library_load_png_under_enforces_root() {
    let temp = support::TempDir::new("lib-under");
    let root = temp.ensure_root();
    temp.write("root/tex.png", &support::encode_rgba(1, 1, &[1, 2, 3, 255]));

    let mut assets = AssetLibrary::new();
    assets
        .load_png_under(&root, TextureId(4), "tex.png")
        .expect("load under root");
    assets
        .materials
        .insert(
            5,
            MaterialSpec {
                base_color_texture: Some(TextureId(4)),
                ..MaterialSpec::default()
            },
        )
        .expect("material");
    assets.validate().expect("valid");

    assert_eq!(
        assets
            .load_png_under(&root, TextureId(6), "../escape.png")
            .expect_err("escape"),
        AssetError::PathEscape
    );
}

#[test]
fn debug_output_does_not_print_pixels() {
    let mut assets = AssetLibrary::new();
    let image = ImageAsset::new_rgba(16, 16, vec![0xAB; 16 * 16 * 4]).expect("16x16");
    assets.textures.insert(TextureId(1), image).expect("insert");
    assets
        .materials
        .insert(
            9,
            MaterialSpec {
                base_color_texture: Some(TextureId(1)),
                ..MaterialSpec::default()
            },
        )
        .expect("material");

    let texture_debug = format!("{:?}", assets.textures);
    assert!(texture_debug.contains("width: 16"), "dims shown");
    assert!(!texture_debug.contains("rgba8"), "pixel field hidden");
    assert!(
        texture_debug.len() < 512,
        "debug must stay bounded, got {} bytes",
        texture_debug.len()
    );

    let library_debug = format!("{assets:?}");
    assert!(!library_debug.contains("rgba8"));
    assert!(library_debug.len() < 1024);
}
