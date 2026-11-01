//! Frame-linked scale bars on a page (#853): what a scale bar measures on
//! the map frame it is linked to, and the bar drawn from it.
//!
//! # Measuring
//!
//! A bar measures along its frame's x axis at the frame's resolved centre
//! (`carto_core::art::frame::resolve`, so a fitted frame is measured where
//! it is centred), in the frame CRS (its own, or the project's). Two points
//! one page point apart on the page, `centre ± m/2` along x (`m` the frame
//! CRS units one point spans), are mapped to EPSG:4326 and their geodesic
//! distance on the WGS 84 ellipsoid (`geographiclib_rs`) taken:
//!
//! - in a **geographic** frame CRS the bar is measured by that geodesic
//!   ([`MeasureMethod::Geodesic`]);
//! - in a **projected** frame CRS ([`MeasureMethod::Projected`]) the ratio
//!   of the projected distance to the geodesic one is the scale factor `k`
//!   ([`FrameMeasure::scale_factor`], in CRS units per ground metre: k for
//!   a CRS in metres, as ADR 0015's `m` assumes), and a page point spans
//!   `m / k` ground metres. A transverse Mercator frame on its central
//!   meridian has k = 0.9996, so its 1 km is 0.9996 km of grid.
//!
//! The same ratio is sampled at the midpoints of the frame extent's edges
//! and at its corners (a turned frame's, #895: its box's, each measured
//! along the box's x axis, which its view turns on the map). When those
//! differ from the centre's by more than
//! [`SCALE_VARIES_THRESHOLD`] (1 %), or one of them has no place in
//! EPSG:4326 (a world map's corner off the globe), the scale varies over
//! the frame: the bar is still the centre's, and its note says "scale
//! varies; measured at centre" instead of "measured at frame centre". A
//! point is on the globe only when it maps to EPSG:4326 and back to within
//! 1/100 of a page point of itself, since a projection's inverse may give a
//! longitude for a point past its map's edge. A centre that cannot be
//! measured (it has no place on the globe, or the CRS cannot be used) is an
//! error: the page compiler reports it as a page
//! warning and draws nothing for the bar.
//!
//! # Drawing
//!
//! The bar is the largest nice ground length (1, 2 or 5 × 10ⁿ in metres or
//! kilometres, feet or miles: `carto_core::art::furniture::nice_length`)
//! whose page length is at most the node's `length_hint_pt`. It is drawn
//! in the node's own space as `carto_core::art::furniture::geometry` lays
//! it out, in the node's fill: alternating blocks (ink and white, outlined
//! in ink) or a line with ticks, a number centred over each division and
//! the unit after the last (only 0 and the last when the numbers would run
//! into each other), and the note under the bar. Labels are
//! display-list text, set by the label shaper as every text is. Nothing of
//! this is stored: it is derived from the frame each time the page is
//! compiled, so a change to the frame's scale, centre, CRS or size changes
//! the bar.

use std::sync::LazyLock;

use carto_core::Project;
use carto_core::art::furniture::{self, ScaleBarGeometry};
use carto_core::art::text::text_item;
use carto_core::art::{ArtKind, ArtNode, ScaleBarStyle, ScaleUnits, TextAlign, frame};
use carto_core::display_list::{Group, Item, LineCap, LineJoin, Path, PathItem, Stroke, TextItem};
use carto_core::style::Color;
use geographiclib_rs::{Geodesic, InverseGeodesic};
use serde::Serialize;

/// The relative spread of the ground length a page point spans, over the
/// frame's extent, above which a frame's scale "varies".
pub const SCALE_VARIES_THRESHOLD: f64 = 0.01;

/// The note a bar measured at its frame's centre carries.
pub const NOTE_AT_CENTRE: &str = "measured at frame centre";
/// The note a bar carries when the scale varies over its frame.
pub const NOTE_SCALE_VARIES: &str = "scale varies; measured at centre";

/// The least space between two numbers, in ems of the label font; closer,
/// the inner divisions go unlabelled.
const LABEL_GAP_EM: f64 = 0.3;

/// How far, in page points of the frame, a point mapped to EPSG:4326 and
/// back may land from where it was and still be on the globe.
const ROUND_TRIP_PT: f64 = 0.01;

static WGS84: LazyLock<Geodesic> = LazyLock::new(Geodesic::wgs84);

/// How a frame's ground distance is measured: by the geodesic in a
/// geographic CRS, or by the projected distance and the scale factor k.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum MeasureMethod {
    Geodesic,
    Projected,
}

impl MeasureMethod {
    pub const fn name(self) -> &'static str {
        match self {
            MeasureMethod::Geodesic => "geodesic",
            MeasureMethod::Projected => "projected",
        }
    }
}

/// What a page point of a map frame spans on the ground, along its x axis
/// at its resolved centre (see the module documentation).
#[derive(Debug, Clone, PartialEq, Serialize, schemars::JsonSchema)]
pub struct FrameMeasure {
    /// The frame CRS, its own or the project's.
    pub crs: String,
    /// `[x, y]` in `crs` where it is measured: the frame's resolved centre.
    pub center: [f64; 2],
    pub method: MeasureMethod,
    /// Ground metres one page point spans there.
    pub ground_m_per_pt: f64,
    /// Under `projected`, the projected distance over the geodesic one:
    /// CRS units per ground metre, the scale factor k for a CRS in metres.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scale_factor: Option<f64>,
    /// The ground length a page point spans differs over the frame's
    /// extent by more than [`SCALE_VARIES_THRESHOLD`], or part of the
    /// extent has no place on the globe.
    pub scale_varies: bool,
}

/// A scale bar as drawn: what its frame measures, its ground and page
/// lengths and its labels. Derived when asked, never stored.
#[derive(Debug, Clone, PartialEq, Serialize, schemars::JsonSchema)]
pub struct ScaleBarLayout {
    #[serde(flatten)]
    pub measure: FrameMeasure,
    /// The bar's whole ground length, in metres.
    pub ground_length_m: f64,
    /// The bar's length on the page, in points.
    pub length_pt: f64,
    /// The unit its labels are in: `m`, `km`, `ft` or `mi`.
    pub unit: String,
    /// The number at each division, from `0` at the left end to the whole
    /// length at the right, in `unit`.
    pub labels: Vec<String>,
    /// [`NOTE_AT_CENTRE`] or [`NOTE_SCALE_VARIES`], drawn under the bar
    /// unless its label format hides it.
    pub note: String,
}

/// Why a scale bar has no measurement: its message names the bar and what
/// is wrong.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScaleBarError(pub String);

impl std::fmt::Display for ScaleBarError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for ScaleBarError {}

/// The ground metres per CRS unit between `a` and `b` (mapped to EPSG:4326,
/// x longitude), `units` apart in the CRS; `None` when either has no place
/// on the globe.
fn ground_per_unit(a: Option<[f64; 2]>, b: Option<[f64; 2]>, units: f64) -> Option<f64> {
    let ([lon1, lat1], [lon2, lat2]) = (a?, b?);
    let on_globe = |lon: f64, lat: f64| lon.is_finite() && lat.is_finite() && lat.abs() <= 90.0;
    if !(on_globe(lon1, lat1) && on_globe(lon2, lat2)) {
        return None;
    }
    let s: f64 = WGS84.inverse(lat1, lon1, lat2, lon2);
    let r = s / units;
    (r.is_finite() && r > 0.0).then_some(r)
}

/// What a page point of the map frame `node` spans on the ground (see the
/// module documentation), in `project`; `None` for another kind. An error
/// names the frame when its centre cannot be measured.
pub fn measure_frame(project: &Project, node: &ArtNode) -> Option<Result<FrameMeasure, String>> {
    let ArtKind::Frame { w, h, view, .. } = &node.kind else {
        return None;
    };
    let crs = view.crs.as_ref().unwrap_or(&project.crs).to_auth_string();
    let degrees = carto_data::geographic_degrees_per_unit(&crs);
    let (center, _) = frame::resolve(view, *w, *h, degrees);
    let m = frame::resolved_units_per_point(view, *w, *h, degrees);
    let points: Vec<[f64; 2]> = if frame::turn_deg(view) != 0.0 {
        // A turned view (#895): the box's centre, edges' midpoints and
        // corners, each half a point either way along the box's x axis.
        let (hw, hh) = (*w / 2.0, *h / 2.0);
        let local = |u: f64, v: f64| frame::from_local(view, *w, *h, degrees, [u, v]);
        [
            [hw, hh],
            [0.0, hh],
            [*w, hh],
            [hw, 0.0],
            [hw, *h],
            [0.0, 0.0],
            [*w, 0.0],
            [0.0, *h],
            [*w, *h],
        ]
        .iter()
        .flat_map(|&[u, v]| [local(u - 0.5, v), local(u + 0.5, v)])
        .collect()
    } else {
        let [x0, y0, x1, y1] = frame::extent(view, *w, *h, degrees);
        let (xm, ym) = ((x0 + x1) / 2.0, (y0 + y1) / 2.0);
        // The centre first, then the edges' midpoints and the corners.
        let samples = [
            center,
            [x0, ym],
            [x1, ym],
            [xm, y0],
            [xm, y1],
            [x0, y0],
            [x1, y0],
            [x0, y1],
            [x1, y1],
        ];
        let half = m / 2.0;
        samples
            .iter()
            .flat_map(|&[x, y]| [[x - half, y], [x + half, y]])
            .collect()
    };
    let mapped = carto_data::transform_points(&points, &crs, "EPSG:4326");
    // A projection's inverse may give a place for a point off its map (an
    // Equal Earth x past the world's edge wraps its longitude): a point is
    // on the globe only when it maps back to itself, within 1/100 point.
    let lonlat: Vec<[f64; 2]> = mapped
        .iter()
        .map(|p| p.unwrap_or([f64::NAN, f64::NAN]))
        .collect();
    let back = carto_data::transform_points(&lonlat, "EPSG:4326", &crs);
    let mapped: Vec<Option<[f64; 2]>> = mapped
        .iter()
        .zip(&back)
        .zip(&points)
        .map(|((there, back), p)| {
            let [bx, by] = (*back)?;
            ((bx - p[0]).hypot(by - p[1]) <= ROUND_TRIP_PT * m).then_some(*there)?
        })
        .collect();
    let ratios: Vec<Option<f64>> = mapped
        .chunks(2)
        .map(|pair| ground_per_unit(pair[0], pair[1], m))
        .collect();
    let Some(Some(at_centre)) = ratios.first().copied() else {
        return Some(Err(format!(
            "map frame “{}” ({}) has no place on the globe at its centre {}, {} in {crs}, so \
             its ground scale cannot be measured",
            node.name, node.id, center[0], center[1]
        )));
    };
    let scale_varies = ratios[1..].iter().any(|r| match r {
        Some(r) => (r - at_centre).abs() > SCALE_VARIES_THRESHOLD * at_centre,
        None => true,
    });
    let (method, scale_factor) = match degrees {
        Some(_) => (MeasureMethod::Geodesic, None),
        None => (MeasureMethod::Projected, Some(1.0 / at_centre)),
    };
    Some(Ok(FrameMeasure {
        crs,
        center,
        method,
        ground_m_per_pt: m * at_centre,
        scale_factor,
        scale_varies,
    }))
}

/// `v` to at most three decimals, without trailing zeros.
fn number(v: f64) -> String {
    let text = format!("{v:.3}");
    let text = text.trim_end_matches('0').trim_end_matches('.');
    if text == "-0" {
        "0".into()
    } else {
        text.into()
    }
}

/// The scale bar `node` among its page's `items`, measured on its linked
/// frame in `project`; `None` for another kind. An error names the bar and
/// why it has no measurement: its frame is not a map frame on its page, or
/// the frame's centre cannot be measured.
pub fn layout(
    project: &Project,
    node: &ArtNode,
    items: &[ArtNode],
) -> Option<Result<ScaleBarLayout, ScaleBarError>> {
    let ArtKind::ScaleBar {
        frame: frame_id,
        units,
        segments,
        length_hint_pt,
        ..
    } = &node.kind
    else {
        return None;
    };
    let refuse = |why: String| {
        Some(Err(ScaleBarError(format!(
            "scale bar “{}” ({}) {why}; nothing is drawn",
            node.name, node.id
        ))))
    };
    // On its page, in a group or not (#855).
    let Some((linked, _)) = carto_core::art::group::find_placed(items, *frame_id) else {
        return refuse(format!(
            "measures the map frame {frame_id}, which is not on its page"
        ));
    };
    let measure = match measure_frame(project, linked) {
        None => {
            return refuse(format!(
                "measures “{}” ({frame_id}), which is a {}, not a map frame",
                linked.name,
                linked.kind.noun()
            ));
        }
        Some(Err(why)) => return refuse(format!("cannot be measured: {why}")),
        Some(Ok(measure)) => measure,
    };
    Some(
        bar_layout(measure, *units, *segments, *length_hint_pt).map_err(|why| {
            ScaleBarError(format!(
                "scale bar “{}” ({}) {why}; nothing is drawn",
                node.name, node.id
            ))
        }),
    )
}

/// The bar a frame measured as `measure` gives `units`, `segments` and a
/// length hint.
fn bar_layout(
    measure: FrameMeasure,
    units: ScaleUnits,
    segments: u8,
    length_hint_pt: f64,
) -> Result<ScaleBarLayout, String> {
    let max_m = length_hint_pt * measure.ground_m_per_pt;
    let [(small, small_m), (large, large_m)] = units.units();
    let (unit, per_unit) = if max_m >= large_m {
        (large, large_m)
    } else {
        (small, small_m)
    };
    let Some(length) = furniture::nice_length(max_m / per_unit) else {
        return Err(format!("has no length: {max_m} m is not a ground length"));
    };
    let ground_length_m = length * per_unit;
    let length_pt = ground_length_m / measure.ground_m_per_pt;
    let n = f64::from(segments.max(1));
    let labels = (0..=segments.max(1))
        .map(|i| number(length * f64::from(i) / n))
        .collect();
    let note = if measure.scale_varies {
        NOTE_SCALE_VARIES
    } else {
        NOTE_AT_CENTRE
    };
    Ok(ScaleBarLayout {
        measure,
        ground_length_m,
        length_pt,
        unit: unit.to_string(),
        labels,
        note: note.to_string(),
    })
}

/// A closed rectangle `(x0, y0)–(x1, y1)`.
fn rect(x0: f64, y0: f64, x1: f64, y1: f64) -> Path {
    let [x0, y0, x1, y1] = [x0, y0, x1, y1].map(|v| v as f32);
    let mut p = Path::new();
    p.move_to([x0, y0])
        .line_to([x1, y0])
        .line_to([x1, y1])
        .line_to([x0, y1])
        .close();
    p
}

fn line(ink: Color, width: f64) -> Stroke {
    Stroke {
        paint: ink.into(),
        width: width as f32,
        cap: LineCap::Butt,
        join: LineJoin::Miter,
        dash: None,
    }
}

/// The bar's blocks or ticks, in `ink`, `length_pt` long.
fn bar_items(
    style: ScaleBarStyle,
    segments: u8,
    length_pt: f64,
    g: &ScaleBarGeometry,
    ink: Color,
) -> Vec<Item> {
    let (top, bottom) = (g.bar_top, g.bar_top + g.bar_height);
    let n = segments.max(1);
    let x = |i: u8| length_pt * f64::from(i) / f64::from(n);
    let mut items = Vec::new();
    match style {
        ScaleBarStyle::Alternating => {
            for i in 0..n {
                let paint = if i % 2 == 0 { ink } else { Color::WHITE };
                items.push(Item::Path(PathItem {
                    path: rect(x(i), top, x(i + 1), bottom),
                    fill: Some(paint.into()),
                    stroke: None,
                    feature: None,
                }));
            }
            items.push(Item::Path(PathItem {
                path: rect(0.0, top, length_pt, bottom),
                fill: None,
                stroke: Some(line(ink, g.line_width)),
                feature: None,
            }));
        }
        ScaleBarStyle::Ticks => {
            let mut p = Path::new();
            let (bottom32, top32) = (bottom as f32, top as f32);
            p.move_to([0.0, bottom32])
                .line_to([length_pt as f32, bottom32]);
            for i in 0..=n {
                let xi = x(i) as f32;
                p.move_to([xi, top32]).line_to([xi, bottom32]);
            }
            items.push(Item::Path(PathItem {
                path: p,
                fill: None,
                stroke: Some(line(ink, g.line_width)),
                feature: None,
            }));
        }
    }
    items
}

/// The group that draws the scale bar `node` among its page's `items`
/// under its transform, in its fill; `None` when it has no fill or cannot
/// be measured, which `warnings` then says. A label font that is not
/// installed is reported there too.
pub(super) fn scale_bar_group(
    project: &Project,
    node: &ArtNode,
    items: &[ArtNode],
    warnings: &mut Vec<String>,
) -> Option<Group> {
    let ArtKind::ScaleBar {
        segments,
        style,
        label_format,
        ..
    } = &node.kind
    else {
        return None;
    };
    let laid = match layout(project, node, items)? {
        Ok(laid) => laid,
        Err(e) => {
            warnings.push(e.0);
            return None;
        }
    };
    let ink = node.appearance.fill_paint()?.color();
    let g = furniture::geometry(label_format);
    let font = &label_format.font;
    let mut drawn = bar_items(*style, *segments, laid.length_pt, &g, ink);
    let n = laid.labels.len().saturating_sub(1).max(1) as f64;
    let labels: Vec<(TextItem, f64)> = laid
        .labels
        .iter()
        .enumerate()
        .map(|(i, label)| {
            let x = laid.length_pt * i as f64 / n;
            let item = text_item(
                label,
                font,
                TextAlign::Center,
                0.0,
                [x, g.label_baseline],
                ink,
            );
            let width = crate::text::measure(&item).map_or(0.0, |b| f64::from(b[2] - b[0]));
            (item, width)
        })
        .collect();
    // Numbers that would run into each other leave the inner divisions
    // unlabelled: 0 and the whole length stay.
    let spacing = laid.length_pt / n;
    let crowded = labels
        .windows(2)
        .any(|w| (w[0].1 + w[1].1) / 2.0 + LABEL_GAP_EM * font.size_pt > spacing);
    let last = labels.len().saturating_sub(1);
    let mut last_width = 0.0;
    for (i, (item, width)) in labels.into_iter().enumerate() {
        if crowded && i != 0 && i != last {
            continue;
        }
        last_width = width;
        drawn.push(Item::Text(item));
    }
    let unit_x = laid.length_pt + last_width / 2.0 + 0.25 * font.size_pt;
    let unit = text_item(
        &laid.unit,
        font,
        TextAlign::Left,
        0.0,
        [unit_x, g.label_baseline],
        ink,
    );
    if let Some(w) = substitution(node, &unit, &font.family) {
        warnings.push(w);
    }
    drawn.push(Item::Text(unit));
    if label_format.show_note {
        let note_font = carto_core::art::FontSpec {
            size_pt: g.note_size,
            ..font.clone()
        };
        drawn.push(Item::Text(text_item(
            &laid.note,
            &note_font,
            TextAlign::Left,
            0.0,
            [0.0, g.note_baseline],
            ink,
        )));
    }
    Some(Group {
        name: Some(node.name.clone()),
        transform: node.transform.map(|v| v as f32),
        items: drawn,
        ..Group::default()
    })
}

/// A warning when `item` is set in another family than `family`, as point
/// text's (`crate::art_text::substitution_warning`); a north arrow's "N"
/// too (#865).
pub(super) fn substitution(node: &ArtNode, item: &TextItem, family: &str) -> Option<String> {
    let resolved = crate::text::family(item);
    if resolved
        .as_deref()
        .is_some_and(|r| r.eq_ignore_ascii_case(family.trim()))
    {
        return None;
    }
    let instead = match resolved {
        Some(r) => format!("its labels are set in “{r}” instead"),
        None => "no installed face can set its labels".to_string(),
    };
    Some(format!(
        "artwork “{}” ({}) asks for the font “{family}”, which is not installed; {instead}",
        node.name, node.id
    ))
}

#[cfg(test)]
mod tests;
