//! `cargo bench --workspace --bench scene --profile dev`: building and
//! drawing scenes (#10).
//!
//! Before handing over to criterion this asserts absolute budgets, on the
//! best of a few runs so that a busy machine does not fail them:
//!
//! - the Natural Earth 1:110 m countries, rivers and populated places at the
//!   world view in Equal Earth, 1280 × 800 pt: `build_scene` and the CPU
//!   raster (`render_rgba`), each within [`NATURAL_EARTH_BUDGET`];
//! - the Natural Earth 1:10 m countries at the world view in Equal Earth,
//!   1600 × 1000 pt: `build_scene`, from the copy simplified for the scale
//!   (#11), within [`COUNTRIES_10M_BUDGET`] (only with
//!   `testdata/fetch.sh --10m`, so not on CI);
//! - a million short lines in a 10° square, as a roads layer, at about
//!   1 : 25 000 over a small part of it, 1280 × 800 pt, where the layer is
//!   already read from its copy simplified for the scale (#11) joined to the
//!   table: its `build_scene` is printed beside that of the table as
//!   stored, and may be at most [`MID_SCALE_LINES_FACTOR`] times slower (a
//!   join that read the whole table made it 2.5 times slower, and each
//!   query 15 to 30 times);
//! - a cold canvas frame of a GeoParquet layer of a million points, as the
//!   app gets it: the render thread builds the scene
//!   ([`SceneCache::settled_scene`]) and, with a Metal device, the Metal
//!   backend draws it at 2560 × 1600 px with its pictures. PLAN §4.7 wants
//!   the first paint of a large GeoParquet layer within two seconds
//!   ([`FIRST_FRAME_BUDGET`]);
//! - a canvas frame of a vector tile layer (#272) whose view has half its
//!   16 tiles cached and the other half held on a loopback server for as
//!   long as the bench runs: the scene of the cached tiles is rebuilt
//!   (the data changed) and published while every fetch is still held,
//!   within [`PENDING_TILES_BUDGET`]. A frame that waited for a fetch would
//!   take the request's 30 s timeout. Nothing leaves the machine.
//!
//! PLAN §4.7's two seconds are for an M2 MacBook Air; on a hosted CI runner
//! the frame takes 1.2 to 1.7 s, and a slow stretch of the runner once took
//! all three cold frames past 2 s (#134). A miss of the two seconds is
//! therefore measured again before it counts, and [`BUDGET_FACTOR_ENV`]
//! (CI sets 1.5) turns a miss that persists into a warning up to that
//! multiple of the budget: CI's check catches gross regressions, a frame of
//! 3 s or more, and the interleaved gate below the small ones. Without the
//! variable the two seconds hold.
//!
//! The Natural Earth part needs `make fixtures` and is skipped without it.
//! CI runs `-- --test`: the budgets, then each benchmark once. It runs in
//! the dev profile, whose dependencies (and `carto-data`, `carto-render`) are
//! optimized, like the app's debug engine; building DuckDB and Skia's
//! bindings again for the bench profile would take CI longer than the
//! benchmarks.
//!
//! On one machine it is also a regression gate: given a saved baseline
//! (`-- --baseline <name>`, or `--baseline-lenient`) it fails when a
//! benchmark's median is more than [`BASELINE_TOLERANCE`] slower than there.
//! `make bench-scene-baseline` saves the baseline `main` and `make
//! bench-scene` compares with it after a change, as `carto-labels`' place
//! bench does.
//!
//! # The interleaved comparison
//!
//! CI's gate compares two commits on one hosted runner:
//! `scripts/bench-scene-ab.sh BASE` (`make bench-scene-ab`) builds this bench
//! for BASE and for the commit checked out, and runs the latter with
//! [`AB_BASE_ENV`] naming the former. It then measures nothing itself: it
//! starts both executables as servers ([`AB_SERVE_ENV`]), which set up the
//! same work as the benchmarks, and asks them for one turn of a benchmark at
//! a time, alternately, base and head, head and base, so that the two sides
//! share the runner's every slow and fast moment ([`AB_PLAN`]). A benchmark
//! regresses when the median over the rounds of head's time over base's is
//! more than [`TOLERANCE`] above 1.
//!
//! Runs of the same code one after the other, as the gate compared them
//! until #120, differ by too much for that: on a hosted runner the medians
//! of eight criterion runs of `build_scene` in a row spread over 33 %, and
//! the second of two runs came out from 9 % faster to 31 % slower than the
//! first. The runner's speed drifts over seconds, and a run catches its own
//! stretch of it, while within one run the medians of the odd and the even
//! samples agreed within 2.2 %. Interleaved, two sides of the same code
//! differed by at most 2.6 %. A baseline saved by an earlier CI run would
//! not do either: hosted runners differ from each other by more still.

use std::ffi::OsStr;
use std::hint::black_box;
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};
use std::time::{Duration, Instant};

use std::sync::Arc;
use std::sync::mpsc::{Receiver, channel};

use carto_core::display_list::DisplayList;
use carto_core::{Bbox, Color, Crs, Layer, LayerKind, Project, TileUrl, VectorSource, VectorStyle};
use carto_data::Database;
use carto_data::tiles::{TileCoord, XyzFetcher};
use carto_render::metal::MetalRenderer;
use carto_render::metal::offscreen::Offscreen;
use carto_render::{FrameKind, SceneCache, ViewTransform, Viewport, build_scene, render_rgba};
use carto_testkit::catalog::server::{Fault, FaultServer, Gate, Resource};
use criterion::{Criterion, criterion_group};

/// `build_scene` or `render_rgba` of the Natural Earth world view.
const NATURAL_EARTH_BUDGET: Duration = Duration::from_millis(100);
/// `build_scene` of the 1:10 m countries at the world view, once their copy
/// simplified for the scale exists (#11).
const COUNTRIES_10M_BUDGET: Duration = Duration::from_millis(50);
/// How many times slower than the table as stored `build_scene` of the
/// million lines at 1 : 25 000 may be, read from its simplified copy.
const MID_SCALE_LINES_FACTOR: f64 = 1.5;
/// A million points: render thread build and first Metal frame.
const FIRST_FRAME_BUDGET: Duration = Duration::from_secs(2);
/// A canvas frame of a vector tile layer with fetches held (#272): the
/// scene of its cached tiles, rebuilt and published.
const PENDING_TILES_BUDGET: Duration = Duration::from_millis(250);
/// The longest the bench waits for a scene it asked for: a hang guard.
const HANG_GUARD: Duration = Duration::from_secs(60);
/// A multiple of [`FIRST_FRAME_BUDGET`], at least 1, that a first frame may
/// take, with a warning, after it missed the budget twice: CI's hosted
/// runners are not the machine the budget is for (#134). Unset, 1.
const BUDGET_FACTOR_ENV: &str = "SCENE_BUDGET_FACTOR";
/// Cold first frames per measurement: the best of them counts.
const FIRST_FRAME_RUNS: usize = 3;
/// How much slower than base the head may be in the interleaved comparison,
/// as the median of the rounds' ratios, head over base. Two sides of the
/// same code on hosted runners differed by at most 2.6 % (#120); this leaves
/// room for noisier runners, and a 20 % slowdown of `build_scene` still
/// fails.
const TOLERANCE: f64 = 0.10;
/// How much slower than a saved baseline a benchmark's median may be: runs
/// one after the other differ by far more than interleaved ones.
const BASELINE_TOLERANCE: f64 = 0.20;
/// The criterion group, and its benchmarks, as criterion names them and
/// their directories.
const GROUP: &str = "scene";
const BUILD: &str = "build_scene natural earth 110m";
const RASTER: &str = "render_rgba natural earth 110m";
const FIRST_FRAME: &str = "first frame 1M points";
const MID_SCALE_LINES: &str = "build_scene 1M lines 1:25k";
const PENDING_TILES: &str = "canvas frame vector tiles pending";
const POINTS: u64 = 1_000_000;
const LINES: u64 = 1_000_000;

/// Set to BASE's executable of this bench: compare with it, interleaved.
const AB_BASE_ENV: &str = "SCENE_AB_BASE";
/// Set on the interleaved comparison's servers.
const AB_SERVE_ENV: &str = "SCENE_AB_SERVE";
/// What a server says once it is ready, and so which servers can be compared
/// with each other.
const AB_PROTOCOL: &str = "scene-ab 1";
/// The interleaved comparison, per benchmark: iterations per turn, warm-up
/// turns per side, and measured rounds of one turn per side. On a hosted
/// runner about 5 s each for the Natural Earth benchmarks and 35 to 45 s for
/// the first frame.
const AB_PLAN: [(&str, u32, u32, usize); 5] = [
    (BUILD, 1, 10, 100),
    (RASTER, 5, 10, 100),
    (MID_SCALE_LINES, 1, 10, 100),
    (PENDING_TILES, 1, 10, 100),
    (FIRST_FRAME, 1, 1, 12),
];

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

/// The 1:10 m countries in Equal Earth at the world view, 1600 × 1000 pt
/// (#11); `None` without the fixture (`testdata/fetch.sh --10m`).
fn countries_10m() -> Option<(Database, Project, Viewport)> {
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../../testdata/natural-earth/ne_10m_admin_0_countries.geojson");
    if !path.exists() {
        println!("skipped the 1:10 m countries budget: run `testdata/fetch.sh --10m`");
        return None;
    }
    let db = Database::open_in_memory().expect("database");
    let mut project = Project::new("natural earth 10m");
    project.crs = Crs::parse_auth_string("EPSG:8857");
    db.import_vector(&path, "countries").expect("import");
    project.layers.push(table_layer(
        "countries",
        Crs::WGS84,
        VectorStyle::default_polygon(),
    ));
    let world = Bbox::new(-1.75e7, -9e6, 1.75e7, 9e6);
    Some((db, project, Viewport::fit(world, 1600, 1000)))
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

/// A million short lines, of six coordinates over about a kilometre, in the
/// 10° square north-east of (0°, 0°), with an integer `kind` the style's
/// filter reads, imported from GeoParquet into a Web Mercator map at about
/// 1 : 25 000 over (5°, 5°), 1280 × 800 pt: some 60 lines in view, as of a
/// roads layer zoomed in to a town. `generalize` is the style's (#11).
fn mid_scale_lines(generalize: bool) -> (Database, Project, Viewport, tempfile::TempDir) {
    let tmp = tempfile::tempdir().expect("temporary directory");
    let path = tmp.path().join("lines.parquet");
    let db = Database::open_in_memory().expect("database");
    db.execute_batch(&format!(
        "COPY (SELECT ST_MakeLine(list_transform(range(6), \
         k -> ST_Point(x + k * 0.002, y + 0.0005 * (k % 2)))) AS geom, \
         i % 7 AS kind \
         FROM (SELECT i, random() * 10 AS x, random() * 10 AS y FROM range({LINES}) r(i))) \
         TO '{}' (FORMAT parquet)",
        path.display()
    ))
    .expect("write GeoParquet");
    let summary = db.import_vector(&path, "lines").expect("import");
    let crs = Crs::parse_auth_string(summary.crs.as_deref().unwrap_or("EPSG:4326"));
    let mut project = Project::new("lines");
    project.crs = Crs::WEB_MERCATOR;
    let mut style = VectorStyle::default_line();
    style.generalize = generalize;
    style.rules[0].filter = Some("kind >= 0".into());
    project
        .layers
        .push(table_layer("lines", crs.clone(), style));
    // 11.3 × 7.1 km around (5°, 5°) in Web Mercator.
    let (x, y) = (556_597.0, 557_305.0);
    let view = Bbox::new(x - 5_645.0, y - 3_528.0, x + 5_645.0, y + 3_528.0);
    let vp = Viewport::fit(view, 1280, 800);
    // The first build makes the simplified copy, if the scale has one.
    build_scene(&db, &project, &vp).expect("scene");
    let scale = carto_render::map_scale_denominator(&project, &vp);
    let copy = db
        .generalized_for_scale("lines", "geom", &crs.to_auth_string(), scale)
        .expect("copy");
    assert!(copy.is_some(), "1 : {scale:.0} reads the lines as stored");
    (db, project, vp, tmp)
}

/// A Web Mercator canvas of one vector tile layer at the world view,
/// 2048 pt square (tile zoom 2, 16 tiles): the top 8 tiles are cached, the
/// bottom 8 are held on a loopback server (`Fault::Hold`) until it drops.
/// The scene cache's observer reports each published scene on `built`.
struct PendingTiles {
    db: Database,
    project: Project,
    vp: Viewport,
    cache: SceneCache,
    built: Receiver<()>,
    server: FaultServer,
    _gate: Gate,
}

fn pending_tiles() -> PendingTiles {
    let server = FaultServer::start();
    let gate = Gate::new();
    let mvt = carto_data::tiles::test_tiles::mvt();
    let template = server.url("/{z}/{x}/{y}.pbf");
    let url = TileUrl::Xyz(template.clone());
    let table = url.table_name();
    let mut cached = Vec::new();
    for y in 0..4 {
        for x in 0..4 {
            let route = format!("/2/{x}/{y}.pbf");
            if y < 2 {
                let tile = Resource::new(mvt.clone(), "\"t1\"", "application/x-protobuf");
                server.script(&route, vec![Fault::Ok(tile)]);
                cached.push(TileCoord::new(2, x, y).expect("tile"));
            } else {
                server.script(&route, vec![Fault::Hold(gate.clone())]);
            }
        }
    }
    let db = Database::open_in_memory().expect("database");
    db.ensure_tiles(
        &table,
        &cached,
        &XyzFetcher::new(&template).expect("fetcher"),
    )
    .expect("cache the top half");
    let cached_count = cached.len();
    let mut project = Project::new("tiles");
    project.crs = Crs::WEB_MERCATOR;
    project.layers.push(Layer::vector(
        "Water",
        VectorSource::Tiles {
            table,
            url,
            source_layer: "water".into(),
            min_zoom: 0,
            max_zoom: 14,
            attribution: None,
        },
        VectorStyle::default_polygon(),
    ));
    let vp = Viewport::fit(TileCoord::new(0, 0, 0).expect("tile").bounds(), 2048, 2048);
    let (tx, built) = channel();
    let mut cache = SceneCache::new();
    cache.set_observer(Some(Arc::new(move || {
        let _ = tx.send(());
    })));
    let mut pending = PendingTiles {
        db,
        project,
        vp,
        cache,
        built,
        server,
        _gate: gate,
    };
    // The first frame asks for the bottom half; their requests are held.
    let drawn = pending.frame();
    assert!(drawn > 0, "the cached tiles draw");
    assert!(
        pending.cache.last_frame_was_stale(),
        "the held tiles are pending"
    );
    assert!(
        pending
            .server
            .wait_for_requests(cached_count + 1, HANG_GUARD)
    );
    assert!(pending.all_held(), "every tile request is held");
    pending
}

impl PendingTiles {
    /// Whether a request for a bottom tile reached the server and none of
    /// them has ended.
    fn all_held(&self) -> bool {
        let held: Vec<_> = self
            .server
            .requests()
            .into_iter()
            .filter(|r| {
                r.route.starts_with("/2/")
                    && !r.route.ends_with("/0.pbf")
                    && !r.route.ends_with("/1.pbf")
            })
            .collect();
        !held.is_empty() && held.iter().all(|r| r.end_seq.is_none())
    }

    /// The data changed: rebuild the layer's scene from the cached tiles,
    /// asking the loader for the held ones again, and draw it as soon as it
    /// is published. How many items the frame draws.
    fn frame(&mut self) -> usize {
        self.cache.invalidate();
        while self.built.try_recv().is_ok() {}
        let before = self.cache.builds();
        self.cache
            .frame(&self.db, &self.project, self.vp, FrameKind::Settled)
            .expect("frame");
        while self.cache.builds() <= before {
            self.built
                .recv_timeout(HANG_GUARD)
                .expect("the scene is published while its tiles are held");
        }
        let frame = self
            .cache
            .frame(&self.db, &self.project, self.vp, FrameKind::Settled)
            .expect("frame");
        frame.list.root.items.len()
    }
}

fn table_layer(table: &str, crs: Crs, style: VectorStyle) -> Layer {
    Layer::vector(
        table,
        VectorSource::Table {
            table: table.into(),
            geometry_column: "geom".into(),
            crs,
            derived: None,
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
    {
        let mut pending = pending_tiles();
        let frame = best_of(5, || {
            black_box(pending.frame());
        });
        println!(
            "vector tiles pending: canvas frame {frame:?} with every fetch held \
             (budget {PENDING_TILES_BUDGET:?})"
        );
        assert!(
            pending.all_held(),
            "measured while every tile request was held"
        );
        assert!(
            frame < PENDING_TILES_BUDGET,
            "over the {PENDING_TILES_BUDGET:?} budget"
        );
    }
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
    if let Some((db, project, vp)) = countries_10m() {
        // The first build makes the copy simplified for the scale (#11).
        let first = best_of(1, || {
            black_box(build_scene(&db, &project, &vp).expect("scene"));
        });
        let build = best_of(5, || {
            black_box(build_scene(&db, &project, &vp).expect("scene"));
        });
        println!(
            "Natural Earth 1:10 m countries: build_scene {build:?} (budget {COUNTRIES_10M_BUDGET:?}; \
             the first build, which simplifies them, {first:?})"
        );
        assert!(
            build < COUNTRIES_10M_BUDGET,
            "over the {COUNTRIES_10M_BUDGET:?} budget"
        );
    }
    {
        let (db, project, vp, _tmp) = mid_scale_lines(true);
        let scale = carto_render::map_scale_denominator(&project, &vp);
        let mut stored = project.clone();
        if let LayerKind::Vector { style, .. } = &mut stored.layers[0].kind {
            style.generalize = false;
        }
        let measure = |project: &Project| {
            best_of(5, || {
                black_box(build_scene(&db, project, &vp).expect("scene"));
            })
        };
        let (simplified, as_stored) = (measure(&project), measure(&stored));
        let ratio = simplified.as_secs_f64() / as_stored.as_secs_f64();
        println!(
            "{LINES} lines at 1 : {scale:.0}: build_scene {simplified:?} from the simplified \
             copy, {as_stored:?} as stored ({ratio:.2}×; at most {MID_SCALE_LINES_FACTOR}×)"
        );
        assert!(
            ratio <= MID_SCALE_LINES_FACTOR,
            "the simplified copy is {ratio:.2} times slower than the table as stored"
        );
    }
    let (db, project, vp, _tmp) = million_points();
    let factor = budget_factor();
    let ceiling = FIRST_FRAME_BUDGET.mul_f64(factor);
    let ceiling_note = if factor > 1.0 {
        format!(" and its {ceiling:?} ceiling, {BUDGET_FACTOR_ENV}={factor}")
    } else {
        String::new()
    };
    let mut bests = Vec::new();
    loop {
        let best = best_of(FIRST_FRAME_RUNS, || {
            first_frame(&db, &project, vp, gpu.as_mut())
        });
        bests.push(best);
        println!(
            "{POINTS} points from GeoParquet: first canvas frame in {best:?}{} \
             (budget {FIRST_FRAME_BUDGET:?}{ceiling_note})",
            if gpu.is_some() {
                ", Metal"
            } else {
                ", scene only: no Metal device"
            },
        );
        match first_frame_verdict(&bests, FIRST_FRAME_BUDGET, ceiling) {
            Verdict::Pass => return,
            Verdict::Retry => println!("over the budget: measuring again"),
            Verdict::Warn => {
                println!(
                    "warning: the first frame took {bests:?}, over the {FIRST_FRAME_BUDGET:?} \
                     budget, within the ceiling"
                );
                return;
            }
            Verdict::Fail => panic!(
                "the first frame took {bests:?}, over the {FIRST_FRAME_BUDGET:?} budget\
                 {ceiling_note}"
            ),
        }
    }
}

/// [`BUDGET_FACTOR_ENV`]'s value, 1 when unset. Panics on anything but a
/// number of at least 1, so that a typo in CI does not pass unnoticed.
fn budget_factor() -> f64 {
    match std::env::var(BUDGET_FACTOR_ENV) {
        Err(std::env::VarError::NotPresent) => 1.0,
        Ok(value) => match value.trim().parse::<f64>() {
            Ok(factor) if (1.0..=10.0).contains(&factor) => factor,
            _ => panic!("{BUDGET_FACTOR_ENV}={value:?}: expected a number from 1 to 10"),
        },
        Err(err) => panic!("{BUDGET_FACTOR_ENV}: {err}"),
    }
}

/// What the first frame's check makes of its measurements so far, each the
/// best of [`FIRST_FRAME_RUNS`] cold frames.
#[derive(Debug, PartialEq)]
enum Verdict {
    /// The best measurement is within the budget.
    Pass,
    /// One measurement, over the budget: a slow stretch of the machine may
    /// have taken all its runs, so measure again.
    Retry,
    /// Over the budget twice, but within the ceiling.
    Warn,
    /// Over the budget twice and not within the ceiling.
    Fail,
}

fn first_frame_verdict(bests: &[Duration], budget: Duration, ceiling: Duration) -> Verdict {
    let best = *bests.iter().min().expect("a measurement");
    if best < budget {
        Verdict::Pass
    } else if bests.len() < 2 {
        Verdict::Retry
    } else if best < ceiling {
        Verdict::Warn
    } else {
        Verdict::Fail
    }
}

/// The verdicts CI relies on (#134), checked on every run since the bench
/// has no test harness: run 38016612192's 2.03 s passes CI's 3 s ceiling,
/// a persistent miss fails without a factor, and a frame 1.5 or 2 times
/// over the budget fails with one.
fn check_first_frame_verdicts() {
    let s = Duration::from_secs_f64;
    let (budget, ci) = (s(2.0), s(3.0));
    let cases = [
        (&[s(1.4)][..], budget, Verdict::Pass),
        (&[s(2.03)][..], ci, Verdict::Retry),
        (&[s(2.03), s(1.37)][..], ci, Verdict::Pass),
        (&[s(2.03), s(2.1)][..], ci, Verdict::Warn),
        (&[s(2.03), s(2.1)][..], budget, Verdict::Fail),
        (&[s(3.0), s(3.1)][..], ci, Verdict::Fail),
        (&[s(4.0), s(4.1)][..], ci, Verdict::Fail),
    ];
    for (bests, ceiling, want) in cases {
        assert_eq!(
            first_frame_verdict(bests, budget, ceiling),
            want,
            "{bests:?} against {budget:?}, ceiling {ceiling:?}"
        );
    }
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
    {
        let (db, project, vp, _tmp) = mid_scale_lines(true);
        group.bench_function(MID_SCALE_LINES, |b| {
            b.iter(|| build_scene(&db, black_box(&project), &vp).unwrap())
        });
    }
    {
        let mut pending = pending_tiles();
        group.bench_function(PENDING_TILES, |b| b.iter(|| black_box(pending.frame())));
    }
    let (db, project, vp, _tmp) = million_points();
    group.sample_size(10);
    group.bench_function(FIRST_FRAME, |b| {
        b.iter(|| first_frame(&db, black_box(&project), vp, gpu.as_mut()))
    });
    group.finish();
}

criterion_group!(benches, bench);

/// The baseline criterion compared with: `--baseline <name>` or
/// `--baseline-lenient <name>` (also written `--baseline=<name>`), unless
/// it only ran each benchmark once (`--test`).
fn compared_baseline() -> Option<String> {
    let args: Vec<String> = std::env::args().collect();
    if args.iter().any(|a| a == "--test") {
        return None;
    }
    args.iter().enumerate().find_map(|(i, arg)| {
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
    })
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
            let output = Command::new(std::env::var_os("CARGO")?)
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

/// Fail when a benchmark's median of this run is over
/// [`BASELINE_TOLERANCE`] slower than in `baseline`. A benchmark without
/// results (no fixtures) or without the baseline (with
/// `--baseline-lenient`) is reported and passes.
fn assert_no_regression(baseline: &str) {
    let home = group_home();
    let mut regressions = Vec::new();
    for bench in [BUILD, RASTER, FIRST_FRAME] {
        let Some(now) = median(&home, bench, "new") else {
            println!("{bench}: not run");
            continue;
        };
        let Some(then) = median(&home, bench, baseline) else {
            println!("{bench}: no baseline “{baseline}” to compare with");
            continue;
        };
        let change = now / then - 1.0;
        let verdict = if change > BASELINE_TOLERANCE {
            regressions.push(bench);
            "REGRESSED"
        } else {
            "ok"
        };
        println!(
            "{bench}: median {:.3} ms against {:.3} ms in baseline “{baseline}”: {:+.1} % \
             (tolerance +{:.0} %) {verdict}",
            now / 1e6,
            then / 1e6,
            change * 100.0,
            BASELINE_TOLERANCE * 100.0
        );
    }
    assert!(
        regressions.is_empty(),
        "slower than baseline “{baseline}” by more than {:.0} %: {regressions:?}",
        BASELINE_TOLERANCE * 100.0
    );
}

/// The benchmarks' work, set up once, for a server of the interleaved
/// comparison to run one turn at a time.
struct Work {
    /// The Natural Earth world view and its display list; `None` without the
    /// fixtures.
    natural_earth: Option<(Database, Project, Viewport, DisplayList)>,
    points: (Database, Project, Viewport, tempfile::TempDir),
    lines: (Database, Project, Viewport, tempfile::TempDir),
    /// Set up on its first turn, so its held requests are younger than the
    /// 30 s tile timeout while it is measured.
    tiles: Option<PendingTiles>,
    gpu: Option<Gpu>,
}

impl Work {
    fn new() -> Work {
        let natural_earth = natural_earth().map(|(db, project, vp)| {
            let dl = build_scene(&db, &project, &vp).expect("scene");
            (db, project, vp, dl)
        });
        Work {
            natural_earth,
            points: million_points(),
            lines: mid_scale_lines(true),
            tiles: None,
            gpu: Gpu::new(),
        }
    }

    /// Runs `iters` iterations of benchmark `bench`, as `bench` does, and
    /// says how long they took; `None` for a benchmark this side cannot run
    /// (no fixtures).
    fn run(&mut self, bench: &str, iters: u32) -> Option<Duration> {
        let start = Instant::now();
        for _ in 0..iters {
            match bench {
                BUILD => {
                    let (db, project, vp, _) = self.natural_earth.as_ref()?;
                    black_box(build_scene(db, black_box(project), vp).unwrap());
                }
                RASTER => {
                    let (_, _, vp, dl) = self.natural_earth.as_ref()?;
                    black_box(render_rgba(black_box(dl), vp.width_px, vp.height_px, None).unwrap());
                }
                MID_SCALE_LINES => {
                    let (db, project, vp, _) = &self.lines;
                    black_box(build_scene(db, black_box(project), vp).unwrap());
                }
                PENDING_TILES => {
                    black_box(self.tiles.get_or_insert_with(pending_tiles).frame());
                }
                FIRST_FRAME => {
                    let (db, project, vp, _) = &self.points;
                    first_frame(db, black_box(project), *vp, self.gpu.as_mut());
                }
                _ => return None,
            }
        }
        Some(start.elapsed())
    }
}

/// A server of the interleaved comparison ([`AB_SERVE_ENV`]): sets up the
/// work, says [`AB_PROTOCOL`] on stdout, then answers each line
/// `<iterations> <benchmark>` on stdin with `took <nanoseconds>` for the
/// iterations, or `skip`, until stdin closes.
fn serve() {
    let mut work = Work::new();
    let mut out = std::io::stdout().lock();
    writeln!(out, "{AB_PROTOCOL}").expect("stdout");
    out.flush().expect("stdout");
    for line in std::io::stdin().lock().lines() {
        let line = line.expect("stdin");
        let Some((iters, bench)) = line.split_once(' ') else {
            break;
        };
        let took = iters.parse().ok().and_then(|iters| work.run(bench, iters));
        match took {
            Some(took) => writeln!(out, "took {}", took.as_nanos()),
            None => writeln!(out, "skip"),
        }
        .expect("stdout");
        out.flush().expect("stdout");
    }
}

/// One side of the interleaved comparison: a server process.
struct Server {
    side: &'static str,
    child: Child,
    /// Closed (taken) to end the server.
    input: Option<ChildStdin>,
    output: BufReader<ChildStdout>,
}

impl Server {
    /// Starts `exe` as a server; it sets up its work meanwhile.
    fn spawn(side: &'static str, exe: &OsStr) -> Result<Server, String> {
        let mut child = Command::new(exe)
            .env(AB_SERVE_ENV, "1")
            .env_remove(AB_BASE_ENV)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .map_err(|err| format!("{}: {err}", Path::new(exe).display()))?;
        let input = child.stdin.take();
        let output = BufReader::new(child.stdout.take().expect("piped stdout"));
        Ok(Server {
            side,
            child,
            input,
            output,
        })
    }

    /// The server's next line on stdout, without the line break.
    fn line(&mut self) -> Result<String, String> {
        let mut line = String::new();
        match self.output.read_line(&mut line) {
            Ok(0) => Err(format!("the {} benchmarks stopped", self.side)),
            Ok(_) => Ok(line.trim_end().to_string()),
            Err(err) => Err(format!("the {} benchmarks: {err}", self.side)),
        }
    }

    /// Waits until the server is set up and checks that it speaks
    /// [`AB_PROTOCOL`]. Anything it prints before is passed on.
    fn ready(&mut self) -> Result<(), String> {
        loop {
            let line = self.line()?;
            if line == AB_PROTOCOL {
                return Ok(());
            }
            if line.starts_with("scene-ab ") {
                return Err(format!(
                    "the {} benchmarks speak “{line}”, not “{AB_PROTOCOL}”",
                    self.side
                ));
            }
            println!("{}: {line}", self.side);
        }
    }

    /// One turn: `iters` iterations of `bench`, and the time each took on
    /// average, in nanoseconds; `None` when the server cannot run it.
    /// Anything else the server prints meanwhile is passed on.
    fn turn(&mut self, bench: &str, iters: u32) -> Result<Option<f64>, String> {
        let input = self.input.as_mut().expect("open until dropped");
        writeln!(input, "{iters} {bench}")
            .and_then(|()| input.flush())
            .map_err(|err| format!("the {} benchmarks: {err}", self.side))?;
        loop {
            let line = self.line()?;
            if line == "skip" {
                return Ok(None);
            }
            match line.strip_prefix("took ").map(str::parse::<f64>) {
                Some(Ok(nanos)) => return Ok(Some(nanos / f64::from(iters))),
                _ => println!("{}: {line}", self.side),
            }
        }
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        // Closing stdin ends the server's loop.
        drop(self.input.take());
        let _ = self.child.wait();
    }
}

/// One benchmark's time per iteration on each side, round by round, in
/// nanoseconds.
struct Rounds {
    base: Vec<f64>,
    head: Vec<f64>,
}

/// The side whose server failed, and how.
type Failed = (&'static str, String);

/// `bench` on both sides: `rounds` rounds of one turn of `iters` iterations
/// per side after `warm_up` turns each, the side that goes first
/// alternating from round to round. `None` when a side cannot run it.
fn interleave(
    base: &mut Server,
    head: &mut Server,
    bench: &str,
    (iters, warm_up, rounds): (u32, u32, usize),
) -> Result<Option<Rounds>, Failed> {
    let turn = |server: &mut Server| server.turn(bench, iters).map_err(|e| (server.side, e));
    for _ in 0..warm_up {
        if turn(base)?.is_none() || turn(head)?.is_none() {
            return Ok(None);
        }
    }
    let mut times = Rounds {
        base: Vec::with_capacity(rounds),
        head: Vec::with_capacity(rounds),
    };
    for round in 0..rounds {
        let (b, h) = if round % 2 == 0 {
            let b = turn(base)?;
            (b, turn(head)?)
        } else {
            let h = turn(head)?;
            (turn(base)?, h)
        };
        let (Some(b), Some(h)) = (b, h) else {
            return Ok(None);
        };
        times.base.push(b);
        times.head.push(h);
    }
    Ok(Some(times))
}

/// The `q` quantile of `values` (0.5 the median), interpolated.
fn quantile(values: &[f64], q: f64) -> f64 {
    let mut sorted = values.to_vec();
    sorted.sort_by(f64::total_cmp);
    let at = q * (sorted.len() - 1) as f64;
    let (lo, hi) = (at.floor() as usize, at.ceil() as usize);
    sorted[lo] + (sorted[hi] - sorted[lo]) * (at - lo as f64)
}

/// The regression gate between two commits ([`AB_BASE_ENV`]): BASE's
/// executable and this one run as servers ([`Server`]), the benchmarks are
/// interleaved between them ([`AB_PLAN`]), and a benchmark whose median
/// ratio of head's time to base's in the same round is more than
/// [`TOLERANCE`] above 1 fails. A base that does not start or speaks
/// another protocol has nothing to compare with, and one that fails ends
/// the comparison there; a head that does any of these fails.
fn compare_interleaved(base_exe: &OsStr) {
    let head_exe = std::env::current_exe().expect("this executable");
    let started = Instant::now();
    // Both set up at once.
    let base = Server::spawn("base", base_exe);
    let mut head =
        Server::spawn("head", head_exe.as_os_str()).unwrap_or_else(|err| panic!("{err}"));
    let mut base = match base.and_then(|mut base| base.ready().map(|()| base)) {
        Ok(base) => base,
        Err(err) => {
            println!("{err}: nothing to compare with");
            return;
        }
    };
    head.ready().unwrap_or_else(|err| panic!("{err}"));
    println!("set up in {:.1} s", started.elapsed().as_secs_f64());
    let mut regressions = Vec::new();
    for (bench, iters, warm_up, rounds) in AB_PLAN {
        let started = Instant::now();
        let times = match interleave(&mut base, &mut head, bench, (iters, warm_up, rounds)) {
            Ok(Some(times)) => times,
            Ok(None) => {
                println!("{bench}: not run");
                continue;
            }
            Err(("base", err)) => {
                println!("{err}: nothing more to compare with");
                break;
            }
            Err((_, err)) => panic!("{err}"),
        };
        let ratios: Vec<f64> = times
            .head
            .iter()
            .zip(&times.base)
            .map(|(h, b)| h / b - 1.0)
            .collect();
        let change = quantile(&ratios, 0.5);
        let verdict = if change > TOLERANCE {
            regressions.push(bench);
            "REGRESSED"
        } else {
            "ok"
        };
        println!(
            "{bench}: median {:.3} ms against {:.3} ms, {rounds} rounds interleaved in {:.0} s: \
             {:+.1} % (median of the rounds; middle half {:+.1} to {:+.1} %; tolerance +{:.0} %) \
             {verdict}",
            quantile(&times.head, 0.5) / 1e6,
            quantile(&times.base, 0.5) / 1e6,
            started.elapsed().as_secs_f64(),
            change * 100.0,
            quantile(&ratios, 0.25) * 100.0,
            quantile(&ratios, 0.75) * 100.0,
            TOLERANCE * 100.0
        );
    }
    assert!(
        regressions.is_empty(),
        "slower than base by more than {:.0} %: {regressions:?}",
        TOLERANCE * 100.0
    );
}

fn main() {
    if std::env::var_os(AB_SERVE_ENV).is_some() {
        return serve();
    }
    if let Some(base) = std::env::var_os(AB_BASE_ENV) {
        return compare_interleaved(&base);
    }
    check_first_frame_verdicts();
    assert_budgets(Gpu::new());
    benches();
    Criterion::default().configure_from_args().final_summary();
    if let Some(baseline) = compared_baseline() {
        assert_no_regression(&baseline);
    }
}
