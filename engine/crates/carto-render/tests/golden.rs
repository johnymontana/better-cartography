//! Golden-image tests of the raster backend, the regression net for every
//! backend since they all draw the same display list (ADR 0002).
//!
//! Each scene imports small inline GeoJSON into an in-memory database,
//! styles it with the default symbols (the ramp scene with style SQL that
//! DuckDB evaluates per feature), renders 320×200 pixels on white and
//! compares the result with `tests/golden/<scene>.png` through
//! `carto-testkit`. Rewrite the references with
//! `UPDATE_GOLDEN=1 cargo test -p carto-render --test golden`, and look at
//! them before committing.
//!
//! The calibration tests at the end pin [`golden::THRESHOLD`]: a stroke one
//! pixel wider or a missing marker fails; sub-pixel anti-aliasing jitter and
//! the Metal backend's anti-aliasing do not.

use std::path::{Path, PathBuf};

use carto_core::{
    Bbox, Color, Crs, Expr, Layer, LayerKind, Project, StrokeSymbol, SymbolLayer, VectorSource,
    VectorStyle,
};
use carto_data::Database;
use carto_render::{Viewport, build_scene, render_rgba};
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

const EQUAL_EARTH: Crs = Crs::Epsg { code: 8857 };

/// Every golden scene, by reference name.
const SCENES: [&str; 5] = [
    "polygons-3857",
    "lines-3857",
    "points-3857",
    "all-8857",
    "ramp-8857",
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
    ] {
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
    let (crs, layers) = match name {
        "polygons-3857" => (Crs::WEB_MERCATOR, vec![polygons()]),
        "lines-3857" => (Crs::WEB_MERCATOR, vec![roads(), trails()]),
        "points-3857" => (Crs::WEB_MERCATOR, vec![points()]),
        "all-8857" => (EQUAL_EARTH, vec![polygons(), roads(), trails(), points()]),
        "ramp-8857" => (EQUAL_EARTH, vec![districts()]),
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
                    SymbolLayer::Fill(_) => {}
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

/// Anti-aliasing noise does not fail: the whole view moved by 0.3 px right
/// and down, so every edge lands at a different sub-pixel position and only
/// its anti-aliasing changes.
#[test]
fn sub_pixel_jitter_passes() {
    let Some(db) = database("sub_pixel_jitter_passes") else {
        return;
    };
    for name in SCENES {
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
    for name in SCENES {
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
