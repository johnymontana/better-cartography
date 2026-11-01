//! Analytic tests of node editing (#861): de Casteljau insertion keeps the
//! drawn geometry, the modes hold under handle moves, ids survive split,
//! join and reverse, and an opened path keeps its end handles.

use carto_testkit::tolerance::{self, Geometry};

use super::*;
use crate::art::IDENTITY;
use crate::art::path::{Segment, bounds, cubic_point, parse_svg_d, to_svg_d, validate_subpaths};

const ISSUE_D: &str = "M10 10 C40 0 60 40 90 10";

fn ids(subpaths: &[Subpath]) -> Vec<Vec<u32>> {
    subpaths
        .iter()
        .map(|s| s.nodes.iter().map(|n| n.id).collect())
        .collect()
}

fn node(subpaths: &[Subpath], id: u32) -> &PathNode {
    let (s, i) = locate(subpaths, id).expect("the node");
    &subpaths[s].nodes[i]
}

/// The point at `t` of a segment.
fn at(segment: Segment, t: f64) -> [f64; 2] {
    match segment {
        Segment::Line(a, z) => lerp(a, z, t),
        Segment::Cubic(a, b, c, d) => cubic_point([a, b, c, d], t),
    }
}

/// Every drawn segment, sampled: the same curve gives the same points
/// whichever subpath order or start node draws it.
fn samples(subpaths: &[Subpath]) -> Vec<[f64; 2]> {
    let mut points: Vec<[f64; 2]> = subpaths
        .iter()
        .flat_map(|s| s.segments().collect::<Vec<_>>())
        .flat_map(|seg| (0..=8).map(move |k| at(seg, f64::from(k) / 8.0)))
        .collect();
    points.sort_by(|a, b| a.partial_cmp(b).expect("finite"));
    points
}

fn cross(u: [f64; 2], v: [f64; 2]) -> f64 {
    u[0] * v[1] - u[1] * v[0]
}

fn dot(u: [f64; 2], v: [f64; 2]) -> f64 {
    u[0] * v[0] + u[1] * v[1]
}

/// `node`'s handles are on one line through its anchor, on opposite sides.
fn collinear(n: &PathNode) -> bool {
    let (a, b) = (sub(n.in_point(), n.p), sub(n.out_point(), n.p));
    cross(a, b).abs() <= 1e-9 * length(a) * length(b) && dot(a, b) < 0.0
}

#[test]
fn insert_by_de_casteljau_keeps_the_curve_and_its_exact_bounds() {
    let before = parse_svg_d(ISSUE_D).unwrap();
    let mut after = before.clone();
    let t = 0.3;
    let new = insert(&mut after, 1, t).unwrap();
    assert_eq!(new, 3, "the largest id plus one");
    assert_eq!(ids(&after), [vec![1, 3, 2]]);
    validate_subpaths(&after).unwrap();
    // The new anchor is the curve's point at t, its handles collinear.
    let cubic = [[10.0, 10.0], [40.0, 0.0], [60.0, 40.0], [90.0, 10.0]];
    let n = node(&after, 3);
    tolerance::points(&[cubic_point(cubic, t)], &[n.p], Geometry::Analytic).assert("anchor at t");
    assert_eq!(n.mode, NodeMode::Smooth);
    assert!(collinear(n));
    // Each half is the original cubic reparametrised: s ∈ [0, 1] of the
    // first half is t·s of the original, of the second t + (1 − t)·s.
    let halves: Vec<Segment> = after[0].segments().collect();
    for k in 0..=20 {
        let s = f64::from(k) / 20.0;
        tolerance::points(
            &[
                cubic_point(cubic, t * s),
                cubic_point(cubic, t + (1.0 - t) * s),
            ],
            &[at(halves[0], s), at(halves[1], s)],
            Geometry::Analytic,
        )
        .assert("the same curve");
    }
    tolerance::bounds(
        bounds(&before, &IDENTITY),
        bounds(&after, &IDENTITY),
        Geometry::Analytic,
    )
    .assert("bounds unchanged");
    // The neighbours' handles shortened along their own lines.
    assert_eq!(
        node(&after, 1).out_handle,
        Some(lerp([10.0, 10.0], [40.0, 0.0], t))
    );
    assert_eq!(
        node(&after, 2).in_handle,
        Some(lerp([60.0, 40.0], [90.0, 10.0], t))
    );
}

#[test]
fn insert_on_lines_closing_segments_and_symmetric_neighbours() {
    // A straight segment takes a corner on the line.
    let mut line = parse_svg_d("M0 0 L100 0 L100 50").unwrap();
    assert_eq!(insert(&mut line, 2, 0.5).unwrap(), 4);
    assert_eq!(ids(&line), [vec![1, 2, 4, 3]]);
    assert_eq!(*node(&line, 4), PathNode::corner(4, [100.0, 25.0]));
    // The closing segment of a closed subpath: the node goes last.
    let mut square = parse_svg_d("M0 0 L10 0 L10 10 L0 10 Z").unwrap();
    insert(&mut square, 4, 0.25).unwrap();
    assert_eq!(ids(&square), [vec![1, 2, 3, 4, 5]]);
    assert_eq!(node(&square, 5).p, [0.0, 7.5]);
    // A symmetric neighbour whose handle the split shortens is smooth.
    let mut s = parse_svg_d("M0 0 C10 0 20 10 30 10 C40 10 50 0 60 0").unwrap();
    assert_eq!(node(&s, 2).mode, NodeMode::Symmetric);
    let before = bounds(&s, &IDENTITY);
    insert(&mut s, 2, 0.5).unwrap();
    assert_eq!(node(&s, 2).mode, NodeMode::Smooth);
    assert!(collinear(node(&s, 2)));
    tolerance::bounds(before, bounds(&s, &IDENTITY), Geometry::Analytic).assert("bounds");
    // Refusals name the argument.
    let mut open = parse_svg_d(ISSUE_D).unwrap();
    for t in [0.0, 1.0, -0.5, f64::NAN] {
        assert_eq!(insert(&mut open, 1, t).unwrap_err().at, "t");
    }
    let last = insert(&mut open, 2, 0.5).unwrap_err();
    assert_eq!((last.at, last.code), ("node_id", "range"));
    let missing = insert(&mut open, 9, 0.5).unwrap_err();
    assert_eq!((missing.at, missing.code), ("node_id", "missing_target"));
    assert_eq!(
        open,
        parse_svg_d(ISSUE_D).unwrap(),
        "refusals change nothing"
    );
}

#[test]
fn moving_an_anchor_carries_its_handles_and_a_handle_keeps_the_mode() {
    // Node 2 smooth: in 10 long to the left, out 20 long to the right.
    let base = vec![Subpath {
        closed: false,
        nodes: vec![
            PathNode::corner(1, [0.0, 0.0]),
            PathNode {
                id: 2,
                p: [50.0, 50.0],
                in_handle: Some([40.0, 50.0]),
                out_handle: Some([70.0, 50.0]),
                mode: NodeMode::Smooth,
            },
            PathNode::corner(3, [100.0, 0.0]),
        ],
    }];
    let mut s = base.clone();
    move_part(&mut s, 2, NodePart::Anchor, [60.0, 40.0]).unwrap();
    let n = node(&s, 2);
    assert_eq!(
        (n.p, n.in_handle, n.out_handle),
        ([60.0, 40.0], Some([50.0, 40.0]), Some([80.0, 40.0]))
    );

    // Smooth: the in handle turns opposite the new out, keeping 10.
    let mut s = base.clone();
    move_part(&mut s, 2, NodePart::Out, [50.0, 80.0]).unwrap();
    let n = node(&s, 2);
    assert_eq!(n.out_handle, Some([50.0, 80.0]));
    tolerance::points(&[[50.0, 40.0]], &[n.in_point()], Geometry::Analytic).assert("in turned");
    assert!(collinear(n));
    // Symmetric: the in handle mirrors the out.
    let mut s = base.clone();
    s[0].nodes[1].mode = NodeMode::Symmetric;
    move_part(&mut s, 2, NodePart::Out, [65.0, 70.0]).unwrap();
    assert_eq!(node(&s, 2).in_handle, Some([35.0, 30.0]));
    move_part(&mut s, 2, NodePart::In, [50.0, 50.0]).unwrap();
    let n = node(&s, 2);
    assert_eq!(
        (n.in_handle, n.out_handle),
        (None, None),
        "on the anchor: both go"
    );
    // Corner: the other handle stays.
    let mut s = base.clone();
    s[0].nodes[1].mode = NodeMode::Corner;
    move_part(&mut s, 2, NodePart::In, [45.0, 20.0]).unwrap();
    let n = node(&s, 2);
    assert_eq!(
        (n.in_handle, n.out_handle),
        (Some([45.0, 20.0]), Some([70.0, 50.0]))
    );
    // A handle the node lacked is dragged out of it; ids never change.
    move_part(&mut s, 1, NodePart::Out, [10.0, -10.0]).unwrap();
    assert_eq!(node(&s, 1).out_handle, Some([10.0, -10.0]));
    assert_eq!(ids(&s), [vec![1, 2, 3]]);
    assert_eq!(
        move_part(&mut s, 7, NodePart::Anchor, [0.0, 0.0])
            .unwrap_err()
            .code,
        "missing_target"
    );
}

#[test]
fn modes_make_the_handles_collinear_from_what_the_node_has() {
    // No handles: the tangent from the previous neighbour to the next, a
    // third of the way to each.
    let mut s = parse_svg_d("M0 0 L30 30 L90 0").unwrap();
    set_mode(&mut s, 2, NodeMode::Smooth).unwrap();
    let n = node(&s, 2).clone();
    assert_eq!(n.mode, NodeMode::Smooth);
    let d = unit([90.0, 0.0]).unwrap();
    let (l_in, l_out) = (length([30.0, 30.0]) / 3.0, length([60.0, -30.0]) / 3.0);
    tolerance::points(
        &[
            sub([30.0, 30.0], scale(d, l_in)),
            add([30.0, 30.0], scale(d, l_out)),
        ],
        &[n.in_point(), n.out_point()],
        Geometry::Analytic,
    )
    .assert("derived tangents");
    assert!(collinear(&n));
    // Symmetric: both the mean length.
    let mut sym = parse_svg_d("M0 0 L30 30 L90 0").unwrap();
    set_mode(&mut sym, 2, NodeMode::Symmetric).unwrap();
    let n = node(&sym, 2);
    let mean = (l_in + l_out) / 2.0;
    tolerance::length(mean, length(sub(n.in_point(), n.p)), Geometry::Analytic).assert("in");
    tolerance::length(mean, length(sub(n.out_point(), n.p)), Geometry::Analytic).assert("out");
    assert_eq!(n.in_handle.map(|h| mirror(h, n.p)), n.out_handle);

    // Two handles at a right angle: turned to their bisector's normal,
    // lengths kept (smooth) or averaged (symmetric).
    let corner = vec![Subpath {
        closed: false,
        nodes: vec![
            PathNode::corner(1, [0.0, 0.0]),
            PathNode {
                id: 2,
                p: [50.0, 50.0],
                in_handle: Some([40.0, 50.0]),
                out_handle: Some([50.0, 80.0]),
                mode: NodeMode::Corner,
            },
            PathNode::corner(3, [100.0, 0.0]),
        ],
    }];
    let mut s = corner.clone();
    set_mode(&mut s, 2, NodeMode::Smooth).unwrap();
    let n = node(&s, 2).clone();
    assert!(collinear(&n));
    tolerance::length(10.0, length(sub(n.in_point(), n.p)), Geometry::Analytic).assert("in kept");
    tolerance::length(30.0, length(sub(n.out_point(), n.p)), Geometry::Analytic).assert("out kept");
    // Already smooth: Symmetric averages; Smooth again moves nothing.
    let mut again = s.clone();
    set_mode(&mut again, 2, NodeMode::Smooth).unwrap();
    assert_eq!(again, s, "a node that keeps the mode only changes its mode");
    set_mode(&mut again, 2, NodeMode::Symmetric).unwrap();
    let n = node(&again, 2);
    tolerance::length(20.0, length(sub(n.in_point(), n.p)), Geometry::Analytic).assert("mean");
    tolerance::length(20.0, length(sub(n.out_point(), n.p)), Geometry::Analytic).assert("mean");
    // Corner keeps the handles where they are.
    let mut c = again.clone();
    set_mode(&mut c, 2, NodeMode::Corner).unwrap();
    assert_eq!(node(&c, 2).in_handle, node(&again, 2).in_handle);
    assert_eq!(node(&c, 2).mode, NodeMode::Corner);

    // One handle: symmetric mirrors it; smooth makes the other a third of
    // the way to the neighbour; an open end has no neighbour that side.
    let mut one = parse_svg_d(ISSUE_D).unwrap();
    set_mode(&mut one, 1, NodeMode::Symmetric).unwrap();
    assert_eq!(node(&one, 1).in_handle, Some([-20.0, 20.0]));
    assert_eq!(node(&one, 1).out_handle, Some([40.0, 0.0]), "kept");
    let mut one = parse_svg_d(ISSUE_D).unwrap();
    set_mode(&mut one, 1, NodeMode::Smooth).unwrap();
    assert_eq!(
        node(&one, 1).in_handle,
        None,
        "the first node has no previous"
    );
    let mut mid = parse_svg_d("M0 0 C0 0 20 20 30 30 L90 30").unwrap();
    set_mode(&mut mid, 2, NodeMode::Smooth).unwrap();
    let n = node(&mid, 2);
    assert_eq!(n.in_handle, Some([20.0, 20.0]));
    tolerance::points(
        &[add([30.0, 30.0], scale(unit([1.0, 1.0]).unwrap(), 20.0))],
        &[n.out_point()],
        Geometry::Analytic,
    )
    .assert("a third of the 60 pt chord, opposite the in handle");
}

#[test]
fn split_and_join_keep_ids_and_give_the_path_back() {
    let open = parse_svg_d("M0 0 C10 -10 20 -10 30 0 C40 10 50 10 60 0 L90 0").unwrap();
    let mut s = open.clone();
    let copy = split(&mut s, 2).unwrap();
    assert_eq!(copy, 5);
    assert_eq!(ids(&s), [vec![1, 2], vec![5, 3, 4]]);
    assert_eq!(node(&s, 5).p, node(&s, 2).p);
    assert_eq!(samples(&s), samples(&open), "the same drawing");
    // The two meet again where they were split: the path back, exactly.
    let mut joined = s.clone();
    join(&mut joined, 2, 5).unwrap();
    assert_eq!(joined, open);
    // Either order of the ends, and the other ends: reversed as needed.
    let mut other = s.clone();
    join(&mut other, 5, 2).unwrap();
    assert_eq!(ids(&other), [vec![4, 3, 5, 1]]);
    assert_eq!(samples(&other), samples(&open));
    let mut far = s.clone();
    join(&mut far, 1, 4).unwrap();
    assert_eq!(ids(&far), [vec![2, 1, 4, 3, 5]], "a segment joins them");
    assert_eq!(far.len(), 1);
    // Ends only, open subpaths only, two different nodes.
    for (a, b, at) in [
        (2, 2, "other_node_id"),
        (3, 2, "node_id"),
        (2, 3, "other_node_id"),
    ] {
        assert_eq!(join(&mut s.clone(), a, b).unwrap_err().at, at, "{a} {b}");
    }
    assert_eq!(
        split(&mut s.clone(), 1).unwrap_err().code,
        "range",
        "an end"
    );
    // The two ends of one subpath close it.
    let mut ring = parse_svg_d("M0 0 L10 0 L10 10").unwrap();
    join(&mut ring, 3, 1).unwrap();
    assert!(ring[0].closed);
}

#[test]
fn a_closed_subpath_opens_where_it_is_split_and_closes_back() {
    let ring =
        parse_svg_d("M0 0 C0 -10 10 -10 10 0 C10 10 0 10 0 0 Z M20 0 L30 0 L30 10 Z").unwrap();
    let mut s = ring.clone();
    let copy = split(&mut s, 2).unwrap();
    // The Z merged node 3 into node 1; the second subpath is 4, 5, 6.
    assert_eq!(copy, 7);
    assert_eq!(ids(&s), [vec![2, 1, 7], vec![4, 5, 6]]);
    assert!(!s[0].closed && s[1].closed);
    assert_eq!(samples(&s), samples(&ring), "opened, not changed");
    // The ends meet: closing merges them back into node 2.
    let mut closed = s.clone();
    close(&mut closed, 7).unwrap();
    assert_eq!(ids(&closed), [vec![2, 1], vec![4, 5, 6]]);
    assert!(closed[0].closed);
    assert_eq!(samples(&closed), samples(&ring));
    assert_eq!(*node(&closed, 2), *node(&ring, 2));
    let mut joined = s.clone();
    join(&mut joined, 2, 7).unwrap();
    assert_eq!(joined, closed);
}

#[test]
fn an_opened_path_keeps_its_end_handles_and_closes_to_the_same_curve() {
    let ring = parse_svg_d("M0 0 C0 -10 10 -10 10 0 C10 10 0 10 0 0 Z").unwrap();
    let mut s = ring.clone();
    open(&mut s, 1).unwrap();
    assert!(!s[0].closed);
    // The closing segment is gone, but its handles stay on the nodes.
    assert_eq!(s[0].segments().count(), 1);
    assert_eq!(node(&s, 1).in_handle, node(&ring, 1).in_handle);
    assert_eq!(node(&s, 2).out_handle, node(&ring, 2).out_handle);
    assert!(node(&s, 1).in_handle.is_some() && node(&s, 2).out_handle.is_some());
    assert_eq!(to_svg_d(&s), "M0 0 C0 -10 10 -10 10 0");
    close(&mut s, 2).unwrap();
    assert_eq!(s, ring, "the same nodes and curve");
    // Closing a closed and opening an open subpath change nothing.
    let mut same = ring.clone();
    close(&mut same, 1).unwrap();
    assert_eq!(same, ring);
    let mut line = parse_svg_d(ISSUE_D).unwrap();
    open(&mut line, 1).unwrap();
    assert_eq!(line, parse_svg_d(ISSUE_D).unwrap());
}

#[test]
fn reverse_swaps_handles_keeps_ids_and_the_closed_start() {
    let d = "M0 0 C10 -10 20 -10 30 0 L60 0 M0 50 L10 50 L10 60 Z";
    let before = parse_svg_d(d).unwrap();
    let mut s = before.clone();
    reverse(&mut s, Some(2)).unwrap();
    assert_eq!(ids(&s), [vec![3, 2, 1], vec![4, 5, 6]]);
    assert_eq!(node(&s, 1).in_handle, Some([10.0, -10.0]));
    assert_eq!(node(&s, 2).out_handle, Some([20.0, -10.0]));
    assert_eq!(to_svg_d(&s[..1]), "M60 0 L30 0 C20 -10 10 -10 0 0");
    reverse(&mut s, None).unwrap();
    assert_eq!(
        ids(&s),
        [vec![1, 2, 3], vec![4, 6, 5]],
        "the closed one starts at 4"
    );
    assert_eq!(samples(&s), samples(&before));
    reverse(&mut s, Some(5)).unwrap();
    assert_eq!(s, before);
    assert_eq!(reverse(&mut s, Some(9)).unwrap_err().code, "missing_target");
}

#[test]
fn delete_keeps_two_nodes_and_new_ids_never_renumber() {
    let mut s = parse_svg_d("M0 0 L10 0 L20 0").unwrap();
    delete(&mut s, 2).unwrap();
    assert_eq!(ids(&s), [vec![1, 3]]);
    let e = delete(&mut s, 1).unwrap_err();
    assert_eq!((e.at, e.code), ("node_id", "range"));
    // A deleted id is not reused: the next is still the largest plus one.
    assert_eq!(insert(&mut s, 1, 0.5).unwrap(), 4);
    let mut full = vec![Subpath {
        closed: false,
        nodes: vec![
            PathNode::corner(7, [0.0, 0.0]),
            PathNode::corner(u32::MAX, [1.0, 0.0]),
        ],
    }];
    assert_eq!(next_node_id(&full).unwrap_err().code, "range");
    assert!(insert(&mut full, 7, 0.5).is_err());
    assert!(split(&mut full, 7).is_err());
    assert_eq!(full[0].nodes.len(), 2);
}

#[test]
fn modes_and_parts_parse_their_names() {
    for mode in NodeMode::ALL {
        assert_eq!(mode.name().parse::<NodeMode>(), Ok(mode));
    }
    for part in NodePart::ALL {
        assert_eq!(part.name().parse::<NodePart>(), Ok(part));
        assert_eq!(serde_json::to_value(part).unwrap(), part.name());
    }
    assert!("curve".parse::<NodeMode>().is_err());
    assert!("handle".parse::<NodePart>().is_err());
}
