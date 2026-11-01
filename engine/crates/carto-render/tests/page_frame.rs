//! Map frames on pages (#844) against ADR 0015 and #839: a frame's map is
//! built in points, so the page's display list is the same at any DPI and a
//! label keeps its physical size and place; two frames on a page are
//! independent; `clip: false` emits no clip; without map data a frame draws
//! its fill and neatline and warns; and the golden `page-a4-frame-150dpi`.
//!
//! The data is a small synthetic layer set (a lake, a road and two towns
//! around 11° E 47° N, ADR 0015's worked-example centre) in an in-memory
//! database, drawn in EPSG:32632 (owner decision D-3: synthetic fixtures
//! only). A test passes, with a note, when DuckDB's spatial extension
//! cannot be loaded.

use std::path::{Path, PathBuf};

use carto_core::art::{
    Appearance, ArtKind, ArtNode, FontSpec, FrameView, PT_PER_MM, Page, PageId, PageSize, Paint,
    Stroke, TextAlign,
};
use carto_core::display_list::{DisplayList, Group, Item, TextItem};
use carto_core::{Color, Crs, Layer, Project, VectorSource, VectorStyle};
use carto_data::Database;
use carto_render::page::{PageCompileOptions, compile_page, output_size};
use carto_testkit::golden;

/// ADR 0015's frame centre, 11° E 47° N in EPSG:32632.
const CENTER: [f64; 2] = [652_049.037, 5_207_105.327];

const LAKE: &str = r#"{"type":"FeatureCollection","features":[
  {"type":"Feature","properties":{"name":"Lake"},"geometry":{"type":"Polygon","coordinates":[
    [[10.994,46.996],[11.006,46.997],[11.007,47.004],[10.996,47.005],[10.994,46.996]]]}}
]}"#;

const ROAD: &str = r#"{"type":"FeatureCollection","features":[
  {"type":"Feature","properties":{"name":"Road"},"geometry":{"type":"LineString","coordinates":
    [[10.95,46.985],[10.99,46.992],[11.02,47.008],[11.06,47.012]]}}
]}"#;

/// Two towns: Alpha north-east of the lake, labelled at both scales; Beta
/// farther out, inside the 1:250 000 frame only.
const TOWNS: &str = r#"{"type":"FeatureCollection","features":[
  {"type":"Feature","properties":{"name":"Alpha"},"geometry":{"type":"Point","coordinates":[11.009,47.0065]}},
  {"type":"Feature","properties":{"name":"Beta"},"geometry":{"type":"Point","coordinates":[11.08,46.96]}}
]}"#;

/// The towns' labels: 10 pt navy, no halo, so their ink is easy to find.
const TOWN_STYLE: &str = r##"{"rules": [{"name": "town", "symbol": {"layers": [
  {"type": "marker", "shape": "circle", "size": 5, "fill": "#e53935"},
  {"type": "label", "text": {"sql": "name"}, "size": 10, "color": "#1a237e",
   "font": {"family": "Helvetica"}, "placement": {"type": "point"}}]}}]}"##;

const LAKE_STYLE: &str = r##"{"rules": [{"name": "lake", "symbol": {"layers": [
  {"type": "fill", "color": "#b3d9f2"},
  {"type": "stroke", "color": "#4a90c2", "width": 0.75}]}}]}"##;

fn golden_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/golden")
}

/// The synthetic layers in an in-memory database, or `None` when DuckDB's
/// spatial extension cannot be loaded.
fn database(test: &str) -> Option<Database> {
    let db = match Database::open_in_memory() {
        Ok(db) => db,
        Err(e) => {
            eprintln!("skipped {test}: spatial extension unavailable ({e})");
            return None;
        }
    };
    let dir = tempfile::tempdir().unwrap();
    for (table, geojson) in [("lake", LAKE), ("road", ROAD), ("towns", TOWNS)] {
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

fn frame(name: &str, at_mm: [f64; 2], scale: f64) -> ArtNode {
    let mut node = ArtNode::new(
        name,
        ArtKind::Frame {
            w: 288.0,
            h: 216.0,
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

/// An A4 page in EPSG:32632 with ADR 0015's frame at (20 mm, 20 mm) at
/// 1:25 000 and, below it, the same view at 1:250 000.
fn two_frame_page() -> (Project, PageId) {
    let mut project = Project::new("Frames");
    project.crs = Crs::Epsg { code: 32632 };
    project.layers = vec![
        layer("lake", VectorStyle::from_json(LAKE_STYLE).unwrap()),
        layer("road", VectorStyle::default_line()),
        layer("towns", VectorStyle::from_json(TOWN_STYLE).unwrap()),
    ];
    let mut page = Page::new("A4", PageSize::A4.size_pt(false));
    page.items.push(frame("Detail", [20.0, 20.0], 25_000.0));
    page.items.push(frame("Overview", [20.0, 110.0], 250_000.0));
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

fn raster(dl: &DisplayList, page: &Page, dpi: f64) -> (Vec<u8>, u32, u32) {
    let [w, h] = output_size(page, false);
    let scale = dpi / 72.0;
    let (width, height) = ((w * scale).round() as u32, (h * scale).round() as u32);
    let mut rgba = Vec::new();
    carto_render::render_tiled(
        dl,
        scale,
        (width, height),
        Some(Color::WHITE),
        carto_render::DEFAULT_TILE,
        &mut |strip| {
            rgba.extend_from_slice(&strip.rgba);
            Ok(true)
        },
    )
    .unwrap();
    (rgba, width, height)
}

/// The box `[x0, y0, x1, y1]` in page points of the pixels within
/// `window_pt` that are the label's navy ink, at `dpi`.
fn ink_box_pt(rgba: &[u8], width: u32, dpi: f64, window_pt: [f64; 4]) -> [f64; 4] {
    let s = dpi / 72.0;
    let [x0, y0, x1, y1] = window_pt.map(|v| v * s);
    let mut found = [f64::MAX, f64::MAX, f64::MIN, f64::MIN];
    for y in (y0.floor() as u32)..(y1.ceil() as u32) {
        for x in (x0.floor() as u32)..(x1.ceil() as u32) {
            let i = ((y * width + x) * 4) as usize;
            let [r, g, b] = [rgba[i], rgba[i + 1], rgba[i + 2]].map(i32::from);
            // Navy: blue well above red and green, and dark.
            if b - r > 40 && b - g > 40 && r < 110 {
                found = [
                    found[0].min(f64::from(x)),
                    found[1].min(f64::from(y)),
                    found[2].max(f64::from(x + 1)),
                    found[3].max(f64::from(y + 1)),
                ];
            }
        }
    }
    assert!(
        found[0] < found[2],
        "no label ink in {window_pt:?} at {dpi} dpi"
    );
    found.map(|v| v / s)
}

/// ADR0015-E2/E3: each frame is one group under its transform holding its
/// fill, its map clipped to the box and its neatline, the scene built at
/// the frame's own scale; and the page's list is the same however it is
/// later drawn, which no DPI reaches.
#[test]
fn adr0015_e2_e3_each_frame_draws_its_map_between_fill_and_neatline() {
    let Some(db) = database("adr0015_e2_e3_each_frame_draws_its_map_between_fill_and_neatline")
    else {
        return;
    };
    let (project, page) = two_frame_page();
    let dl = compile_page(&project, Some(&db), page, &PageCompileOptions::default()).unwrap();
    assert!(dl.warnings.is_empty(), "{:?}", dl.warnings);
    let groups = frames(&dl);
    assert_eq!(groups.len(), 2);
    let e = (20.0 * PT_PER_MM) as f32;
    assert_eq!(groups[0].transform, [1.0, 0.0, 0.0, 1.0, e, e]);
    for g in &groups {
        let [Item::Path(fill), Item::Group(map), Item::Path(neatline)] = g.items.as_slice() else {
            panic!("{:?}", g.items)
        };
        assert!(fill.fill.is_some() && fill.stroke.is_none());
        assert!(neatline.fill.is_none() && neatline.stroke.is_some());
        let clip = map.clip.as_ref().expect("clipped to the box");
        assert_eq!(clip.bounds(), Some([0.0, 0.0, 288.0, 216.0]));
        assert_eq!(map.name.as_deref(), Some("map"));
    }
    // E2/E3: Alpha's marker is where the frame view equation puts it.
    let alpha = carto_data::transform_points(&[[11.009, 47.0065]], "EPSG:4326", "EPSG:32632")[0]
        .expect("Alpha maps to EPSG:32632");
    for (g, scale) in groups.iter().zip([25_000.0, 250_000.0]) {
        let m = scale * 0.0254 / 72.0;
        let (u, v) = (
            144.0 + (alpha[0] - CENTER[0]) / m,
            108.0 - (alpha[1] - CENTER[1]) / m,
        );
        let label = texts(g).into_iter().find(|t| t.text == "Alpha").unwrap();
        let [ox, oy] = label.origin.map(f64::from);
        // A point label sits beside its point, offset by its gap and the
        // marker: within a label's size of the anchor at both scales.
        assert!(
            (ox - u).abs() < 30.0 && (oy - v).abs() < 30.0,
            "1:{scale}: “Alpha” at ({ox}, {oy}), its point at ({u}, {v})"
        );
    }
    // The detail frame shows only Alpha; the overview shows both towns.
    let names = |g: &Group| {
        let mut n: Vec<String> = texts(g).iter().map(|t| t.text.clone()).collect();
        n.sort();
        n
    };
    assert_eq!(names(groups[0]), ["Alpha"]);
    assert_eq!(names(groups[1]), ["Alpha", "Beta"]);
}

/// The PNG at 150 and 300 dpi has the same physical map: the label is
/// 10 pt in the list, which no DPI reaches, and its ink box measured in
/// each PNG agrees in points within one 150 dpi pixel (0.48 pt), the
/// coarser raster's quantum, inside the glyph boxes the list gives.
#[test]
fn a_label_keeps_its_physical_size_and_place_at_150_and_300_dpi() {
    let Some(db) = database("a_label_keeps_its_physical_size_and_place_at_150_and_300_dpi") else {
        return;
    };
    let (project, page_id) = two_frame_page();
    let page = project.page(page_id).unwrap().clone();
    let dl = compile_page(&project, Some(&db), page_id, &PageCompileOptions::default()).unwrap();
    let again = compile_page(&project, Some(&db), page_id, &PageCompileOptions::default()).unwrap();
    assert_eq!(dl, again, "compiling is deterministic");
    let detail = frames(&dl)[0];
    let alpha = texts(detail)
        .into_iter()
        .find(|t| t.text == "Alpha")
        .unwrap()
        .clone();
    let [_, _, _, _, tx, ty] = detail.transform.map(f64::from);
    let quads = carto_render::text_quads(&alpha);
    let mut window = [f64::MAX, f64::MAX, f64::MIN, f64::MIN];
    for p in quads.iter().flatten() {
        let (x, y) = (f64::from(p[0]) + tx, f64::from(p[1]) + ty);
        window = [
            window[0].min(x),
            window[1].min(y),
            window[2].max(x),
            window[3].max(y),
        ];
    }
    let glyphs = window;
    let window = [
        window[0] - 3.0,
        window[1] - 3.0,
        window[2] + 3.0,
        window[3] + 3.0,
    ];
    let (rgba150, w150, _) = raster(&dl, &page, 150.0);
    let (rgba300, w300, _) = raster(&dl, &page, 300.0);
    let at150 = ink_box_pt(&rgba150, w150, 150.0, window);
    let at300 = ink_box_pt(&rgba300, w300, 300.0, window);
    for i in 0..4 {
        assert!(
            (at150[i] - at300[i]).abs() <= 72.0 / 150.0,
            "the label's ink box {at150:?} at 150 dpi, {at300:?} at 300 dpi"
        );
    }
    // Width and height in points agree too: the same physical size.
    let size = |b: [f64; 4]| [b[2] - b[0], b[3] - b[1]];
    let (s150, s300) = (size(at150), size(at300));
    assert!(
        (s150[0] - s300[0]).abs() <= 2.0 * 72.0 / 150.0
            && (s150[1] - s300[1]).abs() <= 2.0 * 72.0 / 150.0,
        "{s150:?} against {s300:?}"
    );
    // In the list the label is its style's 10 pt, in page points: the
    // backends scale points to pixels, so its physical size is 10 pt at
    // any DPI. At both resolutions its ink lies inside the glyph boxes the
    // list gives (advance by ascent to descent), within a 150 dpi pixel.
    assert_eq!(alpha.size, 10.0);
    let px = 72.0 / 150.0;
    for (dpi, ink) in [(150.0, at150), (300.0, at300)] {
        assert!(
            ink[0] >= glyphs[0] - px
                && ink[1] >= glyphs[1] - px
                && ink[2] <= glyphs[2] + px
                && ink[3] <= glyphs[3] + px,
            "{dpi} dpi: ink {ink:?} outside the glyph boxes {glyphs:?}"
        );
        assert!(
            ink[2] - ink[0] > 0.8 * (glyphs[2] - glyphs[0]),
            "{dpi} dpi: ink {ink:?} spans little of the glyphs {glyphs:?}"
        );
    }
}

/// Two frames on one page are independent: changing one frame's scale and
/// centre leaves the other's group exactly as it was.
#[test]
fn two_frames_on_one_page_are_independent() {
    let Some(db) = database("two_frames_on_one_page_are_independent") else {
        return;
    };
    let (mut project, page) = two_frame_page();
    let before = compile_page(&project, Some(&db), page, &PageCompileOptions::default()).unwrap();
    let ArtKind::Frame { view, .. } = &mut project.pages[0].items[0].kind else {
        panic!()
    };
    view.scale_denominator = 10_000.0;
    view.center[0] += 500.0;
    let after = compile_page(&project, Some(&db), page, &PageCompileOptions::default()).unwrap();
    let (b, a) = (frames(&before), frames(&after));
    assert_ne!(a[0], b[0], "the edited frame changed");
    assert_eq!(a[1], b[1], "the other frame did not");
}

/// `clip: false` emits no clip; a frame without map data draws its fill
/// and neatline and says why its map is missing; a layer the scene cannot
/// draw warns in the page's list, named after its frame.
#[test]
fn clip_off_no_data_and_scene_warnings() {
    let (mut project, page) = two_frame_page();
    let none = compile_page(&project, None, page, &PageCompileOptions::default()).unwrap();
    for g in frames(&none) {
        assert_eq!(g.items.len(), 2, "fill and neatline only: {:?}", g.items);
    }
    assert_eq!(none.warnings.len(), 2, "{:?}", none.warnings);
    assert!(
        none.warnings[0].starts_with("map frame “Detail”: its map was not drawn"),
        "{:?}",
        none.warnings
    );
    let Some(db) = database("clip_off_no_data_and_scene_warnings") else {
        return;
    };
    let ArtKind::Frame { clip, .. } = &mut project.pages[0].items[0].kind else {
        panic!()
    };
    *clip = false;
    project.layers.push(Layer::vector(
        "Unimported",
        VectorSource::File {
            path: "elsewhere.gpkg".into(),
            layer: None,
            crs: None,
        },
        VectorStyle::default_polygon(),
    ));
    let dl = compile_page(&project, Some(&db), page, &PageCompileOptions::default()).unwrap();
    let g = frames(&dl);
    let Item::Group(map) = &g[0].items[1] else {
        panic!()
    };
    assert!(map.clip.is_none(), "clip: false");
    let Item::Group(map) = &g[1].items[1] else {
        panic!()
    };
    assert!(map.clip.is_some());
    assert_eq!(dl.warnings.len(), 2, "{:?}", dl.warnings);
    for (w, name) in dl.warnings.iter().zip(["Detail", "Overview"]) {
        assert!(
            w.starts_with(&format!(
                "map frame “{name}”: layer “Unimported” was not drawn"
            )),
            "{w}"
        );
    }
}

/// A page holding point text (#845) between two map frames compiles every
/// node, and its warnings carry both kinds in page order: a frame's scene
/// warning named after its frame, and the text's font substitution.
#[test]
fn text_and_frames_on_one_page_report_both_kinds_of_warning() {
    let (mut project, page) = two_frame_page();
    let mut title = ArtNode::new(
        "Title",
        ArtKind::Text {
            content: "Larkspur Range".into(),
            font: FontSpec::new("Aventa Next 4c1d", 24.0),
            align: TextAlign::Left,
            tracking_pt: 0.0,
            anchor: [0.0, 0.0],
            frame: carto_core::art::TextFrame::Point,
            paragraph_style: None,
            overrides: Vec::new(),
            runs: Vec::new(),
            leading_pt: None,
            space_before_pt: 0.0,
            space_after_pt: 0.0,
            indent_pt: 0.0,
        },
    );
    title.transform = [1.0, 0.0, 0.0, 1.0, 60.0, 400.0];
    title.appearance = Appearance::fill(Paint::solid(Color::BLACK));
    let title_id = title.id;
    project.pages[0].items.insert(1, title);
    let dl = compile_page(&project, None, page, &PageCompileOptions::default()).unwrap();
    let names: Vec<_> = (dl.root.items.iter())
        .map(|i| match i {
            Item::Group(g) => g.name.as_deref().unwrap_or(""),
            _ => "",
        })
        .collect();
    assert_eq!(names, ["Detail", "Title", "Overview"]);
    assert_eq!(dl.warnings.len(), 3, "{:?}", dl.warnings);
    assert!(
        dl.warnings[0].starts_with("map frame “Detail”: "),
        "{:?}",
        dl.warnings
    );
    assert!(
        dl.warnings[1].contains(&title_id.to_string())
            && dl.warnings[1]
                .contains("asks for the font “Aventa Next 4c1d”, which is not installed"),
        "{:?}",
        dl.warnings
    );
    assert!(
        dl.warnings[2].starts_with("map frame “Overview”: "),
        "{:?}",
        dl.warnings
    );
}

/// The golden page: ADR 0015's frame at 1:25 000 and the same view at
/// 1:250 000 on A4, at 150 dpi.
#[test]
fn a4_page_with_two_map_frames_at_150_dpi() {
    let Some(db) = database("a4_page_with_two_map_frames_at_150_dpi") else {
        return;
    };
    let (project, page) = two_frame_page();
    let dl = compile_page(&project, Some(&db), page, &PageCompileOptions::default()).unwrap();
    let (rgba, width, height) = raster(&dl, project.page(page).unwrap(), 150.0);
    assert_eq!((width, height), (1240, 1754));
    golden::assert_png(&golden_dir(), "page-a4-frame-150dpi", &rgba, width, height);
}

// #850: frames with their own CRS and a fit-to-extent scale policy.

/// A point exactly at ADR 0015's anchor, 11° E 47° N, whose marker is where
/// each frame's view equation puts it.
const ANCHOR: &str = r#"{"type":"FeatureCollection","features":[
  {"type":"Feature","properties":{"name":"Anchor"},"geometry":{"type":"Point","coordinates":[11.0,47.0]}}
]}"#;

/// The synthetic layers plus the anchor point, or `None` when DuckDB's
/// spatial extension cannot be loaded.
fn database_with_anchor(test: &str) -> Option<Database> {
    let db = database(test)?;
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("anchor.geojson");
    std::fs::write(&path, ANCHOR).unwrap();
    db.import_vector(&path, "anchor").unwrap();
    Some(db)
}

/// `[x, y]` of `lon, lat` in `crs`.
fn project_point(lon: f64, lat: f64, crs: &str) -> [f64; 2] {
    carto_data::transform_points(&[[lon, lat]], "EPSG:4326", crs)[0]
        .unwrap_or_else(|| panic!("{lon}, {lat} maps to {crs}"))
}

/// The main frame's fit extent in EPSG:32632: 12 × 8 km about the anchor.
const MAIN_FIT: [f64; 4] = [
    CENTER[0] - 6_000.0,
    CENTER[1] - 4_000.0,
    CENTER[0] + 6_000.0,
    CENTER[1] + 4_000.0,
];

fn frame_node(name: &str, at_mm: [f64; 2], size_mm: [f64; 2], view: FrameView) -> ArtNode {
    let mut node = ArtNode::new(
        name,
        ArtKind::Frame {
            w: size_mm[0] * PT_PER_MM,
            h: size_mm[1] * PT_PER_MM,
            view,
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

/// An A2 page in a WGS 84 project: the main frame (360 × 400 mm) in
/// EPSG:32632 fitting [`MAIN_FIT`], and below it a 120 × 90 mm locator in
/// EPSG:3857 at a fixed 1:50 000 000 about 10° E 50° N. Neither frame is in
/// the project CRS.
fn a2_two_crs_page() -> (Project, PageId) {
    let mut project = Project::new("Two CRS");
    project.crs = Crs::WGS84;
    project.layers = vec![
        layer("lake", VectorStyle::from_json(LAKE_STYLE).unwrap()),
        layer("road", VectorStyle::default_line()),
        layer("anchor", VectorStyle::default_point()),
    ];
    let mut page = Page::new("A2", PageSize::A2.size_pt(false));
    let main = FrameView {
        crs: Some(Crs::Epsg { code: 32632 }),
        fit_extent: Some(MAIN_FIT),
        ..FrameView::fixed(CENTER, 25_000.0)
    };
    page.items
        .push(frame_node("Main", [30.0, 30.0], [360.0, 400.0], main));
    let locator = FrameView {
        crs: Some(Crs::WEB_MERCATOR),
        ..FrameView::fixed(project_point(10.0, 50.0, "EPSG:3857"), 50_000_000.0)
    };
    page.items
        .push(frame_node("Locator", [30.0, 460.0], [120.0, 90.0], locator));
    let id = page.id;
    project.pages.push(page);
    (project, id)
}

fn find_group<'a>(g: &'a Group, name: &str) -> Option<&'a Group> {
    if g.name.as_deref() == Some(name) {
        return Some(g);
    }
    g.items.iter().find_map(|i| match i {
        Item::Group(child) => find_group(child, name),
        _ => None,
    })
}

/// The centre, frame-local, of the anchor's marker in a frame's group.
fn anchor_marker(frame: &Group) -> [f64; 2] {
    let Item::Group(map) = &frame.items[1] else {
        panic!("{:?}", frame.items)
    };
    let layer = find_group(map, "anchor").expect("the anchor layer is drawn");
    let path = layer
        .items
        .iter()
        .find_map(|i| match i {
            Item::Path(p) if p.fill.is_some() => Some(p),
            Item::Group(g) => g.items.iter().find_map(|i| match i {
                Item::Path(p) if p.fill.is_some() => Some(p),
                _ => None,
            }),
            _ => None,
        })
        .expect("the anchor's marker");
    let [x0, y0, x1, y1] = path.path.bounds().unwrap().map(f64::from);
    [(x0 + x1) / 2.0, (y0 + y1) / 2.0]
}

/// The frame-local point of frame-CRS `p` in a `w` × `h` box showing centre
/// `c` at `m` units per point (ADR 0015).
fn frame_local(p: [f64; 2], c: [f64; 2], m: f64, w: f64, h: f64) -> [f64; 2] {
    [w / 2.0 + (p[0] - c[0]) / m, h / 2.0 - (p[1] - c[1]) / m]
}

fn assert_near(got: [f64; 2], want: [f64; 2], what: &str) {
    assert!(
        (got[0] - want[0]).abs() < 0.01 && (got[1] - want[1]).abs() < 0.01,
        "{what}: at {got:?}, expected {want:?}"
    );
}

/// The RGBA of `box_pt` (page points, grown by 2 pt) cut from a raster.
fn crop(rgba: &[u8], width: u32, dpi: f64, box_pt: [f64; 4]) -> Vec<u8> {
    let s = dpi / 72.0;
    let [x0, y0, x1, y1] = [
        box_pt[0] - 2.0,
        box_pt[1] - 2.0,
        box_pt[2] + 2.0,
        box_pt[3] + 2.0,
    ]
    .map(|v| (v * s).round() as usize);
    let mut out = Vec::new();
    for y in y0..y1 {
        let row = (y * width as usize + x0) * 4;
        out.extend_from_slice(&rgba[row..row + (x1 - x0) * 4]);
    }
    out
}

/// #850's acceptance on the renderer: on an A2 page the main frame in
/// EPSG:32632 fitting an extent and the locator in EPSG:3857 at a fixed
/// scale each put 11° E 47° N where their own frame view equation says,
/// independently computed here; each frame's map equals the scene the map
/// view builds in that CRS for that viewport (the same query windows and
/// clamps, no page-specific ones); and changing the main frame's CRS or fit
/// leaves the locator's group equal and its pixels byte-identical.
#[test]
fn frames_in_their_own_crs_and_fit_place_the_anchor_and_stay_independent() {
    let test = "frames_in_their_own_crs_and_fit_place_the_anchor_and_stay_independent";
    let Some(db) = database_with_anchor(test) else {
        return;
    };
    let (mut project, page) = a2_two_crs_page();
    let dl = compile_page(&project, Some(&db), page, &PageCompileOptions::default()).unwrap();
    assert!(dl.warnings.is_empty(), "{:?}", dl.warnings);
    let groups = frames(&dl);
    assert_eq!(groups.len(), 2);
    let (mw, mh) = (360.0 * PT_PER_MM, 400.0 * PT_PER_MM);
    let (lw, lh) = (120.0 * PT_PER_MM, 90.0 * PT_PER_MM);

    // Main: the fit centres the extent and the box's aspect wins.
    let [x0, y0, x1, y1] = MAIN_FIT;
    let m = ((x1 - x0) / mw).max((y1 - y0) / mh);
    let c = [(x0 + x1) / 2.0, (y0 + y1) / 2.0];
    let anchor_utm = project_point(11.0, 47.0, "EPSG:32632");
    assert!((anchor_utm[0] - CENTER[0]).abs() < 1e-3 && (anchor_utm[1] - CENTER[1]).abs() < 1e-3);
    assert_near(
        anchor_marker(groups[0]),
        frame_local(anchor_utm, c, m, mw, mh),
        "main (EPSG:32632, fit)",
    );
    // Locator: Web Mercator at 1:50 000 000 about 10° E 50° N.
    let lm = 50_000_000.0 * 0.0254 / 72.0;
    let lc = project_point(10.0, 50.0, "EPSG:3857");
    let anchor_merc = project_point(11.0, 47.0, "EPSG:3857");
    assert_near(
        anchor_marker(groups[1]),
        frame_local(anchor_merc, lc, lm, lw, lh),
        "locator (EPSG:3857, fixed)",
    );

    // Each frame's map is the map view's scene in its CRS: the same query
    // windows and clamps. The locator's is world-scale Web Mercator, its
    // window into WGS 84 clamped to the world as the map view clamps it.
    for (g, node) in groups.iter().zip(&project.pages[0].items) {
        let ArtKind::Frame { w, h, view, .. } = &node.kind else {
            panic!()
        };
        let crs = view.crs.clone().unwrap();
        let mut in_crs = project.clone();
        in_crs.crs = crs.clone();
        let degrees = carto_data::geographic_degrees_per_unit(&crs.to_auth_string());
        let vp = carto_render::page::frame::frame_viewport(view, *w, *h, degrees);
        let mut map = carto_render::build_scene(&db, &in_crs, &vp).unwrap().root;
        map.clip = match &g.items[1] {
            Item::Group(drawn) => drawn.clip.clone(),
            other => panic!("{other:?}"),
        };
        assert_eq!(Item::Group(map), g.items[1], "{}", node.name);
    }
    let locator_vp = {
        let ArtKind::Frame { w, h, view, .. } = &project.pages[0].items[1].kind else {
            panic!()
        };
        carto_render::page::frame::frame_viewport(view, *w, *h, None)
    };
    let window = carto_data::layer_window(
        carto_render::query_rect(&locator_vp.extent),
        "EPSG:4326",
        "EPSG:3857",
    )
    .expect("a Web Mercator window maps into WGS 84");
    assert!(
        window.min_x >= -180.0 && window.max_x <= 180.0 && window.min_y >= -90.0,
        "{window:?}"
    );

    // An off-zone EPSG:32632 fit, 2000 km wide about the zone's centre,
    // reaches far past the zone's valid area: its layers read the windows
    // the map view would (`layer_window` falls back to the whole table
    // where the samples do not round-trip) and nothing page-specific
    // clamps them, so the frame's map is the map view's scene again.
    {
        let mut wide = project.clone();
        let ArtKind::Frame { w, h, view, .. } = &mut wide.pages[0].items[0].kind else {
            panic!()
        };
        view.fit_extent = Some([-500_000.0, 4_200_000.0, 1_500_000.0, 6_200_000.0]);
        let (w, h, view) = (*w, *h, view.clone());
        let dl = compile_page(&wide, Some(&db), page, &PageCompileOptions::default()).unwrap();
        let mut in_crs = wide.clone();
        in_crs.crs = Crs::Epsg { code: 32632 };
        let vp = carto_render::page::frame::frame_viewport(&view, w, h, None);
        let mut map = carto_render::build_scene(&db, &in_crs, &vp).unwrap().root;
        let Item::Group(drawn) = &frames(&dl)[0].items[1] else {
            panic!()
        };
        map.clip = drawn.clip.clone();
        assert_eq!(&map, drawn, "off-zone EPSG:32632");
        assert!(
            !drawn.items.is_empty(),
            "the off-zone frame draws its layers"
        );
        assert_eq!(frames(&dl)[1], groups[1], "the locator is unchanged");
    }

    // Changing the main frame's CRS (to EPSG:3035, its fit reprojected) or
    // only its fit leaves the locator exactly as it was, in the list and in
    // the pixels.
    let dpi = 72.0;
    let a2 = project.page(page).unwrap().clone();
    let (before_rgba, width, _) = raster(&dl, &a2, dpi);
    let locator_box = project.pages[0].items[1].page_bounds();
    let locator_pixels = crop(&before_rgba, width, dpi, locator_box);
    let laea = |p: [f64; 2]| {
        let ll = carto_data::transform_points(&[p], "EPSG:32632", "EPSG:4326")[0].unwrap();
        project_point(ll[0], ll[1], "EPSG:3035")
    };
    let corners = [[x0, y0], [x1, y0], [x1, y1], [x0, y1]].map(laea);
    let fit_3035 = [
        corners.iter().map(|p| p[0]).fold(f64::INFINITY, f64::min),
        corners.iter().map(|p| p[1]).fold(f64::INFINITY, f64::min),
        corners
            .iter()
            .map(|p| p[0])
            .fold(f64::NEG_INFINITY, f64::max),
        corners
            .iter()
            .map(|p| p[1])
            .fold(f64::NEG_INFINITY, f64::max),
    ];
    for (crs, fit) in [
        (Crs::Epsg { code: 3035 }, fit_3035),
        (
            Crs::Epsg { code: 32632 },
            [x0 - 2_000.0, y0, x1 + 2_000.0, y1],
        ),
    ] {
        let ArtKind::Frame { view, .. } = &mut project.pages[0].items[0].kind else {
            panic!()
        };
        view.crs = Some(crs.clone());
        view.fit_extent = Some(fit);
        let after =
            compile_page(&project, Some(&db), page, &PageCompileOptions::default()).unwrap();
        let a = frames(&after);
        assert_ne!(a[0], groups[0], "{crs:?}: the main frame changed");
        assert_eq!(a[1], groups[1], "{crs:?}: the locator did not");
        // The anchor is where the new CRS and fit put it.
        let auth = crs.to_auth_string();
        let m = ((fit[2] - fit[0]) / mw).max((fit[3] - fit[1]) / mh);
        let c = [(fit[0] + fit[2]) / 2.0, (fit[1] + fit[3]) / 2.0];
        assert_near(
            anchor_marker(a[0]),
            frame_local(project_point(11.0, 47.0, &auth), c, m, mw, mh),
            &auth,
        );
        let (rgba, w, _) = raster(&after, &a2, dpi);
        assert!(
            crop(&rgba, w, dpi, locator_box) == locator_pixels,
            "{crs:?}: the locator's pixels changed"
        );
        assert_ne!(rgba, before_rgba, "{crs:?}: the page changed");
    }
}
