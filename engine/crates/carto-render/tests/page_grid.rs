//! Frame grids (#872) on the renderer, against independent geometry:
//!
//! - a world frame in Equal Earth (EPSG:8857) with a 30° graticule: every
//!   vertex and every chord midpoint of every line lies on the ellipsoidal
//!   Equal Earth projection (Šavrič, Patterson and Jenny 2018, on WGS 84's
//!   authalic latitude, computed here, not by PROJ) mapped through ADR
//!   0015's frame view equation, within 0.05 pt;
//! - a UTM frame with a 1 km grid draws exact two-point lines at k × 1000 m
//!   (0.01 pt), and changing its interval changes that frame only: the
//!   other frame's group is equal and its pixels byte-identical, and this
//!   frame's map is the same group;
//! - Web Mercator's polar parallels are reported as untransformable, and an
//!   Equal Earth centred on 150° E splits its parallels at the
//!   antimeridian instead of drawing a chord across the map.
//!
//! Grids draw without map data, so these need no database except the
//! map-equality check, which uses a small synthetic layer in an in-memory
//! database (owner decision D-3) and passes, with a note, when DuckDB's
//! spatial extension cannot be loaded.

use carto_core::art::frame_grid::FrameGrid;
use carto_core::art::{
    ArtKind, ArtNode, FrameView, GridInterval, GridKind, Page, PageId, Stroke, frame,
};
use carto_core::display_list::{DisplayList, Group, Item, PathCmd};
use carto_core::{Color, Crs, Layer, Project, VectorSource, VectorStyle};
use carto_render::page::grid::{GridAxis, GridLine, frame_grid_lines};
use carto_render::page::{PageCompileOptions, compile_page, output_size};
use carto_testkit::tolerance::{self, Geometry};

// WGS 84 and Equal Earth's polynomial (Šavrič et al. 2018).
const A: f64 = 6_378_137.0;
const F: f64 = 1.0 / 298.257_223_563;
const A1: f64 = 1.340_264;
const A2: f64 = -0.081_106;
const A3: f64 = 0.000_893;
const A4: f64 = 0.003_796;

/// The authalic `q` of `sin φ` on WGS 84.
fn q(sin_phi: f64) -> f64 {
    let e2 = F * (2.0 - F);
    let e = e2.sqrt();
    let es = e * sin_phi;
    (1.0 - e2) * (sin_phi / (1.0 - es * es) - (1.0 / (2.0 * e)) * ((1.0 - es) / (1.0 + es)).ln())
}

/// `R_q = a √(q_p / 2)`, the authalic radius.
fn rq() -> f64 {
    A * (q(1.0) / 2.0).sqrt()
}

/// θ of latitude φ: `asin(√3/2 sin β)`, β the authalic latitude.
fn theta(lat: f64) -> f64 {
    let beta = (q(lat.to_radians().sin()) / q(1.0)).clamp(-1.0, 1.0).asin();
    ((3f64).sqrt() / 2.0 * beta.sin()).asin()
}

fn ee_x(lon: f64, t: f64) -> f64 {
    let t2 = t * t;
    let t6 = t2 * t2 * t2;
    rq() * 2.0 * (3f64).sqrt() * lon.to_radians() * t.cos()
        / (3.0 * (A1 + 3.0 * A2 * t2 + t6 * (7.0 * A3 + 9.0 * A4 * t2)))
}

fn ee_y(t: f64) -> f64 {
    let t2 = t * t;
    let t6 = t2 * t2 * t2;
    rq() * t * (A1 + A2 * t2 + t6 * (A3 + A4 * t2))
}

/// θ whose `ee_y` is `y`, by bisection (`ee_y` increases with θ).
fn theta_of_y(y: f64) -> f64 {
    let max = theta(90.0);
    let (mut lo, mut hi) = (-max, max);
    for _ in 0..200 {
        let mid = (lo + hi) / 2.0;
        if ee_y(mid) < y {
            lo = mid;
        } else {
            hi = mid;
        }
    }
    (lo + hi) / 2.0
}

/// ADR 0015's frame view equation.
struct Frame {
    w: f64,
    h: f64,
    c: [f64; 2],
    m: f64,
}

impl Frame {
    fn of(view: &FrameView, w: f64, h: f64) -> Frame {
        let (c, _) = frame::resolve(view, w, h, None);
        Frame {
            w,
            h,
            c,
            m: frame::resolved_units_per_point(view, w, h, None),
        }
    }

    fn local(&self, [x, y]: [f64; 2]) -> [f64; 2] {
        [
            self.w / 2.0 + (x - self.c[0]) / self.m,
            self.h / 2.0 - (y - self.c[1]) / self.m,
        ]
    }

    fn crs_y(&self, v: f64) -> f64 {
        self.c[1] + (self.h / 2.0 - v) * self.m
    }
}

fn frame_node(name: &str, w: f64, h: f64, view: FrameView) -> ArtNode {
    let mut node = ArtNode::new(
        name,
        ArtKind::Frame {
            w,
            h,
            view,
            clip: true,
        },
    );
    node.appearance =
        carto_core::art::Appearance::none().with_stroke(Some(Stroke::solid(Color::BLACK, 0.5)));
    node
}

fn graticule(deg: f64) -> FrameGrid {
    FrameGrid::graticule(GridInterval::Value(deg))
}

/// A page holding `nodes`, in a project drawn in `crs`.
fn page(crs: Crs, nodes: Vec<ArtNode>) -> (Project, PageId) {
    let mut project = Project::new("Grids");
    project.crs = crs;
    let mut page = Page::new("A2", [1684.0, 1191.0]);
    let mut y = 20.0;
    for mut node in nodes {
        node.transform[4] = 20.0;
        node.transform[5] = y;
        y += node.local_bounds()[3] + 20.0;
        page.items.push(node);
    }
    let id = page.id;
    project.pages.push(page);
    (project, id)
}

fn frames(dl: &DisplayList) -> Vec<&Group> {
    dl.root
        .items
        .iter()
        .map(|i| match i {
            Item::Group(g) => g,
            other => panic!("not a group: {other:?}"),
        })
        .collect()
}

/// The frame's grid group, if it has one.
fn grids(frame: &Group) -> Option<&Group> {
    frame.items.iter().find_map(|i| match i {
        Item::Group(g) if g.name.as_deref() == Some("grids") => Some(g),
        _ => None,
    })
}

/// Every point of a group's paths, in order.
fn path_points(g: &Group) -> Vec<[f32; 2]> {
    let mut out = Vec::new();
    for item in &g.items {
        match item {
            Item::Path(p) => {
                for cmd in &p.path.commands {
                    match cmd {
                        PathCmd::MoveTo(p) | PathCmd::LineTo(p) => out.push(*p),
                        other => panic!("a grid draws polylines, not {other:?}"),
                    }
                }
            }
            Item::Group(child) => out.extend(path_points(child)),
            _ => {}
        }
    }
    out
}

fn line(lines: &[GridLine], axis: GridAxis, value: f64) -> &GridLine {
    lines
        .iter()
        .find(|l| l.axis == axis && (l.value - value).abs() < 1e-9)
        .unwrap_or_else(|| panic!("no {axis:?} {value}"))
}

/// The Equal Earth world, `[x0, y0, x1, y1]` in EPSG:8857 metres.
fn equal_earth_world() -> [f64; 4] {
    let x = ee_x(180.0, 0.0);
    let y = ee_y(theta(90.0));
    [-x, -y, x, y]
}

/// #872's acceptance: a 30° graticule on an Equal Earth world frame
/// matches the analytic (ellipsoidal) projection within 0.05 pt, at every
/// vertex and every chord midpoint, and is what the page draws.
#[test]
fn equal_earth_graticule_matches_the_analytic_projection() {
    let (w, h) = (1500.0, 760.0);
    let view = FrameView {
        fit_extent: Some(equal_earth_world()),
        crs: Some(Crs::Epsg { code: 8857 }),
        grids: vec![graticule(30.0)],
        ..FrameView::fixed([0.0, 0.0], 1.0)
    };
    let f = Frame::of(&view, w, h);
    let drawn = frame_grid_lines(&view, w, h, &Crs::WGS84);
    let [grid] = drawn.grids.as_slice() else {
        panic!("{:?}", drawn.grids)
    };
    assert!(grid.warnings.is_empty(), "{:?}", grid.warnings);
    assert!(drawn.report.is_empty(), "{:?}", drawn.report);
    assert_eq!(grid.interval, Some(30.0));
    assert_eq!(grid.unit, "degree");
    // 13 meridians (both ±180 edges) and 7 parallels (the poles are lines).
    assert_eq!(grid.lines.len(), 20, "{:?}", grid.lines.len());
    assert_eq!(grid.line_count, 20);

    let (mut expected, mut actual) = (Vec::new(), Vec::new());
    let mut check = |want: [f64; 2], got: [f64; 2]| {
        expected.push(want);
        actual.push(got);
    };
    let mut vertices = 0;
    for k in -6..=6 {
        let lon = f64::from(k) * 30.0;
        let l = line(&grid.lines, GridAxis::Meridian, lon);
        assert_eq!(l.parts.len(), 1, "meridian {lon}");
        let part = &l.parts[0];
        // Its ends are the poles, exactly.
        let pole = |lat: f64| f.local([ee_x(lon, theta(lat)), ee_y(theta(lat))]);
        check(pole(-90.0), part[0]);
        check(pole(90.0), *part.last().unwrap());
        let on_curve = |p: [f64; 2]| {
            let t = theta_of_y(f.crs_y(p[1]));
            [f.local([ee_x(lon, t), 0.0])[0], p[1]]
        };
        for p in part {
            check(on_curve(*p), *p);
        }
        for pair in part.windows(2) {
            let mid = [
                (pair[0][0] + pair[1][0]) / 2.0,
                (pair[0][1] + pair[1][1]) / 2.0,
            ];
            check(on_curve(mid), mid);
        }
        vertices += part.len();
    }
    for k in -3..=3 {
        let lat = f64::from(k) * 30.0;
        let l = line(&grid.lines, GridAxis::Parallel, lat);
        assert_eq!(l.parts.len(), 1, "parallel {lat}");
        let part = &l.parts[0];
        let t = theta(lat);
        let end = |lon: f64| f.local([ee_x(lon, t), ee_y(t)]);
        check(end(-180.0), part[0]);
        check(end(180.0), *part.last().unwrap());
        // A parallel is straight in Equal Earth: every point at y(φ).
        let v = f.local([0.0, ee_y(t)])[1];
        for p in part {
            check([p[0], v], *p);
        }
        for pair in part.windows(2) {
            let mid = [
                (pair[0][0] + pair[1][0]) / 2.0,
                (pair[0][1] + pair[1][1]) / 2.0,
            ];
            check([mid[0], v], mid);
        }
        vertices += part.len();
    }
    tolerance::points(&expected, &actual, Geometry::Derived)
        .assert("Equal Earth 30° graticule against the ellipsoidal projection");
    assert!(vertices > 20 * 4, "densified: {vertices} vertices");

    // The page draws exactly these lines, over the map and under the
    // neatline, clipped to the frame's box.
    let (project, id) = page(Crs::WGS84, vec![frame_node("World", w, h, view)]);
    let dl = compile_page(&project, None, id, &PageCompileOptions::default()).unwrap();
    assert!(dl.warnings.is_empty(), "{:?}", dl.warnings);
    let world = frames(&dl)[0];
    let group = grids(world).expect("the grid group");
    let clip = group.clip.as_ref().expect("clipped to the box");
    assert_eq!(
        clip.commands[2],
        PathCmd::LineTo([w as f32, h as f32]),
        "{clip:?}"
    );
    assert!(
        matches!(world.items.last(), Some(Item::Path(p)) if p.stroke.is_some()),
        "the neatline is drawn last"
    );
    let drawn_points: Vec<[f32; 2]> = grid
        .lines
        .iter()
        .flat_map(|l| l.parts.iter().flatten())
        .map(|p| p.map(|v| v as f32))
        .collect();
    assert_eq!(path_points(group), drawn_points);
}

/// A UTM frame's 1 km grid: straight two-point lines at the exact metre
/// values, through the frame view equation within 0.01 pt.
#[test]
fn a_utm_grid_draws_two_point_lines_at_exact_metres() {
    let (w, h) = (400.0, 300.0);
    let view = FrameView {
        fit_extent: Some([600_000.0, 5_200_000.0, 610_000.0, 5_210_000.0]),
        grids: vec![FrameGrid::projected(None, GridInterval::Value(1000.0))],
        ..FrameView::fixed([0.0, 0.0], 1.0)
    };
    let utm = Crs::Epsg { code: 32632 };
    let f = Frame::of(&view, w, h);
    let drawn = frame_grid_lines(&view, w, h, &utm);
    let grid = &drawn.grids[0];
    assert!(grid.warnings.is_empty() && drawn.report.is_empty());
    assert_eq!(grid.unit, "metre");
    let [x0, y0, x1, y1] = frame::extent(&view, w, h, None);
    let (mut expected, mut actual) = (Vec::new(), Vec::new());
    let mut eastings = 0;
    let mut northings = 0;
    for l in &grid.lines {
        assert_eq!(l.parts.len(), 1);
        let part = &l.parts[0];
        assert_eq!(part.len(), 2, "{l:?}");
        assert_eq!(l.value % 1000.0, 0.0, "{l:?}");
        let (a, b) = match l.axis {
            GridAxis::Easting => {
                eastings += 1;
                ([l.value, y1], [l.value, y0])
            }
            GridAxis::Northing => {
                northings += 1;
                ([x0, l.value], [x1, l.value])
            }
            other => panic!("{other:?}"),
        };
        expected.extend([f.local(a), f.local(b)]);
        actual.extend(part.iter().copied());
    }
    tolerance::points(&expected, &actual, Geometry::Analytic)
        .assert("1 km UTM grid at its metre values");
    // The fit widens x to the 4:3 box: 598 333–611 667 m holds 13 eastings;
    // 5 200 000–5 210 000 holds 11 northings, the outer two on the box.
    assert_eq!((eastings, northings), (13, 11));
    assert_eq!(grid.line_count, 24);
    let auto = FrameView {
        grids: vec![FrameGrid::projected(None, GridInterval::Auto)],
        ..view.clone()
    };
    assert_eq!(
        frame_grid_lines(&auto, w, h, &utm).grids[0].interval,
        Some(2000.0)
    );
}

fn pixels(group: &Group, page: &Page) -> Vec<u8> {
    let dl = DisplayList {
        root: Group {
            items: vec![Item::Group(group.clone())],
            ..Group::default()
        },
        warnings: Vec::new(),
    };
    let [w, h] = output_size(page, false);
    let scale = 150.0 / 72.0;
    let size = ((w * scale).round() as u32, (h * scale).round() as u32);
    let mut rgba = Vec::new();
    carto_render::render_tiled(
        &dl,
        scale,
        size,
        Some(Color::WHITE),
        carto_render::DEFAULT_TILE,
        &mut |strip| {
            rgba.extend_from_slice(&strip.rgba);
            Ok(true)
        },
    )
    .unwrap();
    rgba
}

const LAKE: &str = r#"{"type":"FeatureCollection","features":[
  {"type":"Feature","properties":{"name":"Lake"},"geometry":{"type":"Polygon","coordinates":[
    [[8.32,46.93],[8.40,46.94],[8.41,46.99],[8.33,46.995],[8.32,46.93]]]}}
]}"#;

/// Changing one frame's grid interval changes that frame's grids only: the
/// other frame's group is equal and its pixels byte-identical, and this
/// frame's map is the same group.
#[test]
fn changing_a_grid_interval_changes_only_its_frame() {
    let test = "changing_a_grid_interval_changes_only_its_frame";
    let db = match carto_data::Database::open_in_memory() {
        Ok(db) => db,
        Err(e) => {
            eprintln!("skipped {test}: spatial extension unavailable ({e})");
            return;
        }
    };
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("lake.geojson");
    std::fs::write(&file, LAKE).unwrap();
    db.import_vector(&file, "lake").unwrap();
    let utm = Crs::Epsg { code: 32632 };
    let fit = |grids| FrameView {
        fit_extent: Some([400_000.0, 5_190_000.0, 420_000.0, 5_210_000.0]),
        grids,
        ..FrameView::fixed([0.0, 0.0], 1.0)
    };
    let main = frame_node(
        "Main",
        400.0,
        300.0,
        fit(vec![FrameGrid::projected(
            None,
            GridInterval::Value(1000.0),
        )]),
    );
    let other = frame_node("Other", 300.0, 300.0, fit(vec![graticule(0.05)]));
    let (mut project, id) = page(utm, vec![main, other]);
    project.layers.push(Layer::vector(
        "lake",
        VectorSource::Table {
            table: "lake".into(),
            geometry_column: "geom".into(),
            crs: Crs::WGS84,
            derived: None,
        },
        VectorStyle::default_polygon(),
    ));
    let compile =
        |p: &Project| compile_page(p, Some(&db), id, &PageCompileOptions::default()).unwrap();
    let before = compile(&project);
    assert!(before.warnings.is_empty(), "{:?}", before.warnings);
    let a4 = project.page(id).unwrap().clone();
    let [main_before, other_before] = frames(&before)[..] else {
        panic!()
    };
    let other_pixels = pixels(other_before, &a4);
    let ArtKind::Frame { view, .. } = &mut project.pages[0].items[0].kind else {
        panic!()
    };
    view.grids[0].interval = GridInterval::Value(2000.0);
    let after = compile(&project);
    let [main_after, other_after] = frames(&after)[..] else {
        panic!()
    };
    assert_eq!(other_after, other_before, "the other frame is untouched");
    assert_eq!(pixels(other_after, &a4), other_pixels);
    assert_eq!(
        main_after.items[0], main_before.items[0],
        "the main frame's map is the same group"
    );
    assert!(matches!(&main_after.items[0], Item::Group(map) if !map.items.is_empty()));
    assert_ne!(grids(main_after), grids(main_before));
    assert!(
        path_points(grids(main_after).unwrap()).len()
            < path_points(grids(main_before).unwrap()).len()
    );
}

/// Web Mercator cannot show the poles: its 90° parallels are reported,
/// and warned about by name, not dropped silently; meridians stop short of
/// the pole without a report.
#[test]
fn web_mercator_reports_its_polar_parallels() {
    let (w, h) = (500.0, 500.0);
    let r = 20_037_508.342_789_244;
    let view = FrameView {
        fit_extent: Some([-r, -r, r, r]),
        crs: Some(Crs::WEB_MERCATOR),
        grids: vec![graticule(30.0)],
        ..FrameView::fixed([0.0, 0.0], 1.0)
    };
    let drawn = frame_grid_lines(&view, w, h, &Crs::WGS84);
    let mut report: Vec<(GridAxis, f64, f64, f64)> = drawn
        .report
        .iter()
        .map(|u| (u.axis, u.value, u.from, u.to))
        .collect();
    report.sort_by(|a, b| a.1.total_cmp(&b.1));
    assert_eq!(
        report,
        [
            (GridAxis::Parallel, -90.0, -180.0, 180.0),
            (GridAxis::Parallel, 90.0, -180.0, 180.0)
        ]
    );
    let grid = &drawn.grids[0];
    assert_eq!(grid.untransformable.len(), 2);
    // 13 meridians and the 5 parallels Mercator shows.
    assert_eq!(grid.lines.len(), 18);
    let (project, id) = page(Crs::WGS84, vec![frame_node("Mercator", w, h, view)]);
    let dl = compile_page(&project, None, id, &PageCompileOptions::default()).unwrap();
    assert_eq!(dl.warnings.len(), 2, "{:?}", dl.warnings);
    assert!(
        dl.warnings.iter().any(|w| w
            == "map frame “Mercator”: grid 1: the parallel 90° N from 180° W to 180° E does \
                not project into EPSG:3857; that part is not drawn"),
        "{:?}",
        dl.warnings
    );
}

/// An Equal Earth centred on 150° E cuts the world at 30° W: each parallel
/// is two parts split there, never a chord across the map, and each meridian
/// one part from pole to pole.
#[test]
fn a_parallel_splits_at_the_antimeridian() {
    let (w, h) = (1000.0, 500.0);
    let view = FrameView {
        fit_extent: Some(equal_earth_world()),
        crs: Some(Crs::Proj {
            definition: "+proj=eqearth +lon_0=150 +datum=WGS84 +units=m +no_defs".into(),
        }),
        grids: vec![graticule(30.0)],
        ..FrameView::fixed([0.0, 0.0], 1.0)
    };
    let drawn = frame_grid_lines(&view, w, h, &Crs::WGS84);
    assert!(drawn.report.is_empty(), "{:?}", drawn.report);
    let grid = &drawn.grids[0];
    assert!(grid.warnings.is_empty(), "{:?}", grid.warnings);
    for l in &grid.lines {
        let longest = l
            .parts
            .iter()
            .flat_map(|p| p.windows(2))
            .map(|s| (s[0][0] - s[1][0]).hypot(s[0][1] - s[1][1]))
            .fold(0.0, f64::max);
        assert!(
            longest < w / 4.0,
            "{:?} {} has a {longest} pt chord",
            l.axis,
            l.value
        );
        match l.axis {
            // The poles are lines here; the antimeridian splits them too.
            GridAxis::Parallel => assert_eq!(l.parts.len(), 2, "{l:?}"),
            GridAxis::Meridian => assert_eq!(l.parts.len(), 1, "{l:?}"),
            other => panic!("{other:?}"),
        }
    }
    // A projected grid in a geographic frame warns and draws nothing.
    let geographic = FrameView {
        crs: Some(Crs::WGS84),
        fit_extent: Some([-10.0, 40.0, 10.0, 50.0]),
        grids: vec![FrameGrid {
            kind: GridKind::Projected { crs: None },
            ..FrameGrid::projected(None, GridInterval::Auto)
        }],
        ..FrameView::fixed([0.0, 0.0], 1.0)
    };
    let drawn = frame_grid_lines(&geographic, w, h, &Crs::WGS84);
    assert!(drawn.items.is_empty());
    assert_eq!(drawn.grids[0].interval, None);
    assert!(
        drawn.grids[0].warnings[0].contains("geographic"),
        "{:?}",
        drawn.grids
    );
}

/// #881. The same intersections set the editable SVG strings and the
/// inspector's counts; a rotated crowded frame suppresses colliding labels.
#[test]
fn edge_labels_land_on_the_utm_edges_in_svg_and_suppress_collisions() {
    use carto_core::art::{
        FontSpec,
        frame_grid::{GridLabelFormat, GridLabels, GridSide},
    };
    use carto_render::page::grid::frame_grid_label_counts_with_assets;

    let mut grid = FrameGrid::projected(None, GridInterval::Value(2000.0));
    grid.labels = Some(GridLabels {
        sides: [
            GridSide::Top,
            GridSide::Right,
            GridSide::Bottom,
            GridSide::Left,
        ]
        .into_iter()
        .collect(),
        format: GridLabelFormat::Metres,
        precision: 0,
        inside: false,
        offset_pt: 2.0,
        font: FontSpec::new("Helvetica", 8.0),
        color: Color::BLACK,
    });
    let view = FrameView {
        fit_extent: Some([600_000.0, 5_200_000.0, 610_000.0, 5_210_000.0]),
        grids: vec![grid],
        ..FrameView::fixed([0.0, 0.0], 1.0)
    };
    let frame = frame_node("UTM", 400.0, 300.0, view);
    let id = frame.id;
    let (mut project, page_id) = page(Crs::Epsg { code: 32632 }, vec![frame]);
    let mut scene = carto_render::SceneOptions::default();
    for (asset, color) in [
        ("tint.png", Color::BLACK),
        ("clear.png", Color::TRANSPARENT),
    ] {
        let png =
            carto_render::raster::render_png(&DisplayList::default(), 2, 2, Some(color)).unwrap();
        scene.assets.insert(asset, png).unwrap();
    }
    let counts = |p: &Project| {
        let ArtKind::Frame { w, h, view, .. } = &p.art(id).unwrap().kind else {
            unreachable!()
        };
        frame_grid_label_counts_with_assets(
            p,
            id,
            &frame_grid_lines(view, *w, *h, &p.crs),
            &scene.assets,
        )[0]
    };
    let labels = |p: &Project| {
        let dl = carto_render::page::compile_page_with(
            p,
            None,
            page_id,
            &PageCompileOptions::default(),
            &scene,
        )
        .unwrap();
        let svg = carto_render::svg::write_svg_page(
            &dl,
            [1684.0, 1191.0],
            Some(Color::WHITE),
            &carto_render::SvgOptions::default(),
        )
        .unwrap()
        .svg;
        let doc = roxmltree::Document::parse(&svg).unwrap();
        let g = doc
            .descendants()
            .find(|n| n.has_tag_name("g") && n.attribute("data-name") == Some("grid-labels"))
            .expect("labels' SVG group");
        assert!(g.attribute("clip-path").is_none());
        g.descendants()
            .filter(|n| n.has_tag_name("text"))
            .map(|n| {
                let value = n
                    .descendants()
                    .filter(|s| s.is_text())
                    .filter_map(|s| s.text())
                    .collect::<String>();
                let x = n.attribute("x").unwrap().parse::<f64>().unwrap();
                let y = n.attribute("y").unwrap().parse::<f64>().unwrap();
                (value, x, y)
            })
            .collect::<Vec<_>>()
    };
    let actual = labels(&project);
    let (placed, _) = counts(&project);
    assert_eq!(placed, actual.len());
    // [20,20]-[420,320] on the page. The horizontal line y=5206000
    // crosses the left and right edges. x=604000 crosses top and bottom.
    let east = actual
        .iter()
        .filter(|(s, _, _)| s == "604000 m")
        .collect::<Vec<_>>();
    assert_eq!(east.len(), 2, "{actual:?}");
    assert!(east.iter().any(|e| e.2 < 20.0) && east.iter().any(|e| e.2 > 320.0));
    let north = actual
        .iter()
        .filter(|(s, _, _)| s == "5206000 m")
        .collect::<Vec<_>>();
    assert_eq!(north.len(), 2, "{actual:?}");
    assert!(north.iter().any(|e| e.1 < 20.0) && north.iter().any(|e| e.1 > 420.0));

    // A thin, unfilled border surrounds the map and every label. Only its
    // drawn edge can collide after the border is moved onto a label.
    let mut border = ArtNode::new(
        "Neatline",
        ArtKind::Rect {
            w: 800.0,
            h: 600.0,
            corner: 6.0,
        },
    );
    border.transform[4] = -120.0;
    border.transform[5] = -100.0;
    border.appearance = carto_core::art::Appearance::none()
        .with_stroke(Some(carto_core::art::Stroke::solid(Color::BLACK, 1.0)));
    let border_id = border.id;
    project.page_mut(page_id).unwrap().items.push(border);
    assert_eq!(labels(&project), actual);
    let bottom = east.iter().find(|e| e.2 > 320.0).unwrap().2;
    project.art_mut(border_id).unwrap().transform[5] = bottom - 600.0 - 2.0;
    assert!(counts(&project).0 < placed);
    assert_eq!(
        labels(&project)
            .iter()
            .filter(|(s, _, _)| s == "604000 m")
            .count(),
        1
    );
    project.art_mut(border_id).unwrap().visible = false;

    // A visible rectangle covers the bottom edge label, leaving its
    // counterpart at the top. Hiding it restores the same placement.
    let mut obstruction = ArtNode::new(
        "Footer",
        ArtKind::Rect {
            w: 400.0,
            h: 25.0,
            corner: 0.0,
        },
    );
    obstruction.transform[4] = 20.0;
    obstruction.transform[5] = 320.0;
    obstruction.appearance =
        carto_core::art::Appearance::fill(carto_core::art::Paint::solid(Color::BLACK));
    let obstruction_id = obstruction.id;
    project.page_mut(page_id).unwrap().items.push(obstruction);
    assert!(counts(&project).0 < placed);
    assert_eq!(
        labels(&project)
            .iter()
            .filter(|(s, _, _)| s == "604000 m")
            .count(),
        1
    );
    // The inspector and the emitted labels agree for the actual package paint.
    for (asset, blocks_labels) in [("tint.png", true), ("clear.png", false)] {
        let paint = serde_json::from_value(serde_json::json!({"type":"pattern","asset":asset,
            "scale":0.5,"origin_pt":[0,0],"rotation_deg":15}))
        .unwrap();
        project.art_mut(obstruction_id).unwrap().appearance =
            carto_core::art::Appearance::fill(paint);
        assert_eq!(counts(&project).0 < placed, blocks_labels);
        assert_eq!(counts(&project).0, labels(&project).len());
    }
    project.art_mut(obstruction_id).unwrap().visible = false;
    assert_eq!(counts(&project).0, placed);

    let ArtKind::Frame { view, .. } = &mut project.art_mut(id).unwrap().kind else {
        unreachable!()
    };
    view.rotation_deg = 30.0;
    view.grids[0].interval = GridInterval::Value(250.0);
    let (visible, suppressed) = counts(&project);
    assert!(visible > 0 && suppressed > 0);
    assert_eq!(visible, labels(&project).len());
}
