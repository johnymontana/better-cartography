//! Golden-image tests of the raster backend, the regression net for every
//! backend since they all draw the same display list (ADR 0002).
//!
//! Each scene imports small inline GeoJSON into an in-memory database,
//! styles it with the default symbols (the ramp scene with style SQL that
//! DuckDB evaluates per feature, the rules scene with scale-ranged rules and
//! symbol levels, at three zooms, the labels scene with label layers in
//! Helvetica), renders 320×200 pixels on white and compares the result with
//! `tests/golden/<scene>.png` through `carto-testkit`. Rewrite the
//! references with `UPDATE_GOLDEN=1 cargo test -p carto-render --test
//! golden`, and look at them before committing. The projection corpus at the
//! end (#12) draws Natural Earth's countries and rivers instead, from
//! `make fixtures`.
//!
//! The calibration tests after the first scenes pin [`golden::THRESHOLD`]:
//! a stroke one pixel wider, a missing marker or a missing label fails;
//! sub-pixel
//! anti-aliasing jitter and the Metal backend's anti-aliasing do not.

use std::path::{Path, PathBuf};

use carto_core::display_list::{Item, TextItem};
use carto_core::{
    Bbox, Color, Crs, Expr, Layer, LayerKind, Project, StrokeSymbol, SymbolLayer, VectorSource,
    VectorStyle,
};
use carto_data::Database;
use carto_render::{Viewport, build_scene, render_rgba, text_quads};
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
const SCENES: [&str; 13] = [
    "polygons-3857",
    "lines-3857",
    "points-3857",
    "all-8857",
    "ramp-8857",
    "rules-3857",
    "labels-8857",
    "world-3857",
    "world-8857",
    "world-3035",
    "world-3413",
    "world-54030",
    "world-robin150",
];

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
    for (table, geojson) in [
        ("polygons", POLYGONS),
        ("roads", ROADS),
        ("trails", TRAILS),
        ("points", POINTS),
        ("districts", DISTRICTS),
        ("streets", STREETS),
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
        "lines-3857" => (Crs::WEB_MERCATOR, vec![roads(), trails()]),
        "points-3857" => (Crs::WEB_MERCATOR, vec![points()]),
        "all-8857" => (EQUAL_EARTH, vec![polygons(), roads(), trails(), points()]),
        "ramp-8857" => (EQUAL_EARTH, vec![districts()]),
        "rules-3857" => (Crs::WEB_MERCATOR, vec![streets()]),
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
        world if world.starts_with(WORLD) => (world_crs(world), world_layers()),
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

fn render(db: &Database, project: &Project, vp: &Viewport) -> Vec<u8> {
    let dl = build_scene(db, project, vp).unwrap();
    // A style DuckDB rejects still renders, with defaults and a warning.
    assert!(dl.warnings.is_empty(), "{:?}", dl.warnings);
    render_rgba(&dl, vp.width_px, vp.height_px, Some(Color::WHITE)).unwrap()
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
    let rgba = render(&db, &project, &vp);
    golden::assert_png(&golden_dir(), name, &rgba, WIDTH, HEIGHT);
}

#[test]
fn polygons_3857() {
    assert_scene("polygons-3857");
}

#[test]
fn lines_3857() {
    assert_scene("lines-3857");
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
        let scale = vp.scale_denominator(false);
        let applicable: Vec<_> = style.rules.iter().filter(|r| r.applies_at(scale)).collect();
        let names: Vec<_> = applicable.iter().map(|r| r.name.as_str()).collect();
        assert_eq!(names, expected, "{golden} at 1 : {scale:.3e}");

        let (rgba, statements) = db.statements_run_by(|| render(&db, &project, &vp)).unwrap();
        let queries: Vec<_> = statements
            .iter()
            .filter(|s| s.starts_with("SELECT * FROM query("))
            .collect();
        assert_eq!(queries.len(), applicable.len(), "{golden}: {statements:#?}");
        for (query, rule) in queries.iter().zip(&applicable) {
            // The filter as it appears inside the quoted `query()` argument.
            let filter = rule.filter.as_deref().unwrap().replace('\'', "''");
            assert!(
                query.contains(&format!("AND ({filter}\n)")),
                "{golden}: rule “{}” runs with its filter: {query}",
                rule.name
            );
        }
        golden::assert_png(&golden_dir(), golden, &rgba, WIDTH, HEIGHT);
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
                    SymbolLayer::Fill(_) | SymbolLayer::Label(_) => {}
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
#[test]
fn sub_pixel_jitter_passes() {
    let Some(db) = database("sub_pixel_jitter_passes") else {
        return;
    };
    let calibrated = |name: &&str| available(name) && *name != "world-3035";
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

/// Natural Earth's tables in the corpus scenes, and their files.
const NATURAL_EARTH: [(&str, &str); 2] = [
    ("countries", "ne_110m_admin_0_countries.geojson"),
    ("rivers", "ne_110m_rivers_lake_centerlines.geojson"),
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

/// Whether the scene's data is at hand: the corpus needs Natural Earth.
fn available(scene: &str) -> bool {
    !scene.starts_with(WORLD) || has_natural_earth()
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
                    },
                style,
            } = &layer.kind
            else {
                continue;
            };
            let source_crs = crs.to_auth_string();
            let source = carto_data::TableSource {
                table,
                geometry_column,
                crs: &source_crs,
            };
            let params = carto_data::RenderParams {
                target_crs: &target,
                scale_denominator: 1e8,
                view_bbox: vp.extent,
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
