//! Dynamic legends on pages (#856) drawn with their map: a frame showing
//! a small synthetic layer set (a lake, a road, towns and population
//! classes around 11° E 47° N, in an in-memory database; owner decision
//! D-3) and a two-column legend of every rule, each sample drawn by the
//! scene's own symbol drawer, at 150 dpi: the golden
//! `page-a4-legend-150dpi`. Its SVG holds each sample's path and a `<text>`
//! per label. A test passes, with a note, when DuckDB's spatial extension
//! cannot be loaded.

use std::path::{Path, PathBuf};

use carto_core::art::{
    Appearance, ArtKind, ArtNode, AttributionTextStyle, FontSpec, FrameView, LegendPolicy,
    PT_PER_MM, Page, PageId, PageSize, Paint, Stroke, TextAlign,
};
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

const TOWNS: &str = r#"{"type":"FeatureCollection","features":[
  {"type":"Feature","properties":{"name":"Alpha"},"geometry":{"type":"Point","coordinates":[11.009,47.0065]}},
  {"type":"Feature","properties":{"name":"Beta"},"geometry":{"type":"Point","coordinates":[10.975,47.012]}}
]}"#;

/// Three districts with a population each, for the class rules and the
/// ramp.
const DISTRICTS: &str = r#"{"type":"FeatureCollection","features":[
  {"type":"Feature","properties":{"pop":800},"geometry":{"type":"Polygon","coordinates":[
    [[10.975,46.9885],[10.99,46.9885],[10.99,46.9935],[10.975,46.9935],[10.975,46.9885]]]}},
  {"type":"Feature","properties":{"pop":4000},"geometry":{"type":"Polygon","coordinates":[
    [[11.0,46.9885],[11.015,46.9885],[11.015,46.9935],[11.0,46.9935],[11.0,46.9885]]]}},
  {"type":"Feature","properties":{"pop":12000},"geometry":{"type":"Polygon","coordinates":[
    [[11.025,46.9885],[11.04,46.9885],[11.04,46.9935],[11.025,46.9935],[11.025,46.9885]]]}}
]}"#;

const LAKE_STYLE: &str = r##"{"rules": [{"name": "Lake", "symbol": {"layers": [
  {"type": "fill", "color": "#b3d9f2"},
  {"type": "stroke", "color": "#4a90c2", "width": 0.75}]}}]}"##;

const ROAD_STYLE: &str = r##"{"rules": [{"name": "Main road", "symbol": {"layers": [
  {"type": "stroke", "color": "#7a4b1e", "width": 2.5},
  {"type": "stroke", "color": "#f4c26b", "width": 1.25}]}}]}"##;

const TOWN_STYLE: &str = r##"{"rules": [
  {"name": "Town", "symbol": {"layers": [
    {"type": "marker", "shape": "circle", "size": 5, "fill": "#e53935",
     "stroke": {"color": "#ffffff", "width": 0.75}}]}},
  {"name": "Names", "symbol": {"layers": [
    {"type": "label", "text": {"sql": "name"}, "size": 9, "color": "#1a237e",
     "font": {"family": "Helvetica"}, "placement": {"type": "point"}}]}}]}"##;

const DISTRICT_STYLE: &str = r##"{"rules": [
  {"name": "Under 1000", "filter": "pop < 1000", "symbol": {"layers": [
    {"type": "fill", "color": "#edf8e9"}, {"type": "stroke", "color": "#74c476", "width": 0.5}]}},
  {"name": "1000 to 10000", "filter": "pop >= 1000 AND pop < 10000", "symbol": {"layers": [
    {"type": "hatch", "color": "#31a354", "width": 0.5, "spacing": 3, "angle_deg": 45},
    {"type": "stroke", "color": "#31a354", "width": 0.5}]}},
  {"name": "10000 or more", "filter": "pop >= 10000", "symbol": {"layers": [
    {"type": "fill", "color": "#006d2c", "gradient": {"kind": {"type": "linear", "angle_deg": 0},
      "stops": [{"offset": 0, "color": "#31a354"}, {"offset": 1, "color": "#006d2c"}]}}]}},
  {"name": "Population density", "max_scale": 1, "symbol": {"layers": [
    {"type": "fill", "color": {"sql": "color_ramp('viridis', pop / 12000)"}}]}}]}"##;

fn golden_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/golden")
}

fn database(test: &str) -> Option<Database> {
    let db = match Database::open_in_memory() {
        Ok(db) => db,
        Err(e) => {
            eprintln!("skipped {test}: spatial extension unavailable ({e})");
            return None;
        }
    };
    let dir = tempfile::tempdir().unwrap();
    for (table, geojson) in [
        ("lake", LAKE),
        ("road", ROAD),
        ("towns", TOWNS),
        ("districts", DISTRICTS),
    ] {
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

fn mm(x: f64, y: f64) -> [f64; 6] {
    [1.0, 0.0, 0.0, 1.0, x * PT_PER_MM, y * PT_PER_MM]
}

/// An A4 page in EPSG:32632: a 1:25 000 frame at (20 mm, 20 mm) and below
/// it a two-column legend of every rule.
fn legend_page() -> (Project, PageId) {
    let mut project = Project::new("Legend");
    project.crs = Crs::Epsg { code: 32632 };
    project.layers = vec![
        layer("districts", DISTRICT_STYLE),
        layer("lake", LAKE_STYLE),
        layer("road", ROAD_STYLE),
        layer("towns", TOWN_STYLE),
    ];
    let mut page = Page::new("A4", PageSize::A4.size_pt(false));
    let mut frame = ArtNode::new(
        "Map",
        ArtKind::Frame {
            w: 170.0 * PT_PER_MM,
            h: 110.0 * PT_PER_MM,
            view: FrameView::fixed(CENTER, 25_000.0),
            clip: true,
        },
    );
    frame.transform = mm(20.0, 20.0);
    frame.appearance = Appearance::fill(Paint::solid(Color::rgb(0xf7, 0xf4, 0xec)))
        .with_stroke(Some(Stroke::solid(Color::BLACK, 0.75)));
    let mut legend = ArtNode::new(
        "Legend",
        ArtKind::Legend {
            overrides: Default::default(),
            frame: frame.id,
            entries_policy: LegendPolicy::AllRules,
            columns: 2,
            max_height_pt: None,
            heading: Some("Legend".into()),
            text_style: AttributionTextStyle {
                font: FontSpec::new("Helvetica", 9.0),
                align: TextAlign::Left,
                tracking_pt: 0.0,
            },
        },
    );
    legend.transform = mm(20.0, 140.0);
    legend.appearance = Appearance::fill(Paint::solid(Color::rgb(0x22, 0x22, 0x22)));
    page.items = vec![frame, legend];
    let id = page.id;
    project.pages.push(page);
    (project, id)
}

/// The golden page at 150 dpi: the map, and its legend's seven samples in
/// two columns (a hatch, a gradient, a cased road, a marker with its
/// outline and a viridis ramp bar among them), the label-only rule left
/// out with a warning.
#[test]
fn a4_page_with_a_legend_at_150_dpi() {
    let Some(db) = database("a4_page_with_a_legend_at_150_dpi") else {
        return;
    };
    let (project, page) = legend_page();
    let dl = compile_page(&project, Some(&db), page, &PageCompileOptions::default()).unwrap();
    assert!(
        dl.warnings
            .iter()
            .any(|w| w.contains("rule “Names” of layer “towns” draws only labels")),
        "{:?}",
        dl.warnings
    );
    let [w, h] = output_size(project.page(page).unwrap(), false);
    let scale = 150.0 / 72.0;
    let (width, height) = ((w * scale).round() as u32, (h * scale).round() as u32);
    let mut rgba = Vec::new();
    carto_render::render_tiled(
        &dl,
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
    assert_eq!((width, height), (1240, 1754));
    golden::assert_png(&golden_dir(), "page-a4-legend-150dpi", &rgba, width, height);

    // The SVG of the same list: a `<text>` per label and each sample's
    // geometry as paths in the legend's group.
    let svg = carto_render::svg::write_svg_page(
        &dl,
        [w, h],
        Some(Color::WHITE),
        &carto_render::SvgOptions::default(),
    )
    .unwrap()
    .svg;
    let doc = roxmltree::Document::parse(&svg).unwrap();
    let legend = doc
        .descendants()
        .find(|n| n.has_tag_name("g") && n.attribute("data-name") == Some("Legend"))
        .expect("the legend's group");
    let texts: Vec<String> = legend
        .descendants()
        .filter(|n| n.has_tag_name("text"))
        .map(|n| {
            n.descendants()
                .filter(|d| d.is_text())
                .filter_map(|d| d.text())
                .collect()
        })
        .collect();
    assert_eq!(
        texts,
        [
            "Legend",
            "Under 1000",
            "1000 to 10000",
            "10000 or more",
            "Population density",
            "Lake",
            "Main road",
            "Town"
        ]
    );
    for label in &texts[1..] {
        let sample = legend
            .descendants()
            .find(|n| n.has_tag_name("g") && n.attribute("data-name") == Some(label.as_str()))
            .unwrap_or_else(|| panic!("no sample group for {label}"));
        assert!(
            sample
                .descendants()
                .any(|n| n.has_tag_name("path") && n.attribute("d").is_some_and(|d| !d.is_empty())),
            "{label}'s sample has no path"
        );
    }
}
