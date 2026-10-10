//! `cargo bench --workspace --bench scene --profile dev`: building and
//! drawing scenes (#10).
//!
//! Before handing over to criterion this asserts absolute budgets, on the
//! best of a few runs so that a busy machine does not fail them:
//!
//! - the Natural Earth 1:110 m countries, rivers and populated places at the
//!   world view in Equal Earth, 1280 × 800 pt: `build_scene` and the CPU
//!   raster (`render_rgba`), each within [`NATURAL_EARTH_BUDGET`];
//! - a cold canvas frame of a GeoParquet layer of a million points, as the
//!   app gets it: the render thread builds the scene
//!   ([`SceneCache::settled_scene`]) and, with a Metal device, the Metal
//!   backend draws it at 2560 × 1600 px with its pictures. PLAN §4.7 wants
//!   the first paint of a large GeoParquet layer within two seconds
//!   ([`FIRST_FRAME_BUDGET`]).
//!
//! The Natural Earth part needs `make fixtures` and is skipped without it.
//! CI runs `-- --test`: the budgets, then each benchmark once. It runs in
//! the dev profile, whose dependencies (and `carto-data`, `carto-render`) are
//! optimized, like the app's debug engine; building DuckDB and Skia's
//! bindings again for the bench profile would take CI longer than the
//! benchmarks.
//!
//! It is also a regression gate: given a saved baseline (`-- --baseline
//! <name>`, or `--baseline-lenient`) it fails when a benchmark's median is
//! more than [`TOLERANCE`] slower than there. On one machine, `make
//! bench-scene-baseline` saves the baseline `main` and `make bench-scene`
//! compares with it after a change, as `carto-labels`' place bench does.
//!
//! `scripts/bench-scene-ab.sh BASE` (`make bench-scene-ab`) is the gate CI
//! runs on every pull request that changes the engine, against the commit
//! the pull request merges into. A baseline saved by an earlier CI run would
//! not do: hosted runners differ from each other by more than the tolerance.
//! The script builds this bench for BASE and for the commit checked out, and
//! runs the two executables in alternation, BASE, head, BASE, head, each run
//! saved as a baseline (`ab-base-1`, `ab-head-1`, …). Run one after the
//! other, a second run of the same code on a hosted runner came out from 13 %
//! faster to 40 % slower than the first (#120), so each side gets an early
//! and a late slot and its time is the best (lowest) median of its runs: one
//! slow run on either side drops out. The last run compares, told the runs
//! of each side by [`AB_BASE_ENV`] and [`AB_HEAD_ENV`]; [`SKIP_BUDGETS_ENV`]
//! leaves the budgets to CI's `Scene budget` step, which asserts them just
//! before.

use std::hint::black_box;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use carto_core::{Bbox, Color, Crs, Layer, Project, VectorSource, VectorStyle};
use carto_data::Database;
use carto_render::metal::MetalRenderer;
use carto_render::metal::offscreen::Offscreen;
use carto_render::{SceneCache, ViewTransform, Viewport, build_scene, render_rgba};
use criterion::{Criterion, criterion_group};

/// `build_scene` or `render_rgba` of the Natural Earth world view.
const NATURAL_EARTH_BUDGET: Duration = Duration::from_millis(100);
/// A million points: render thread build and first Metal frame.
const FIRST_FRAME_BUDGET: Duration = Duration::from_secs(2);
/// How much slower than the baseline a benchmark's median may be.
const TOLERANCE: f64 = 0.20;
/// Set on `scripts/bench-scene-ab.sh`'s runs: skip the budgets.
const SKIP_BUDGETS_ENV: &str = "SCENE_SKIP_BUDGETS";
/// The baselines a comparison takes as the base side's runs, comma-separated
/// (`ab-base-1,ab-base-2`); with it, [`AB_HEAD_ENV`] names the head side's
/// (`new`, this run, when unset).
const AB_BASE_ENV: &str = "SCENE_AB_BASE";
const AB_HEAD_ENV: &str = "SCENE_AB_HEAD";
/// The criterion group, and its benchmarks, as criterion names them and
/// their directories.
const GROUP: &str = "scene";
const BUILD: &str = "build_scene natural earth 110m";
const RASTER: &str = "render_rgba natural earth 110m";
const FIRST_FRAME: &str = "first frame 1M points";
const POINTS: u64 = 1_000_000;

/// The 1:110 m countries, rivers and places in Equal Earth at the world
/// view, 1280 × 800 pt; `None` without the fixtures.
fn natural_earth() -> Option<(Database, Project, Viewport)> {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../testdata/natural-earth");
    let db = Database::open_in_memory().expect("database");
    let mut project = Project::new("natural earth");
    project.crs = Crs::parse_auth_string("EPSG:8857");
    for (name, style) in [
        ("ne_110m_admin_0_countries", VectorStyle::default_polygon()),
        (
            "ne_110m_rivers_lake_centerlines",
            VectorStyle::default_line(),
        ),
        ("ne_110m_populated_places", VectorStyle::default_point()),
    ] {
        let path = dir.join(format!("{name}.geojson"));
        if !path.exists() {
            println!("skipped the Natural Earth benchmarks: run `make fixtures`");
            return None;
        }
        db.import_vector(&path, name).expect("import");
        project.layers.push(table_layer(name, Crs::WGS84, style));
    }
    let world = Bbox::new(-1.75e7, -9e6, 1.75e7, 9e6);
    Some((db, project, Viewport::fit(world, 1280, 800)))
}

/// A GeoParquet file of a million random points, as DuckDB writes it,
/// imported into a Web Mercator map at the world view, 1280 × 800 pt.
fn million_points() -> (Database, Project, Viewport, tempfile::TempDir) {
    let tmp = tempfile::tempdir().expect("temporary directory");
    let path = tmp.path().join("points.parquet");
    let db = Database::open_in_memory().expect("database");
    db.execute_batch(&format!(
        "COPY (SELECT ST_Point(random() * 360 - 180, random() * 170 - 85) AS geom, i AS id \
         FROM range({POINTS}) r(i)) TO '{}' (FORMAT parquet)",
        path.display()
    ))
    .expect("write GeoParquet");
    let summary = db.import_vector(&path, "points").expect("import");
    let crs = Crs::parse_auth_string(summary.crs.as_deref().unwrap_or("EPSG:4326"));
    let mut project = Project::new("points");
    project.crs = Crs::WEB_MERCATOR;
    project
        .layers
        .push(table_layer("points", crs, VectorStyle::default_point()));
    let world = Bbox::new(-2.0e7, -1.6e7, 2.0e7, 1.9e7);
    (db, project, Viewport::fit(world, 1280, 800), tmp)
}

fn table_layer(table: &str, crs: Crs, style: VectorStyle) -> Layer {
    Layer::vector(
        table,
        VectorSource::Table {
            table: table.into(),
            geometry_column: "geom".into(),
            crs,
        },
        style,
    )
}

/// The GPU the canvas frames are drawn with: the system's, a renderer that
/// lives across frames, as the app's does, and a 2560 × 1600 px target.
struct Gpu {
    offscreen: Offscreen,
    renderer: MetalRenderer,
    texture: carto_render::metal::offscreen::Texture,
}

impl Gpu {
    fn new() -> Option<Gpu> {
        let offscreen = Offscreen::system_default()?;
        let texture = offscreen.texture(2560, 1600);
        let target = offscreen.target(&texture);
        // SAFETY: the offscreen device and queue outlive the renderer.
        let renderer = unsafe { MetalRenderer::new(target.device, target.queue) }.ok()?;
        Some(Gpu {
            offscreen,
            renderer,
            texture,
        })
    }
}

/// A cold canvas frame: a new scene cache (and render thread) builds the
/// scene, and with a GPU the Metal backend draws it, recording its
/// pictures, at 2 px per point. Every run is cold: a new cache has a data
/// version of its own, so no layer picture an earlier run recorded on this
/// thread matches its keys.
fn first_frame(db: &Database, project: &Project, vp: Viewport, gpu: Option<&mut Gpu>) {
    let mut cache = SceneCache::new();
    let frame = cache.settled_scene(db, project, vp).expect("scene");
    if let Some(gpu) = gpu {
        let recorded = carto_render::picture::pictures_recorded();
        let target = gpu.offscreen.target(&gpu.texture);
        // SAFETY: the offscreen device, queue and texture outlive the call.
        unsafe {
            gpu.renderer.render_scene(
                &target,
                frame.list,
                frame.pictures,
                Some(Color::WHITE),
                ViewTransform::IDENTITY.then_scale(2.0),
            )
        }
        .expect("draw");
        gpu.offscreen.finish(&gpu.texture);
        assert_eq!(
            carto_render::picture::pictures_recorded() - recorded,
            2,
            "the frame recorded the points layer's picture and the scene's"
        );
    }
}

fn best_of(runs: usize, mut f: impl FnMut()) -> Duration {
    (0..runs)
        .map(|_| {
            let start = Instant::now();
            f();
            start.elapsed()
        })
        .min()
        .expect("at least one run")
}

fn assert_budgets(mut gpu: Option<Gpu>) {
    if let Some((db, project, vp)) = natural_earth() {
        let dl = build_scene(&db, &project, &vp).expect("scene");
        let build = best_of(5, || {
            black_box(build_scene(&db, &project, &vp).expect("scene"));
        });
        let raster = best_of(5, || {
            black_box(render_rgba(&dl, vp.width_px, vp.height_px, Some(Color::WHITE)).unwrap());
        });
        println!(
            "Natural Earth 1:110 m, {} items: build_scene {build:?}, render_rgba {raster:?} \
             (budget {NATURAL_EARTH_BUDGET:?} each)",
            dl.root.leaf_count()
        );
        assert!(
            build < NATURAL_EARTH_BUDGET && raster < NATURAL_EARTH_BUDGET,
            "over the {NATURAL_EARTH_BUDGET:?} budget"
        );
    }
    let (db, project, vp, _tmp) = million_points();
    let first = best_of(3, || first_frame(&db, &project, vp, gpu.as_mut()));
    println!(
        "{POINTS} points from GeoParquet: first canvas frame in {first:?}{} (budget {:?})",
        if gpu.is_some() {
            ", Metal"
        } else {
            ", scene only: no Metal device"
        },
        FIRST_FRAME_BUDGET
    );
    assert!(
        first < FIRST_FRAME_BUDGET,
        "the first frame took {first:?}, over the {FIRST_FRAME_BUDGET:?} budget"
    );
}

fn bench(c: &mut Criterion) {
    let mut gpu = Gpu::new();
    let mut group = c.benchmark_group(GROUP);
    if let Some((db, project, vp)) = natural_earth() {
        group.bench_function(BUILD, |b| {
            b.iter(|| build_scene(&db, black_box(&project), &vp).unwrap())
        });
        let dl = build_scene(&db, &project, &vp).unwrap();
        group.bench_function(RASTER, |b| {
            b.iter(|| render_rgba(black_box(&dl), vp.width_px, vp.height_px, None).unwrap())
        });
    }
    let (db, project, vp, _tmp) = million_points();
    group.sample_size(10);
    group.bench_function(FIRST_FRAME, |b| {
        b.iter(|| first_frame(&db, black_box(&project), vp, gpu.as_mut()))
    });
    group.finish();
}

criterion_group!(benches, bench);

/// What the gate compares: each side's runs, as criterion names them in
/// this group's directory (a baseline, or `new` for this run).
struct Comparison {
    base: Vec<String>,
    head: Vec<String>,
}

impl Comparison {
    /// [`AB_BASE_ENV`] and [`AB_HEAD_ENV`], as `scripts/bench-scene-ab.sh`
    /// sets them on its last run; else this run against the baseline of
    /// `--baseline <name>` or `--baseline-lenient <name>` (also written
    /// `--baseline=<name>`). None when the run only ran each benchmark once
    /// (`--test`) or names nothing to compare with.
    fn requested() -> Option<Comparison> {
        let args: Vec<String> = std::env::args().collect();
        if args.iter().any(|a| a == "--test") {
            return None;
        }
        let this_run = || vec!["new".to_string()];
        if let Some(base) = env_list(AB_BASE_ENV) {
            let head = env_list(AB_HEAD_ENV).unwrap_or_else(this_run);
            return Some(Comparison { base, head });
        }
        let baseline = args.iter().enumerate().find_map(|(i, arg)| {
            ["--baseline", "--baseline-lenient"]
                .iter()
                .find_map(|flag| {
                    if arg == flag {
                        args.get(i + 1).cloned()
                    } else {
                        arg.strip_prefix(flag)?
                            .strip_prefix('=')
                            .map(str::to_string)
                    }
                })
        })?;
        Some(Comparison {
            base: vec![baseline],
            head: this_run(),
        })
    }
}

/// The comma-separated names in environment variable `var`, if any.
fn env_list(var: &str) -> Option<Vec<String>> {
    let names: Vec<String> = std::env::var(var)
        .ok()?
        .split(',')
        .map(str::trim)
        .filter(|name| !name.is_empty())
        .map(str::to_string)
        .collect();
    (!names.is_empty()).then_some(names)
}

/// Where criterion keeps this group's results, found as criterion finds
/// them: `$CRITERION_HOME`, else `criterion` in the Cargo target directory.
fn group_home() -> PathBuf {
    if let Some(home) = std::env::var_os("CRITERION_HOME") {
        return PathBuf::from(home).join(GROUP);
    }
    let target = std::env::var_os("CARGO_TARGET_DIR")
        .map(PathBuf::from)
        .or_else(|| {
            let output = std::process::Command::new(std::env::var_os("CARGO")?)
                .args(["metadata", "--format-version", "1", "--no-deps"])
                .output()
                .ok()?;
            let metadata: serde_json::Value = serde_json::from_slice(&output.stdout).ok()?;
            metadata["target_directory"].as_str().map(PathBuf::from)
        })
        .unwrap_or_else(|| "target".into());
    target.join("criterion").join(GROUP)
}

/// The median of a benchmark's run (`new`) or of a baseline, in
/// nanoseconds, from criterion's `estimates.json`.
fn median(home: &Path, bench: &str, run: &str) -> Option<f64> {
    let path = home.join(bench).join(run).join("estimates.json");
    let json: serde_json::Value = serde_json::from_slice(&std::fs::read(path).ok()?).ok()?;
    json["median"]["point_estimate"].as_f64()
}

/// The medians of `bench` on one side of a comparison, in nanoseconds, of
/// those of its `runs` that have results, in the order given.
fn medians(home: &Path, bench: &str, runs: &[String]) -> Vec<f64> {
    runs.iter()
        .filter_map(|run| median(home, bench, run))
        .collect()
}

/// Fail when a benchmark's time on the head side is over [`TOLERANCE`]
/// slower than on the base side, each side's time the best (lowest) median
/// of its runs. A benchmark without results on a side (no fixtures, or no
/// such baseline: `--baseline-lenient`, a base without the benchmark) is
/// reported and passes.
fn assert_no_regression(comparison: &Comparison) {
    let home = group_home();
    let names = comparison
        .base
        .iter()
        .map(|run| format!("“{run}”"))
        .collect::<Vec<_>>()
        .join(", ");
    let several = comparison.base.len() > 1 || comparison.head.len() > 1;
    let ms = |medians: &[f64]| {
        medians
            .iter()
            .map(|m| format!("{:.3}", m / 1e6))
            .collect::<Vec<_>>()
            .join(", ")
    };
    let mut regressions = Vec::new();
    for bench in [BUILD, RASTER, FIRST_FRAME] {
        let head = medians(&home, bench, &comparison.head);
        let base = medians(&home, bench, &comparison.base);
        let (Some(now), Some(then)) = (
            head.iter().copied().min_by(f64::total_cmp),
            base.iter().copied().min_by(f64::total_cmp),
        ) else {
            if head.is_empty() {
                println!("{bench}: not run");
            } else {
                println!("{bench}: no baseline {names} to compare with");
            }
            continue;
        };
        let change = now / then - 1.0;
        let verdict = if change > TOLERANCE {
            regressions.push(bench);
            "REGRESSED"
        } else {
            "ok"
        };
        let against = if several {
            format!(
                ", the best of each side's runs (head {}; base {} ms)",
                ms(&head),
                ms(&base)
            )
        } else {
            format!(" in baseline {names}")
        };
        println!(
            "{bench}: median {:.3} ms against {:.3} ms{against}: {:+.1} % \
             (tolerance +{:.0} %) {verdict}",
            now / 1e6,
            then / 1e6,
            change * 100.0,
            TOLERANCE * 100.0
        );
    }
    assert!(
        regressions.is_empty(),
        "slower than {names} by more than {:.0} %: {regressions:?}",
        TOLERANCE * 100.0
    );
}

fn main() {
    if std::env::var_os(SKIP_BUDGETS_ENV).is_none() {
        assert_budgets(Gpu::new());
    }
    benches();
    Criterion::default().configure_from_args().final_summary();
    if let Some(comparison) = Comparison::requested() {
        assert_no_regression(&comparison);
    }
}
