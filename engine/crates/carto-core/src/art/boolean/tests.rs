use carto_testkit::tolerance::{self, Geometry};

use super::*;
use crate::art::path::{bounds, parse_svg_d};
use crate::art::{ArtNode, FontSpec, IDENTITY, TextAlign, TextFrame};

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

fn circle(c: [f64; 2], r: f64) -> Operand {
    Operand {
        subpaths: parse_svg_d(&circle_d(c, r)).unwrap(),
        fill_rule: FillRule::Nonzero,
    }
}

fn rect(x: f64, y: f64, w: f64, h: f64, corner: f64) -> Operand {
    let mut node = ArtNode::new("R", ArtKind::Rect { w, h, corner });
    node.transform = [1.0, 0.0, 0.0, 1.0, x, y];
    operand(&node).unwrap()
}

fn result_operand(r: &BooleanResult) -> Operand {
    Operand {
        subpaths: r.subpaths.clone(),
        fill_rule: FillRule::Evenodd,
    }
}

/// The area the subpaths enclose under evenodd: the signed areas summed,
/// each contour's sign by its winding against the first's, from a fine
/// flattening.
fn area(subpaths: &[Subpath]) -> f64 {
    let mut budget = usize::MAX;
    subpaths
        .iter()
        .map(|s| polygon_area(&flatten_closed(s, 1e-5, &mut budget).unwrap()))
        .sum::<f64>()
        .abs()
}

/// Whether `p` is inside the subpaths under evenodd.
fn inside(subpaths: &[Subpath], p: [f64; 2]) -> bool {
    let mut budget = usize::MAX;
    let mut crossings = 0;
    for s in subpaths {
        let c = flatten_closed(s, 1e-4, &mut budget).unwrap();
        for i in 0..c.len() {
            let (a, b) = (c[i], c[(i + 1) % c.len()]);
            if (a[1] > p[1]) != (b[1] > p[1]) {
                let x = a[0] + (p[1] - a[1]) / (b[1] - a[1]) * (b[0] - a[0]);
                if x > p[0] {
                    crossings += 1;
                }
            }
        }
    }
    crossings % 2 == 1
}

/// The largest distance between `a` and `b` (closed outlines, finely
/// flattened), both ways: how far a result strays from the exact shape.
fn hausdorff(a: &Subpath, b: &Subpath) -> f64 {
    let (fa, fb) = (flatten_refit(a, 1e-4), flatten_refit(b, 1e-4));
    let both = |a: &[[f64; 2]], b: &[[f64; 2]]| directed_distance(a, b, 0.0, f64::INFINITY);
    both(&fa, &fb).max(both(&fb, &fa))
}

fn perimeter(subpaths: &[Subpath]) -> f64 {
    subpaths
        .iter()
        .map(|s| {
            let c = flatten_refit(s, 1e-4);
            (0..c.len())
                .map(|i| len(sub(c[(i + 1) % c.len()], c[i])))
                .sum::<f64>()
        })
        .sum()
}

/// A result of curves, not a polyline: few nodes, and handles on them.
fn assert_curves(r: &BooleanResult, max_nodes: usize) {
    let nodes: Vec<&PathNode> = r.subpaths.iter().flat_map(|s| &s.nodes).collect();
    assert!(nodes.len() <= max_nodes, "{} nodes", nodes.len());
    assert!(nodes.iter().any(|n| n.in_handle.is_some()), "no curves");
}

/// Print a report (`cargo test -- --nocapture` shows the measured drift),
/// then assert it.
trait Logged {
    fn assert_logged(self, what: &str);
}

impl Logged for tolerance::Report {
    fn assert_logged(self, what: &str) {
        eprintln!("{what}: {self}");
        self.assert(what);
    }
}

fn fixture_ring() -> (serde_json::Value, Vec<Subpath>) {
    let (fixture, bytes) = carto_testkit::m5::read("geometry.analytic-shapes");
    let doc: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
    let shape = doc["shapes"]
        .as_array()
        .unwrap()
        .iter()
        .find(|s| s["id"] == "ring-r60-r25")
        .unwrap()
        .clone();
    let mut d = String::new();
    for subpath in shape["subpaths"].as_array().unwrap() {
        for command in subpath.as_array().unwrap() {
            for v in command.as_array().unwrap() {
                match v {
                    serde_json::Value::String(s) => d.push_str(s),
                    n => d.push_str(&format!(" {}", n.as_f64().unwrap())),
                }
            }
            d.push(' ');
        }
    }
    (
        fixture.expected["shapes"]["ring-r60-r25"].clone(),
        parse_svg_d(&d).unwrap(),
    )
}

/// The acceptance: an r25 circle subtracted from an r60 circle at
/// (200, 500) is the fixture's ring within #839's boolean tolerance, a
/// hole under evenodd, as curves.
#[test]
fn subtracting_an_r25_circle_from_an_r60_one_is_the_fixture_ring() {
    let (expected, ring) = fixture_ring();
    // The fixture ring's two subpaths are the two circles.
    let outer = Operand {
        subpaths: vec![ring[0].clone()],
        fill_rule: FillRule::Nonzero,
    };
    let inner = Operand {
        subpaths: vec![ring[1].clone()],
        fill_rule: FillRule::Nonzero,
    };
    assert_eq!(outer, circle([200.0, 500.0], 60.0), "the helper's circle");
    let r = boolean(BooleanOp::Subtract, &[outer, inner]).unwrap();
    assert_eq!(r.subpaths.len(), 2);
    assert!(r.subpaths.iter().all(|s| s.closed));
    assert!(matches!(
        r.kind(),
        ArtKind::Path {
            fill_rule: FillRule::Evenodd,
            ..
        }
    ));
    assert!(r.error_pt <= MAX_BOOLEAN_ERROR_PT, "{}", r.error_pt);
    assert_curves(&r, 40);

    let want_bounds: [f64; 4] = serde_json::from_value(expected["bounds_pt"].clone()).unwrap();
    tolerance::bounds(
        want_bounds,
        bounds(&r.subpaths, &IDENTITY),
        Geometry::Derived,
    )
    .assert_logged("ring bounds");
    let want_area = expected["area_pt2"].as_f64().unwrap();
    let length = expected["length_pt"].as_f64().unwrap();
    tolerance::area(want_area, area(&r.subpaths), length, Geometry::Derived)
        .assert_logged("ring area");
    for p in expected["inside_pt"].as_array().unwrap() {
        let p: [f64; 2] = serde_json::from_value(p.clone()).unwrap();
        assert!(inside(&r.subpaths, p), "{p:?} inside");
    }
    for p in expected["outside_pt"].as_array().unwrap() {
        let p: [f64; 2] = serde_json::from_value(p.clone()).unwrap();
        assert!(!inside(&r.subpaths, p), "{p:?} outside");
    }
    // Each outline is within the tolerance of its circle, both ways.
    let mut outlines: Vec<&Subpath> = r.subpaths.iter().collect();
    outlines.sort_by(|a, b| area(&[(*b).clone()]).total_cmp(&area(&[(*a).clone()])));
    for (got, want) in outlines.iter().zip(&ring) {
        let d = hausdorff(got, want);
        assert!(d <= MAX_BOOLEAN_ERROR_PT, "outline strays {d} pt");
    }
}

/// The refit's measured error is the distance to `i_overlay`'s polyline
/// plus both flattenings; an independent check against the exact operands
/// stays inside it.
#[test]
fn the_error_budget_holds_for_every_operation_and_is_measured() {
    let a = circle([100.0, 100.0], 40.0);
    let b = circle([140.0, 110.0], 30.0);
    for op in BooleanOp::ALL {
        let r = boolean(op, &[a.clone(), b.clone()]).unwrap();
        eprintln!("{op:?}: measured error {:.4} pt", r.error_pt);
        assert!(
            r.error_pt > FLATTEN_TOLERANCE_PT && r.error_pt <= MAX_BOOLEAN_ERROR_PT,
            "{op:?}: {}",
            r.error_pt
        );
        assert_curves(&r, 48);
        // Every point of the result is on one of the two exact circles.
        let mut budget = usize::MAX;
        for s in &r.subpaths {
            let samples = flatten_closed(s, 1e-4, &mut budget).unwrap();
            let on_a = |p: [f64; 2]| {
                let ca = flatten_refit(&a.subpaths[0], 1e-4);
                let cb = flatten_refit(&b.subpaths[0], 1e-4);
                let d = |c: &Contour| {
                    (0..c.len())
                        .map(|i| segment_distance(p, c[i], c[(i + 1) % c.len()]))
                        .fold(f64::INFINITY, f64::min)
                };
                d(&ca).min(d(&cb))
            };
            let worst = samples
                .iter()
                .step_by(7)
                .map(|p| on_a(*p))
                .fold(0.0, f64::max);
            assert!(
                worst <= r.error_pt,
                "{op:?}: strays {worst} > {}",
                r.error_pt
            );
        }
    }
    // The two crossings stay corners: union has 2 corner nodes.
    let union = boolean(BooleanOp::Union, &[a, b]).unwrap();
    let corners = union.subpaths[0]
        .nodes
        .iter()
        .filter(|n| n.mode == NodeMode::Corner)
        .count();
    assert_eq!(corners, 2, "{:?}", union.subpaths);
}

/// Five operations, each on the last one's result, return analytically to
/// the r50 circle: its points, area and bounds drift less than 0.05 pt.
#[test]
fn a_chain_of_five_operations_returns_to_the_circle_within_tolerance() {
    let c = [400.0, 200.0];
    let base = circle(c, 50.0);
    // 1. The circle and a rectangle over its right half and beyond.
    let x1 = boolean(
        BooleanOp::Union,
        &[base.clone(), rect(400.0, 150.0, 70.0, 100.0, 0.0)],
    )
    .unwrap();
    // 2. Cut the rectangle back to x = 452.
    let x2 = boolean(
        BooleanOp::Subtract,
        &[result_operand(&x1), rect(452.0, 100.0, 60.0, 200.0, 0.0)],
    )
    .unwrap();
    // 3. Back to the circle.
    let x3 = boolean(BooleanOp::Intersect, &[result_operand(&x2), base.clone()]).unwrap();
    // 4. Punch an r10 hole.
    let x4 = boolean(BooleanOp::Exclude, &[result_operand(&x3), circle(c, 10.0)]).unwrap();
    assert_eq!(x4.subpaths.len(), 2, "a ring");
    // 5. Fill it with an r12 disc.
    let x5 = boolean(BooleanOp::Union, &[result_operand(&x4), circle(c, 12.0)]).unwrap();
    assert_eq!(x5.subpaths.len(), 1);
    for (i, r) in [&x1, &x2, &x3, &x4, &x5].into_iter().enumerate() {
        assert!(
            r.error_pt <= MAX_BOOLEAN_ERROR_PT,
            "step {}: {}",
            i + 1,
            r.error_pt
        );
    }
    assert_curves(&x5, 16);

    let (fixture, _) = carto_testkit::m5::read("geometry.analytic-shapes");
    let want = &fixture.expected["shapes"]["circle-r50"];
    let want_bounds: [f64; 4] = serde_json::from_value(want["bounds_pt"].clone()).unwrap();
    tolerance::bounds(
        want_bounds,
        bounds(&x5.subpaths, &IDENTITY),
        Geometry::Derived,
    )
    .assert_logged("chain bounds");
    tolerance::area(
        want["area_pt2"].as_f64().unwrap(),
        area(&x5.subpaths),
        want["length_pt"].as_f64().unwrap(),
        Geometry::Derived,
    )
    .assert_logged("chain area");
    // Points: every point of the result against the exact circle.
    let exact = flatten_refit(&base.subpaths[0], 1e-5);
    let mut budget = usize::MAX;
    let samples = flatten_closed(&x5.subpaths[0], 1e-3, &mut budget).unwrap();
    tolerance::distance_to(
        &samples,
        |p| {
            (0..exact.len())
                .map(|i| segment_distance(p, exact[i], exact[(i + 1) % exact.len()]))
                .fold(f64::INFINITY, f64::min)
        },
        Geometry::Derived,
    )
    .assert_logged("chain points");
    // And the exact circle's anchors against the result.
    let anchors: Vec<[f64; 2]> = base.subpaths[0].nodes.iter().map(|n| n.p).collect();
    let got = flatten_refit(&x5.subpaths[0], 1e-5);
    tolerance::distance_to(
        &anchors,
        |p| {
            (0..got.len())
                .map(|i| segment_distance(p, got[i], got[(i + 1) % got.len()]))
                .fold(f64::INFINITY, f64::min)
        },
        Geometry::Derived,
    )
    .assert_logged("chain anchors");
}

#[test]
fn straight_outlines_stay_straight_with_exact_corners() {
    // Two overlapping squares: an L-shaped octagon of lines only.
    let r = boolean(
        BooleanOp::Union,
        &[
            rect(0.0, 0.0, 100.0, 100.0, 0.0),
            rect(50.0, 50.0, 100.0, 100.0, 0.0),
        ],
    )
    .unwrap();
    assert_eq!(r.subpaths.len(), 1);
    let nodes = &r.subpaths[0].nodes;
    assert_eq!(nodes.len(), 8, "{nodes:?}");
    assert!(
        nodes
            .iter()
            .all(|n| n.in_handle.is_none() && n.out_handle.is_none() && n.mode == NodeMode::Corner)
    );
    assert!((area(&r.subpaths) - 17_500.0).abs() < 1e-3);
    tolerance::bounds(
        [0.0, 0.0, 150.0, 150.0],
        bounds(&r.subpaths, &IDENTITY),
        Geometry::Analytic,
    )
    .assert("union bounds");
    // Node ids are 1..=n.
    let ids: Vec<u32> = nodes.iter().map(|n| n.id).collect();
    assert_eq!(ids, (1..=8).collect::<Vec<_>>());
}

#[test]
fn a_rounded_rectangle_is_quarter_arcs_and_keeps_its_area() {
    let rounded = rect(10.0, 20.0, 100.0, 60.0, 10.0);
    let s = &rounded.subpaths[0];
    assert_eq!(s.nodes.len(), 8);
    assert_eq!(s.nodes[0].p, [20.0, 20.0]);
    assert_eq!(s.nodes[0].in_handle, Some([20.0 - KAPPA * 10.0, 20.0]));
    // Corner radius clamps to half the shorter side, as it draws.
    let pill = rect(0.0, 0.0, 100.0, 20.0, 50.0);
    assert_eq!(pill.subpaths[0].nodes[0].p, [10.0, 0.0]);
    // Intersected with a larger square it comes back unchanged.
    let r = boolean(
        BooleanOp::Intersect,
        &[rounded.clone(), rect(0.0, 0.0, 200.0, 200.0, 0.0)],
    )
    .unwrap();
    let exact = area(&rounded.subpaths);
    // w·h less four corners of (4 − π)/4 · r², within the cubic arcs.
    let analytic = 6_000.0 - (4.0 - std::f64::consts::PI) * 100.0;
    assert!((exact - analytic).abs() < 0.1, "{exact} vs {analytic}");
    tolerance::area(
        exact,
        area(&r.subpaths),
        perimeter(&rounded.subpaths),
        Geometry::Derived,
    )
    .assert("rounded rectangle area");
    assert!(hausdorff(&r.subpaths[0], s) <= MAX_BOOLEAN_ERROR_PT);
}

#[test]
fn a_small_curve_is_refitted_as_curves_not_a_polyline() {
    let r = boolean(
        BooleanOp::Subtract,
        &[circle([10.0, 10.0], 2.0), circle([11.0, 10.0], 1.0)],
    )
    .unwrap();
    assert_curves(&r, 24);
    assert!(r.error_pt <= MAX_BOOLEAN_ERROR_PT);
}

#[test]
fn operands_are_taken_through_their_transforms() {
    let mut node = ArtNode::new(
        "C",
        ArtKind::Path {
            subpaths: parse_svg_d(&circle_d([0.0, 0.0], 20.0)).unwrap(),
            fill_rule: FillRule::Nonzero,
        },
    );
    // Turned 30° and moved to (300, 300).
    let (s, c) = 30f64.to_radians().sin_cos();
    node.transform = [c, s, -s, c, 300.0, 300.0];
    let o = operand(&node).unwrap();
    tolerance::bounds(
        [280.0, 280.0, 320.0, 320.0],
        bounds(&o.subpaths, &IDENTITY),
        Geometry::Derived,
    )
    .assert("turned circle");
    let r = boolean(BooleanOp::Union, &[o, rect(250.0, 290.0, 10.0, 20.0, 0.0)]).unwrap();
    tolerance::bounds(
        [250.0, 280.0, 320.0, 320.0],
        bounds(&r.subpaths, &IDENTITY),
        Geometry::Derived,
    )
    .assert("union through the transform");
    assert_eq!(r.subpaths.len(), 2, "disjoint pieces stay apart");
}

#[test]
fn empty_and_degenerate_results_are_refused_as_empty_result() {
    let a = circle([0.0, 0.0], 10.0);
    let far = circle([100.0, 0.0], 10.0);
    let e = boolean(BooleanOp::Intersect, &[a.clone(), far.clone()]).unwrap_err();
    assert_eq!(e.kind, BooleanErrorKind::EmptyResult);
    assert_eq!(e.kind.code(), "empty_result");
    // Subtracting a larger shape leaves nothing.
    let e = boolean(BooleanOp::Subtract, &[a.clone(), circle([0.0, 0.0], 20.0)]).unwrap_err();
    assert_eq!(e.kind, BooleanErrorKind::EmptyResult);
    // Excluding a shape with itself leaves nothing.
    let e = boolean(BooleanOp::Exclude, &[a.clone(), a.clone()]).unwrap_err();
    assert_eq!(e.kind, BooleanErrorKind::EmptyResult);
    // Two squares that only touch along an edge share no area.
    let e = boolean(
        BooleanOp::Intersect,
        &[
            rect(0.0, 0.0, 10.0, 10.0, 0.0),
            rect(10.0, 0.0, 10.0, 10.0, 0.0),
        ],
    )
    .unwrap_err();
    assert_eq!(e.kind, BooleanErrorKind::EmptyResult);
    // A zero-sized rectangle has no area to intersect with.
    let e = boolean(
        BooleanOp::Intersect,
        &[a.clone(), rect(0.0, 0.0, 0.0, 5.0, 0.0)],
    )
    .unwrap_err();
    assert_eq!(e.kind, BooleanErrorKind::EmptyResult);
    // But unites as if absent.
    assert!(boolean(BooleanOp::Union, &[a, rect(0.0, 0.0, 0.0, 5.0, 0.0)]).is_ok());
}

#[test]
fn open_subpaths_other_kinds_and_single_operands_are_refused() {
    let a = circle([0.0, 0.0], 10.0);
    let open = Operand {
        subpaths: parse_svg_d("M0 0 L10 0 L10 10").unwrap(),
        fill_rule: FillRule::Nonzero,
    };
    let e = boolean(BooleanOp::Union, &[a.clone(), open]).unwrap_err();
    assert_eq!(
        (e.kind, e.kind.code()),
        (BooleanErrorKind::OpenSubpath, "range")
    );
    let e = boolean(BooleanOp::Union, std::slice::from_ref(&a)).unwrap_err();
    assert_eq!((e.kind, e.kind.code()), (BooleanErrorKind::TooFew, "range"));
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
    let e = operand(&text).unwrap_err();
    assert_eq!((e.kind, e.kind.code()), (BooleanErrorKind::Kind, "type"));
    assert!(e.message.contains("“T”"), "{}", e.message);
    let group = ArtNode::new(
        "G",
        ArtKind::Group {
            children: Vec::new(),
            clip: None,
            mask: None,
        },
    );
    assert_eq!(operand(&group).unwrap_err().kind, BooleanErrorKind::Kind);
}

#[test]
fn evenodd_and_nonzero_operands_are_read_under_their_own_rule() {
    // A square with a same-direction square hole: filled under nonzero,
    // a hole under evenodd (the fixture's square-same-direction-hole).
    let d = "M60 620 L180 620 L180 740 L60 740 Z M90 650 L150 650 L150 710 L90 710 Z";
    let square = |rule| Operand {
        subpaths: parse_svg_d(d).unwrap(),
        fill_rule: rule,
    };
    let probe = rect(110.0, 670.0, 20.0, 20.0, 0.0);
    // Under nonzero the middle is filled, so the probe survives.
    let r = boolean(
        BooleanOp::Intersect,
        &[square(FillRule::Nonzero), probe.clone()],
    )
    .unwrap();
    assert!((area(&r.subpaths) - 400.0).abs() < 1e-3);
    // Under evenodd the middle is a hole: nothing is left.
    let e = boolean(BooleanOp::Intersect, &[square(FillRule::Evenodd), probe]).unwrap_err();
    assert_eq!(e.kind, BooleanErrorKind::EmptyResult);
    // Their union under evenodd is the ring: 14400 − 3600.
    let r = boolean(
        BooleanOp::Union,
        &[square(FillRule::Evenodd), rect(0.0, 0.0, 1.0, 1.0, 0.0)],
    )
    .unwrap();
    assert!((area(&r.subpaths) - 10_801.0).abs() < 1e-3);
}

#[test]
fn subtract_takes_the_bottom_operand_minus_all_the_others() {
    let base = rect(0.0, 0.0, 100.0, 100.0, 0.0);
    let r = boolean(
        BooleanOp::Subtract,
        &[
            base,
            rect(0.0, 0.0, 50.0, 100.0, 0.0),
            rect(50.0, 0.0, 50.0, 50.0, 0.0),
        ],
    )
    .unwrap();
    // The bottom-right quarter is left.
    assert!((area(&r.subpaths) - 2_500.0).abs() < 1e-3);
    tolerance::bounds(
        [50.0, 50.0, 100.0, 100.0],
        bounds(&r.subpaths, &IDENTITY),
        Geometry::Analytic,
    )
    .assert("quarter");
    // Exclude folds: three overlapping squares keep the odd-covered area.
    let r = boolean(
        BooleanOp::Exclude,
        &[
            rect(0.0, 0.0, 20.0, 20.0, 0.0),
            rect(10.0, 0.0, 20.0, 20.0, 0.0),
            rect(20.0, 0.0, 20.0, 20.0, 0.0),
        ],
    )
    .unwrap();
    // [0,10] once, [10,20] twice, [20,30] twice, [30,40] once: 2 × 200.
    assert!((area(&r.subpaths) - 400.0).abs() < 1e-3);
}

#[test]
fn compound_make_and_release_keep_every_subpath_and_the_rule() {
    let a = circle([0.0, 0.0], 30.0);
    let b = circle([0.0, 0.0], 10.0);
    let kind = compound(&[a.clone(), b.clone()], FillRule::Evenodd).unwrap();
    let ArtKind::Path {
        subpaths,
        fill_rule,
    } = &kind
    else {
        panic!("{kind:?}");
    };
    assert_eq!(*fill_rule, FillRule::Evenodd);
    assert_eq!(subpaths.len(), 2);
    let ids: Vec<u32> = subpaths
        .iter()
        .flat_map(|s| &s.nodes)
        .map(|n| n.id)
        .collect();
    assert_eq!(ids, (1..=8).collect::<Vec<_>>());
    assert_eq!(subpaths[0].nodes[0].p, a.subpaths[0].nodes[0].p);
    assert_eq!(subpaths[1].nodes[0].p, b.subpaths[0].nodes[0].p);
    kind.validate().unwrap();
    // Open subpaths may join a compound.
    let open = Operand {
        subpaths: parse_svg_d("M0 0 L10 0").unwrap(),
        fill_rule: FillRule::Nonzero,
    };
    assert!(compound(&[a.clone(), open], FillRule::Nonzero).is_ok());
    assert_eq!(
        compound(std::slice::from_ref(&a), FillRule::Nonzero)
            .unwrap_err()
            .kind,
        BooleanErrorKind::TooFew
    );
    // Release: one path per subpath, the rule kept.
    let node = ArtNode::new("Ring", kind.clone());
    let pieces = release(&node).unwrap();
    assert_eq!(pieces.len(), 2);
    for (piece, want) in pieces.iter().zip(subpaths) {
        assert_eq!(
            piece,
            &ArtKind::Path {
                subpaths: vec![want.clone()],
                fill_rule: FillRule::Evenodd
            }
        );
    }
    let single = ArtNode::new(
        "One",
        ArtKind::Path {
            subpaths: a.subpaths,
            fill_rule: FillRule::Nonzero,
        },
    );
    let e = release(&single).unwrap_err();
    assert_eq!((e.kind, e.kind.code()), (BooleanErrorKind::TooFew, "range"));
    let r = ArtNode::new(
        "R",
        ArtKind::Rect {
            w: 1.0,
            h: 1.0,
            corner: 0.0,
        },
    );
    assert_eq!(release(&r).unwrap_err().kind, BooleanErrorKind::Kind);
}

/// Outlines that share edges or touch: coincident edges merge, a shared
/// corner keeps both shapes, and a mirrored operand (its winding reversed)
/// is read like any other.
#[test]
fn coincident_edges_and_mirrored_operands_combine_exactly() {
    // Two squares side by side: one rectangle, its shared edge gone.
    let r = boolean(
        BooleanOp::Union,
        &[
            rect(0.0, 0.0, 10.0, 10.0, 0.0),
            rect(10.0, 0.0, 10.0, 10.0, 0.0),
        ],
    )
    .unwrap();
    assert_eq!(r.subpaths.len(), 1);
    assert!((area(&r.subpaths) - 200.0).abs() < 1e-6);
    tolerance::bounds(
        [0.0, 0.0, 20.0, 10.0],
        bounds(&r.subpaths, &IDENTITY),
        Geometry::Analytic,
    )
    .assert("merged squares");
    // A square minus one sharing its left edge and half its height.
    let r = boolean(
        BooleanOp::Subtract,
        &[
            rect(0.0, 0.0, 10.0, 10.0, 0.0),
            rect(0.0, 0.0, 5.0, 5.0, 0.0),
        ],
    )
    .unwrap();
    assert!((area(&r.subpaths) - 75.0).abs() < 1e-6);
    // Squares meeting at one corner stay two pieces.
    let r = boolean(
        BooleanOp::Union,
        &[
            rect(0.0, 0.0, 10.0, 10.0, 0.0),
            rect(10.0, 10.0, 10.0, 10.0, 0.0),
        ],
    )
    .unwrap();
    assert!((area(&r.subpaths) - 200.0).abs() < 1e-6);
    // A circle mirrored left to right runs the other way; a circle minus
    // a mirrored inner one is still the ring.
    let mut node = ArtNode::new(
        "C",
        ArtKind::Path {
            subpaths: parse_svg_d(&circle_d([0.0, 0.0], 25.0)).unwrap(),
            fill_rule: FillRule::Nonzero,
        },
    );
    node.transform = [-1.0, 0.0, 0.0, 1.0, 200.0, 500.0];
    let mirrored = operand(&node).unwrap();
    let r = boolean(
        BooleanOp::Subtract,
        &[circle([200.0, 500.0], 60.0), mirrored],
    )
    .unwrap();
    assert_eq!(r.subpaths.len(), 2);
    let pi = std::f64::consts::PI;
    tolerance::area(
        area(&[circle([200.0, 500.0], 60.0).subpaths[0].clone()])
            - area(&[circle([200.0, 500.0], 25.0).subpaths[0].clone()]),
        area(&r.subpaths),
        2.0 * pi * 85.0,
        Geometry::Derived,
    )
    .assert("ring through a mirror");
    assert!(inside(&r.subpaths, [150.0, 500.0]));
    assert!(!inside(&r.subpaths, [200.0, 500.0]));
}

#[test]
fn boolean_op_names_parse_back() {
    for op in BooleanOp::ALL {
        assert_eq!(op.name().parse::<BooleanOp>(), Ok(op));
        assert_eq!(
            serde_json::to_value(op).unwrap(),
            serde_json::json!(op.name())
        );
    }
    assert!("minus".parse::<BooleanOp>().is_err());
    assert_eq!(" Union ".parse::<BooleanOp>(), Ok(BooleanOp::Union));
}

/// A path in parent space mapped into a node's space and back through its
/// transform lands on itself; a singular transform has no space to map to.
#[test]
fn into_space_of_inverts_the_transform() {
    let subpaths = parse_svg_d(&circle_d([120.0, 80.0], 30.0)).unwrap();
    let kind = ArtKind::Path {
        subpaths: subpaths.clone(),
        fill_rule: FillRule::Evenodd,
    };
    let t = [2.0, 0.5, -0.25, 1.5, 40.0, -10.0];
    let Some(ArtKind::Path {
        subpaths: local,
        fill_rule,
    }) = into_space_of(kind.clone(), &t)
    else {
        panic!("mapped");
    };
    assert_eq!(fill_rule, FillRule::Evenodd);
    let back = map_subpaths(&local, &t);
    for (a, b) in back
        .iter()
        .flat_map(|s| &s.nodes)
        .zip(subpaths.iter().flat_map(|s| &s.nodes))
    {
        for (p, q) in [
            (Some(a.p), Some(b.p)),
            (a.in_handle, b.in_handle),
            (a.out_handle, b.out_handle),
        ] {
            let (Some(p), Some(q)) = (p, q) else {
                assert_eq!(p.is_some(), q.is_some());
                continue;
            };
            assert!(
                (p[0] - q[0]).abs() < 1e-9 && (p[1] - q[1]).abs() < 1e-9,
                "{p:?} {q:?}"
            );
        }
    }
    assert_eq!(into_space_of(kind, &[1.0, 2.0, 2.0, 4.0, 0.0, 0.0]), None);
    let rect = ArtKind::Rect {
        w: 1.0,
        h: 2.0,
        corner: 0.0,
    };
    assert_eq!(into_space_of(rect.clone(), &t), Some(rect));
}
