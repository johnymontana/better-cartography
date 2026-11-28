//! Gradients (#875): a [`Gradient`] paint as a shading pattern, drawn
//! where and as `raster::gradient_shader` draws it.
//!
//! A linear gradient is an axial shading (`/ShadingType 2`, `/Coords [x0
//! y0 x1 y1]`), a radial one a radial shading from a point at the centre
//! to the circle (`/ShadingType 3`, `/Coords [cx cy 0 cx cy r]`), both
//! extended at both ends, as Skia clamps. The stops are a function of the
//! offset: an exponential function (`N 1`) between each two stops, stitched
//! by a stitching function. Skia's stops are kept as it keeps them: each
//! offset clamped into `prev..=1`, the first colour repeated at 0 and the
//! last at 1 where the stops do not reach them, two stops at one offset a
//! hard edge. One stop is its colour, and a line of no length or a circle
//! of no radius the last stop's colour, as Skia draws a degenerate
//! gradient; a gradient whose geometry is not finite, or whose radius is
//! negative, has no shader in Skia, which draws the paint's colour.
//!
//! The shading is in the gradient's units: its pattern's `/Matrix` maps
//! them to the pattern's space, the bounding box's unit square onto the
//! item's bounds for [`GradientUnits::Bounds`] (`translate(x0, y0) ·
//! scale(w, h)`), then the writer's `ctm` to the page's or the form's
//! space. Colours are interpolated unpremultiplied, as Skia does, so the
//! stop alphas are interpolated apart from the colours: when a stop is not
//! opaque they are a second, DeviceGray shading of the same geometry,
//! painted by `sh` in a luminosity soft mask group under the paint's
//! ExtGState. The paint's own alpha is not used: Skia draws a gradient at
//! full alpha (`raster::set_paint`).
//!
//! Shadings, patterns and masks are each written once and shared by
//! every item that paints the same gradient in the same space.

use carto_core::display_list::{Gradient, GradientKind, GradientStop, GradientUnits};
use carto_core::style::Color;
use pdf_writer::types::FunctionShadingType;
use pdf_writer::{Content, Filter, Finish, Name, Rect, Ref};

use super::{FORM_EXTENT, IDENTITY_TRANSFORM, Ink, PatternKey, Res, Writer, matrix_bits, then};

/// What a shading is shared by.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub(super) struct ShadingKey {
    /// The DeviceGray shading of the stops' alphas, else the DeviceRGB one
    /// of their colours.
    alpha: bool,
    /// `/Coords` as `f32` bits; four for an axial shading, six for a
    /// radial one.
    coords: Vec<u32>,
    /// The stops as written: the offset's bits and the components.
    stops: Vec<(u32, [u8; 3])>,
}

/// What a soft mask group is shared by: its alpha shading, the matrix of
/// the gradient's units and its bounding box (as `f32` bits).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(super) struct MaskKey {
    shading: i32,
    units: [u32; 6],
    bbox: [u32; 4],
}

/// Below this, in the gradient's units, a line has no length and a circle
/// no radius: Skia's `SkGradientBaseShader::kDegenerateThreshold`.
const DEGENERATE: f32 = 1.0 / (1 << 15) as f32;

/// `stops` as Skia keeps them (see the module documentation): offsets
/// clamped and ascending from 0 to 1.
pub(super) fn normalized(stops: &[GradientStop]) -> Vec<(f32, Color)> {
    let mut out: Vec<(f32, Color)> = Vec::with_capacity(stops.len() + 2);
    let mut prev = 0.0f32;
    for s in stops {
        let offset = if s.offset.is_nan() {
            prev
        } else {
            s.offset.clamp(prev, 1.0)
        };
        out.push((offset, s.color));
        prev = offset;
    }
    if let Some(&(first, color)) = out.first()
        && first > 0.0
    {
        out.insert(0, (0.0, color));
    }
    if let Some(&(last, color)) = out.last()
        && last < 1.0
    {
        out.push((1.0, color));
    }
    out
}

impl Writer<'_> {
    /// The ink of gradient `g` on an item whose path has `bounds`, drawn
    /// by a line `stroke_width` wide (0 for a fill); `None` when Skia makes
    /// no shader of it, and the paint's colour is drawn.
    pub(super) fn gradient_ink(
        &mut self,
        g: &Gradient,
        bounds: Option<[f32; 4]>,
        stroke_width: f32,
    ) -> Option<Ink> {
        let first = g.stops.first()?;
        let last = g.stops.last()?;
        let units = match g.units {
            GradientUnits::Points => IDENTITY_TRANSFORM,
            GradientUnits::TransformedPoints(t) => t.matrix(),
            GradientUnits::Bounds => {
                let [x0, y0, x1, y1] = bounds?;
                [x1 - x0, 0.0, 0.0, y1 - y0, x0, y0]
            }
        };
        let coords = match g.kind {
            GradientKind::Linear { start, end } => {
                if !start.iter().chain(&end).all(|v| v.is_finite()) {
                    return None;
                }
                if (end[0] - start[0]).hypot(end[1] - start[1]) <= DEGENERATE {
                    return Some(Ink::Colour(last.color));
                }
                vec![start[0], start[1], end[0], end[1]]
            }
            GradientKind::Radial { center, radius } => {
                if !(center.iter().all(|v| v.is_finite()) && radius.is_finite() && radius >= 0.0) {
                    return None;
                }
                if radius <= DEGENERATE {
                    return Some(Ink::Colour(last.color));
                }
                vec![center[0], center[1], 0.0, center[0], center[1], radius]
            }
        };
        if g.stops.len() == 1 {
            return Some(Ink::Colour(first.color));
        }
        let stops = normalized(&g.stops);
        let colour = self.shading(false, &coords, &stops);
        let pattern = self.shading_pattern(colour, then(units, self.ctm));
        let mask = if stops.iter().any(|(_, c)| c.a < 255) {
            let alpha = self.shading(true, &coords, &stops);
            Some(self.alpha_mask(alpha, units, mask_box(bounds, stroke_width)))
        } else {
            None
        };
        Some(Ink::Pattern {
            pattern,
            alpha: None,
            mask,
        })
    }

    /// The shading of `stops` over `coords` (four: axial, six: radial):
    /// their alphas in DeviceGray when `alpha`, else their colours in
    /// DeviceRGB; written the first time it is met.
    fn shading(&mut self, alpha: bool, coords: &[f32], stops: &[(f32, Color)]) -> Ref {
        let colors = self.mask_colors;
        let components = |c: Color| {
            if alpha {
                [c.a, 0, 0]
            } else {
                colors.rgb([c.r, c.g, c.b])
            }
        };
        let key = ShadingKey {
            alpha,
            coords: coords.iter().map(|v| (v + 0.0).to_bits()).collect(),
            stops: (stops.iter())
                .map(|(o, c)| ((o + 0.0).to_bits(), components(*c)))
                .collect(),
        };
        if let Some(r) = self.shadings.get(&key) {
            return *r;
        }
        let values = |c: Color| -> Vec<f32> {
            let n = if alpha { 1 } else { 3 };
            components(c)[..n]
                .iter()
                .map(|v| f32::from(*v) / 255.0)
                .collect()
        };
        // One exponential function a segment that has a length; a hard
        // edge is where one segment ends and the next starts.
        let segments: Vec<(f32, f32, Color, Color)> = (stops.windows(2))
            .filter(|w| w[1].0 > w[0].0)
            .map(|w| (w[0].0, w[1].0, w[0].1, w[1].1))
            .collect();
        // A colour shading is sRGB: ICCBased in a PDF/X file (#899).
        let srgb = if alpha { None } else { self.srgb_stream() };
        let shading = self.alloc();
        let parts: Vec<Ref> = segments.iter().map(|_| self.alloc()).collect();
        let function = if parts.len() == 1 {
            parts[0]
        } else {
            self.alloc()
        };
        {
            let mut sh = self.pdf.function_shading(shading);
            sh.shading_type(if coords.len() == 4 {
                FunctionShadingType::Axial
            } else {
                FunctionShadingType::Radial
            });
            match (alpha, srgb) {
                (true, _) => sh.color_space().device_gray(),
                (false, Some(stream)) => sh.color_space().icc_based(stream),
                (false, None) => sh.color_space().device_rgb(),
            }
            sh.coords(coords.iter().copied())
                .extend([true, true])
                .function(function);
        }
        for (r, (_, _, c0, c1)) in parts.iter().zip(&segments) {
            self.pdf
                .exponential_function(*r)
                .domain([0.0, 1.0])
                .c0(values(*c0))
                .c1(values(*c1))
                .n(1.0);
        }
        if parts.len() > 1 {
            self.pdf
                .stitching_function(function)
                .domain([0.0, 1.0])
                .functions(parts.iter().copied())
                .bounds(segments[1..].iter().map(|s| s.0))
                .encode(segments.iter().flat_map(|_| [0.0, 1.0]));
        }
        self.shadings.insert(key, shading);
        shading
    }

    /// The shading pattern of `shading` under `matrix`, written the first
    /// time it is met.
    fn shading_pattern(&mut self, shading: Ref, matrix: [f32; 6]) -> Ref {
        let key = PatternKey::Shading(shading.get(), matrix_bits(matrix));
        if let Some(r) = self.patterns.get(&key) {
            return *r;
        }
        let r = self.alloc();
        self.pdf
            .shading_pattern(r)
            .shading_ref(shading)
            .matrix(matrix);
        self.patterns.insert(key, r);
        r
    }

    /// The luminosity soft mask group of the alpha shading `shading`: the
    /// shading painted by `sh` under `units`, over `bbox` in the space the
    /// item is in (a soft mask is in the space current where its ExtGState
    /// is set). Outside its box a mask is its backdrop, black: nothing is
    /// drawn there.
    fn alpha_mask(&mut self, shading: Ref, units: [f32; 6], bbox: [f32; 4]) -> Ref {
        let key = MaskKey {
            shading: shading.get(),
            units: matrix_bits(units),
            bbox: bbox.map(|v| (v + 0.0).to_bits()),
        };
        if let Some(r) = self.masks.get(&key) {
            return *r;
        }
        let form = self.alloc();
        let mut res = Res::default();
        let name = res.shading(shading);
        let mut content = Content::new();
        content.save_state();
        if units != IDENTITY_TRANSFORM {
            content.transform(units);
        }
        content.shading(Name(name.as_bytes()));
        content.restore_state();
        let bytes = self.encode(&content.finish());
        let mut xobject = self.pdf.form_xobject(form, &bytes);
        xobject.bbox(Rect::new(bbox[0], bbox[1], bbox[2], bbox[3]));
        if self.compress {
            xobject.filter(Filter::FlateDecode);
        }
        xobject.group().transparency().color_space().device_gray();
        res.write(xobject.resources());
        xobject.finish();
        self.masks.insert(key, form);
        form
    }
}

/// The box a soft mask must cover for an item with `bounds` painted by a
/// line `stroke_width` wide: the bounds grown by the stroke's miters (Skia's
/// miter limit 4 reaches twice the width beyond a corner) and by the box's
/// own size, so that anti-aliasing at any scale is inside it; the form
/// extent when there are no bounds.
fn mask_box(bounds: Option<[f32; 4]>, stroke_width: f32) -> [f32; 4] {
    match bounds {
        Some([x0, y0, x1, y1]) if [x0, y0, x1, y1].iter().all(|v| v.is_finite()) => {
            let pad = (x1 - x0).max(y1 - y0) + 2.0 * stroke_width.max(0.0) + 1.0;
            [x0 - pad, y0 - pad, x1 + pad, y1 + pad]
        }
        _ => [-FORM_EXTENT, -FORM_EXTENT, FORM_EXTENT, FORM_EXTENT],
    }
}

#[cfg(test)]
mod tests;
