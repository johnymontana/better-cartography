//! Frame overrides (#859) on the renderer: hiding a layer or its labels in
//! one frame takes it out of that frame's group only. The main frame's
//! group is equal, and its pixels byte-identical, before and after an
//! override on the locator and before and after the locator is added,
//! which is #859's acceptance ("the main frame's export is byte-identical
//! before and after the locator change").
//!
//! The data is a small synthetic set (a lake, a road and two labelled peaks
//! around 11° E 47° N) in an in-memory database, drawn in EPSG:32632 (owner
//! decision D-3: synthetic fixtures only). A test passes, with a note, when
//! DuckDB's spatial extension cannot be loaded.

use std::collections::BTreeMap;

use carto_core::art::{
    Appearance, ArtKind, ArtNode, FrameLayerOverride, FrameView, PT_PER_MM, Page, PageId, PageSize,
    Paint, Stroke,
};
use carto_core::display_list::{DisplayList, Group, Item, TextItem};
use carto_core::{Color, Crs, Layer, LayerId, Project, VectorSource, VectorStyle};
use carto_data::Database;
use carto_render::page::{PageCompileOptions, compile_page, output_size};

const CENTER: [f64; 2] = [652_049.037, 5_207_105.327];

const LAKE: &str = r#"{"type":"FeatureCollection","features":[
  {"type":"Feature","properties":{"name":"Lake"},"geometry":{"type":"Polygon","coordinates":[
    [[10.994,46.996],[11.006,46.997],[11.007,47.004],[10.996,47.005],[10.994,46.996]]]}}
]}"#;

const ROAD: &str = r#"{"type":"FeatureCollection","features":[
  {"type":"Feature","properties":{"name":"Road"},"geometry":{"type":"LineString","coordinates":
    [[10.95,46.985],[10.99,46.992],[11.02,47.008],[11.06,47.012]]}}
]}"#;

const PEAKS: &str = r#"{"type":"FeatureCollection","features":[
  {"type":"Feature","properties":{"name":"Alpha"},"geometry":{"type":"Point","coordinates":[11.009,47.0065]}},
  {"type":"Feature","properties":{"name":"Beta"},"geometry":{"type":"Point","coordinates":[11.03,46.99]}}
]}"#;

const PEAK_STYLE: &str = r##"{"rules": [{"name": "peak", "symbol": {"layers": [
  {"type": "marker", "shape": "triangle", "size": 6, "fill": "#5d4037"},
  {"type": "label", "text": {"sql": "name"}, "size": 10, "color": "#1a237e",
   "font": {"family": "Helvetica"}, "placement": {"type": "point"}}]}}]}"##;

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
    for (table, geojson) in [("lake", LAKE), ("road", ROAD), ("peaks", PEAKS)] {
        let path = dir.path().join(format!("{table}.geojson"));
        std::fs::write(&path, geojson).unwrap();
        db.import_vector(&path, table).unwrap();
    }
    Some(db)
}

fn layer(table: &str, style: VectorStyle) -> Layer {
    let source = VectorSource::Table {
        table: table.into(),
        geometry_column: "geom".into(),
        crs: Crs::WGS84,
        derived: None,
    };
    Layer::vector(table, source, style)
}

fn frame(name: &str, at_mm: [f64; 2], size_pt: [f64; 2], scale: f64) -> ArtNode {
    let mut node = ArtNode::new(
        name,
        ArtKind::Frame {
            w: size_pt[0],
            h: size_pt[1],
            view: FrameView::fixed(CENTER, scale),
            clip: true,
        },
    );
    node.transform = [
        1.0,
        0.0,
        0.0,
        1.0,
        at_mm[0] * PT_PER_MM,
        at_mm[1] * PT_PER_MM,
    ];
    node.appearance = Appearance::fill(Paint::solid(Color::rgb(0xf7, 0xf4, 0xec)))
        .with_stroke(Some(Stroke::solid(Color::BLACK, 0.75)));
    node
}

/// An A4 page in EPSG:32632 with the main frame at 1:25 000 and, below it,
/// a locator of the same centre at 1:250 000: (project, page, [lake, road,
/// peaks]).
fn page() -> (Project, PageId, [LayerId; 3]) {
    let mut project = Project::new("Overrides");
    project.crs = Crs::Epsg { code: 32632 };
    project.layers = vec![
        layer("lake", VectorStyle::from_json(LAKE_STYLE).unwrap()),
        layer("road", VectorStyle::default_line()),
        layer("peaks", VectorStyle::from_json(PEAK_STYLE).unwrap()),
    ];
    let ids = [
        project.layers[0].id,
        project.layers[1].id,
        project.layers[2].id,
    ];
    let mut page = Page::new("A4", PageSize::A4.size_pt(false));
    page.items
        .push(frame("Main", [20.0, 20.0], [288.0, 216.0], 25_000.0));
    let id = page.id;
    project.pages.push(page);
    (project, id, ids)
}

fn locator() -> ArtNode {
    frame("Locator", [20.0, 120.0], [144.0, 108.0], 250_000.0)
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

/// The layer group named `name` inside a frame's map, if drawn.
fn layer_group<'a>(frame: &'a Group, name: &str) -> Option<&'a Group> {
    let Item::Group(map) = &frame.items[1] else {
        panic!("{:?}", frame.items)
    };
    map.items.iter().find_map(|i| match i {
        Item::Group(g) if g.name.as_deref() == Some(name) => Some(g),
        _ => None,
    })
}

/// The RGBA of the page drawn with only `group` on it, at 150 dpi: the
/// main frame's export on its own.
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

fn set_overrides(project: &mut Project, index: usize, o: BTreeMap<LayerId, FrameLayerOverride>) {
    let ArtKind::Frame { view, .. } = &mut project.pages[0].items[index].kind else {
        panic!()
    };
    view.overrides = o;
}

/// #859's acceptance on the renderer: adding a locator, then hiding the
/// road and the peak labels in it, leaves the main frame's group equal and
/// its pixels byte-identical; the locator loses exactly the road's group
/// and the peaks' labels (their markers stay).
#[test]
fn locator_overrides_leave_the_main_frame_byte_identical() {
    let test = "locator_overrides_leave_the_main_frame_byte_identical";
    let Some(db) = database(test) else {
        return;
    };
    let (mut project, page_id, [_, road, peaks]) = page();
    let compile =
        |p: &Project| compile_page(p, Some(&db), page_id, &PageCompileOptions::default()).unwrap();
    let page = project.page(page_id).unwrap().clone();

    let alone = compile(&project);
    assert!(alone.warnings.is_empty(), "{:?}", alone.warnings);
    let main = frames(&alone)[0].clone();
    let main_pixels = pixels(&main, &page);
    assert!(!texts(&main).is_empty(), "the main frame labels a peak");

    // The locator added: the main frame is the same group, the same pixels.
    project.pages[0].items.push(locator());
    let with_locator = compile(&project);
    let groups = frames(&with_locator);
    assert_eq!(groups.len(), 2);
    assert_eq!(*groups[0], main, "adding the locator leaves the main frame");
    assert_eq!(pixels(groups[0], &page), main_pixels);
    let plain_locator = groups[1].clone();
    assert!(layer_group(&plain_locator, "road").is_some());
    assert!(
        !texts(&plain_locator).is_empty(),
        "the locator labels peaks"
    );

    // Hide the road and the peak labels in the locator only.
    set_overrides(
        &mut project,
        1,
        BTreeMap::from([
            (
                road,
                FrameLayerOverride {
                    visible: Some(false),
                    labels: None,
                },
            ),
            (
                peaks,
                FrameLayerOverride {
                    visible: None,
                    labels: Some(false),
                },
            ),
        ]),
    );
    let overridden = compile(&project);
    assert!(overridden.warnings.is_empty(), "{:?}", overridden.warnings);
    let groups = frames(&overridden);
    assert_eq!(
        *groups[0], main,
        "an override on the locator leaves the main frame"
    );
    assert_eq!(pixels(groups[0], &page), main_pixels);
    let locator = groups[1];
    assert_ne!(*locator, plain_locator);
    assert!(layer_group(locator, "road").is_none(), "the road is hidden");
    assert!(texts(locator).is_empty(), "no peak labels in the locator");
    let markers = layer_group(locator, "peaks").expect("the peaks still draw");
    assert!(!markers.items.is_empty(), "their markers stay");
    assert!(layer_group(locator, "lake").is_some());

    // Clearing the overrides gives back the plain locator exactly.
    set_overrides(&mut project, 1, BTreeMap::new());
    assert_eq!(*frames(&compile(&project))[1], plain_locator);
}

/// An override on the main frame changes it, and only it; an override of
/// a layer that is gone is skipped with a warning naming the frame, the
/// frame drawn as without it.
#[test]
fn an_override_changes_its_frame_only_and_a_gone_layer_warns() {
    let test = "an_override_changes_its_frame_only_and_a_gone_layer_warns";
    let Some(db) = database(test) else {
        return;
    };
    let (mut project, page_id, [lake, ..]) = page();
    project.pages[0].items.push(locator());
    let compile =
        |p: &Project| compile_page(p, Some(&db), page_id, &PageCompileOptions::default()).unwrap();
    let before = compile(&project);
    let hide = FrameLayerOverride {
        visible: Some(false),
        labels: None,
    };
    set_overrides(&mut project, 0, BTreeMap::from([(lake, hide)]));
    let after = compile(&project);
    let (b, a) = (frames(&before), frames(&after));
    assert!(layer_group(a[0], "lake").is_none());
    assert_eq!(a[1], b[1], "the locator is untouched");

    let gone = LayerId::new();
    set_overrides(&mut project, 0, BTreeMap::from([(gone, hide)]));
    let stale = compile(&project);
    assert_eq!(frames(&stale)[0], b[0], "drawn as without the override");
    assert_eq!(stale.warnings.len(), 1, "{:?}", stale.warnings);
    let w = &stale.warnings[0];
    assert!(
        w.contains("map frame “Main”") && w.contains(&gone.to_string()),
        "{w}"
    );
}
