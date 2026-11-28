//! Shadows, glows and Gaussian blurs of artwork and map layers (#885, #891).
//! This module translates [`carto_core::art::effects`] to the display list and defines how
//! each backend draws a group's [`Effect`]s.
//!
//! The page compiler (`crate::page`) wraps the group of a node that has
//! enabled effects in one more, untransformed group carrying them
//! ([`with_effects`]). Their lengths are therefore in the space the node is
//! placed in, page points at the top level, whatever the node's own
//! transform; a backend maps them to device pixels through its transform,
//! so σ in pixels is σ in points × DPI / 72 and the effect keeps its
//! physical size at every resolution.
//!
//! | Effect | Skia raster (PNG, JPEG, TIFF) | Skia Metal (canvas) | SVG | PDF |
//! |---|---|---|---|---|
//! | Drop shadow | `image_filters::drop_shadow` on the group's layer | the same, recorded through `raster::draw_group_with` | `<filter>`: `feGaussianBlur`, `feOffset`, `feFlood`, `feComposite in`, `feMerge` with the source | local image at the chosen PDF effect DPI |
//! | Gaussian blur | `image_filters::blur` (decal edges) on the group's layer | the same | `<filter>`: `feGaussianBlur` | local image at the chosen PDF effect DPI |
//! | Inner shadow, inner/outer glow | Erode/dilate alpha, blur and optionally offset; subtract the original and modified alpha, tint the positive edge, then blend within the isolated stack | the same | `feMorphology`, `feGaussianBlur`, optional `feOffset`, arithmetic `feComposite`, flood, blend and inner alpha clip | local image at the chosen PDF effect DPI |
//!
//! Effects chain in order: each filter's input is the one before, the first
//! one's the group's items. The Skia layer is saved without bounds, so
//! Skia grows it by the filter's reach: a tile of a tiled export draws the
//! halo of artwork outside it, and tiles meet without seams. The SVG
//! `<filter>` region is the items' bounds grown by the effects' reach
//! ([`effects_bounds`]), in user space, because the default region (10 %
//! around the bounding box) would clip a large halo; it filters in sRGB
//! (`color-interpolation-filters`), as Skia does.
//!
//! # Exact size on the CPU raster
//!
//! Skia's CPU blur convolves with a Gaussian kernel below σ = 2 device
//! pixels and above it approximates the Gaussian with three box blurs whose
//! width is `d = ⌊σ · 3√(2π)/4 + ½⌋` (SVG's approximation; an even `d`
//! makes the third box one wider). That box chain has a standard deviation
//! of about `0.94 σ`, so a blur 4 pt wide would export 6 % narrow at 600
//! dpi; and box widths are whole pixels, so one chain reaches only some
//! σs, a third to two thirds of a pixel apart. [`image_filter`] therefore
//! gives a CPU canvas one or two blurs, one after the other, whose
//! variances add up to the asked σ² in device pixels ([`cpu_sigmas`]): a
//! box chain, and for the rest a Gaussian kernel or a second box chain. The
//! blur keeps its physical size to within an eighth of a pixel at every
//! resolution. The GPU (Metal) blur is a true Gaussian and gets σ as it
//! is.

use carto_core::art::ArtNode;
use carto_core::display_list::{Effect, Group, Item, effects_bounds};
use skia_safe::{Color4f, ImageFilter, TileMode, image_filters};

use crate::raster::sk_color;

/// `group`, the drawing of `node`, under `node`'s enabled effects: wrapped
/// in an untransformed group that carries them, or as it is when there are
/// none (a disabled effect compiles to nothing).
pub fn with_effects(node: &ArtNode, group: Group) -> Group {
    let effects = node.appearance.ir_effects();
    if effects.is_empty() {
        return group;
    }
    Group {
        effects,
        items: vec![Item::Group(group)],
        ..Group::default()
    }
}

/// The smallest σ, in device pixels, that Skia's CPU blur approximates
/// with three box blurs; below it, it convolves with a Gaussian kernel.
const CPU_BOX_MIN_SIGMA_PX: f64 = 2.0;

/// `3√(2π)/4`: the box width per σ of SVG's (and Skia's) box approximation.
fn box_width_per_sigma() -> f64 {
    3.0 * (2.0 * std::f64::consts::PI).sqrt() / 4.0
}

/// The variance, in pixels², of Skia's three box blurs of width `d`: three
/// of `d` when it is odd, two of `d` and one of `d + 1` when it is even (a
/// discrete box of width `w` has variance `(w² − 1) / 12`).
fn box_chain_variance(d: f64) -> f64 {
    if d % 2.0 == 1.0 {
        (d * d - 1.0) / 4.0
    } else {
        (3.0 * d * d + 2.0 * d - 2.0) / 12.0
    }
}

/// The σ, in pixels, that makes Skia's CPU blur use box width `d` (≥ 4):
/// a quarter inside the interval of σs that round to it.
fn sigma_for_box(d: f64) -> f64 {
    (d + 0.25) / box_width_per_sigma()
}

/// The box width whose chain's variance is nearest `variance` (≥ 4).
fn nearest_box(variance: f64) -> f64 {
    // A chain's standard deviation is about half its width.
    let centre = (2.0 * variance.max(0.0).sqrt()).round();
    (-2..=2)
        .map(|k| centre + f64::from(k))
        .filter(|d| *d >= 4.0)
        .min_by(|a, b| {
            (box_chain_variance(*a) - variance)
                .abs()
                .total_cmp(&(box_chain_variance(*b) - variance).abs())
        })
        .unwrap_or(4.0)
}

/// The σs, in device pixels, of the one or two CPU blurs, one after the
/// other, that give a Gaussian of standard deviation `sigma_px` (the second
/// 0 when one is enough): `sigma_px` itself below
/// [`CPU_BOX_MIN_SIGMA_PX`], where Skia's kernel is a Gaussian; otherwise a
/// box chain and, for the variance its width cannot reach, a second blur,
/// a Gaussian kernel when the rest is below 4 px² and a second box chain
/// when it is not, chosen so the variances add up to `sigma_px²` as nearly
/// as the pixel grid allows (see the module documentation).
pub(crate) fn cpu_sigmas(sigma_px: f32) -> [f32; 2] {
    let sigma = f64::from(sigma_px);
    if !(sigma.is_finite() && sigma >= CPU_BOX_MIN_SIGMA_PX) {
        return [sigma_px, 0.0];
    }
    let target = sigma * sigma;
    let kernel_max = CPU_BOX_MIN_SIGMA_PX * CPU_BOX_MIN_SIGMA_PX;
    // (error in variance, first σ, second σ)
    let mut best = {
        let d = nearest_box(target);
        (
            (box_chain_variance(d) - target).abs(),
            sigma_for_box(d),
            0.0,
        )
    };
    let mut d1 = 4.0;
    while box_chain_variance(d1) <= target && best.0 > 1e-9 {
        let rest = target - box_chain_variance(d1);
        let candidate = if rest < kernel_max * 0.99 {
            (0.0, sigma_for_box(d1), rest.sqrt())
        } else {
            let d2 = nearest_box(rest);
            (
                (box_chain_variance(d1) + box_chain_variance(d2) - target).abs(),
                sigma_for_box(d1),
                sigma_for_box(d2),
            )
        };
        if candidate.0 < best.0 {
            best = candidate;
        }
        d1 += 1.0;
    }
    [best.1 as f32, best.2 as f32]
}

/// `sigma`, in the canvas's local units, as the σs of the blurs to give
/// Skia, one after the other, each `(x, y)`: unchanged on the GPU (`scale`
/// `None`, one blur); on the CPU, [`cpu_sigmas`] of it in device pixels
/// along each axis, `scale` being the local-to-device scale along each.
fn skia_sigmas(sigma: f32, scale: Option<[f32; 2]>) -> [(f32, f32); 2] {
    let sigma = sigma.max(0.0);
    match scale {
        Some([sx, sy]) if sx > 0.0 && sy > 0.0 => {
            let [x1, x2] = cpu_sigmas(sigma * sx);
            let [y1, y2] = cpu_sigmas(sigma * sy);
            [(x1 / sx, y1 / sy), (x2 / sx, y2 / sy)]
        }
        _ => [(sigma, sigma), (0.0, 0.0)],
    }
}

/// `input` blurred by `sigmas`, one blur after the other; a blur of σ 0 is
/// left out.
fn blurred(sigmas: [(f32, f32); 2], input: Option<ImageFilter>) -> Option<ImageFilter> {
    sigmas
        .into_iter()
        .filter(|(x, y)| *x > 0.0 || *y > 0.0)
        .fold(input, |input, sigma| {
            image_filters::blur(sigma, TileMode::Decal, input.clone(), None).or(input)
        })
}

/// The Skia image filter of `effects`, chained in order, for a canvas
/// whose local-to-device scale along each axis is `cpu_scale` when it
/// draws on the CPU (`None` on the GPU); `None` when they change nothing.
/// A drop shadow is the shadow alone (`drop_shadow_only`) of its input
/// blurred, merged under the input, so its blur can be the one or two
/// blurs [`skia_sigmas`] gives.
pub(crate) fn image_filter(effects: &[Effect], cpu_scale: Option<[f32; 2]>) -> Option<ImageFilter> {
    let mut filter: Option<ImageFilter> = None;
    for effect in effects {
        let next = match *effect {
            Effect::DropShadow {
                offset,
                sigma,
                color,
            } => {
                let [first, second] = skia_sigmas(sigma, cpu_scale);
                let shadow = image_filters::drop_shadow_only(
                    (offset[0], offset[1]),
                    second,
                    Color4f::from(sk_color(color)),
                    None,
                    blurred([first, (0.0, 0.0)], filter.clone()),
                    None,
                );
                // Merged with no input, the source is the layer itself.
                image_filters::merge([shadow, filter.clone()], None)
            }
            Effect::EdgeLight {
                inner,
                offset,
                spread,
                sigma,
                color,
                blend,
            } => {
                // Build the effect from this stage's alpha. Erosion gives the
                // full-strength interior edge and dilation its exterior counterpart.
                let mut edge = filter.clone();
                if spread > 0.0 {
                    edge = if inner {
                        image_filters::erode((spread, spread), edge, None)
                    } else {
                        image_filters::dilate((spread, spread), edge, None)
                    };
                }
                edge = blurred(skia_sigmas(sigma, cpu_scale), edge);
                if offset != [0.0; 2] {
                    edge = image_filters::offset((offset[0], offset[1]), edge, None);
                }
                // The positive alpha difference isolates either side of the
                // boundary. In particular, a uniformly translucent interior has
                // no edge; source-out would tint it by alpha × (1 − alpha).
                let (larger, smaller) = if inner {
                    (filter.clone(), edge)
                } else {
                    (edge, filter.clone())
                };
                let mask =
                    image_filters::arithmetic(0.0, 1.0, -1.0, 0.0, true, smaller, larger, None);
                let tint =
                    skia_safe::color_filters::blend(sk_color(color), skia_safe::BlendMode::SrcIn)
                        .and_then(|cf| image_filters::color_filter(cf, mask, None));
                if inner {
                    let painted = image_filters::blend(
                        crate::raster::sk_blend(blend),
                        filter.clone(),
                        tint,
                        None,
                    );
                    // Keep the input's silhouette, including translucent edges.
                    image_filters::blend(
                        skia_safe::BlendMode::SrcATop,
                        filter.clone(),
                        painted,
                        None,
                    )
                } else {
                    image_filters::blend(crate::raster::sk_blend(blend), tint, filter.clone(), None)
                }
            }
            Effect::Blur { sigma } => blurred(skia_sigmas(sigma, cpu_scale), filter.clone()),
        };
        if next.is_some() {
            filter = next;
        }
    }
    filter
}

/// `[min_x, min_y, max_x, max_y]` of what `items` draw, in their space: a
/// path's control points grown by its stroke (twice its width, which covers
/// a miter join), a text's ink and halo, an image's rectangle, a group's
/// through its transform, cut to its clip and grown by its effects. `None`
/// when they draw nothing measurable. A generous box for a filter region,
/// not a hit test.
pub(crate) fn content_bounds(items: &[Item]) -> Option<[f32; 4]> {
    items.iter().filter_map(item_bounds).reduce(union)
}

fn union(a: [f32; 4], b: [f32; 4]) -> [f32; 4] {
    [
        a[0].min(b[0]),
        a[1].min(b[1]),
        a[2].max(b[2]),
        a[3].max(b[3]),
    ]
}

fn grow(b: [f32; 4], by: f32) -> [f32; 4] {
    [b[0] - by, b[1] - by, b[2] + by, b[3] + by]
}

fn item_bounds(item: &Item) -> Option<[f32; 4]> {
    match item {
        Item::Path(p) => {
            let stroke = p.stroke.as_ref().map_or(0.0, |s| s.width.max(0.0) * 2.0);
            p.path.bounds().map(|b| grow(b, stroke))
        }
        Item::Text(t) => {
            let halo = t.halo.as_ref().map_or(0.0, |h| h.width.max(0.0));
            crate::text::ink_bounds(t).map(|b| grow(b, halo))
        }
        Item::Image(i) => {
            let [x, y, w, h] = i.dest;
            Some([x, y, x + w, y + h])
        }
        Item::Group(g) => group_bounds(g),
    }
}

/// [`content_bounds`] of `g` in its parent's space.
fn group_bounds(g: &Group) -> Option<[f32; 4]> {
    let mut b = content_bounds(&g.items)?;
    if let Some(clip) = g.clip.as_ref().and_then(|c| c.bounds()) {
        b = [
            b[0].max(clip[0]),
            b[1].max(clip[1]),
            b[2].min(clip[2]),
            b[3].min(clip[3]),
        ];
        if b[0] > b[2] || b[1] > b[3] {
            return None;
        }
    }
    let b = effects_bounds(&g.effects, b);
    if !g.is_transformed() {
        return Some(b);
    }
    let [a, bb, c, d, e, f] = g.transform;
    let corners = [[b[0], b[1]], [b[2], b[1]], [b[0], b[3]], [b[2], b[3]]]
        .map(|[x, y]| [a * x + c * y + e, bb * x + d * y + f]);
    corners
        .iter()
        .map(|p| [p[0], p[1], p[0], p[1]])
        .reduce(union)
}

/// The SVG filter region of a group with effects: its items' bounds grown
/// by the effects' reach (and one more point, for anti-aliasing), in the
/// group's own space; `None` when its items draw nothing measurable.
pub(crate) fn svg_filter_region(g: &Group) -> Option<[f32; 4]> {
    content_bounds(&g.items).map(|b| grow(effects_bounds(&g.effects, b), 1.0))
}

#[cfg(test)]
mod tests;
