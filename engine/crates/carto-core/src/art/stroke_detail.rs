//! A width is in physical points. Its position is the fraction of the
//! subpath's length, independent of Bézier parameterization or zoom.
use serde::{Deserialize, Serialize};

use super::{ArtError, ArtField, MAX_ART_EXTENT_PT};
use crate::MarkerShape;

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct StrokeMarker {
    pub shape: MarkerShape,
    pub size_pt: f64,
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct StrokeMarkers {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub start: Option<StrokeMarker>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub end: Option<StrokeMarker>,
}

impl StrokeMarkers {
    pub fn is_empty(&self) -> bool {
        self.start.is_none() && self.end.is_none()
    }

    pub fn validate(&self) -> Result<(), ArtError> {
        for marker in [self.start, self.end].into_iter().flatten() {
            if !marker.size_pt.is_finite()
                || marker.size_pt <= 0.0
                || marker.size_pt > MAX_ART_EXTENT_PT
            {
                return Err(ArtError::new(
                    ArtField::SlotMarkers,
                    "Marker size must be positive and within the artwork extent",
                ));
            }
        }
        Ok(())
    }
}

pub const MAX_WIDTH_STOPS: usize = 64;

pub fn validate_profile(stops: &[[f64; 2]]) -> Result<(), ArtError> {
    if stops.is_empty() {
        return Ok(());
    }
    let valid = (2..=MAX_WIDTH_STOPS).contains(&stops.len())
        && stops.first().is_some_and(|s| s[0] == 0.0)
        && stops.last().is_some_and(|s| s[0] == 1.0)
        && stops.windows(2).all(|w| w[0][0] < w[1][0])
        && stops
            .iter()
            .all(|&[t, w]| t.is_finite() && (0.0..=MAX_ART_EXTENT_PT).contains(&w));
    if !valid {
        return Err(ArtError::new(
            ArtField::SlotWidthProfile,
            format!(
                "Give 2–{MAX_WIDTH_STOPS} increasing positions from 0 to 1, each with a width in points from 0 to {MAX_ART_EXTENT_PT}"
            ),
        ));
    }
    Ok(())
}

/// Piecewise-linear interpolation, evaluated at normalized arc length.
pub fn width_at(stops: &[[f64; 2]], t: f64, constant: f64) -> f64 {
    if stops.is_empty() {
        return constant;
    }
    let upper = stops.partition_point(|s| s[0] < t);
    if upper == 0 {
        return stops[0][1];
    }
    if upper == stops.len() {
        return stops[upper - 1][1];
    }
    let [t0, w0] = stops[upper - 1];
    let [t1, w1] = stops[upper];
    w0 + (w1 - w0) * (t - t0) / (t1 - t0)
}

use super::boolean::{self, Directions, Operand};
use super::offset::{self, StrokeStyle};
use super::{AppearanceSlot, FillRule, IDENTITY, PathNode, SlotKind, StrokeAlign, Subpath};
use crate::display_list::{LineCap, LineJoin, PathCmd};
use i_overlay::core::overlay_rule::OverlayRule;
use kurbo::{BezPath, PathEl, Point, Shape, Vec2};

/// Limits apply before expanding an arbitrarily long curve or fine dash.
const MAX_SAMPLES: usize = 32_768;
const CURVE_ERROR_PT: f64 = 0.005;

#[derive(Clone, Copy)]
struct Sample {
    at: Point,
    length: f64,
}

fn samples(path: &Subpath) -> Result<Vec<Sample>, String> {
    let mut out = Vec::<Sample>::new();
    let bez = offset::bez_path(std::slice::from_ref(path));
    kurbo::flatten(bez.iter(), CURVE_ERROR_PT, |el| {
        if out.len() > MAX_SAMPLES {
            return;
        }
        let point = match el {
            PathEl::MoveTo(p) | PathEl::LineTo(p) => p,
            PathEl::ClosePath => {
                let Some(first) = out.first() else { return };
                first.at
            }
            _ => return,
        };
        let length = match out.last() {
            Some(prev) => {
                let d = prev.at.distance(point);
                if d <= 1e-10 {
                    return;
                }
                prev.length + d
            }
            None => 0.,
        };
        out.push(Sample { at: point, length });
    });
    if out.len() > MAX_SAMPLES {
        return Err("Stroke contour exceeds the detail sampling limit".into());
    }
    Ok(out)
}

fn point_at(samples: &[Sample], length: f64) -> Point {
    let i = samples.partition_point(|s| s.length < length);
    if i == 0 {
        return samples[0].at;
    }
    if i == samples.len() {
        return samples[i - 1].at;
    }
    let (a, b) = (samples[i - 1], samples[i]);
    a.at.lerp(b.at, (length - a.length) / (b.length - a.length))
}

/// Consistently oriented pieces are united under nonzero winding before the
/// slot is painted. Overlaps at joins therefore receive ink only once.
fn polygon(points: &[Point]) -> Subpath {
    let area = points
        .iter()
        .zip(points.iter().cycle().skip(1))
        .map(|(a, b)| a.x * b.y - b.x * a.y)
        .sum::<f64>();
    let mut nodes: Vec<_> = points
        .iter()
        .enumerate()
        .map(|(i, p)| PathNode::corner(i as u32, [p.x, p.y]))
        .collect();
    if area < 0. {
        nodes.reverse();
    }
    Subpath {
        closed: true,
        nodes,
    }
}

fn disk(p: Point, r: f64) -> Vec<Subpath> {
    let circle = kurbo::Circle::new(p, r);
    offset::subpaths_of(&circle.to_path(CURVE_ERROR_PT))
}

fn cap(p: Point, direction: Vec2, r: f64, cap: LineCap, pieces: &mut Vec<Subpath>) {
    if r <= 0. {
        return;
    }
    let edge = direction.turn_90() * r;
    match cap {
        LineCap::Butt => {}
        LineCap::Round => pieces.extend(disk(p, r)),
        LineCap::Square => pieces.push(polygon(&[
            p + edge,
            p - edge,
            p + direction * r - edge,
            p + direction * r + edge,
        ])),
    }
}

/// A zero-length painted run still has the ink of its caps. A coincident
/// path has no tangent; its square mark uses the local axes as Skia does.
fn dot(p: Point, tangent: Vec2, r: f64, cap_style: LineCap, pieces: &mut Vec<Subpath>) {
    if r <= 0. {
        return;
    }
    match cap_style {
        LineCap::Butt => {}
        LineCap::Round => pieces.extend(disk(p, r)),
        LineCap::Square => {
            let along = tangent * r;
            let across = along.turn_90();
            pieces.push(polygon(&[
                p - along - across,
                p + along - across,
                p + along + across,
                p - along + across,
            ]));
        }
    }
}

fn join(
    p: Point,
    incoming: Vec2,
    outgoing: Vec2,
    r: f64,
    join: LineJoin,
    pieces: &mut Vec<Subpath>,
) {
    let turn = incoming.cross(outgoing);
    if r <= 0. || turn.abs() < 1e-10 {
        if r > 0. && join == LineJoin::Round && incoming.dot(outgoing) < 0. {
            pieces.extend(disk(p, r));
        }
        return;
    }
    if join == LineJoin::Round {
        pieces.extend(disk(p, r));
        return;
    }
    let a = p - incoming.turn_90() * (turn.signum() * r);
    let b = p - outgoing.turn_90() * (turn.signum() * r);
    if join == LineJoin::Miter {
        let miter = a + incoming * ((b - a).cross(outgoing) / turn);
        if miter.distance(p) <= offset::DEFAULT_MITER_LIMIT * r {
            pieces.push(polygon(&[p, a, miter, b]));
            return;
        }
    }
    pieces.push(polygon(&[p, a, b]));
}

fn profile_band(
    path: &Subpath,
    style: &StrokeStyle,
    stops: &[[f64; 2]],
    factor: f64,
    pieces: &mut Vec<Subpath>,
) -> Result<(), String> {
    let samples = samples(path)?;
    let Some(last) = samples.last() else {
        return Ok(());
    };
    let total = last.length;
    if total == 0. {
        if !path.closed {
            dot(
                last.at,
                Vec2::new(1., 0.),
                factor * width_at(stops, 0., style.width_pt) / 2.,
                style.cap,
                pieces,
            );
        }
        return Ok(());
    }
    let mut cuts: Vec<_> = samples.iter().map(|s| s.length).collect();
    cuts.extend(stops.iter().map(|s| s[0] * total));
    let mut switches = Vec::new();
    if let Some(dash) = &style.dash {
        let mut pos = 0.;
        let mut i = 0;
        while pos <= total {
            let step = dash[i % dash.len()];
            if step == 0. && i % 2 == 0 {
                let k = samples
                    .partition_point(|s| s.length <= pos)
                    .clamp(1, samples.len() - 1);
                let tangent = (samples[k].at - samples[k - 1].at).normalize();
                dot(
                    point_at(&samples, pos),
                    tangent,
                    factor * width_at(stops, pos / total, style.width_pt) / 2.,
                    style.cap,
                    pieces,
                );
            }
            pos += step;
            if pos < total {
                cuts.push(pos);
                switches.push(pos);
            }
            i += 1;
            if i > MAX_SAMPLES {
                return Err("Stroke dash exceeds the detail sampling limit".into());
            }
        }
    }
    cuts.sort_unstable_by(f64::total_cmp);
    cuts.dedup();
    if cuts.len() > MAX_SAMPLES {
        return Err("Stroke exceeds the detail sampling limit".into());
    }
    let radius = |s: f64| factor * width_at(stops, s / total, style.width_pt) / 2.;
    let mut previous = None;
    let mut first = None;
    for pair in cuts.windows(2) {
        let (a, b) = (point_at(&samples, pair[0]), point_at(&samples, pair[1]));
        let v = b - a;
        if v.hypot() <= 1e-12 {
            continue;
        }
        let t = v.normalize();
        let n = t.turn_90();
        let (ra, rb) = (radius(pair[0]), radius(pair[1]));
        if switches.partition_point(|s| *s <= (pair[0] + pair[1]) / 2.) % 2 != 0 {
            if let Some(last) = previous.take() {
                cap(a, last, ra, style.cap, pieces);
            }
            continue;
        }
        if ra > 0. || rb > 0. {
            pieces.push(polygon(&[a + n * ra, a - n * ra, b - n * rb, b + n * rb]));
        }
        if let Some(last) = previous {
            join(a, last, t, ra, style.join, pieces);
        } else if pair[0] == 0. && path.closed {
            first = Some(t);
        } else {
            cap(a, -t, ra, style.cap, pieces);
        }
        previous = Some(t);
    }
    if let Some(last) = previous {
        if let Some(first) = first {
            join(samples[0].at, last, first, radius(0.), style.join, pieces);
        } else {
            cap(
                point_at(&samples, total),
                last,
                radius(total),
                style.cap,
                pieces,
            );
        }
    } else if let Some(first) = first {
        cap(samples[0].at, -first, radius(0.), style.cap, pieces);
    }
    Ok(())
}

fn marker_shape(marker: StrokeMarker, endpoint: Point, tangent: Vec2) -> Vec<Subpath> {
    // The library triangle points up at zero rotation. Align its apex with
    // the outward tangent. Start and end keep independent symbol/size choices.
    let path = super::marker::marker_path(
        marker.shape,
        [endpoint.x as f32, endpoint.y as f32],
        marker.size_pt as f32,
        tangent.y.atan2(tangent.x).to_degrees() as f32 + 90.,
    );
    let mut bez = BezPath::new();
    let p = |v: [f32; 2]| Point::new(v[0] as f64, v[1] as f64);
    for cmd in path.commands {
        match cmd {
            PathCmd::MoveTo(v) => bez.move_to(p(v)),
            PathCmd::LineTo(v) => bez.line_to(p(v)),
            PathCmd::CubicTo(a, b, c) => bez.curve_to(p(a), p(b), p(c)),
            PathCmd::Close => bez.close_path(),
            PathCmd::QuadTo(a, b) => bez.quad_to(p(a), p(b)),
        }
    }
    offset::subpaths_of(&bez)
}

/// Compile a detailed slot once in artwork coordinates. Canvas, vector PDF and
/// SVG all paint the same filled path. Empty or zero-width bands can still
/// carry visible endpoint symbols.
pub fn outline(
    paths: &[Subpath],
    rule: FillRule,
    slot: &AppearanceSlot,
) -> Result<Vec<Subpath>, ArtError> {
    slot.validate()?;
    let SlotKind::Stroke {
        align,
        width_profile,
        markers,
        ..
    } = &slot.kind
    else {
        return Err(ArtError::new(ArtField::SlotKind, "Expected a stroke slot"));
    };
    if *align != StrokeAlign::Center && paths.iter().any(|p| !p.closed) {
        return Err(ArtError::new(
            ArtField::SlotAlign,
            "Inside and outside strokes require a closed path",
        ));
    }
    if paths.iter().any(|p| p.closed)
        && width_profile
            .first()
            .zip(width_profile.last())
            .is_some_and(|(a, b)| a[1] != b[1])
    {
        return Err(ArtError::new(
            ArtField::SlotWidthProfile,
            "The start and end widths must match on a closed path",
        ));
    }
    if !markers.is_empty() && paths.iter().any(|p| p.closed) {
        return Err(ArtError::new(
            ArtField::SlotMarkers,
            "Endpoint symbols require open subpaths",
        ));
    }
    let style = StrokeStyle::of_slot(slot).expect("checked stroke slot");
    compile_outline(paths, rule, style, *align, width_profile, markers)
        .map_err(|message| ArtError::new(ArtField::SlotKind, message))
}

fn compile_outline(
    paths: &[Subpath],
    rule: FillRule,
    mut style: StrokeStyle,
    align: StrokeAlign,
    width_profile: &[[f64; 2]],
    markers: &StrokeMarkers,
) -> Result<Vec<Subpath>, String> {
    let factor = if align == StrokeAlign::Center { 1. } else { 2. };
    let mut budget = boolean::MAX_FLATTENED_VERTICES;
    let mut directions = Directions::default();
    let mut normalise = |subpaths, fill_rule| {
        boolean::normalise(
            &Operand {
                subpaths,
                fill_rule,
            },
            &mut budget,
            &mut directions,
        )
        .map_err(|e| e.to_string())
    };
    let mut shapes = if width_profile.is_empty() {
        style.width_pt *= factor;
        if style.width_pt <= 0. {
            Vec::new()
        } else {
            match offset::outline_subpaths(paths, &IDENTITY, &style) {
                Ok(r) => normalise(r.subpaths, FillRule::Evenodd)?,
                Err(e) if e.is_empty_result() => Vec::new(),
                Err(e) => return Err(e.to_string()),
            }
        }
    } else {
        let mut pieces = Vec::new();
        for path in paths {
            profile_band(path, &style, width_profile, factor, &mut pieces)?;
            if pieces.len() > MAX_SAMPLES {
                return Err("Stroke outline exceeds its piece limit".into());
            }
        }
        if pieces.is_empty() {
            Vec::new()
        } else {
            normalise(pieces, FillRule::Nonzero)?
        }
    };
    if align != StrokeAlign::Center && !shapes.is_empty() {
        let fill = normalise(paths.to_vec(), rule)?;
        let op = if align == StrokeAlign::Inside {
            OverlayRule::Intersect
        } else {
            OverlayRule::Difference
        };
        shapes = boolean::overlay(&shapes, &fill, op);
    }
    if !markers.is_empty() {
        let mut arrows = Vec::new();
        for path in paths {
            let pts = samples(path)?;
            if pts.len() < 2 {
                continue;
            }
            if let Some(marker) = markers.start {
                arrows.extend(marker_shape(marker, pts[0].at, pts[0].at - pts[1].at));
            }
            if let Some(marker) = markers.end {
                let n = pts.len();
                arrows.extend(marker_shape(
                    marker,
                    pts[n - 1].at,
                    pts[n - 1].at - pts[n - 2].at,
                ));
            }
        }
        if !arrows.is_empty() {
            let arrow_shapes = normalise(arrows, FillRule::Nonzero)?;
            shapes = boolean::overlay(&shapes, &arrow_shapes, OverlayRule::Union);
        }
    }
    // The overlay already contains the final clipped and united ink. Keep its
    // 0.005 pt contours. Fitting them a second time can round a narrow taper
    // or change a marker tip. IDs span all rings for Outline Stroke editing.
    let mut result = Vec::new();
    let mut next = 1_u32;
    for contour in shapes.into_iter().flatten() {
        if (next as usize - 1) + contour.len() > super::path::MAX_PATH_NODES {
            return Err("Detailed stroke exceeds the editable path node limit".into());
        }
        let nodes = contour
            .into_iter()
            .map(|p| {
                let node = PathNode::corner(next, p);
                next += 1;
                node
            })
            .collect();
        result.push(Subpath {
            closed: true,
            nodes,
        });
    }
    Ok(result)
}

pub(super) fn items(
    paths: &[Subpath],
    rule: FillRule,
    slot: &AppearanceSlot,
    paint: crate::display_list::Paint,
) -> Vec<crate::display_list::Item> {
    let Ok(ink) = outline(paths, rule, slot) else {
        return Vec::new();
    };
    if ink.is_empty() {
        return Vec::new();
    }
    vec![crate::display_list::Item::Path(
        crate::display_list::PathItem {
            path: super::path::to_ir_path(&ink, FillRule::Evenodd),
            fill: Some(paint),
            stroke: None,
            feature: None,
        },
    )]
}

pub fn shape_paths(kind: &super::ArtKind) -> Option<(std::borrow::Cow<'_, [Subpath]>, FillRule)> {
    match kind {
        super::ArtKind::Path {
            subpaths,
            fill_rule,
        } => Some((std::borrow::Cow::Borrowed(subpaths), *fill_rule)),
        super::ArtKind::Ellipse { .. }
        | super::ArtKind::Polygon { .. }
        | super::ArtKind::Star { .. }
        | super::ArtKind::Line { .. } => Some((
            std::borrow::Cow::Owned(vec![super::shape::outline(kind)]),
            FillRule::Nonzero,
        )),
        super::ArtKind::Rect { w, h, corner } => Some((
            std::borrow::Cow::Owned(vec![boolean::rect_subpath(*w, *h, *corner)]),
            FillRule::Nonzero,
        )),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Color;
    use crate::art::{Appearance, ArtKind, ArtNode, PT_PER_MM, Paint, SlotId, hit, path};
    use kurbo::{CubicBez, ParamCurve, ParamCurveArclen, ParamCurveDeriv};

    fn stroke(kind: SlotKind) -> AppearanceSlot {
        AppearanceSlot::new(SlotId::new(), kind, Paint::solid(Color::BLACK))
    }

    #[test]
    fn stroke_detail_taper_on_fixture_curve_follows_analytic_arc_length_and_normal() {
        // Same cubic as geometry.analytic-shapes. This oracle evaluates the
        // parametric curve, derivative and integrated length independently of flattening.
        let cubic = CubicBez::new((300., 700.), (350., 600.), (450., 800.), (500., 700.));
        let length = cubic.arclen(1e-10);
        assert!((length - 239.69826328233071).abs() < 1e-8);
        let paths = path::parse_svg_d("M300 700 C350 600 450 800 500 700").unwrap();
        let mut kind = SlotKind::stroke(0.);
        if let SlotKind::Stroke { width_profile, .. } = &mut kind {
            *width_profile = vec![[0., 0.], [0.5, 6.], [1., 0.]];
        }
        let ink = outline(&paths, FillRule::Nonzero, &stroke(kind)).unwrap();
        let mut drawing = ArtNode::new(
            "Analytic taper",
            ArtKind::Path {
                subpaths: ink,
                fill_rule: FillRule::Evenodd,
            },
        );
        drawing.appearance = Appearance::fill(Paint::solid(Color::BLACK));
        for i in 1..40 {
            let t = i as f64 / 40.;
            let fraction = cubic.subsegment(0.0..t).arclen(1e-10) / length;
            let radius = 6. * fraction.min(1. - fraction);
            let center = cubic.eval(t);
            let normal = cubic.deriv().eval(t).to_vec2().normalize().turn_90();
            for sign in [-1., 1.] {
                for (offset, inside) in [(-0.05, true), (0.05, false)] {
                    let test = center + normal * (sign * (radius + offset));
                    assert_eq!(
                        hit::hit_node(&drawing, [test.x, test.y], 0.).is_some(),
                        inside,
                        "t={t} width={} sign={sign} offset={offset}",
                        radius * 2.
                    );
                }
            }
        }
    }

    #[test]
    fn stroke_detail_dotted_profile_keeps_zero_length_caps_at_the_local_width() {
        for cap in [LineCap::Round, LineCap::Square] {
            let mut kind = SlotKind::stroke(0.);
            if let SlotKind::Stroke {
                cap: c,
                dash,
                width_profile,
                ..
            } = &mut kind
            {
                *c = cap;
                *dash = Some(vec![0., 10.]);
                *width_profile = vec![[0., 2.], [1., 6.]];
            }
            let slot = stroke(kind);
            let dots = path::parse_svg_d("M0 0 L20 0").unwrap();
            let mut result = ArtNode::new(
                "Dots",
                ArtKind::Path {
                    subpaths: outline(&dots, FillRule::Nonzero, &slot).unwrap(),
                    fill_rule: FillRule::Evenodd,
                },
            );
            result.appearance = Appearance::fill(Paint::solid(Color::BLACK));
            for (p, expected) in [
                ([0., 0.5], true),
                ([0., 1.5], false),
                ([5., 0.], false),
                ([10., 1.5], true),
                ([20., 2.5], true),
            ] {
                assert_eq!(
                    hit::hit_node(&result, p, 0.).is_some(),
                    expected,
                    "{p:?} {cap:?}"
                );
            }
            let zero = path::parse_svg_d("M5 5 L5 5").unwrap();
            let mark = outline(&zero, FillRule::Nonzero, &slot).unwrap();
            assert!(!mark.is_empty());
            let b = path::bounds(&mark, &IDENTITY);
            for (a, e) in b.into_iter().zip([4., 4., 6., 6.]) {
                assert!((a - e).abs() < 0.01);
            }
        }
    }

    #[test]
    fn stroke_detail_closed_square_alignment_and_marker_only_stroke_include_actual_ink() {
        let side = 20. * PT_PER_MM;
        let mut square = ArtNode::new(
            "20 mm",
            ArtKind::Rect {
                w: side,
                h: side,
                corner: 0.,
            },
        );
        for (alignment, expected) in [
            (StrokeAlign::Inside, [0., 0., side, side]),
            (StrokeAlign::Outside, [-4., -4., side + 4., side + 4.]),
        ] {
            let mut kind = SlotKind::stroke(4.);
            if let SlotKind::Stroke { align, .. } = &mut kind {
                *align = alignment;
            }
            square.appearance = Appearance::from_slots(vec![stroke(kind)]);
            square.validate().unwrap();
            for (actual, want) in square.page_bounds().into_iter().zip(expected) {
                assert!((actual - want).abs() < 0.025, "{actual} vs {want}");
            }
            let at = |x| hit::hit_node(&square, [x, side / 2.], 0.);
            assert_eq!(at(2.).is_some(), alignment == StrokeAlign::Inside);
            assert_eq!(at(-2.).is_some(), alignment == StrokeAlign::Outside);
        }
        let mut line = ArtNode::new(
            "Point both ways",
            ArtKind::Path {
                subpaths: path::parse_svg_d("M0 0 L0 30").unwrap(),
                fill_rule: FillRule::Nonzero,
            },
        );
        let mut kind = SlotKind::stroke(0.);
        if let SlotKind::Stroke { markers, .. } = &mut kind {
            let head = Some(StrokeMarker {
                shape: MarkerShape::Triangle,
                size_pt: 12.,
            });
            *markers = StrokeMarkers {
                start: head,
                end: head,
            };
        }
        line.appearance = Appearance::from_slots(vec![stroke(kind)]);
        line.validate().unwrap();
        let bounds = line.page_bounds();
        assert!(
            (bounds[1] + 6.).abs() < 0.01 && (bounds[3] - 36.).abs() < 0.01,
            "{bounds:?}"
        );
        assert!(line.appearance.has_scalable_stroke());
        assert!(hit::hit_node(&line, [0., -5.], 0.).is_some());
        assert!(hit::hit_node(&line, [0., 15.], 0.).is_none());
        assert!(hit::hit_node(&line, [0., 35.], 0.).is_some());
    }
}
