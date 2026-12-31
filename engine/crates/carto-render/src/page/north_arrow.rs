//! Frame-linked north arrows on a page (#865): the meridian convergence of
//! the map frame an arrow is linked to, at its reference, and the arrow
//! drawn from it.
//!
//! # Measuring
//!
//! An arrow takes north at its reference: the frame's resolved centre
//! (`carto_core::art::frame::resolve`, so a fitted frame is measured where
//! it is centred) or a geo-anchored point, reprojected from the CRS it was
//! placed in to the frame CRS (its own, or the project's) each time it is
//! read, never rewritten. The reference is mapped to EPSG:4326; it is on
//! the globe only when it maps back to within 1/100 of a page point of
//! itself, as a scale bar's centre must
//! (`super::scale_bar::measure_frame`). A small geodesic step due north on
//! the WGS 84 ellipsoid (`geographiclib_rs`'s direct problem, half the
//! ground a page point spans, between 1 m and 1 km) is mapped back to the
//! frame CRS, and the convergence is the angle from the grid's y axis to
//! that step: `γ = −atan2(dx, dy)` in degrees, positive when grid north
//! lies east (clockwise) of true north. In a geographic frame CRS the
//! meridians are the grid's y axis, so γ is 0. A reference off the globe,
//! at a pole (within [`POLE_MARGIN_DEG`]) or that the frame CRS cannot take
//! is an error: the page compiler reports it as a page warning and draws
//! nothing for the arrow.
//!
//! # Rotation
//!
//! Angles are degrees clockwise from page up (ADR 0015 §Rotation): grid
//! north on the page is the frame node's rotation on the page plus its
//! `view.rotation_deg` (#895 turns frames both ways), true north is grid
//! north − γ, and the arrow is drawn turned by the north its mode shows
//! minus its own rotation on the page, so turning its box never changes
//! where it points.
//!
//! # Drawing
//!
//! In the node's own space the arrow turns about its box's centre
//! (`carto_core::art::north_arrow::geometry`): a needle filled with the
//! node's ink, or split down its axis (the left half in ink, the right
//! white, outlined in ink), and an "N" over its tip set by the label shaper
//! as every text is. Nothing of this is stored.

use std::sync::LazyLock;

use carto_core::Project;
use carto_core::art::north_arrow::{self as model, NorthArrowGeometry};
use carto_core::art::text::text_item;
use carto_core::art::transform::{Affine, rotation};
use carto_core::art::{
    ArtKind, ArtNode, FrameView, NorthArrowStyle, NorthMode, NorthReference, TextAlign, frame,
    group,
};
use carto_core::display_list::{Group, Item, LineCap, LineJoin, Path, PathItem, Stroke};
use carto_core::style::Color;
use geographiclib_rs::{DirectGeodesic, Geodesic};
use serde::Serialize;

/// How close to a pole, in degrees of latitude, a reference has no north:
/// every direction there is south (or north).
pub const POLE_MARGIN_DEG: f64 = 0.01;

/// How far, in page points of the frame, a point mapped to EPSG:4326 and
/// back may land from where it was and still be on the globe (as
/// `scale_bar`'s).
const ROUND_TRIP_PT: f64 = 0.01;

/// The shortest and longest geodesic step north, in metres.
const STEP_M: (f64, f64) = (1.0, 1000.0);

static WGS84: LazyLock<Geodesic> = LazyLock::new(Geodesic::wgs84);

/// Where a frame's north is taken and its meridian convergence there.
#[derive(Debug, Clone, PartialEq, Serialize, schemars::JsonSchema)]
pub struct NorthMeasure {
    /// The frame CRS, its own or the project's.
    pub crs: String,
    /// `[x, y]` of the reference in `crs`.
    pub reference_xy: [f64; 2],
    /// `[longitude, latitude]` of the reference in EPSG:4326, degrees.
    pub reference_lonlat: [f64; 2],
    /// The meridian convergence γ of `crs` at the reference, in degrees:
    /// positive when grid north lies east (clockwise) of true north; 0 in a
    /// geographic CRS.
    pub convergence_deg: f64,
}

/// A north arrow as drawn: what its frame measures and where each north
/// points on the page. Derived when asked, never stored.
#[derive(Debug, Clone, PartialEq, Serialize, schemars::JsonSchema)]
pub struct NorthArrowLayout {
    /// The north the arrow shows.
    pub mode: NorthMode,
    #[serde(flatten)]
    pub measure: NorthMeasure,
    /// Grid north on the page, degrees clockwise from page up: the frame's
    /// rotation on the page plus its view's rotation.
    pub grid_north_deg: f64,
    /// True north on the page: grid north − γ.
    pub true_north_deg: f64,
    /// What the arrow is turned by in its own space: the north its mode
    /// shows minus the arrow's own rotation on the page.
    pub drawn_deg: f64,
}

/// Why a north arrow has no direction: its message names the arrow and
/// what is wrong.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NorthArrowError(pub String);

impl std::fmt::Display for NorthArrowError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for NorthArrowError {}

/// `deg` in (−180, 180].
fn normalized(deg: f64) -> f64 {
    let d = deg.rem_euclid(360.0);
    if d > 180.0 { d - 360.0 } else { d }
}

/// The rotation of `t` on the page, degrees clockwise.
fn rotation_of(t: &Affine) -> f64 {
    t[1].atan2(t[0]).to_degrees()
}

/// The convergence of the frame CRS at `xy` (in it), `m` its units per
/// page point and `degrees` its degrees per unit when it is geographic:
/// `([lon, lat], γ)`, or why there is none.
fn convergence_at(
    crs: &str,
    xy: [f64; 2],
    m: f64,
    degrees: Option<f64>,
) -> Result<([f64; 2], f64), String> {
    let off_globe = || format!("{}, {} in {crs} has no place on the globe", xy[0], xy[1]);
    let Some([lon, lat]) = carto_data::transform_points(&[xy], crs, "EPSG:4326")[0] else {
        return Err(off_globe());
    };
    // A projection's inverse may give a place for a point off its map: on
    // the globe only when it maps back to itself.
    let back = carto_data::transform_points(&[[lon, lat]], "EPSG:4326", crs)[0];
    let returns = back.is_some_and(|[bx, by]| (bx - xy[0]).hypot(by - xy[1]) <= ROUND_TRIP_PT * m);
    if !(returns && lon.is_finite() && lat.is_finite() && lat.abs() <= 90.0) {
        return Err(off_globe());
    }
    if 90.0 - lat.abs() < POLE_MARGIN_DEG {
        return Err(format!(
            "{}, {} in {crs} is at a pole ({lat}° latitude), where north has no direction",
            xy[0], xy[1]
        ));
    }
    if degrees.is_some() {
        return Ok(([lon, lat], 0.0));
    }
    let step = (m / 2.0).clamp(STEP_M.0, STEP_M.1);
    let (lat2, lon2): (f64, f64) = WGS84.direct(lat, lon, 0.0, step);
    let north = carto_data::transform_points(&[[lon2, lat2]], "EPSG:4326", crs)[0];
    let Some([nx, ny]) = north else {
        return Err(format!(
            "the frame CRS {crs} cannot take a step north from {lon}, {lat}"
        ));
    };
    let (dx, dy) = (nx - xy[0], ny - xy[1]);
    let gamma = -dx.atan2(dy).to_degrees();
    if !(gamma.is_finite() && dx.hypot(dy) > 0.0) {
        return Err(format!("the frame CRS {crs} has no north at {lon}, {lat}"));
    }
    Ok(([lon, lat], gamma))
}

/// Where the map frame `node` takes north for `reference` and its
/// convergence there (see the module documentation), in `project`; `None`
/// for another kind. An error names the frame when there is none.
pub fn measure_frame(
    project: &Project,
    node: &ArtNode,
    reference: &NorthReference,
) -> Option<Result<NorthMeasure, String>> {
    let ArtKind::Frame { w, h, view, .. } = &node.kind else {
        return None;
    };
    let crs = view.crs.as_ref().unwrap_or(&project.crs).to_auth_string();
    let degrees = carto_data::geographic_degrees_per_unit(&crs);
    let m = frame::resolved_units_per_point(view, *w, *h, degrees);
    let xy = match reference {
        NorthReference::FrameCentre => frame::resolve(view, *w, *h, degrees).0,
        NorthReference::Point(p) => {
            let from = p.crs.to_auth_string();
            match carto_data::transform_points(&[[p.x, p.y]], &from, &crs)[0] {
                Some(xy) => xy,
                None => {
                    return Some(Err(format!(
                        "its reference {}, {} in {from} cannot be taken to map frame “{}” ({})'s \
                         CRS {crs}",
                        p.x, p.y, node.name, node.id
                    )));
                }
            }
        }
    };
    Some(
        convergence_at(&crs, xy, m, degrees)
            .map(|(lonlat, gamma)| NorthMeasure {
                crs: crs.clone(),
                reference_xy: xy,
                reference_lonlat: lonlat,
                convergence_deg: gamma,
            })
            .map_err(|why| {
                format!(
                    "map frame “{}” ({})'s reference {why}, so its north cannot be measured",
                    node.name, node.id
                )
            }),
    )
}

/// Grid north on the page of a frame placed by `world` showing `view`.
pub fn grid_north(world: &Affine, view: &FrameView) -> f64 {
    normalized(rotation_of(world) + view.rotation_deg)
}

/// The north arrow `node` among its page's `items`, measured on its linked
/// frame in `project` and placed on the page by `world` (its transform
/// after its groups'); `None` for another kind. An error names the arrow
/// and why it has no direction.
pub fn layout_at(
    project: &Project,
    node: &ArtNode,
    world: &Affine,
    items: &[ArtNode],
) -> Option<Result<NorthArrowLayout, NorthArrowError>> {
    let ArtKind::NorthArrow {
        frame: frame_id,
        mode,
        reference,
        ..
    } = &node.kind
    else {
        return None;
    };
    let refuse = |why: String| {
        Some(Err(NorthArrowError(format!(
            "north arrow “{}” ({}) {why}; nothing is drawn",
            node.name, node.id
        ))))
    };
    // On its page, in a group or not (#855).
    let Some((linked, frame_world)) = group::find_placed(items, *frame_id) else {
        return refuse(format!(
            "points for the map frame {frame_id}, which is not on its page"
        ));
    };
    let measure = match measure_frame(project, linked, reference) {
        None => {
            return refuse(format!(
                "points for “{}” ({frame_id}), which is a {}, not a map frame",
                linked.name,
                linked.kind.noun()
            ));
        }
        Some(Err(why)) => return refuse(format!("cannot be measured: {why}")),
        Some(Ok(measure)) => measure,
    };
    let ArtKind::Frame { view, .. } = &linked.kind else {
        unreachable!("measured above");
    };
    let grid = grid_north(&frame_world, view);
    let true_north = normalized(grid - measure.convergence_deg);
    let shown = match mode {
        NorthMode::True => true_north,
        NorthMode::Grid => grid,
    };
    Some(Ok(NorthArrowLayout {
        mode: *mode,
        measure,
        grid_north_deg: grid,
        true_north_deg: true_north,
        drawn_deg: normalized(shown - rotation_of(world)),
    }))
}

/// [`layout_at`] where `node` is on the page among `items`.
pub fn layout(
    project: &Project,
    node: &ArtNode,
    items: &[ArtNode],
) -> Option<Result<NorthArrowLayout, NorthArrowError>> {
    let world = group::find_placed(items, node.id).map_or(node.transform, |(_, t)| t);
    layout_at(project, node, &world, items)
}

/// A closed polygon through `points`.
fn polygon(points: &[[f64; 2]]) -> Path {
    let mut p = Path::new();
    let mut points = points.iter().map(|q| q.map(|v| v as f32));
    if let Some(first) = points.next() {
        p.move_to(first);
        for q in points {
            p.line_to(q);
        }
        p.close();
    }
    p
}

fn filled(path: Path, paint: Color) -> Item {
    Item::Path(PathItem {
        path,
        fill: Some(paint.into()),
        stroke: None,
        feature: None,
    })
}

/// The needle in `style`, in `ink`, in its turned frame.
fn needle_items(style: NorthArrowStyle, g: &NorthArrowGeometry, ink: Color) -> Vec<Item> {
    let tip = [0.0, g.tip];
    let right = [g.half_width, g.tail];
    let notch = [0.0, g.notch];
    let left = [-g.half_width, g.tail];
    match style {
        NorthArrowStyle::Arrow => vec![filled(polygon(&[tip, right, notch, left]), ink)],
        NorthArrowStyle::Split => vec![
            filled(polygon(&[tip, notch, left]), ink),
            filled(polygon(&[tip, right, notch]), Color::WHITE),
            Item::Path(PathItem {
                path: polygon(&[tip, right, notch, left]),
                fill: None,
                stroke: Some(Stroke {
                    paint: ink.into(),
                    width: g.line_width as f32,
                    cap: LineCap::Butt,
                    join: LineJoin::Miter,
                    dash: None,
                }),
                feature: None,
            }),
        ],
    }
}

/// The group that draws the north arrow `node` among its page's `items`,
/// in a space whose transform to the page is `parent`, in its fill; `None`
/// when it has no fill or cannot be measured, which `warnings` then says.
/// A label font that is not installed is reported there too.
pub(super) fn north_arrow_group(
    project: &Project,
    node: &ArtNode,
    parent: &Affine,
    items: &[ArtNode],
    warnings: &mut Vec<String>,
) -> Option<Group> {
    let ArtKind::NorthArrow {
        style,
        size_pt,
        font,
        ..
    } = &node.kind
    else {
        return None;
    };
    let world = carto_core::art::transform::compose(parent, &node.transform);
    let laid = match layout_at(project, node, &world, items)? {
        Ok(laid) => laid,
        Err(e) => {
            warnings.push(e.0);
            return None;
        }
    };
    let ink = node.appearance.fill_paint()?.color();
    let g = model::geometry(*size_pt, font);
    let mut drawn = needle_items(*style, &g, ink);
    let label = text_item(
        "N",
        font,
        TextAlign::Center,
        0.0,
        [0.0, g.label_baseline],
        ink,
    );
    if let Some(w) = super::scale_bar::substitution(node, &label, &font.family) {
        warnings.push(w);
    }
    drawn.push(Item::Text(label));
    // Turned about the box's centre.
    let mut turned = rotation(laid.drawn_deg);
    (turned[4], turned[5]) = (g.centre[0], g.centre[1]);
    Some(Group {
        name: Some(node.name.clone()),
        transform: node.transform.map(|v| v as f32),
        items: vec![Item::Group(Group {
            transform: turned.map(|v| v as f32),
            items: drawn,
            ..Group::default()
        })],
        ..Group::default()
    })
}

#[cfg(test)]
mod tests;
