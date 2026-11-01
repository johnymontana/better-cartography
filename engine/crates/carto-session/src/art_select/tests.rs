//! #846's acceptance at the session: analytic bounds after a rotation and
//! an alignment, hit tests on a rotated rectangle and the fixture's stroked
//! S-curve at four zooms, and exact undo.

use carto_core::art::hit::HitPart;
use carto_core::art::path::{Segment, cubic_point};
use carto_core::art::transform::ReflectAxis;
use carto_core::art::{ArtKind, Page, PageSize, apply_transform};
use carto_core::command::ArtOrder;
use carto_testkit::tolerance::{self, Geometry};

use super::*;
use crate::{Color, PageSpec, PathSpec, RectSpec};

const ZOOMS: [f64; 4] = [0.25, 1.0, 4.0, 16.0];

fn a4(s: &mut Session) -> String {
    s.add_page(PageSpec {
        name: None,
        size_pt: PageSize::A4.size_pt(false),
        margins_pt: Some([36.0, 24.0, 48.0, 30.0]),
        bleed_pt: None,
        index: None,
    })
    .unwrap()
    .id
    .to_string()
}

fn rect(s: &mut Session, page: &str, at: [f64; 2], size: [f64; 2]) -> String {
    s.add_rect(
        page,
        RectSpec {
            name: None,
            at_pt: at,
            size_pt: size,
            corner_pt: None,
            fill: Some(Color::rgb(0xcc, 0x33, 0x33).into()),
            stroke: Some(Color::BLACK.into()),
            stroke_width_pt: Some(1.0),
            index: None,
        },
    )
    .unwrap()
    .node
    .id
    .to_string()
}

fn page_of(s: &Session) -> Page {
    s.project.pages[0].clone()
}

fn rotate(ids: &[&String], angle_deg: f64, origin_pt: Option<[f64; 2]>) -> TransformRequest {
    TransformRequest {
        art_ids: ids.iter().map(|s| s.to_string()).collect(),
        op: TransformOp::Rotate { angle_deg },
        origin_pt,
    }
}

fn hit_ids(s: &Session, page: &str, p: [f64; 2], tol: f64) -> Vec<(String, HitPart)> {
    s.art_hit(page, p, tol)
        .unwrap()
        .hits
        .into_iter()
        .map(|h| (h.art_id.to_string(), h.part))
        .collect()
}

#[test]
fn a_rotated_rect_has_analytic_bounds_and_undoes_exactly() {
    let mut s = Session::new("Rotate");
    let page = a4(&mut s);
    let (w, h) = (100.0, 40.0);
    let id = rect(&mut s, &page, [200.0, 300.0], [w, h]);
    let original = page_of(&s);
    let centre = [200.0 + w / 2.0, 300.0 + h / 2.0];
    for deg in [30.0, 75.0, -20.0, 390.0] {
        let records = s.art_transform(rotate(&[&id], deg, None)).unwrap();
        assert_eq!(s.undo_label(), Some("Rotate artwork"));
        let theta = f64::to_radians(deg);
        let (c, sn) = (theta.cos().abs(), theta.sin().abs());
        let half = [(w * c + h * sn) / 2.0, (w * sn + h * c) / 2.0];
        let expected = [
            centre[0] - half[0],
            centre[1] - half[1],
            centre[0] + half[0],
            centre[1] + half[1],
        ];
        tolerance::bounds(expected, records[0].bounds_pt, Geometry::Analytic)
            .assert(&format!("rotated {deg}°"));
        s.undo().unwrap();
        assert_eq!(page_of(&s), original, "undo of {deg}° is exact");
    }
    // ADR0015-E7: the same order composes a node's transform from parts.
    let e7 = carto_core::art::transform::from_parts([56.692913, 56.692913], 30.0, 2.0, 1.0);
    let [x, y] = apply_transform(&e7, [10.0, 0.0]);
    assert!((x - 74.013).abs() < 1e-3 && (y - 66.693).abs() < 1e-3);
    // Rotating about an explicit origin keeps that page point in place.
    let origin = [200.0, 300.0];
    let rotated = s.art_transform(rotate(&[&id], 90.0, Some(origin))).unwrap();
    tolerance::bounds(
        [200.0 - h, 300.0, 200.0, 300.0 + w],
        rotated[0].bounds_pt,
        Geometry::Analytic,
    )
    .assert("90° about the top-left corner");
    s.undo().unwrap();
    s.redo().unwrap();
    assert_eq!(s.art_get(&id).unwrap().bounds_pt, rotated[0].bounds_pt);
}

#[test]
fn align_and_distribute_move_by_translation_only() {
    let mut s = Session::new("Align");
    let page = a4(&mut s);
    let a = rect(&mut s, &page, [100.0, 100.0], [50.0, 30.0]);
    let b = rect(&mut s, &page, [160.0, 200.0], [80.0, 20.0]);
    let c = rect(&mut s, &page, [300.0, 150.0], [40.0, 60.0]);
    s.art_transform(rotate(&[&b], 30.0, None)).unwrap();
    let before: Vec<[f64; 6]> = [&a, &b, &c]
        .iter()
        .map(|id| s.art_get(id).unwrap().node.transform)
        .collect();
    let original = page_of(&s);
    let ids = vec![a.clone(), b.clone(), c.clone()];
    let align = |edge, to, distribute| AlignRequest {
        art_ids: ids.clone(),
        edge,
        to,
        distribute,
    };
    // Left to the selection: every min_x is the leftmost one's.
    let records = s
        .art_align(align(AlignEdge::Left, AlignTo::Selection, false))
        .unwrap();
    assert_eq!(s.undo_label(), Some("Align artwork"));
    let left = 100.0;
    for (r, t) in records.iter().zip(&before) {
        tolerance::length(left, r.bounds_pt[0], Geometry::Analytic).assert("min_x");
        // Only the translation changed.
        assert_eq!(r.node.transform[..4], t[..4]);
        assert_eq!(r.node.transform[5], t[5]);
    }
    s.undo().unwrap();
    assert_eq!(page_of(&s), original);
    // Bottom to the margins, centre to the page.
    let [w, h] = PageSize::A4.size_pt(false);
    for r in s
        .art_align(align(AlignEdge::Bottom, AlignTo::Margins, false))
        .unwrap()
    {
        tolerance::length(h - 48.0, r.bounds_pt[3], Geometry::Analytic).assert("max_y");
    }
    for r in s
        .art_align(align(AlignEdge::Center, AlignTo::Page, false))
        .unwrap()
    {
        tolerance::length(
            w / 2.0,
            (r.bounds_pt[0] + r.bounds_pt[2]) / 2.0,
            Geometry::Analytic,
        )
        .assert("centre x");
    }
    s.undo().unwrap();
    s.undo().unwrap();
    assert_eq!(page_of(&s), original);
    // Distributing the middles keeps the outer two and spaces them evenly.
    let records = s
        .art_align(align(AlignEdge::Middle, AlignTo::Selection, true))
        .unwrap();
    assert_eq!(s.undo_label(), Some("Distribute artwork"));
    let middles: Vec<f64> = records
        .iter()
        .map(|r| (r.bounds_pt[1] + r.bounds_pt[3]) / 2.0)
        .collect();
    let mut sorted = middles.clone();
    sorted.sort_by(f64::total_cmp);
    tolerance::length(
        sorted[1] - sorted[0],
        sorted[2] - sorted[1],
        Geometry::Analytic,
    )
    .assert("even spacing");
    s.undo().unwrap();
    // Distributing lefts across the margins puts the outer nodes on them.
    let records = s
        .art_align(align(AlignEdge::Left, AlignTo::Margins, true))
        .unwrap();
    let min = records
        .iter()
        .map(|r| r.bounds_pt[0])
        .fold(f64::MAX, f64::min);
    let max = records
        .iter()
        .map(|r| r.bounds_pt[2])
        .fold(f64::MIN, f64::max);
    tolerance::length(30.0, min, Geometry::Analytic).assert("left margin");
    tolerance::length(w - 24.0, max, Geometry::Analytic).assert("right margin");
    s.undo().unwrap();
    assert_eq!(page_of(&s), original);
    // Two cannot be distributed; aligning what is already aligned is no step.
    let revision = s.revision();
    let two = AlignRequest {
        art_ids: vec![a.clone(), c.clone()],
        edge: AlignEdge::Left,
        to: AlignTo::Selection,
        distribute: true,
    };
    let Err(SessionError::Validation(p)) = s.art_align(two) else {
        panic!("two distributed");
    };
    assert_eq!(p[0].path, "/art_ids");
    s.art_align(AlignRequest {
        art_ids: vec![a.clone()],
        edge: AlignEdge::Top,
        to: AlignTo::Selection,
        distribute: false,
    })
    .unwrap();
    assert_eq!(s.revision(), revision);
}

#[test]
fn hits_on_a_rotated_rect_at_four_zooms_skip_hidden_and_locked_nodes() {
    let mut s = Session::new("Hits");
    let page = a4(&mut s);
    let (w, h) = (100.0, 40.0);
    let id = rect(&mut s, &page, [200.0, 300.0], [w, h]);
    s.art_transform(rotate(&[&id], 30.0, None)).unwrap();
    let t = s.art_get(&id).unwrap().node.transform;
    let at = |x: f64, y: f64| apply_transform(&t, [x, y]);
    // The outward normal of the top edge, on the page.
    let normal = {
        let n = [-t[2], -t[3]];
        let len = n[0].hypot(n[1]);
        [n[0] / len, n[1] / len]
    };
    let top = at(w / 2.0, 0.0);
    let off = |d: f64| [top[0] + normal[0] * d, top[1] + normal[1] * d];
    for zoom in ZOOMS {
        let tol = 4.0 / zoom;
        let band = 0.5 + tol;
        assert_eq!(
            hit_ids(&s, &page, at(w / 2.0, h / 2.0), tol),
            [(id.clone(), HitPart::Fill)],
            "zoom {zoom}: centre"
        );
        assert_eq!(
            hit_ids(&s, &page, off(band - 0.02), tol),
            [(id.clone(), HitPart::Stroke)],
            "zoom {zoom}: inside the band"
        );
        assert!(
            hit_ids(&s, &page, off(band + 0.02), tol).is_empty(),
            "zoom {zoom}: outside the band"
        );
    }
    // A node on top of it: listed first; hidden or locked, skipped.
    let cover = rect(&mut s, &page, [240.0, 310.0], [20.0, 20.0]);
    let centre = at(w / 2.0, h / 2.0);
    assert_eq!(
        hit_ids(&s, &page, centre, 1.0),
        [(cover.clone(), HitPart::Fill), (id.clone(), HitPart::Fill)]
    );
    s.set_art(
        &cover,
        ArtPatch {
            visible: Some(false),
            ..ArtPatch::default()
        },
    )
    .unwrap();
    assert_eq!(
        hit_ids(&s, &page, centre, 1.0),
        [(id.clone(), HitPart::Fill)]
    );
    s.undo().unwrap();
    s.set_art_locked(&cover, true).unwrap();
    assert_eq!(
        hit_ids(&s, &page, centre, 1.0),
        [(id.clone(), HitPart::Fill)]
    );
    // Bad tolerances and pages are refused.
    for tol in [-1.0, f64::NAN, f64::INFINITY] {
        let Err(SessionError::Validation(p)) = s.art_hit(&page, centre, tol) else {
            panic!("tolerance {tol} accepted");
        };
        assert_eq!(p[0].path, "/tolerance_pt");
    }
    assert!(matches!(
        s.art_hit(&ArtId::new().to_string(), centre, 1.0),
        Err(SessionError::PageNotFound(_))
    ));
}

#[test]
fn an_unevenly_scaled_stroke_is_hit_where_it_draws_at_four_zooms() {
    // 100 × 40 with a 2 pt stroke, scaled 4 × 1 about its top-left without
    // keeping the stroke width: the renderers draw it 8 pt wide on the left
    // and right edges and 2 pt on the top and bottom.
    let mut s = Session::new("Uneven");
    let page = a4(&mut s);
    let id = s
        .add_rect(
            &page,
            RectSpec {
                name: None,
                at_pt: [100.0, 100.0],
                size_pt: [100.0, 40.0],
                corner_pt: None,
                fill: None,
                stroke: Some(Color::BLACK.into()),
                stroke_width_pt: Some(2.0),
                index: None,
            },
        )
        .unwrap()
        .node
        .id
        .to_string();
    s.art_transform(TransformRequest {
        art_ids: vec![id.clone()],
        op: TransformOp::Scale {
            sx: 4.0,
            sy: 1.0,
            keep_stroke_width: false,
        },
        origin_pt: Some([100.0, 100.0]),
    })
    .unwrap();
    let stroke = [(id.clone(), HitPart::Stroke)];
    // The review's two points, with no tolerance.
    assert_eq!(hit_ids(&s, &page, [97.0, 120.0], 0.0), stroke);
    assert!(hit_ids(&s, &page, [200.0, 98.1], 0.0).is_empty());
    for zoom in ZOOMS {
        let tol = 4.0 / zoom;
        // Half the drawn width plus the tolerance on each side, in points.
        let (side, top) = (4.0 + tol, 1.0 + tol);
        for (p, hit, what) in [
            ([100.0 - side + 0.02, 120.0], true, "left, inside"),
            ([100.0 - side - 0.02, 120.0], false, "left, outside"),
            ([500.0 + side - 0.02, 120.0], true, "right, inside"),
            ([500.0 + side + 0.02, 120.0], false, "right, outside"),
            ([300.0, 100.0 - top + 0.02], true, "top, inside"),
            ([300.0, 100.0 - top - 0.02], false, "top, outside"),
            ([300.0, 140.0 + top - 0.02], true, "bottom, inside"),
            ([300.0, 140.0 + top + 0.02], false, "bottom, outside"),
            ([300.0, 120.0], false, "unfilled middle"),
        ] {
            let got = hit_ids(&s, &page, p, tol);
            if hit {
                assert_eq!(got, stroke, "zoom {zoom}: {what}");
            } else {
                assert!(got.is_empty(), "zoom {zoom}: {what}: {got:?}");
            }
        }
    }
}

/// The smallest distance from `p` to the cubic, by dense sampling.
fn sampled_distance(curve: [[f64; 2]; 4], p: [f64; 2]) -> f64 {
    (0..=200_000)
        .map(|i| {
            let q = cubic_point(curve, f64::from(i) / 200_000.0);
            (q[0] - p[0]).hypot(q[1] - p[1])
        })
        .fold(f64::INFINITY, f64::min)
}

#[test]
fn hits_on_the_fixture_s_curve_at_four_zooms() {
    let (_, bytes) = carto_testkit::m5::read("page.paths-a4");
    let fixture: Page = serde_json::from_slice(&bytes).unwrap();
    let mut s = Session::new("S-curve");
    s.project.pages.push(fixture);
    let page = s.project.pages[0].id.to_string();
    let curve_node = s.project.pages[0].items[0].clone();
    assert_eq!(curve_node.name, "S-curve");
    let ArtKind::Path { subpaths, .. } = &curve_node.kind else {
        panic!("a path");
    };
    let Some(Segment::Cubic(p0, p1, p2, p3)) = subpaths[0].segments().next() else {
        panic!("a cubic");
    };
    let curve = [p0, p1, p2, p3].map(|p| apply_transform(&curve_node.transform, p));
    let width = curve_node.appearance.stroke().unwrap().width_pt();
    let id = curve_node.id.to_string();
    for t in [0.15, 0.5, 0.8] {
        let on = cubic_point(curve, t);
        // The normal from the derivative.
        let ahead = cubic_point(curve, t + 1e-6);
        let (dx, dy) = (ahead[0] - on[0], ahead[1] - on[1]);
        let len = dx.hypot(dy);
        let normal = [-dy / len, dx / len];
        for zoom in ZOOMS {
            let tol = 4.0 / zoom;
            let band = width / 2.0 + tol;
            for side in [1.0, -1.0] {
                let at = |d: f64| [on[0] + side * normal[0] * d, on[1] + side * normal[1] * d];
                assert_eq!(
                    hit_ids(&s, &page, at(band - 0.03), tol),
                    [(id.clone(), HitPart::Stroke)],
                    "t {t} zoom {zoom}: inside"
                );
                let outside = at(band + 0.05);
                if sampled_distance(curve, outside) > band + 0.02 {
                    assert!(
                        hit_ids(&s, &page, outside, tol).is_empty(),
                        "t {t} zoom {zoom}: outside"
                    );
                }
            }
        }
    }
    // The ring fills by its fill rule: its hole misses, its body hits.
    let ring = s.project.pages[0].items[1].id.to_string();
    assert!(hit_ids(&s, &page, [140.0 + 60.0, 440.0 + 60.0], 0.0).is_empty());
    assert_eq!(
        hit_ids(&s, &page, [140.0 + 10.0, 440.0 + 60.0], 0.0),
        [(ring, HitPart::Fill)]
    );
}

#[test]
fn transforms_refuse_singular_and_locked_input_and_change_nothing() {
    let mut s = Session::new("Refuse");
    let page = a4(&mut s);
    let a = rect(&mut s, &page, [100.0, 100.0], [50.0, 30.0]);
    let b = rect(&mut s, &page, [200.0, 100.0], [50.0, 30.0]);
    let original = page_of(&s);
    let revision = s.revision();
    let request = |op, origin_pt| TransformRequest {
        art_ids: vec![a.clone(), b.clone()],
        op,
        origin_pt,
    };
    for (op, origin, path) in [
        (
            TransformOp::Scale {
                sx: 0.0,
                sy: 1.0,
                keep_stroke_width: false,
            },
            None,
            "/op/sx",
        ),
        (
            TransformOp::Scale {
                sx: 2.0,
                sy: f64::NAN,
                keep_stroke_width: false,
            },
            None,
            "/op/sy",
        ),
        (
            TransformOp::Set {
                transform: [1.0, 2.0, 2.0, 4.0, 0.0, 0.0],
            },
            None,
            "/op/transform",
        ),
        (
            TransformOp::Rotate {
                angle_deg: f64::INFINITY,
            },
            None,
            "/op/angle_deg",
        ),
        (
            TransformOp::Move {
                dx_pt: 1e9,
                dy_pt: 0.0,
            },
            None,
            "/op",
        ),
        (
            TransformOp::Move {
                dx_pt: 1.0,
                dy_pt: 0.0,
            },
            Some([0.0, 0.0]),
            "/origin_pt",
        ),
        (
            TransformOp::Reflect {
                axis: ReflectAxis::Vertical,
            },
            Some([f64::NAN, 0.0]),
            "/origin_pt",
        ),
    ] {
        let Err(SessionError::Validation(p)) = s.art_transform(request(op.clone(), origin)) else {
            panic!("{op:?} accepted");
        };
        assert_eq!(p[0].path, path, "{op:?}: {}", p[0].message);
        assert_eq!(page_of(&s), original);
    }
    // A locked or missing id refuses the whole edit.
    s.set_art_locked(&b, true).unwrap();
    let locked_page = page_of(&s);
    let revision_locked = s.revision();
    let rotate_both = request(TransformOp::Rotate { angle_deg: 10.0 }, None);
    assert!(matches!(
        s.art_transform(rotate_both.clone()),
        Err(SessionError::Locked(_))
    ));
    assert!(matches!(
        s.art_order(&[a.clone(), b.clone()], ArtOrder::Front),
        Err(SessionError::Locked(_))
    ));
    assert!(matches!(
        s.art_align(AlignRequest {
            art_ids: vec![a.clone(), b.clone()],
            edge: AlignEdge::Left,
            to: AlignTo::Page,
            distribute: false,
        }),
        Err(SessionError::Locked(_))
    ));
    let missing = TransformRequest {
        art_ids: vec![a.clone(), ArtId::new().to_string()],
        ..rotate_both
    };
    assert!(matches!(
        s.art_transform(missing),
        Err(SessionError::ArtNotFound(_))
    ));
    assert_eq!(page_of(&s), locked_page);
    assert_eq!(s.revision(), revision_locked);
    assert_eq!(revision_locked, revision + 1, "only the lock committed");
    // Ids on two pages are refused.
    let other = a4(&mut s);
    let c = rect(&mut s, &other, [10.0, 10.0], [5.0, 5.0]);
    let Err(SessionError::Validation(p)) = s.art_order(&[a.clone(), c], ArtOrder::Back) else {
        panic!("two pages accepted");
    };
    assert_eq!(p[0].path, "/art_ids");
}

#[test]
fn scale_reflect_and_set_compose_about_the_origin_and_undo_exactly() {
    let mut s = Session::new("Scale");
    let page = a4(&mut s);
    let a = rect(&mut s, &page, [100.0, 100.0], [50.0, 30.0]);
    let original = page_of(&s);
    let one = |op, origin_pt| TransformRequest {
        art_ids: vec![a.clone()],
        op,
        origin_pt,
    };
    // A scale about the bounds centre keeps the centre.
    let r = s
        .art_transform(one(
            TransformOp::Scale {
                sx: 2.0,
                sy: 3.0,
                keep_stroke_width: false,
            },
            None,
        ))
        .unwrap();
    tolerance::bounds(
        [75.0, 70.0, 175.0, 160.0],
        r[0].bounds_pt,
        Geometry::Analytic,
    )
    .assert("scaled about the centre");
    assert_eq!(r[0].node.appearance.stroke().unwrap().width_pt(), 1.0);
    assert_eq!(s.undo_label(), Some("Scale artwork"));
    s.undo().unwrap();
    assert_eq!(page_of(&s), original);
    // A reflection about a point mirrors the bounds across it.
    let r = s
        .art_transform(one(
            TransformOp::Reflect {
                axis: ReflectAxis::Vertical,
            },
            Some([100.0, 0.0]),
        ))
        .unwrap();
    tolerance::bounds(
        [50.0, 100.0, 100.0, 130.0],
        r[0].bounds_pt,
        Geometry::Analytic,
    )
    .assert("reflected");
    s.undo().unwrap();
    // A set replaces the transform; the same again is no step.
    let set = one(
        TransformOp::Set {
            transform: [1.0, 0.0, 0.0, 1.0, 10.0, 20.0],
        },
        None,
    );
    s.art_transform(set.clone()).unwrap();
    let revision = s.revision();
    s.art_transform(set).unwrap();
    assert_eq!(s.revision(), revision);
    assert_eq!(s.undo_label(), Some("Transform artwork"));
    s.undo().unwrap();
    assert_eq!(page_of(&s), original);
}

#[test]
fn keep_stroke_width_divides_or_bakes_and_refuses_a_rotated_node() {
    let mut s = Session::new("Keep");
    let page = a4(&mut s);
    let a = rect(&mut s, &page, [100.0, 100.0], [50.0, 30.0]);
    let path = s
        .add_path(
            &page,
            PathSpec {
                name: None,
                subpaths: None,
                svg_d: Some("M0 0 C10 -20 30 20 40 0".into()),
                at_pt: Some([300.0, 300.0]),
                fill_rule: None,
                fill: None,
                stroke: Some(Color::BLACK.into()),
                stroke_width_pt: Some(2.0),
                index: None,
            },
        )
        .unwrap();
    let p = path.node.id.to_string();
    let original = page_of(&s);
    let scale = |ids: Vec<String>, sx, sy| TransformRequest {
        art_ids: ids,
        op: TransformOp::Scale {
            sx,
            sy,
            keep_stroke_width: true,
        },
        origin_pt: Some([0.0, 0.0]),
    };
    // Uniform: the transform scales, the stroke width divides.
    let r = s.art_transform(scale(vec![a.clone()], -2.0, 2.0)).unwrap();
    assert_eq!(r[0].node.appearance.stroke().unwrap().width_pt(), 0.5);
    tolerance::bounds(
        [-300.0, 200.0, -200.0, 260.0],
        r[0].bounds_pt,
        Geometry::Analytic,
    )
    .assert("uniform");
    s.undo().unwrap();
    // Non-uniform on axis-aligned nodes: baked into the size and the nodes,
    // the transform's linear part unchanged.
    let before_path = s.art_get(&p).unwrap().bounds_pt;
    let r = s
        .art_transform(scale(vec![a.clone(), p.clone()], 2.0, -0.5))
        .unwrap();
    let ArtKind::Rect { w, h, .. } = r[0].node.kind else {
        panic!("a rect");
    };
    assert_eq!((w, h), (100.0, 15.0));
    assert_eq!(r[0].node.transform[..4], [1.0, 0.0, 0.0, 1.0]);
    assert_eq!(r[0].node.appearance.stroke().unwrap().width_pt(), 1.0);
    tolerance::bounds(
        [200.0, -65.0, 300.0, -50.0],
        r[0].bounds_pt,
        Geometry::Analytic,
    )
    .assert("baked rect");
    let [x0, y0, x1, y1] = before_path;
    tolerance::bounds(
        [x0 * 2.0, -y1 * 0.5, x1 * 2.0, -y0 * 0.5],
        r[1].bounds_pt,
        Geometry::Analytic,
    )
    .assert("baked path");
    assert_eq!(r[1].node.appearance.stroke().unwrap().width_pt(), 2.0);
    assert_eq!(r[1].node.transform[..4], [1.0, 0.0, 0.0, 1.0]);
    s.undo().unwrap();
    assert_eq!(page_of(&s), original);
    // A rotated node cannot keep its stroke under a non-uniform scale.
    s.art_transform(rotate(&[&a], 30.0, None)).unwrap();
    let rotated = page_of(&s);
    let Err(SessionError::Validation(problems)) =
        s.art_transform(scale(vec![p.clone(), a.clone()], 2.0, 1.0))
    else {
        panic!("a rotated non-uniform keep accepted");
    };
    assert_eq!(problems[0].path, "/op/keep_stroke_width");
    assert_eq!(page_of(&s), rotated);
}

#[test]
fn stacking_order_moves_ids_together_and_undoes_exactly() {
    let mut s = Session::new("Order");
    let page = a4(&mut s);
    let ids: Vec<String> = (0..4)
        .map(|i| rect(&mut s, &page, [10.0 * f64::from(i), 0.0], [50.0, 50.0]))
        .collect();
    let original = page_of(&s);
    let order = |s: &Session| -> Vec<String> {
        s.project.pages[0]
            .items
            .iter()
            .map(|n| n.id.to_string())
            .collect()
    };
    // Topmost first on overlap, by the page's order.
    let hits: Vec<String> = hit_ids(&s, &page, [45.0, 25.0], 0.0)
        .into_iter()
        .map(|(id, _)| id)
        .collect();
    assert_eq!(
        hits,
        [&ids[3], &ids[2], &ids[1], &ids[0]].map(String::clone)
    );
    let r = s
        .art_order(&[ids[2].clone(), ids[0].clone()], ArtOrder::Front)
        .unwrap();
    assert_eq!(s.undo_label(), Some("Bring to front"));
    assert_eq!(
        order(&s),
        [&ids[1], &ids[3], &ids[0], &ids[2]].map(String::clone)
    );
    assert_eq!((r[0].index, r[1].index), (3, 2));
    let hits: Vec<String> = hit_ids(&s, &page, [45.0, 25.0], 0.0)
        .into_iter()
        .map(|(id, _)| id)
        .collect();
    assert_eq!(hits[0], ids[2]);
    s.undo().unwrap();
    assert_eq!(page_of(&s), original);
    s.art_order(&[ids[1].clone()], ArtOrder::Backward).unwrap();
    assert_eq!(
        order(&s),
        [&ids[1], &ids[0], &ids[2], &ids[3]].map(String::clone)
    );
    s.art_order(&[ids[1].clone()], ArtOrder::Forward).unwrap();
    assert_eq!(s.undo_label(), Some("Bring forward"));
    assert_eq!(
        order(&s),
        original
            .items
            .iter()
            .map(|n| n.id.to_string())
            .collect::<Vec<_>>()
    );
    // Already at the back: no step.
    let revision = s.revision();
    s.art_order(&[ids[0].clone()], ArtOrder::Back).unwrap();
    assert_eq!(s.revision(), revision);
    s.undo().unwrap();
    s.undo().unwrap();
    assert_eq!(page_of(&s), original);
}

/// A 48 pt Georgia title at `at`; `None`, with a printed message, when
/// Georgia is not installed (no fonts are committed, #845 D-3).
fn georgia_title(s: &mut Session, page: &str, at: [f64; 2]) -> Option<String> {
    let record = s
        .add_text(
            page,
            crate::TextSpec {
                name: None,
                at_pt: at,
                content: "Larkspur Range".into(),
                font: carto_core::art::FontSpec::new("Georgia", 48.0),
                align: None,
                tracking_pt: None,
                fill: None,
                index: None,
                frame: None,
            },
        )
        .unwrap();
    let id = record.node.id.to_string();
    if s.text_get(&id).unwrap().layout.substituted {
        eprintln!("skipped: Georgia is not installed");
        return None;
    }
    Some(id)
}

#[test]
fn a_rotated_filled_georgia_title_is_hit_in_its_shaped_box_at_four_zooms() {
    let mut s = Session::new("Text hits");
    let page = a4(&mut s);
    let Some(id) = georgia_title(&mut s, &page, [100.0, 200.0]) else {
        return;
    };
    s.art_transform(rotate(&[&id], 30.0, None)).unwrap();
    let text = s.text_get(&id).unwrap();
    let t = text.record.node.transform;
    let [x0, y0, x1, y1] = text.layout.local_bounds_pt.unwrap();
    let at = |x: f64, y: f64| apply_transform(&t, [x, y]);
    let (mx, my) = ((x0 + x1) / 2.0, (y0 + y1) / 2.0);
    for zoom in ZOOMS {
        let tol = 4.0 / zoom;
        assert_eq!(
            hit_ids(&s, &page, at(mx, my), tol),
            [(id.clone(), HitPart::Fill)],
            "zoom {zoom}: the box's centre"
        );
        assert_eq!(
            hit_ids(&s, &page, at(x1 - 0.05, y1 - 0.05), tol),
            [(id.clone(), HitPart::Fill)],
            "zoom {zoom}: just inside the far corner"
        );
        // Text has no stroke, so the tolerance does not reach past its box.
        assert!(
            hit_ids(&s, &page, at(x1 + 0.05, my), tol).is_empty(),
            "zoom {zoom}: just past the end"
        );
        assert!(
            hit_ids(&s, &page, at(mx, y0 - 0.05), tol).is_empty(),
            "zoom {zoom}: just above the ascent"
        );
    }
    // The record's box is the hit box, through the transform.
    let page_box = text.record.bounds_pt;
    for (got, want) in page_box
        .iter()
        .zip(carto_core::art::transformed_box(&t, [x0, y0, x1, y1]))
    {
        tolerance::length(want, *got, Geometry::Analytic).assert("bounds_pt");
    }
    // No fill, no hit; a rectangle under it is listed after it.
    let under = rect(&mut s, &page, [0.0, 0.0], [590.0, 840.0]);
    s.art_order(std::slice::from_ref(&under), ArtOrder::Back)
        .unwrap();
    assert_eq!(
        hit_ids(&s, &page, at(mx, my), 1.0),
        [(id.clone(), HitPart::Fill), (under.clone(), HitPart::Fill)]
    );
    s.set_art(
        &id,
        ArtPatch {
            fill: Some(None),
            ..ArtPatch::default()
        },
    )
    .unwrap();
    assert_eq!(
        hit_ids(&s, &page, at(mx, my), 1.0),
        [(under, HitPart::Fill)]
    );
}

#[test]
fn text_aligns_and_turns_about_its_shaped_box_and_undoes_exactly() {
    let mut s = Session::new("Text align");
    let page = a4(&mut s);
    let Some(title) = georgia_title(&mut s, &page, [150.0, 120.0]) else {
        return;
    };
    let r = rect(&mut s, &page, [60.0, 300.0], [80.0, 40.0]);
    let original = page_of(&s);
    let shaped = s.art_get(&title).unwrap().bounds_pt;
    // The anchor is the baseline's start, not the box: the box is wider and
    // reaches above it, so aligning by the anchor would differ.
    assert!(shaped[2] - shaped[0] > 100.0 && shaped[1] < 120.0 - 20.0);
    // Left to the selection: the title's shaped left edge meets the box's.
    let records = s
        .art_align(AlignRequest {
            art_ids: vec![title.clone(), r.clone()],
            edge: AlignEdge::Left,
            to: AlignTo::Selection,
            distribute: false,
        })
        .unwrap();
    for record in &records {
        tolerance::length(60.0, record.bounds_pt[0], Geometry::Analytic).assert("min_x");
    }
    // Right to the page: the shaped right edge meets the page's.
    let [w, _] = PageSize::A4.size_pt(false);
    let records = s
        .art_align(AlignRequest {
            art_ids: vec![title.clone()],
            edge: AlignEdge::Right,
            to: AlignTo::Page,
            distribute: false,
        })
        .unwrap();
    tolerance::length(w, records[0].bounds_pt[2], Geometry::Analytic).assert("max_x");
    s.undo().unwrap();
    s.undo().unwrap();
    assert_eq!(page_of(&s), original);
    // A rotation without an origin turns about the shaped box's centre,
    // which stays where it was; undo and redo are exact.
    let centre = |b: [f64; 4]| [(b[0] + b[2]) / 2.0, (b[1] + b[3]) / 2.0];
    let before = s.text_get(&title).unwrap();
    let [lx0, ly0, lx1, ly1] = before.layout.local_bounds_pt.unwrap();
    let local_centre = [(lx0 + lx1) / 2.0, (ly0 + ly1) / 2.0];
    let pivot = centre(shaped);
    let turned = s
        .art_transform(rotate(&[&title], 30.0, None))
        .unwrap()
        .remove(0);
    let moved = apply_transform(&turned.node.transform, local_centre);
    tolerance::length(pivot[0], moved[0], Geometry::Analytic).assert("pivot x");
    tolerance::length(pivot[1], moved[1], Geometry::Analytic).assert("pivot y");
    let rotated = page_of(&s);
    s.undo().unwrap();
    assert_eq!(page_of(&s), original);
    assert_eq!(s.art_get(&title).unwrap().bounds_pt, shaped);
    s.redo().unwrap();
    assert_eq!(page_of(&s), rotated);
    s.undo().unwrap();
    // A scale about the anchor that keeps the node's own model in bounds
    // (its geometry is the anchor) but pushes the glyphs past the extent
    // bound is refused with nothing changed, as `art.node.set` refuses it
    // (#845).
    let revision = s.revision();
    let Err(SessionError::Validation(p)) = s.art_transform(TransformRequest {
        art_ids: vec![title.clone()],
        op: TransformOp::Scale {
            sx: 1000.0,
            sy: 1000.0,
            keep_stroke_width: false,
        },
        origin_pt: Some([150.0, 120.0]),
    }) else {
        panic!("a far-reaching scale of text accepted");
    };
    assert_eq!(p[0].path, "/op");
    assert!(p[0].message.contains("once set"), "{}", p[0].message);
    assert_eq!(s.revision(), revision);
    assert_eq!(page_of(&s), original);
    // keep_stroke_width on text, which has no stroke, is a plain scale.
    let scaled = s
        .art_transform(TransformRequest {
            art_ids: vec![title.clone()],
            op: TransformOp::Scale {
                sx: 2.0,
                sy: 1.0,
                keep_stroke_width: true,
            },
            origin_pt: Some([0.0, 0.0]),
        })
        .unwrap()
        .remove(0);
    assert_eq!(scaled.node.kind, before.record.node.kind);
    assert_eq!(scaled.node.transform[0], 2.0);
    s.undo().unwrap();
    assert_eq!(page_of(&s), original);
}

fn frame(
    s: &mut Session,
    page: &str,
    at: [f64; 2],
    size: [f64; 2],
    stroke: Option<Color>,
) -> String {
    s.add_frame(
        page,
        crate::FrameSpec {
            name: None,
            at_pt: Some(at),
            size_pt: Some(size),
            center: Some([0.0, 0.0]),
            scale_denominator: Some(25_000.0),
            rotation_deg: None,
            clip: None,
            fill: None,
            stroke_width_pt: stroke.map(|_| 1.0),
            stroke: stroke.map(Into::into),
            index: None,
        },
    )
    .unwrap()
    .node
    .id
    .to_string()
}

/// `id`'s box `[w, h]`, map scale and transform, read back.
fn frame_state(s: &Session, id: &str) -> ([f64; 2], f64, [f64; 6]) {
    let node = page_of(s)
        .items
        .into_iter()
        .find(|n| n.id.to_string() == id)
        .expect("the frame");
    let ArtKind::Frame { w, h, view, .. } = node.kind else {
        panic!("a frame")
    };
    ([w, h], view.scale_denominator, node.transform)
}

/// #844 with #846: a map frame is hit anywhere in its box, moves and aligns
/// like any node, and a scale resizes its box with its transform kept
/// exactly a translation (ADR 0015), with or without a stroke and
/// `keep_stroke_width`, uniform or not; its map keeps its own scale. A
/// reflection and a set transform that scales are refused without a
/// change, as `range`. #895: a turn is one undo step, the turned box is
/// hit inside and not in the corners of its bounding box, and it resizes
/// along its own sides.
#[test]
fn a_map_frame_is_hit_moved_resized_and_turned_but_not_scaled() {
    let mut s = Session::new("Frame");
    let page = a4(&mut s);
    let id = frame(
        &mut s,
        &page,
        [100.0, 100.0],
        [200.0, 100.0],
        Some(Color::BLACK),
    );
    assert_eq!(
        hit_ids(&s, &page, [200.0, 150.0], 0.0),
        [(id.clone(), HitPart::Fill)],
        "no fill paint, but its map draws there"
    );
    assert_eq!(
        hit_ids(&s, &page, [100.0, 150.0], 0.0),
        [(id.clone(), HitPart::Stroke)]
    );
    let original = page_of(&s);
    let request = |id: &str, op| TransformRequest {
        art_ids: vec![id.to_string()],
        origin_pt: matches!(
            op,
            TransformOp::Scale { .. } | TransformOp::Rotate { .. } | TransformOp::Reflect { .. }
        )
        .then_some([100.0, 100.0]),
        op,
    };
    // #895: turned 30° about its top-left corner, one undo step.
    let turned = s
        .art_transform(request(&id, TransformOp::Rotate { angle_deg: 30.0 }))
        .unwrap();
    assert_eq!(s.undo_label(), Some("Rotate artwork"));
    let [a, b, ..] = turned[0].node.transform;
    assert!((b.atan2(a).to_degrees() - 30.0).abs() < 1e-9);
    // Its centre, (100, 100) + R30 · (100, 50), is hit; the top-right
    // corner region of its bounding box, outside the turned box, is not.
    let (c, sn) = (30f64.to_radians().cos(), 30f64.to_radians().sin());
    let centre = [100.0 + 100.0 * c - 50.0 * sn, 100.0 + 100.0 * sn + 50.0 * c];
    assert_eq!(
        hit_ids(&s, &page, centre, 0.0),
        [(id.clone(), HitPart::Fill)]
    );
    // Its bounding box: from the left corner (100 − 100 sin 30°) to the
    // right one (100 + 200 cos 30°), the top-left corner on top.
    let [x0, y0, x1, _] = turned[0].bounds_pt;
    assert!(
        (x0 - (100.0 - 100.0 * sn)).abs() < 1e-9
            && (y0 - 100.0).abs() < 1e-9
            && (x1 - (100.0 + 200.0 * c)).abs() < 1e-9,
        "{:?}",
        turned[0].bounds_pt
    );
    assert!(hit_ids(&s, &page, [x1 - 2.0, y0 + 2.0], 0.0).is_empty());
    assert!(hit_ids(&s, &page, [x0 + 2.0, y0 + 2.0], 0.0).is_empty());
    // A uniform scale resizes the turned box and keeps its turn; a
    // non-uniform one would shear it and is refused.
    s.art_transform(request(
        &id,
        TransformOp::Scale {
            sx: 0.5,
            sy: 0.5,
            keep_stroke_width: false,
        },
    ))
    .unwrap();
    let (size, scale, transform) = frame_state(&s, &id);
    assert_eq!((size, scale), ([100.0, 50.0], 25_000.0));
    assert_eq!(transform[..4], turned[0].node.transform[..4]);
    s.undo().unwrap();
    let Err(SessionError::Validation(problems)) = s.art_transform(request(
        &id,
        TransformOp::Scale {
            sx: 2.0,
            sy: 1.0,
            keep_stroke_width: false,
        },
    )) else {
        panic!("refused")
    };
    assert_eq!(problems[0].code, "range", "{problems:?}");
    assert!(problems[0].message.contains("own sides"), "{problems:?}");
    s.undo().unwrap();
    assert_eq!(page_of(&s), original, "undo restores the unturned frame");
    let revision = s.revision();
    let refused = |s: &mut Session, op, code: &str| {
        let Err(SessionError::Validation(problems)) = s.art_transform(request(&id, op)) else {
            panic!("refused")
        };
        assert_eq!(problems[0].code, code, "{problems:?}");
        assert_eq!(page_of(s), original);
        assert_eq!(s.revision(), revision);
        problems[0].message.clone()
    };
    refused(
        &mut s,
        TransformOp::Set {
            transform: [2.0, 0.0, 0.0, 2.0, 100.0, 100.0],
        },
        "range",
    );
    for keep_stroke_width in [false, true] {
        let message = refused(
            &mut s,
            TransformOp::Scale {
                sx: -1.0,
                sy: 1.0,
                keep_stroke_width,
            },
            "range",
        );
        assert!(message.contains("reflected"), "{message}");
    }
    refused(
        &mut s,
        TransformOp::Reflect {
            axis: ReflectAxis::Vertical,
        },
        "range",
    );
    let moved = s
        .art_transform(request(
            &id,
            TransformOp::Move {
                dx_pt: 10.0,
                dy_pt: -5.0,
            },
        ))
        .unwrap();
    assert_eq!(moved[0].node.transform, [1.0, 0.0, 0.0, 1.0, 110.0, 95.0]);
    s.undo().unwrap();
    // Uniform and non-uniform, with and without keep_stroke_width, and
    // factors whose reciprocal is not exact in f64 (0.47, 49, 0.09): the
    // box takes the scale and the transform is exactly a translation.
    for (sx, sy, keep_stroke_width) in [
        (2.0, 0.5, true),
        (2.0, 2.0, true),
        (2.0, 2.0, false),
        (0.47, 0.47, true),
        (0.47, 1.0, true),
        (49.0, 0.09, false),
    ] {
        s.art_transform(request(
            &id,
            TransformOp::Scale {
                sx,
                sy,
                keep_stroke_width,
            },
        ))
        .unwrap_or_else(|e| panic!("{sx}×{sy} keep {keep_stroke_width}: {e:?}"));
        let (size, scale, transform) = frame_state(&s, &id);
        assert_eq!(size, [200.0 * sx, 100.0 * sy], "{sx}×{sy}");
        assert_eq!(scale, 25_000.0, "the map keeps its scale");
        assert_eq!(transform, [1.0, 0.0, 0.0, 1.0, 100.0, 100.0], "{sx}×{sy}");
        s.undo().unwrap();
        assert_eq!(page_of(&s), original);
    }
    // About the centre of its box: the top-left corner moves.
    s.art_transform(TransformRequest {
        art_ids: vec![id.clone()],
        op: TransformOp::Scale {
            sx: 0.5,
            sy: 2.0,
            keep_stroke_width: true,
        },
        origin_pt: None,
    })
    .unwrap();
    assert_eq!(
        frame_state(&s, &id),
        ([100.0, 200.0], 25_000.0, [1.0, 0.0, 0.0, 1.0, 150.0, 50.0])
    );
    s.undo().unwrap();
    assert_eq!(page_of(&s), original);
}

/// A frame without a stroke (and so never through `keep_stroke`) resizes
/// through `art.transform.apply` too.
#[test]
fn a_map_frame_without_a_stroke_is_resized() {
    let mut s = Session::new("Frame");
    let page = a4(&mut s);
    let id = frame(&mut s, &page, [100.0, 100.0], [200.0, 100.0], None);
    for keep_stroke_width in [false, true] {
        let outcome = s.invoke(crate::InvokeRequest::new(
            "art.transform.apply",
            serde_json::json!({
                "art_ids": [id],
                "op": {"type": "scale", "sx": 0.47, "sy": 3.0,
                       "keep_stroke_width": keep_stroke_width},
                "origin_pt": [100.0, 100.0],
            }),
        ));
        assert!(
            matches!(outcome, crate::Outcome::Success { .. }),
            "{}",
            outcome.to_json()
        );
        assert_eq!(
            frame_state(&s, &id),
            (
                [200.0 * 0.47, 300.0],
                25_000.0,
                [1.0, 0.0, 0.0, 1.0, 100.0, 100.0]
            )
        );
        s.undo().unwrap();
    }
}

/// Every stroke width and dash of a node's stack, bottom first.
fn stroke_slots(s: &Session, id: &str) -> Vec<(f64, Option<Vec<f64>>)> {
    s.art_get(id)
        .unwrap()
        .node
        .appearance
        .slots()
        .iter()
        .filter_map(|slot| match &slot.kind {
            carto_core::art::SlotKind::Stroke { width_pt, dash, .. } => {
                Some((*width_pt, dash.clone()))
            }
            carto_core::art::SlotKind::Fill => None,
        })
        .collect()
}

#[test]
fn keep_stroke_width_keeps_every_stroke_slot_of_a_cased_line() {
    let mut s = Session::new("Cased");
    let page = a4(&mut s);
    let line = |s: &mut Session, at: [f64; 2], width: f64| {
        s.add_path(
            &page,
            PathSpec {
                name: None,
                subpaths: None,
                svg_d: Some("M0 0 L100 0".into()),
                at_pt: Some(at),
                fill_rule: None,
                fill: None,
                stroke: Some(Color::WHITE.into()),
                stroke_width_pt: Some(width),
                index: None,
            },
        )
        .unwrap()
        .node
        .id
        .to_string()
    };
    // A 4 pt white casing under a dashed 2 pt dark core.
    let cased = line(&mut s, [100.0, 100.0], 4.0);
    let mut core = crate::SlotSpec::new(
        crate::SlotKindName::Stroke,
        Color::rgb(0x33, 0x33, 0x33).into(),
    );
    core.width_pt = Some(2.0);
    core.dash = Some(vec![6.0, 2.0]);
    s.art_appearance_add(&cased, core).unwrap();
    // A hairline first stroke under a 3 pt one, which is switched off.
    let hairline = line(&mut s, [100.0, 300.0], 0.0);
    let mut wide = crate::SlotSpec::new(crate::SlotKindName::Stroke, Color::BLACK.into());
    wide.width_pt = Some(3.0);
    wide.enabled = Some(false);
    s.art_appearance_add(&hairline, wide).unwrap();
    let original = page_of(&s);
    let scale = |sx: f64, sy: f64| TransformRequest {
        art_ids: vec![cased.clone(), hairline.clone()],
        op: TransformOp::Scale {
            sx,
            sy,
            keep_stroke_width: true,
        },
        origin_pt: Some([0.0, 0.0]),
    };
    // Uniform: every slot's width and dash divide, so the page widths and
    // the casing stay; one undo step.
    s.art_transform(scale(2.0, 2.0)).unwrap();
    assert_eq!(
        stroke_slots(&s, &cased),
        [(2.0, None), (1.0, Some(vec![3.0, 1.0]))]
    );
    assert_eq!(stroke_slots(&s, &hairline), [(0.0, None), (1.5, None)]);
    assert_eq!(s.art_get(&cased).unwrap().node.transform[0], 2.0);
    assert_eq!(s.undo_label(), Some("Scale artwork"));
    s.undo().unwrap();
    assert_eq!(page_of(&s), original);
    s.redo().unwrap();
    assert_eq!(stroke_slots(&s, &hairline), [(0.0, None), (1.5, None)]);
    s.undo().unwrap();
    // Non-uniform: baked into the geometry, every slot as it was.
    s.art_transform(scale(2.0, 0.5)).unwrap();
    assert_eq!(
        stroke_slots(&s, &cased),
        [(4.0, None), (2.0, Some(vec![6.0, 2.0]))]
    );
    assert_eq!(stroke_slots(&s, &hairline), [(0.0, None), (3.0, None)]);
    assert_eq!(
        s.art_get(&hairline).unwrap().node.transform[..4],
        [1.0, 0.0, 0.0, 1.0]
    );
    s.undo().unwrap();
    assert_eq!(page_of(&s), original);
}
