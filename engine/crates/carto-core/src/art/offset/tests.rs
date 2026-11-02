use carto_testkit::tolerance::{self, Geometry};

use super::*;
use crate::art::boolean::KAPPA;
use crate::art::path::{bounds, cubic_point, parse_svg_d};
use crate::art::{FillRule, FontSpec, IDENTITY, PathNode, TextAlign, TextFrame};

/// The four-cubic circle of the fixture pack (k = 4(√2 − 1)/3), from
/// `(cx + r, cy)`, clockwise on the page.
fn circle_d(c: [f64; 2], r: f64) -> String {
    let k = KAPPA * r;
    let [x, y] = c;
    format!(
        "M{} {y} C{} {} {} {} {x} {} C{} {} {} {} {} {y} C{} {} {} {} {x} {} C{} {} {} {} {} {y} Z",
        x + r,
        x + r,
        y + k,
        x + k,
        y + r,
        y + r,
        x - k,
        y + r,
        x - r,
        y + k,
        x - r,
        x - r,
        y - k,
        x - k,
        y - r,
        y - r,
        x + k,
        y - r,
        x + r,
        y - k,
        x + r,
    )
}

fn path_node(name: &str, d: &str, fill_rule: FillRule) -> ArtNode {
    ArtNode::new(
        name,
        ArtKind::Path {
            subpaths: parse_svg_d(d).unwrap(),
            fill_rule,
        },
    )
}

/// The SVG path data of fixture shape `id` of `geometry.analytic-shapes`,
/// one string per subpath, and its expected values.
fn fixture_shape(id: &str) -> (serde_json::Value, Vec<String>) {
    let (fixture, bytes) = carto_testkit::m5::read("geometry.analytic-shapes");
    let doc: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
    let shape = doc["shapes"]
        .as_array()
        .unwrap()
        .iter()
        .find(|s| s["id"] == id)
        .unwrap()
        .clone();
    let subpaths = shape["subpaths"]
        .as_array()
        .unwrap()
        .iter()
        .map(|subpath| {
            let mut d = String::new();
            for command in subpath.as_array().unwrap() {
                for v in command.as_array().unwrap() {
                    match v {
                        serde_json::Value::String(s) => d.push_str(s),
                        n => d.push_str(&format!(" {}", n.as_f64().unwrap())),
                    }
                }
                d.push(' ');
            }
            d
        })
        .collect();
    (fixture.expected["shapes"][id].clone(), subpaths)
}

/// Points along a closed subpath: each segment sampled at `steps`.
fn samples(s: &Subpath, steps: usize) -> Vec<[f64; 2]> {
    let mut out = Vec::new();
    for segment in s.segments() {
        let c = match segment {
            super::super::path::Segment::Line(a, b) => [a, a, b, b],
            super::super::path::Segment::Cubic(a, b, c, d) => [a, b, c, d],
        };
        for k in 0..steps {
            out.push(cubic_point(c, k as f64 / steps as f64));
        }
    }
    out
}

fn signed_area(points: &[[f64; 2]]) -> f64 {
    let n = points.len();
    (0..n)
        .map(|i| {
            let (a, b) = (points[i], points[(i + 1) % n]);
            a[0] * b[1] - b[0] * a[1]
        })
        .sum::<f64>()
        / 2.0
}

/// The area the subpaths fill under evenodd when they do not cross (holes
/// run the other way, as the refit writes them).
fn area(subpaths: &[Subpath]) -> f64 {
    subpaths
        .iter()
        .map(|s| signed_area(&samples(s, 512)))
        .sum::<f64>()
        .abs()
}

fn perimeter(subpaths: &[Subpath]) -> f64 {
    subpaths
        .iter()
        .map(|s| {
            let p = samples(s, 512);
            (0..p.len())
                .map(|i| {
                    let (a, b) = (p[i], p[(i + 1) % p.len()]);
                    (b[0] - a[0]).hypot(b[1] - a[1])
                })
                .sum::<f64>()
        })
        .sum()
}

/// Every sampled point of `s` against the circle of radius `r` at `c`.
fn on_circle(s: &Subpath, c: [f64; 2], r: f64) -> tolerance::Report {
    tolerance::distance_to(
        &samples(s, 64),
        |p| (p[0] - c[0]).hypot(p[1] - c[1]) - r,
        Geometry::Derived,
    )
}

fn assert_curves(r: &BooleanResult, max_nodes: usize) {
    let nodes: Vec<&PathNode> = r.subpaths.iter().flat_map(|s| &s.nodes).collect();
    assert!(nodes.len() <= max_nodes, "{} nodes", nodes.len());
    assert!(nodes.iter().any(|n| n.in_handle.is_some()), "no curves");
}

fn logged(report: tolerance::Report, what: &str) {
    eprintln!("{what}: {report}");
    report.assert(what);
}

fn result_node(r: &BooleanResult) -> ArtNode {
    ArtNode::new("R", r.kind())
}

/// The acceptance: the fixture's r50 circle offset by +2 pt is a circle of
/// radius 52 within #839's boolean tolerance, as curves, under evenodd;
/// by −2 pt one of radius 48.
#[test]
fn offset_of_the_analytic_circle_moves_its_radius_by_the_distance() {
    let (expected, d) = fixture_shape("circle-r50");
    let node = path_node("Circle", &d[0], FillRule::Nonzero);
    let c = [400.0, 200.0];
    let want: [f64; 4] = serde_json::from_value(expected["bounds_pt"].clone()).unwrap();
    for distance in [2.0, -2.0] {
        let r = offset(&node, &OffsetOptions::new(distance)).unwrap();
        eprintln!("offset {distance}: measured error {:.4} pt", r.error_pt);
        assert!(r.error_pt <= MAX_BOOLEAN_ERROR_PT, "{}", r.error_pt);
        assert_eq!(r.subpaths.len(), 1);
        assert!(matches!(
            r.kind(),
            ArtKind::Path {
                fill_rule: FillRule::Evenodd,
                ..
            }
        ));
        assert_curves(&r, 16);
        logged(
            on_circle(&r.subpaths[0], c, 50.0 + distance),
            &format!("offset {distance} radius"),
        );
        let b = [
            want[0] - distance,
            want[1] - distance,
            want[2] + distance,
            want[3] + distance,
        ];
        logged(
            tolerance::bounds(b, bounds(&r.subpaths, &IDENTITY), Geometry::Derived),
            &format!("offset {distance} bounds"),
        );
    }
}

/// The fixture ring (r60 with an r25 hole, nonzero): outward its outline
/// grows and its hole shrinks; inward the reverse.
#[test]
fn offsetting_the_ring_moves_its_hole_the_other_way() {
    let (_, d) = fixture_shape("ring-r60-r25");
    let node = path_node("Ring", &d.join(" "), FillRule::Nonzero);
    let c = [200.0, 500.0];
    for (distance, outer, hole) in [(2.0, 62.0, 23.0), (-2.0, 58.0, 27.0)] {
        let r = offset(&node, &OffsetOptions::new(distance)).unwrap();
        assert_eq!(r.subpaths.len(), 2, "{distance}");
        let mut outlines = r.subpaths.clone();
        outlines.sort_by(|a, b| {
            area(std::slice::from_ref(b)).total_cmp(&area(std::slice::from_ref(a)))
        });
        logged(on_circle(&outlines[0], c, outer), "ring outline");
        logged(on_circle(&outlines[1], c, hole), "ring hole");
        let want = std::f64::consts::PI * (outer * outer - hole * hole);
        logged(
            tolerance::area(
                want,
                area(&r.subpaths),
                perimeter(&r.subpaths),
                Geometry::Derived,
            ),
            "ring area",
        );
    }
}

/// A 100 pt square offset by 10 pt: miter keeps sharp corners (a 120 pt
/// square), round makes quarter circles, bevel cuts them; a miter limit
/// below √2 bevels a right angle; inward every join gives an 80 pt square.
#[test]
fn square_corners_take_the_join_and_the_miter_limit() {
    let node = path_node(
        "Square",
        "M100 100 L200 100 L200 200 L100 200 Z",
        FillRule::Nonzero,
    );
    let with = |join, miter_limit| OffsetOptions {
        distance_pt: 10.0,
        join,
        miter_limit,
    };
    let pi = std::f64::consts::PI;
    for (options, want_area, corners) in [
        (with(LineJoin::Miter, 4.0), 120.0 * 120.0, Some(4)),
        (
            with(LineJoin::Round, 4.0),
            10_000.0 + 4_000.0 + pi * 100.0,
            None,
        ),
        (
            with(LineJoin::Bevel, 4.0),
            10_000.0 + 4_000.0 + 200.0,
            Some(8),
        ),
        // A right angle's miter is √2 band widths long.
        (
            with(LineJoin::Miter, 1.4),
            10_000.0 + 4_000.0 + 200.0,
            Some(8),
        ),
        (with(LineJoin::Miter, 1.5), 120.0 * 120.0, Some(4)),
    ] {
        let r = offset(&node, &options).unwrap();
        let what = format!("{options:?}");
        logged(
            tolerance::bounds(
                [90.0, 90.0, 210.0, 210.0],
                bounds(&r.subpaths, &IDENTITY),
                Geometry::Derived,
            ),
            &what,
        );
        logged(
            tolerance::area(
                want_area,
                area(&r.subpaths),
                perimeter(&r.subpaths),
                Geometry::Derived,
            ),
            &what,
        );
        let nodes: Vec<&PathNode> = r.subpaths.iter().flat_map(|s| &s.nodes).collect();
        match corners {
            // Straight outlines stay lines, with exact corners.
            Some(n) => {
                assert_eq!(nodes.len(), n, "{what}: {nodes:?}");
                assert!(nodes.iter().all(|n| n.in_handle.is_none()), "{what}");
            }
            None => assert!(nodes.iter().any(|n| n.in_handle.is_some()), "{what}"),
        }
        if options.join == LineJoin::Miter && corners == Some(4) {
            let mut got: Vec<[f64; 2]> = nodes.iter().map(|n| n.p).collect();
            got.sort_by(|a, b| a.partial_cmp(b).unwrap());
            logged(
                tolerance::points(
                    &[[90.0, 90.0], [90.0, 210.0], [210.0, 90.0], [210.0, 210.0]],
                    &got,
                    Geometry::Derived,
                ),
                "miter corners",
            );
        }
    }
    for join in [LineJoin::Miter, LineJoin::Round, LineJoin::Bevel] {
        let r = offset(
            &node,
            &OffsetOptions {
                distance_pt: -10.0,
                join,
                miter_limit: 4.0,
            },
        )
        .unwrap();
        logged(
            tolerance::bounds(
                [110.0, 110.0, 190.0, 190.0],
                bounds(&r.subpaths, &IDENTITY),
                Geometry::Derived,
            ),
            "inset",
        );
        assert_eq!(r.subpaths[0].nodes.len(), 4, "{join:?}: sharp inside");
    }
}

/// A rectangle is offset through its transform, in its parent's space.
#[test]
fn a_rectangle_is_offset_in_its_parents_space() {
    let mut node = ArtNode::new(
        "R",
        ArtKind::Rect {
            w: 50.0,
            h: 25.0,
            corner: 0.0,
        },
    );
    // Scaled by 2: 100 × 50 at (10, 20) on the page.
    node.transform = [2.0, 0.0, 0.0, 2.0, 10.0, 20.0];
    let r = offset(&node, &OffsetOptions::new(5.0)).unwrap();
    logged(
        tolerance::bounds(
            [5.0, 15.0, 115.0, 75.0],
            bounds(&r.subpaths, &IDENTITY),
            Geometry::Derived,
        ),
        "rect offset in page points",
    );
}

/// An inset at or past the inradius leaves nothing: a structured
/// `empty_result` about the distance, naming it.
#[test]
fn a_collapse_is_a_structured_empty_result() {
    let circle = path_node("Circle", &circle_d([0.0, 0.0], 50.0), FillRule::Nonzero);
    let square = path_node("Square", "M0 0 L100 0 L100 100 L0 100 Z", FillRule::Nonzero);
    for (node, d) in [
        (&circle, -50.0),
        (&circle, -60.0),
        (&square, -50.0),
        (&square, -80.0),
    ] {
        let e = offset(node, &OffsetOptions::new(d)).unwrap_err();
        assert_eq!(
            (e.input, e.code),
            (PathOpInput::Distance, "empty_result"),
            "{e}"
        );
        assert!(e.is_empty_result());
        assert!(
            e.message
                .contains(&format!("offset of −{} pt collapses", -d)),
            "{}",
            e.message
        );
        assert!(e.message.contains(&node.name), "{}", e.message);
    }
    // Just inside the inradius something is left.
    assert!(offset(&circle, &OffsetOptions::new(-49.0)).is_ok());
}

/// Three offsets, each of the last result, land on the analytic circle:
/// no drift beyond the boolean tolerance.
#[test]
fn a_chain_of_three_offsets_does_not_drift() {
    let c = [400.0, 200.0];
    let mut node = path_node("Circle", &circle_d(c, 50.0), FillRule::Nonzero);
    let mut radius = 50.0;
    for d in [3.0, -1.0, 2.0] {
        let r = offset(&node, &OffsetOptions::new(d)).unwrap();
        assert!(r.error_pt <= MAX_BOOLEAN_ERROR_PT, "{}", r.error_pt);
        radius += d;
        node = result_node(&r);
        logged(
            on_circle(&r.subpaths[0], c, radius),
            &format!("chain at r{radius}"),
        );
        assert_curves(&r, 16);
    }
}

/// The acceptance: a 4 pt stroke dashed [10, 5] along an open 100 pt line
/// with butt caps outlines into seven 4 × 10 dashes, 280 pt² under
/// evenodd; along the r40 circle into dashes whose area is 4 × the dashed
/// arc length.
#[test]
fn outlining_a_dashed_stroke_matches_the_analytic_area() {
    let style = StrokeStyle {
        width_pt: 4.0,
        cap: LineCap::Butt,
        join: LineJoin::Miter,
        miter_limit: DEFAULT_MITER_LIMIT,
        dash: Some(vec![10.0, 5.0]),
    };
    let line = path_node("Line", "M50 100 L150 100", FillRule::Nonzero);
    let r = outline_stroke(&line, &style).unwrap();
    assert_eq!(r.subpaths.len(), 7, "seven dashes");
    assert!(r.error_pt <= MAX_BOOLEAN_ERROR_PT);
    assert!(matches!(
        r.kind(),
        ArtKind::Path {
            fill_rule: FillRule::Evenodd,
            ..
        }
    ));
    logged(
        tolerance::area(
            280.0,
            area(&r.subpaths),
            perimeter(&r.subpaths),
            Geometry::Derived,
        ),
        "dashed line area",
    );
    logged(
        tolerance::bounds(
            [50.0, 98.0, 150.0, 102.0],
            bounds(&r.subpaths, &IDENTITY),
            Geometry::Derived,
        ),
        "dashed line bounds",
    );

    let c = [200.0, 200.0];
    let circle = path_node("Circle", &circle_d(c, 40.0), FillRule::Nonzero);
    let length = perimeter(&[parse_svg_d(&circle_d(c, 40.0)).unwrap()[0].clone()]);
    // Dashes of 10 every 15 along the circle, the last one cut short.
    let periods = (length / 15.0).floor();
    let dashed = periods * 10.0 + (length - periods * 15.0).min(10.0);
    let r = outline_stroke(&circle, &style).unwrap();
    assert_eq!(r.subpaths.len(), 17, "{length}");
    logged(
        tolerance::area(
            4.0 * dashed,
            area(&r.subpaths),
            perimeter(&r.subpaths),
            Geometry::Derived,
        ),
        "dashed circle area",
    );
    // Every dash lies between r38 and r42.
    for s in &r.subpaths {
        for p in samples(s, 32) {
            let d = (p[0] - c[0]).hypot(p[1] - c[1]);
            assert!((38.0 - 0.05..=42.0 + 0.05).contains(&d), "{p:?} at {d}");
        }
    }
    assert_curves(&r, 17 * 8);
}

/// A solid stroke round a closed circle is a ring; round caps on an open
/// line add half discs; the node's scale scales the stroke as it draws.
#[test]
fn solid_strokes_outline_with_caps_and_through_the_transform() {
    let solid = |width_pt, cap| StrokeStyle {
        width_pt,
        cap,
        join: LineJoin::Miter,
        miter_limit: DEFAULT_MITER_LIMIT,
        dash: None,
    };
    let pi = std::f64::consts::PI;
    let c = [100.0, 100.0];
    let circle = path_node("Circle", &circle_d(c, 40.0), FillRule::Nonzero);
    let r = outline_stroke(&circle, &solid(4.0, LineCap::Butt)).unwrap();
    assert_eq!(r.subpaths.len(), 2, "a ring");
    let mut outlines = r.subpaths.clone();
    outlines
        .sort_by(|a, b| area(std::slice::from_ref(b)).total_cmp(&area(std::slice::from_ref(a))));
    logged(on_circle(&outlines[0], c, 42.0), "ring outside");
    logged(on_circle(&outlines[1], c, 38.0), "ring inside");

    let line = path_node("Line", "M0 0 L100 0", FillRule::Nonzero);
    let r = outline_stroke(&line, &solid(4.0, LineCap::Round)).unwrap();
    logged(
        tolerance::area(
            400.0 + pi * 4.0,
            area(&r.subpaths),
            perimeter(&r.subpaths),
            Geometry::Derived,
        ),
        "round caps",
    );
    let r = outline_stroke(&line, &solid(4.0, LineCap::Square)).unwrap();
    logged(
        tolerance::bounds(
            [-2.0, -2.0, 102.0, 2.0],
            bounds(&r.subpaths, &IDENTITY),
            Geometry::Derived,
        ),
        "square caps",
    );

    // Scaled by 2 and moved: the 4 pt stroke draws 8 pt wide on the page.
    let mut scaled = line.clone();
    scaled.transform = [2.0, 0.0, 0.0, 2.0, 10.0, 20.0];
    let r = outline_stroke(&scaled, &solid(4.0, LineCap::Butt)).unwrap();
    logged(
        tolerance::bounds(
            [10.0, 16.0, 210.0, 24.0],
            bounds(&r.subpaths, &IDENTITY),
            Geometry::Derived,
        ),
        "scaled stroke in the parent's space",
    );
    // A sharp turn's inner overlap is cleaned: one outline, no crossing.
    let vee = path_node("Vee", "M0 0 L50 100 L100 0", FillRule::Nonzero);
    let r = outline_stroke(&vee, &solid(10.0, LineCap::Butt)).unwrap();
    assert_eq!(r.subpaths.len(), 1, "{:?}", r.subpaths);
}

#[test]
fn bad_inputs_are_refused_at_the_argument_that_holds_them() {
    let circle = path_node("Circle", &circle_d([0.0, 0.0], 10.0), FillRule::Nonzero);
    for (options, input) in [
        (OffsetOptions::new(0.0), PathOpInput::Distance),
        (OffsetOptions::new(f64::NAN), PathOpInput::Distance),
        (OffsetOptions::new(1e9), PathOpInput::Distance),
        (
            OffsetOptions {
                miter_limit: 0.5,
                ..OffsetOptions::new(2.0)
            },
            PathOpInput::MiterLimit,
        ),
        (
            OffsetOptions {
                miter_limit: f64::INFINITY,
                ..OffsetOptions::new(2.0)
            },
            PathOpInput::MiterLimit,
        ),
    ] {
        let e = offset(&circle, &options).unwrap_err();
        assert_eq!((e.input, e.code), (input, "range"), "{options:?}: {e}");
    }
    // An open subpath points to outline stroke.
    let open = path_node("Open", "M0 0 L10 0 L10 10", FillRule::Nonzero);
    let e = offset(&open, &OffsetOptions::new(2.0)).unwrap_err();
    assert_eq!((e.input, e.code), (PathOpInput::Node, "range"));
    assert!(e.message.contains("outline"), "{}", e.message);
    // Text and groups are neither offset nor outlined.
    let text = ArtNode::new(
        "T",
        ArtKind::Text {
            content: "Hi".into(),
            font: FontSpec::new("Helvetica", 12.0),
            align: TextAlign::default(),
            tracking_pt: 0.0,
            anchor: [0.0, 0.0],
            frame: TextFrame::default(),
            paragraph_style: None,
            overrides: Vec::new(),
            runs: Vec::new(),
            leading_pt: None,
            space_before_pt: 0.0,
            space_after_pt: 0.0,
            indent_pt: 0.0,
        },
    );
    let group = ArtNode::new(
        "G",
        ArtKind::Group {
            children: Vec::new(),
            clip: None,
            mask: None,
        },
    );
    let style = StrokeStyle {
        width_pt: 1.0,
        cap: LineCap::Butt,
        join: LineJoin::Miter,
        miter_limit: DEFAULT_MITER_LIMIT,
        dash: None,
    };
    for node in [&text, &group] {
        let e = offset(node, &OffsetOptions::new(2.0)).unwrap_err();
        assert_eq!((e.input, e.code), (PathOpInput::Node, "type"));
        let e = outline_stroke(node, &style).unwrap_err();
        assert_eq!((e.input, e.code), (PathOpInput::Node, "type"));
    }
    // A stroke 0 wide has nothing to outline.
    let e = outline_stroke(
        &open,
        &StrokeStyle {
            width_pt: 0.0,
            ..style
        },
    )
    .unwrap_err();
    assert_eq!((e.input, e.code), (PathOpInput::Slot, "range"));
    assert_eq!(PathOpInput::Slot.argument(), "slot_id");
}

#[test]
fn a_slot_gives_its_stroke_style() {
    use crate::Color;
    use crate::art::{Paint, SlotId};
    let slot = AppearanceSlot::new(
        SlotId::LEGACY_STROKE,
        SlotKind::Stroke {
            width_pt: 3.0,
            cap: LineCap::Round,
            join: LineJoin::Bevel,
            dash: Some(vec![2.0, 1.0]),
            align: crate::art::StrokeAlign::Center,
            width_profile: Vec::new(),
            markers: Default::default(),
        },
        Paint::solid(Color::BLACK),
    );
    assert_eq!(
        StrokeStyle::of_slot(&slot),
        Some(StrokeStyle {
            width_pt: 3.0,
            cap: LineCap::Round,
            join: LineJoin::Bevel,
            miter_limit: 4.0,
            dash: Some(vec![2.0, 1.0]),
        })
    );
    let fill = AppearanceSlot::new(
        SlotId::LEGACY_FILL,
        SlotKind::Fill,
        Paint::solid(Color::BLACK),
    );
    assert_eq!(StrokeStyle::of_slot(&fill), None);
}

/// A 100 × 20 ellipse (radius of curvature 2 pt at its tips): inset by 5
/// pt past its tips' curvature, every point of the result is 5 pt from the
/// ellipse and nothing is left over from the folded parallel curve; inset
/// past its half-height it collapses; a 30 pt stroke round it fills its
/// inside, with no hole.
#[test]
fn a_fold_past_the_radius_of_curvature_leaves_nothing_over() {
    let (a, b) = (50.0, 10.0);
    let (ka, kb) = (KAPPA * a, KAPPA * b);
    let d = format!(
        "M{a} 0 C{a} {kb} {ka} {b} 0 {b} C{} {b} {} {kb} {} 0 C{} {} {} {} 0 {} C{ka} {} {a} {} {a} 0 Z",
        -ka, -a, -a, -a, -kb, -ka, -b, -b, -b, -kb
    );
    let ellipse = path_node("Ellipse", &d, FillRule::Nonzero);
    let ArtKind::Path { subpaths, .. } = &ellipse.kind else {
        unreachable!()
    };
    let outline = samples(&subpaths[0], 2048);
    let distance = |p: [f64; 2]| {
        (0..outline.len())
            .map(|i| {
                let (u, v) = (outline[i], outline[(i + 1) % outline.len()]);
                let e = [v[0] - u[0], v[1] - u[1]];
                let l2 = e[0] * e[0] + e[1] * e[1];
                let t = (((p[0] - u[0]) * e[0] + (p[1] - u[1]) * e[1]) / l2).clamp(0.0, 1.0);
                (p[0] - u[0] - t * e[0]).hypot(p[1] - u[1] - t * e[1])
            })
            .fold(f64::INFINITY, f64::min)
    };
    let r = offset(&ellipse, &OptionsHelper::inset(5.0)).unwrap();
    assert_eq!(r.subpaths.len(), 1, "one outline, no slivers");
    logged(
        tolerance::distance_to(
            &samples(&r.subpaths[0], 32),
            |p| distance(p) - 5.0,
            Geometry::Derived,
        ),
        "ellipse inset",
    );
    let e = offset(&ellipse, &OptionsHelper::inset(10.5)).unwrap_err();
    assert!(e.is_empty_result(), "{e}");
    let style = StrokeStyle {
        width_pt: 30.0,
        cap: LineCap::Butt,
        join: LineJoin::Miter,
        miter_limit: DEFAULT_MITER_LIMIT,
        dash: None,
    };
    let r = outline_stroke(&ellipse, &style).unwrap();
    assert_eq!(r.subpaths.len(), 1, "no hole inside");
    logged(
        tolerance::distance_to(
            &samples(&r.subpaths[0], 32),
            |p| distance(p) - 15.0,
            Geometry::Derived,
        ),
        "ellipse stroke outside",
    );
}

struct OptionsHelper;

impl OptionsHelper {
    fn inset(d: f64) -> OffsetOptions {
        OffsetOptions::new(-d)
    }
}

#[test]
fn joins_parse_by_name() {
    assert_eq!(parse_join("Round"), Ok(LineJoin::Round));
    assert_eq!(parse_join(" bevel "), Ok(LineJoin::Bevel));
    assert_eq!(parse_join("miter"), Ok(LineJoin::Miter));
    assert!(parse_join("mitre").is_err());
}

/// A wave about 6,000 pt long, 40 cubics.
fn long_wave() -> ArtNode {
    let mut d = String::from("M0 100");
    for i in 0..40 {
        let x = f64::from(i) * 100.0;
        d.push_str(&format!(
            " C{} 0 {} 200 {} 100",
            x + 33.0,
            x + 66.0,
            x + 100.0
        ));
    }
    path_node("Wave", &d, FillRule::Nonzero)
}

/// A long dashed path outlines into one shape per dash; a pattern that
/// would cut it into more than `MAX_OUTLINE_DASHES` is refused at the
/// slot before any piece is built, instead of running for minutes.
#[test]
fn a_long_dashed_path_outlines_and_a_too_fine_pattern_is_refused() {
    let node = long_wave();
    let style = |dash: [f64; 2]| StrokeStyle {
        width_pt: 4.0,
        cap: LineCap::Butt,
        join: LineJoin::Round,
        miter_limit: DEFAULT_MITER_LIMIT,
        dash: Some(dash.to_vec()),
    };
    let r = outline_stroke(&node, &style([10.0, 5.0])).unwrap();
    assert!(r.subpaths.len() > 300, "{}", r.subpaths.len());
    assert!(r.error_pt <= MAX_BOOLEAN_ERROR_PT, "{}", r.error_pt);
    let e = outline_stroke(&node, &style([0.05, 0.05])).unwrap_err();
    assert_eq!((e.input, e.code), (PathOpInput::Slot, "range"), "{e}");
    assert!(e.message.contains("10000 dashes"), "{e}");
}
