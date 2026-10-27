//! Golden test of path artwork (#842): the open S-curve and the closed
//! nonzero ring of the M5 fixture page `page.paths-a4` (#839), converted by
//! `carto_core::art::path::to_items` into cubic display-list paths and drawn
//! by the raster backend and the SVG writer.
//!
//! This test places each node by its translation itself, mapping the nodes
//! before the conversion, so it draws exactly the page points the fixture's
//! manifest bounds describe; the same page through #840's page compiler and
//! group transform is `golden.rs`'s `page-a4-paths-150dpi`. One pixel is one point: the 400 ×
//! 320 px canvas shows page points x 120–520, y 420–740.
//!
//! Rewrite the references with
//! `UPDATE_GOLDEN=1 cargo test -p carto-render --test art_path`, and look at
//! them before committing.

use std::path::{Path, PathBuf};

use carto_core::Color;
use carto_core::art::path::{self, to_items};
use carto_core::art::{ArtKind, Page, Subpath, apply_transform};
use carto_core::display_list::{DisplayList, Group, Item, PathCmd};
use carto_render::{SvgOptions, render_rgba, write_svg};
use carto_testkit::golden;
use carto_testkit::tolerance::{self, Geometry};

const WIDTH: u32 = 400;
const HEIGHT: u32 = 320;
/// The page point drawn at the canvas's top-left pixel corner.
const ORIGIN: [f64; 2] = [120.0, 420.0];

fn golden_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/golden")
}

/// `subpaths` with every anchor and handle mapped through `t`.
fn mapped(subpaths: &[Subpath], t: &[f64; 6]) -> Vec<Subpath> {
    let mut out = subpaths.to_vec();
    for subpath in &mut out {
        for node in &mut subpath.nodes {
            node.p = apply_transform(t, node.p);
            node.in_handle = node.in_handle.map(|h| apply_transform(t, h));
            node.out_handle = node.out_handle.map(|h| apply_transform(t, h));
        }
    }
    out
}

/// The fixture page's items as a display list in canvas pixels, and each
/// item's page bounds by the engine.
fn scene() -> (DisplayList, Vec<(String, [f64; 4])>) {
    let (_, bytes) = carto_testkit::m5::read("page.paths-a4");
    let page: Page = serde_json::from_slice(&bytes).unwrap();
    page.validate().unwrap();
    let mut root = Group::default();
    let mut bounds = Vec::new();
    for node in &page.items {
        let ArtKind::Path {
            subpaths,
            fill_rule,
        } = &node.kind
        else {
            panic!("{:?}", node.kind);
        };
        let [a, b, c, d, e, f] = node.transform;
        let t = [a, b, c, d, e - ORIGIN[0], f - ORIGIN[1]];
        root.items.extend(to_items(
            &mapped(subpaths, &t),
            *fill_rule,
            &node.appearance,
        ));
        bounds.push((node.name.clone(), node.page_bounds()));
    }
    (
        DisplayList {
            root,
            warnings: Vec::new(),
        },
        bounds,
    )
}

#[test]
fn an_s_curve_and_a_closed_ring_render_as_cubic_paths() {
    let (dl, bounds) = scene();
    // The IR is cubic: the S-curve one CubicTo, the ring four per subpath.
    let cubics: Vec<usize> = dl
        .root
        .items
        .iter()
        .map(|item| match item {
            Item::Path(p) => p
                .path
                .commands
                .iter()
                .filter(|c| matches!(c, PathCmd::CubicTo(..)))
                .count(),
            other => panic!("{other:?}"),
        })
        .collect();
    assert_eq!(cubics, [1, 8]);
    // The engine's exact bounds are the fixture manifest's, 0.01 pt.
    let (fixture, _) = carto_testkit::m5::read("page.paths-a4");
    for ((name, got), want) in bounds
        .iter()
        .zip(fixture.expected["items"].as_array().unwrap())
    {
        let want: [f64; 4] = serde_json::from_value(want["bounds_pt"].clone()).unwrap();
        tolerance::bounds(want, *got, Geometry::Analytic).assert(name);
    }
    // The IR's own control-point bounds of the S-curve are the hull, wider
    // than the exact ones: what `local_bounds` must not report.
    let Item::Path(curve) = &dl.root.items[0] else {
        unreachable!()
    };
    let hull = curve.path.bounds().unwrap();
    assert!(
        f64::from(hull[1]) + ORIGIN[1] < bounds[0].1[1] - 20.0,
        "{hull:?}"
    );

    let rgba = render_rgba(&dl, WIDTH, HEIGHT, Some(Color::WHITE)).unwrap();
    golden::assert_png(&golden_dir(), "art-path-curve-ring", &rgba, WIDTH, HEIGHT);
    // The ring is filled between its radii and empty in its hole (nonzero,
    // opposite windings); the paper outside it is white.
    let pixel = |x: f64, y: f64| {
        let (x, y) = ((x - ORIGIN[0]) as usize, (y - ORIGIN[1]) as usize);
        let i = (y * WIDTH as usize + x) * 4;
        [rgba[i], rgba[i + 1], rgba[i + 2]]
    };
    assert_eq!(pixel(242.0, 500.0), [0x33, 0x66, 0x99], "the ring's body");
    assert_eq!(pixel(158.0, 500.0), [0x33, 0x66, 0x99], "the ring's body");
    assert_eq!(pixel(200.0, 500.0), [0xff, 0xff, 0xff], "the hole");
    assert_eq!(pixel(130.0, 430.0), [0xff, 0xff, 0xff], "outside");
    // The S-curve's stroke reaches its exact extremes, not its hull's.
    let ink = |x: f64, y: f64| pixel(x, y)[0] < 0x80;
    assert!(ink(400.0, 700.0), "the curve's midpoint");
    let (top, bottom) = (bounds[0].1[1], bounds[0].1[3]);
    let column = |y: f64| (330..=370).any(|x| ink(f64::from(x), y));
    assert!(column(top + 0.5) && !column(top - 3.0), "the top extreme");
    let column = |y: f64| (430..=470).any(|x| ink(f64::from(x), y));
    assert!(
        column(bottom - 0.5) && !column(bottom + 3.0),
        "the bottom extreme"
    );

    let svg = write_svg(
        &dl,
        WIDTH,
        HEIGHT,
        Some(Color::WHITE),
        &SvgOptions::default(),
    )
    .unwrap();
    assert_eq!(svg.svg.matches('C').count(), 9, "cubic segments in the SVG");
    carto_testkit::svg::assert_snapshot(&golden_dir(), "art-path-curve-ring", &svg.svg);
}

/// `path::bounds` of the IR-free model and the converted path agree on the
/// anchors: the conversion neither moves nor drops a node.
#[test]
fn the_conversion_keeps_every_anchor() {
    let (_, bytes) = carto_testkit::m5::read("page.paths-a4");
    let page: Page = serde_json::from_slice(&bytes).unwrap();
    for node in &page.items {
        let ArtKind::Path { subpaths, .. } = &node.kind else {
            unreachable!()
        };
        let ir = path::to_ir_path(subpaths, Default::default());
        let ends: Vec<[f32; 2]> = ir
            .commands
            .iter()
            .filter_map(|c| match c {
                PathCmd::MoveTo(p) | PathCmd::LineTo(p) => Some(*p),
                PathCmd::CubicTo(_, _, p) => Some(*p),
                _ => None,
            })
            .collect();
        for subpath in subpaths {
            for n in &subpath.nodes {
                let p = [n.p[0] as f32, n.p[1] as f32];
                assert!(ends.contains(&p), "{}: node {} at {p:?}", node.name, n.id);
            }
        }
    }
}
