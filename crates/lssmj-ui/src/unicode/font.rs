//! Unicode font shaping and rasterization for [`crate::UiCanvas`].
//!
//! [`FontFace`] wraps caller-supplied font bytes (TTF/OTF/TTC; the crate never
//! assumes or loads system fonts): it shapes text with `rustybuzz`, rasterizes
//! glyphs on demand with `fontdue` and packs their R8 coverage bitmaps into a
//! single square atlas page. [`FontFamily`] combines a primary [`FontFace`]
//! with fallback faces that all share the same atlas page and glyph cache.
//! All state is bounded and deterministic: failures are returned as
//! [`FontError`] values and no input (malformed font, empty text, zero pixel
//! size, atlas overflow) panics.
//!
//! # Atlas and cache
//!
//! The atlas is a single R8 page of `page_size * page_size` bytes (default
//! 1024x1024, configurable to a power of two in `64..=4096` through
//! [`FontFace::from_bytes_with_page_size`]). Glyphs are packed top-to-bottom,
//! left-to-right with a one pixel gap and there are no additional pages. Glyph
//! slots are cached with a configurable entry limit (default 4096, see
//! [`FontFace::set_cache_capacity`]): reaching the entry limit rejects new
//! glyphs with [`FontError::GlyphCacheFull`] instead of evicting, and a glyph
//! whose bitmap does not fit in the remaining page returns
//! [`FontError::AtlasFull`]. Existing glyphs are never re-rasterized: shaping
//! the same text twice does not grow the cache, touch the atlas or bump its
//! version.
//!
//! A [`FontFamily`] uses the primary face's atlas page, page size and cache
//! capacity for every face: glyph slots are keyed by `(face index, glyph id,
//! pixel size)`, so glyph ids of different faces never collide and all
//! bitmaps end up in the same single atlas page. Fallback faces contribute
//! only their font data; their own atlas buffer and cache capacity are
//! discarded by [`FontFamily::add_fallback`].
//!
//! # Shaping and layout
//!
//! Text is shaped by `rustybuzz` per directional and per-font segment, so
//! script selection, ligatures, kerning and glyph advances follow the font's
//! OpenType tables. Layout is deliberately simple and deterministic:
//!
//! * **Font fallback**: every character uses the first face of the family
//!   whose Unicode map contains it (the primary face wins when several faces
//!   contain the character). A run splits into segments at font changes, and
//!   each segment is shaped with its own face. Characters no face contains
//!   use the primary face and shape to glyph `0` (`.notdef`), counted in
//!   [`ShapedLine::missing_glyphs`].
//! * **Simplified bidi**: each paragraph line is decomposed into directional
//!   runs by [`crate::unicode::layout_bidi_runs`] (strong Hebrew/Arabic
//!   characters are RTL, Latin/CJK and other alphabetic characters are LTR,
//!   digits stay left-to-right, neutrals resolve from their neighbours or the
//!   paragraph base direction). RTL runs are shaped with rustybuzz's RTL
//!   direction and placed right-to-left; runs of an RTL paragraph are placed
//!   in reverse logical order. This is a small subset of UAX#9 without
//!   explicit embeddings, weak types, bracket pairs or glyph mirroring; see
//!   [`crate::unicode::bidi`] for the exact rules.
//! * **Line breaking**: greedy by glyph advance with preferred breaks after
//!   spaces and punctuation, per-character breaks for non-ASCII text (CJK)
//!   and per-character breaks for ASCII words wider than the whole line.
//!   Wrapping operates on logical text; bidi reordering is applied to each
//!   resulting line before its glyphs are returned in visual left-to-right
//!   order.

use std::collections::HashMap;
use std::fmt;

use fontdue::{Font, FontSettings};
use rustybuzz::UnicodeBuffer;

use crate::text::TextStyle;
use crate::unicode::bidi::{self, BidiDirection};

/// Default edge length in pixels of the square R8 atlas page.
pub const DEFAULT_PAGE_SIZE: u32 = 1024;
/// Smallest accepted atlas page edge length.
pub const MIN_PAGE_SIZE: u32 = 64;
/// Largest accepted atlas page edge length.
pub const MAX_PAGE_SIZE: u32 = 4096;
/// Largest accepted glyph pixel size; larger requests are clamped to it.
pub const MAX_GLYPH_PX: u16 = 512;
/// Default maximum number of cached glyph slots.
pub const DEFAULT_CACHE_CAPACITY: usize = 4096;
/// Largest accepted font file in bytes (64 MiB).
pub const MAX_FONT_BYTES: usize = 64 * 1024 * 1024;

/// Blank gap in pixels kept to the right of and below every packed glyph.
const ATLAS_PADDING: u32 = 1;
/// Layout line height as a multiple of the pixel size.
const LINE_HEIGHT_FACTOR: f32 = 1.25;
/// Tolerance used when comparing accumulated advances against the wrap width.
const FIT_EPSILON: f32 = 1e-4;

/// One cached glyph: atlas rectangle, bitmap size, bearings and advance.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct GlyphSlot {
    /// Atlas rectangle `[u0, v0, u1, v1]` in normalized `0..=1` page
    /// coordinates (u right, v down, top-left origin); `[0.0; 4]` for blank
    /// glyphs without a bitmap such as spaces.
    pub uv: [f32; 4],
    /// Bitmap size in pixels; `[0.0, 0.0]` for blank glyphs.
    pub size: [f32; 2],
    /// Left bearing: bitmap left edge relative to the pen origin, in pixels.
    pub left: f32,
    /// Top bearing: distance from the baseline up to the bitmap top edge, in
    /// pixels (positive above the baseline).
    pub top: f32,
    /// Horizontal advance reported by `fontdue` for the quantized pixel size.
    pub advance: f32,
}

/// One positioned glyph of a shaped line.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ShapedGlyph {
    /// Glyph index in the font; `0` is `.notdef` (missing character).
    pub glyph_id: u16,
    /// Horizontal pen advance in pixels (after `rustybuzz` positioning and
    /// kerning).
    pub x_advance: f32,
    /// Horizontal offset added to the pen before drawing the glyph, pixels.
    pub x_offset: f32,
    /// Vertical offset subtracted from the baseline before drawing the glyph
    /// (positive moves the glyph up), pixels.
    pub y_offset: f32,
    /// Atlas rectangle `[u0, v0, u1, v1]` of the glyph bitmap.
    pub uv: [f32; 4],
    /// Bitmap size in pixels; zero for blank glyphs.
    pub size: [f32; 2],
    /// Left bearing copied from the glyph's [`GlyphSlot`], pixels.
    pub left: f32,
    /// Top bearing copied from the glyph's [`GlyphSlot`], pixels.
    pub top: f32,
}

/// One shaped line of text with atlas references and vertical metrics.
#[derive(Clone, Debug, PartialEq)]
pub struct ShapedLine {
    /// Glyphs in visual (left-to-right) order.
    pub glyphs: Vec<ShapedGlyph>,
    /// Sum of all `x_advance` values in pixels.
    pub width: f32,
    /// Distance from the line top to the baseline in pixels.
    pub ascent: f32,
    /// Distance from the baseline to the line bottom in pixels (positive).
    pub descent: f32,
    /// Total line height, always `ascent + descent` and `1.25 * px` for the
    /// quantized pixel size [`ShapedLine::px`].
    pub line_height: f32,
    /// Quantized pixel size used for shaping and rasterization.
    pub px: f32,
    /// Number of glyphs that shaped to `.notdef` (missing characters).
    pub missing_glyphs: usize,
}

/// Borrowed view of a [`FontFace`]'s or [`FontFamily`]'s R8 coverage atlas.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct GlyphAtlas<'a> {
    /// Atlas width in pixels (equals the height).
    pub width: u32,
    /// Atlas height in pixels (equals the width).
    pub height: u32,
    /// Row-major R8 coverage pixels in `0..=255`, top-left origin.
    pub pixels: &'a [u8],
    /// Monotonic version; incremented whenever any atlas pixel changes.
    pub version: u64,
}

/// Errors returned by [`FontFace`] and [`FontFamily`] operations.
#[derive(Clone, Debug, PartialEq)]
pub enum FontError {
    /// The supplied font byte buffer was empty.
    EmptyFontData,
    /// The supplied font byte buffer exceeds [`MAX_FONT_BYTES`].
    FontTooLarge {
        /// Size of the rejected buffer in bytes.
        bytes: usize,
        /// Largest accepted size in bytes.
        limit: usize,
    },
    /// The bytes could not be parsed as a font face at the given index.
    InvalidFont {
        /// Face index requested by the caller.
        face_index: u32,
        /// Short parser message.
        reason: String,
    },
    /// The atlas page size is not a power of two in `64..=4096`.
    InvalidPageSize(u32),
    /// The pixel size is not finite or not greater than zero.
    InvalidPx(f32),
    /// The wrap width is NaN or not greater than zero.
    InvalidMaxWidth(f32),
    /// The glyph cache reached its entry limit; no new glyph is cached.
    GlyphCacheFull {
        /// Configured maximum number of cached glyphs.
        capacity: usize,
    },
    /// The glyph bitmap is larger than a whole atlas page.
    GlyphTooLarge {
        /// Glyph index that was requested.
        glyph_id: u16,
        /// Quantized pixel size that was requested.
        px: u16,
        /// Rasterized bitmap size `[width, height]` in pixels.
        glyph_size: [u32; 2],
        /// Atlas page edge length in pixels.
        page_size: u32,
    },
    /// The atlas page has no room left for the glyph.
    AtlasFull {
        /// Glyph index that did not fit.
        glyph_id: u16,
        /// Quantized pixel size that was requested.
        px: u16,
        /// Rasterized bitmap size `[width, height]` in pixels.
        glyph_size: [u32; 2],
        /// Atlas page edge length in pixels.
        page_size: u32,
    },
    /// `fontdue` returned a bitmap whose length disagrees with its metrics.
    RasterizationFailed {
        /// Glyph index that failed to rasterize.
        glyph_id: u16,
        /// Quantized pixel size that was requested.
        px: u16,
    },
}

impl fmt::Display for FontError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::EmptyFontData => write!(f, "font data is empty"),
            Self::FontTooLarge { bytes, limit } => {
                write!(f, "font data is {bytes} bytes, limit is {limit} bytes")
            }
            Self::InvalidFont { face_index, reason } => {
                write!(f, "invalid font face {face_index}: {reason}")
            }
            Self::InvalidPageSize(size) => write!(
                f,
                "invalid atlas page size {size}: expected a power of two in {MIN_PAGE_SIZE}..={MAX_PAGE_SIZE}"
            ),
            Self::InvalidPx(px) => write!(
                f,
                "invalid glyph pixel size {px}: expected a finite value > 0"
            ),
            Self::InvalidMaxWidth(width) => {
                write!(f, "invalid wrap width {width}: expected a value > 0")
            }
            Self::GlyphCacheFull { capacity } => {
                write!(f, "glyph cache is full (capacity {capacity})")
            }
            Self::GlyphTooLarge {
                glyph_id,
                px,
                glyph_size,
                page_size,
            } => write!(
                f,
                "glyph {glyph_id} at {px}px is {}x{} px, larger than the {page_size}x{page_size} atlas page",
                glyph_size[0], glyph_size[1]
            ),
            Self::AtlasFull {
                glyph_id,
                px,
                glyph_size,
                page_size,
            } => write!(
                f,
                "atlas page {page_size}x{page_size} is full: glyph {glyph_id} at {px}px needs {}x{} px",
                glyph_size[0], glyph_size[1]
            ),
            Self::RasterizationFailed { glyph_id, px } => {
                write!(
                    f,
                    "rasterization of glyph {glyph_id} at {px}px produced an invalid bitmap"
                )
            }
        }
    }
}

impl std::error::Error for FontError {}

/// One parsed font face (bytes, face index and `fontdue` font).
struct FaceData {
    data: Vec<u8>,
    face_index: u32,
    font: Font,
    glyph_count: u16,
}

impl fmt::Debug for FaceData {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("FaceData")
            .field("name", &self.font.name())
            .field("face_index", &self.face_index)
            .field("glyph_count", &self.glyph_count)
            .finish()
    }
}

/// Shared shaping, rasterization and atlas state used by both [`FontFace`]
/// (one face) and [`FontFamily`] (primary plus fallbacks).
pub(crate) struct Engine {
    faces: Vec<FaceData>,
    page_size: u32,
    pixels: Vec<u8>,
    version: u64,
    cursor_x: u32,
    cursor_y: u32,
    row_height: u32,
    /// Cached glyph slots keyed by `(face index, glyph id, quantized px)`.
    slots: HashMap<(u16, u16, u16), GlyphSlot>,
    cache_capacity: usize,
}

impl Engine {
    /// Validates and parses one face without creating an atlas yet.
    fn parse_face(data: Vec<u8>, face_index: u32) -> Result<FaceData, FontError> {
        if data.is_empty() {
            return Err(FontError::EmptyFontData);
        }
        if data.len() > MAX_FONT_BYTES {
            return Err(FontError::FontTooLarge {
                bytes: data.len(),
                limit: MAX_FONT_BYTES,
            });
        }
        // Reject out-of-range face indexes explicitly: both parsers ignore the
        // index for single-face data, so a plain TTF would accept any index.
        match rustybuzz::ttf_parser::fonts_in_collection(&data) {
            Some(count) if face_index >= count => {
                return Err(FontError::InvalidFont {
                    face_index,
                    reason: format!("font collection has {count} face(s)"),
                });
            }
            None if face_index != 0 => {
                return Err(FontError::InvalidFont {
                    face_index,
                    reason: "single-face font only has face index 0".to_owned(),
                });
            }
            _ => {}
        }
        // Validate with rustybuzz first so the face index is checked against
        // the collection and a clear error is produced for malformed data.
        if rustybuzz::Face::from_slice(&data, face_index).is_none() {
            return Err(FontError::InvalidFont {
                face_index,
                reason: "rustybuzz could not parse the font face".to_owned(),
            });
        }
        let settings = FontSettings {
            collection_index: face_index,
            ..FontSettings::default()
        };
        let font = Font::from_bytes(data.as_slice(), settings).map_err(|reason| {
            FontError::InvalidFont {
                face_index,
                reason: reason.to_owned(),
            }
        })?;
        // Truncated or structurally empty fonts can parse but carry no usable
        // glyphs or Unicode mapping; reject them instead of shaping `.notdef`
        // for every character.
        if font.glyph_count() == 0 {
            return Err(FontError::InvalidFont {
                face_index,
                reason: "font has no glyphs".to_owned(),
            });
        }
        if font.chars().is_empty() {
            return Err(FontError::InvalidFont {
                face_index,
                reason: "font has no Unicode character mapping".to_owned(),
            });
        }
        let glyph_count = font.glyph_count();
        Ok(FaceData {
            data,
            face_index,
            font,
            glyph_count,
        })
    }

    /// Creates an engine with a single face and a fresh atlas page.
    fn new_single(data: Vec<u8>, face_index: u32, page_size: u32) -> Result<Self, FontError> {
        if data.is_empty() {
            return Err(FontError::EmptyFontData);
        }
        if data.len() > MAX_FONT_BYTES {
            return Err(FontError::FontTooLarge {
                bytes: data.len(),
                limit: MAX_FONT_BYTES,
            });
        }
        if !(MIN_PAGE_SIZE..=MAX_PAGE_SIZE).contains(&page_size) || !page_size.is_power_of_two() {
            return Err(FontError::InvalidPageSize(page_size));
        }
        let face = Self::parse_face(data, face_index)?;
        let pixels = vec![0u8; (page_size as usize) * (page_size as usize)];
        Ok(Self {
            faces: vec![face],
            page_size,
            pixels,
            version: 0,
            cursor_x: 0,
            cursor_y: 0,
            row_height: 0,
            slots: HashMap::new(),
            cache_capacity: DEFAULT_CACHE_CAPACITY,
        })
    }

    /// Adds the face of another single-face engine to this engine, keeping the
    /// receiver's atlas, page size and cache capacity.
    fn absorb_face(&mut self, mut face: FontFace) {
        let mut faces = std::mem::take(&mut face.engine.faces);
        self.faces.append(&mut faces);
    }

    /// Family/full name of the primary face, when it has one.
    fn name(&self) -> Option<&str> {
        self.faces.first().and_then(|face| face.font.name())
    }

    fn face_index(&self) -> u32 {
        self.faces.first().map_or(0, |face| face.face_index)
    }

    fn glyph_count(&self) -> u16 {
        self.faces.first().map_or(0, |face| face.glyph_count)
    }

    /// Whether the primary face maps `ch` to a glyph.
    fn has_glyph(&self, ch: char) -> bool {
        self.faces
            .first()
            .is_some_and(|face| face.font.has_glyph(ch))
    }

    /// Whether any face in the family maps `ch` to a glyph.
    fn family_has_glyph(&self, ch: char) -> bool {
        self.faces.iter().any(|face| face.font.has_glyph(ch))
    }

    /// Index of the first face whose Unicode map contains `ch`; falls back to
    /// the primary face (`0`) when no face contains it.
    fn face_for_char_index(&self, ch: char) -> usize {
        for (index, face) in self.faces.iter().enumerate() {
            if face.font.has_glyph(ch) {
                return index;
            }
        }
        0
    }

    /// `face_for_char_index` as the compact `u16` stored in glyph records.
    fn face_for_char(&self, ch: char) -> u16 {
        u16::try_from(self.face_for_char_index(ch)).unwrap_or(0)
    }

    pub(crate) fn glyph_atlas(&self) -> GlyphAtlas<'_> {
        GlyphAtlas {
            width: self.page_size,
            height: self.page_size,
            pixels: &self.pixels,
            version: self.version,
        }
    }

    pub(crate) fn atlas_version(&self) -> u64 {
        self.version
    }

    /// Borrowed slot of `(face_index, glyph_id, px)`, if cached.
    fn glyph_slot_in(&self, face_index: usize, glyph_id: u16, px: f32) -> Option<GlyphSlot> {
        let px = Self::quantize_px(px).ok()?;
        let face = self.faces.get(face_index)?;
        let glyph_id = if glyph_id >= face.glyph_count {
            0
        } else {
            glyph_id
        };
        let face_index = u16::try_from(face_index).unwrap_or(0);
        self.slots.get(&(face_index, glyph_id, px)).copied()
    }

    /// Quantizes a pixel size to the `u16` cache key: rounds to the nearest
    /// integer and clamps into `1..=MAX_GLYPH_PX`.
    pub(crate) fn quantize_px(px: f32) -> Result<u16, FontError> {
        if !px.is_finite() || px <= 0.0 {
            return Err(FontError::InvalidPx(px));
        }
        let clamped = px.round().clamp(1.0, f32::from(MAX_GLYPH_PX));
        Ok(clamped as u16)
    }

    /// `(ascent, descent, line_height)` for a quantized pixel size; `descent`
    /// is positive and `ascent + descent == line_height == 1.25 * px`. The
    /// primary face supplies the metrics for the whole family.
    pub(crate) fn line_box(&self, px_q: u16) -> (f32, f32, f32) {
        let px = f32::from(px_q);
        let line_height = px * LINE_HEIGHT_FACTOR;
        let fallback = (px, px * 0.25, line_height);
        let Some(face) = self.faces.first() else {
            return fallback;
        };
        let Some(metrics) = face.font.horizontal_line_metrics(px) else {
            return fallback;
        };
        if !metrics.ascent.is_finite() || !metrics.descent.is_finite() || metrics.ascent <= 0.0 {
            return fallback;
        }
        let raw_ascent = metrics.ascent;
        let raw_descent = (-metrics.descent).max(0.0);
        let total = raw_ascent + raw_descent;
        if !total.is_finite() || total <= 0.0 {
            return fallback;
        }
        let factor = line_height / total;
        (raw_ascent * factor, raw_descent * factor, line_height)
    }

    pub(crate) fn line_height(&self, px: f32) -> Result<f32, FontError> {
        let px = Self::quantize_px(px)?;
        Ok(self.line_box(px).2)
    }

    /// Whether a glyph id is missing or outside the face; out-of-range ids
    /// fall back to glyph `0`.
    fn normalize_glyph(&self, face_index: u16, glyph_id: u16) -> u16 {
        let count = self
            .faces
            .get(face_index as usize)
            .map_or(0, |face| face.glyph_count);
        if glyph_id >= count { 0 } else { glyph_id }
    }

    /// Cache-aware rasterization for an already quantized size.
    pub(crate) fn ensure_glyph_quantized(
        &mut self,
        face_index: u16,
        glyph_id: u16,
        px: u16,
    ) -> Result<GlyphSlot, FontError> {
        let face_index = if (face_index as usize) < self.faces.len() {
            face_index
        } else {
            0
        };
        let glyph_id = self.normalize_glyph(face_index, glyph_id);
        let key = (face_index, glyph_id, px);
        if let Some(slot) = self.slots.get(&key) {
            return Ok(*slot);
        }
        if self.slots.len() >= self.cache_capacity {
            return Err(FontError::GlyphCacheFull {
                capacity: self.cache_capacity,
            });
        }
        let (metrics, bitmap) = self.faces[face_index as usize]
            .font
            .rasterize_indexed(glyph_id, f32::from(px));
        let width = u32::try_from(metrics.width).map_err(|_| FontError::GlyphTooLarge {
            glyph_id,
            px,
            glyph_size: [u32::MAX, u32::MAX],
            page_size: self.page_size,
        })?;
        let height = u32::try_from(metrics.height).map_err(|_| FontError::GlyphTooLarge {
            glyph_id,
            px,
            glyph_size: [u32::MAX, u32::MAX],
            page_size: self.page_size,
        })?;
        let expected = metrics.width.saturating_mul(metrics.height);
        if bitmap.len() != expected {
            return Err(FontError::RasterizationFailed { glyph_id, px });
        }
        let advance = if metrics.advance_width.is_finite() {
            metrics.advance_width
        } else {
            0.0
        };
        let left = metrics.xmin as f32;
        let top = (metrics.ymin + metrics.height as i32) as f32;
        let slot = if width == 0 || height == 0 {
            GlyphSlot {
                uv: [0.0; 4],
                size: [0.0, 0.0],
                left,
                top,
                advance,
            }
        } else {
            self.pack_bitmap(glyph_id, px, &bitmap, width, height, left, top, advance)?
        };
        self.slots.insert(key, slot);
        Ok(slot)
    }

    /// Cache-aware glyph lookup for the canvas layer: `glyph_id` must already
    /// be normalized (in range) and `px_q` quantized.
    pub(crate) fn ensure_glyph_for(
        &mut self,
        face_index: u16,
        glyph_id: u16,
        px_q: u16,
    ) -> Result<GlyphSlot, FontError> {
        self.ensure_glyph_quantized(face_index, glyph_id, px_q)
    }

    /// Packs a rasterized coverage bitmap into the current page and bumps the
    /// atlas version.
    #[allow(clippy::too_many_arguments)]
    fn pack_bitmap(
        &mut self,
        glyph_id: u16,
        px: u16,
        bitmap: &[u8],
        width: u32,
        height: u32,
        left: f32,
        top: f32,
        advance: f32,
    ) -> Result<GlyphSlot, FontError> {
        let page = self.page_size;
        if width > page || height > page {
            return Err(FontError::GlyphTooLarge {
                glyph_id,
                px,
                glyph_size: [width, height],
                page_size: page,
            });
        }
        if self.cursor_x + width > page {
            self.cursor_x = 0;
            self.cursor_y += self.row_height;
            self.row_height = 0;
        }
        if self.cursor_y + height > page {
            return Err(FontError::AtlasFull {
                glyph_id,
                px,
                glyph_size: [width, height],
                page_size: page,
            });
        }
        let x = self.cursor_x;
        let y = self.cursor_y;
        let page_usize = page as usize;
        let width_usize = width as usize;
        for row in 0..height as usize {
            let dst = (y as usize + row) * page_usize + x as usize;
            let src = row * width_usize;
            self.pixels[dst..dst + width_usize].copy_from_slice(&bitmap[src..src + width_usize]);
        }
        self.cursor_x += width + ATLAS_PADDING;
        self.row_height = self.row_height.max(height + ATLAS_PADDING);
        self.version += 1;
        let page_f = page as f32;
        let uv = [
            x as f32 / page_f,
            y as f32 / page_f,
            (x + width) as f32 / page_f,
            (y + height) as f32 / page_f,
        ];
        Ok(GlyphSlot {
            uv,
            size: [width as f32, height as f32],
            left,
            top,
            advance,
        })
    }

    /// Runs `rustybuzz` over one run of `text` with an explicit writing
    /// direction for one face, without touching the atlas. Glyph clusters are
    /// byte offsets into `text`.
    fn shape_raw_face(
        &self,
        face_index: u16,
        text: &str,
        px_q: u16,
        direction: BidiDirection,
    ) -> Result<Vec<RawGlyph>, FontError> {
        if text.is_empty() {
            return Ok(Vec::new());
        }
        let face_index = if (face_index as usize) < self.faces.len() {
            face_index
        } else {
            0
        };
        let face_data = &self.faces[face_index as usize];
        let face = rustybuzz::Face::from_slice(&face_data.data, face_data.face_index).ok_or_else(
            || FontError::InvalidFont {
                face_index: face_data.face_index,
                reason: "rustybuzz could not parse the font face".to_owned(),
            },
        )?;
        let units_per_em = face.units_per_em();
        if units_per_em <= 0 {
            return Err(FontError::InvalidFont {
                face_index: face_data.face_index,
                reason: format!("invalid units per em {units_per_em}"),
            });
        }
        let scale = f32::from(px_q) / units_per_em as f32;
        let mut buffer = UnicodeBuffer::new();
        buffer.push_str(text);
        buffer.guess_segment_properties();
        buffer.set_direction(match direction {
            BidiDirection::Ltr => rustybuzz::Direction::LeftToRight,
            BidiDirection::Rtl => rustybuzz::Direction::RightToLeft,
        });
        let glyph_buffer = rustybuzz::shape(&face, &[], buffer);
        let infos = glyph_buffer.glyph_infos();
        let positions = glyph_buffer.glyph_positions();
        let glyph_count = face_data.glyph_count;
        let mut glyphs = Vec::with_capacity(infos.len());
        for (info, position) in infos.iter().zip(positions.iter()) {
            let raw_id = u16::try_from(info.glyph_id).unwrap_or(0);
            let gid = if raw_id >= glyph_count { 0 } else { raw_id };
            glyphs.push(RawGlyph {
                face: face_index,
                gid,
                cluster: info.cluster,
                x_advance: position.x_advance as f32 * scale,
                x_offset: position.x_offset as f32 * scale,
                y_offset: position.y_offset as f32 * scale,
            });
        }
        Ok(glyphs)
    }

    /// Splits `text` into contiguous segments that use the same face.
    /// Returns `(face_index, byte_start, byte_end)` relative to `text`.
    fn font_segments(&self, text: &str) -> Vec<(u16, usize, usize)> {
        let mut segments = Vec::new();
        let mut iter = text.char_indices().peekable();
        while let Some((start, ch)) = iter.next() {
            let face = self.face_for_char(ch);
            let mut end = start + ch.len_utf8();
            while let Some(&(next_start, next_ch)) = iter.peek() {
                if self.face_for_char(next_ch) != face {
                    break;
                }
                end = next_start + next_ch.len_utf8();
                iter.next();
            }
            segments.push((face, start, end));
        }
        segments
    }

    /// Shapes one plain line into raw glyphs in visual left-to-right order,
    /// applying simplified bidi run reordering and per-character font
    /// fallback. `\n`/`\r` must already be replaced by spaces.
    fn shape_plain_visual(&self, text: &str, px_q: u16) -> Result<Vec<RawGlyph>, FontError> {
        if text.is_empty() {
            return Ok(Vec::new());
        }
        let base = bidi::bidi_base_direction(text);
        let runs = bidi::visual_runs(text, base);
        let mut raw = Vec::new();
        for run in &runs {
            let run_text = &text[run.range.clone()];
            let mut segments = self.font_segments(run_text);
            if run.direction == BidiDirection::Rtl {
                // Within an RTL run the first logical segment sits rightmost;
                // the run itself is laid out left-to-right on the line.
                segments.reverse();
            }
            for (face, start, end) in segments {
                let glyphs =
                    self.shape_raw_face(face, &run_text[start..end], px_q, run.direction)?;
                raw.extend(glyphs);
            }
        }
        Ok(raw)
    }

    /// Converts raw shaped glyphs into a [`ShapedLine`], rasterizing every
    /// glyph into the shared atlas.
    fn shaped_line_from_raw(
        &mut self,
        raw: &[RawGlyph],
        px_q: u16,
    ) -> Result<ShapedLine, FontError> {
        let (ascent, descent, line_height) = self.line_box(px_q);
        let mut glyphs = Vec::with_capacity(raw.len());
        let mut width = 0.0f32;
        let mut missing_glyphs = 0usize;
        for glyph in raw {
            let slot = self.ensure_glyph_quantized(glyph.face, glyph.gid, px_q)?;
            if glyph.gid == 0 {
                missing_glyphs += 1;
            }
            width += glyph.x_advance;
            glyphs.push(ShapedGlyph {
                glyph_id: glyph.gid,
                x_advance: glyph.x_advance,
                x_offset: glyph.x_offset,
                y_offset: glyph.y_offset,
                uv: slot.uv,
                size: slot.size,
                left: slot.left,
                top: slot.top,
            });
        }
        Ok(ShapedLine {
            glyphs,
            width,
            ascent,
            descent,
            line_height,
            px: f32::from(px_q),
            missing_glyphs,
        })
    }

    /// Shapes one line of `text` with bidi reordering and font fallback.
    pub(crate) fn shape_line(&mut self, text: &str, px: f32) -> Result<ShapedLine, FontError> {
        let px_q = Self::quantize_px(px)?;
        let cleaned: String = text
            .chars()
            .map(|ch| if ch == '\n' || ch == '\r' { ' ' } else { ch })
            .collect();
        let raw = self.shape_plain_visual(&cleaned, px_q)?;
        self.shaped_line_from_raw(&raw, px_q)
    }

    /// Greedily wraps `text` into shaped visual lines; see
    /// [`FontFace::layout_wrapped`].
    pub(crate) fn layout_wrapped(
        &mut self,
        text: &str,
        max_width: f32,
        px: f32,
    ) -> Result<Vec<ShapedLine>, FontError> {
        let px_q = Self::quantize_px(px)?;
        let max_width = validate_max_width(max_width)?;
        if text.is_empty() {
            return Ok(Vec::new());
        }
        let mut lines = Vec::new();
        for paragraph in text.split('\n') {
            let base = bidi::bidi_base_direction(paragraph);
            let wrapped = self.wrap_paragraph(paragraph, max_width, px_q)?;
            for mut line in wrapped {
                let mut atoms = std::mem::take(&mut line.atoms);
                reorder_line_atoms(&mut atoms, base);
                lines.push(self.shaped_line_from_atoms(&atoms, px_q)?);
            }
        }
        Ok(lines)
    }

    /// Size `[widest_line, total_height]` that `layout_wrapped` would produce,
    /// without rasterizing or touching the atlas.
    pub(crate) fn measure_wrapped(
        &mut self,
        text: &str,
        max_width: f32,
        px: f32,
    ) -> Result<[f32; 2], FontError> {
        let px_q = Self::quantize_px(px)?;
        let max_width = validate_max_width(max_width)?;
        if text.is_empty() {
            return Ok([0.0, 0.0]);
        }
        let (_, _, line_height) = self.line_box(px_q);
        let mut widest = 0.0f32;
        let mut line_count = 0usize;
        for paragraph in text.split('\n') {
            for line in self.wrap_paragraph(paragraph, max_width, px_q)? {
                widest = widest.max(line.width);
                line_count += 1;
            }
        }
        Ok([widest, line_count as f32 * line_height])
    }

    /// Wraps one paragraph (no `\n`) at `px` into logical-order wrapped atom
    /// lines.
    fn wrap_paragraph(
        &self,
        paragraph: &str,
        max_width: f32,
        px_q: u16,
    ) -> Result<Vec<WrappedAtoms>, FontError> {
        let paragraph = paragraph.strip_suffix('\r').unwrap_or(paragraph);
        let chars: Vec<(char, TextStyle)> = paragraph
            .chars()
            .filter(|&ch| ch != '\r')
            .map(|ch| (ch, TextStyle::default()))
            .collect();
        let atoms = self.build_paragraph_atoms(&chars, 0.0, Some(px_q), &mut |_| 1.0)?;
        Ok(wrap_atoms(atoms, max_width))
    }

    /// Shapes a single paragraph (no line breaks) into one atom per Unicode
    /// scalar with glyphs grouped by cluster, applying simplified bidi run
    /// decomposition (atoms are returned in logical order) and per-character
    /// font fallback. Consecutive characters with the same quantized pixel
    /// size, style tag and font inside one directional run are shaped once,
    /// so mixed sizes stay shaped per run and ligatures/kerning inside a run
    /// are kept.
    pub(crate) fn build_paragraph_atoms(
        &self,
        paragraph: &[(char, TextStyle)],
        base_px: f32,
        fixed_px: Option<u16>,
        plainer: &mut dyn FnMut(&TextStyle) -> f32,
    ) -> Result<Vec<TextAtom>, FontError> {
        let resolve = |style: &TextStyle,
                       plainer: &mut dyn FnMut(&TextStyle) -> f32|
         -> Result<u16, FontError> {
            match fixed_px {
                Some(px) => Ok(px),
                None => {
                    let raw = base_px * plainer(style);
                    Self::quantize_px(raw).map_err(|_| FontError::InvalidPx(raw))
                }
            }
        };
        let n = paragraph.len();
        if n == 0 {
            return Ok(Vec::new());
        }
        let mut pxs: Vec<u16> = Vec::with_capacity(n);
        for &(_, style) in paragraph {
            pxs.push(resolve(&style, plainer)?);
        }
        let mut text = String::new();
        let mut char_bytes: Vec<usize> = Vec::with_capacity(n + 1);
        for &(ch, _) in paragraph {
            char_bytes.push(text.len());
            text.push(ch);
        }
        char_bytes.push(text.len());
        let base = bidi::bidi_base_direction(&text);
        let runs = bidi::logical_runs(&text, base);
        let mut atoms: Vec<TextAtom> = paragraph
            .iter()
            .enumerate()
            .map(|(index, &(ch, style))| TextAtom {
                ch,
                style,
                px: pxs[index],
                glyphs: Vec::new(),
                width: 0.0,
            })
            .collect();
        for run in &runs {
            let run_start = byte_to_char_index(&char_bytes, run.range.start);
            let run_end = byte_to_char_index(&char_bytes, run.range.end);
            let mut start = run_start;
            while start < run_end {
                let px = pxs[start];
                let face = self.face_for_char(paragraph[start].0);
                let mut end = start + 1;
                while end < run_end
                    && pxs[end] == px
                    && self.face_for_char(paragraph[end].0) == face
                {
                    end += 1;
                }
                let mut segment = String::new();
                let mut ranges: Vec<(usize, usize)> = Vec::with_capacity(end - start);
                for &(ch, _) in &paragraph[start..end] {
                    let begin = segment.len();
                    segment.push(ch);
                    ranges.push((begin, segment.len()));
                }
                let raw = self.shape_raw_face(face, &segment, px, run.direction)?;
                for glyph in raw {
                    let cluster = (glyph.cluster as usize).min(segment.len().saturating_sub(1));
                    let index = ranges
                        .partition_point(|&(begin, _)| begin <= cluster)
                        .saturating_sub(1)
                        .min(ranges.len() - 1);
                    let atom = &mut atoms[start + index];
                    atom.width += glyph.x_advance;
                    atom.glyphs.push(glyph);
                }
                start = end;
            }
        }
        Ok(atoms)
    }

    /// Builds a [`ShapedLine`] from atoms already in visual left-to-right
    /// order, rasterizing every glyph into the shared atlas.
    fn shaped_line_from_atoms(
        &mut self,
        atoms: &[TextAtom],
        px_q: u16,
    ) -> Result<ShapedLine, FontError> {
        let raw: Vec<RawGlyph> = atoms
            .iter()
            .flat_map(|atom| atom.glyphs.iter().copied())
            .collect();
        self.shaped_line_from_raw(&raw, px_q)
    }

    /// Shapes one styled display line (no `\n`) and returns glyph positions,
    /// per-character visual boxes and caret boundary positions. See
    /// [`LineLayout`].
    pub(crate) fn layout_styled_line(
        &self,
        chars: &[LayoutChar],
        px: f32,
        base: BidiDirection,
    ) -> Result<LineLayout, FontError> {
        let px_q = Self::quantize_px(px)?;
        let (ascent, _descent, line_height) = self.line_box(px_q);
        let n = chars.len();
        if n == 0 {
            return Ok(LineLayout {
                glyphs: Vec::new(),
                width: 0.0,
                ascent,
                line_height,
                px: f32::from(px_q),
                char_count: 0,
                boundary_x: vec![0.0],
                char_box: Vec::new(),
            });
        }
        let mut text = String::new();
        let mut char_bytes: Vec<usize> = Vec::with_capacity(n + 1);
        for item in chars {
            char_bytes.push(text.len());
            text.push(item.ch);
        }
        char_bytes.push(text.len());
        let logical_runs = bidi::logical_runs(&text, base);
        let mut char_dir = vec![BidiDirection::Ltr; n];
        let mut runs: Vec<CharRun> = Vec::with_capacity(logical_runs.len());
        for run in &logical_runs {
            let start = byte_to_char_index(&char_bytes, run.range.start);
            let end = byte_to_char_index(&char_bytes, run.range.end);
            for dir in &mut char_dir[start..end] {
                *dir = run.direction;
            }
            runs.push(CharRun {
                start,
                end,
                direction: run.direction,
            });
        }
        let visual_order: Vec<usize> = if base == BidiDirection::Rtl {
            (0..runs.len()).rev().collect()
        } else {
            (0..runs.len()).collect()
        };
        let mut glyphs: Vec<LaidGlyph> = Vec::new();
        let mut run_boxes: Vec<RunBox> = vec![RunBox { x: 0.0, width: 0.0 }; runs.len()];
        let mut pen = 0.0f32;
        for &run_index in &visual_order {
            let run = &runs[run_index];
            let run_x = pen;
            // Split the logical run into shaping segments by (tag, face).
            let mut segments: Vec<(usize, usize, u8, u16)> = Vec::new();
            let mut index = run.start;
            while index < run.end {
                let tag = chars[index].tag;
                let face = self.face_for_char(chars[index].ch);
                let mut end = index + 1;
                while end < run.end
                    && chars[end].tag == tag
                    && self.face_for_char(chars[end].ch) == face
                {
                    end += 1;
                }
                segments.push((index, end, tag, face));
                index = end;
            }
            if run.direction == BidiDirection::Rtl {
                segments.reverse();
            }
            let mut run_pen = run_x;
            for (seg_start, seg_end, tag, face) in segments {
                let seg_byte_start = char_bytes[seg_start];
                let seg_byte_end = char_bytes[seg_end];
                let seg_text = &text[seg_byte_start..seg_byte_end];
                let raw = self.shape_raw_face(face, seg_text, px_q, run.direction)?;
                let seg_bytes: Vec<usize> = (seg_start..=seg_end)
                    .map(|char_index| char_bytes[char_index] - seg_byte_start)
                    .collect();
                let mut cluster_starts: Vec<usize> = raw
                    .iter()
                    .map(|glyph| (glyph.cluster as usize).min(seg_text.len()))
                    .collect();
                cluster_starts.sort_unstable();
                cluster_starts.dedup();
                let seg_chars = seg_end - seg_start;
                for glyph in raw {
                    let cluster_byte = (glyph.cluster as usize).min(seg_text.len());
                    let local = seg_bytes
                        .partition_point(|&offset| offset <= cluster_byte)
                        .saturating_sub(1)
                        .min(seg_chars.saturating_sub(1));
                    let char_start = seg_start + local;
                    let cluster_end = cluster_starts
                        .iter()
                        .find(|&&offset| offset > cluster_byte)
                        .copied()
                        .unwrap_or(seg_text.len());
                    let end_local = seg_bytes.partition_point(|&offset| offset < cluster_end);
                    let char_end = (seg_start + end_local.max(local + 1)).min(seg_end);
                    glyphs.push(LaidGlyph {
                        face,
                        gid: glyph.gid,
                        x: run_pen,
                        x_offset: glyph.x_offset,
                        y_offset: glyph.y_offset,
                        advance: glyph.x_advance,
                        tag,
                        char_start,
                        char_end,
                    });
                    run_pen += glyph.x_advance;
                }
            }
            run_boxes[run_index] = RunBox {
                x: run_x,
                width: run_pen - run_x,
            };
            pen = run_pen;
        }
        let width = pen;
        // Per-character visual boxes: each glyph's advance is shared by the
        // characters of its cluster (right-to-left inside RTL clusters).
        let mut box_left = vec![f32::INFINITY; n];
        let mut box_right = vec![f32::NEG_INFINITY; n];
        for glyph in &glyphs {
            let start = glyph.char_start.min(n - 1);
            let end = glyph.char_end.min(n).max(start + 1);
            let count = (end - start) as f32;
            let step = glyph.advance / count;
            let dir = char_dir[start];
            for offset in 0..(end - start) {
                let (left, right) = if dir == BidiDirection::Ltr {
                    let offset_f = offset as f32;
                    (glyph.x + step * offset_f, glyph.x + step * (offset_f + 1.0))
                } else {
                    let offset_f = offset as f32;
                    (
                        glyph.x + glyph.advance - step * (offset_f + 1.0),
                        glyph.x + glyph.advance - step * offset_f,
                    )
                };
                let target = start + offset;
                if left < box_left[target] {
                    box_left[target] = left;
                }
                if right > box_right[target] {
                    box_right[target] = right;
                }
            }
        }
        for index in 0..n {
            if !box_left[index].is_finite() || !box_right[index].is_finite() {
                let position = if index == 0 {
                    0.0
                } else {
                    box_right[index - 1].max(0.0)
                };
                box_left[index] = position;
                box_right[index] = position;
            }
        }
        let char_box: Vec<(f32, f32)> = (0..n).map(|i| (box_left[i], box_right[i])).collect();
        let mut char_run = vec![0usize; n];
        for (run_index, run) in runs.iter().enumerate() {
            for slot in &mut char_run[run.start..run.end] {
                *slot = run_index;
            }
        }
        let mut boundary_x = vec![0.0f32; n + 1];
        {
            let run = &run_boxes[char_run[0]];
            boundary_x[0] = if char_dir[0] == BidiDirection::Ltr {
                run.x
            } else {
                run.x + run.width
            };
        }
        for index in 1..n {
            let left_run = char_run[index - 1];
            let right_run = char_run[index];
            if left_run == right_run {
                boundary_x[index] = if char_dir[index] == BidiDirection::Ltr {
                    char_box[index].0
                } else {
                    char_box[index - 1].0
                };
            } else {
                // At a run transition the caret sits at the start edge of the
                // run that starts with character `index`: the left edge of an
                // LTR run, the right edge of an RTL run.
                let run = &run_boxes[right_run];
                boundary_x[index] = if char_dir[index] == BidiDirection::Ltr {
                    run.x
                } else {
                    run.x + run.width
                };
            }
        }
        {
            let last = n - 1;
            let run = &run_boxes[char_run[last]];
            boundary_x[n] = if char_dir[last] == BidiDirection::Ltr {
                run.x + run.width
            } else {
                run.x
            };
        }
        Ok(LineLayout {
            glyphs,
            width,
            ascent,
            line_height,
            px: f32::from(px_q),
            char_count: n,
            boundary_x,
            char_box,
        })
    }
}

/// One directional run mapped to character indices, used while laying out a
/// styled line.
struct CharRun {
    start: usize,
    end: usize,
    direction: BidiDirection,
}

/// Horizontal placement of one directional run on a laid-out line.
#[derive(Clone, Copy)]
struct RunBox {
    x: f32,
    width: f32,
}

/// One character of a styled display line handed to
/// [`Engine::layout_styled_line`].
#[derive(Clone, Copy, Debug)]
pub(crate) struct LayoutChar {
    /// Character to shape and draw (never `\n`; callers replace line breaks).
    pub(crate) ch: char,
    /// Caller-defined style tag (for example `0` for committed text and `1`
    /// for IME preedit); glyphs remember the tag so callers can color them.
    pub(crate) tag: u8,
}

/// One shaped glyph of a [`LineLayout`], positioned from the line's left edge.
#[derive(Clone, Copy, Debug)]
pub(crate) struct LaidGlyph {
    /// Face index in the family (`0` is the primary face).
    pub(crate) face: u16,
    /// Glyph id in that face.
    pub(crate) gid: u16,
    /// Pen x of the glyph relative to the line's left edge, in pixels.
    pub(crate) x: f32,
    /// Horizontal draw offset from the pen, in pixels.
    pub(crate) x_offset: f32,
    /// Vertical draw offset subtracted from the baseline, in pixels.
    pub(crate) y_offset: f32,
    /// Pen advance in pixels.
    pub(crate) advance: f32,
    /// Style tag copied from the glyph's source character.
    pub(crate) tag: u8,
    /// First display character index covered by the glyph's cluster.
    pub(crate) char_start: usize,
    /// Display character index one past the glyph's cluster.
    pub(crate) char_end: usize,
}

/// Result of shaping one editable display line with caret geometry.
#[derive(Clone, Debug)]
pub(crate) struct LineLayout {
    /// Glyphs in visual left-to-right order.
    pub(crate) glyphs: Vec<LaidGlyph>,
    /// Total advance width of the line in pixels.
    pub(crate) width: f32,
    /// Distance from the line top to the baseline.
    pub(crate) ascent: f32,
    /// Total line height (`1.25 * quantized px`).
    pub(crate) line_height: f32,
    /// Quantized pixel size.
    pub(crate) px: f32,
    /// Number of display characters (equals `boundary_x.len() - 1`).
    pub(crate) char_count: usize,
    /// Visual x of every display character boundary `0..=char_count`,
    /// relative to the line's left edge.
    pub(crate) boundary_x: Vec<f32>,
    /// Visual box `(left, right)` of every display character.
    pub(crate) char_box: Vec<(f32, f32)>,
}

/// Raw shaped glyph before atlas lookup.
#[derive(Clone, Copy, Debug)]
pub(crate) struct RawGlyph {
    pub(crate) face: u16,
    pub(crate) gid: u16,
    pub(crate) cluster: u32,
    pub(crate) x_advance: f32,
    pub(crate) x_offset: f32,
    pub(crate) y_offset: f32,
}

/// One styled character with the glyphs shaped for it, used by the line
/// breaker shared between plain and rich Unicode layout.
#[derive(Clone, Debug)]
pub(crate) struct TextAtom {
    pub(crate) ch: char,
    pub(crate) style: TextStyle,
    pub(crate) px: u16,
    pub(crate) glyphs: Vec<RawGlyph>,
    pub(crate) width: f32,
}

/// One wrapped line of atoms and its advance width (trailing spaces dropped).
#[derive(Clone, Debug)]
pub(crate) struct WrappedAtoms {
    pub(crate) atoms: Vec<TextAtom>,
    pub(crate) width: f32,
}

/// Reorders the logical-order atoms of one wrapped line into visual
/// left-to-right order for the paragraph `base` direction. Atoms inside an
/// RTL run are reversed; runs of an RTL paragraph are already reversed by
/// [`bidi::visual_runs`].
pub(crate) fn reorder_line_atoms(atoms: &mut Vec<TextAtom>, base: BidiDirection) {
    if atoms.len() <= 1 {
        return;
    }
    let text: String = atoms.iter().map(|atom| atom.ch).collect();
    let mut starts: Vec<usize> = Vec::with_capacity(atoms.len() + 1);
    let mut offset = 0usize;
    for atom in atoms.iter() {
        starts.push(offset);
        offset += atom.ch.len_utf8();
    }
    starts.push(offset);
    let visual = bidi::visual_runs(&text, base);
    let mut order: Vec<usize> = Vec::with_capacity(atoms.len());
    for run in &visual {
        let start = starts[..atoms.len()].partition_point(|&value| value < run.range.start);
        let end = starts[..atoms.len()].partition_point(|&value| value < run.range.end);
        if run.direction == BidiDirection::Ltr {
            order.extend(start..end);
        } else {
            order.extend((start..end).rev());
        }
    }
    if order.len() != atoms.len() {
        return;
    }
    let old = std::mem::take(atoms);
    for index in order {
        if let Some(atom) = old.get(index) {
            atoms.push(atom.clone());
        }
    }
}

/// Caller-supplied font face with shaping, glyph rasterization and an R8
/// atlas.
///
/// See the [module documentation](self) for the atlas layout, cache limits
/// and layout simplifications.
pub struct FontFace {
    engine: Engine,
}

impl fmt::Debug for FontFace {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("FontFace")
            .field("name", &self.engine.name())
            .field("face_index", &self.engine.face_index())
            .field("page_size", &self.engine.page_size)
            .field("version", &self.engine.version)
            .field("cached_glyphs", &self.engine.slots.len())
            .field("cache_capacity", &self.engine.cache_capacity)
            .finish()
    }
}

impl FontFace {
    /// Parses `data` as face `face_index` with the default 1024x1024 atlas
    /// page.
    ///
    /// Empty buffers, buffers larger than [`MAX_FONT_BYTES`] and bytes that
    /// are not a valid font face at `face_index` are rejected with a
    /// [`FontError`]; parsing never panics. The face index selects one face of
    /// a TrueType/OpenType collection.
    pub fn from_bytes(data: Vec<u8>, face_index: u32) -> Result<Self, FontError> {
        Self::from_bytes_with_page_size(data, face_index, DEFAULT_PAGE_SIZE)
    }

    /// Like [`FontFace::from_bytes`] with a custom square atlas `page_size`.
    ///
    /// `page_size` must be a power of two in `64..=4096`; otherwise
    /// [`FontError::InvalidPageSize`] is returned.
    pub fn from_bytes_with_page_size(
        data: Vec<u8>,
        face_index: u32,
        page_size: u32,
    ) -> Result<Self, FontError> {
        let engine = Engine::new_single(data, face_index, page_size)?;
        Ok(Self { engine })
    }

    /// Family/full name reported by the font, when it has one.
    pub fn name(&self) -> Option<&str> {
        self.engine.name()
    }

    /// Face index this instance was created with.
    pub fn face_index(&self) -> u32 {
        self.engine.face_index()
    }

    /// Atlas page edge length in pixels.
    pub fn page_size(&self) -> u32 {
        self.engine.page_size
    }

    /// Maximum number of cached glyph slots.
    pub fn cache_capacity(&self) -> usize {
        self.engine.cache_capacity
    }

    /// Changes the glyph cache entry limit (minimum 1).
    ///
    /// Shrinking below the current number of cached glyphs keeps them; new
    /// glyphs are rejected with [`FontError::GlyphCacheFull`] until the cache
    /// has room again. Existing slots are never evicted.
    pub fn set_cache_capacity(&mut self, capacity: usize) {
        self.engine.cache_capacity = capacity.max(1);
    }

    /// Number of glyph slots currently cached.
    pub fn glyph_cache_len(&self) -> usize {
        self.engine.slots.len()
    }

    /// Number of glyphs in the loaded face.
    pub fn glyph_count(&self) -> u16 {
        self.engine.glyph_count()
    }

    /// Whether this face's Unicode map contains a glyph for `ch`.
    pub fn has_glyph(&self, ch: char) -> bool {
        self.engine.has_glyph(ch)
    }

    /// Borrowed view of the R8 coverage atlas: pixels, dimensions and version.
    ///
    /// Pixels are row-major, top-left origin, `0..=255` coverage. `version`
    /// starts at `0` and increases by one every time pixels change (a blank
    /// glyph such as a space does not change pixels or the version).
    pub fn glyph_atlas(&self) -> GlyphAtlas<'_> {
        self.engine.glyph_atlas()
    }

    /// Current atlas version (see [`FontFace::glyph_atlas`]).
    pub fn atlas_version(&self) -> u64 {
        self.engine.atlas_version()
    }

    /// Cached slot of `(glyph_id, px)`, if it has been rasterized already.
    ///
    /// `px` is quantized like in the shaping calls; invalid sizes return
    /// `None`. Out-of-range glyph ids are looked up as glyph `0`.
    pub fn glyph_slot(&self, glyph_id: u16, px: f32) -> Option<GlyphSlot> {
        self.engine.glyph_slot_in(0, glyph_id, px)
    }

    /// Returns the cached slot of `glyph_id` at `px`, rasterizing it into the
    /// atlas on first use.
    ///
    /// Glyph ids at or beyond [`FontFace::glyph_count`] are treated as glyph
    /// `0` (`.notdef`). Already cached glyphs are returned as-is without
    /// touching the atlas. See [`FontFace::rasterize_glyph`].
    pub fn ensure_glyph(&mut self, glyph_id: u16, px: f32) -> Result<GlyphSlot, FontError> {
        self.rasterize_glyph(glyph_id, px)
    }

    /// Rasterizes `glyph_id` at `px` into the atlas once and caches its
    /// [`GlyphSlot`].
    ///
    /// The pixel size is rounded to the nearest integer and clamped into
    /// `1..=MAX_GLYPH_PX` (512); non-finite or non-positive sizes return
    /// [`FontError::InvalidPx`]. A glyph whose bitmap does not fit the atlas
    /// page returns [`FontError::GlyphTooLarge`]; when the page has no room
    /// left, or the cache is at capacity, nothing is written and
    /// [`FontError::AtlasFull`] / [`FontError::GlyphCacheFull`] is returned.
    pub fn rasterize_glyph(&mut self, glyph_id: u16, px: f32) -> Result<GlyphSlot, FontError> {
        let px = Engine::quantize_px(px)?;
        let glyph_id = self.engine.normalize_glyph(0, glyph_id);
        self.engine.ensure_glyph_quantized(0, glyph_id, px)
    }

    /// Line height in pixels for `px`: always `1.25 * quantized_px`.
    pub fn line_height(&self, px: f32) -> Result<f32, FontError> {
        self.engine.line_height(px)
    }

    /// Shapes one line of `text` at `px` pixels and returns its glyphs with
    /// atlas references and vertical metrics.
    ///
    /// The line is decomposed into simplified bidi runs (see the [module
    /// documentation](self)) and each run is shaped by `rustybuzz` in its
    /// writing direction, so kerning, ligatures, script substitutions and RTL
    /// reordering come from the font's OpenType tables. The returned glyphs
    /// are in visual left-to-right order. `\n` and `\r` are laid out as
    /// spaces: use [`FontFace::layout_wrapped`] for multi-line text. Every
    /// shaped glyph is rasterized into the atlas on first use; repeated calls
    /// with the same text reuse the cache and leave the atlas untouched.
    ///
    /// Vertical metrics: `line_height` is `1.25 * px`; `ascent` and `descent`
    /// split that height in the font's own ascent/descent proportion (falling
    /// back to `px` and `0.25 * px` when the font has no usable line metrics).
    /// Characters not covered by the font shape to glyph `0` (`.notdef`) and
    /// increment [`ShapedLine::missing_glyphs`].
    pub fn shape_line(&mut self, text: &str, px: f32) -> Result<ShapedLine, FontError> {
        self.engine.shape_line(text, px)
    }

    /// Greedily wraps `text` into shaped lines no wider than `max_width`
    /// pixels at `px` pixels.
    ///
    /// Breaking rules:
    ///
    /// * `\n` starts a new line; an empty paragraph still yields one empty
    ///   [`ShapedLine`] carrying the line height;
    /// * `\r` characters are ignored;
    /// * runs of spaces are preferred break points and trailing spaces of a
    ///   line are dropped (not drawn, measured or counted);
    /// * ASCII punctuation (`.,;:!?)]}`) ends a breakable chunk, so a line may
    ///   break after punctuation when the next chunk does not fit;
    /// * every non-ASCII non-space character is its own breakable unit, so CJK
    ///   text wraps per character;
    /// * an ASCII word wider than the whole line is broken per character;
    /// * a single unbreakable unit wider than `max_width` still occupies its
    ///   own line.
    ///
    /// Wrapping operates on logical text; each resulting line is reordered
    /// into visual left-to-right order with the simplified bidi rules (using
    /// the paragraph's base direction), and its glyphs are returned in that
    /// visual order.
    ///
    /// Empty `text` returns an empty vector. `max_width` must be finite and
    /// greater than zero, or `+infinity` for no wrapping; `NaN`, negative and
    /// zero values return [`FontError::InvalidMaxWidth`]. Line widths are the
    /// sums of glyph `x_advance` values as reported by `rustybuzz` for the
    /// paragraph's shaping runs. Every glyph of the returned lines is
    /// rasterized into the atlas.
    pub fn layout_wrapped(
        &mut self,
        text: &str,
        max_width: f32,
        px: f32,
    ) -> Result<Vec<ShapedLine>, FontError> {
        self.engine.layout_wrapped(text, max_width, px)
    }

    /// Size `[widest_line, total_height]` that [`FontFace::layout_wrapped`]
    /// would produce for `text`, without rasterizing or touching the atlas.
    ///
    /// Uses the same shaping, breaking rules and argument validation as
    /// [`FontFace::layout_wrapped`]; empty `text` returns `[0.0, 0.0]`.
    pub fn measure_wrapped(
        &mut self,
        text: &str,
        max_width: f32,
        px: f32,
    ) -> Result<[f32; 2], FontError> {
        self.engine.measure_wrapped(text, max_width, px)
    }

    /// Shared engine access for the canvas and toolkit layers.
    pub(crate) fn engine_mut(&mut self) -> &mut Engine {
        &mut self.engine
    }
}

/// A primary font with fallback faces that all share one glyph atlas page.
///
/// Build a family with [`FontFamily::new`] / [`FontFamily::from_faces`] and
/// [`FontFamily::add_fallback`]. The primary face supplies line metrics, the
/// atlas page size and the cache capacity; every face's glyphs are rasterized
/// into that single page and cached together, so a canvas still emits one
/// glyph layer sampling one [`UiAtlasPage`](crate::UiAtlasPage).
///
/// Per character, the first face whose Unicode map contains it is used to
/// shape the run segment (the primary wins when several faces contain the
/// character); characters no face contains use the primary face and shape to
/// glyph `0` (`.notdef`). Text is split into segments per face and shaped by
/// each face's `rustybuzz` tables, together with the simplified bidi run
/// decomposition described in the [module documentation](self).
pub struct FontFamily {
    engine: Engine,
}

impl fmt::Debug for FontFamily {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("FontFamily")
            .field("name", &self.engine.name())
            .field("face_count", &self.engine.faces.len())
            .field("page_size", &self.engine.page_size)
            .field("version", &self.engine.version)
            .field("cached_glyphs", &self.engine.slots.len())
            .field("cache_capacity", &self.engine.cache_capacity)
            .finish()
    }
}

impl FontFamily {
    /// Creates a family with `primary` as its first (primary) face.
    ///
    /// The family keeps the primary's atlas buffer, page size, cache
    /// capacity and existing cached glyphs.
    pub fn new(primary: FontFace) -> Self {
        Self {
            engine: primary.engine,
        }
    }

    /// Creates a family from a primary face and fallback faces in priority
    /// order, equivalent to [`FontFamily::new`] followed by
    /// [`FontFamily::add_fallback`] for every fallback.
    pub fn from_faces(primary: FontFace, fallbacks: impl IntoIterator<Item = FontFace>) -> Self {
        let mut family = Self::new(primary);
        for face in fallbacks {
            family.add_fallback(face);
        }
        family
    }

    /// Appends `face` as the next fallback face (lowest priority among the
    /// existing faces).
    ///
    /// Only the face's font data joins the family: all of its glyphs are
    /// rasterized into the family's single shared atlas page using the
    /// primary face's page size and cache capacity. The fallback's own atlas
    /// buffer and cache limit are discarded.
    pub fn add_fallback(&mut self, face: FontFace) {
        self.engine.absorb_face(face);
    }

    /// Number of faces in the family (primary plus fallbacks).
    pub fn face_count(&self) -> usize {
        self.engine.faces.len()
    }

    /// Family/full name of the primary face, when it has one.
    pub fn name(&self) -> Option<&str> {
        self.engine.name()
    }

    /// Face index the primary face was created with.
    pub fn face_index(&self) -> u32 {
        self.engine.face_index()
    }

    /// Atlas page edge length in pixels (from the primary face).
    pub fn page_size(&self) -> u32 {
        self.engine.page_size
    }

    /// Maximum number of cached glyph slots shared by all faces.
    pub fn cache_capacity(&self) -> usize {
        self.engine.cache_capacity
    }

    /// Changes the shared glyph cache entry limit (minimum 1).
    pub fn set_cache_capacity(&mut self, capacity: usize) {
        self.engine.cache_capacity = capacity.max(1);
    }

    /// Number of glyph slots currently cached across all faces.
    pub fn glyph_cache_len(&self) -> usize {
        self.engine.slots.len()
    }

    /// Number of glyphs in the primary face.
    pub fn glyph_count(&self) -> u16 {
        self.engine.glyph_count()
    }

    /// Whether any face in the family maps `ch` to a glyph.
    pub fn has_glyph(&self, ch: char) -> bool {
        self.engine.family_has_glyph(ch)
    }

    /// Index of the first face whose Unicode map contains `ch`; `0` (the
    /// primary) when no face contains it.
    pub fn face_for_char(&self, ch: char) -> usize {
        self.engine.face_for_char_index(ch)
    }

    /// Borrowed view of the shared R8 coverage atlas.
    pub fn glyph_atlas(&self) -> GlyphAtlas<'_> {
        self.engine.glyph_atlas()
    }

    /// Current shared atlas version.
    pub fn atlas_version(&self) -> u64 {
        self.engine.atlas_version()
    }

    /// Cached slot of `(glyph_id, px)` in the primary face, if rasterized.
    pub fn glyph_slot(&self, glyph_id: u16, px: f32) -> Option<GlyphSlot> {
        self.engine.glyph_slot_in(0, glyph_id, px)
    }

    /// Cached slot of `(glyph_id, px)` in the face at `face_index`.
    pub fn glyph_slot_in(&self, face_index: usize, glyph_id: u16, px: f32) -> Option<GlyphSlot> {
        self.engine.glyph_slot_in(face_index, glyph_id, px)
    }

    /// Returns the cached slot of `glyph_id` at `px` in the primary face,
    /// rasterizing it into the shared atlas on first use.
    pub fn ensure_glyph(&mut self, glyph_id: u16, px: f32) -> Result<GlyphSlot, FontError> {
        self.rasterize_glyph(glyph_id, px)
    }

    /// Rasterizes `glyph_id` at `px` into the shared atlas once and caches it
    /// as belonging to the primary face. See [`FontFace::rasterize_glyph`].
    pub fn rasterize_glyph(&mut self, glyph_id: u16, px: f32) -> Result<GlyphSlot, FontError> {
        let px = Engine::quantize_px(px)?;
        let glyph_id = self.engine.normalize_glyph(0, glyph_id);
        self.engine.ensure_glyph_quantized(0, glyph_id, px)
    }

    /// Rasterizes `glyph_id` of the face at `face_index` into the shared
    /// atlas once and caches it. Out-of-range face indexes use the primary
    /// face.
    pub fn rasterize_glyph_in(
        &mut self,
        face_index: usize,
        glyph_id: u16,
        px: f32,
    ) -> Result<GlyphSlot, FontError> {
        let px = Engine::quantize_px(px)?;
        let face = u16::try_from(face_index).unwrap_or(0);
        let glyph_id = self.engine.normalize_glyph(face, glyph_id);
        self.engine.ensure_glyph_quantized(face, glyph_id, px)
    }

    /// Line height in pixels for `px` (`1.25 * quantized_px`), using the
    /// primary face's metrics for the whole family.
    pub fn line_height(&self, px: f32) -> Result<f32, FontError> {
        self.engine.line_height(px)
    }

    /// Shapes one line of `text` at `px`, using per-character font fallback
    /// and simplified bidi run reordering. Glyphs are returned in visual
    /// left-to-right order and all reference the shared atlas page.
    pub fn shape_line(&mut self, text: &str, px: f32) -> Result<ShapedLine, FontError> {
        self.engine.shape_line(text, px)
    }

    /// Greedily wraps `text` with per-character font fallback and simplified
    /// bidi reordering. Same breaking rules and errors as
    /// [`FontFace::layout_wrapped`].
    pub fn layout_wrapped(
        &mut self,
        text: &str,
        max_width: f32,
        px: f32,
    ) -> Result<Vec<ShapedLine>, FontError> {
        self.engine.layout_wrapped(text, max_width, px)
    }

    /// Size `[widest_line, total_height]` that
    /// [`FontFamily::layout_wrapped`] would produce, without rasterizing.
    pub fn measure_wrapped(
        &mut self,
        text: &str,
        max_width: f32,
        px: f32,
    ) -> Result<[f32; 2], FontError> {
        self.engine.measure_wrapped(text, max_width, px)
    }

    /// Shared engine access for the canvas and toolkit layers.
    pub(crate) fn engine_mut(&mut self) -> &mut Engine {
        &mut self.engine
    }
}

/// Validates a wrap width: `+infinity` means no wrapping, finite values must
/// be greater than zero.
fn validate_max_width(max_width: f32) -> Result<f32, FontError> {
    if max_width.is_nan() || max_width <= 0.0 {
        Err(FontError::InvalidMaxWidth(max_width))
    } else {
        Ok(max_width)
    }
}

/// Maps a byte offset on a character boundary to its character index using
/// the per-character byte offsets recorded while building the string.
fn byte_to_char_index(char_bytes: &[usize], byte: usize) -> usize {
    char_bytes
        .partition_point(|&offset| offset < byte)
        .min(char_bytes.len().saturating_sub(1))
}

/// A breakable chunk inside one paragraph.
enum Token {
    /// A run of space atoms.
    Spaces(Vec<TextAtom>),
    /// Either a maximal run of ASCII non-space atoms (optionally ending after
    /// punctuation) or a single non-ASCII non-space atom.
    Word(Vec<TextAtom>),
}

/// Whether an ASCII punctuation character ends a breakable chunk, giving a
/// preferred break opportunity after it.
fn is_break_after_punctuation(ch: char) -> bool {
    matches!(ch, ',' | '.' | ';' | ':' | '!' | '?' | ')' | ']' | '}')
}

fn tokenize_atoms(atoms: Vec<TextAtom>) -> Vec<Token> {
    let mut tokens = Vec::new();
    let mut iter = atoms.into_iter().peekable();
    while let Some(atom) = iter.next() {
        if atom.ch == ' ' {
            let mut run = vec![atom];
            while matches!(iter.peek(), Some(next) if next.ch == ' ') {
                if let Some(next) = iter.next() {
                    run.push(next);
                }
            }
            tokens.push(Token::Spaces(run));
        } else if atom.ch.is_ascii() {
            let mut run = vec![atom];
            loop {
                let break_after = run
                    .last()
                    .is_some_and(|last| is_break_after_punctuation(last.ch));
                let continue_run = match iter.peek() {
                    Some(next) if next.ch != ' ' && next.ch.is_ascii() => {
                        !(break_after && next.ch.is_ascii_alphanumeric())
                    }
                    _ => false,
                };
                if !continue_run {
                    break;
                }
                if let Some(next) = iter.next() {
                    run.push(next);
                }
            }
            tokens.push(Token::Word(run));
        } else {
            tokens.push(Token::Word(vec![atom]));
        }
    }
    tokens
}

fn finish_wrapped_line(
    lines: &mut Vec<WrappedAtoms>,
    current: &mut Vec<TextAtom>,
    current_width: &mut f32,
) {
    while matches!(current.last(), Some(atom) if atom.ch == ' ') {
        current.pop();
    }
    let width = current.iter().map(|atom| atom.width).sum();
    lines.push(WrappedAtoms {
        atoms: std::mem::take(current),
        width,
    });
    *current_width = 0.0;
}

/// Greedily wraps atoms to `max_width` pixels.
///
/// See [`FontFace::layout_wrapped`] for the exact rules. The returned vector
/// always has at least one line (an empty atom list yields one empty line).
pub(crate) fn wrap_atoms(atoms: Vec<TextAtom>, max_width: f32) -> Vec<WrappedAtoms> {
    let limit = if max_width.is_finite() {
        max_width.max(0.0)
    } else {
        f32::INFINITY
    };
    let mut lines = Vec::new();
    let mut current: Vec<TextAtom> = Vec::new();
    let mut current_width = 0.0f32;

    for token in tokenize_atoms(atoms) {
        match token {
            Token::Spaces(spaces) => {
                let width: f32 = spaces.iter().map(|atom| atom.width).sum();
                if current_width + width <= limit + FIT_EPSILON {
                    current.extend(spaces);
                    current_width += width;
                } else if !current.is_empty() {
                    // The spaces do not fit at the end of this line: break
                    // here and drop them instead of carrying them over.
                    finish_wrapped_line(&mut lines, &mut current, &mut current_width);
                }
            }
            Token::Word(word) => {
                let width: f32 = word.iter().map(|atom| atom.width).sum();
                if current_width + width <= limit + FIT_EPSILON {
                    current.extend(word);
                    current_width += width;
                    continue;
                }
                if !current.is_empty() {
                    finish_wrapped_line(&mut lines, &mut current, &mut current_width);
                }
                if width <= limit + FIT_EPSILON || word.len() == 1 {
                    current_width += width;
                    current.extend(word);
                } else {
                    // A word wider than a whole line breaks per atom.
                    for atom in word {
                        if !current.is_empty() && current_width + atom.width > limit + FIT_EPSILON {
                            finish_wrapped_line(&mut lines, &mut current, &mut current_width);
                        }
                        current_width += atom.width;
                        current.push(atom);
                    }
                }
            }
        }
    }
    finish_wrapped_line(&mut lines, &mut current, &mut current_width);
    lines
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_empty_malformed_and_oversized_fonts() {
        assert_eq!(
            FontFace::from_bytes(Vec::new(), 0).unwrap_err(),
            FontError::EmptyFontData
        );
        assert!(matches!(
            FontFace::from_bytes(b"not a font".to_vec(), 0).unwrap_err(),
            FontError::InvalidFont { face_index: 0, .. }
        ));
        assert!(matches!(
            FontFace::from_bytes(b"not a font".to_vec(), 7).unwrap_err(),
            FontError::InvalidFont { face_index: 7, .. }
        ));
        let huge = vec![0u8; MAX_FONT_BYTES + 1];
        assert_eq!(
            FontFace::from_bytes(huge, 0).unwrap_err(),
            FontError::FontTooLarge {
                bytes: MAX_FONT_BYTES + 1,
                limit: MAX_FONT_BYTES,
            }
        );
    }

    #[test]
    fn rejects_invalid_page_sizes() {
        for size in [0, 1, 32, 100, 1000, 8192] {
            assert_eq!(
                FontFace::from_bytes_with_page_size(vec![1, 2, 3], 0, size).unwrap_err(),
                FontError::InvalidPageSize(size)
            );
        }
    }

    #[test]
    fn pixel_quantization_rejects_invalid_sizes_and_clamps() {
        assert_eq!(
            Engine::quantize_px(0.0).unwrap_err(),
            FontError::InvalidPx(0.0)
        );
        assert!(matches!(
            Engine::quantize_px(-3.0).unwrap_err(),
            FontError::InvalidPx(_)
        ));
        assert!(matches!(
            Engine::quantize_px(f32::NAN).unwrap_err(),
            FontError::InvalidPx(_)
        ));
        assert!(matches!(
            Engine::quantize_px(f32::INFINITY).unwrap_err(),
            FontError::InvalidPx(_)
        ));
        assert_eq!(Engine::quantize_px(0.2), Ok(1));
        assert_eq!(Engine::quantize_px(16.0), Ok(16));
        assert_eq!(Engine::quantize_px(16.6), Ok(17));
        assert_eq!(Engine::quantize_px(10_000.0), Ok(MAX_GLYPH_PX));
    }

    #[test]
    fn wrap_width_validation_accepts_positive_and_infinity() {
        assert_eq!(validate_max_width(64.0), Ok(64.0));
        assert_eq!(validate_max_width(f32::INFINITY), Ok(f32::INFINITY));
        assert!(matches!(
            validate_max_width(0.0).unwrap_err(),
            FontError::InvalidMaxWidth(_)
        ));
        assert!(matches!(
            validate_max_width(-1.0).unwrap_err(),
            FontError::InvalidMaxWidth(_)
        ));
        assert!(matches!(
            validate_max_width(f32::NAN).unwrap_err(),
            FontError::InvalidMaxWidth(_)
        ));
    }
}
