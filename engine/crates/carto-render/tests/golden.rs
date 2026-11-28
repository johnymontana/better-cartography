//! Golden-image tests of the raster backend, the regression net for every
//! backend since they all draw the same display list (ADR 0002).
//!
//! Each scene imports small inline GeoJSON into an in-memory database,
//! styles it with the default symbols (the ramp scene with style SQL that
//! DuckDB evaluates per feature, the gradients scene with linear and radial
//! gradient fills and strokes, one stop colour from SQL, the rules scene
//! with scale-ranged rules and symbol levels, at three zooms, the labels
//! scenes with label layers in Helvetica: point, line and polygon
//! placement, labels kept off filled obstacle polygons, a polygon's name
//! curved along it), renders 320×200 pixels on white and compares the
//! result with
//! `tests/golden/<scene>.png` through `carto-testkit`. The SVG writer's
//! output for the same display list is compared, normalized, with
//! `tests/golden/<scene>.svg`. Rewrite the references with
//! `UPDATE_GOLDEN=1 cargo test -p carto-render --test golden`, and look at
//! them before committing. The projection corpus at the end (#12) draws
//! Natural Earth's countries and rivers instead, from `make fixtures`, and
//! is compared as PNG only. The raster scenes (#212) draw rasters written
//! by GDAL in the test (`carto_data::raster::test_rasters`) under a vector
//! outline; their SVG snapshots hold the embedded image's place, not its
//! bytes.
//!
//! The calibration tests after the first scenes pin [`golden::THRESHOLD`]:
//! a stroke one pixel wider, a missing marker or a missing label fails;
//! sub-pixel
//! anti-aliasing jitter and the Metal backend's anti-aliasing do not.

use std::path::{Path, PathBuf};

use carto_core::display_list::{BlendMode, DisplayList, Group, Item, PathCmd, TextItem};
use carto_core::{
    Bbox, Color, Crs, Expr, LabelObstacle, Layer, LayerKind, Project, StrokeSymbol, SymbolLayer,
    VectorSource, VectorStyle,
};
use carto_data::Database;
use carto_render::{
    RenderError, SceneOptions, SvgOptions, Viewport, build_scene_with, render_rgba, text_quads,
    write_svg,
};
use carto_testkit::golden::{self, THRESHOLD};

const WIDTH: u32 = 320;
const HEIGHT: u32 = 200;

/// A polygon with a hole, and a multipolygon of three islands.
const POLYGONS: &str = r#"{"type":"FeatureCollection","features":[
  {"type":"Feature","properties":{"name":"ring"},"geometry":{"type":"Polygon","coordinates":[
    [[2,2],[18,3],[20,16],[10,21],[1,14],[2,2]],
    [[7,7],[7,13],[13,13],[13,7],[7,7]]]}},
  {"type":"Feature","properties":{"name":"islands"},"geometry":{"type":"MultiPolygon","coordinates":[
    [[[24,4],[32,2],[36,8],[30,12],[24,4]]],
    [[[26,15],[34,14],[37,20],[29,22],[26,15]]],
    [[[38,2],[40,5],[37,6],[38,2]]]]}}
]}"#;

/// A zigzag drawn solid (miter joins at sharp angles).
const ROADS: &str = r#"{"type":"FeatureCollection","features":[
  {"type":"Feature","properties":{"name":"road"},"geometry":{"type":"LineString","coordinates":
    [[1,1],[10,9],[20,5],[30,13],[39,7]]}}
]}"#;

/// A second line, drawn dashed.
const TRAILS: &str = r#"{"type":"FeatureCollection","features":[
  {"type":"Feature","properties":{"name":"trail"},"geometry":{"type":"LineString","coordinates":
    [[3,22],[12,17],[22,22],[32,16],[38,21]]}}
]}"#;

/// Three points: in the polygon's hole, on its fill, on an island.
const POINTS: &str = r#"{"type":"FeatureCollection","features":[
  {"type":"Feature","properties":{"name":"a"},"geometry":{"type":"Point","coordinates":[10,10]}},
  {"type":"Feature","properties":{"name":"b"},"geometry":{"type":"Point","coordinates":[16,8]}},
  {"type":"Feature","properties":{"name":"c"},"geometry":{"type":"Point","coordinates":[30,17]}}
]}"#;

/// Six districts with a `pop` of 0 to 100 in a 3 × 2 grid, and one with no
/// `pop` over the middle of the grid, which the ramp scene's filter drops.
const DISTRICTS: &str = r#"{"type":"FeatureCollection","features":[
  {"type":"Feature","properties":{"pop":0},"geometry":{"type":"Polygon","coordinates":[[[0,0],[12,0],[12,10],[0,10],[0,0]]]}},
  {"type":"Feature","properties":{"pop":20},"geometry":{"type":"Polygon","coordinates":[[[14,0],[26,0],[26,10],[14,10],[14,0]]]}},
  {"type":"Feature","properties":{"pop":40},"geometry":{"type":"Polygon","coordinates":[[[28,0],[40,0],[40,10],[28,10],[28,0]]]}},
  {"type":"Feature","properties":{"pop":60},"geometry":{"type":"Polygon","coordinates":[[[0,12],[12,12],[12,22],[0,22],[0,12]]]}},
  {"type":"Feature","properties":{"pop":80},"geometry":{"type":"Polygon","coordinates":[[[14,12],[26,12],[26,22],[14,22],[14,12]]]}},
  {"type":"Feature","properties":{"pop":100},"geometry":{"type":"Polygon","coordinates":[[[28,12],[40,12],[40,22],[28,22],[28,12]]]}},
  {"type":"Feature","properties":{"pop":null},"geometry":{"type":"Polygon","coordinates":[[[16,6],[24,6],[24,16],[16,16],[16,6]]]}}
]}"#;

/// The ramp scene's style, every property and the filter SQL (#8): a
/// viridis fill by `pop`, a stroke whose colour steps from white to black
/// at 50 and whose width grows from 0.5 to 3 points.
const RAMP_STYLE: &str = r##"{"rules": [{"name": "pop", "filter": "pop IS NOT NULL",
  "symbol": {"layers": [
    {"type": "fill", "color": {"sql": "color_ramp('viridis', pop / 100)"}},
    {"type": "stroke", "color": {"sql": "step(pop, '#ffffff', 50, '#000000')"},
     "width": {"sql": "interpolate_linear(pop, 0, 0.5, 100, 3)"}}]}}]}"##;

/// The gradients scene's polygon style (#208): the ring a lake, filled
/// light to dark blue from bottom to top over a fallback colour; the
/// islands with a radial fill whose centre colour comes from SQL.
const GRADIENT_POLYGONS: &str = r##"{"rules": [
  {"name": "lake", "filter": "name = 'ring'", "symbol": {"layers": [
    {"type": "fill", "color": "#90caf9", "gradient": {"kind": {"type": "linear", "angle_deg": 90},
     "stops": [{"offset": 0, "color": "#bbdefb"}, {"offset": 1, "color": "#1e88e5"}]}},
    {"type": "stroke", "color": "#1565c0", "width": 0.8}]}},
  {"name": "islands", "filter": "name = 'islands'", "symbol": {"layers": [
    {"type": "fill", "color": "#a5d6a7", "gradient": {"kind": {"type": "radial"},
     "stops": [{"offset": 0, "color": {"sql": "CASE WHEN name = 'islands' THEN '#fff59d' END"}},
               {"offset": 1, "color": "#2e7d32"}]}}]}}]}"##;

/// The gradients scene's road: a 3 pt line from red to indigo, left to
/// right.
const GRADIENT_ROADS: &str = r##"{"rules": [{"name": "road", "symbol": {"layers": [
  {"type": "stroke", "color": "#000000", "width": 3, "gradient": {"kind": {"type": "linear", "angle_deg": 0},
   "stops": [{"offset": 0, "color": "#e53935"}, {"offset": 0.5, "color": "#fdd835"},
             {"offset": 1, "color": "#3949ab"}]}}]}}]}"##;

/// The blend scene's polygons (#875): a light blue fill.
const BLEND_POLYGONS: &str = r##"{"rules": [{"name": "fill", "symbol": {"layers": [
  {"type": "fill", "color": "#4fc3f7"}]}}]}"##;

/// The blend scene's road: a wide amber line.
const BLEND_ROADS: &str = r##"{"rules": [{"name": "road", "symbol": {"layers": [
  {"type": "stroke", "color": "#ffb300", "width": 6}]}}]}"##;

/// The blend scene's trail: a purple line.
const BLEND_TRAILS: &str = r##"{"rules": [{"name": "trail", "symbol": {"layers": [
  {"type": "stroke", "color": "#7e57c2", "width": 4}]}}]}"##;

/// A small road network for the rules scene (#9): a motorway, a primary
/// road and two residential streets. Around the middle of the extent the
/// motorway, the primary and Elm Street cross each other; Oak Street crosses
/// the other two further east.
const STREETS: &str = r#"{"type":"FeatureCollection","features":[
  {"type":"Feature","properties":{"name":"A1","highway":"motorway"},"geometry":{"type":"LineString","coordinates":
    [[1,3],[14,8],[26,13],[39,19]]}},
  {"type":"Feature","properties":{"name":"High Street","highway":"primary"},"geometry":{"type":"LineString","coordinates":
    [[1,17],[15,14],[27,9],[39,6]]}},
  {"type":"Feature","properties":{"name":"Elm Street","highway":"residential"},"geometry":{"type":"LineString","coordinates":
    [[16,1],[18,11],[21,21]]}},
  {"type":"Feature","properties":{"name":"Oak Street","highway":"residential"},"geometry":{"type":"LineString","coordinates":
    [[31,1],[30,10],[33,21]]}}
]}"#;

/// The rules scene's style (#9): cased streets when zoomed in (up to
/// 1 : 20 M), only the primary road as a thin line from there to
/// 1 : 80 M, and a cased motorway at every scale. With symbol levels every
/// casing is drawn under every fill, so junctions read as at grade.
const RULES_STYLE: &str = r##"{"symbol_levels": true, "rules": [
  {"name": "streets", "filter": "highway <> 'motorway'", "max_scale": 2e7,
   "symbol": {"layers": [
     {"type": "stroke", "color": "#78909c", "width": 7},
     {"type": "stroke", "color": "#ffffff", "width": 5}]}},
  {"name": "primary overview", "filter": "highway = 'primary'", "min_scale": 2e7, "max_scale": 8e7,
   "symbol": {"layers": [
     {"type": "stroke", "color": "#78909c", "width": 1.5}]}},
  {"name": "motorway", "filter": "highway = 'motorway'",
   "symbol": {"layers": [
     {"type": "stroke", "color": "#bf360c", "width": 9},
     {"type": "stroke", "color": "#ffb74d", "width": 6}]}}]}"##;

/// Towns around the polygons for the obstacles scene (#106): one in the
/// ring's hole, the others just off the shores, where their first choice
/// of label position (north-east) would lie over a polygon.
const TOWNS: &str = r#"{"type":"FeatureCollection","features":[
  {"type":"Feature","properties":{"name":"Hole"},"geometry":{"type":"Point","coordinates":[10,10]}},
  {"type":"Feature","properties":{"name":"Shore"},"geometry":{"type":"Point","coordinates":[21.5,3.5]}},
  {"type":"Feature","properties":{"name":"Bay"},"geometry":{"type":"Point","coordinates":[23,17.5]}},
  {"type":"Feature","properties":{"name":"Cape"},"geometry":{"type":"Point","coordinates":[36.5,11]}}
]}"#;

/// The markers scene's points (#206): one of each shape along the top, and
/// four triangles below them that a `BEARING` column turns.
const SHAPES: &str = r#"{"type":"FeatureCollection","features":[
  {"type":"Feature","properties":{"shape":"circle","BEARING":0},"geometry":{"type":"Point","coordinates":[3,19]}},
  {"type":"Feature","properties":{"shape":"square","BEARING":0},"geometry":{"type":"Point","coordinates":[7,19]}},
  {"type":"Feature","properties":{"shape":"triangle","BEARING":0},"geometry":{"type":"Point","coordinates":[11,19]}},
  {"type":"Feature","properties":{"shape":"diamond","BEARING":0},"geometry":{"type":"Point","coordinates":[15,19]}},
  {"type":"Feature","properties":{"shape":"cross","BEARING":0},"geometry":{"type":"Point","coordinates":[19,19]}},
  {"type":"Feature","properties":{"shape":"x","BEARING":0},"geometry":{"type":"Point","coordinates":[23,19]}},
  {"type":"Feature","properties":{"shape":"star","BEARING":0},"geometry":{"type":"Point","coordinates":[27,19]}},
  {"type":"Feature","properties":{"shape":"bar","BEARING":0},"geometry":{"type":"Point","coordinates":[31,19]}},
  {"type":"Feature","properties":{"shape":"turned","BEARING":0},"geometry":{"type":"Point","coordinates":[4,13]}},
  {"type":"Feature","properties":{"shape":"turned","BEARING":45},"geometry":{"type":"Point","coordinates":[9,13]}},
  {"type":"Feature","properties":{"shape":"turned","BEARING":90},"geometry":{"type":"Point","coordinates":[14,13]}},
  {"type":"Feature","properties":{"shape":"turned","BEARING":200},"geometry":{"type":"Point","coordinates":[19,13]}}
]}"#;

/// The SVG markers scene's pin (#207): a body in two colours with a dark
/// outline, 10 × 16, its tip at the bottom.
const PIN_SVG: &str = r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 10 16">
  <path d="M5 0.5a4.5 4.5 0 0 1 4.5 4.5c0 3.6-4.5 10.5-4.5 10.5S0.5 8.6 0.5 5A4.5 4.5 0 0 1 5 0.5z"
    fill="#1e88e5" stroke="#0d47a1" stroke-width="1"/>
  <circle cx="5" cy="5" r="2" fill="#ffffff"/>
</svg>"##;

/// An arrow pointing right, 12 × 8, for SVG markers along lines.
const ARROW_SVG: &str = r##"<svg xmlns="http://www.w3.org/2000/svg" width="12" height="8">
  <path d="M0 2h7V0l5 4-5 4V6H0z" fill="#6a1b9a"/>
</svg>"##;

/// The assets every golden scene is built with.
fn assets() -> carto_core::Assets {
    let mut assets = carto_core::Assets::new();
    assets.add("pin.svg", PIN_SVG.as_bytes().to_vec()).unwrap();
    assets
        .add("arrow.svg", ARROW_SVG.as_bytes().to_vec())
        .unwrap();
    let mut rgba = vec![0u8; 8 * 8 * 4];
    for y in 0..8 {
        for x in 0..8 {
            let color = if (x / 4 + y / 4) % 2 == 0 {
                [232, 218, 179, 255]
            } else {
                [250, 243, 219, 255]
            };
            rgba[(y * 8 + x) * 4..(y * 8 + x + 1) * 4].copy_from_slice(&color);
        }
    }
    let mut png = carto_render::PngWriter::new(Vec::new(), 8, 8, true, 72.0).unwrap();
    png.write_strip(&carto_render::Strip {
        y: 0,
        width: 8,
        height: 8,
        depth: carto_render::SampleDepth::Eight,
        rgba,
    })
    .unwrap();
    assets.add("checker.png", png.finish().unwrap()).unwrap();
    assets.add("dots.svg",br##"<svg xmlns="http://www.w3.org/2000/svg" width="8" height="8"><rect width="8" height="8" fill="#e8f5e9"/><circle cx="4" cy="4" r="1" fill="#558b2f"/></svg>"##.to_vec()).unwrap();
    assets
}

/// `carto_render::build_scene` with the golden [`assets`].
fn build_scene(
    db: &Database,
    project: &Project,
    vp: &Viewport,
) -> Result<DisplayList, RenderError> {
    let options = SceneOptions {
        assets: assets(),
        ..SceneOptions::default()
    };
    build_scene_with(db, project, vp, options)
}

/// The SVG markers scene's styles (#207): the pin in its own colours at
/// the points, recoloured red and turned by `BEARING` at the shapes'
/// points, at the parcel's pole over its fill, and arrows aligned along
/// the railway.
fn svg_markers_styles() -> [VectorStyle; 4] {
    let style = |layers: serde_json::Value| {
        let json = serde_json::json!({"rules": [{"name": "r", "symbol": {"layers": layers}}]});
        VectorStyle::from_json(&json.to_string()).unwrap()
    };
    [
        style(serde_json::json!([{"type": "svg_marker", "asset": "pin.svg", "size": 16}])),
        style(
            serde_json::json!([{"type": "svg_marker", "asset": "pin.svg", "size": 12,
            "fill": "#e53935", "stroke": "#000000", "rotation": {"sql": "BEARING"}}]),
        ),
        style(serde_json::json!([
            {"type": "fill", "color": "#c8e6c9"},
            {"type": "stroke", "color": "#2e7d32", "width": 1},
            {"type": "svg_marker", "asset": "pin.svg", "size": 20}])),
        style(serde_json::json!([
            {"type": "stroke", "color": "#9e9e9e", "width": 1},
            {"type": "svg_marker", "asset": "arrow.svg", "size": 9,
             "placement": {"type": "interval", "spacing": 24, "offset": 12, "align": true}}])),
    ]
}

/// A railway along the bottom of the markers scene.
const RAIL: &str = r#"{"type":"FeatureCollection","features":[
  {"type":"Feature","properties":{"name":"rail"},"geometry":{"type":"LineString","coordinates":
    [[1,3],[12,8],[24,2],[38,6]]}}
]}"#;

/// A parcel for the markers scene: a ring marked at each vertex and at its
/// pole.
const PARCEL: &str = r#"{"type":"FeatureCollection","features":[
  {"type":"Feature","properties":{"name":"parcel"},"geometry":{"type":"Polygon","coordinates":
    [[[26,10],[38,11],[37,17],[30,16],[26,10]]]}}
]}"#;

/// The markers scene's styles (#206): every shape at 8 pt, triangles turned
/// by `BEARING`; the railway look (a dark line, white dashes over it, bars
/// aligned across it every 12 pt), all offset 3 pt and smoothed twice (#253),
/// with symbol levels; the parcel's
/// vertices and its pole.
fn markers_styles() -> [VectorStyle; 3] {
    let shapes = [
        "circle", "square", "triangle", "diamond", "cross", "x", "star", "bar",
    ];
    let mut rules: Vec<serde_json::Value> = shapes
        .iter()
        .map(|shape| {
            serde_json::json!({"name": shape, "filter": format!("shape = '{shape}'"),
                "symbol": {"layers": [{"type": "marker", "shape": shape, "size": 8,
                    "fill": "#e53935", "stroke": {"color": "#1a237e", "width": 0.75}}]}})
        })
        .collect();
    rules.push(
        serde_json::json!({"name": "turned", "filter": "shape = 'turned'",
        "symbol": {"layers": [{"type": "marker", "shape": "triangle", "size": 12,
            "fill": "#43a047", "rotation": {"sql": "BEARING"}}]}}),
    );
    let shapes = serde_json::json!({ "rules": rules });
    let rail = serde_json::json!({"symbol_levels": true, "rules": [{"name": "rail",
        "symbol": {"layers": [
            {"type": "stroke", "color": "#37474f", "width": 3, "offset": 3, "smooth": 2},
            {"type": "stroke", "color": "#ffffff", "width": 1.6, "dash": [6, 6], "offset": 3, "smooth": 2},
            {"type": "marker", "shape": "bar", "size": 5, "fill": "#37474f", "offset": 3, "smooth": 2,
             "placement": {"type": "interval", "spacing": 12, "align": true}}]}}]});
    let parcel = serde_json::json!({"rules": [{"name": "parcel", "symbol": {"layers": [
        {"type": "fill", "color": "#c8e6c9"},
        {"type": "stroke", "color": "#2e7d32", "width": 1},
        {"type": "marker", "shape": "square", "size": 5, "fill": "#2e7d32",
         "placement": {"type": "vertices"}},
        {"type": "marker", "shape": "star", "size": 12, "fill": "#fdd835",
         "stroke": {"color": "#2e7d32", "width": 0.75}}]}}]});
    [shapes, rail, parcel].map(|json| VectorStyle::from_json(&json.to_string()).unwrap())
}

/// The towns' style in the obstacles scene: markers, and 11 pt labels whose
/// halo takes its colour and width from SQL (#106).
const TOWNS_STYLE: &str = r##"{"rules": [{"name": "towns", "symbol": {"layers": [
  {"type": "marker", "shape": "circle", "size": 6, "fill": "#e53935",
   "stroke": {"color": "#ffffff", "width": 1}},
  {"type": "label", "text": {"sql": "name"}, "size": 11, "color": "#1a237e",
   "font": {"family": "Helvetica"},
   "halo": {"color": {"sql": "CASE WHEN name = 'Hole' THEN '#fff59d' ELSE '#ffffff' END"},
            "width": {"sql": "CASE WHEN name = 'Hole' THEN 2.5 ELSE 1.5 END"}},
   "placement": {"type": "point"}}]}}]}"##;

/// A crescent lake for the follow-shape scene (#106): an arch between radii
/// of 14° and 20° around (20° E, 2° S), from 20° to 160°.
fn crescent() -> String {
    let arc = |r: f64, from: f64, to: f64| -> Vec<String> {
        (0..=28)
            .map(|i| {
                let a = (from + (to - from) * f64::from(i) / 28.0).to_radians();
                format!("[{:.4},{:.4}]", 20.0 + r * a.cos(), -2.0 + r * a.sin())
            })
            .collect()
    };
    let mut ring = arc(20.0, 20.0, 160.0);
    ring.extend(arc(14.0, 160.0, 20.0));
    ring.push(ring[0].clone());
    format!(
        r#"{{"type":"FeatureCollection","features":[{{"type":"Feature",
        "properties":{{"name":"Crescent Lake"}},
        "geometry":{{"type":"Polygon","coordinates":[[{}]]}}}}]}}"#,
        ring.join(",")
    )
}

/// Lines for the strokes scene (#210), each drawn by its own rule of
/// [`STROKES_STYLE`].
const STROKES: &str = r#"{"type":"FeatureCollection","features":[
  {"type":"Feature","properties":{"name":"double"},"geometry":{"type":"LineString","coordinates":
    [[1,2],[8,8],[16,4],[22,9]]}},
  {"type":"Feature","properties":{"name":"river"},"geometry":{"type":"LineString","coordinates":
    [[1,14],[5,18],[9,13],[13,17],[17,12],[21,15]]}},
  {"type":"Feature","properties":{"name":"flow"},"geometry":{"type":"LineString","coordinates":
    [[24,12],[28,16],[33,14],[38,18]]}},
  {"type":"Feature","properties":{"name":"two-way"},"geometry":{"type":"LineString","coordinates":
    [[24,2],[29,6],[34,3],[39,7]]}},
  {"type":"Feature","properties":{"name":"dashed"},"geometry":{"type":"LineString","coordinates":
    [[2,22],[20,20],[38,23]]}}
]}"#;

/// The strokes scene's style (#210): a double line from two offset rules
/// that stays parallel through the bends, a smoothed river, a flow line
/// with a filled head, a two-way line with open heads and mitre joins,
/// and a dashed line with butt caps.
const STROKES_STYLE: &str = r##"{"rules": [
  {"name": "double left", "filter": "name = 'double'", "symbol": {"layers": [
    {"type": "stroke", "color": "#455a64", "width": 1, "offset": 1.5}]}},
  {"name": "double right", "filter": "name = 'double'", "symbol": {"layers": [
    {"type": "stroke", "color": "#455a64", "width": 1, "offset": -1.5}]}},
  {"name": "river", "filter": "name = 'river'", "symbol": {"layers": [
    {"type": "stroke", "color": "#1565c0", "width": 1.5, "smooth": 2}]}},
  {"name": "flow", "filter": "name = 'flow'", "symbol": {"layers": [
    {"type": "stroke", "color": "#c62828", "width": 1.5, "arrows": {"end": true}}]}},
  {"name": "two-way", "filter": "name = 'two-way'", "symbol": {"layers": [
    {"type": "stroke", "color": "#6a1b9a", "width": 1.2, "join": "miter",
     "arrows": {"start": true, "end": true, "size": 5, "closed": false}}]}},
  {"name": "dashed", "filter": "name = 'dashed'", "symbol": {"layers": [
    {"type": "stroke", "color": "#37474f", "width": 2.5, "dash": [6, 3], "cap": "butt"}]}}]}"##;

/// The labels scene's label layer for `placement`: `name` in 14 pt
/// Helvetica, which every Mac has (CI's runner included), with a white halo.
fn label_style(base: VectorStyle, placement: &str) -> VectorStyle {
    let label = format!(
        r##"{{"type": "label", "text": {{"sql": "name"}}, "size": 14, "color": "#1a237e",
            "font": {{"family": "Helvetica"}}, "halo": {{"color": "#ffffff", "width": 1.5}},
            "placement": {placement}}}"##
    );
    let mut style = base;
    style.rules[0]
        .symbol
        .layers
        .push(serde_json::from_str(&label).unwrap());
    style.validate().unwrap();
    style
}

const EQUAL_EARTH: Crs = Crs::Epsg { code: 8857 };

/// Every golden scene, by reference name.
const SCENES: [&str; 24] = [
    "polygons-3857",
    "fills-3857",
    "lines-3857",
    "strokes-3857",
    "points-3857",
    "all-8857",
    "ramp-8857",
    "gradients-8857",
    "blend-8857",
    "rules-3857",
    "markers-3857",
    "svg-markers-3857",
    "labels-8857",
    "labels-8857-obstacles",
    "labels-8857-follow-shape",
    "world-3857",
    "world-8857",
    "world-3035",
    "world-3413",
    "world-54030",
    "world-robin150",
    "presets-8857",
    "raster-4326-3857",
    "raster-rgb-8857",
];

/// The rasters the raster scenes draw, written once per test run into
/// Cargo's scratch directory for integration tests.
fn raster_fixture(name: &str) -> PathBuf {
    use carto_data::raster::test_rasters::{write_gradient, write_rgb};
    static WRITTEN: std::sync::Once = std::sync::Once::new();
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join("golden-rasters");
    WRITTEN.call_once(|| {
        std::fs::create_dir_all(&dir).unwrap();
        write_gradient(&dir.join("gradient.tif"));
        write_rgb(&dir.join("rgb.tif"));
    });
    dir.join(name)
}

/// The polygons as a white outline over a raster.
const OUTLINE_STYLE: &str = r##"{"rules": [{"name": "outline", "symbol": {"layers": [
  {"type": "stroke", "color": "#ffffff99", "width": 1.5}]}}]}"##;

/// A raster scene: the raster `file` with `style`, under the outline.
fn raster_layers(file: &str, style: carto_core::RasterStyle) -> Vec<Layer> {
    let source = carto_core::RasterSource::File {
        path: raster_fixture(file),
        managed: None,
    };
    vec![
        Layer::raster(file, source, style),
        layer("polygons", VectorStyle::from_json(OUTLINE_STYLE).unwrap()),
    ]
}

fn golden_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/golden")
}

/// An in-memory database holding the fixtures, or `None` (and the test
/// passes) when DuckDB's spatial extension cannot be loaded.
fn database(test: &str) -> Option<Database> {
    let db = match Database::open_in_memory() {
        Ok(db) => db,
        Err(e) => {
            eprintln!("skipped {test}: spatial extension unavailable ({e})");
            return None;
        }
    };
    let dir = tempfile::tempdir().unwrap();
    let crescent = crescent();
    for (table, geojson) in [
        ("polygons", POLYGONS),
        ("roads", ROADS),
        ("trails", TRAILS),
        ("points", POINTS),
        ("districts", DISTRICTS),
        ("streets", STREETS),
        ("towns", TOWNS),
        ("crescent", crescent.as_str()),
        ("shapes", SHAPES),
        ("rail", RAIL),
        ("parcel", PARCEL),
        ("strokes", STROKES),
    ] {
        let path = dir.path().join(format!("{table}.geojson"));
        std::fs::write(&path, geojson).unwrap();
        db.import_vector(&path, table).unwrap();
    }
    if has_natural_earth() {
        for (table, file) in NATURAL_EARTH {
            db.import_vector(&natural_earth_path(file), table).unwrap();
        }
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

fn dashed_line() -> VectorStyle {
    let mut style = VectorStyle::default_line();
    for symbol_layer in &mut style.rules[0].symbol.layers {
        if let SymbolLayer::Stroke(stroke) = symbol_layer {
            stroke.dash = Some(vec![4.0, 2.0]);
        }
    }
    style
}

fn scene(name: &str) -> Project {
    let polygons = || layer("polygons", VectorStyle::default_polygon());
    let roads = || layer("roads", VectorStyle::default_line());
    let trails = || layer("trails", dashed_line());
    let points = || layer("points", VectorStyle::default_point());
    let districts = || layer("districts", VectorStyle::from_json(RAMP_STYLE).unwrap());
    let streets = || layer("streets", VectorStyle::from_json(RULES_STYLE).unwrap());
    let (crs, layers) = match name {
        "polygons-3857" => (Crs::WEB_MERCATOR, vec![polygons()]),
        // Fine hatches use pale cartographic colours: at one pixel per point,
        // CPU coverage and Metal's samples differ along every diagonal.
        "fills-3857" => (Crs::WEB_MERCATOR,vec![layer("districts",VectorStyle::from_json(r##"{"symbol_levels":true,"rules":[
            {"name":"hatch","filter":"pop=0","symbol":{"layers":[{"type":"hatch","color":"#bcc6ca","width":0.7,"spacing":6,"angle_deg":45}]}},
            {"name":"cross","filter":"pop=20","symbol":{"layers":[{"type":"hatch","color":{"sql":"'#d8cebe'"},"width":{"sql":"0.5"},"spacing":6,"angle_deg":45,"cross":true,"background":{"sql":"'#fff8e1'"}}]}},
            {"name":"svg","filter":"pop=40","symbol":{"layers":[{"type":"pattern","asset":"dots.svg","scale":1}]}},
            {"name":"png","filter":"pop>=60","symbol":{"layers":[{"type":"pattern","asset":"checker.png","scale":1}]}},
            {"name":"outline","filter":"pop IS NOT NULL","symbol":{"layers":[{"type":"stroke","color":"#455a64","width":0.5}]}}
        ]}"##).unwrap())]),
        "lines-3857" => (Crs::WEB_MERCATOR, vec![roads(), trails()]),
        "strokes-3857" => (
            Crs::WEB_MERCATOR,
            vec![layer(
                "strokes",
                VectorStyle::from_json(STROKES_STYLE).unwrap(),
            )],
        ),
        "points-3857" => (Crs::WEB_MERCATOR, vec![points()]),
        "all-8857" => (EQUAL_EARTH, vec![polygons(), roads(), trails(), points()]),
        "ramp-8857" => (EQUAL_EARTH, vec![districts()]),
        "gradients-8857" => (
            EQUAL_EARTH,
            vec![
                layer(
                    "polygons",
                    VectorStyle::from_json(GRADIENT_POLYGONS).unwrap(),
                ),
                layer("roads", VectorStyle::from_json(GRADIENT_ROADS).unwrap()),
            ],
        ),
        // Blend modes and group opacity (#875): over the ramp's districts,
        // the polygons multiplied, a group at 0.6 opacity of the road
        // screened and the trail overlaid, the points darkened.
        "blend-8857" => {
            let with = |mut layer: Layer, blend: BlendMode| {
                layer.blend = blend;
                layer
            };
            let mut glaze = Layer::group(
                "glaze",
                vec![
                    with(
                        layer("roads", VectorStyle::from_json(BLEND_ROADS).unwrap()),
                        BlendMode::Screen,
                    ),
                    with(
                        layer("trails", VectorStyle::from_json(BLEND_TRAILS).unwrap()),
                        BlendMode::Overlay,
                    ),
                ],
            );
            glaze.opacity = 0.6;
            (
                EQUAL_EARTH,
                vec![
                    districts(),
                    with(
                        layer("polygons", VectorStyle::from_json(BLEND_POLYGONS).unwrap()),
                        BlendMode::Multiply,
                    ),
                    glaze,
                    with(points(), BlendMode::Darken),
                ],
            )
        }
        "rules-3857" => (Crs::WEB_MERCATOR, vec![streets()]),
        // Marker shapes, rotation and placement (#206).
        "markers-3857" => {
            let [shapes, rail, parcel] = markers_styles();
            (
                Crs::WEB_MERCATOR,
                vec![
                    layer("parcel", parcel),
                    layer("rail", rail),
                    layer("shapes", shapes),
                ],
            )
        }
        // SVG markers from the package's assets (#207).
        "svg-markers-3857" => {
            let [points, shapes, parcel, rail] = svg_markers_styles();
            (
                Crs::WEB_MERCATOR,
                vec![
                    layer("parcel", parcel),
                    layer("rail", rail),
                    layer("points", points),
                    layer("shapes", shapes),
                ],
            )
        }
        // Labels (#20): the polygons at their poles, the road along a
        // straight stretch between its sharp bends, the points beside their
        // markers.
        "labels-8857" => (
            EQUAL_EARTH,
            vec![
                layer(
                    "polygons",
                    label_style(VectorStyle::default_polygon(), r#"{"type": "polygon"}"#),
                ),
                layer(
                    "roads",
                    label_style(VectorStyle::default_line(), r#"{"type": "line"}"#),
                ),
                layer(
                    "points",
                    label_style(VectorStyle::default_point(), r#"{"type": "point"}"#),
                ),
            ],
        ),
        // Obstacle fills (#106): the polygons block the towns' labels over
        // their interiors, not only along their outlines; the town in the
        // ring's hole is labelled inside the hole.
        "labels-8857-obstacles" => (
            EQUAL_EARTH,
            vec![
                layer(
                    "polygons",
                    VectorStyle {
                        obstacle: LabelObstacle::Full,
                        ..VectorStyle::default_polygon()
                    },
                ),
                layer("towns", VectorStyle::from_json(TOWNS_STYLE).unwrap()),
            ],
        ),
        // Curved follow-shape (#106): the lake's name bends along its arc.
        // In 12 pt rather than 14: shifted by 0.3 px, glyphs rotated along a
        // curve change their anti-aliasing more than straight ones, by a
        // score that depends on the size (0.015 at 12 pt, 0.021 at 14 pt
        // against the threshold of 0.02; straight 14 pt text scores 0.013),
        // and `sub_pixel_jitter_passes` holds every scene to the threshold.
        "labels-8857-follow-shape" => {
            let mut style = label_style(
                VectorStyle::default_polygon(),
                r#"{"type": "polygon", "follow_shape": true}"#,
            );
            if let Some(SymbolLayer::Label(label)) = style.rules[0].symbol.layers.last_mut() {
                label.size = 12.0.into();
            }
            (EQUAL_EARTH, vec![layer("crescent", style)])
        }
        world if world.starts_with(WORLD) => (world_crs(world), world_layers()),
        PRESETS => (EQUAL_EARTH, preset_layers()),
        // The gradient through viridis (its range from the statistics),
        // warped from EPSG:4326.
        "raster-4326-3857" => (
            Crs::WEB_MERCATOR,
            raster_layers("gradient.tif", carto_core::RasterStyle::default()),
        ),
        // The RGB raster, warped into Equal Earth, levels brightened.
        "raster-rgb-8857" => {
            let mut style = carto_core::RasterStyle::default_for(3, None);
            if let carto_core::BandStyle::Rgb { levels, .. } = &mut style.bands {
                levels.gamma = 1.5;
            }
            (EQUAL_EARTH, raster_layers("rgb.tif", style))
        }
        _ => panic!("no scene {name}"),
    };
    let mut project = Project::new(name);
    project.crs = crs;
    project.layers = layers;
    project
}

/// The scene's data extent in its CRS, padded and fitted to the image.
fn viewport(db: &Database, project: &Project) -> Viewport {
    let target = project.crs.to_auth_string();
    let mut extent: Option<Bbox> = None;
    for layer in &project.layers {
        let LayerKind::Vector {
            source:
                VectorSource::Table {
                    table,
                    geometry_column,
                    crs,
                    ..
                },
            ..
        } = &layer.kind
        else {
            continue;
        };
        let e = db
            .extent_transformed(table, geometry_column, &crs.to_auth_string(), &target)
            .unwrap()
            .expect("the fixture has an extent");
        match &mut extent {
            Some(all) => all.expand_to_include(&e),
            None => extent = Some(e),
        }
    }
    Viewport::fit(extent.unwrap().padded(0.08), WIDTH, HEIGHT)
}

fn display_list(db: &Database, project: &Project, vp: &Viewport) -> DisplayList {
    let dl = build_scene(db, project, vp).unwrap();
    // A style DuckDB rejects still renders, with defaults and a warning. At
    // 320×200 not every place of the preset scene finds room for its
    // label, which it says.
    let expected = |w: &String| project.name == PRESETS && w.contains("found no room");
    assert!(dl.warnings.iter().all(expected), "{:?}", dl.warnings);
    dl
}

fn render(db: &Database, project: &Project, vp: &Viewport) -> Vec<u8> {
    let dl = display_list(db, project, vp);
    render_rgba(&dl, vp.width_px, vp.height_px, Some(Color::WHITE)).unwrap()
}

/// `dl` drawn as PNG against `<name>.png`, and written as SVG against
/// `<name>.svg`. The SVG uses the Illustrator profile, whose ids come from
/// layer names, so the snapshot does not change with the layers' random
/// UUIDs. The projection corpus is compared as PNG only: its SVG would be
/// about 200 KB of Natural Earth coordinates per scene, and it writes
/// nothing the inline scenes don't.
fn assert_golden(name: &str, dl: &DisplayList, vp: &Viewport) {
    let rgba = render_rgba(dl, vp.width_px, vp.height_px, Some(Color::WHITE)).unwrap();
    golden::assert_png(&golden_dir(), name, &rgba, WIDTH, HEIGHT);
    if name.starts_with(WORLD) || name == PRESETS {
        return;
    }
    let options = SvgOptions {
        illustrator: true,
        ..Default::default()
    };
    let svg = write_svg(dl, WIDTH, HEIGHT, Some(Color::WHITE), &options).unwrap();
    let svg = without_image_data(&svg.svg);
    if name.starts_with("mvt-") || name.starts_with("pmtiles-") {
        // GEOS may choose another start vertex for the same clipped polygon.
        // These fixtures have solid even-odd fills with no inherited strokes
        // or path references. Keep every coordinate, direction and attribute.
        carto_testkit::svg::assert_snapshot_cyclic_fills(&golden_dir(), name, &svg);
    } else {
        carto_testkit::svg::assert_snapshot(&golden_dir(), name, &svg);
    }
}

/// The SVG with each embedded PNG's base64 replaced by `…`, once it is
/// checked to be a PNG: the PNG references compare the pixels, within the
/// threshold, where the encoded bytes would change with GDAL's resampling.
fn without_image_data(svg: &str) -> String {
    use base64::Engine;
    const DATA: &str = "data:image/png;base64,";
    let mut out = String::with_capacity(svg.len());
    let mut rest = svg;
    while let Some(at) = rest.find(DATA) {
        let (before, after) = rest.split_at(at + DATA.len());
        let end = after.find('"').expect("the href ends");
        let png = base64::engine::general_purpose::STANDARD
            .decode(&after[..end])
            .expect("the image is base64");
        assert!(png.starts_with(b"\x89PNG"), "the image is a PNG");
        out.push_str(before);
        out.push('…');
        rest = &after[end..];
    }
    out.push_str(rest);
    out
}

fn assert_scene(name: &str) {
    if !available(name) {
        eprintln!("skipped {name}: run `make fixtures` for Natural Earth");
        return;
    }
    let Some(db) = database(name) else {
        return;
    };
    let project = scene(name);
    let vp = viewport(&db, &project);
    assert_golden(name, &display_list(&db, &project, &vp), &vp);
}

#[test]
fn polygons_3857() {
    assert_scene("polygons-3857");
}

#[test]
fn raster_4326_3857() {
    assert_scene("raster-4326-3857");
}

#[test]
fn raster_rgb_8857() {
    assert_scene("raster-rgb-8857");
}

/// A raster scene's SVG embeds its one image, or links it.
#[test]
fn raster_scenes_embed_one_image_in_the_svg() {
    let name = "raster-4326-3857";
    let Some(db) = database(name) else {
        return;
    };
    let project = scene(name);
    let vp = viewport(&db, &project);
    let dl = display_list(&db, &project, &vp);
    let svg = write_svg(&dl, WIDTH, HEIGHT, None, &SvgOptions::default()).unwrap();
    assert_eq!(svg.svg.matches("<image").count(), 1);
    assert_eq!(svg.svg.matches("data:image/png;base64,").count(), 1);
    let options = SvgOptions {
        images: carto_render::SvgImages::Link {
            prefix: "map-image-".into(),
        },
        ..Default::default()
    };
    let linked = write_svg(&dl, WIDTH, HEIGHT, None, &options).unwrap();
    assert_eq!(linked.linked_images.len(), 1);
    assert!(linked.svg.contains("map-image-1.png"));
    assert!(!linked.svg.contains("base64"));
}

/// The polygons scene exported at 144 dpi (#23): the same 320×200-point
/// display list drawn at two pixels per point in 2 × 2 tiles of 320×200
/// pixels, the way a raster export draws, and compared with a 640×400
/// reference.
#[test]
fn polygons_3857_144dpi() {
    let name = "polygons-3857";
    let Some(db) = database(name) else {
        return;
    };
    let project = scene(name);
    let vp = viewport(&db, &project);
    let dl = display_list(&db, &project, &vp);
    let (width, height) = (WIDTH * 2, HEIGHT * 2);
    let mut rgba = Vec::new();
    let mut strips = 0;
    let done = carto_render::render_tiled(
        &dl,
        2.0,
        (width, height),
        Some(Color::WHITE),
        WIDTH,
        &mut |strip| {
            strips += 1;
            rgba.extend_from_slice(&strip.rgba);
            Ok(true)
        },
    )
    .unwrap();
    assert!(done);
    assert_eq!(strips, 2);
    golden::assert_png(&golden_dir(), "polygons-3857-144dpi", &rgba, width, height);
}

/// The polygons scene as a 16-bit GeoTIFF (#164): drawn into 16-bit tiles,
/// written as `UInt16` bands, read back through `raster_info` and GDAL, and,
/// rounded to 8 bits, the 8-bit render within the golden threshold.
#[test]
fn polygons_3857_16_bit_tiff() {
    let name = "polygons-3857";
    let Some(db) = database(name) else {
        return;
    };
    let project = scene(name);
    let vp = viewport(&db, &project);
    let dl = display_list(&db, &project, &vp);
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("polygons-16.tif");
    let layout = carto_data::GeoTiffLayout {
        width: WIDTH,
        height: HEIGHT,
        alpha: false,
        bits: 16,
        compression: carto_data::TiffCompression::Deflate,
    };
    let px = vp.extent.width() / f64::from(WIDTH);
    let gt = [vp.extent.min_x, px, 0.0, vp.extent.max_y, 0.0, -px];
    let wkt = carto_data::crs_wkt("EPSG:3857").unwrap();
    let mut tiff = carto_data::GeoTiffWriter::create(&path, layout, gt, &wkt, 72.0).unwrap();
    let mut strips = carto_render::StripRenderer::new(
        &dl,
        1.0,
        (WIDTH, HEIGHT),
        Some(Color::WHITE),
        64,
        carto_render::SampleDepth::Sixteen,
    )
    .unwrap();
    while let Some(strip) = strips.next_strip().unwrap() {
        tiff.write_strip(strip.y, strip.height, &strip.rgba)
            .unwrap();
    }
    tiff.finish().unwrap();

    let info = carto_data::raster_info(&path).unwrap();
    assert_eq!((info.width, info.height, info.bands), (320, 200, 3));
    assert_eq!(info.band_type.as_deref(), Some("UInt16"));
    assert!(info.crs_wkt.unwrap().contains("Pseudo-Mercator"));
    let ds = gdal::Dataset::open(&path).unwrap();
    let (w, h) = (WIDTH as usize, HEIGHT as usize);
    let bands: Vec<Vec<u16>> = (1..=3)
        .map(|b| {
            let band = ds.rasterband(b).unwrap();
            band.read_as::<u16>((0, 0), (w, h), (w, h), None)
                .unwrap()
                .into_shape_and_vec()
                .1
        })
        .collect();
    assert!(
        bands[0].iter().any(|v| v % 257 != 0),
        "levels between the 8-bit ones"
    );
    let narrow = |v: u16| ((u32::from(v) + 128) / 257) as u8;
    let rgba: Vec<u8> = (0..w * h)
        .flat_map(|i| {
            [
                narrow(bands[0][i]),
                narrow(bands[1][i]),
                narrow(bands[2][i]),
                255,
            ]
        })
        .collect();
    let eight = render(&db, &project, &vp);
    let score = golden::dssim(&eight, &rgba, WIDTH, HEIGHT);
    // Against the render `polygons_3857` holds to the golden image, not the
    // image itself, so that `UPDATE_GOLDEN=1` never writes this one there.
    assert!(score < THRESHOLD, "dssim {score} against the 8-bit render");
}

#[test]
fn lines_3857() {
    assert_scene("lines-3857");
}

/// Strokes (#210): offsets, smoothing, arrow heads, caps and joins, drawn
/// the same in PNG and SVG. In the SVG the dashed line has butt caps,
/// SVG's default, so no `stroke-linecap` (every other line has round
/// ones); the filled head is a path filled with the line's colour, and the
/// open heads are stroked like their line, without dashes.
#[test]
fn strokes_3857() {
    assert_scene("strokes-3857");
    let Some(db) = database("strokes_3857") else {
        return;
    };
    let project = scene("strokes-3857");
    let vp = viewport(&db, &project);
    let dl = display_list(&db, &project, &vp);
    let options = SvgOptions {
        illustrator: true,
        ..Default::default()
    };
    let svg = write_svg(&dl, WIDTH, HEIGHT, Some(Color::WHITE), &options)
        .unwrap()
        .svg;
    let paths: Vec<&str> = svg
        .split("<path")
        .skip(1)
        .map(|p| &p[..p.find("/>").unwrap()])
        .collect();
    let with = |needle: &str| paths.iter().filter(|p| p.contains(needle)).count();
    let dashed: Vec<_> = paths
        .iter()
        .filter(|p| p.contains("stroke-dasharray"))
        .collect();
    assert_eq!(dashed.len(), 1, "{paths:#?}");
    assert!(!dashed[0].contains("stroke-linecap"), "{}", dashed[0]);
    assert_eq!(
        with("stroke-linecap=\"round\""),
        paths.len() - 2,
        "all but the dashed line and the filled head: {paths:#?}"
    );
    assert_eq!(with("fill=\"#c62828\""), 1, "the flow's head: {paths:#?}");
    assert_eq!(
        with("stroke=\"#6a1b9a\""),
        3,
        "the two-way line and its two open heads: {paths:#?}"
    );
    assert_eq!(with("stroke-linejoin=\"round\""), paths.len() - 4);
}

#[test]
fn fills_3857() {
    assert_scene("fills-3857");
    let Some(db) = database("fills_3857") else {
        return;
    };
    let project = scene("fills-3857");
    let vp = viewport(&db, &project);
    let dl = display_list(&db, &project, &vp);
    let svg = write_svg(
        &dl,
        WIDTH,
        HEIGHT,
        Some(Color::WHITE),
        &SvgOptions::default(),
    )
    .unwrap()
    .svg;
    assert_eq!(svg.matches("<clipPath").count(), 2);
    assert_eq!(
        svg.matches("<pattern ").count(),
        2,
        "one SVG tile and one shared PNG tile"
    );
    assert_eq!(svg.matches("fill=\"url(#pattern-2)\"").count(), 3, "{svg}");
    let mut missing = project.clone();
    if let LayerKind::Vector { style, .. } = &mut missing.layers[0].kind {
        for rule in &mut style.rules {
            for layer in &mut rule.symbol.layers {
                if let SymbolLayer::Pattern(p) = layer {
                    p.asset = "missing.png".into();
                }
            }
        }
    }
    let dl = build_scene(&db, &missing, &vp).unwrap();
    assert_eq!(
        dl.warnings,
        ["layer “districts”: asset “missing.png” is not in the package"]
    );
}

#[test]
fn points_3857() {
    assert_scene("points-3857");
}

/// Equal Earth: the geometries go through `ST_Transform` without the
/// Mercator clip.
#[test]
fn all_8857() {
    assert_scene("all-8857");
}

/// Data-driven styling (#8): fill colour, stroke colour and stroke width
/// evaluated per feature by DuckDB, and a filter.
#[test]
fn ramp_8857() {
    assert_scene("ramp-8857");
}

/// Gradients (#208): a lake filled with a vertical linear gradient, islands
/// with a radial one whose centre colour comes from SQL, and a road
/// stroked with a three-stop gradient. In the SVG each gradient is one
/// definition, referenced by `url(#…)`.
#[test]
fn gradients_8857() {
    assert_scene("gradients-8857");
    let Some(db) = database("gradients_8857") else {
        return;
    };
    let project = scene("gradients-8857");
    let vp = viewport(&db, &project);
    let dl = display_list(&db, &project, &vp);
    let svg = write_svg(
        &dl,
        WIDTH,
        HEIGHT,
        Some(Color::WHITE),
        &SvgOptions::default(),
    )
    .unwrap()
    .svg;
    assert_eq!(svg.matches("<linearGradient").count(), 2, "{svg}");
    assert_eq!(svg.matches("<radialGradient").count(), 1, "{svg}");
    assert!(
        svg.contains("stop-color=\"#fff59d\""),
        "the SQL stop: {svg}"
    );
    assert_eq!(svg.matches("=\"url(#gradient-").count(), 3, "{svg}");
}

/// Blend modes and group opacity (#875): the ramp's districts under
/// polygons multiplied, a group at 0.6 opacity whose road is screened and
/// whose trail is overlaid, and points darkened. In the SVG each blend
/// mode is a `mix-blend-mode`.
#[test]
fn blend_8857() {
    assert_scene("blend-8857");
}

/// Whether poppler's `pdftoppm` is installed; prints a skip notice for
/// `test` when it is not.
fn has_poppler(test: &str) -> bool {
    let found = std::process::Command::new("pdftoppm")
        .arg("-v")
        .output()
        .is_ok();
    if !found {
        eprintln!("skipped {test}: no poppler");
    }
    found
}

/// Scene `name` through the PDF writer (#875) and poppler: its display
/// list scaled by 72/150 onto a 153.6 × 96 pt page, drawn by
/// `pdftoppm -r <150 × k>` and averaged over each k × k block of pixels,
/// so 320 × 200 pixels whatever `k`.
fn scene_through_pdf(db: &Database, name: &str, k: u32) -> golden::Image {
    let project = scene(name);
    let vp = viewport(db, &project);
    let dl = display_list(db, &project, &vp);
    let scaled = DisplayList {
        root: Group {
            transform: [0.48, 0.0, 0.0, 0.48, 0.0, 0.0],
            items: vec![Item::Group(dl.root)],
            ..Group::default()
        },
        warnings: Vec::new(),
    };
    let pdf = carto_render::pdf::write_pdf_page(
        &scaled,
        &carto_render::pdf::PdfPage::trimmed([153.6, 96.0]),
        &carto_render::pdf::PdfOptions::default(),
    )
    .unwrap();
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("scene.pdf");
    std::fs::write(&file, &pdf).unwrap();
    let out = dir.path().join("scene");
    let status = std::process::Command::new("pdftoppm")
        .args(["-r", &(150 * k).to_string(), "-png", "-singlefile"])
        .arg(&file)
        .arg(&out)
        .status()
        .unwrap();
    assert!(status.success(), "{name}: pdftoppm failed");
    let drawn = golden::read_png(&out.with_extension("png")).unwrap();
    assert_eq!(
        (drawn.width, drawn.height),
        (WIDTH * k, HEIGHT * k),
        "{name}"
    );
    let mut rgba = vec![0u8; (WIDTH * HEIGHT * 4) as usize];
    for y in 0..HEIGHT {
        for x in 0..WIDTH {
            for c in 0..4 {
                let mut sum = 0;
                for dy in 0..k {
                    for dx in 0..k {
                        let i = ((y * k + dy) * drawn.width + x * k + dx) * 4 + c;
                        sum += u32::from(drawn.rgba[i as usize]);
                    }
                }
                rgba[((y * WIDTH + x) * 4 + c) as usize] = ((sum + k * k / 2) / (k * k)) as u8;
            }
        }
    }
    golden::Image {
        width: WIDTH,
        height: HEIGHT,
        rgba,
    }
}

/// DSSIM of scene `name` through the PDF writer and poppler
/// ([`scene_through_pdf`]) against its PNG golden.
fn pdf_against_golden(db: &Database, name: &str, k: u32) -> f64 {
    let drawn = scene_through_pdf(db, name, k);
    let reference = golden::read_png(&golden_dir().join(format!("{name}.png"))).unwrap();
    let score = golden::dssim(&reference.rgba, &drawn.rgba, WIDTH, HEIGHT);
    eprintln!(
        "{name} as PDF: pdftoppm -r {} against {name}.png, DSSIM {score:e}",
        150 * k
    );
    score
}

/// #875's acceptance: scene `name` exported to PDF and rasterized with
/// `pdftoppm -r 150` matches its PNG golden within the threshold. Skips
/// without poppler.
fn assert_pdf_matches_golden(name: &str) {
    let test = format!("{name} as PDF");
    if !has_poppler(&test) {
        return;
    }
    let Some(db) = database(&test) else {
        return;
    };
    let score = pdf_against_golden(&db, name, 1);
    assert!(
        score < THRESHOLD,
        "{test}: DSSIM {score} against {name}.png, over the threshold {THRESHOLD}"
    );
}

/// #875's acceptance: the gradient golden through the PDF writer and
/// poppler matches its PNG.
#[test]
fn gradients_8857_as_pdf_matches_the_png_golden() {
    assert_pdf_matches_golden("gradients-8857");
}

/// #875's acceptance: the blend golden through the PDF writer and poppler
/// matches its PNG.
#[test]
fn blend_8857_as_pdf_matches_the_png_golden() {
    assert_pdf_matches_golden("blend-8857");
}

/// The whole golden corpus through the PDF writer and poppler (#875):
/// every scene whose fixtures are present matches its PNG golden within
/// the threshold. Poppler's Splash draws a line thinner than a pixel at
/// least a pixel wide, so at 150 dpi the corpus's hairlines (fills-3857's
/// 0.5 pt outlines, Natural Earth's borders) score up to 0.05 for that
/// alone; drawn at 600 dpi and averaged down 4 × 4, as the raster
/// backend's anti-aliasing averages coverage, every scene scores under
/// 0.017, images and text included. Skips without poppler.
#[test]
fn the_golden_corpus_as_pdf_matches_its_pngs() {
    let test = "the_golden_corpus_as_pdf_matches_its_pngs";
    if !has_poppler(test) {
        return;
    }
    let Some(db) = database(test) else {
        return;
    };
    for name in SCENES.into_iter().filter(|name| available(name)) {
        let score = pdf_against_golden(&db, name, 4);
        assert!(
            score < THRESHOLD,
            "{name} as PDF at 600 dpi: DSSIM {score} against {name}.png, over the threshold \
             {THRESHOLD}"
        );
    }
}

/// `vp` zoomed by `factor` about its centre: above 1 zooms in.
fn zoomed(vp: &Viewport, factor: f64) -> Viewport {
    let [cx, cy] = vp.extent.center();
    let (hw, hh) = (
        vp.extent.width() / factor / 2.0,
        vp.extent.height() / factor / 2.0,
    );
    Viewport::fit(
        Bbox::new(cx - hw, cy - hh, cx + hw, cy + hh),
        vp.width_px,
        vp.height_px,
    )
}

/// The rules scene at three zooms (#9), with the rules expected at each:
/// zoomed out to about 1 : 170 M, at the data's extent (about 1 : 43 M),
/// and zoomed in to about 1 : 11 M.
fn rules_views(region: Viewport) -> [(&'static str, Viewport, &'static [&'static str]); 3] {
    [
        ("rules-3857-world", zoomed(&region, 0.25), &["motorway"]),
        ("rules-3857", region, &["primary overview", "motorway"]),
        (
            "rules-3857-city",
            zoomed(&region, 4.0),
            &["streets", "motorway"],
        ),
    ]
}

/// Marker shapes, rotation by SQL and placement on lines and rings (#206):
/// each point draws its own shape, the railway's bars lie in their own
/// symbol level above its dashes, and the parcel takes a marker at each of
/// its four corners and one at its pole.
#[test]
fn markers_3857() {
    let name = "markers-3857";
    let Some(db) = database(name) else {
        return;
    };
    let project = scene(name);
    let vp = viewport(&db, &project);
    let dl = display_list(&db, &project, &vp);
    let layer_group = |i: usize| match &dl.root.items[i] {
        Item::Group(g) => g,
        other => panic!("not a layer group: {other:?}"),
    };
    let paths = |g: &Group| -> Vec<carto_core::display_list::PathItem> {
        fn walk(g: &Group, out: &mut Vec<carto_core::display_list::PathItem>) {
            for item in &g.items {
                match item {
                    Item::Group(g) => walk(g, out),
                    Item::Path(p) => out.push(p.clone()),
                    _ => {}
                }
            }
        }
        let mut out = Vec::new();
        walk(g, &mut out);
        out
    };
    let curved = |p: &carto_core::display_list::PathItem| {
        p.path
            .commands
            .iter()
            .any(|c| matches!(c, PathCmd::CubicTo(..)))
    };
    // Parcel: its fill and outline, four vertices, the pole's star.
    let parcel = paths(layer_group(0));
    assert_eq!(parcel.len(), 1 + 4 + 1);
    // Rail: the line, the dashes, then the bars in a level of their own.
    let rail = layer_group(1);
    let levels: Vec<&Group> = rail
        .items
        .iter()
        .map(|item| match item {
            Item::Group(g) => g,
            other => panic!("not a symbol level: {other:?}"),
        })
        .collect();
    assert_eq!(levels.len(), 3);
    let bars = paths(levels[2]);
    assert!(bars.len() > 10, "a bar every 12 pt: {}", bars.len());
    // Shapes: eight, one of them a circle, and four turned triangles.
    let shapes = paths(layer_group(2));
    assert_eq!(shapes.len(), 12);
    assert_eq!(shapes.iter().filter(|p| curved(p)).count(), 1);
    assert_scene(name);
}

/// SVG markers (#207): the pin at every point as a group of its paths, each
/// carrying its feature; recoloured where the style says, with the file's
/// colours elsewhere; one at the parcel's pole; arrows along the railway.
/// A style naming an asset the package lacks draws nothing and warns once.
#[test]
fn svg_markers_3857() {
    use carto_core::display_list::PathItem;
    let name = "svg-markers-3857";
    let Some(db) = database(name) else {
        return;
    };
    let project = scene(name);
    let vp = viewport(&db, &project);
    let dl = display_list(&db, &project, &vp);
    let layer_group = |i: usize| match &dl.root.items[i] {
        Item::Group(g) => g,
        other => panic!("not a layer group: {other:?}"),
    };
    // Each marker is a group of the pin's two paths, each with its feature.
    let markers = |g: &Group| -> Vec<Vec<PathItem>> {
        g.items
            .iter()
            .filter_map(|item| match item {
                Item::Group(m) => Some(
                    m.items
                        .iter()
                        .map(|i| match i {
                            Item::Path(p) => p.clone(),
                            other => panic!("not a path: {other:?}"),
                        })
                        .collect(),
                ),
                _ => None,
            })
            .collect()
    };
    let points = markers(layer_group(2));
    assert_eq!(points.len(), 3);
    for pin in &points {
        assert_eq!(pin.len(), 2);
        assert_eq!(pin[0].feature, pin[1].feature);
        assert!(pin[0].feature.is_some());
        assert_eq!(
            pin[0].fill.as_ref().unwrap().color,
            Color::rgb(0x1e, 0x88, 0xe5)
        );
        assert_eq!(pin[1].fill.as_ref().unwrap().color, Color::WHITE);
    }
    let shapes = markers(layer_group(3));
    assert_eq!(shapes.len(), 12);
    assert!(
        shapes
            .iter()
            .flatten()
            .all(|p| p.fill.as_ref().unwrap().color == Color::rgb(0xe5, 0x39, 0x35))
    );
    assert_eq!(
        shapes[0][0].stroke.as_ref().unwrap().paint.color,
        Color::BLACK
    );
    // The parcel: its fill and outline, then one pin at its pole.
    let parcel = layer_group(0);
    assert_eq!(markers(parcel).len(), 1);
    assert!(markers(layer_group(1)).len() > 5, "arrows along the rail");
    assert_scene(name);

    // Labels keep off the pins: the points and the shapes labelled, no
    // glyph meets a pin's box.
    let mut labelled = project.clone();
    for i in [2, 3] {
        if let LayerKind::Vector { style, .. } = &mut labelled.layers[i].kind {
            style.rules[0].symbol.layers.push(
                serde_json::from_str(r#"{"type": "label", "text": "'Label'", "size": 9}"#).unwrap(),
            );
        }
    }
    let dl = display_list(&db, &labelled, &vp);
    let mut pins = Vec::new();
    let mut texts = Vec::new();
    fn walk(g: &Group, pins: &mut Vec<[f32; 4]>, texts: &mut Vec<TextItem>) {
        for item in &g.items {
            match item {
                Item::Group(g) => walk(g, pins, texts),
                Item::Path(p) => pins.extend(p.path.bounds()),
                Item::Text(t) => texts.push(t.clone()),
                _ => {}
            }
        }
    }
    for i in [2, 3] {
        if let Item::Group(g) = &dl.root.items[i] {
            walk(g, &mut pins, &mut texts);
        }
    }
    if let Some(Item::Group(labels)) = dl.root.items.last() {
        walk(labels, &mut Vec::new(), &mut texts);
    }
    assert!(
        texts.len() >= 8,
        "most places are labelled: {}",
        texts.len()
    );
    for t in &texts {
        for quad in text_quads(t) {
            let xs = quad.map(|p| p[0]);
            let ys = quad.map(|p| p[1]);
            let (x0, x1) = (
                xs.iter().copied().fold(f32::MAX, f32::min),
                xs.iter().copied().fold(f32::MIN, f32::max),
            );
            let (y0, y1) = (
                ys.iter().copied().fold(f32::MAX, f32::min),
                ys.iter().copied().fold(f32::MIN, f32::max),
            );
            for b in &pins {
                let meets = x0 < b[2] && x1 > b[0] && y0 < b[3] && y1 > b[1];
                assert!(
                    !meets,
                    "“{}” at {:?} meets a pin at {b:?}",
                    t.text, t.origin
                );
            }
        }
    }

    // A missing asset: nothing drawn, one warning for the layer.
    let mut missing = project.clone();
    if let LayerKind::Vector { style, .. } = &mut missing.layers[2].kind {
        let rule = style.rules[0].clone();
        style.rules.push(rule);
        for rule in &mut style.rules {
            if let SymbolLayer::SvgMarker(m) = &mut rule.symbol.layers[0] {
                m.asset = "nope.svg".into();
            }
        }
    }
    let dl = build_scene(&db, &missing, &vp).unwrap();
    assert_eq!(
        dl.warnings,
        ["layer “points”: asset “nope.svg” is not in the package"]
    );
    let Item::Group(points) = &dl.root.items[2] else {
        panic!("the points layer");
    };
    assert!(points.items.is_empty());
}

/// Rule filters, scale ranges and symbol levels (#9): each zoom draws the
/// rules whose scale range holds its scale denominator, one DuckDB query per
/// rule in rule order (none for the others), each with its filter; casings
/// lie under every fill.
#[test]
fn rules_3857() {
    let name = "rules-3857";
    let Some(db) = database(name) else {
        return;
    };
    let project = scene(name);
    let LayerKind::Vector { style, .. } = &project.layers[0].kind else {
        unreachable!("the rules scene is one vector layer")
    };
    for (golden, vp, expected) in rules_views(viewport(&db, &project)) {
        let scale = vp.scale_denominator(None);
        let applicable: Vec<_> = style.rules.iter().filter(|r| r.applies_at(scale)).collect();
        let names: Vec<_> = applicable.iter().map(|r| r.name.as_str()).collect();
        assert_eq!(names, expected, "{golden} at 1 : {scale:.3e}");

        let (dl, statements) = db
            .statements_run_by(|| display_list(&db, &project, &vp))
            .unwrap();
        let queries: Vec<_> = statements
            .iter()
            .filter(|s| s.starts_with("SELECT \"streets\".rowid"))
            .collect();
        assert_eq!(queries.len(), applicable.len(), "{golden}: {statements:#?}");
        for (query, rule) in queries.iter().zip(&applicable) {
            let filter = rule.filter.as_deref().unwrap();
            assert!(
                query.contains(&format!("AND ({filter}\n)")),
                "{golden}: rule “{}” runs with its filter: {query}",
                rule.name
            );
        }
        assert_golden(golden, &dl, &vp);
    }
}

/// Stroke widths of the path items of `group`, in drawing order.
fn stroke_widths(group: &carto_core::display_list::Group) -> Vec<f32> {
    use carto_core::display_list::Item;
    group
        .items
        .iter()
        .map(|item| match item {
            Item::Path(p) => p.stroke.as_ref().expect("roads are stroked").width,
            other => panic!("expected a path, found {other:?}"),
        })
        .collect()
}

/// The drawing order of the zoomed-in rules scene, with and without symbol
/// levels. With them the layer's group holds one group per symbol level:
/// every casing (7 pt streets, then the 9 pt motorway, in rule order) and
/// then every fill. Without them each feature is drawn casing then fill,
/// rule by rule, so later casings cut across earlier fills at junctions.
#[test]
fn symbol_levels_draw_all_casings_under_all_fills() {
    use carto_core::display_list::Item;
    let name = "rules-3857";
    let Some(db) = database("symbol_levels_draw_all_casings_under_all_fills") else {
        return;
    };
    let mut project = scene(name);
    let [_, _, (_, city, _)] = rules_views(viewport(&db, &project));
    let layer_group = |project: &Project| {
        let dl = build_scene(&db, project, &city).unwrap();
        assert!(dl.warnings.is_empty(), "{:?}", dl.warnings);
        let [Item::Group(layer)] = dl.root.items.as_slice() else {
            panic!("one group per layer: {:?}", dl.root.items);
        };
        assert_eq!(layer.id, Some(project.layers[0].id.to_string()));
        layer.clone()
    };

    let levels = layer_group(&project);
    let groups: Vec<_> = levels
        .items
        .iter()
        .map(|item| match item {
            Item::Group(g) => (g.name.clone().unwrap_or_default(), stroke_widths(g)),
            other => panic!("expected a symbol level group, found {other:?}"),
        })
        .collect();
    assert_eq!(
        groups,
        [
            ("symbol level 1".to_string(), vec![7.0, 7.0, 7.0, 9.0]),
            ("symbol level 2".to_string(), vec![5.0, 5.0, 5.0, 6.0]),
        ]
    );

    let LayerKind::Vector { style, .. } = &mut project.layers[0].kind else {
        unreachable!()
    };
    style.symbol_levels = false;
    let flat = layer_group(&project);
    assert_eq!(
        stroke_widths(&flat),
        [7.0, 5.0, 7.0, 5.0, 7.0, 5.0, 9.0, 6.0]
    );
}

/// Labels (#20): point, line and polygon placement in one pass, in a
/// `labels` group drawn above every layer with a group per layer inside it,
/// none overlapping another.
#[test]
fn labels_8857() {
    assert_scene("labels-8857");
    let Some(db) = database("labels_8857") else {
        return;
    };
    let project = scene("labels-8857");
    let dl = build_scene(&db, &project, &viewport(&db, &project)).unwrap();
    let Some(Item::Group(labels)) = dl.root.items.last() else {
        panic!("the labels group comes last");
    };
    assert_eq!(labels.name.as_deref(), Some("labels"));
    // One group per layer, in layer order, each with that layer's texts.
    let mut texts: Vec<&TextItem> = Vec::new();
    let mut per_layer: Vec<(&str, Vec<&str>)> = Vec::new();
    for (item, layer) in labels.items.iter().zip(&project.layers) {
        let Item::Group(g) = item else {
            panic!("a group per layer, found {item:?}");
        };
        assert_eq!(g.id, Some(format!("{}-labels", layer.id)));
        let mut names = Vec::new();
        for i in &g.items {
            if let Item::Text(t) = i {
                texts.push(t);
                names.push(t.text.as_str());
            }
        }
        names.sort();
        per_layer.push((g.name.as_deref().unwrap_or_default(), names));
    }
    assert_eq!(
        per_layer,
        [
            ("polygons", vec!["islands", "ring"]),
            ("roads", vec!["road"]),
            ("points", vec!["a", "b", "c"]),
        ]
    );
    texts.sort_by_key(|t| t.text.clone());
    let names: Vec<&str> = texts.iter().map(|t| t.text.as_str()).collect();
    assert_eq!(names, ["a", "b", "c", "islands", "ring", "road"]);
    let road = texts.iter().find(|t| t.text == "road").unwrap();
    assert!(road.path.is_some(), "the road's label runs along it");
    for (i, a) in texts.iter().enumerate() {
        for b in &texts[i + 1..] {
            for qa in text_quads(a) {
                for qb in text_quads(b) {
                    assert!(
                        !quads_overlap(&qa, &qb),
                        "“{}” and “{}” overlap",
                        a.text,
                        b.text
                    );
                }
            }
        }
    }
}

/// Obstacle fills (#106): with the polygons flagged `"obstacle": true`
/// every town is labelled and no glyph lies over a polygon, the town in the
/// ring's hole labelled inside the hole; without the flag a label does. The
/// towns' halos come from SQL.
#[test]
fn labels_8857_obstacles() {
    let name = "labels-8857-obstacles";
    assert_scene(name);
    let Some(db) = database("labels_8857_obstacles") else {
        return;
    };
    let mut project = scene(name);
    let vp = viewport(&db, &project);
    // The towns labelled, and those with a glyph over a polygon.
    let labelled = |project: &Project| {
        let dl = display_list(&db, project, &vp);
        let polygons = filled_rings(&dl.root, &project.layers[0]);
        assert_eq!(polygons.len(), 2, "the ring and the islands");
        let mut texts: Vec<TextItem> = all_texts(&dl.root).into_iter().cloned().collect();
        texts.sort_by_key(|t| t.text.clone());
        let over: Vec<String> = texts
            .iter()
            .filter(|t| {
                text_quads(t)
                    .iter()
                    .any(|q| polygons.iter().any(|rings| quad_meets_rings(q, rings)))
            })
            .map(|t| t.text.clone())
            .collect();
        (texts, over, polygons)
    };
    let (texts, over, polygons) = labelled(&project);
    let names: Vec<&str> = texts.iter().map(|t| t.text.as_str()).collect();
    assert_eq!(names, ["Bay", "Cape", "Hole", "Shore"]);
    assert!(over.is_empty(), "labels over the polygons: {over:?}");
    // In the hole: every glyph inside the ring's outline.
    let hole = &texts[2];
    for q in text_quads(hole) {
        for corner in q {
            assert!(
                in_rings(corner, &polygons[0][..1]),
                "“Hole” leaves the hole at {corner:?}"
            );
        }
    }
    let halo = |t: &TextItem| t.halo.as_ref().map(|h| (h.color, h.width));
    assert_eq!(halo(hole), Some((Color::rgb(0xff, 0xf5, 0x9d), 2.5)));
    assert_eq!(halo(&texts[0]), Some((Color::WHITE, 1.5)));

    let LayerKind::Vector { style, .. } = &mut project.layers[0].kind else {
        unreachable!("the polygons are a vector layer")
    };
    style.obstacle = LabelObstacle::Off;
    let (texts, over, _) = labelled(&project);
    assert_eq!(texts.len(), 4);
    assert!(
        !over.is_empty(),
        "without the flag some label lies over a polygon"
    );
}

/// Curved follow-shape (#106): the crescent lake's name runs along its arc,
/// bending with it, every glyph inside the lake.
#[test]
fn labels_8857_follow_shape() {
    let name = "labels-8857-follow-shape";
    assert_scene(name);
    let Some(db) = database("labels_8857_follow_shape") else {
        return;
    };
    let project = scene(name);
    let dl = display_list(&db, &project, &viewport(&db, &project));
    let texts = all_texts(&dl.root);
    let [lake] = texts[..] else {
        panic!("one label: {texts:?}");
    };
    assert_eq!(lake.text, "Crescent Lake");
    let path = lake.path.as_ref().expect("the label follows a path");
    let points: Vec<[f32; 2]> = path
        .commands
        .iter()
        .filter_map(|c| match *c {
            PathCmd::MoveTo(p) | PathCmd::LineTo(p) => Some(p),
            _ => None,
        })
        .collect();
    assert!(points.len() >= 3, "{points:?}");
    let heading = |a: [f32; 2], b: [f32; 2]| (b[1] - a[1]).atan2(b[0] - a[0]).to_degrees();
    let n = points.len();
    let turn = heading(points[n - 2], points[n - 1]) - heading(points[0], points[1]);
    assert!(turn > 20.0, "bends {turn}° along the arc: {points:?}");
    assert!(points[0][0] < points[n - 1][0], "reads left to right");
    let rings = filled_rings(&dl.root, &project.layers[0]);
    for q in text_quads(lake) {
        for corner in q {
            assert!(
                in_rings(corner, &rings[0]),
                "a glyph leaves the lake at {corner:?}"
            );
        }
    }
}

/// The rings of each filled path of `layer` in `root`, in pixels.
fn filled_rings(root: &Group, layer: &Layer) -> Vec<Vec<Vec<[f32; 2]>>> {
    fn find<'a>(g: &'a Group, id: &str) -> Option<&'a Group> {
        if g.id.as_deref() == Some(id) {
            return Some(g);
        }
        g.items.iter().find_map(|item| match item {
            Item::Group(child) => find(child, id),
            _ => None,
        })
    }
    let group = find(root, &layer.id.to_string()).expect("the layer's group");
    group
        .items
        .iter()
        .filter_map(|item| match item {
            Item::Path(p) if p.fill.is_some() => {
                let mut rings: Vec<Vec<[f32; 2]>> = Vec::new();
                for c in &p.path.commands {
                    match *c {
                        PathCmd::MoveTo(q) => rings.push(vec![q]),
                        PathCmd::LineTo(q) => rings.last_mut()?.push(q),
                        _ => {}
                    }
                }
                Some(rings)
            }
            _ => None,
        })
        .collect()
}

/// Even–odd point in polygon.
fn in_rings(p: [f32; 2], rings: &[Vec<[f32; 2]>]) -> bool {
    let mut inside = false;
    for ring in rings {
        for i in 0..ring.len() {
            let (a, b) = (ring[i], ring[(i + 1) % ring.len()]);
            if (a[1] > p[1]) != (b[1] > p[1])
                && p[0] < (b[0] - a[0]) * (p[1] - a[1]) / (b[1] - a[1]) + a[0]
            {
                inside = !inside;
            }
        }
    }
    inside
}

/// Whether a convex quad, shrunk by a quarter pixel so that touching does
/// not count, shares any point with the polygon `rings` (even–odd).
fn quad_meets_rings(quad: &[[f32; 2]; 4], rings: &[Vec<[f32; 2]>]) -> bool {
    let c = [
        quad.iter().map(|p| p[0]).sum::<f32>() / 4.0,
        quad.iter().map(|p| p[1]).sum::<f32>() / 4.0,
    ];
    let q: Vec<[f32; 2]> = quad
        .iter()
        .map(|p| {
            let d = [p[0] - c[0], p[1] - c[1]];
            let len = d[0].hypot(d[1]).max(1e-6);
            let k = (len - 0.25).max(0.0) / len;
            [c[0] + d[0] * k, c[1] + d[1] * k]
        })
        .collect();
    if q.iter().chain([&c]).any(|p| in_rings(*p, rings)) {
        return true;
    }
    let cross = |o: [f32; 2], a: [f32; 2], b: [f32; 2]| {
        (a[0] - o[0]) * (b[1] - o[1]) - (a[1] - o[1]) * (b[0] - o[0])
    };
    let in_quad = |p: [f32; 2]| {
        let signs: Vec<f32> = (0..4).map(|i| cross(q[i], q[(i + 1) % 4], p)).collect();
        signs.iter().all(|s| *s > 0.0) || signs.iter().all(|s| *s < 0.0)
    };
    for ring in rings {
        for i in 0..ring.len() {
            let (a, b) = (ring[i], ring[(i + 1) % ring.len()]);
            if in_quad(a) {
                return true;
            }
            for j in 0..4 {
                let (p, r) = (q[j], q[(j + 1) % 4]);
                let (d1, d2) = (cross(a, b, p), cross(a, b, r));
                let (d3, d4) = (cross(p, r, a), cross(p, r, b));
                if d1 * d2 < 0.0 && d3 * d4 < 0.0 {
                    return true;
                }
            }
        }
    }
    false
}

/// The labels scene with the layer tree (#15) written as SVG: the polygons
/// at half opacity, multiplied, and the roads and points in a group layer
/// screened at 80 %. Each layer's `<g>` carries its opacity and blend mode,
/// and so does its `<g>` of labels; the group layer wraps its children; and
/// every placed label is editable `<text>` under its halo twin, the road's
/// along its path.
#[test]
fn the_layer_tree_and_labels_reach_the_svg() {
    let Some(db) = database("the_layer_tree_and_labels_reach_the_svg") else {
        return;
    };
    let mut project = scene("labels-8857");
    let vp = viewport(&db, &project);
    let mut layers = std::mem::take(&mut project.layers);
    let mut lines_and_points = Layer::group("Lines & points", layers.split_off(1));
    lines_and_points.opacity = 0.8;
    lines_and_points.blend = BlendMode::Screen;
    let mut polygons = layers.pop().unwrap();
    polygons.opacity = 0.5;
    polygons.blend = BlendMode::Multiply;
    project.layers = vec![polygons, lines_and_points];
    let dl = display_list(&db, &project, &vp);
    let options = SvgOptions {
        illustrator: true,
        ..Default::default()
    };
    let svg = write_svg(&dl, WIDTH, HEIGHT, None, &options).unwrap().svg;

    // Every `<g>` start tag, with the `data-layer` of the group it is in, or
    // its id when that group is not a layer (the labels).
    let mut open: Vec<&str> = Vec::new();
    let mut groups: Vec<(&str, &str)> = Vec::new();
    for line in svg.lines() {
        if line.starts_with("<g") {
            groups.push((open.last().copied().unwrap_or_default(), line));
            let name = attribute(line, "data-layer").or_else(|| attribute(line, "id"));
            open.push(name.unwrap_or_default());
        } else if line == "</g>" {
            open.pop();
        }
    }
    assert!(open.is_empty(), "balanced groups:\n{svg}");
    let named = |name: &str| -> Vec<(&str, &str)> {
        groups
            .iter()
            .filter(|(_, tag)| attribute(tag, "data-layer") == Some(name))
            .copied()
            .collect()
    };
    fn opacity_and_blend(tag: &str) -> (Option<&str>, Option<&str>) {
        (attribute(tag, "opacity"), attribute(tag, "style"))
    }
    let multiplied = (Some("0.5"), Some("mix-blend-mode:multiply"));
    let screened = (Some("0.8"), Some("mix-blend-mode:screen"));

    let [(parent, layer), (labels_parent, labels)] = named("polygons")[..] else {
        panic!("a layer group and a labels group for polygons:\n{svg}");
    };
    assert_eq!((parent, labels_parent), ("", "labels"));
    assert_eq!(opacity_and_blend(layer), multiplied, "{layer}");
    assert_eq!(opacity_and_blend(labels), multiplied, "{labels}");

    let group_name = "Lines &amp; points";
    let [("", group)] = named(group_name)[..] else {
        panic!("one top-level group layer:\n{svg}");
    };
    // Encoded as Illustrator writes the name, which it reads back.
    assert_eq!(attribute(group, "id"), Some("Lines__x26__points"));
    assert_eq!(opacity_and_blend(group), screened, "{group}");
    for name in ["roads", "points"] {
        let [(parent, layer), (labels_parent, labels)] = named(name)[..] else {
            panic!("a layer group and a labels group for {name}:\n{svg}");
        };
        assert_eq!((parent, labels_parent), (group_name, "labels"));
        assert_eq!(opacity_and_blend(layer), (None, None), "{layer}");
        // Labels draw above every layer, outside the group layer, so their
        // group carries the group layer's opacity and blend mode itself.
        assert_eq!(opacity_and_blend(labels), screened, "{labels}");
    }

    // Each placed label: a halo twin, then the fill, with the same text.
    let texts = all_texts(&dl.root);
    assert_eq!(texts.len(), 6);
    let text_tags: Vec<&str> = svg.lines().filter(|l| l.starts_with("<text")).collect();
    assert_eq!(text_tags.len(), 2 * texts.len(), "{svg}");
    for t in &texts {
        let content = match &t.path {
            None => format!(">{}</text>", t.text),
            Some(_) => format!(">{}</tspan></textPath></text>", t.text),
        };
        let tags: Vec<&str> = text_tags
            .iter()
            .filter(|l| l.ends_with(&content))
            .copied()
            .collect();
        let [halo, fill] = tags[..] else {
            panic!("“{}”: a halo and a fill: {tags:#?}", t.text);
        };
        assert_eq!(attribute(halo, "fill"), Some("none"), "{halo}");
        assert_eq!(attribute(halo, "stroke"), Some("#ffffff"), "{halo}");
        assert_eq!(attribute(halo, "stroke-width"), Some("3"), "{halo}");
        assert_eq!(attribute(fill, "fill"), Some("#1a237e"), "{fill}");
        assert_eq!(
            attribute(fill, "font-family"),
            Some("'Helvetica'"),
            "{fill}"
        );
        assert_eq!(
            fill.contains("<textPath "),
            t.path.is_some(),
            "“{}” follows its path: {fill}",
            t.text
        );
        // Both carry the feature id, and the label is named after it in
        // its layer's labels group, as the feature's paths are (#21).
        let fid = t.feature.expect("a label names its feature").feature_id;
        let fid = fid.to_string();
        assert_eq!(attribute(halo, "data-id"), Some(fid.as_str()), "{halo}");
        assert_eq!(attribute(fill, "data-id"), Some(fid.as_str()), "{fill}");
        let lines: Vec<&str> = svg.lines().collect();
        let at = lines.iter().position(|l| *l == halo).unwrap();
        let wrapper = lines[at - 1];
        assert_eq!(
            attribute(wrapper, "data-id"),
            Some(fid.as_str()),
            "{wrapper}"
        );
        let id = attribute(wrapper, "id").unwrap_or_default();
        assert!(id.ends_with(&format!(".{fid}")), "{wrapper}");
        assert!(
            groups
                .iter()
                .any(|(_, tag)| attribute(tag, "data-layer").is_some()
                    && id.starts_with(&format!("{}.", attribute(tag, "id").unwrap()))),
            "“{}” is named after a layer's labels group: {wrapper}",
            t.text
        );
    }
}

/// Every text item in `g` and the groups inside it.
fn all_texts(g: &Group) -> Vec<&TextItem> {
    g.items
        .iter()
        .flat_map(|item| match item {
            Item::Group(child) => all_texts(child),
            Item::Text(t) => vec![t],
            _ => Vec::new(),
        })
        .collect()
}

/// The value of attribute `name` in the start tag `tag`, as written.
fn attribute<'a>(tag: &'a str, name: &str) -> Option<&'a str> {
    let start = tag.find(&format!(" {name}=\""))? + name.len() + 3;
    let len = tag[start..].find('"')?;
    Some(&tag[start..start + len])
}

/// Whether two convex quads share interior (separating axis test).
fn quads_overlap(a: &[[f32; 2]; 4], b: &[[f32; 2]; 4]) -> bool {
    for quad in [a, b] {
        for i in 0..4 {
            let (p, q) = (quad[i], quad[(i + 1) % 4]);
            let axis = [p[1] - q[1], q[0] - p[0]];
            let project = |r: &[[f32; 2]; 4]| {
                r.iter()
                    .fold((f32::INFINITY, f32::NEG_INFINITY), |(lo, hi), v| {
                        let d = v[0] * axis[0] + v[1] * axis[1];
                        (lo.min(d), hi.max(d))
                    })
            };
            let ((a0, a1), (b0, b1)) = (project(a), project(b));
            if a1 <= b0 || b1 <= a0 {
                return false;
            }
        }
    }
    true
}

// Calibration -------------------------------------------------------------
//
// These compare two fresh renderings rather than the references, so they
// hold whatever `UPDATE_GOLDEN` is doing to the files.

/// `dssim` between the scene as is and the scene changed by `change`, both
/// drawn into the same viewport.
fn score_change(
    db: &Database,
    name: &str,
    change: impl FnOnce(&mut Project, &mut Viewport),
) -> f64 {
    let project = scene(name);
    let vp = viewport(db, &project);
    let (mut changed, mut changed_vp) = (project.clone(), vp);
    change(&mut changed, &mut changed_vp);
    golden::dssim(
        &render(db, &project, &vp),
        &render(db, &changed, &changed_vp),
        WIDTH,
        HEIGHT,
    )
}

/// Every constant stroke width, markers' outlines included, `by` pixels wider.
fn widen_strokes(project: &mut Project, by: f64) {
    let widen = |stroke: &mut StrokeSymbol| {
        if let Expr::Constant(width) = &mut stroke.width {
            *width += by;
        }
    };
    for layer in &mut project.layers {
        let LayerKind::Vector { style, .. } = &mut layer.kind else {
            continue;
        };
        for rule in &mut style.rules {
            for symbol_layer in &mut rule.symbol.layers {
                match symbol_layer {
                    SymbolLayer::Stroke(stroke) => widen(stroke),
                    SymbolLayer::Marker(marker) => marker.stroke.iter_mut().for_each(widen),
                    SymbolLayer::Fill(_)
                    | SymbolLayer::Hatch(_)
                    | SymbolLayer::Pattern(_)
                    | SymbolLayer::Knockout(_)
                    | SymbolLayer::SvgMarker(_)
                    | SymbolLayer::Label(_) => {}
                }
            }
        }
    }
}

/// The acceptance criterion of the harness: a one-pixel stroke-width change
/// fails. Not in the points scene, where the only strokes are the 1 px white
/// outlines of 6 px markers: widening them moves the edge of each red disc by
/// half a pixel, which is below what the threshold can tell from jitter.
#[test]
fn a_stroke_one_pixel_wider_fails() {
    let Some(db) = database("a_stroke_one_pixel_wider_fails") else {
        return;
    };
    for name in ["polygons-3857", "lines-3857", "all-8857"] {
        let score = score_change(&db, name, |project, _| widen_strokes(project, 1.0));
        assert!(
            score > THRESHOLD,
            "{name}: strokes 1 px wider score {score:.5}, within the threshold {THRESHOLD}"
        );
    }
}

/// Scoring the worst tile keeps a small local change from being averaged
/// away by the rest of the image.
#[test]
fn a_missing_marker_fails() {
    let Some(db) = database("a_missing_marker_fails") else {
        return;
    };
    db.execute_batch("CREATE TABLE two_points AS SELECT * FROM points WHERE name <> 'c'")
        .unwrap();
    let score = score_change(&db, "points-3857", |project, _| {
        if let LayerKind::Vector {
            source: VectorSource::Table { table, .. },
            ..
        } = &mut project.layers[0].kind
        {
            *table = "two_points".into();
        }
    });
    assert!(
        score > THRESHOLD,
        "one of three markers missing scores {score:.5}, within the threshold {THRESHOLD}"
    );
}

/// A missing label fails too: point c's label dropped (its text `NULL`),
/// its marker kept.
#[test]
fn a_missing_label_fails() {
    let Some(db) = database("a_missing_label_fails") else {
        return;
    };
    let score = score_change(&db, "labels-8857", |project, _| {
        let LayerKind::Vector { style, .. } = &mut project.layers[2].kind else {
            panic!("the points layer");
        };
        for symbol_layer in &mut style.rules[0].symbol.layers {
            if let SymbolLayer::Label(label) = symbol_layer {
                label.text = Expr::Sql {
                    sql: "CASE WHEN name <> 'c' THEN name END".into(),
                };
            }
        }
    });
    assert!(
        score > THRESHOLD,
        "one of six labels missing scores {score:.5}, within the threshold {THRESHOLD}"
    );
}

/// Anti-aliasing noise does not fail: the whole view moved by 0.3 px right
/// and down, so every edge lands at a different sub-pixel position and only
/// its anti-aliasing changes.
///
/// Not in `world-3035`, whose centre tile is Europe's borders at 320×200:
/// shifted, it scores 0.0206, just over the threshold, where every other
/// scene scores at most 0.016. Its coordinates come from PROJ unchanged
/// from run to run, so nothing shifts it in practice, and the Metal check
/// below, which it passes (0.011), covers the anti-aliasing it does see.
///
/// Nor in `presets-8857`, the densest scene by far (some 40 place labels
/// and 190 markers in 320×200): shifted, it scores 0.024. Its data is as
/// fixed as the corpus's, and the Metal check covers it too.
///
/// Nor in `raster-rgb-8857` (0.023): a raster's edge falls on whole
/// samples of its image, half a point apart, so shifted 0.3 px it moves by
/// a sample or not at all, across the whole height of the scene, where a
/// vector edge's anti-aliasing follows it. The Metal check covers it.
#[test]
fn sub_pixel_jitter_passes() {
    let Some(db) = database("sub_pixel_jitter_passes") else {
        return;
    };
    let uncalibrated = ["world-3035", PRESETS, "raster-rgb-8857"];
    let calibrated = |name: &&str| available(name) && !uncalibrated.contains(name);
    for name in SCENES.into_iter().filter(calibrated) {
        let score = score_change(&db, name, |_, vp| {
            let d = 0.3 / vp.scale();
            let e = vp.extent;
            vp.extent = Bbox::new(e.min_x - d, e.min_y + d, e.max_x - d, e.max_y + d);
        });
        assert!(
            score < THRESHOLD,
            "{name}: shifted 0.3 px scores {score:.5}, over the threshold {THRESHOLD}"
        );
    }
}

/// Nor does the Metal backend's anti-aliasing: the CPU references stand in
/// for every backend (ADR 0002), so the canvas must pass against them. Needs
/// the `offscreen` feature, which `cargo test --workspace` turns on through
/// `carto-session`'s dev-dependencies, and a GPU (skipped without one).
#[cfg(feature = "offscreen")]
#[test]
fn the_metal_backend_passes_against_the_cpu_raster() {
    use carto_render::ViewTransform;
    use carto_render::metal::MetalRenderer;
    use carto_render::metal::offscreen::Offscreen;

    let test = "the_metal_backend_passes_against_the_cpu_raster";
    let Some(gpu) = Offscreen::for_test(test) else {
        return;
    };
    let Some(db) = database(test) else {
        return;
    };
    let texture = gpu.texture(WIDTH, HEIGHT);
    let target = gpu.target(&texture);
    // SAFETY: `gpu` owns the device and queue and outlives the renderer.
    let mut renderer = unsafe { MetalRenderer::new(target.device, target.queue) }.unwrap();
    for name in SCENES.into_iter().filter(|name| available(name)) {
        let project = scene(name);
        let vp = viewport(&db, &project);
        let dl = build_scene(&db, &project, &vp).unwrap();
        let background = Some(Color::WHITE);
        // SAFETY: `target` describes `texture`, a live texture of `gpu`'s device.
        unsafe { renderer.render(&target, &dl, background, ViewTransform::IDENTITY) }.unwrap();
        let on_gpu = gpu.read_rgba(&texture);
        let score = golden::dssim(&render(&db, &project, &vp), &on_gpu, WIDTH, HEIGHT);
        assert!(
            score < THRESHOLD,
            "{name}: Metal against the CPU raster scores {score:.5}, over the threshold \
             {THRESHOLD}"
        );
    }
}

// Projection corpus (#12) -------------------------------------------------
//
// Natural Earth's 1:110m countries and rivers, the whole data extent, in the
// projections of #12: Web Mercator, Equal Earth, Europe's Lambert azimuthal
// equal-area (EPSG:3035), north polar stereographic (EPSG:3413) and
// Robinson, centred on Greenwich and on 150° E. Geographic data is clipped
// to each projection's domain and split where the projection cuts the globe
// before it is projected, so nothing streaks across the map or runs off to
// infinity. The fixtures come from `testdata/fetch.sh` (`make fixtures`; CI
// fetches them first); without them these scenes print `skipped` and pass.

/// The name prefix of the corpus scenes.
const WORLD: &str = "world-";

/// Natural Earth's tables in the corpus scenes and the preset scene, and
/// their files.
const NATURAL_EARTH: [(&str, &str); 4] = [
    ("countries", "ne_110m_admin_0_countries.geojson"),
    ("rivers", "ne_110m_rivers_lake_centerlines.geojson"),
    ("lakes", "ne_110m_lakes.geojson"),
    ("places", "ne_110m_populated_places.geojson"),
];

fn natural_earth_path(file: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../../testdata/natural-earth")
        .join(file)
}

fn has_natural_earth() -> bool {
    NATURAL_EARTH
        .iter()
        .all(|(_, file)| natural_earth_path(file).exists())
}

/// Whether the scene's data is at hand: the corpus and the preset scene
/// need Natural Earth.
fn available(scene: &str) -> bool {
    !(scene.starts_with(WORLD) || scene == PRESETS) || has_natural_earth()
}

/// A corpus scene's map CRS, from its name.
fn world_crs(scene: &str) -> Crs {
    let proj = |definition: &str| Crs::Proj {
        definition: definition.into(),
    };
    match scene.strip_prefix(WORLD) {
        Some("3857") => Crs::WEB_MERCATOR,
        Some("8857") => EQUAL_EARTH,
        Some("3035") => Crs::Epsg { code: 3035 },
        Some("3413") => Crs::Epsg { code: 3413 },
        Some("54030") => proj("ESRI:54030"),
        Some("robin150") => proj("+proj=robin +lon_0=150"),
        _ => panic!("no scene {scene}"),
    }
}

fn world_layers() -> Vec<Layer> {
    vec![
        layer("countries", VectorStyle::default_polygon()),
        layer("rivers", VectorStyle::default_line()),
    ]
}

// Style library (#27) -----------------------------------------------------
//
// The four Natural Earth 1:110m layers with the styles an import gives them,
// from the style library's presets: the seed of #28's reference map.

/// The name of the preset scene.
const PRESETS: &str = "presets-8857";

/// Natural Earth's layers as `Session::import_vector` styles them: the
/// preset for each file's name and geometry, fitted to its columns (the
/// populated places have `NAME` and `POP_MAX`).
fn preset_layers() -> Vec<Layer> {
    use carto_core::library::default_style_for;
    let imported = |table: &str, geometry: &str, columns: &[&str]| {
        let (_, file) = NATURAL_EARTH.iter().find(|(t, _)| *t == table).unwrap();
        let stem = file.trim_end_matches(".geojson");
        layer(table, default_style_for(stem, &[geometry], "geom", columns))
    };
    vec![
        imported("countries", "MULTIPOLYGON", &["NAME", "POP_EST"]),
        imported("lakes", "POLYGON", &["name"]),
        imported("rivers", "LINESTRING", &["name"]),
        imported("places", "POINT", &["NAME", "POP_MAX"]),
    ]
}

#[test]
fn presets_8857() {
    assert_scene(PRESETS);
}

/// Web Mercator: Antarctica stops at 85.05° S instead of running to
/// infinity.
#[test]
fn world_3857() {
    assert_scene("world-3857");
}

#[test]
fn world_8857() {
    assert_scene("world-8857");
}

/// Europe's equal-area projection shows the globe but the antipode's
/// surroundings, not just its area of use.
#[test]
fn world_3035() {
    assert_scene("world-3035");
}

/// North polar stereographic, to 142° from the pole (52° S): no Antarctica
/// filling the map from infinity.
#[test]
fn world_3413() {
    assert_scene("world-3413");
}

#[test]
fn world_54030() {
    assert_scene("world-54030");
}

/// Robinson centred on 150° E, cut at 30° W: Greenland and Antarctica are
/// split there rather than drawn across the map.
#[test]
fn world_robin150() {
    assert_scene("world-robin150");
}

/// Every coordinate of every feature of the corpus, as DuckDB returns it, is
/// finite: no feature is skipped as unprojectable, and none loses vertices
/// the scene builder would drop silently.
#[test]
fn world_scenes_have_only_finite_coordinates() {
    let test = "world_scenes_have_only_finite_coordinates";
    if !has_natural_earth() {
        eprintln!("skipped {test}: run `make fixtures` for Natural Earth");
        return;
    }
    let Some(db) = database(test) else {
        return;
    };
    fn numbers(v: &serde_json::Value, out: &mut Vec<f64>) {
        match v {
            serde_json::Value::Number(n) => out.extend(n.as_f64()),
            serde_json::Value::Array(items) => items.iter().for_each(|i| numbers(i, out)),
            _ => {}
        }
    }
    for name in SCENES.into_iter().filter(|name| name.starts_with(WORLD)) {
        let project = scene(name);
        let vp = viewport(&db, &project);
        let dl = build_scene(&db, &project, &vp).unwrap();
        assert!(
            !dl.warnings.iter().any(|w| w.contains("unprojectable")),
            "{name}: {:?}",
            dl.warnings
        );
        let target = project.crs.to_auth_string();
        for layer in &project.layers {
            let LayerKind::Vector {
                source:
                    VectorSource::Table {
                        table,
                        geometry_column,
                        crs,
                        ..
                    },
                style,
                ..
            } = &layer.kind
            else {
                continue;
            };
            let source_crs = crs.to_auth_string();
            let source = carto_data::TableSource {
                table,
                geometry_column,
                crs: &source_crs,
                generalized: None,
                extra_where: None,
                feature_id_column: None,
                tile_geometry: false,
            };
            let params = carto_data::RenderParams {
                target_crs: &target,
                scale_denominator: 1e8,
                view_bbox: vp.extent,
                window: None,
            };
            let query = carto_data::style_query::compile(&style.rules[0], &source, &params);
            let rows = db.query_styled(&query).unwrap();
            assert!(!rows.is_empty(), "{name}: {table}");
            for row in rows {
                let geometry: serde_json::Value = serde_json::from_str(&row.geojson)
                    .unwrap_or_else(|e| panic!("{name}: {table}: {e}: {}", row.geojson));
                let mut coordinates = Vec::new();
                numbers(&geometry["coordinates"], &mut coordinates);
                assert!(
                    !coordinates.is_empty() && coordinates.iter().all(|c| c.is_finite()),
                    "{name}: {table}: {}",
                    row.geojson
                );
            }
        }
    }
}

/// MVTs use the normal SQL rule, projection and display-list paths. The
/// green imported outline has the exact bounds of the world tile, so it
/// remains registered with the blue tiled fill after reprojection.
#[test]
fn mvt_tiles_render_filter_cache_and_project() {
    use carto_data::tiles::{TileCoord, test_tiles};
    use carto_testkit::tiles::TileServer;
    let server = TileServer::start(|_| Some(("application/x-protobuf", test_tiles::mvt())));
    let db = Database::open_in_memory().unwrap();
    let url = carto_core::TileUrl::Xyz(server.url("/{z}/{x}/{y}.pbf"));
    let table = url.table_name();
    let water = VectorStyle::from_json(r##"{"rules":[{"name":"ocean","filter":"properties->>'class'='ocean'","symbol":{"layers":[{"type":"fill","color":{"sql":"CASE properties->>'class' WHEN 'ocean' THEN '#9cc7e6' ELSE '#ff0000' END"}}]}}]}"##).unwrap();
    let mut project = Project::new("MVT");
    project.layers.push(Layer::vector(
        "water",
        VectorSource::Tiles {
            url,
            source_layer: "water".into(),
            min_zoom: 0,
            max_zoom: 14,
            attribution: None,
            table: table.clone(),
        },
        water,
    ));
    db.execute_batch("CREATE TABLE tile_outline (geom GEOMETRY('EPSG:3857'))")
        .unwrap();
    let world = TileCoord::new(0, 0, 0).unwrap().bounds();
    // An independently sampled source boundary must curve with the tile
    // in another projection; transforming only four corners is a chord.
    let corners = [
        (world.min_x, world.min_y),
        (world.max_x, world.min_y),
        (world.max_x, world.max_y),
        (world.min_x, world.max_y),
        (world.min_x, world.min_y),
    ];
    let mut points = Vec::new();
    for pair in corners.windows(2) {
        for step in 0..256 {
            let t = f64::from(step) / 256.0;
            points.push(format!(
                "{} {}",
                pair[0].0 + (pair[1].0 - pair[0].0) * t,
                pair[0].1 + (pair[1].1 - pair[0].1) * t
            ));
        }
    }
    points.push(format!("{} {}", world.min_x, world.min_y));
    db.conn()
        .execute(
            "INSERT INTO tile_outline VALUES (ST_GeomFromText(CAST(? AS VARCHAR)))",
            [format!("POLYGON (({}))", points.join(","))],
        )
        .unwrap();
    let outline = VectorStyle::from_json(r##"{"generalize":false,"rules":[{"name":"bounds","symbol":{"layers":[{"type":"stroke","color":"#2e7d32","width":1.2}]}}]}"##).unwrap();
    project.layers.push(Layer::vector(
        "Tile bounds",
        VectorSource::Table {
            table: "tile_outline".into(),
            geometry_column: "geom".into(),
            crs: Crs::WEB_MERCATOR,
            derived: None,
        },
        outline,
    ));
    let view = world.padded(0.02);
    for (name, crs, extent) in [
        ("mvt-3857", Crs::WEB_MERCATOR, view),
        (
            "mvt-3857-city",
            Crs::WEB_MERCATOR,
            TileCoord::new(3, 4, 2).unwrap().bounds(),
        ),
        (
            "mvt-8857",
            EQUAL_EARTH,
            Bbox::new(-18e6, -8.5e6, 18e6, 8.5e6),
        ),
    ] {
        project.crs = crs;
        let vp = Viewport::fit(extent, WIDTH, HEIGHT);
        let dl = display_list(&db, &project, &vp);
        let requests = server.requests();
        let again = display_list(&db, &project, &vp);
        assert_eq!(dl, again, "feature IDs and paths are stable");
        assert_eq!(server.requests(), requests, "same view hits the tile cache");
        assert_golden(name, &dl, &vp);
        let svg = write_svg(
            &dl,
            WIDTH,
            HEIGHT,
            Some(Color::WHITE),
            &SvgOptions::default(),
        )
        .unwrap();
        assert!(!svg.svg.contains("#ff0000"), "JSON rule uses ocean colour");
        assert!(svg.svg.contains("#9cc7e6"), "MVT polygon is present");
        #[cfg(feature = "offscreen")]
        {
            use carto_render::metal::MetalRenderer;
            use carto_render::metal::offscreen::Offscreen;
            if let Some(gpu) = Offscreen::for_test(name) {
                let texture = gpu.texture(WIDTH, HEIGHT);
                let target = gpu.target(&texture);
                // SAFETY: gpu owns the device and queue and outlives the renderer.
                let mut renderer =
                    unsafe { MetalRenderer::new(target.device, target.queue) }.unwrap();
                // SAFETY: target describes a live texture owned by gpu.
                unsafe {
                    renderer.render(
                        &target,
                        &dl,
                        Some(Color::WHITE),
                        carto_render::ViewTransform::IDENTITY,
                    )
                }
                .unwrap();
                let pixels = gpu.read_rgba(&texture);
                let cpu = render_rgba(&dl, WIDTH, HEIGHT, Some(Color::WHITE)).unwrap();
                assert!(golden::dssim(&cpu, &pixels, WIDTH, HEIGHT) < THRESHOLD);
            }
        }
    }
    let zooms = db
        .query_json(&format!(
            "SELECT DISTINCT z FROM {} ORDER BY z",
            carto_data::quote_ident(&table)
        ))
        .unwrap();
    assert!(
        zooms.len() >= 2,
        "world and city chose different tile zooms: {zooms:?}"
    );
}

#[test]
fn pmtiles_vector_tiles_render_filter_cache_and_project() {
    use carto_data::pmtiles::{TileType, test_archives};
    use carto_data::tiles::{TileCoord, test_tiles};
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("water.pmtiles");
    let tiles: Vec<_> = (0..=3)
        .flat_map(|z| {
            (0..1 << z).flat_map(move |x| (0..1 << z).map(move |y| (z, x, y, test_tiles::mvt())))
        })
        .collect();
    std::fs::write(
        &path,
        test_archives::archive(
            TileType::Mvt,
            &tiles,
            serde_json::json!({"vector_layers":[{"id":"water","fields":{"class":"String"}}]}),
        ),
    )
    .unwrap();
    let db = Database::open_in_memory().unwrap();
    let url = carto_core::TileUrl::Pmtiles(path.to_str().unwrap().into());
    let table = url.table_name();
    let water = VectorStyle::from_json(r##"{"rules":[{"name":"ocean","filter":"properties->>'class'='ocean'","symbol":{"layers":[{"type":"fill","color":{"sql":"CASE properties->>'class' WHEN 'ocean' THEN '#9cc7e6' ELSE '#ff0000' END"}}]}}]}"##).unwrap();
    let mut project = Project::new("MVT");
    project.layers.push(Layer::vector(
        "water",
        VectorSource::Tiles {
            url,
            source_layer: "water".into(),
            min_zoom: 0,
            max_zoom: 3,
            attribution: None,
            table: table.clone(),
        },
        water,
    ));
    db.execute_batch("CREATE TABLE tile_outline (geom GEOMETRY('EPSG:3857'))")
        .unwrap();
    let world = TileCoord::new(0, 0, 0).unwrap().bounds();
    // An independently sampled source boundary must curve with the tile
    // in another projection; transforming only four corners is a chord.
    let corners = [
        (world.min_x, world.min_y),
        (world.max_x, world.min_y),
        (world.max_x, world.max_y),
        (world.min_x, world.max_y),
        (world.min_x, world.min_y),
    ];
    let mut points = Vec::new();
    for pair in corners.windows(2) {
        for step in 0..256 {
            let t = f64::from(step) / 256.0;
            points.push(format!(
                "{} {}",
                pair[0].0 + (pair[1].0 - pair[0].0) * t,
                pair[0].1 + (pair[1].1 - pair[0].1) * t
            ));
        }
    }
    points.push(format!("{} {}", world.min_x, world.min_y));
    db.conn()
        .execute(
            "INSERT INTO tile_outline VALUES (ST_GeomFromText(CAST(? AS VARCHAR)))",
            [format!("POLYGON (({}))", points.join(","))],
        )
        .unwrap();
    let outline = VectorStyle::from_json(r##"{"generalize":false,"rules":[{"name":"bounds","symbol":{"layers":[{"type":"stroke","color":"#2e7d32","width":1.2}]}}]}"##).unwrap();
    project.layers.push(Layer::vector(
        "Tile bounds",
        VectorSource::Table {
            table: "tile_outline".into(),
            geometry_column: "geom".into(),
            crs: Crs::WEB_MERCATOR,
            derived: None,
        },
        outline,
    ));
    let view = world.padded(0.02);
    for (name, crs, extent) in [
        ("pmtiles-3857", Crs::WEB_MERCATOR, view),
        (
            "pmtiles-3857-city",
            Crs::WEB_MERCATOR,
            TileCoord::new(3, 4, 2).unwrap().bounds(),
        ),
        (
            "pmtiles-8857",
            EQUAL_EARTH,
            Bbox::new(-18e6, -8.5e6, 18e6, 8.5e6),
        ),
    ] {
        project.crs = crs;
        let vp = Viewport::fit(extent, WIDTH, HEIGHT);
        let dl = display_list(&db, &project, &vp);
        let again = display_list(&db, &project, &vp);
        assert_eq!(dl, again, "feature IDs and paths are stable");
        assert_golden(name, &dl, &vp);
        let svg = write_svg(
            &dl,
            WIDTH,
            HEIGHT,
            Some(Color::WHITE),
            &SvgOptions::default(),
        )
        .unwrap();
        assert!(!svg.svg.contains("#ff0000"), "JSON rule uses ocean colour");
        assert!(svg.svg.contains("#9cc7e6"), "MVT polygon is present");
        #[cfg(feature = "offscreen")]
        {
            use carto_render::metal::MetalRenderer;
            use carto_render::metal::offscreen::Offscreen;
            if let Some(gpu) = Offscreen::for_test(name) {
                let texture = gpu.texture(WIDTH, HEIGHT);
                let target = gpu.target(&texture);
                // SAFETY: gpu owns the device and queue and outlives the renderer.
                let mut renderer =
                    unsafe { MetalRenderer::new(target.device, target.queue) }.unwrap();
                // SAFETY: target describes a live texture owned by gpu.
                unsafe {
                    renderer.render(
                        &target,
                        &dl,
                        Some(Color::WHITE),
                        carto_render::ViewTransform::IDENTITY,
                    )
                }
                .unwrap();
                let pixels = gpu.read_rgba(&texture);
                let cpu = render_rgba(&dl, WIDTH, HEIGHT, Some(Color::WHITE)).unwrap();
                assert!(golden::dssim(&cpu, &pixels, WIDTH, HEIGHT) < THRESHOLD);
            }
        }
    }
    let zooms = db
        .query_json(&format!(
            "SELECT DISTINCT z FROM {} ORDER BY z",
            carto_data::quote_ident(&table)
        ))
        .unwrap();
    assert!(
        zooms.len() >= 2,
        "world and city chose different tile zooms: {zooms:?}"
    );
}

// Pages (#840) ------------------------------------------------------------
//
// A page compiled into the display list (`carto_render::page`) draws through
// the same backends as a map. The reference is #837's acceptance page: an A4
// sheet with one 50 × 30 mm rectangle at (20 mm, 20 mm), filled #cc3333 and
// outlined 2 pt black, at 150 dpi (1240 × 1754 px). It is a test of the
// raster backend against a committed image, and of Metal against the raster
// for the same page with a turned and scaled copy of the rectangle.

/// #837's acceptance page, with the outline that makes stroke width visible.
fn a4_page_with_rect(turned: bool) -> (Project, carto_core::art::PageId) {
    use carto_core::art::{Appearance, ArtKind, ArtNode, PT_PER_MM, Page, PageSize, Paint, Stroke};
    let mut page = Page::new("A4", PageSize::A4.size_pt(false));
    let mut node = ArtNode::new(
        "Box",
        ArtKind::Rect {
            w: 50.0 * PT_PER_MM,
            h: 30.0 * PT_PER_MM,
            corner: 0.0,
        },
    );
    node.transform = [1.0, 0.0, 0.0, 1.0, 20.0 * PT_PER_MM, 20.0 * PT_PER_MM];
    node.appearance = Appearance::fill(Paint::solid(Color::rgb(0xcc, 0x33, 0x33)))
        .with_stroke(Some(Stroke::solid(Color::BLACK, 2.0)));
    if turned {
        let mut copy = node.clone();
        copy.id = carto_core::art::ArtId::new();
        let (c, s) = (20f64.to_radians().cos(), 20f64.to_radians().sin());
        copy.transform = [1.5 * c, 1.5 * s, -s, c, 60.0 * PT_PER_MM, 120.0 * PT_PER_MM];
        page.items.push(copy);
    }
    page.items.push(node);
    let mut project = Project::new("Page");
    let id = page.id;
    project.pages.push(page);
    (project, id)
}

#[test]
fn a4_page_with_one_rectangle_at_150_dpi() {
    use carto_render::page::{PageCompileOptions, compile_page, output_size};
    let (project, page) = a4_page_with_rect(false);
    let dl = compile_page(&project, None, page, &PageCompileOptions::default()).unwrap();
    let [w, h] = output_size(project.page(page).unwrap(), false);
    let scale = 150.0 / 72.0;
    let (width, height) = ((w * scale).round() as u32, (h * scale).round() as u32);
    assert_eq!((width, height), (1240, 1754));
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
    golden::assert_png(&golden_dir(), "page-a4-rect-150dpi", &rgba, width, height);
}

/// #927's fixture page `page.paths-a4` (#839): the open S-curve, stroked
/// only, and the closed ring, filled and stroked, compiled under their
/// node transforms and drawn at 150 dpi. The ring is filled between its
/// radii and not in its hole; the open curve is not filled at all.
#[test]
fn a4_page_with_an_open_and_a_closed_path_at_150_dpi() {
    use carto_core::art::Page;
    use carto_render::page::{PageCompileOptions, compile_page, output_size};
    let (_, bytes) = carto_testkit::m5::read("page.paths-a4");
    let page: Page = serde_json::from_slice(&bytes).unwrap();
    let mut project = Project::new("Paths");
    let id = page.id;
    project.pages.push(page);
    let dl = compile_page(&project, None, id, &PageCompileOptions::default()).unwrap();
    let [w, h] = output_size(project.page(id).unwrap(), false);
    let scale = 150.0 / 72.0;
    let (width, height) = ((w * scale).round() as u32, (h * scale).round() as u32);
    assert_eq!((width, height), (1240, 1754));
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
    let pixel = |x_pt: f64, y_pt: f64| {
        let (x, y) = ((x_pt * scale) as usize, (y_pt * scale) as usize);
        let i = (y * width as usize + x) * 4;
        [rgba[i], rgba[i + 1], rgba[i + 2]]
    };
    // The ring, at (140, 440) pt: radii 60 and 25 about (200, 500).
    assert_eq!(pixel(242.0, 500.0), [0x33, 0x66, 0x99], "the ring's body");
    assert_eq!(pixel(200.0, 500.0), [0xff; 3], "the ring's hole");
    // The S-curve, at (300, 700) pt: inked at its midpoint, and the area
    // between it and its chord is paper, not fill.
    assert!(pixel(400.0, 700.0)[0] < 0x80, "the curve's midpoint");
    assert_eq!(pixel(350.0, 690.0), [0xff; 3], "inside the open curve");
    assert_eq!(pixel(450.0, 710.0), [0xff; 3], "inside the open curve");
    golden::assert_png(&golden_dir(), "page-a4-paths-150dpi", &rgba, width, height);
}

/// #845's fixture page `page.text-a4`: the title "Larkspur Range" in
/// Georgia 48 pt at (30, 25) mm and a centred two-line multilingual caption
/// in Helvetica 18 pt, shaped by the label shaper under their node
/// transforms and drawn at 150 dpi. Glyph ink is inside each text's ink
/// box (`art_text::layout`) and the paper just outside it is blank.
#[test]
fn a4_page_with_a_point_text_title_at_150_dpi() {
    use carto_core::art::{ArtKind, Page, TextRun};
    use carto_render::art_text;
    use carto_render::page::{PageCompileOptions, compile_page, output_size};
    let (_, bytes) = carto_testkit::m5::read("page.text-a4");
    let mut page: Page = serde_json::from_slice(&bytes).unwrap();
    // CoreText's system cascade can choose different faces for the Japanese line.
    // Give this pixel fixture an explicit face while keeping the entire caption.
    let ArtKind::Text { content, runs, .. } = &mut page.items[1].kind else {
        panic!("the fixture caption must be text");
    };
    let start = content.rfind('\n').expect("the fixture has two lines") + 1;
    let mut run = TextRun::plain([start, content.len()]);
    run.props.font = Some("Hiragino Sans".into());
    runs.push(run);
    for node in &page.items {
        let layout = art_text::layout(node, &[]).unwrap();
        if layout.substituted {
            eprintln!(
                "skipped a4_page_with_a_point_text_title_at_150_dpi: {} is not installed",
                layout.requested_family
            );
            return;
        }
    }
    let mut project = Project::new("Text");
    let id = page.id;
    project.pages.push(page);
    let dl = compile_page(&project, None, id, &PageCompileOptions::default()).unwrap();
    assert!(dl.warnings.is_empty(), "{:?}", dl.warnings);
    let [w, h] = output_size(project.page(id).unwrap(), false);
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
    let pixel = |x: usize, y: usize| {
        let i = (y * width as usize + x) * 4;
        [rgba[i], rgba[i + 1], rgba[i + 2]]
    };
    let page = project.page(id).unwrap();
    for node in &page.items {
        let [x0, y0, x1, y1] = art_text::layout(node, &[]).unwrap().ink_bounds_pt.unwrap();
        let px = |v: f64| (v * scale).floor() as usize;
        // Some pixel inside the ink box is inked, darker than mid grey.
        let inked = (px(y0)..=px(y1))
            .flat_map(|y| (px(x0)..=px(x1)).map(move |x| (x, y)))
            .filter(|&(x, y)| pixel(x, y)[0] < 0x80)
            .count();
        assert!(inked > 100, "{}: {inked} inked pixels", node.name);
        // A frame 2 pt outside the ink box is paper all round.
        let (l, t, r, b) = (px(x0 - 2.0), px(y0 - 2.0), px(x1 + 2.0), px(y1 + 2.0));
        for x in l..=r {
            assert_eq!(
                pixel(x, t),
                [0xff; 3],
                "{} above its ink at x {x}",
                node.name
            );
            assert_eq!(
                pixel(x, b),
                [0xff; 3],
                "{} below its ink at x {x}",
                node.name
            );
        }
        for y in t..=b {
            assert_eq!(
                pixel(l, y),
                [0xff; 3],
                "{} left of its ink at y {y}",
                node.name
            );
            assert_eq!(
                pixel(r, y),
                [0xff; 3],
                "{} right of its ink at y {y}",
                node.name
            );
        }
    }
    // The title is coloured by its fill, #1a2b3c: its darkest pixel.
    let title = art_text::layout(&page.items[0], &page.items)
        .unwrap()
        .ink_bounds_pt
        .unwrap();
    let darkest = ((title[1] * scale) as usize..(title[3] * scale) as usize)
        .flat_map(|y| {
            ((title[0] * scale) as usize..(title[2] * scale) as usize).map(move |x| (x, y))
        })
        .map(|(x, y)| pixel(x, y))
        .min_by_key(|p| u32::from(p[0]) + u32::from(p[1]) + u32::from(p[2]))
        .unwrap();
    assert_eq!(darkest, [0x1a, 0x2b, 0x3c]);
    golden::assert_png(&golden_dir(), "page-a4-title-150dpi", &rgba, width, height);
}

/// The canvas (#841) draws pages with the Metal backend: a page with a
/// turned, scaled rectangle (`Group::transform`) matches the CPU raster.
#[cfg(feature = "offscreen")]
#[test]
fn a_transformed_page_draws_alike_on_metal_and_the_cpu_raster() {
    use carto_render::metal::MetalRenderer;
    use carto_render::metal::offscreen::Offscreen;
    use carto_render::page::{PageCompileOptions, compile_page};
    let test = "a_transformed_page_draws_alike_on_metal_and_the_cpu_raster";
    let Some(gpu) = Offscreen::for_test(test) else {
        return;
    };
    let (project, page) = a4_page_with_rect(true);
    let dl = compile_page(&project, None, page, &PageCompileOptions::default()).unwrap();
    // 72 dpi: one point a pixel, the page's top 320 × 400 pt.
    let (w, h) = (320, 400);
    let texture = gpu.texture(w, h);
    let target = gpu.target(&texture);
    // SAFETY: `gpu` owns the device and queue and outlives the renderer.
    let mut renderer = unsafe { MetalRenderer::new(target.device, target.queue) }.unwrap();
    // SAFETY: `target` describes `texture`, a live texture of `gpu`'s device.
    unsafe {
        renderer.render(
            &target,
            &dl,
            Some(Color::WHITE),
            carto_render::ViewTransform::IDENTITY,
        )
    }
    .unwrap();
    let on_gpu = gpu.read_rgba(&texture);
    let cpu = render_rgba(&dl, w, h, Some(Color::WHITE)).unwrap();
    let score = golden::dssim(&cpu, &on_gpu, w, h);
    assert!(
        score < THRESHOLD,
        "Metal against the CPU raster: {score:.5}"
    );
}
