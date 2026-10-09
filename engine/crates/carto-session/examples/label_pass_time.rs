//! Cost of the whole label pass (PLAN §4.7 step 3) on the acceptance scene
//! of #20: Natural Earth countries, rivers and populated places, each
//! labelled, in Equal Earth, at the world view and over Europe; then over
//! Vienna at about 1 : 10 000 with the countries' outlines flagged as
//! obstacles (`"obstacle": "outline"`), where every country outline in the
//! scene is thousands of points long.
//!
//! Times `build_scene` as styled and again with every label symbol layer
//! taken out; the difference is the label pass: resolving each feature's
//! label, shaping every text with SkParagraph, generating candidates (the
//! pole of inaccessibility of every polygon included), collecting
//! obstacles and placing. `cargo bench -p carto-labels` times the
//! placement step alone.
//!
//! ```sh
//! cd engine
//! cargo run -p carto-session --example label_pass_time
//! ```
//!
//! Add `--release` for optimized workspace crates (`make app` builds them
//! unoptimized, with optimized dependencies: SkParagraph, DuckDB). Options:
//! `--size WxH` in points (default 1280x800, the scene the canvas builds
//! for a 1280×800 pt window), `--runs N` per view (default 10), `--dir DIR`
//! with the GeoJSON files (default `../testdata/natural-earth`, as
//! `make fixtures` fetches them).

use std::error::Error;
use std::path::PathBuf;
use std::time::{Duration, Instant};

use carto_core::display_list::{Group, Item};
use carto_core::{LabelObstacle, LayerKind, Project, SymbolLayer, VectorStyle};
use carto_render::{Viewport, build_scene};
use carto_session::{Bbox, Session};
use serde_json::json;

fn main() -> Result<(), Box<dyn Error>> {
    let (mut width, mut height, mut runs) = (1280u32, 800u32, 10usize);
    let mut dir = PathBuf::from("../testdata/natural-earth");
    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--size" => {
                let v = args.next().ok_or("--size WxH")?;
                let (w, h) = v.split_once('x').ok_or("--size WxH")?;
                (width, height) = (w.parse()?, h.parse()?);
            }
            "--runs" => runs = args.next().ok_or("--runs N")?.parse::<usize>()?.max(1),
            "--dir" => dir = args.next().ok_or("--dir DIR")?.into(),
            _ => return Err("usage: label_pass_time [--size WxH] [--runs N] [--dir DIR]".into()),
        }
    }

    let mut s = Session::new("label pass");
    let halo = json!({"color": "#ffffff", "width": 1.25});
    let layers = [
        (
            "ne_110m_admin_0_countries",
            VectorStyle::default_polygon(),
            json!({"type": "label", "text": {"sql": "NAME"}, "size": 10, "color": "#37474f",
                "font": {"weight": 600}, "halo": halo, "priority": {"sql": "POP_EST / 20"}}),
        ),
        (
            "ne_110m_rivers_lake_centerlines",
            VectorStyle::default_line(),
            json!({"type": "label", "text": {"sql": "name"}, "size": 9, "color": "#1565c0",
                "font": {"italic": true}, "halo": halo, "placement": {"type": "line"},
                "priority": 1e7}),
        ),
        (
            "ne_110m_populated_places",
            VectorStyle::default_point(),
            json!({"type": "label", "text": {"sql": "NAME"}, "size": 9, "color": "#212121",
                "halo": halo, "priority": {"sql": "POP_MAX"}}),
        ),
    ];
    for (name, base, label) in layers {
        let path = dir.join(format!("{name}.geojson"));
        if !path.exists() {
            return Err(format!("{} is missing: run `make fixtures`", path.display()).into());
        }
        let id = s.import_vector(&path, None)?.id;
        let mut style = serde_json::to_value(base)?;
        style["rules"][0]["symbol"]["layers"]
            .as_array_mut()
            .ok_or("a default style has one rule")?
            .push(label);
        s.set_style_json(&id, &style.to_string())?;
    }
    s.set_crs("EPSG:8857")?;
    let world = s.view_extent();
    // 12° W to 40° E, 34° N to 62° N in Equal Earth metres.
    let row = s.database().ok_or("no database")?.query_json(
        "SELECT ST_XMin(b) AS x0, ST_YMin(b) AS y0, ST_XMax(b) AS x1, ST_YMax(b) AS y1 \
         FROM (SELECT ST_Transform(ST_MakeEnvelope(-12, 34, 40, 62), 'EPSG:4326', \
         'EPSG:8857', true) AS b)",
    )?;
    let v: serde_json::Value = serde_json::from_str(&row[0])?;
    let n = |k: &str| v[k].as_f64().unwrap_or(f64::NAN);
    let europe = Bbox::new(n("x0"), n("y0"), n("x1"), n("y1"));
    // Vienna, about 1 : 10 000: as many metres across as the view has
    // points, times 10 000 points' worth of metres (0.3528 mm each).
    let row = s.database().ok_or("no database")?.query_json(
        "SELECT ST_X(p) AS x, ST_Y(p) AS y FROM (SELECT ST_Transform(ST_Point(16.37, 48.21), \
         'EPSG:4326', 'EPSG:8857', true) AS p)",
    )?;
    let v: serde_json::Value = serde_json::from_str(&row[0])?;
    let (x, y) = (n2(&v, "x"), n2(&v, "y"));
    let half_w = f64::from(width) * 0.0254 / 72.0 * 10_000.0 / 2.0;
    let half_h = half_w * f64::from(height) / f64::from(width);
    let vienna = Bbox::new(x - half_w, y - half_h, x + half_w, y + half_h);

    let db = s.database().ok_or("no database")?;
    let mut obstacles = s.project().clone();
    for layer in &mut obstacles.layers {
        if let LayerKind::Vector { style, .. } = &mut layer.kind
            && layer.name.contains("countries")
        {
            style.obstacle = LabelObstacle::Outline;
        }
    }
    println!(
        "Natural Earth 110m countries, rivers and places in EPSG:8857, {width}×{height} pt, \
         median of {runs} runs ({} build)",
        if cfg!(debug_assertions) {
            "debug"
        } else {
            "release"
        }
    );
    let cases = [
        ("world", world, s.project()),
        ("Europe", europe, s.project()),
        ("Vienna", vienna, &obstacles),
    ];
    for (name, extent, labelled) in cases {
        let unlabelled = without_labels(labelled);
        let vp = Viewport::fit(extent, width, height);
        let time = |project: &Project| -> Result<(Duration, usize, usize), Box<dyn Error>> {
            let mut times = Vec::with_capacity(runs);
            let (mut placed, mut warnings) = (0, 0);
            // One build to warm caches (fonts, DuckDB), then the runs.
            build_scene(db, project, &vp)?;
            for _ in 0..runs {
                let start = Instant::now();
                let dl = build_scene(db, project, &vp)?;
                times.push(start.elapsed());
                placed = dl
                    .root
                    .items
                    .last()
                    .map_or(0, |item| texts(std::slice::from_ref(item)));
                warnings = dl.warnings.len();
            }
            times.sort();
            Ok((times[times.len() / 2], placed, warnings))
        };
        let (with, placed, warnings) = time(labelled)?;
        let (without, _, _) = time(&unlabelled)?;
        println!(
            "{name:<7} scene {:7.1} ms, without labels {:7.1} ms: label pass {:7.1} ms, \
             {placed} labels placed, {warnings} warnings",
            ms(with),
            ms(without),
            ms(with.saturating_sub(without)),
        );
    }
    Ok(())
}

fn n2(v: &serde_json::Value, k: &str) -> f64 {
    v[k].as_f64().unwrap_or(f64::NAN)
}

/// `project` with every label symbol layer taken out.
fn without_labels(project: &Project) -> Project {
    let mut project = project.clone();
    for layer in &mut project.layers {
        if let LayerKind::Vector { style, .. } = &mut layer.kind {
            for rule in &mut style.rules {
                rule.symbol
                    .layers
                    .retain(|l| !matches!(l, SymbolLayer::Label(_)));
            }
        }
    }
    project
}

/// The number of texts in `items`, groups included.
fn texts(items: &[Item]) -> usize {
    items
        .iter()
        .map(|item| match item {
            Item::Text(_) => 1,
            Item::Group(Group { items, .. }) => texts(items),
            Item::Path(_) | Item::Image(_) => 0,
        })
        .sum()
}

fn ms(d: Duration) -> f64 {
    d.as_secs_f64() * 1e3
}
