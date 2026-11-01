//! North arrows measured on synthetic frames (D-3: no fetched data): a UTM
//! zone 32N frame at 47° N, where ADR 0015's E12 gives γ = +1.463° at 11° E
//! and 0 on the central meridian 9° E; a geographic frame; and arrows that
//! cannot be measured.
use carto_core::art::transform::rotation;
use carto_core::art::{
    Appearance, ArtKind, ArtNode, FontSpec, FrameView, GeoPoint, NorthArrowStyle, NorthMode,
    NorthReference, Page, PageSize, Paint,
};
use carto_core::display_list::Item;
use carto_core::{Crs, Project};

use super::*;
use crate::page::{PageCompileOptions, compile_page};

/// #865's acceptance tolerance on the convergence, in degrees.
const TOLERANCE_DEG: f64 = 0.05;
/// ADR 0015 E12: EPSG:32632 at 11° E 47° N.
const E12_GAMMA: f64 = 1.463;

const UTM32: Crs = Crs::Epsg { code: 32632 };

fn frame(crs: Option<Crs>, center: [f64; 2]) -> ArtNode {
    let mut node = ArtNode::new(
        "Map",
        ArtKind::Frame {
            w: 288.0,
            h: 216.0,
            view: FrameView {
                crs,
                ..FrameView::fixed(center, 25_000.0)
            },
            clip: true,
        },
    );
    node.transform = [1.0, 0.0, 0.0, 1.0, 56.0, 56.0];
    node
}

fn arrow(frame: &ArtNode, mode: NorthMode, reference: NorthReference) -> ArtNode {
    let mut node = ArtNode::new(
        "North",
        ArtKind::NorthArrow {
            frame: frame.id,
            mode,
            reference,
            style: NorthArrowStyle::Arrow,
            size_pt: 40.0,
            font: FontSpec::new("Helvetica", 10.0),
        },
    );
    node.transform = [1.0, 0.0, 0.0, 1.0, 400.0, 300.0];
    node.appearance = Appearance::fill(Paint::solid(Color::BLACK));
    node
}

fn at(lon: f64, lat: f64) -> NorthReference {
    NorthReference::Point(GeoPoint {
        crs: Crs::WGS84,
        x: lon,
        y: lat,
    })
}

/// A project in Equal Earth with one A4 page holding `items`.
fn project(items: Vec<ArtNode>) -> Project {
    let mut p = Project::new("Arrows");
    p.crs = Crs::Epsg { code: 8857 };
    let mut page = Page::new("Sheet", PageSize::A4.size_pt(false));
    page.items = items;
    p.pages.push(page);
    p
}

fn laid(p: &Project, a: &ArtNode) -> NorthArrowLayout {
    layout(p, a, &p.pages[0].items).unwrap().unwrap()
}

/// #865's acceptance: on a UTM 32N frame at 47° N the arrow reports γ = 0
/// ±0.05° on the central meridian (9° E, the frame's centre or a point)
/// and E12's +1.463° ±0.05° at 11° E; true north is then 1.463° west of
/// grid north, and a grid arrow points straight up.
#[test]
fn a_utm_frame_converges_by_e12_east_of_its_central_meridian() {
    let f = frame(Some(UTM32), [500_000.0, 5_205_000.0]);
    for (reference, gamma) in [
        (NorthReference::FrameCentre, 0.0),
        (at(9.0, 47.0), 0.0),
        (at(11.0, 47.0), E12_GAMMA),
    ] {
        let a = arrow(&f, NorthMode::True, reference.clone());
        let p = project(vec![f.clone(), a.clone()]);
        let l = laid(&p, &a);
        assert_eq!(l.measure.crs, "EPSG:32632");
        assert!(
            (l.measure.convergence_deg - gamma).abs() < TOLERANCE_DEG,
            "{reference:?}: γ = {}",
            l.measure.convergence_deg
        );
        assert_eq!(l.grid_north_deg, 0.0);
        assert!((l.true_north_deg + l.measure.convergence_deg).abs() < 1e-12);
        assert_eq!(l.drawn_deg, l.true_north_deg);
        // The transverse Mercator series: tan γ = tan(Δλ) sin φ.
        let [lon, lat] = l.measure.reference_lonlat;
        let series = ((lon - 9.0).to_radians().tan() * lat.to_radians().sin())
            .atan()
            .to_degrees();
        assert!(
            (l.measure.convergence_deg - series).abs() < 1e-3,
            "{series}"
        );
        let mut grid = a.clone();
        if let ArtKind::NorthArrow { mode, .. } = &mut grid.kind {
            *mode = NorthMode::Grid;
        }
        let l = laid(&p, &grid);
        assert_eq!((l.mode, l.drawn_deg), (NorthMode::Grid, 0.0));
    }
    // The centre is where the frame shows it, in the frame CRS.
    let a = arrow(&f, NorthMode::True, NorthReference::FrameCentre);
    let l = laid(&project(vec![f.clone(), a.clone()]), &a);
    assert_eq!(l.measure.reference_xy, [500_000.0, 5_205_000.0]);
    assert!((l.measure.reference_lonlat[0] - 9.0).abs() < 1e-9);
    assert!((l.measure.reference_lonlat[1] - 47.0).abs() < 0.01);
}

/// A geographic frame's meridians are its grid's y axis: γ is 0 anywhere.
#[test]
fn a_geographic_frame_has_no_convergence() {
    let f = frame(Some(Crs::WGS84), [11.0, 47.0]);
    for reference in [NorthReference::FrameCentre, at(30.0, -60.0)] {
        let a = arrow(&f, NorthMode::True, reference);
        let p = project(vec![f.clone(), a.clone()]);
        let l = laid(&p, &a);
        assert_eq!(l.measure.convergence_deg, 0.0);
        assert_eq!((l.true_north_deg, l.drawn_deg), (0.0, 0.0));
    }
}

/// A point reference is a geo-anchor: changing the frame's CRS reprojects
/// it when the arrow is read, and the stored node is not rewritten. In
/// zone 33N (central meridian 15° E) 11° E is west of it: γ < 0.
#[test]
fn a_frame_crs_change_reprojects_the_point_reference() {
    let mut f = frame(Some(UTM32), [500_000.0, 5_205_000.0]);
    let a = arrow(&f, NorthMode::True, at(11.0, 47.0));
    let p = project(vec![f.clone(), a.clone()]);
    let in_32 = laid(&p, &a);
    if let ArtKind::Frame { view, .. } = &mut f.kind {
        view.crs = Some(Crs::Epsg { code: 32633 });
        view.center = [500_000.0, 5_205_000.0];
    }
    let p = project(vec![f, a.clone()]);
    let in_33 = laid(&p, &a);
    assert_eq!(in_33.measure.crs, "EPSG:32633");
    assert!(in_33.measure.convergence_deg < -2.9, "{in_33:?}");
    assert!((in_33.measure.reference_lonlat[0] - 11.0).abs() < 1e-9);
    assert_ne!(in_33.measure.reference_xy, in_32.measure.reference_xy);
    assert_eq!(p.pages[0].items[1], a, "the anchor is never rewritten");
}

/// Turning the arrow's box, or the group it is in, never changes where it
/// points: it is drawn turned by the north less its own rotation (E12 on a
/// 30° box: true north −1.463°, drawn −31.463°).
#[test]
fn turning_the_arrow_keeps_it_pointing_north() {
    let f = frame(Some(UTM32), [500_000.0, 5_205_000.0]);
    let mut a = arrow(&f, NorthMode::True, at(11.0, 47.0));
    let mut turned = rotation(30.0);
    (turned[4], turned[5]) = (400.0, 300.0);
    a.transform = turned;
    let p = project(vec![f.clone(), a.clone()]);
    let l = laid(&p, &a);
    assert!((l.true_north_deg + E12_GAMMA).abs() < TOLERANCE_DEG);
    assert!((l.drawn_deg - (l.true_north_deg - 30.0)).abs() < 1e-9);
    // In a group turned 30°, the same.
    a.transform = [1.0, 0.0, 0.0, 1.0, 0.0, 0.0];
    let mut g = ArtNode::new(
        "Furniture",
        ArtKind::Group {
            children: vec![a.clone()],
            clip: None,
            mask: None,
        },
    );
    g.transform = turned;
    let p = project(vec![f, g]);
    let l = laid(&p, &a);
    assert!((l.drawn_deg - (l.true_north_deg - 30.0)).abs() < 1e-9);
    let page = p.pages[0].id;
    let dl = compile_page(&p, None, page, &PageCompileOptions::default()).unwrap();
    let Some(Item::Group(group)) = dl.root.items.last() else {
        panic!("{:?}", dl.root.items)
    };
    let Some(Item::Group(arrow_group)) = group.items.first() else {
        panic!()
    };
    let Some(Item::Group(inner)) = arrow_group.items.first() else {
        panic!()
    };
    let drawn = f64::from(inner.transform[1]).atan2(f64::from(inner.transform[0]));
    assert!((drawn.to_degrees() - l.drawn_deg).abs() < 1e-4);
}

/// ADR 0015 E12 on E6's frame: a view turned 30° puts grid north at 30°
/// and true north at 28.537° clockwise from page up. The frame node's own
/// rotation adds to the view's once, never twice: 20° on the box and 10° in
/// the view are the same 30°. #895: both turned frames pass validation and
/// compile, and the page draws the arrow at the angle the layout reports.
#[test]
fn a_turned_frame_turns_grid_and_true_north_once() {
    // The page validates and compiles (without map data) and draws the
    // arrow, its last item, turned as `l` says.
    let compiled = |p: &Project, l: &NorthArrowLayout| {
        p.pages[0].validate().unwrap();
        let dl = compile_page(p, None, p.pages[0].id, &PageCompileOptions::default()).unwrap();
        let Some(Item::Group(arrow_group)) = dl.root.items.last() else {
            panic!("{:?}", dl.root.items)
        };
        let Some(Item::Group(inner)) = arrow_group.items.first() else {
            panic!()
        };
        let drawn = f64::from(inner.transform[1]).atan2(f64::from(inner.transform[0]));
        assert!((drawn.to_degrees() - l.drawn_deg).abs() < 1e-4, "{drawn}");
    };
    let mut f = frame(Some(UTM32), [500_000.0, 5_205_000.0]);
    let ArtKind::Frame { view, .. } = &mut f.kind else {
        unreachable!()
    };
    view.rotation_deg = 30.0;
    let a = arrow(&f, NorthMode::True, at(11.0, 47.0));
    let p = project(vec![f.clone(), a.clone()]);
    let l = laid(&p, &a);
    compiled(&p, &l);
    assert_eq!(l.grid_north_deg, 30.0);
    assert!(
        (l.true_north_deg - 28.537).abs() < 1e-3,
        "{}",
        l.true_north_deg
    );
    assert_eq!(l.drawn_deg, l.true_north_deg);
    // A grid-mode arrow on the same frame points 30° from page up.
    let g = arrow(&f, NorthMode::Grid, at(11.0, 47.0));
    let p = project(vec![f.clone(), g.clone()]);
    let l = laid(&p, &g);
    assert_eq!((l.grid_north_deg, l.drawn_deg), (30.0, 30.0));
    compiled(&p, &l);
    let mut split = f.clone();
    let ArtKind::Frame { view, .. } = &mut split.kind else {
        unreachable!()
    };
    view.rotation_deg = 10.0;
    let mut box_turn = rotation(20.0);
    (box_turn[4], box_turn[5]) = (56.0, 56.0);
    split.transform = box_turn;
    let a = arrow(&split, NorthMode::Grid, at(11.0, 47.0));
    let p = project(vec![split, a.clone()]);
    let l = laid(&p, &a);
    compiled(&p, &l);
    assert!(
        (l.grid_north_deg - 30.0).abs() < 1e-9,
        "{}",
        l.grid_north_deg
    );
    assert!((l.drawn_deg - 30.0).abs() < 1e-9);
    assert!((l.true_north_deg - 28.537).abs() < 1e-3);
}

/// A dangling link, a link to another kind, a reference off the globe or
/// at a pole have no direction: the page compiles, warns and draws no
/// arrow.
#[test]
fn an_arrow_that_cannot_be_measured_warns_and_draws_nothing() {
    let utm = frame(Some(UTM32), [500_000.0, 5_205_000.0]);
    let off_globe = frame(Some(Crs::Epsg { code: 8857 }), [3e7, 0.0]);
    let polar = frame(Some(Crs::WGS84), [0.0, 90.0]);
    let elsewhere = frame(None, [0.0, 0.0]);
    let mut rect = ArtNode::new(
        "Box",
        ArtKind::Rect {
            w: 10.0,
            h: 10.0,
            corner: 0.0,
        },
    );
    rect.appearance = Appearance::fill(Paint::solid(Color::BLACK));
    for (target, holds, reference, why) in [
        (
            &elsewhere,
            vec![],
            NorthReference::FrameCentre,
            "not on its page",
        ),
        (
            &rect,
            vec![rect.clone()],
            NorthReference::FrameCentre,
            "not a map frame",
        ),
        (
            &off_globe,
            vec![off_globe.clone()],
            NorthReference::FrameCentre,
            "no place on the globe",
        ),
        (
            &polar,
            vec![polar.clone()],
            NorthReference::FrameCentre,
            "at a pole",
        ),
        (&utm, vec![utm.clone()], at(9.0, 95.0), "cannot be taken"),
    ] {
        let a = arrow(target, NorthMode::True, reference);
        let mut items = holds;
        items.push(a.clone());
        let p = project(items);
        let e = layout(&p, &a, &p.pages[0].items).unwrap().unwrap_err();
        assert!(e.0.contains(why) && e.0.contains("“North”"), "{why}: {e}");
        let page = p.pages[0].id;
        let dl = compile_page(&p, None, page, &PageCompileOptions::default()).unwrap();
        assert!(
            dl.warnings.iter().any(|w| w.contains(why)),
            "{:?}",
            dl.warnings
        );
        assert!(
            !dl.root
                .items
                .iter()
                .any(|i| matches!(i, Item::Group(g) if g.name.as_deref() == Some("North")))
        );
    }
    // Another kind has no layout.
    let p = project(vec![rect.clone()]);
    assert!(layout(&p, &rect, &p.pages[0].items).is_none());
}

/// The compiled arrow: one group under the node's transform holding the
/// needle and its "N", turned about the box's centre by the drawn angle;
/// a split needle is two halves and an outline. No fill, nothing drawn.
#[test]
fn the_compiled_arrow_draws_a_needle_and_its_label_turned_about_its_centre() {
    let f = frame(Some(UTM32), [500_000.0, 5_205_000.0]);
    let a = arrow(&f, NorthMode::True, at(11.0, 47.0));
    let p = project(vec![f.clone(), a.clone()]);
    let page = p.pages[0].id;
    let drawn = laid(&p, &a).drawn_deg;
    let dl = compile_page(&p, None, page, &PageCompileOptions::default()).unwrap();
    let Some(Item::Group(g)) = dl.root.items.last() else {
        panic!("{:?}", dl.root.items)
    };
    assert_eq!(g.name.as_deref(), Some("North"));
    assert_eq!(g.transform, [1.0, 0.0, 0.0, 1.0, 400.0, 300.0]);
    let [Item::Group(inner)] = g.items.as_slice() else {
        panic!("{:?}", g.items)
    };
    let mut expected = rotation(drawn);
    (expected[4], expected[5]) = (20.0, 20.0);
    assert_eq!(inner.transform, expected.map(|v| v as f32));
    let kinds: Vec<&str> = inner
        .items
        .iter()
        .map(|i| match i {
            Item::Path(_) => "path",
            Item::Text(t) if t.text == "N" => "N",
            _ => "other",
        })
        .collect();
    assert_eq!(kinds, ["path", "N"]);
    let Item::Path(needle) = &inner.items[0] else {
        panic!()
    };
    assert_eq!(needle.fill.as_ref().unwrap().color, Color::BLACK);
    // The needle points up its own axis, from the tip above the centre.
    let b = needle.path.bounds().unwrap();
    assert!(b[1] < 0.0 && b[3] > 0.0 && (b[0] + b[2]).abs() < 1e-4);

    let mut split = a.clone();
    if let ArtKind::NorthArrow { style, .. } = &mut split.kind {
        *style = NorthArrowStyle::Split;
    }
    let p2 = project(vec![f.clone(), split]);
    let dl = compile_page(&p2, None, page_of(&p2), &PageCompileOptions::default()).unwrap();
    let Some(Item::Group(g)) = dl.root.items.last() else {
        panic!()
    };
    let [Item::Group(inner)] = g.items.as_slice() else {
        panic!()
    };
    let paths: Vec<_> = inner
        .items
        .iter()
        .filter_map(|i| match i {
            Item::Path(p) => Some(p),
            _ => None,
        })
        .collect();
    assert_eq!(paths.len(), 3);
    assert_eq!(paths[0].fill.as_ref().unwrap().color, Color::BLACK);
    assert_eq!(paths[1].fill.as_ref().unwrap().color, Color::WHITE);
    assert!(paths[2].stroke.is_some() && paths[2].fill.is_none());

    let mut bare = a.clone();
    bare.appearance = Appearance::none();
    let p3 = project(vec![f, bare]);
    let dl = compile_page(&p3, None, page_of(&p3), &PageCompileOptions::default()).unwrap();
    assert!(
        !dl.root
            .items
            .iter()
            .any(|i| matches!(i, Item::Group(g) if g.name.as_deref() == Some("North")))
    );
    assert!(dl.warnings.is_empty(), "{:?}", dl.warnings);
}

/// Grid to true changes only the arrow: every other node's compiled group
/// is the same.
#[test]
fn switching_the_mode_changes_only_the_arrow() {
    let f = frame(Some(UTM32), [500_000.0, 5_205_000.0]);
    let a = arrow(&f, NorthMode::True, at(11.0, 47.0));
    let p = project(vec![f.clone(), a.clone()]);
    let mut grid = a.clone();
    if let ArtKind::NorthArrow { mode, .. } = &mut grid.kind {
        *mode = NorthMode::Grid;
    }
    let q = project(vec![f, grid]);
    let one = compile_page(&p, None, page_of(&p), &PageCompileOptions::default()).unwrap();
    let two = compile_page(&q, None, page_of(&q), &PageCompileOptions::default()).unwrap();
    assert_eq!(one.root.items.len(), two.root.items.len());
    assert_eq!(
        one.root.items[0], two.root.items[0],
        "the frame is the same"
    );
    assert_ne!(one.root.items[1], two.root.items[1], "the arrow turned");
}

fn page_of(p: &Project) -> carto_core::art::PageId {
    p.pages[0].id
}

#[test]
fn angles_normalize_to_a_half_turn_either_way() {
    assert_eq!(normalized(190.0), -170.0);
    assert_eq!(normalized(-180.0), 180.0);
    assert_eq!(normalized(-1.5), -1.5);
    assert_eq!(normalized(720.0), 0.0);
}
