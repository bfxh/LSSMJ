//! Unicode text support for the LSSMJ UI: font shaping, rasterization and
//! atlas drawing.
//!
//! * [`font`] contains [`FontFace`], the caller-supplied font wrapper that
//!   shapes lines with `rustybuzz`, rasterizes glyphs with `fontdue` into an
//!   R8 coverage atlas and lays out wrapped text, plus [`FontFamily`], a
//!   primary face with fallback faces sharing the same single atlas page and
//!   glyph cache.
//! * [`bidi`] contains the simplified bidirectional run decomposition
//!   ([`layout_bidi_runs`], [`bidi_base_direction`], [`BidiRun`],
//!   [`BidiDirection`]) used by all Unicode shaping and text editing.
//! * [`crate::UiCanvas`] gains a textured glyph layer (see
//!   [`crate::GlyphVertex`], [`crate::UiAtlasPage`]) drawn from that atlas,
//!   plus `unicode_text` / `unicode_text_wrapped` / `unicode_rich_text` and
//!   their `*_with_family` variants.
//! * [`crate::Ui`] adds `unicode_label`, `rich_text_with_font`,
//!   `text_input_with_font` and `text_area_with_font` (font-rendered Unicode
//!   text editing with selection, clipboard, multi-line layout and bidi) and
//!   their `*_with_family` variants on top.

pub mod bidi;
pub mod font;

mod canvas;

pub use bidi::{BidiDirection, BidiRun, bidi_base_direction, layout_bidi_runs};
pub use canvas::DEFAULT_RICH_BASE_PX;
pub use font::{FontError, FontFace, FontFamily, GlyphAtlas, GlyphSlot, ShapedGlyph, ShapedLine};
