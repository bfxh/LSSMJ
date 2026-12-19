//! Headless tests for the Unicode font layer: shaping, atlas caching, wrapping,
//! rich text and the textured glyph canvas layer.
//!
//! Tests that need a real font load a system CJK font (none is bundled with the
//! crate) and return early with an explicit message when no candidate file is
//! available, so the suite still passes on machines without those fonts.

use lssmj_ui::unicode::{DEFAULT_RICH_BASE_PX, FontError, FontFace};
use lssmj_ui::{GlyphVertex, RichText, TextStyle, Theme, Ui, UiCanvas, UiInput, UiVertex};

/// System fonts tried in order; the first one that parses is used.
const FONT_CANDIDATES: &[&str] = &[
    "C:/Windows/Fonts/simhei.ttf",
    "C:/Windows/Fonts/NotoSansSC-VF.ttf",
    "C:/Windows/Fonts/msyh.ttc",
    "/usr/share/fonts/opentype/noto/NotoSansCJK-Regular.ttc",
    "/usr/share/fonts/truetype/wqy/wqy-zenhei.ttc",
    "/System/Library/Fonts/PingFang.ttc",
];

fn test_font_bytes() -> Option<Vec<u8>> {
    for path in FONT_CANDIDATES {
        if let Ok(bytes) = std::fs::read(path)
            && FontFace::from_bytes(bytes.clone(), 0).is_ok()
        {
            return Some(bytes);
        }
    }
    None
}

fn test_font_with_page(page: u32) -> Option<FontFace> {
    let Some(bytes) = test_font_bytes() else {
        eprintln!("skipping Unicode font test: no usable system CJK font found");
        return None;
    };
    match FontFace::from_bytes_with_page_size(bytes, 0, page) {
        Ok(font) => Some(font),
        Err(error) => {
            eprintln!("skipping Unicode font test: font rejected ({error})");
            None
        }
    }
}

fn test_font() -> Option<FontFace> {
    test_font_with_page(1024)
}

fn approx(a: f32, b: f32, tolerance: f32) -> bool {
    (a - b).abs() <= tolerance
}

/// Bounding boxes `[min_x, min_y, max_x, max_y]` of the glyph quads (every six
/// consecutive vertices form two triangles of one axis-aligned quad).
fn glyph_quad_bounds(vertices: &[GlyphVertex]) -> Vec<[f32; 4]> {
    assert_eq!(vertices.len() % 6, 0, "glyph vertices come in quads");
    vertices
        .as_chunks::<6>()
        .0
        .iter()
        .map(|quad| {
            let mut b = [
                f32::INFINITY,
                f32::INFINITY,
                f32::NEG_INFINITY,
                f32::NEG_INFINITY,
            ];
            for vertex in quad {
                b[0] = b[0].min(vertex.pos[0]);
                b[1] = b[1].min(vertex.pos[1]);
                b[2] = b[2].max(vertex.pos[0]);
                b[3] = b[3].max(vertex.pos[1]);
            }
            b
        })
        .collect()
}

/// Bounding boxes `[min_x, min_y, max_x, max_y]` of flat rect quads.
fn rect_quad_bounds(vertices: &[UiVertex]) -> Vec<[f32; 4]> {
    assert_eq!(vertices.len() % 6, 0, "flat vertices come in quads");
    vertices
        .as_chunks::<6>()
        .0
        .iter()
        .map(|quad| {
            let mut b = [
                f32::INFINITY,
                f32::INFINITY,
                f32::NEG_INFINITY,
                f32::NEG_INFINITY,
            ];
            for vertex in quad {
                b[0] = b[0].min(vertex.pos[0]);
                b[1] = b[1].min(vertex.pos[1]);
                b[2] = b[2].max(vertex.pos[0]);
                b[3] = b[3].max(vertex.pos[1]);
            }
            b
        })
        .collect()
}

// ---------------------------------------------------------------------------
// 1. FontFace: construction, shaping, caching
// ---------------------------------------------------------------------------

#[test]
fn bad_fonts_and_invalid_arguments_are_rejected_without_panics() {
    assert_eq!(
        FontFace::from_bytes(Vec::new(), 0).unwrap_err(),
        FontError::EmptyFontData
    );
    let error = FontFace::from_bytes(b"definitely not a font".to_vec(), 3).unwrap_err();
    assert!(
        matches!(error, FontError::InvalidFont { face_index: 3, .. }),
        "{error:?}"
    );
    assert!(!error.to_string().is_empty());
    assert_eq!(
        FontFace::from_bytes_with_page_size(b"x".to_vec(), 0, 500).unwrap_err(),
        FontError::InvalidPageSize(500)
    );
    let huge = vec![0u8; lssmj_ui::unicode::font::MAX_FONT_BYTES + 1];
    assert!(matches!(
        FontFace::from_bytes(huge, 0).unwrap_err(),
        FontError::FontTooLarge { .. }
    ));

    let Some(bytes) = test_font_bytes() else {
        eprintln!("skipping bad-font checks that need a valid font");
        return;
    };
    // Truncated font bytes are rejected, not panicked on.
    let truncated = bytes[..bytes.len().min(1024)].to_vec();
    assert!(matches!(
        FontFace::from_bytes(truncated, 0).unwrap_err(),
        FontError::InvalidFont { .. }
    ));
    // Face index outside the collection.
    let error = FontFace::from_bytes(bytes.clone(), 99).unwrap_err();
    assert!(
        matches!(error, FontError::InvalidFont { face_index: 99, .. }),
        "{error:?}"
    );

    let mut font = FontFace::from_bytes(bytes, 0).expect("valid font");
    assert!(font.page_size() == 1024);
    assert!(font.cache_capacity() > 0);
    assert_eq!(font.glyph_cache_len(), 0);
    assert_eq!(font.atlas_version(), 0);
    assert!(font.glyph_count() > 0);

    // Invalid pixel sizes never panic and never touch the atlas.
    for px in [0.0, -12.0, f32::NAN, f32::INFINITY] {
        assert!(matches!(
            font.shape_line("abc", px).unwrap_err(),
            FontError::InvalidPx(_)
        ));
        assert!(matches!(
            font.ensure_glyph(1, px).unwrap_err(),
            FontError::InvalidPx(_)
        ));
        assert!(font.glyph_slot(1, px).is_none());
        assert!(matches!(
            font.layout_wrapped("abc", 100.0, px).unwrap_err(),
            FontError::InvalidPx(_)
        ));
    }
    assert_eq!(font.atlas_version(), 0);
    assert_eq!(font.glyph_cache_len(), 0);

    // Invalid wrap widths.
    for width in [0.0, -5.0, f32::NAN] {
        assert!(matches!(
            font.layout_wrapped("abc", width, 16.0).unwrap_err(),
            FontError::InvalidMaxWidth(_)
        ));
        assert!(matches!(
            font.measure_wrapped("abc", width, 16.0).unwrap_err(),
            FontError::InvalidMaxWidth(_)
        ));
    }
    // Empty text shapes to an empty line without rasterizing anything.
    let empty = font.shape_line("", 20.0).expect("empty line shapes");
    assert!(empty.glyphs.is_empty());
    assert_eq!(empty.width, 0.0);
    assert!(approx(empty.line_height, 25.0, 1e-4));
    assert!(approx(
        empty.ascent + empty.descent,
        empty.line_height,
        1e-4
    ));
    assert_eq!(font.atlas_version(), 0);
    assert!(font.layout_wrapped("", 100.0, 20.0).unwrap().is_empty());
    assert_eq!(font.measure_wrapped("", 100.0, 20.0).unwrap(), [0.0, 0.0]);
}

#[test]
fn malformed_font_bytes_never_panic() {
    // Deterministic garbage is rejected without panicking.
    for len in [0usize, 1, 4, 12, 100, 4096] {
        let garbage: Vec<u8> = (0..len).map(|i| (i * 37 + 11) as u8).collect();
        assert!(FontFace::from_bytes(garbage, 0).is_err());
    }
    let Some(bytes) = test_font_bytes() else {
        eprintln!("skipping font corruption checks: no usable system CJK font found");
        return;
    };
    // Truncations of a real font at many lengths return Ok or Err, never panic.
    for len in [
        12usize,
        64,
        256,
        1024,
        4096,
        16384,
        65536,
        bytes.len() / 2,
        bytes.len() - 1,
    ] {
        let len = len.min(bytes.len());
        let _ = FontFace::from_bytes(bytes[..len].to_vec(), 0);
        let _ = FontFace::from_bytes_with_page_size(bytes[..len].to_vec(), 0, 64);
    }
    // Corrupting header/table-directory bytes must not panic; a font that still
    // parses is safe to shape with.
    for offset in [0usize, 4, 12, 32, 64, 256, 512] {
        if offset >= bytes.len() {
            continue;
        }
        let mut corrupted = bytes.clone();
        corrupted[offset] ^= 0xA5;
        if let Ok(mut font) = FontFace::from_bytes(corrupted, 0) {
            let _ = font.shape_line("A你", 20.0);
            let _ = font.shape_line("Hello 世界", 12.0);
            let _ = font.layout_wrapped("Hello 世界，你好", 60.0, 16.0);
            let _ = font.measure_wrapped("Hello 世界，你好", 60.0, 16.0);
        }
    }
}

#[test]
fn shapes_latin_and_chinese_with_positive_advances_and_atlas_coverage() {
    let Some(mut font) = test_font() else {
        return;
    };
    let atlas0 = font.glyph_atlas().version;
    assert_eq!(
        (atlas0, font.glyph_atlas().width, font.glyph_atlas().height),
        (0, 1024, 1024)
    );
    assert_eq!(
        font.glyph_atlas().pixels.len(),
        1024 * 1024,
        "atlas holds width * height R8 bytes"
    );
    assert!(font.glyph_atlas().pixels.iter().all(|&value| value == 0));

    let latin = font.shape_line("Latin", 24.0).expect("shapes Latin");
    assert_eq!(latin.glyphs.len(), 5);
    assert_eq!(
        latin.missing_glyphs, 0,
        "Latin must be covered by the test font"
    );
    assert!(latin.width > 0.0);
    assert!(approx(
        latin.width,
        latin.glyphs.iter().map(|g| g.x_advance).sum::<f32>(),
        1e-3
    ));
    assert!(
        approx(latin.line_height, 30.0, 1e-4),
        "{}",
        latin.line_height
    );
    assert!(approx(
        latin.ascent + latin.descent,
        latin.line_height,
        1e-4
    ));
    assert!(latin.ascent > 0.0 && latin.descent > 0.0);

    let version_after_latin = font.glyph_atlas().version;
    assert!(
        version_after_latin > atlas0,
        "rasterizing Latin glyphs bumps the atlas version"
    );
    let cache_after_latin = font.glyph_cache_len();
    assert_eq!(cache_after_latin, 5);

    let chinese = font
        .shape_line("你好，晶体！", 24.0)
        .expect("shapes Chinese");
    assert_eq!(chinese.glyphs.len(), 6);
    assert_eq!(
        chinese.missing_glyphs, 0,
        "test font must cover the sample CJK string"
    );
    assert!(chinese.width > 0.0);
    assert!(approx(
        chinese.width,
        chinese.glyphs.iter().map(|g| g.x_advance).sum::<f32>(),
        1e-3
    ));
    assert!(approx(chinese.line_height, 30.0, 1e-4));
    let mut unique_ids: Vec<u16> = chinese.glyphs.iter().map(|g| g.glyph_id).collect();
    unique_ids.sort_unstable();
    unique_ids.dedup();
    assert_eq!(
        unique_ids.len(),
        6,
        "all six Chinese sample glyphs are distinct"
    );
    assert!(unique_ids.iter().all(|&id| id != 0));

    for glyph in latin.glyphs.iter().chain(chinese.glyphs.iter()) {
        assert!(glyph.glyph_id != 0);
        assert!(glyph.x_advance > 0.0, "{glyph:?}");
        assert!(glyph.size[0] > 0.0 && glyph.size[1] > 0.0, "{glyph:?}");
        let [u0, v0, u1, v1] = glyph.uv;
        for value in glyph.uv {
            assert!((0.0..=1.0).contains(&value), "uv out of range: {glyph:?}");
        }
        assert!(u1 > u0 && v1 > v0, "{glyph:?}");
        // The bitmap size matches the UV rectangle scaled back to the page.
        assert!(approx((u1 - u0) * 1024.0, glyph.size[0], 0.01));
        assert!(approx((v1 - v0) * 1024.0, glyph.size[1], 0.01));
        assert!(glyph.left.is_finite() && glyph.top.is_finite());
    }

    let atlas = font.glyph_atlas();
    assert!(atlas.version > version_after_latin);
    assert!(
        atlas.pixels.iter().any(|&value| value > 0),
        "rasterized glyphs write non-zero coverage"
    );
    assert_eq!(font.glyph_cache_len(), 5 + 6);
    // The font's line height helper agrees with shaped lines.
    assert!(approx(font.line_height(24.0).unwrap(), 30.0, 1e-4));
    assert_eq!(font.shape_line("", 24.0).unwrap().line_height, 30.0);
}

#[test]
fn repeated_shaping_reuses_the_cache_and_keeps_the_atlas_unchanged() {
    let Some(mut font) = test_font() else {
        return;
    };
    let first = font.shape_line("你好，晶体！", 24.0).unwrap();
    let latin = font.shape_line("Latin", 24.0).unwrap();
    let atlas = font.glyph_atlas();
    let pixels: Vec<u8> = atlas.pixels.to_vec();
    let version = atlas.version;
    let cache_len = font.glyph_cache_len();
    assert!(version > 0);

    let second = font.shape_line("你好，晶体！", 24.0).unwrap();
    let latin_again = font.shape_line("Latin", 24.0).unwrap();
    assert_eq!(first, second, "shaping the same input is deterministic");
    assert_eq!(latin, latin_again);
    assert_eq!(font.atlas_version(), version, "no re-rasterization");
    assert_eq!(font.glyph_cache_len(), cache_len, "cache does not grow");
    assert_eq!(font.glyph_atlas().pixels, pixels.as_slice());

    // ensure_glyph / rasterize_glyph hit the same cache entry.
    let glyph = first.glyphs[0];
    let slot = font.ensure_glyph(glyph.glyph_id, 24.0).unwrap();
    assert_eq!(slot.uv, glyph.uv);
    assert_eq!(slot.size, glyph.size);
    assert_eq!(font.rasterize_glyph(glyph.glyph_id, 24.0).unwrap(), slot);
    assert_eq!(font.glyph_slot(glyph.glyph_id, 24.0), Some(slot));
    assert_eq!(font.atlas_version(), version);
    assert_eq!(font.glyph_cache_len(), cache_len);

    // Another pixel size is a distinct cache entry and rasterizes the glyph
    // again, bumping the version.
    let small = font.shape_line("你好，晶体！", 16.0).unwrap();
    assert!(font.atlas_version() > version);
    assert_eq!(font.glyph_cache_len(), cache_len + 6);
    assert!(small.glyphs[0].uv != glyph.uv);
    assert!(approx(small.line_height, 20.0, 1e-4));

    // A blank glyph (space) is cached without touching the atlas.
    let before_space = font.atlas_version();
    let before_len = font.glyph_cache_len();
    let line_a = font.shape_line("x y", 24.0).unwrap();
    let line_b = font.shape_line("x y", 24.0).unwrap();
    assert_eq!(line_a, line_b);
    let space = line_a.glyphs[1];
    assert_eq!(space.size, [0.0, 0.0]);
    assert_eq!(space.uv, [0.0; 4]);
    assert!(space.x_advance > 0.0);
    let version_with_space = font.atlas_version();
    assert!(version_with_space > before_space, "x and y rasterize");
    assert_eq!(font.glyph_cache_len(), before_len + 3);
    assert_eq!(
        font.atlas_version(),
        version_with_space,
        "repeated shape with space does not grow"
    );
    assert_eq!(font.glyph_cache_len(), before_len + 3);
}

#[test]
fn shaping_is_deterministic_across_fresh_font_instances() {
    let Some(bytes) = test_font_bytes() else {
        eprintln!("skipping determinism test: no usable system CJK font found");
        return;
    };
    let mut a = FontFace::from_bytes(bytes.clone(), 0).unwrap();
    let mut b = FontFace::from_bytes(bytes, 0).unwrap();
    for (text, px) in [("你好，晶体！", 24.0), ("Mixed 中文 text, 123.", 18.0)] {
        let line_a = a.shape_line(text, px).unwrap();
        let line_b = b.shape_line(text, px).unwrap();
        assert_eq!(line_a, line_b, "same input, same shaped line");
        let wrapped_a = a.layout_wrapped(text, 70.0, px).unwrap();
        let wrapped_b = b.layout_wrapped(text, 70.0, px).unwrap();
        assert_eq!(wrapped_a, wrapped_b);
    }
    let atlas_a = a.glyph_atlas();
    let atlas_b = b.glyph_atlas();
    assert_eq!(atlas_a.version, atlas_b.version);
    assert_eq!(atlas_a.pixels, atlas_b.pixels);
}

// ---------------------------------------------------------------------------
// 2. FontFace: wrapping and measuring
// ---------------------------------------------------------------------------

#[test]
fn wraps_chinese_per_character_and_breaks_at_spaces_for_english() {
    let Some(mut font) = test_font() else {
        return;
    };
    // Chinese: greedy per-character wrapping.
    let full = font.shape_line("你好，晶体！", 24.0).unwrap();
    let max_width = full.width * 0.55;
    let wrapped = font
        .layout_wrapped("你好，晶体！", max_width, 24.0)
        .unwrap();
    assert!(wrapped.len() >= 2, "CJK text must wrap: {wrapped:?}");
    for line in &wrapped {
        assert!(!line.glyphs.is_empty());
        assert!(line.width > 0.0);
        assert!(
            line.width <= max_width + 1e-3,
            "line too wide: {}",
            line.width
        );
        assert!(approx(line.line_height, 30.0, 1e-4));
        assert_eq!(line.missing_glyphs, 0);
    }
    let glyph_total: usize = wrapped.iter().map(|line| line.glyphs.len()).sum();
    assert_eq!(
        glyph_total,
        full.glyphs.len(),
        "no glyph lost or duplicated"
    );
    let measured = font
        .measure_wrapped("你好，晶体！", max_width, 24.0)
        .unwrap();
    let widest = wrapped.iter().map(|l| l.width).fold(0.0, f32::max);
    assert!(approx(measured[0], widest, 1e-3), "{measured:?}");
    assert!(approx(measured[1], wrapped.len() as f32 * 30.0, 1e-3));

    // English: a single line when wide enough, greedy words when narrow.
    let text = "the quick brown fox jumps over the lazy dog";
    let one_line = font.layout_wrapped(text, 10_000.0, 16.0).unwrap();
    assert_eq!(one_line.len(), 1);
    let single = font.shape_line(text, 16.0).unwrap();
    assert!(approx(one_line[0].width, single.width, 1e-3));
    let narrow = font.layout_wrapped(text, 100.0, 16.0).unwrap();
    assert!(narrow.len() >= 3, "{narrow:?}");
    for line in &narrow {
        assert!(!line.glyphs.is_empty());
        assert!(line.width <= 100.0 + 1e-3, "line too wide: {}", line.width);
    }
    let narrow_total: usize = narrow.iter().map(|line| line.glyphs.len()).sum();
    // Spaces at line breaks are dropped, every other glyph is kept.
    assert!(
        narrow_total < single.glyphs.len(),
        "spaces at breaks are dropped"
    );
    assert!(
        narrow_total + 8 >= single.glyphs.len(),
        "at most the eight spaces can be dropped: {narrow_total} vs {}",
        single.glyphs.len()
    );
    let measured_en = font.measure_wrapped(text, 100.0, 16.0).unwrap();
    assert!(approx(measured_en[1], narrow.len() as f32 * 20.0, 1e-3));
    assert!(approx(
        measured_en[0],
        narrow.iter().map(|l| l.width).fold(0.0, f32::max),
        1e-3
    ));

    // Preferred break after spaces: trailing spaces are dropped from the line
    // they would end and the next word starts a new line.
    let abc = font.shape_line("abc", 20.0).unwrap();
    let def = font.shape_line("def", 20.0).unwrap();
    let space_line = font.shape_line("a b", 20.0).unwrap();
    let space = space_line.glyphs[1].x_advance;
    let max = abc.width + space * 0.5 + 1.0;
    let broken = font.layout_wrapped("abc   def", max, 20.0).unwrap();
    assert_eq!(broken.len(), 2, "{broken:?}");
    assert!(
        approx(broken[0].width, abc.width, 1e-3),
        "trailing spaces dropped"
    );
    assert_eq!(broken[0].glyphs.len(), 3);
    assert!(approx(broken[1].width, def.width, 1e-3));
    assert_eq!(broken[1].glyphs.len(), 3);
    // The three spaces fit inside a wide line and stay between the words.
    let wide = font.layout_wrapped("abc   def", 10_000.0, 20.0).unwrap();
    assert_eq!(wide.len(), 1);
    assert!(approx(
        wide[0].width,
        abc.width + 3.0 * space + def.width,
        1e-2
    ));

    // Preferred break after punctuation.
    let head = font.shape_line("abc,", 20.0).unwrap();
    let tail = font.shape_line("def", 20.0).unwrap();
    let max = head.width + 0.5 * tail.glyphs[0].x_advance;
    let punct = font.layout_wrapped("abc,def", max, 20.0).unwrap();
    assert_eq!(punct.len(), 2, "break after ',' expected: {punct:?}");
    assert!(approx(punct[0].width, head.width, 1e-3));
    assert!(approx(punct[1].width, tail.width, 1e-3));

    // A long ASCII word wider than a line breaks per character.
    let long_word = "abcdefghij";
    let letter = font.shape_line("a", 20.0).unwrap().width;
    let word_max = letter * 2.5;
    let word_lines = font.layout_wrapped(long_word, word_max, 20.0).unwrap();
    assert!(word_lines.len() >= 4, "{word_lines:?}");
    for line in &word_lines {
        assert!(line.width <= word_max + 1e-3 || line.glyphs.len() == 1);
    }
    let word_total: usize = word_lines.iter().map(|l| l.glyphs.len()).sum();
    assert_eq!(word_total, 10);
}

#[test]
fn newlines_produce_empty_lines_and_measured_sizes_match() {
    let Some(mut font) = test_font() else {
        return;
    };
    let lines = font.layout_wrapped("a\n\nb", 10_000.0, 20.0).unwrap();
    assert_eq!(lines.len(), 3, "a, empty line, b");
    assert!(!lines[0].glyphs.is_empty());
    assert!(lines[1].glyphs.is_empty());
    assert_eq!(lines[1].width, 0.0);
    assert!(approx(lines[1].line_height, 25.0, 1e-4));
    assert_eq!(lines[1].ascent, lines[0].ascent);
    assert_eq!(lines[1].descent, lines[0].descent);
    assert!(!lines[2].glyphs.is_empty());
    let measured = font.measure_wrapped("a\n\nb", 10_000.0, 20.0).unwrap();
    assert!(approx(measured[1], 75.0, 1e-3), "{measured:?}");
    let expected_widest = lines[0].width.max(lines[1].width).max(lines[2].width);
    assert!(approx(measured[0], expected_widest, 1e-3));

    // Trailing newline yields a trailing empty line, like legacy wrapped text.
    let trailing = font.layout_wrapped("a\n", 10_000.0, 20.0).unwrap();
    assert_eq!(trailing.len(), 2);
    assert!(trailing[1].glyphs.is_empty());

    // A newline inside shape_line is laid out as a space, not as .notdef.
    let newline = font.shape_line("a\nb", 20.0).unwrap();
    let spaced = font.shape_line("a b", 20.0).unwrap();
    assert_eq!(newline.glyphs.len(), 3);
    assert_eq!(newline, spaced);
    assert_eq!(newline.missing_glyphs, 0);
}

// ---------------------------------------------------------------------------
// 3. FontFace: bounded cache and atlas errors
// ---------------------------------------------------------------------------

#[test]
fn atlas_full_glyph_too_large_and_cache_capacity_return_clear_errors() {
    // A tiny 64x64 page cannot hold two 40px CJK glyphs.
    let Some(mut small) = test_font_with_page(64) else {
        return;
    };
    let first = small
        .shape_line("你", 40.0)
        .expect("one 40px glyph fits a 64px page");
    assert_eq!(first.glyphs.len(), 1);
    let error = small.shape_line("你好", 40.0).unwrap_err();
    match &error {
        FontError::AtlasFull {
            page_size,
            glyph_size,
            ..
        } => {
            assert_eq!(*page_size, 64);
            assert!(glyph_size[0] > 0 && glyph_size[1] > 0);
        }
        other => panic!("expected AtlasFull, got {other:?}"),
    }
    assert!(error.to_string().contains("full"), "{error}");
    // Deterministic: retrying still fails, the cached glyph is still usable.
    assert!(matches!(
        small.layout_wrapped("你好", 1000.0, 40.0).unwrap_err(),
        FontError::AtlasFull { .. }
    ));
    assert_eq!(small.glyph_cache_len(), 1);
    assert!(small.glyph_slot(first.glyphs[0].glyph_id, 40.0).is_some());

    // A glyph whose bitmap exceeds the whole page is GlyphTooLarge.
    let error = small
        .ensure_glyph(first.glyphs[0].glyph_id, 400.0)
        .unwrap_err();
    assert!(
        matches!(error, FontError::GlyphTooLarge { .. }),
        "{error:?}"
    );
    assert!(error.to_string().contains("larger than"));
    // A new page size gives a fresh empty atlas with version 0.
    let mut wide = test_font_with_page(256).unwrap();
    assert_eq!(wide.glyph_atlas().width, 256);
    assert_eq!(wide.atlas_version(), 0);
    assert!(wide.shape_line("你好", 40.0).is_ok());

    // Cache capacity: at most one glyph slot; the second new glyph is rejected
    // without touching the atlas.
    let mut capped = test_font().unwrap();
    capped.set_cache_capacity(1);
    assert_eq!(capped.cache_capacity(), 1);
    let error = capped.shape_line("ab", 20.0).unwrap_err();
    assert_eq!(error, FontError::GlyphCacheFull { capacity: 1 });
    assert_eq!(capped.glyph_cache_len(), 1);
    let version = capped.atlas_version();
    // The cached glyph stays available and re-shaping a single-glyph text is
    // still deterministic and free of new entries.
    let cached = capped
        .shape_line("a", 20.0)
        .expect("the glyph cached before the limit is still served");
    assert_eq!(cached.glyphs.len(), 1);
    assert_eq!(
        capped
            .ensure_glyph(cached.glyphs[0].glyph_id, 20.0)
            .unwrap()
            .uv,
        cached.glyphs[0].uv
    );
    assert_eq!(capped.atlas_version(), version);
    assert_eq!(capped.glyph_cache_len(), 1);

    // Capacity is clamped to at least one entry.
    capped.set_cache_capacity(0);
    assert_eq!(capped.cache_capacity(), 1);
}

// ---------------------------------------------------------------------------
// 4. UiCanvas: textured glyph layer, atlas page and clipping
// ---------------------------------------------------------------------------

#[test]
fn unicode_text_emits_glyph_vertices_and_syncs_the_atlas_page() {
    let Some(mut font) = test_font() else {
        return;
    };
    let color = [0.9, 0.8, 0.7, 1.0];
    let mut canvas = UiCanvas::new(320, 160);
    let size = canvas
        .unicode_text(12.0, 18.0, 24.0, color, "你好", &mut font)
        .expect("draws Chinese");
    let expected = font.shape_line("你好", 24.0).unwrap();
    assert!(approx(size[0], expected.width, 1e-4));
    assert!(approx(size[1], 30.0, 1e-4));
    assert!(canvas.has_glyphs());
    assert!(!canvas.is_empty());
    assert!(
        canvas.vertices().is_empty(),
        "Unicode glyphs never touch the legacy flat vertex list"
    );
    assert_eq!(
        canvas.glyph_vertices().len(),
        2 * 6,
        "two triangles per glyph"
    );
    for vertex in canvas.glyph_vertices() {
        assert_eq!(vertex.color, color);
        assert!((0.0..=1.0).contains(&vertex.uv[0]) && (0.0..=1.0).contains(&vertex.uv[1]));
        assert!(vertex.pos[0] >= 0.0 && vertex.pos[0] <= 320.0);
        assert!(vertex.pos[1] >= 0.0 && vertex.pos[1] <= 160.0);
    }
    let quads = glyph_quad_bounds(canvas.glyph_vertices());
    assert_eq!(quads.len(), 2);
    for quad in &quads {
        assert!(quad[2] > quad[0] && quad[3] > quad[1]);
        assert!(quad[0] >= 12.0 - 1e-3, "{quad:?}");
        assert!(quad[1] >= 18.0 - 1e-3, "{quad:?}");
        assert!(quad[3] <= 18.0 + 30.0 + 1e-3, "{quad:?}");
    }
    // Glyph bitmaps sit on the baseline and move right by x_advance.
    let ascent = expected.ascent;
    let first = expected.glyphs[0];
    let second = expected.glyphs[1];
    assert!(approx(quads[0][1], 18.0 + ascent - first.top, 1e-3));
    assert!(approx(quads[0][0], 12.0 + first.left, 1e-3));
    assert!(approx(quads[0][2], 12.0 + first.left + first.size[0], 1e-3));
    assert!(approx(
        quads[1][0],
        12.0 + first.x_advance + second.left,
        1e-3
    ));

    let atlas = canvas
        .atlas_page()
        .expect("atlas page synced from font")
        .clone();
    assert_eq!(atlas.width, 1024);
    assert_eq!(atlas.height, 1024);
    assert_eq!(atlas.version, font.atlas_version());
    assert_eq!(atlas.r8, font.glyph_atlas().pixels);
    assert!(atlas.r8.iter().any(|&value| value > 0));

    // Legacy flat drawing still works alongside glyphs.
    canvas.rect([0.0, 0.0, 4.0, 4.0], [1.0; 4]);
    assert_eq!(canvas.vertices().len(), 6);
    assert_eq!(canvas.glyph_vertices().len(), 12);

    // Drawing more text updates the atlas snapshot to the new version.
    let old_version = atlas.version;
    canvas
        .unicode_text(12.0, 60.0, 24.0, color, "晶体", &mut font)
        .unwrap();
    let updated = canvas.atlas_page().unwrap();
    assert!(updated.version > old_version);
    assert_eq!(updated.version, font.atlas_version());
    assert_eq!(updated.r8, font.glyph_atlas().pixels);
    assert_eq!(canvas.glyph_vertices().len(), 4 * 6);

    // clear() drops both vertex lists but keeps the atlas snapshot.
    canvas.clear();
    assert!(!canvas.has_glyphs());
    assert!(canvas.is_empty());
    assert!(canvas.atlas_page().is_some());
    // resize() drops glyphs too and keeps the atlas.
    canvas
        .unicode_text(0.0, 0.0, 24.0, color, "你", &mut font)
        .unwrap();
    canvas.resize(640, 320);
    assert!(canvas.vertices().is_empty());
    assert!(canvas.glyph_vertices().is_empty());
    assert!(canvas.is_empty());
    assert!(canvas.atlas_page().is_some());

    // Empty text draws nothing but still reports the line height.
    let mut fresh = UiCanvas::new(100, 100);
    let size = fresh
        .unicode_text(1.0, 2.0, 20.0, color, "", &mut font)
        .unwrap();
    assert_eq!(size[0], 0.0);
    assert!(approx(size[1], 25.0, 1e-3));
    assert!(!fresh.has_glyphs());
    assert!(fresh.is_empty());

    // Invalid pixel sizes fail without drawing.
    let error = fresh
        .unicode_text(1.0, 2.0, 0.0, color, "你", &mut font)
        .unwrap_err();
    assert!(matches!(error, FontError::InvalidPx(_)));
    assert!(!fresh.has_glyphs());
}

#[test]
fn manual_shaped_lines_draw_against_a_manually_set_atlas_page() {
    let Some(mut font) = test_font() else {
        return;
    };
    let line = font.shape_line("A你", 28.0).unwrap();
    let atlas = font.glyph_atlas();
    let page = lssmj_ui::UiAtlasPage {
        width: atlas.width,
        height: atlas.height,
        r8: atlas.pixels.to_vec(),
        version: atlas.version,
    };
    let mut canvas = UiCanvas::new(200, 100);
    canvas.set_glyph_atlas(page.clone());
    assert_eq!(canvas.atlas_page(), Some(&page));
    assert!(!canvas.has_glyphs());
    canvas.draw_shaped_line(5.0, 10.0, &line, [1.0, 0.5, 0.25, 1.0]);
    let non_blank = line
        .glyphs
        .iter()
        .filter(|g| g.size[0] > 0.0 && g.size[1] > 0.0)
        .count();
    assert!(non_blank >= 2);
    assert_eq!(canvas.glyph_vertices().len(), non_blank * 6);
    assert_eq!(canvas.atlas_page(), Some(&page));
    // A hand-made page is stored verbatim.
    let manual = lssmj_ui::UiAtlasPage {
        width: 2,
        height: 2,
        r8: vec![0, 64, 128, 255],
        version: 7,
    };
    canvas.set_glyph_atlas(manual.clone());
    assert_eq!(canvas.atlas_page(), Some(&manual));
}

#[test]
fn glyph_quads_are_exactly_clipped_by_the_clip_stack() {
    let Some(mut font) = test_font() else {
        return;
    };
    let color = [1.0, 1.0, 1.0, 1.0];
    let glyph = font.shape_line("你", 32.0).unwrap();
    let atlas = font.glyph_atlas();
    let page = lssmj_ui::UiAtlasPage {
        width: atlas.width,
        height: atlas.height,
        r8: atlas.pixels.to_vec(),
        version: atlas.version,
    };
    // Unclipped reference quad.
    let mut reference = UiCanvas::new(400, 200);
    reference.set_glyph_atlas(page.clone());
    reference.draw_shaped_line(20.0, 20.0, &glyph, color);
    assert_eq!(reference.glyph_vertices().len(), 6);
    let full = glyph_quad_bounds(reference.glyph_vertices())[0];
    let g = glyph.glyphs[0];
    assert_eq!(g.size, [full[2] - full[0], full[3] - full[1]]);
    assert_eq!(g.uv[0], reference.glyph_vertices()[0].uv[0]);
    assert_eq!(g.uv[1], reference.glyph_vertices()[0].uv[1]);
    assert_eq!(g.uv[2], reference.glyph_vertices()[2].uv[0]);
    assert_eq!(g.uv[3], reference.glyph_vertices()[2].uv[1]);

    // Partial clip inside the quad: rectangle cut, UVs interpolated.
    let mut canvas = UiCanvas::new(400, 200);
    canvas.set_glyph_atlas(page.clone());
    let clip = [full[0] + 2.0, full[1] + 3.0, 5.0, 6.0];
    canvas.push_clip(clip);
    assert_eq!(canvas.current_clip(), clip);
    canvas.draw_shaped_line(20.0, 20.0, &glyph, color);
    assert_eq!(canvas.glyph_vertices().len(), 6);
    let clipped = glyph_quad_bounds(canvas.glyph_vertices())[0];
    assert!(approx(clipped[0], clip[0], 1e-4), "{clipped:?}");
    assert!(approx(clipped[1], clip[1], 1e-4), "{clipped:?}");
    assert!(approx(clipped[2], clip[0] + clip[2], 1e-4), "{clipped:?}");
    assert!(approx(clipped[3], clip[1] + clip[3], 1e-4), "{clipped:?}");
    let (fw, fh) = (full[2] - full[0], full[3] - full[1]);
    let expected_u0 = g.uv[0] + (g.uv[2] - g.uv[0]) * (2.0 / fw);
    let expected_u1 = g.uv[0] + (g.uv[2] - g.uv[0]) * (7.0 / fw);
    let expected_v0 = g.uv[1] + (g.uv[3] - g.uv[1]) * (3.0 / fh);
    let expected_v1 = g.uv[1] + (g.uv[3] - g.uv[1]) * (9.0 / fh);
    let vertices = canvas.glyph_vertices();
    assert!(
        approx(vertices[0].uv[0], expected_u0, 1e-5),
        "{:?}",
        vertices[0]
    );
    assert!(
        approx(vertices[0].uv[1], expected_v0, 1e-5),
        "{:?}",
        vertices[0]
    );
    assert!(
        approx(vertices[2].uv[0], expected_u1, 1e-5),
        "{:?}",
        vertices[2]
    );
    assert!(
        approx(vertices[2].uv[1], expected_v1, 1e-5),
        "{:?}",
        vertices[2]
    );
    for vertex in vertices {
        assert!(vertex.pos[0] >= clip[0] - 1e-4 && vertex.pos[0] <= clip[0] + clip[2] + 1e-4);
        assert!(vertex.pos[1] >= clip[1] - 1e-4 && vertex.pos[1] <= clip[1] + clip[3] + 1e-4);
    }

    // Nested clips intersect; popping restores the outer clip.
    canvas.push_clip([full[0] + 4.0, full[1] + 4.0, 100.0, 100.0]);
    let nested = canvas.current_clip();
    assert!(approx(nested[0], full[0] + 4.0, 1e-4));
    assert!(approx(nested[2], clip[0] + clip[2] - (full[0] + 4.0), 1e-4));
    canvas.pop_clip();
    canvas.pop_clip();
    assert_eq!(canvas.current_clip(), [0.0, 0.0, 400.0, 200.0]);

    // Completely outside clip: nothing is emitted.
    canvas.clear();
    canvas.push_clip([full[2] + 10.0, full[3] + 10.0, 20.0, 20.0]);
    canvas.draw_shaped_line(20.0, 20.0, &glyph, color);
    assert!(!canvas.has_glyphs());
    assert!(canvas.is_empty());

    // Clip against the viewport edge: a glyph starting off-screen is cut at 0.
    canvas.clear();
    canvas.pop_clip();
    let shifted_pen = 15.0 - full[0];
    canvas.draw_shaped_line(shifted_pen, 20.0, &glyph, color);
    let moved = glyph_quad_bounds(canvas.glyph_vertices())[0];
    assert!(approx(moved[0], 0.0, 1e-4), "{moved:?}");
    assert!(approx(moved[2], full[2] - full[0] - 5.0, 1e-3), "{moved:?}");
    for vertex in canvas.glyph_vertices() {
        assert!(vertex.pos[0] >= 0.0);
    }

    // unicode_text honours the active clip as well.
    canvas.clear();
    let clip2 = [30.0, 30.0, 20.0, 20.0];
    canvas.push_clip(clip2);
    canvas
        .unicode_text(20.0, 20.0, 32.0, color, "你", &mut font)
        .unwrap();
    assert!(canvas.has_glyphs());
    for vertex in canvas.glyph_vertices() {
        assert!(vertex.pos[0] >= clip2[0] && vertex.pos[0] <= clip2[0] + clip2[2]);
        assert!(vertex.pos[1] >= clip2[1] && vertex.pos[1] <= clip2[1] + clip2[3]);
    }
}

#[test]
fn unicode_text_wrapped_draws_multiple_lines_and_returns_height() {
    let Some(mut font) = test_font() else {
        return;
    };
    let color = [0.2, 0.9, 0.4, 1.0];
    let text = "你好，晶体！ Hello wrapped world";
    let px = 24.0;
    let max_width = 120.0;
    let lines = font.layout_wrapped(text, max_width, px).unwrap();
    assert!(lines.len() >= 2, "expected wrapped lines: {lines:?}");
    let expected_glyphs: usize = lines
        .iter()
        .flat_map(|line| line.glyphs.iter())
        .filter(|g| g.size[0] > 0.0 && g.size[1] > 0.0)
        .count();

    let mut canvas = UiCanvas::new(320, 400);
    let height = canvas
        .unicode_text_wrapped(10.0, 15.0, max_width, px, color, text, &mut font)
        .unwrap();
    assert!(approx(height, lines.len() as f32 * 30.0, 1e-3), "{height}");
    assert_eq!(canvas.glyph_vertices().len(), expected_glyphs * 6);
    let quads = glyph_quad_bounds(canvas.glyph_vertices());
    let mut rows: Vec<i64> = quads
        .iter()
        .map(|quad| ((quad[1] - 15.0) / 30.0).floor() as i64)
        .collect();
    rows.sort_unstable();
    rows.dedup();
    assert!(rows.len() >= 2, "glyphs on at least two rows: {rows:?}");
    for vertex in canvas.glyph_vertices() {
        assert_eq!(vertex.color, color);
        assert!(vertex.pos[0] >= 10.0 - 1e-3 && vertex.pos[0] <= 10.0 + max_width + 1e-3);
        assert!(vertex.pos[1] >= 15.0 - 1e-3 && vertex.pos[1] <= 15.0 + height + 1e-3);
    }
    let atlas = canvas.atlas_page().unwrap();
    assert_eq!(atlas.version, font.atlas_version());
    assert_eq!(atlas.r8, font.glyph_atlas().pixels);

    // Empty text, zero/negative/NaN width: nothing drawn, zero height.
    let mut empty_canvas = UiCanvas::new(100, 100);
    for width in [0.0, -4.0, f32::NAN] {
        assert_eq!(
            empty_canvas
                .unicode_text_wrapped(0.0, 0.0, width, 16.0, color, "你好", &mut font)
                .unwrap(),
            0.0
        );
    }
    assert_eq!(
        empty_canvas
            .unicode_text_wrapped(0.0, 0.0, 100.0, 16.0, color, "", &mut font)
            .unwrap(),
        0.0
    );
    assert!(!empty_canvas.has_glyphs());
    assert!(empty_canvas.is_empty());
    // Invalid pixel size with non-empty text errors without drawing.
    assert!(matches!(
        empty_canvas
            .unicode_text_wrapped(0.0, 0.0, 100.0, f32::NAN, color, "你", &mut font)
            .unwrap_err(),
        FontError::InvalidPx(_)
    ));
    assert!(!empty_canvas.has_glyphs());

    // Clipping applies to wrapped lines too.
    let mut clipped = UiCanvas::new(320, 400);
    clipped.push_clip([10.0, 15.0, 60.0, 30.0]);
    clipped
        .unicode_text_wrapped(10.0, 15.0, max_width, px, color, text, &mut font)
        .unwrap();
    assert!(clipped.has_glyphs());
    let bounds = glyph_quad_bounds(clipped.glyph_vertices());
    assert!(
        bounds
            .iter()
            .all(|q| q[2] <= 70.0 + 1e-3 && q[3] <= 45.0 + 1e-3)
    );
    assert!(
        clipped.glyph_vertices().len() < canvas.glyph_vertices().len(),
        "clip removes glyphs outside the region"
    );
}

// ---------------------------------------------------------------------------
// 5. Rich text with a font and Ui helpers
// ---------------------------------------------------------------------------

#[test]
fn unicode_rich_text_mixes_latin_chinese_styles_and_decorations() {
    let Some(mut font) = test_font() else {
        return;
    };
    let red = [0.9, 0.1, 0.1, 1.0];
    let green = [0.1, 0.8, 0.2, 1.0];
    let background = [0.2, 0.2, 0.5, 0.6];
    let rich = RichText::new()
        .span(
            "Hello 你好",
            TextStyle {
                color: red,
                scale: 2.0,
                background: Some(background),
                underline: true,
                strikethrough: true,
            },
        )
        .plain(" world", green, 1.0);
    // Reference shaping for the expected width: run 1 at 32 px, run 2 at 16 px.
    let run1 = font.shape_line("Hello 你好", 32.0).unwrap();
    let run2 = font.shape_line(" world", 16.0).unwrap();
    let expected_width = run1.width + run2.width;

    let mut canvas = UiCanvas::new(400, 120);
    let size = canvas
        .unicode_rich_text(10.0, 10.0, 1000.0, false, &rich, &mut font)
        .expect("rich text draws");
    assert!(
        approx(size[0], expected_width, 1e-2),
        "{size:?} vs {expected_width}"
    );
    // Line height comes from the tallest span: 1.25 * (16 * 2.0) = 40.
    assert!(approx(size[1], 40.0, 1e-3), "{size:?}");
    assert!(canvas.has_glyphs());

    // Span 1 has 8 characters ("Hello 你好") at 32 px, span 2 has 6 at 16 px.
    // Per atom of span 1: background + underline + strikethrough = 3 rects.
    let quads = rect_quad_bounds(canvas.vertices());
    assert_eq!(quads.len(), 8 * 3, "only the styled span adds flat rects");
    let thickness = (32.0_f32 * 0.08).max(1.0);
    let underline_y = 10.0 + 40.0 - thickness;
    let strike_y = 10.0 + 40.0 * 0.5 - thickness * 0.5;
    let mut backgrounds = 0;
    let mut underlines = 0;
    let mut strikes = 0;
    for (index, quad) in quads.iter().enumerate() {
        let height = quad[3] - quad[1];
        let chunk = &canvas.vertices()[index * 6..index * 6 + 6];
        if approx(height, 40.0, 1e-3) && approx(quad[1], 10.0, 1e-3) {
            backgrounds += 1;
            assert!(chunk.iter().all(|v| v.color == background));
        } else if approx(height, thickness, 1e-3) && approx(quad[1], underline_y, 1e-3) {
            underlines += 1;
            assert!(chunk.iter().all(|v| v.color == red));
        } else if approx(height, thickness, 1e-3) && approx(quad[1], strike_y, 1e-3) {
            strikes += 1;
            assert!(chunk.iter().all(|v| v.color == red));
        } else {
            panic!("unexpected flat rect {quad:?} (thickness {thickness})");
        }
    }
    assert_eq!((backgrounds, underlines, strikes), (8, 8, 8));

    // Glyphs: colors distinguish the spans; the 32 px span's quads are taller.
    let glyph_quads = glyph_quad_bounds(canvas.glyph_vertices());
    let mut red_quads = 0;
    let mut green_quads = 0;
    let mut tall = 0;
    let mut small = 0;
    for (index, quad) in glyph_quads.iter().enumerate() {
        let color = canvas.glyph_vertices()[index * 6].color;
        let height = quad[3] - quad[1];
        if color == red {
            red_quads += 1;
            if height > 20.0 {
                tall += 1;
            }
        } else if color == green {
            green_quads += 1;
            if height <= 16.0 {
                small += 1;
            }
        } else {
            panic!("unexpected glyph color {color:?}");
        }
        assert!(
            quad[1] >= 10.0 - 1e-3 && quad[3] <= 10.0 + 40.0 + 1e-3,
            "{quad:?}"
        );
    }
    // 7 non-space glyphs in span 1 ("Hello你好"), 5 in span 2 ("world"; the
    // leading space and the space in span 1 have zero-size bitmaps).
    assert_eq!(red_quads, 7, "space has no bitmap");
    assert_eq!(green_quads, 5, "ASCII space has no bitmap");
    assert!(
        tall >= 5,
        "large CJK/Latin glyphs are taller than 20px: {tall}"
    );
    assert!(small >= 4, "16 px glyphs stay small: {small}");
    // Both spans share one baseline.
    let baseline = 10.0 + run1.ascent;
    let first_red = run1.glyphs[0];
    assert!(approx(glyph_quads[0][1], baseline - first_red.top, 1e-2));
    // The first green glyph follows the first span plus the space advance.
    let first_green = run2.glyphs[1]; // run2 = " world"
    let green_x = 10.0 + run1.width + run2.glyphs[0].x_advance + first_green.left;
    let green_quad = glyph_quads[red_quads];
    assert!(
        approx(green_quad[0], green_x, 1e-2),
        "{green_quad:?} vs {green_x}"
    );
    assert!(approx(green_quad[1], baseline - first_green.top, 1e-2));

    let atlas = canvas.atlas_page().unwrap();
    assert_eq!(atlas.version, font.atlas_version());
    assert_eq!(atlas.r8, font.glyph_atlas().pixels);

    // Empty rich text and zero wrap width draw nothing.
    let mut empty_canvas = UiCanvas::new(50, 50);
    assert_eq!(
        empty_canvas
            .unicode_rich_text(0.0, 0.0, 100.0, true, &RichText::new(), &mut font)
            .unwrap(),
        [0.0, 0.0]
    );
    assert_eq!(
        empty_canvas
            .unicode_rich_text(0.0, 0.0, 0.0, true, &rich, &mut font)
            .unwrap(),
        [0.0, 0.0]
    );
    assert!(!empty_canvas.has_glyphs());
    assert!(empty_canvas.vertices().is_empty());
    assert!(matches!(
        empty_canvas
            .unicode_rich_text_sized(0.0, 0.0, 100.0, 0.0, false, &rich, &mut font)
            .unwrap_err(),
        FontError::InvalidPx(_)
    ));

    // The default canvas entry point uses DEFAULT_RICH_BASE_PX (16).
    let mut default_canvas = UiCanvas::new(300, 100);
    let plain = RichText::new().plain("你A", green, 1.0);
    let plain_size = default_canvas
        .unicode_rich_text(5.0, 5.0, 1000.0, false, &plain, &mut font)
        .unwrap();
    assert!(approx(plain_size[1], DEFAULT_RICH_BASE_PX * 1.25, 1e-3));
    let reference = font.shape_line("你A", DEFAULT_RICH_BASE_PX).unwrap();
    assert!(approx(plain_size[0], reference.width, 1e-3));
    assert_eq!(
        default_canvas.atlas_page().unwrap().version,
        font.atlas_version()
    );
}

#[test]
fn unicode_rich_text_wraps_across_spans_by_glyph_advance() {
    let Some(mut font) = test_font() else {
        return;
    };
    let red = [1.0, 0.0, 0.0, 1.0];
    let green = [0.0, 1.0, 0.0, 1.0];
    let rich = RichText::new()
        .span(
            "你好世界",
            TextStyle {
                color: red,
                scale: 1.0,
                ..TextStyle::default()
            },
        )
        .span(
            " ABC",
            TextStyle {
                color: green,
                scale: 1.0,
                ..TextStyle::default()
            },
        );
    let base_px = 24.0;
    let cjk = font.shape_line("你", base_px).unwrap().width;
    // Room for two CJK glyphs plus a bit: "你好" / "世界" / "ABC".
    let max_width = cjk * 2.5;
    let lines = font
        .layout_wrapped("你好世界 ABC", max_width, base_px)
        .unwrap();
    assert_eq!(lines.len(), 3, "expected 3 wrapped lines: {lines:?}");

    let mut canvas = UiCanvas::new(300, 200);
    let size = canvas
        .unicode_rich_text_sized(10.0, 10.0, max_width, base_px, true, &rich, &mut font)
        .unwrap();
    assert!(approx(size[1], 3.0 * 30.0, 1e-3), "{size:?}");
    assert!(approx(
        size[0],
        lines.iter().map(|l| l.width).fold(0.0, f32::max),
        1e-2
    ));
    assert!(
        canvas.vertices().is_empty(),
        "no backgrounds or decorations"
    );
    assert_eq!(
        canvas.glyph_vertices().len(),
        7 * 6,
        "4 CJK + 3 ASCII glyphs"
    );
    let red_count = canvas
        .glyph_vertices()
        .as_chunks::<6>()
        .0
        .iter()
        .filter(|quad| quad[0].color == red)
        .count();
    let green_count = canvas
        .glyph_vertices()
        .as_chunks::<6>()
        .0
        .iter()
        .filter(|quad| quad[0].color == green)
        .count();
    assert_eq!((red_count, green_count), (4, 3));
    let quads = glyph_quad_bounds(canvas.glyph_vertices());
    // Red glyphs occupy the first two rows, green glyphs the third row.
    for quad in &quads[..4] {
        assert!(quad[3] <= 10.0 + 60.0 + 1e-3, "{quad:?}");
    }
    for quad in &quads[4..] {
        assert!(quad[1] >= 10.0 + 60.0 - 1e-3, "{quad:?}");
        assert!(quad[3] <= 10.0 + 90.0 + 1e-3, "{quad:?}");
    }
    // The leading space of the green span was dropped at the wrap, not drawn.
    let atlas = canvas.atlas_page().unwrap();
    assert_eq!(atlas.version, font.atlas_version());

    // Without wrapping, max_width is ignored and everything stays on one line.
    let mut nowrap = UiCanvas::new(400, 100);
    let size = nowrap
        .unicode_rich_text_sized(10.0, 10.0, 5.0, base_px, false, &rich, &mut font)
        .unwrap();
    assert!(approx(size[1], 30.0, 1e-3), "{size:?}");
    assert_eq!(nowrap.glyph_vertices().len(), 7 * 6);
    // "\n" inside a span still breaks lines in rich text.
    let multiline = RichText::new().plain("你\n好", green, 1.0);
    let mut canvas_ml = UiCanvas::new(200, 100);
    let size = canvas_ml
        .unicode_rich_text_sized(10.0, 10.0, 200.0, 20.0, true, &multiline, &mut font)
        .unwrap();
    assert!(approx(size[1], 2.0 * 25.0, 1e-3), "{size:?}");
    assert_eq!(canvas_ml.glyph_vertices().len(), 2 * 6);
}

#[test]
fn ui_unicode_label_and_rich_text_with_font_use_the_canvas_glyph_layer() {
    let Some(mut font) = test_font() else {
        return;
    };
    let color = [0.95, 0.9, 0.8, 1.0];
    let mut ui = Ui::new(300, 160, Theme::DARK);
    ui.begin(300, 160, UiInput::new(), Theme::DARK);
    let rect = [10.0, 10.0, 120.0, 40.0];
    let response = ui
        .unicode_label(rect, "你好，晶体！", 20.0, color, &mut font)
        .expect("label draws");
    assert!(!response.clicked && !response.pressed && !response.focused);
    assert!(response.enabled);
    assert!(ui.canvas().has_glyphs());
    assert!(ui.canvas().vertices().is_empty());
    assert_eq!(ui.canvas().glyph_vertices().len(), 6 * 6);
    for vertex in ui.canvas().glyph_vertices() {
        assert_eq!(vertex.color, color);
        assert!(vertex.pos[0] >= rect[0] && vertex.pos[0] <= rect[0] + rect[2]);
        assert!(vertex.pos[1] >= rect[1] && vertex.pos[1] <= rect[1] + rect[3]);
    }
    // Left aligned at rect + theme padding, line of 20 px (25 px tall) fitted
    // inside the rect.
    let quads = glyph_quad_bounds(ui.canvas().glyph_vertices());
    let min_x = quads.iter().map(|q| q[0]).fold(f32::INFINITY, f32::min);
    let min_y = quads.iter().map(|q| q[1]).fold(f32::INFINITY, f32::min);
    let max_y = quads.iter().map(|q| q[3]).fold(f32::NEG_INFINITY, f32::max);
    assert!(min_x >= rect[0] + Theme::DARK.padding - 1e-3, "{min_x}");
    let expected = font.shape_line("你好，晶体！", 20.0).unwrap();
    let line_top = rect[1] + (rect[3] - expected.line_height) * 0.5;
    assert!(
        approx(
            quads[0][1],
            line_top + expected.ascent - expected.glyphs[0].top,
            1e-2
        ),
        "{:?}",
        quads[0]
    );
    assert!(
        min_y >= rect[1] - 1e-3 && max_y <= rect[1] + rect[3] + 1e-3,
        "{quads:?}"
    );

    // Hover is reported on the next frame with the pointer inside rect.
    let mut hover = UiInput::new();
    hover.at([40.0, 20.0]);
    ui.begin(300, 160, hover, Theme::DARK);
    let response = ui
        .unicode_label(rect, "你好", 20.0, color, &mut font)
        .unwrap();
    assert!(response.hovered);

    // Invalid pixel size returns an error and does not disturb the frame.
    ui.begin(300, 160, UiInput::new(), Theme::DARK);
    assert!(matches!(
        ui.unicode_label(rect, "你好", 0.0, color, &mut font)
            .unwrap_err(),
        FontError::InvalidPx(_)
    ));
    assert!(!ui.canvas().has_glyphs());

    // Rich text with an explicit base pixel size, clipped to rect.
    ui.begin(300, 160, UiInput::new(), Theme::DARK);
    let rich = RichText::new()
        .plain("你好", color, 1.0)
        .plain(" world", [0.5, 0.7, 1.0, 1.0], 0.5);
    let clip_rect = [8.0, 8.0, 300.0, 80.0];
    let response = ui
        .rich_text_with_font(clip_rect, &rich, true, 24.0, &mut font)
        .expect("rich text draws");
    assert!(response.enabled && !response.clicked);
    let glyphs = ui.canvas().glyph_vertices();
    assert!(!glyphs.is_empty());
    let quads = glyph_quad_bounds(glyphs);
    assert!(
        quads
            .iter()
            .all(|q| q[0] >= clip_rect[0] - 1e-3 && q[2] <= clip_rect[0] + clip_rect[2] + 1e-3),
        "rich text is clipped to rect"
    );
    assert!(quads.iter().all(|q| q[3] <= clip_rect[1] + 80.0 + 1e-3));
    assert!(ui.canvas().atlas_page().is_some());

    // Old rich_text and bitmap text stay untouched and emit no glyph vertices.
    ui.begin(300, 160, UiInput::new(), Theme::DARK);
    let legacy = RichText::new().plain("ASCII", [1.0; 4], 1.0);
    let response = ui.rich_text([10.0, 10.0, 100.0, 30.0], &legacy, true);
    assert!(response.enabled);
    assert!(!ui.canvas().has_glyphs());
    assert!(!ui.canvas().vertices().is_empty());
    ui.label([10.0, 10.0, 100.0, 30.0], "SCORE");
    assert!(ui.canvas().glyph_vertices().is_empty());
}
