//! #895: a map frame turned in its box, against ADR 0015 (§Rotation, E6).
//! The frame's layers are drawn in one group under `T(w/2, h/2) · Rθ ·
//! T(−vw/2, −vh/2)` over a viewport that covers the turned box (rasters and
//! terrain turned as pixels, never rebuilt), labels are placed in the box:
//! point labels upright with no path, line labels along the turned line,
//! and an override's angle drawn as the page angle it is; 390° draws
//! exactly as 30°, and 0° exactly as an unturned frame always has (the
//! `page-a4-frame-150dpi` golden of `page_frame.rs` is unchanged). A box
//! turned on the page turns its straight labels back, so they stay upright
//! there.
//!
//! The data is synthetic (owner decision D-3): a lake, a straight river and
//! a town around 11° E 47° N, ADR 0015's worked-example centre, in an
//! in-memory database drawn in EPSG:32632, and the synthetic gradient
//! GeoTIFF. A test passes, with a note, when DuckDB's spatial extension
//! cannot be loaded.

use carto_core::art::transform::rotation;
use carto_core::art::{
    Appearance, ArtKind, ArtNode, FrameView, PT_PER_MM, Page, PageId, PageSize, Paint, Stroke,
};
use carto_core::display_list::{DisplayList, Group, Item, TextItem};
use carto_core::{Color, Crs, LabelOverride, Layer, LayerKind, Project, VectorSource, VectorStyle};
use carto_data::Database;
use carto_render::page::frame::{frame_turn, frame_viewport};
use carto_render::page::{PageCompileOptions, compile_page};
use carto_render::{SceneOptions, TURNED_MAP_GROUP, build_scene_with};

/// ADR 0015's frame centre, 11° E 47° N in EPSG:32632.
const CENTER: [f64; 2] = [652_049.037, 5_207_105.327];
const W: f64 = 288.0;
const H: f64 = 216.0;

const LAKE: &str = r#"{"type":"FeatureCollection","features":[
  {"type":"Feature","properties":{"name":"Lake"},"geometry":{"type":"Polygon","coordinates":[
    [[10.994,46.996],[11.006,46.997],[11.007,47.004],[10.996,47.005],[10.994,46.996]]]}}
]}"#;

/// A straight river south of the lake, about 2 km long: its label's
/// tangent is the line's direction.
const RIVER: &str = r#"{"type":"FeatureCollection","features":[
  {"type":"Feature","properties":{"name":"Riverside Water"},"geometry":{"type":"LineString","coordinates":
    [[10.986,46.9925],[11.012,46.9945]]}}
]}"#;

const TOWNS: &str = r#"{"type":"FeatureCollection","features":[
  {"type":"Feature","properties":{"name":"Alpha"},"geometry":{"type":"Point","coordinates":[11.009,47.0065]}}
]}"#;

const TOWN_STYLE: &str = r##"{"rules": [{"name": "town", "symbol": {"layers": [
  {"type": "marker", "shape": "circle", "size": 5, "fill": "#e53935"},
  {"type": "label", "text": {"sql": "name"}, "size": 10, "color": "#1a237e",
   "font": {"family": "Helvetica"}, "placement": {"type": "point"}}]}}]}"##;

const RIVER_STYLE: &str = r##"{"rules": [{"name": "river", "symbol": {"layers": [
  {"type": "stroke", "color": "#4a90c2", "width": 1.5},
  {"type": "label", "text": {"sql": "name"}, "size": 9, "color": "#0d47a1",
   "font": {"family": "Helvetica"}, "placement": {"type": "line"}}]}}]}"##;

const LAKE_STYLE: &str = r##"{"rules": [{"name": "lake", "symbol": {"layers": [
  {"type": "fill", "color": "#b3d9f2"},
  {"type": "stroke", "color": "#4a90c2", "width": 0.75}]}}]}"##;

fn database(test: &str) -> Option<Database> {
    let db = match Database::open_in_memory() {
        Ok(db) => db,
        Err(e) => {
            eprintln!("skipped {test}: spatial extension unavailable ({e})");
            return None;
        }
    };
    let dir = tempfile::tempdir().unwrap();
    for (table, geojson) in [("lake", LAKE), ("river", RIVER), ("towns", TOWNS)] {
        let path = dir.path().join(format!("{table}.geojson"));
        std::fs::write(&path, geojson).unwrap();
        db.import_vector(&path, table).unwrap();
    }
    Some(db)
}

fn layer(table: &str, style: &str) -> Layer {
    let source = VectorSource::Table {
        table: table.into(),
        geometry_column: "geom".into(),
        crs: Crs::WGS84,
        derived: None,
    };
    Layer::vector(table, source, VectorStyle::from_json(style).unwrap())
}

/// ADR 0015's frame (288 × 216 pt at (20 mm, 20 mm), 1:25 000) with its
/// view turned `deg` and its box turned `box_deg` on the page.
fn frame(deg: f64, box_deg: f64) -> ArtNode {
    let mut node = ArtNode::new(
        "Map",
        ArtKind::Frame {
            w: W,
            h: H,
            view: FrameView {
                rotation_deg: deg,
                ..FrameView::fixed(CENTER, 25_000.0)
            },
            clip: true,
        },
    );
    node.transform = rotation(box_deg);
    (node.transform[4], node.transform[5]) = (20.0 * PT_PER_MM, 20.0 * PT_PER_MM);
    node.appearance = Appearance::fill(Paint::solid(Color::rgb(0xf7, 0xf4, 0xec)))
        .with_stroke(Some(Stroke::solid(Color::BLACK, 0.75)));
    node
}

/// An A4 page in EPSG:32632 holding `frame`.
fn project(frame: ArtNode) -> (Project, PageId) {
    let mut project = Project::new("Turned");
    project.crs = Crs::Epsg { code: 32632 };
    project.layers = vec![
        layer("lake", LAKE_STYLE),
        layer("river", RIVER_STYLE),
        layer("towns", TOWN_STYLE),
    ];
    let mut page = Page::new("A4", PageSize::A4.size_pt(false));
    page.items.push(frame);
    let id = page.id;
    project.pages.push(page);
    (project, id)
}

fn compiled(db: &Database, project: &Project, page: PageId) -> DisplayList {
    project.pages[0].validate().unwrap();
    compile_page(project, Some(db), page, &PageCompileOptions::default()).unwrap()
}

/// The frame's group, the page's only item.
fn frame_group(dl: &DisplayList) -> &Group {
    match dl.root.items.as_slice() {
        [Item::Group(g)] => g,
        other => panic!("{other:?}"),
    }
}

/// The frame's `"map"` group.
fn map_of(dl: &DisplayList) -> &Group {
    frame_group(dl)
        .items
        .iter()
        .find_map(|i| match i {
            Item::Group(g) if g.name.as_deref() == Some("map") => Some(g),
            _ => None,
        })
        .expect("a map group")
}

fn texts(g: &Group) -> Vec<&TextItem> {
    let mut out = Vec::new();
    for item in &g.items {
        match item {
            Item::Group(child) => out.extend(texts(child)),
            Item::Text(t) => out.push(t),
            _ => {}
        }
    }
    out
}

fn text<'a>(dl: &'a DisplayList, starts: &str) -> &'a TextItem {
    texts(map_of(dl))
        .into_iter()
        .find(|t| t.text.starts_with(starts))
        .unwrap_or_else(|| panic!("no label {starts:?}"))
}

/// The direction of a text's path, first point to last, in degrees
/// clockwise from the x axis (y down).
fn path_deg(t: &TextItem) -> f64 {
    let points: Vec<[f32; 2]> = t
        .path
        .as_ref()
        .expect("a path")
        .commands
        .iter()
        .filter_map(|c| match c {
            carto_core::display_list::PathCmd::MoveTo(p)
            | carto_core::display_list::PathCmd::LineTo(p) => Some(*p),
            _ => None,
        })
        .collect();
    let (a, b) = (points[0], points[points.len() - 1]);
    f64::from(b[1] - a[1])
        .atan2(f64::from(b[0] - a[0]))
        .to_degrees()
}

/// `deg` in (−180, 180].
fn wrapped(deg: f64) -> f64 {
    let d = deg.rem_euclid(360.0);
    if d > 180.0 { d - 360.0 } else { d }
}

/// 30°, 90° and 390° frames draw their layers in one turned group: its
/// transform is `frame_turn`, its items exactly the unturned scene built for
/// the covering viewport (so every layer, rasters and terrain included, is
/// turned as drawn, never rebuilt), the labels beside it in the box, the
/// whole clipped to the box. 390° gives 30°'s display list; 0° and 360°
/// draw no turned group, exactly alike.
#[test]
fn a_turned_frame_draws_its_unturned_scene_under_one_turn() {
    let Some(db) = database("a_turned_frame_draws_its_unturned_scene_under_one_turn") else {
        return;
    };
    let mut lists = Vec::new();
    // One project, its frame's view turned in place, so every layer id
    // is the same in each list.
    let (base, page) = project(frame(0.0, 0.0));
    for deg in [0.0, 30.0, 90.0, 390.0, 360.0] {
        let mut p = base.clone();
        let ArtKind::Frame { view, .. } = &mut p.pages[0].items[0].kind else {
            unreachable!()
        };
        view.rotation_deg = deg;
        let dl = compiled(&db, &p, page);
        let map = map_of(&dl);
        assert_eq!(map.transform, [1.0, 0.0, 0.0, 1.0, 0.0, 0.0]);
        assert!(map.clip.is_some(), "clipped to the box");
        let ArtKind::Frame { view, .. } = &p.pages[0].items[0].kind else {
            unreachable!()
        };
        let vp = frame_viewport(view, W, H, None);
        let unturned = build_scene_with(
            &db,
            &p,
            &vp,
            SceneOptions {
                labels: false,
                ..SceneOptions::default()
            },
        )
        .unwrap();
        let turned = map.items.iter().find_map(|i| match i {
            Item::Group(g) if g.name.as_deref() == Some(TURNED_MAP_GROUP) => Some(g),
            _ => None,
        });
        if deg % 360.0 == 0.0 {
            assert!(turned.is_none(), "{deg}°: {:?}", map.items);
            assert_eq!((vp.width_px, vp.height_px), (288, 216));
        } else {
            let turned = turned.expect("a turned group");
            assert_eq!(
                turned.transform,
                frame_turn(view, W, H, &vp).map(|v| v as f32),
                "{deg}°"
            );
            assert_eq!(
                turned.items, unturned.root.items,
                "{deg}°: the scene as built"
            );
            assert!(turned.clip.is_none());
            // The labels are beside the turned group, in the box.
            let Some(Item::Group(labels)) = map.items.last() else {
                panic!("{deg}°: {:?}", map.items)
            };
            assert_eq!(labels.name.as_deref(), Some("labels"));
            assert_eq!(map.items.len(), 2);
        }
        assert!(
            dl.warnings.iter().all(|w| !w.contains("found no room")),
            "{deg}°: {:?}",
            dl.warnings
        );
        lists.push(dl);
    }
    assert_eq!(lists[3], lists[1], "390° draws as 30°");
    assert_eq!(lists[4], lists[0], "360° draws as 0°");
    assert_ne!(lists[1], lists[0]);
    assert_ne!(lists[2], lists[1]);
    // A PDF of the turned frame keeps one optional content group per layer,
    // as the unturned frame's.
    let frames = carto_render::pdf::PdfPageLayers {
        frames: vec![carto_render::pdf::PdfFrame {
            id: base.pages[0].items[0].id,
            name: "Map".into(),
        }],
    };
    let names = carto_render::pdf::optional_content_names(&lists[0], &frames);
    assert_eq!(names, ["Map / lake", "Map / river", "Map / towns"]);
    assert_eq!(
        carto_render::pdf::optional_content_names(&lists[1], &frames),
        names
    );
}

/// On a 30° frame the town's point label has no path (straight, its box
/// along the box's axes) and lies in the box; the river's label follows
/// the river turned 30° (modulo the upright flip); a manual 15° angle on
/// the town is a page angle, drawn at 15°, never 45°.
#[test]
fn labels_stay_upright_lines_follow_the_turn_and_manual_angles_are_page_angles() {
    let Some(db) =
        database("labels_stay_upright_lines_follow_the_turn_and_manual_angles_are_page_angles")
    else {
        return;
    };
    let (flat, page) = project(frame(0.0, 0.0));
    let (turned, turned_page) = project(frame(30.0, 0.0));
    let flat_dl = compiled(&db, &flat, page);
    let turned_dl = compiled(&db, &turned, turned_page);
    for dl in [&flat_dl, &turned_dl] {
        let alpha = text(dl, "Alpha");
        assert!(alpha.path.is_none(), "a point label is straight");
        let [x, y] = alpha.origin;
        assert!(
            (0.0..=W as f32).contains(&x) && (0.0..=H as f32).contains(&y),
            "{x}, {y}"
        );
    }
    // The town moved with the map: E6-like, its place in the box turns.
    assert_ne!(
        text(&flat_dl, "Alpha").origin,
        text(&turned_dl, "Alpha").origin
    );
    let river = |dl: &DisplayList| path_deg(text(dl, "Riverside"));
    let (a0, a30) = (river(&flat_dl), river(&turned_dl));
    let turn = wrapped(a30 - a0 - 30.0);
    let off = turn.abs().min((turn.abs() - 180.0).abs());
    assert!(
        off < 0.05,
        "the tangent turned {} not 30 (0°: {a0}, 30°: {a30})",
        a30 - a0
    );

    // A manual 15° on the town's label, on both frames: drawn at 15°.
    let alpha_id = text(&flat_dl, "Alpha").feature.unwrap().feature_id;
    for (mut p, page) in [project(frame(0.0, 0.0)), project(frame(30.0, 0.0))] {
        let LayerKind::Vector {
            label_overrides, ..
        } = &mut p.layers[2].kind
        else {
            unreachable!()
        };
        label_overrides.insert(
            alpha_id,
            LabelOverride {
                rotation_deg: Some(15.0),
                ..LabelOverride::default()
            },
        );
        let dl = compiled(&db, &p, page);
        let deg = path_deg(text(&dl, "Alpha"));
        assert!((deg - 15.0).abs() < 1e-3, "drawn at {deg}°");
    }
}

/// A box turned 20° on the page with its view turned 10°: the page
/// validates and compiles, the box's group carries the 20°, and the town's
/// straight label turns back by it, so it reads level on the page; a
/// manual 15° reads 15° on the page.
#[test]
fn a_box_turned_on_the_page_keeps_its_labels_upright_there() {
    let Some(db) = database("a_box_turned_on_the_page_keeps_its_labels_upright_there") else {
        return;
    };
    let (p, page) = project(frame(10.0, 20.0));
    let dl = compiled(&db, &p, page);
    let g = frame_group(&dl);
    let box_deg = f64::from(g.transform[1])
        .atan2(f64::from(g.transform[0]))
        .to_degrees();
    assert!((box_deg - 20.0).abs() < 1e-4, "{box_deg}");
    let on_page = |dl: &DisplayList| box_deg + path_deg(text(dl, "Alpha"));
    assert!(wrapped(on_page(&dl)).abs() < 1e-3, "{}", on_page(&dl));
    let alpha_id = text(&dl, "Alpha").feature.unwrap().feature_id;
    let mut p = p;
    let LayerKind::Vector {
        label_overrides, ..
    } = &mut p.layers[2].kind
    else {
        unreachable!()
    };
    label_overrides.insert(
        alpha_id,
        LabelOverride {
            rotation_deg: Some(15.0),
            ..LabelOverride::default()
        },
    );
    let dl = compiled(&db, &p, page);
    assert!(
        (wrapped(on_page(&dl)) - 15.0).abs() < 1e-3,
        "{}",
        on_page(&dl)
    );
    // In a group turned 20° instead of on its own transform: the same.
    let (mut p, page) = project(frame(10.0, 0.0));
    let node = p.pages[0].items.remove(0);
    let mut group = ArtNode::new(
        "Turned",
        ArtKind::Group {
            children: vec![node],
            clip: None,
            mask: None,
        },
    );
    group.transform = rotation(20.0);
    p.pages[0].items.push(group);
    let dl = compiled(&db, &p, page);
    let Some(Item::Group(inner)) = frame_group(&dl).items.first() else {
        panic!()
    };
    let alpha = texts(inner)
        .into_iter()
        .find(|t| t.text == "Alpha")
        .expect("the town's label");
    assert!(wrapped(20.0 + path_deg(alpha)).abs() < 1e-3);
}

/// Boxes turned past 90° on the page (150° and 180° on their own
/// transform, 120° in a group; views turned 0° and 10°): the river's line
/// label, `upright`, reads left to right on the page, not in the box, and
/// the town's straight label reads level there. Before the upright flip
/// was decided on the page, the river read upside down in all three.
#[test]
fn line_labels_read_left_to_right_on_the_page_past_a_quarter_turn() {
    let Some(db) = database("line_labels_read_left_to_right_on_the_page_past_a_quarter_turn")
    else {
        return;
    };
    // The river's direction on the page, `box_deg` plus its path's in the
    // box: within 90° of the page's x axis when it reads left to right.
    let reads_on_page = |box_deg: f64, river: &TextItem| {
        let on_page = wrapped(box_deg + path_deg(river));
        assert!(on_page.abs() < 90.0, "{box_deg}°: on the page {on_page}°");
    };
    for (view_deg, box_deg) in [(0.0, 150.0), (0.0, 180.0), (10.0, 180.0)] {
        let mut node = frame(view_deg, box_deg);
        // On the page: the box turns about its top-left corner.
        (node.transform[4], node.transform[5]) = (400.0, 400.0);
        let (p, page) = project(node);
        let dl = compiled(&db, &p, page);
        let g = frame_group(&dl);
        let drawn = f64::from(g.transform[1])
            .atan2(f64::from(g.transform[0]))
            .to_degrees();
        assert!((wrapped(drawn - box_deg)).abs() < 1e-4, "{drawn}");
        reads_on_page(box_deg, text(&dl, "Riverside"));
        let alpha = wrapped(box_deg + path_deg(text(&dl, "Alpha")));
        assert!(alpha.abs() < 1e-3, "{box_deg}°: Alpha at {alpha}°");
    }
    // In a group turned 120°.
    let (mut p, page) = project(frame(0.0, 0.0));
    let node = p.pages[0].items.remove(0);
    let mut group = ArtNode::new(
        "Turned",
        ArtKind::Group {
            children: vec![node],
            clip: None,
            mask: None,
        },
    );
    group.transform = rotation(120.0);
    (group.transform[4], group.transform[5]) = (400.0, 400.0);
    p.pages[0].items.push(group);
    let dl = compiled(&db, &p, page);
    let Some(Item::Group(inner)) = frame_group(&dl).items.first() else {
        panic!()
    };
    let river = texts(inner)
        .into_iter()
        .find(|t| t.text.starts_with("Riverside"))
        .expect("the river's label");
    reads_on_page(120.0, river);
}

/// A raster turns as pixels: on a 30° geographic frame over the synthetic
/// gradient, the raster layer's group under the turn is the unturned
/// scene's for the covering viewport, image for image.
#[test]
fn a_raster_layer_turns_as_pixels() {
    let Some(db) = database("a_raster_layer_turns_as_pixels") else {
        return;
    };
    let dir = tempfile::tempdir().unwrap();
    let tif = dir.path().join("gradient.tif");
    carto_data::raster::test_rasters::write_gradient(&tif);
    let mut p = Project::new("Raster");
    p.crs = Crs::WGS84;
    p.layers = vec![Layer::raster(
        "Gradient",
        carto_core::RasterSource::File {
            path: tif,
            managed: None,
        },
        carto_core::RasterStyle::default(),
    )];
    let mut node = frame(30.0, 0.0);
    let ArtKind::Frame { view, .. } = &mut node.kind else {
        unreachable!()
    };
    *view = FrameView {
        rotation_deg: 30.0,
        ..FrameView::fixed([16.0, 16.0], 50_000_000.0)
    };
    let view = view.clone();
    let mut page = Page::new("A4", PageSize::A4.size_pt(false));
    page.items.push(node);
    let id = page.id;
    p.pages.push(page);
    let dl = compiled(&db, &p, id);
    let map = map_of(&dl);
    let Some(Item::Group(turned)) = map.items.first() else {
        panic!("{:?}", map.items)
    };
    assert_eq!(turned.name.as_deref(), Some(TURNED_MAP_GROUP));
    let vp = frame_viewport(&view, W, H, Some(1.0));
    let unturned = build_scene_with(&db, &p, &vp, SceneOptions::default()).unwrap();
    assert_eq!(turned.items, unturned.root.items);
    let Some(Item::Group(raster)) = turned.items.first() else {
        panic!()
    };
    assert!(
        raster.items.iter().any(|i| matches!(i, Item::Image(_))),
        "{:?}",
        dl.warnings
    );
}
