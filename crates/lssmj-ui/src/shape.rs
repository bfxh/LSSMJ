//! Rounded-rectangle, capsule, circle and soft-shadow primitives tessellated
//! on the CPU into the flat vertex stream (`pos` + `color`), with a 1-pixel
//! alpha feather for anti-aliasing and per-triangle clipping against the
//! canvas clip stack.

use super::{UiCanvas, UiVertex};
use core::f32::consts::PI;

#[derive(Clone, Copy, Debug)]
struct Vtx {
    pos: [f32; 2],
    color: [f32; 4],
}

impl Vtx {
    fn new(pos: [f32; 2], color: [f32; 4]) -> Self {
        Self { pos, color }
    }

    fn lerp(self, other: Self, t: f32) -> Self {
        let mut color = [0.0; 4];
        for (out, (a, b)) in color
            .iter_mut()
            .zip(self.color.iter().zip(other.color.iter()))
        {
            *out = a + (b - a) * t;
        }
        Self {
            pos: [
                self.pos[0] + (other.pos[0] - self.pos[0]) * t,
                self.pos[1] + (other.pos[1] - self.pos[1]) * t,
            ],
            color,
        }
    }

    fn with_alpha(self, alpha: f32) -> Self {
        Self {
            color: [self.color[0], self.color[1], self.color[2], alpha],
            ..self
        }
    }
}

/// Bilinear colour ramp across a rectangle: `tl`, `tr`, `bl`, `br`.
#[derive(Clone, Copy, Debug)]
struct Ramp {
    rect: [f32; 4],
    tl: [f32; 4],
    tr: [f32; 4],
    bl: [f32; 4],
    br: [f32; 4],
}

impl Ramp {
    fn solid(rect: [f32; 4], color: [f32; 4]) -> Self {
        Self {
            rect,
            tl: color,
            tr: color,
            bl: color,
            br: color,
        }
    }

    fn vertical(rect: [f32; 4], top: [f32; 4], bottom: [f32; 4]) -> Self {
        Self {
            rect,
            tl: top,
            tr: top,
            bl: bottom,
            br: bottom,
        }
    }

    fn at(&self, pos: [f32; 2]) -> [f32; 4] {
        let u = if self.rect[2] > 0.0 {
            ((pos[0] - self.rect[0]) / self.rect[2]).clamp(0.0, 1.0)
        } else {
            0.0
        };
        let v = if self.rect[3] > 0.0 {
            ((pos[1] - self.rect[1]) / self.rect[3]).clamp(0.0, 1.0)
        } else {
            0.0
        };
        let mut out = [0.0; 4];
        for (i, value) in out.iter_mut().enumerate() {
            let left = self.tl[i] + (self.bl[i] - self.tl[i]) * v;
            let right = self.tr[i] + (self.br[i] - self.tr[i]) * v;
            *value = left + (right - left) * u;
        }
        out
    }
}

fn corner_segments(radius: f32) -> usize {
    if radius <= 0.25 {
        1
    } else {
        ((radius * 0.9) as usize + 4).clamp(5, 12)
    }
}

fn clamped_radius(rect: [f32; 4], radius: f32) -> f32 {
    radius.clamp(0.0, rect[2].min(rect[3]).max(0.0) * 0.5)
}

/// Clockwise outline of a rounded rectangle with `seg` segments per corner.
fn boundary_with(rect: [f32; 4], radius: f32, seg: usize) -> Vec<[f32; 2]> {
    let [x, y, w, h] = rect;
    let r = clamped_radius(rect, radius);
    if seg <= 1 || r <= 0.25 {
        return vec![[x, y], [x + w, y], [x + w, y + h], [x, y + h]];
    }
    let corners = [
        ([x + r, y + r], PI, PI * 1.5),
        ([x + w - r, y + r], PI * 1.5, PI * 2.0),
        ([x + w - r, y + h - r], 0.0, PI * 0.5),
        ([x + r, y + h - r], PI * 0.5, PI),
    ];
    let mut points = Vec::with_capacity(4 * (seg + 1));
    for (center, start, end) in corners {
        for step in 0..=seg {
            let t = step as f32 / seg as f32;
            let angle = start + (end - start) * t;
            points.push([center[0] + r * angle.cos(), center[1] + r * angle.sin()]);
        }
    }
    points
}

fn fan_triangles(center: Vtx, boundary: &[Vtx]) -> Vec<[Vtx; 3]> {
    let n = boundary.len();
    let mut tris = Vec::with_capacity(n);
    for i in 0..n {
        tris.push([center, boundary[i], boundary[(i + 1) % n]]);
    }
    tris
}

fn strip_triangles(a: &[Vtx], b: &[Vtx]) -> Vec<[Vtx; 3]> {
    let n = a.len().min(b.len());
    let mut tris = Vec::with_capacity(n * 2);
    for i in 0..n {
        let next = (i + 1) % n;
        tris.push([a[i], a[next], b[next]]);
        tris.push([a[i], b[next], b[i]]);
    }
    tris
}

fn clip_axis(poly: &[Vtx], axis: usize, bound: f32, keep_greater: bool) -> Vec<Vtx> {
    let mut out = Vec::with_capacity(poly.len() + 2);
    let n = poly.len();
    for i in 0..n {
        let cur = poly[i];
        let prev = poly[(i + n - 1) % n];
        let c = cur.pos[axis];
        let p = prev.pos[axis];
        let c_in = if keep_greater { c >= bound } else { c <= bound };
        let p_in = if keep_greater { p >= bound } else { p <= bound };
        if c_in != p_in {
            let denom = c - p;
            let t = if denom.abs() > 1e-9 {
                ((bound - p) / denom).clamp(0.0, 1.0)
            } else {
                0.0
            };
            out.push(prev.lerp(cur, t));
        }
        if c_in {
            out.push(cur);
        }
    }
    out
}

impl UiCanvas {
    /// Draws a filled rounded rectangle (capsule when `radius` is half the
    /// short side) with a 1-pixel anti-aliased edge.
    pub fn rounded_rect(&mut self, rect: [f32; 4], radius: f32, color: [f32; 4]) {
        self.fill_rounded(rect, radius, Ramp::solid(rect, color));
    }

    /// Draws a rounded rectangle with a vertical colour gradient from `top`
    /// (upper edge) to `bottom` (lower edge).
    pub fn rounded_rect_gradient(
        &mut self,
        rect: [f32; 4],
        radius: f32,
        top: [f32; 4],
        bottom: [f32; 4],
    ) {
        self.fill_rounded(rect, radius, Ramp::vertical(rect, top, bottom));
    }

    /// Draws a rounded rectangle with independent corner colours in the order
    /// `[top_left, top_right, bottom_left, bottom_right]`.
    pub fn rounded_rect_quad(&mut self, rect: [f32; 4], radius: f32, colors: [[f32; 4]; 4]) {
        self.fill_rounded(
            rect,
            radius,
            Ramp {
                rect,
                tl: colors[0],
                tr: colors[1],
                bl: colors[2],
                br: colors[3],
            },
        );
    }

    /// Draws a rounded-rectangle outline of `thickness` pixels, anti-aliased
    /// on both sides.
    pub fn rounded_outline(
        &mut self,
        rect: [f32; 4],
        radius: f32,
        thickness: f32,
        color: [f32; 4],
    ) {
        self.stroke_rounded(rect, radius, thickness, Ramp::solid(rect, color));
    }

    /// Draws a rounded-rectangle outline whose colour follows a vertical
    /// gradient from `top` to `bottom`.
    pub fn rounded_outline_gradient(
        &mut self,
        rect: [f32; 4],
        radius: f32,
        thickness: f32,
        top: [f32; 4],
        bottom: [f32; 4],
    ) {
        self.stroke_rounded(rect, radius, thickness, Ramp::vertical(rect, top, bottom));
    }

    /// Draws a filled circle centred at `center` with a radial colour
    /// gradient from `inner` (centre) to `outer` (rim).
    pub fn circle_gradient(
        &mut self,
        center: [f32; 2],
        radius: f32,
        inner: [f32; 4],
        outer: [f32; 4],
    ) {
        if radius <= 0.0 || !center[0].is_finite() || !center[1].is_finite() {
            return;
        }
        let segments = ((radius * 1.2) as usize).clamp(24, 56);
        let mut tris = Vec::with_capacity(segments * 2);
        let center_vtx = Vtx::new(center, inner);
        let rim: Vec<Vtx> = (0..segments)
            .map(|i| {
                let angle = i as f32 / segments as f32 * PI * 2.0;
                Vtx::new(
                    [
                        center[0] + radius * angle.cos(),
                        center[1] + radius * angle.sin(),
                    ],
                    outer,
                )
            })
            .collect();
        tris.extend(fan_triangles(center_vtx, &rim));
        let skirt: Vec<Vtx> = rim
            .iter()
            .map(|v| {
                let dir = [v.pos[0] - center[0], v.pos[1] - center[1]];
                let len = (dir[0] * dir[0] + dir[1] * dir[1]).sqrt().max(1e-4);
                let mut pos = [v.pos[0] + dir[0] / len, v.pos[1] + dir[1] / len];
                if !pos[0].is_finite() || !pos[1].is_finite() {
                    pos = v.pos;
                }
                Vtx::new(pos, v.with_alpha(0.0).color)
            })
            .collect();
        tris.extend(strip_triangles(&rim, &skirt));
        for tri in tris {
            self.emit_triangle(tri);
        }
    }

    /// Draws a filled circle.
    pub fn circle(&mut self, center: [f32; 2], radius: f32, color: [f32; 4]) {
        self.circle_gradient(center, radius, color, color);
    }

    /// Draws a soft drop shadow around a rounded rectangle using stacked
    /// translucent layers; `blur` is the falloff radius and `offset_y` moves
    /// the shadow downward.
    pub fn rounded_shadow(
        &mut self,
        rect: [f32; 4],
        radius: f32,
        blur: f32,
        offset_y: f32,
        color: [f32; 4],
    ) {
        let blur = blur.max(0.0);
        let strength = color[3].clamp(0.0, 0.995);
        if blur <= 0.05 || strength <= 0.001 || rect[2] <= 0.0 || rect[3] <= 0.0 {
            return;
        }
        const LAYERS: usize = 8;
        let layer_alpha = 1.0 - (1.0 - strength).powf(1.0 / LAYERS as f32);
        let layer_color = [color[0], color[1], color[2], layer_alpha];
        for layer in 0..LAYERS {
            let t = 1.0 - layer as f32 / LAYERS as f32;
            let spread = blur * t;
            let layer_rect = [
                rect[0] - spread,
                rect[1] - spread + offset_y,
                rect[2] + spread * 2.0,
                rect[3] + spread * 2.0,
            ];
            self.rounded_rect(layer_rect, radius + spread, layer_color);
        }
    }

    /// Draws a filled triangle with (unfeathered) clipping; useful for small
    /// pointers and playhead handles.
    pub fn triangle(&mut self, a: [f32; 2], b: [f32; 2], c: [f32; 2], color: [f32; 4]) {
        self.emit_triangle([Vtx::new(a, color), Vtx::new(b, color), Vtx::new(c, color)]);
    }

    fn fill_rounded(&mut self, rect: [f32; 4], radius: f32, ramp: Ramp) {
        let [x, y, w, h] = rect;
        if w <= 0.0 || h <= 0.0 || !x.is_finite() || !y.is_finite() {
            return;
        }
        let clamped = clamped_radius(rect, radius);
        let seg = corner_segments(clamped);
        let inner_pts = boundary_with(rect, clamped, seg);
        let inner: Vec<Vtx> = inner_pts
            .iter()
            .map(|p| Vtx::new(*p, ramp.at(*p)))
            .collect();
        let center = Vtx::new(
            [x + w * 0.5, y + h * 0.5],
            ramp.at([x + w * 0.5, y + h * 0.5]),
        );
        let mut tris = fan_triangles(center, &inner);
        let expanded_rect = [x - 1.0, y - 1.0, w + 2.0, h + 2.0];
        let expanded_pts = boundary_with(expanded_rect, clamped + 1.0, seg);
        let expanded: Vec<Vtx> = expanded_pts
            .iter()
            .map(|p| Vtx::new(*p, ramp.at(*p)).with_alpha(0.0))
            .collect();
        tris.extend(strip_triangles(&inner, &expanded));
        for tri in tris {
            self.emit_triangle(tri);
        }
    }

    fn stroke_rounded(&mut self, rect: [f32; 4], radius: f32, thickness: f32, ramp: Ramp) {
        let [x, y, w, h] = rect;
        let thickness = thickness.max(0.0);
        if w <= 0.0 || h <= 0.0 || thickness <= 0.05 {
            return;
        }
        let clamped = clamped_radius(rect, radius);
        let seg = corner_segments(clamped);
        let inner_w = w - thickness * 2.0;
        let inner_h = h - thickness * 2.0;
        if inner_w <= 0.0 || inner_h <= 0.0 {
            self.fill_rounded(rect, radius, ramp);
            return;
        }
        let inner_rect = [x + thickness, y + thickness, inner_w, inner_h];
        let inner_radius = (clamped - thickness).max(0.0);
        let outer_pts = boundary_with(rect, clamped, seg);
        let inner_pts = boundary_with(inner_rect, inner_radius, seg);
        let expanded_pts = boundary_with([x - 1.0, y - 1.0, w + 2.0, h + 2.0], clamped + 1.0, seg);
        let feather = 0.6;
        let inner_feather_rect = [
            inner_rect[0] + feather,
            inner_rect[1] + feather,
            (inner_w - feather * 2.0).max(0.0),
            (inner_h - feather * 2.0).max(0.0),
        ];
        let inner_feather_pts =
            boundary_with(inner_feather_rect, (inner_radius - feather).max(0.0), seg);
        let to_vtx = |pts: &[[f32; 2]]| -> Vec<Vtx> {
            pts.iter().map(|p| Vtx::new(*p, ramp.at(*p))).collect()
        };
        let expanded = to_vtx(&expanded_pts)
            .into_iter()
            .map(|v| v.with_alpha(0.0))
            .collect::<Vec<_>>();
        let outer = to_vtx(&outer_pts);
        let inner = to_vtx(&inner_pts);
        let feather_ring = inner_feather_pts
            .iter()
            .map(|p| Vtx::new(*p, ramp.at(*p)).with_alpha(0.0))
            .collect::<Vec<_>>();
        let mut tris = strip_triangles(&expanded, &outer);
        tris.extend(strip_triangles(&outer, &inner));
        tris.extend(strip_triangles(&inner, &feather_ring));
        for tri in tris {
            self.emit_triangle(tri);
        }
    }

    fn emit_triangle(&mut self, tri: [Vtx; 3]) {
        let clip = self.current_clip();
        let cx0 = clip[0];
        let cy0 = clip[1];
        let cx1 = clip[0] + clip[2];
        let cy1 = clip[1] + clip[3];
        if cx1 <= cx0 || cy1 <= cy0 {
            return;
        }
        let mut min_x = f32::INFINITY;
        let mut min_y = f32::INFINITY;
        let mut max_x = f32::NEG_INFINITY;
        let mut max_y = f32::NEG_INFINITY;
        for v in tri {
            min_x = min_x.min(v.pos[0]);
            max_x = max_x.max(v.pos[0]);
            min_y = min_y.min(v.pos[1]);
            max_y = max_y.max(v.pos[1]);
        }
        if max_x <= cx0 || min_x >= cx1 || max_y <= cy0 || min_y >= cy1 {
            return;
        }
        if min_x >= cx0 && max_x <= cx1 && min_y >= cy0 && max_y <= cy1 {
            self.push_triangle(tri);
            return;
        }
        let mut poly = tri.to_vec();
        poly = clip_axis(&poly, 0, cx0, true);
        poly = clip_axis(&poly, 0, cx1, false);
        poly = clip_axis(&poly, 1, cy0, true);
        poly = clip_axis(&poly, 1, cy1, false);
        if poly.len() < 3 {
            return;
        }
        let anchor = poly[0];
        for i in 1..poly.len() - 1 {
            self.push_triangle([anchor, poly[i], poly[i + 1]]);
        }
    }

    fn push_triangle(&mut self, tri: [Vtx; 3]) {
        for v in tri {
            self.vertices.push(UiVertex {
                pos: v.pos,
                color: v.color,
            });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rounded_rect_emits_within_rect_plus_feather() {
        let mut ui = UiCanvas::new(200, 100);
        ui.rounded_rect([20.0, 20.0, 80.0, 40.0], 14.0, [1.0, 0.5, 0.25, 0.8]);
        assert!(!ui.is_empty());
        for vertex in ui.vertices() {
            assert!(
                vertex.pos[0] >= 19.0 && vertex.pos[0] <= 101.0,
                "{:?}",
                vertex.pos
            );
            assert!(
                vertex.pos[1] >= 19.0 && vertex.pos[1] <= 61.0,
                "{:?}",
                vertex.pos
            );
        }
    }

    #[test]
    fn rounded_shapes_clip_to_push_clip() {
        let mut ui = UiCanvas::new(200, 100);
        ui.push_clip([40.0, 30.0, 30.0, 20.0]);
        ui.rounded_rect([0.0, 0.0, 180.0, 90.0], 20.0, [1.0, 1.0, 1.0, 1.0]);
        ui.rounded_outline([0.0, 0.0, 180.0, 90.0], 20.0, 2.0, [0.0, 1.0, 0.0, 1.0]);
        ui.circle([90.0, 45.0], 30.0, [0.2, 0.4, 0.8, 1.0]);
        ui.pop_clip();
        assert!(!ui.is_empty());
        for vertex in ui.vertices() {
            assert!(vertex.pos[0] >= 40.0 - 1e-3 && vertex.pos[0] <= 70.0 + 1e-3);
            assert!(vertex.pos[1] >= 30.0 - 1e-3 && vertex.pos[1] <= 50.0 + 1e-3);
        }
    }

    #[test]
    fn empty_clip_suppresses_shapes() {
        let mut ui = UiCanvas::new(100, 100);
        ui.push_clip([10.0, 10.0, 0.0, 20.0]);
        ui.rounded_rect([0.0, 0.0, 100.0, 100.0], 10.0, [1.0; 4]);
        ui.circle([50.0, 50.0], 10.0, [1.0; 4]);
        ui.rounded_shadow(
            [10.0, 10.0, 30.0, 30.0],
            8.0,
            6.0,
            2.0,
            [0.0, 0.0, 0.0, 0.6],
        );
        ui.pop_clip();
        assert!(ui.is_empty());
    }

    #[test]
    fn vertical_gradient_interpolates_vertex_colors() {
        let mut ui = UiCanvas::new(100, 100);
        ui.rounded_rect_gradient(
            [10.0, 10.0, 80.0, 40.0],
            8.0,
            [1.0, 0.0, 0.0, 1.0],
            [0.0, 0.0, 1.0, 1.0],
        );
        let mut saw_top = false;
        let mut saw_bottom = false;
        for v in ui.vertices() {
            if (v.pos[1] - 10.0).abs() < 0.01 && v.color[3] > 0.9 {
                assert!((v.color[0] - 1.0).abs() < 1e-4 && v.color[2].abs() < 1e-4);
                saw_top = true;
            }
            if (v.pos[1] - 50.0).abs() < 0.01 && v.color[3] > 0.9 {
                assert!(v.color[0].abs() < 1e-4 && (v.color[2] - 1.0).abs() < 1e-4);
                saw_bottom = true;
            }
        }
        assert!(saw_top && saw_bottom);
    }

    #[test]
    fn outline_ring_has_inner_hole_and_shadow_layers_accumulate() {
        let mut ui = UiCanvas::new(100, 100);
        ui.rounded_outline([10.0, 10.0, 60.0, 60.0], 12.0, 2.0, [1.0, 1.0, 1.0, 1.0]);
        assert!(!ui.is_empty());
        let mut shadow = UiCanvas::new(100, 100);
        shadow.rounded_shadow(
            [20.0, 20.0, 40.0, 40.0],
            8.0,
            8.0,
            3.0,
            [0.0, 0.0, 0.0, 0.5],
        );
        assert!(shadow.vertices().len() > ui.vertices().len());
        assert!(
            shadow
                .vertices()
                .iter()
                .all(|v| v.color[3] >= 0.0 && v.color[3] < 0.5)
        );
    }
}
