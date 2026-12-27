//! Canvas-level Unicode glyph layer: atlas snapshot, textured glyph quads and
//! the `unicode_*` drawing helpers.
//!
//! All glyph quads are emitted as [`GlyphVertex`] triangles into
//! [`UiCanvas::glyph_vertices`] and sample the R8 coverage page stored in
//! [`UiCanvas::atlas_page`]. Glyphs are clipped against the same nested clip
//! stack as flat rectangles: a quad that crosses the clip boundary is cut to
//! the clip rectangle and its UVs are interpolated so the visible part of the
//! glyph stays aligned.

use crate::text::{self, TextStyle};
use crate::unicode::bidi;
use crate::unicode::font::{
    self, Engine, FontError, FontFace, FontFamily, ShapedLine, WrappedAtoms,
};
use crate::{GlyphVertex, RichText, UiAtlasPage, UiCanvas};

/// Base pixel size used by [`UiCanvas::unicode_rich_text`], multiplied by
/// [`TextStyle::scale`] per span.
pub const DEFAULT_RICH_BASE_PX: f32 = 16.0;

impl UiCanvas {
    /// Replaces the glyph atlas page snapshot used by glyph vertices.
    ///
    /// The `unicode_*` helpers call this (or refresh the snapshot) with the
    /// [`FontFace`]'s (or [`FontFamily`]'s) atlas automatically; call it
    /// directly when shaping with [`FontFace::shape_line`] or
    /// [`FontFace::layout_wrapped`] yourself before calling
    /// [`UiCanvas::draw_shaped_line`]. A zero-sized or mismatching page is
    /// stored as given and validated by the renderer.
    pub fn set_glyph_atlas(&mut self, page: UiAtlasPage) {
        self.atlas_page = Some(page);
    }

    /// Current glyph atlas page snapshot, if one was set or synced.
    pub fn atlas_page(&self) -> Option<&UiAtlasPage> {
        self.atlas_page.as_ref()
    }

    /// Emitted textured glyph triangles in draw order. Positions are physical
    /// pixels, UVs address [`UiCanvas::atlas_page`].
    pub fn glyph_vertices(&self) -> &[GlyphVertex] {
        &self.glyphs
    }

    /// Whether any textured glyph vertex was emitted.
    pub fn has_glyphs(&self) -> bool {
        !self.glyphs.is_empty()
    }

    /// Copies the engine's current atlas pixels into the canvas snapshot when
    /// the version, dimensions or data differ from what is stored.
    pub(crate) fn sync_atlas_engine(&mut self, engine: &Engine) {
        let atlas = engine.glyph_atlas();
        let unchanged = match &self.atlas_page {
            Some(page) => {
                page.version == atlas.version
                    && page.width == atlas.width
                    && page.height == atlas.height
                    && page.r8.as_slice() == atlas.pixels
            }
            None => false,
        };
        if !unchanged {
            self.atlas_page = Some(UiAtlasPage {
                width: atlas.width,
                height: atlas.height,
                r8: atlas.pixels.to_vec(),
                version: atlas.version,
            });
        }
    }

    /// Draws a shaped line at `(x, y)`, the top-left corner of the line box,
    /// with one color.
    ///
    /// The baseline sits at `y + line.ascent`. Each glyph's bitmap is placed at
    /// `pen + x_offset + left` horizontally and `baseline - y_offset - top`
    /// vertically, and the pen advances by `x_advance`. Blank glyphs (`size`
    /// zero) only advance the pen. Two triangles are emitted per non-empty
    /// glyph into [`UiCanvas::glyph_vertices`], exactly clipped to the current
    /// clip rectangle (positions cut, UVs interpolated). The atlas page is not
    /// touched: make sure [`UiCanvas::set_glyph_atlas`] was called with the
    /// atlas the line was shaped against (the `unicode_*` helpers do this).
    ///
    /// Lines shaped by [`FontFace::shape_line`] or [`FontFamily::shape_line`]
    /// are already in visual left-to-right order, so this works unchanged for
    /// bidi text and multi-font families.
    pub fn draw_shaped_line(&mut self, x: f32, y: f32, line: &ShapedLine, color: [f32; 4]) {
        let baseline = y + line.ascent;
        let mut pen_x = x;
        for glyph in &line.glyphs {
            let gx = pen_x + glyph.x_offset + glyph.left;
            let gy = baseline - glyph.y_offset - glyph.top;
            self.push_glyph_quad(gx, gy, glyph.size[0], glyph.size[1], glyph.uv, color);
            pen_x += glyph.x_advance;
        }
    }

    /// Shapes and draws one line of Unicode `text` at `(x, y)` (top-left of the
    /// line box) with [`FontFace::shape_line`] and [`UiCanvas::draw_shaped_line`],
    /// syncing the canvas atlas page from `font`.
    ///
    /// Returns the occupied size `[width, line_height]`; empty text draws
    /// nothing and returns `[0.0, 1.25 * px]`. Glyph quads are clipped by the
    /// current clip. On a [`FontError`] (invalid pixel size, atlas or cache
    /// full) nothing is drawn.
    pub fn unicode_text(
        &mut self,
        x: f32,
        y: f32,
        px: f32,
        color: [f32; 4],
        text: &str,
        font: &mut FontFace,
    ) -> Result<[f32; 2], FontError> {
        self.unicode_text_engine(x, y, px, color, text, font.engine_mut())
    }

    /// [`UiCanvas::unicode_text`] with a [`FontFamily`]: every glyph of the
    /// family goes to the same shared atlas page and glyph layer, with
    /// per-character font fallback and simplified bidi ordering.
    pub fn unicode_text_with_family(
        &mut self,
        x: f32,
        y: f32,
        px: f32,
        color: [f32; 4],
        text: &str,
        family: &mut FontFamily,
    ) -> Result<[f32; 2], FontError> {
        self.unicode_text_engine(x, y, px, color, text, family.engine_mut())
    }

    fn unicode_text_engine(
        &mut self,
        x: f32,
        y: f32,
        px: f32,
        color: [f32; 4],
        text: &str,
        engine: &mut Engine,
    ) -> Result<[f32; 2], FontError> {
        let line = engine.shape_line(text, px)?;
        self.sync_atlas_engine(engine);
        self.draw_shaped_line(x, y, &line, color);
        Ok([line.width, line.line_height])
    }

    /// Lays out and draws Unicode `text` wrapped to `max_width` pixels starting
    /// at `(x, y)` (top-left), returning the occupied height in pixels.
    ///
    /// Uses [`FontFace::layout_wrapped`] (greedy by glyph advance, breaks
    /// preferred after spaces and punctuation, CJK and over-long words broken
    /// per character, `\n` starts a new line; each line is reordered into
    /// visual left-to-right order with the simplified bidi rules). Empty text
    /// or a `max_width` that is not greater than zero draws nothing and
    /// returns `0.0`; glyph quads are clipped by the current clip. Layout and
    /// rasterization finish before anything is emitted, so on a [`FontError`]
    /// (invalid pixel size, atlas or cache full) nothing is drawn.
    #[allow(clippy::too_many_arguments)]
    pub fn unicode_text_wrapped(
        &mut self,
        x: f32,
        y: f32,
        max_width: f32,
        px: f32,
        color: [f32; 4],
        text: &str,
        font: &mut FontFace,
    ) -> Result<f32, FontError> {
        self.unicode_text_wrapped_engine(x, y, max_width, px, color, text, font.engine_mut())
    }

    /// [`UiCanvas::unicode_text_wrapped`] with a [`FontFamily`] (shared single
    /// atlas, per-character fallback, simplified bidi per line).
    #[allow(clippy::too_many_arguments)]
    pub fn unicode_text_wrapped_with_family(
        &mut self,
        x: f32,
        y: f32,
        max_width: f32,
        px: f32,
        color: [f32; 4],
        text: &str,
        family: &mut FontFamily,
    ) -> Result<f32, FontError> {
        self.unicode_text_wrapped_engine(x, y, max_width, px, color, text, family.engine_mut())
    }

    #[allow(clippy::too_many_arguments)]
    fn unicode_text_wrapped_engine(
        &mut self,
        x: f32,
        y: f32,
        max_width: f32,
        px: f32,
        color: [f32; 4],
        text: &str,
        engine: &mut Engine,
    ) -> Result<f32, FontError> {
        if text.is_empty() || max_width.is_nan() || max_width <= 0.0 {
            return Ok(0.0);
        }
        let lines = engine.layout_wrapped(text, max_width, px)?;
        self.sync_atlas_engine(engine);
        let mut pen_y = y;
        for line in &lines {
            self.draw_shaped_line(x, pen_y, line, color);
            pen_y += line.line_height;
        }
        Ok(pen_y - y)
    }

    /// Draws styled Unicode rich text at `(x, y)` (top-left) using
    /// [`DEFAULT_RICH_BASE_PX`] (16 px) as the base pixel size, returning the
    /// occupied `[width, height]`. Equivalent to
    /// [`UiCanvas::unicode_rich_text_sized`] with `base_px = 16.0`.
    pub fn unicode_rich_text(
        &mut self,
        x: f32,
        y: f32,
        max_width: f32,
        wrap: bool,
        rich: &RichText,
        font: &mut FontFace,
    ) -> Result<[f32; 2], FontError> {
        self.unicode_rich_text_sized(x, y, max_width, DEFAULT_RICH_BASE_PX, wrap, rich, font)
    }

    /// [`UiCanvas::unicode_rich_text`] with a [`FontFamily`].
    pub fn unicode_rich_text_with_family(
        &mut self,
        x: f32,
        y: f32,
        max_width: f32,
        wrap: bool,
        rich: &RichText,
        family: &mut FontFamily,
    ) -> Result<[f32; 2], FontError> {
        self.unicode_rich_text_sized_with_family(
            x,
            y,
            max_width,
            DEFAULT_RICH_BASE_PX,
            wrap,
            rich,
            family,
        )
    }

    /// Draws styled Unicode rich text at `(x, y)` (top-left) and returns the
    /// occupied `[width, height]`.
    ///
    /// Spans are laid out in order and shaped with `rustybuzz`; each span's
    /// pixel size is `base_px * style.scale`, with `style.scale` clamped to at
    /// least `0.25` like [`UiCanvas::rich_text`]. Glyphs of one layout run
    /// share the run's shaping, so kerning and ligatures inside a run are kept;
    /// runs are shaped per distinct quantized pixel size, directional bidi run
    /// and font face.
    ///
    /// Wrapping follows [`FontFace::layout_wrapped`] across spans: hard breaks
    /// at `\n`, preferred breaks at runs of spaces (trailing spaces are dropped,
    /// not drawn or measured), breaks after ASCII punctuation when the next
    /// chunk does not fit, per-character breaks for CJK/over-long words, and a
    /// single unit wider than `max_width` keeps its own line. Each resulting
    /// line is reordered into visual left-to-right order by the simplified
    /// bidi rules (using its paragraph's base direction). When `wrap` is
    /// `false`, `max_width` is ignored and only `\n` breaks lines. Empty rich
    /// text, or `wrap` with a `max_width` not greater than zero, draws nothing
    /// and returns `[0.0, 0.0]`. `base_px` must be finite and greater than
    /// zero, otherwise [`FontError::InvalidPx`] is returned.
    ///
    /// Lines are as tall as their tallest span: `line_ascent` and `line_descent`
    /// are the maxima of the per-span ascent/descent at each span's quantized
    /// pixel size (so `line_height = line_ascent + line_descent`, which equals
    /// `1.25 * px` for single-size lines) and every glyph sits on the shared
    /// baseline `line_top + line_ascent`. Empty lines use the metrics of the
    /// most recent non-empty line, or of the first non-empty span's pixel size
    /// when no line was laid out yet. The first line's baseline is
    /// `y + line_ascent`.
    ///
    /// Per line the draw order is: (1) background rectangles
    /// `[x + atom_x, line_top, atom_width, line_height]` in `style.background`
    /// for every laid-out character atom (including kept spaces), (2) glyph
    /// quads in `style.color` clipped to the current clip, (3) decorations in
    /// `style.color` with thickness `(px * 0.08).max(1.0)`: `underline` along
    /// the bottom of the line box (`line_top + line_height - thickness`) and
    /// `strikethrough` through its vertical middle
    /// (`line_top + line_height * 0.5 - thickness * 0.5`), each spanning the
    /// atom width. Backgrounds and decorations are plain flat vertices; only
    /// glyphs go to [`UiCanvas::glyph_vertices`]. The atlas page is synced from
    /// `font` after layout.
    ///
    /// Shaping of all paragraphs happens before anything is drawn, so invalid
    /// pixel sizes or widths fail without output; if rasterizing a glyph fails
    /// midway through drawing (atlas or cache full), the geometry already
    /// emitted for earlier glyphs and lines stays on the canvas.
    #[allow(clippy::too_many_arguments)]
    pub fn unicode_rich_text_sized(
        &mut self,
        x: f32,
        y: f32,
        max_width: f32,
        base_px: f32,
        wrap: bool,
        rich: &RichText,
        font: &mut FontFace,
    ) -> Result<[f32; 2], FontError> {
        self.unicode_rich_text_sized_engine(x, y, max_width, base_px, wrap, rich, font.engine_mut())
    }

    /// [`UiCanvas::unicode_rich_text_sized`] with a [`FontFamily`]: all glyphs
    /// of the family are rasterized into the family's single shared atlas page
    /// and emitted on the one glyph layer, with per-character font fallback
    /// and simplified bidi reordering.
    #[allow(clippy::too_many_arguments)]
    pub fn unicode_rich_text_sized_with_family(
        &mut self,
        x: f32,
        y: f32,
        max_width: f32,
        base_px: f32,
        wrap: bool,
        rich: &RichText,
        family: &mut FontFamily,
    ) -> Result<[f32; 2], FontError> {
        self.unicode_rich_text_sized_engine(
            x,
            y,
            max_width,
            base_px,
            wrap,
            rich,
            family.engine_mut(),
        )
    }

    #[allow(clippy::too_many_arguments)]
    pub(crate) fn unicode_rich_text_sized_engine(
        &mut self,
        x: f32,
        y: f32,
        max_width: f32,
        base_px: f32,
        wrap: bool,
        rich: &RichText,
        engine: &mut Engine,
    ) -> Result<[f32; 2], FontError> {
        if !base_px.is_finite() || base_px <= 0.0 {
            return Err(FontError::InvalidPx(base_px));
        }
        if rich.is_empty() || (wrap && (max_width.is_nan() || max_width <= 0.0)) {
            return Ok([0.0, 0.0]);
        }
        let limit = if wrap { max_width } else { f32::INFINITY };

        // Split the spans into paragraphs at '\n'; '\r' is ignored.
        let mut paragraphs: Vec<Vec<(char, TextStyle)>> = vec![Vec::new()];
        for span in rich.spans() {
            for ch in span.text.chars() {
                if ch == '\n' {
                    paragraphs.push(Vec::new());
                } else if ch != '\r'
                    && let Some(current) = paragraphs.last_mut()
                {
                    current.push((ch, span.style));
                }
            }
        }

        // Default pixel size for leading empty lines: the first non-empty span
        // (matching the legacy rich-text rule), falling back to base_px.
        let default_px = match rich
            .spans()
            .iter()
            .find(|span| !span.text.is_empty())
            .map(|span| text::effective_scale(&span.style))
        {
            Some(scale) => {
                let raw = base_px * scale;
                Engine::quantize_px(raw).map_err(|_| FontError::InvalidPx(raw))?
            }
            None => Engine::quantize_px(base_px)?,
        };

        let mut lines: Vec<WrappedAtoms> = Vec::new();
        let mut plainer = |style: &TextStyle| text::effective_scale(style);
        for paragraph in &paragraphs {
            let base = bidi::base_direction_chars(paragraph.iter().map(|&(ch, _)| ch));
            let atoms = engine.build_paragraph_atoms(paragraph, base_px, None, &mut plainer)?;
            let mut wrapped = font::wrap_atoms(atoms, limit);
            for line in &mut wrapped {
                let mut atoms = std::mem::take(&mut line.atoms);
                font::reorder_line_atoms(&mut atoms, base);
                line.atoms = atoms;
            }
            lines.extend(wrapped);
        }

        let mut pen_y = y;
        let mut widest = 0.0f32;
        let mut last_metrics: Option<(f32, f32, f32)> = None;
        for line in &lines {
            let (line_ascent, line_descent, line_height) = if line.atoms.is_empty() {
                last_metrics.unwrap_or_else(|| engine.line_box(default_px))
            } else {
                let mut ascent = 0.0f32;
                let mut descent = 0.0f32;
                for atom in &line.atoms {
                    let (atom_ascent, atom_descent, _) = engine.line_box(atom.px);
                    ascent = ascent.max(atom_ascent);
                    descent = descent.max(atom_descent);
                }
                (ascent, descent, ascent + descent)
            };
            last_metrics = Some((line_ascent, line_descent, line_height));
            let baseline = pen_y + line_ascent;

            let mut atom_x = x;
            for atom in &line.atoms {
                if let Some(background) = atom.style.background {
                    self.rect([atom_x, pen_y, atom.width, line_height], background);
                }
                atom_x += atom.width;
            }

            let mut atom_x = x;
            for atom in &line.atoms {
                let mut cursor_x = atom_x;
                for glyph in &atom.glyphs {
                    let slot = engine.ensure_glyph_for(glyph.face, glyph.gid, atom.px)?;
                    if slot.size[0] > 0.0 && slot.size[1] > 0.0 {
                        let gx = cursor_x + glyph.x_offset + slot.left;
                        let gy = baseline - glyph.y_offset - slot.top;
                        self.push_glyph_quad(
                            gx,
                            gy,
                            slot.size[0],
                            slot.size[1],
                            slot.uv,
                            atom.style.color,
                        );
                    }
                    cursor_x += glyph.x_advance;
                }
                let thickness = (f32::from(atom.px) * 0.08).max(1.0);
                if atom.width > 0.0 {
                    if atom.style.underline {
                        self.rect(
                            [
                                atom_x,
                                pen_y + line_height - thickness,
                                atom.width,
                                thickness,
                            ],
                            atom.style.color,
                        );
                    }
                    if atom.style.strikethrough {
                        self.rect(
                            [
                                atom_x,
                                pen_y + line_height * 0.5 - thickness * 0.5,
                                atom.width,
                                thickness,
                            ],
                            atom.style.color,
                        );
                    }
                }
                atom_x += atom.width;
            }

            widest = widest.max(line.width);
            pen_y += line_height;
        }
        self.sync_atlas_engine(engine);
        Ok([widest, pen_y - y])
    }

    /// Emits two triangles for one glyph bitmap, exactly clipped against the
    /// current clip rectangle. The pen offset inside a glyph is always the
    /// glyph's own quad so [`UiCanvas::draw_shaped_line`] calls only need the
    /// two corners.
    pub(crate) fn push_glyph_quad(
        &mut self,
        x: f32,
        y: f32,
        width: f32,
        height: f32,
        uv: [f32; 4],
        color: [f32; 4],
    ) {
        if !(width > 0.0 && height > 0.0) {
            return;
        }
        let finite = x.is_finite()
            && y.is_finite()
            && width.is_finite()
            && height.is_finite()
            && uv.iter().all(|value| value.is_finite());
        if !finite {
            return;
        }
        let clip = self.current_clip();
        let clip_x1 = clip[0] + clip[2];
        let clip_y1 = clip[1] + clip[3];
        let x0 = x.max(clip[0]);
        let y0 = y.max(clip[1]);
        let x1 = (x + width).min(clip_x1);
        let y1 = (y + height).min(clip_y1);
        if x1 <= x0 || y1 <= y0 {
            return;
        }
        // Because the quad is axis-aligned and UVs vary linearly with x and y,
        // clipping the rectangle is exact when the UVs are resampled to the
        // kept edges.
        let u0 = uv[0] + (uv[2] - uv[0]) * ((x0 - x) / width);
        let u1 = uv[0] + (uv[2] - uv[0]) * ((x1 - x) / width);
        let v0 = uv[1] + (uv[3] - uv[1]) * ((y0 - y) / height);
        let v1 = uv[1] + (uv[3] - uv[1]) * ((y1 - y) / height);
        let a = GlyphVertex {
            pos: [x0, y0],
            uv: [u0, v0],
            color,
        };
        let b = GlyphVertex {
            pos: [x1, y0],
            uv: [u1, v0],
            color,
        };
        let c = GlyphVertex {
            pos: [x1, y1],
            uv: [u1, v1],
            color,
        };
        let d = GlyphVertex {
            pos: [x0, y1],
            uv: [u0, v1],
            color,
        };
        self.glyphs.extend_from_slice(&[a, b, c, a, c, d]);
    }
}
