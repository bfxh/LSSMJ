//! PNG → RGBA8 解码测试：合法编码 roundtrip、透明、尺寸/字节上限、损坏输入。

mod support;

use lssmj_assets::{AssetError, ImageAsset, ImageLimits};

#[test]
fn rgba_roundtrip_preserves_pixels_and_debug_hides_pixels() {
    let pixels = vec![
        255, 0, 0, 255, // 不透明红
        0, 255, 0, 128, // 半透明绿
        0, 0, 255, 0, // 全透明蓝
        10, 20, 30, 64,
    ];
    let png = support::encode_rgba(2, 2, &pixels);
    let image = ImageAsset::from_png(&png).expect("decode rgba");

    assert_eq!(image.width, 2);
    assert_eq!(image.height, 2);
    assert_eq!(image.rgba8, pixels);
    assert_eq!(image.byte_len(), 16);
    assert_eq!(image.pixel_count(), 4);

    let debug = format!("{image:?}");
    assert_eq!(debug, "ImageAsset { width: 2, height: 2 }");
    assert!(!debug.contains("rgba8"));
}

#[test]
fn rgb_input_gets_opaque_alpha() {
    let png = support::encode_rgb(2, 1, &[10, 20, 30, 40, 50, 60]);
    let image = ImageAsset::from_png(&png).expect("decode rgb");
    assert_eq!(image.rgba8, vec![10, 20, 30, 255, 40, 50, 60, 255]);
}

#[test]
fn grayscale_input_replicates_luma() {
    let png = support::encode_gray(2, 1, &[0, 200]);
    let image = ImageAsset::from_png(&png).expect("decode gray");
    assert_eq!(image.rgba8, vec![0, 0, 0, 255, 200, 200, 200, 255]);
}

#[test]
fn grayscale_alpha_is_preserved() {
    let png = support::encode_png(
        2,
        1,
        png::ColorType::GrayscaleAlpha,
        png::BitDepth::Eight,
        &[100, 10, 200, 220],
    );
    let image = ImageAsset::from_png(&png).expect("decode gray alpha");
    assert_eq!(image.rgba8, vec![100, 100, 100, 10, 200, 200, 200, 220]);
}

#[test]
fn one_bit_grayscale_expands_to_eight_bit() {
    // 位序 MSB 优先：1 0 1 0 1 0 1 0
    let png = support::encode_png(
        8,
        1,
        png::ColorType::Grayscale,
        png::BitDepth::One,
        &[0b1010_1010],
    );
    let image = ImageAsset::from_png(&png).expect("decode 1-bit gray");
    let expected: Vec<u8> = [255u8, 0, 255, 0, 255, 0, 255, 0]
        .iter()
        .flat_map(|&luma| [luma, luma, luma, 255])
        .collect();
    assert_eq!(image.rgba8, expected);
}

#[test]
fn sixteen_bit_grayscale_strips_to_high_byte() {
    let png = support::encode_png(
        2,
        1,
        png::ColorType::Grayscale,
        png::BitDepth::Sixteen,
        &[0x12, 0x34, 0x56, 0x78],
    );
    let image = ImageAsset::from_png(&png).expect("decode 16-bit gray");
    assert_eq!(
        image.rgba8,
        vec![0x12, 0x12, 0x12, 255, 0x56, 0x56, 0x56, 255]
    );
}

#[test]
fn rgb_trns_becomes_alpha_zero() {
    // tRNS 按 PNG 规定写入 16 位大端样本；8 位图解码时取低字节比较。
    // 第一个像素 (255, 0, 0) 命中 tRNS，alpha=0；第二个不命中，alpha=255。
    let trns = [0x00, 0xFF, 0x00, 0x00, 0x00, 0x00];
    let png = support::encode_png_with_trns(
        2,
        1,
        png::ColorType::Rgb,
        png::BitDepth::Eight,
        &[255, 0, 0, 0, 255, 0],
        Some(&trns),
    );
    let image = ImageAsset::from_png(&png).expect("decode rgb trns");
    assert_eq!(image.rgba8, vec![255, 0, 0, 0, 0, 255, 0, 255]);
}

#[test]
fn interlaced_png_is_decoded() {
    // 1x1 的 Adam7 布局与普通布局相同（仅 pass 1 有一个像素），
    // 因此把 IHDR 的 interlace 标志改为 1 即可得到合法的交织 PNG。
    let mut png = support::encode_rgba(1, 1, &[12, 34, 56, 78]);
    support::patch_ihdr(&mut png, |ihdr| {
        assert_eq!(ihdr[12], 0, "原始 interlace 必须是 0");
        ihdr[12] = 1;
    });
    let image = ImageAsset::from_png(&png).expect("decode interlaced");
    assert_eq!(image.rgba8, vec![12, 34, 56, 78]);
}

#[test]
fn truncated_png_is_rejected() {
    let pixels = vec![1u8; 4 * 4 * 4];
    let png = support::encode_rgba(4, 4, &pixels);
    let truncated = &png[..png.len() / 2];
    assert!(ImageAsset::from_png(truncated).is_err());

    let header_only = &png[..16];
    assert!(ImageAsset::from_png(header_only).is_err());
}

#[test]
fn bad_chunk_crc_is_rejected() {
    let mut png = support::encode_rgba(2, 2, &[9u8; 16]);
    support::corrupt_chunk_crc(&mut png, b"IDAT");
    let error = ImageAsset::from_png(&png).expect_err("crc must fail");
    assert!(matches!(error, AssetError::PngFormat(_)), "got {error:?}");

    let mut header_corrupt = support::encode_rgba(2, 2, &[9u8; 16]);
    support::corrupt_chunk_crc(&mut header_corrupt, b"IHDR");
    assert!(ImageAsset::from_png(&header_corrupt).is_err());
}

#[test]
fn dimension_limit_is_rejected_before_allocation() {
    let png = support::encode_rgba(2, 2, &[1u8; 16]);
    let limits = ImageLimits::new(1, 1, ImageLimits::DEFAULT_MAX_BYTES);
    let error = ImageAsset::from_png_with_limits(&png, &limits).expect_err("width limit");
    assert_eq!(
        error,
        AssetError::DimensionLimit {
            width: 2,
            height: 2,
            max_width: 1,
            max_height: 1,
        }
    );

    let limits = ImageLimits::new(4, 1, ImageLimits::DEFAULT_MAX_BYTES);
    let error = ImageAsset::from_png_with_limits(&png, &limits).expect_err("height limit");
    assert!(matches!(error, AssetError::DimensionLimit { .. }));
}

#[test]
fn byte_limit_is_rejected() {
    let png = support::encode_rgba(2, 2, &[1u8; 16]);
    let limits = ImageLimits::new(4, 4, 15);
    let error = ImageAsset::from_png_with_limits(&png, &limits).expect_err("byte limit");
    assert_eq!(error, AssetError::ByteLimit { bytes: 16, max: 15 });

    let zero_budget = ImageLimits::new(4, 4, 0);
    assert!(matches!(
        ImageAsset::from_png_with_limits(&png, &zero_budget),
        Err(AssetError::ByteLimit { max: 0, .. })
    ));
}

#[test]
fn garbage_and_empty_input_are_rejected() {
    assert!(ImageAsset::from_png(&[]).is_err());
    assert!(ImageAsset::from_png(b"not a png at all").is_err());
    let error = ImageAsset::from_png(&[]).expect_err("empty");
    assert!(matches!(error, AssetError::PngFormat(_)));
}

#[test]
fn palette_color_type_without_plte_is_rejected() {
    // 把合法 RGB 的 IHDR 颜色类型改成 Indexed(3)，删除 PLTE 后解码必须失败。
    let mut png = support::encode_rgb(1, 1, &[1, 2, 3]);
    support::patch_ihdr(&mut png, |ihdr| {
        assert_eq!(ihdr[9], 2, "原始颜色类型必须是 RGB");
        ihdr[9] = 3;
    });
    assert!(ImageAsset::from_png(&png).is_err());
}

#[test]
fn zero_dimension_ihdr_is_rejected() {
    let mut png = support::encode_rgba(1, 1, &[1, 2, 3, 4]);
    support::patch_ihdr(&mut png, |ihdr| {
        ihdr[0..4].copy_from_slice(&0u32.to_be_bytes());
    });
    let error = ImageAsset::from_png(&png).expect_err("zero width");
    assert!(
        matches!(
            error,
            AssetError::InvalidDimensions { width: 0, .. } | AssetError::PngFormat(_)
        ),
        "got {error:?}"
    );
}

#[test]
fn new_rgba_validates_geometry() {
    let image = ImageAsset::new_rgba(1, 1, vec![1, 2, 3, 4]).expect("1x1");
    assert_eq!(image.byte_len(), 4);

    assert_eq!(
        ImageAsset::new_rgba(0, 1, vec![]).expect_err("zero width"),
        AssetError::InvalidDimensions {
            width: 0,
            height: 1
        }
    );
    assert_eq!(
        ImageAsset::new_rgba(2, 2, vec![0; 15]).expect_err("short buffer"),
        AssetError::LengthMismatch {
            expected: 16,
            actual: 15
        }
    );
    assert_eq!(
        ImageAsset::new_rgba(2, 2, vec![0; 17]).expect_err("long buffer"),
        AssetError::LengthMismatch {
            expected: 16,
            actual: 17
        }
    );
    assert_eq!(
        ImageAsset::new_rgba(u32::MAX, u32::MAX, Vec::new()).expect_err("overflow"),
        AssetError::Overflow
    );
}

#[test]
fn default_image_limits_match_documented_values() {
    let limits = ImageLimits::default();
    assert_eq!(limits.max_width, 4096);
    assert_eq!(limits.max_height, 4096);
    assert_eq!(limits.max_bytes, 64 * 1024 * 1024);
    assert_eq!(limits.max_width, ImageLimits::DEFAULT_MAX_WIDTH);
    assert_eq!(limits.max_height, ImageLimits::DEFAULT_MAX_HEIGHT);
    assert_eq!(limits.max_bytes, ImageLimits::DEFAULT_MAX_BYTES);
}
