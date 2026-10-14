//! Cancelling a map export or All-layers bounds preparation interrupts the
//! export snapshot's DuckDB statements whenever the cancel lands: before the
//! snapshot exists, between two of its statements or while one runs (#532).
//!
//! DuckDB clears a one-shot interrupt at the start of every statement, so the
//! old `register`/`cancel` interrupt was lost whenever the next statement
//! (`BEGIN TRANSACTION`, the catalog touch, an overlay or extent query) began
//! after it. Each test runs an endless statement on a worker and waits at most
//! [`BOUND`] for the cancel; a worker that never returns is leaked, so the test
//! fails instead of hanging. No test sleeps before cancelling.
use super::*;
use crate::{JobEvent, JobObserver, JobRequest, JobState, Session, Started};
use carto_core::{Crs, Layer, LayerKind, VectorSource, VectorStyle};
use carto_data::Database;
use carto_terrain::{TerrainReadControl, TerrainReadError};
use std::sync::{Arc, Mutex, mpsc};
use std::time::{Duration, Instant};

const BOUND: Duration = Duration::from_secs(5);
/// 10^16 rows: never finishes unless interrupted. `range` stays an allowed
/// table function for style SQL (#550).
const ENDLESS: &str = "(SELECT count(*) FROM range(100000000) a, range(100000000) b) > 0";

fn control() -> MapExportControl {
    MapExportControl::from_terrain(TerrainReadControl::new(256 << 20).unwrap())
}

fn options() -> MapExportOptions {
    MapExportOptions {
        size: crate::ExportSize::Pixels {
            width: 32,
            height: 32,
            dpi: 72.,
        },
        extent: Some(Bbox::new(0., 0., 32., 32.)),
        format: MapExportFormat::Raster {
            format: crate::RasterFormat::Png,
            bits: 8,
            background: None,
            world_file: false,
        },
        terrain_layer: None,
    }
}

/// The overlay fixture of `map_export_svg_stream_retains_vector_order_and_embeds_relief`
/// without terrain, plus a `slow_lakes` view whose rows wait on [`ENDLESS`].
fn session() -> Session {
    let db = Database::open_in_memory().unwrap();
    db.execute_batch(&format!(
        "CREATE TABLE lakes(rowid BIGINT,geom GEOMETRY('EPSG:3857'));
         INSERT INTO lakes VALUES(1,ST_GeomFromText('POLYGON((5 5,20 5,20 20,5 20,5 5))'));
         CREATE VIEW slow_lakes AS SELECT rowid, geom FROM lakes WHERE {ENDLESS};"
    ))
    .unwrap();
    let mut session = Session::new("export cancel fixture");
    session.project.crs = Crs::Epsg { code: 3857 };
    session.project.view.extent = Bbox::new(0., 0., 32., 32.);
    session.data.set(db.try_clone().unwrap());
    session.db = Some(db);
    session
}

fn add_layer(session: &mut Session, table: &str, style: VectorStyle) {
    session.project.layers.push(Layer::new(
        table,
        LayerKind::Vector {
            source: VectorSource::Table {
                table: table.into(),
                geometry_column: "geom".into(),
                crs: Crs::Epsg { code: 3857 },
                derived: None,
            },
            style,
            label_overrides: Default::default(),
        },
    ));
}

/// Generalization swallows SQL errors into warnings, so it stays off: the
/// interrupted overlay query must be the one that fails.
fn endless_filter_style() -> VectorStyle {
    serde_json::from_value(serde_json::json!({
        "generalize": false,
        "rules": [{
            "name": "Endless", "filter": ENDLESS,
            "symbol": {"layers": [{"type": "fill", "color": "#3366cc"}]}
        }]
    }))
    .unwrap()
}

fn assert_cancelled<T>(result: Result<T, SessionError>) {
    let Err(error) = result else {
        panic!("the cancelled preparation succeeded");
    };
    assert!(
        matches!(error, SessionError::Terrain(TerrainReadError::Cancelled)),
        "{error:?}"
    );
}

/// Sends each job's id when it reaches `running`.
struct Running(Mutex<mpsc::Sender<String>>);
impl JobObserver for Running {
    fn job_event(&self, event: &JobEvent) {
        if event.job.state == JobState::Running {
            let _ = self
                .0
                .lock()
                .unwrap()
                .send(event.job.id.as_str().to_owned());
        }
    }
}

/// Delays after the preparation starts at which the cancel lands. A cancel at
/// once is usually caught by the up-front `check_cancelled`, before any SQL;
/// the later ones land while the snapshot is set up (`LOAD spatial`, the
/// helper macros, `BEGIN TRANSACTION`, the catalog touch: the window the old
/// one-shot interrupt lost), between its statements, or while the endless
/// statement runs. Each must still end in `Cancelled` within [`BOUND`].
const CANCEL_DELAYS_US: [u64; 14] = [
    0, 250, 500, 1_000, 2_000, 3_000, 5_000, 8_000, 12_000, 20_000, 35_000, 60_000, 120_000,
    300_000,
];

fn after(delay_us: u64) {
    if delay_us > 0 {
        std::thread::sleep(Duration::from_micros(delay_us));
    }
}

#[test]
fn cancelled_export_job_interrupts_its_endless_overlay_query_wherever_the_cancel_lands() {
    for delay in CANCEL_DELAYS_US {
        let mut session = session();
        add_layer(&mut session, "lakes", endless_filter_style());
        let (running, started) = mpsc::channel();
        session.set_job_observer(Some(Arc::new(Running(Mutex::new(running)))));
        let control = control();
        let Started::New(capture) = session
            .capture_map_export_job(options(), &control, JobRequest::default())
            .unwrap()
        else {
            panic!("a fresh job");
        };
        let id = capture.job_id().unwrap().clone();
        let (tx, rx) = mpsc::channel();
        std::thread::spawn(move || {
            let _ = tx.send(capture.prepare().map(drop));
        });
        // Wait for `running`, so this is the snapshot's cancel rather than
        // `JobHandle::start`'s refusal of a job cancelled while queued.
        assert_eq!(
            started
                .recv_timeout(BOUND)
                .expect("the export job did not start"),
            id.as_str()
        );
        after(delay);
        let cancelled_at = Instant::now();
        assert!(session.cancel_job(id.as_str()).unwrap(), "acknowledged");
        let result = rx.recv_timeout(BOUND).unwrap_or_else(|_| {
            panic!("an export cancelled {delay} µs into preparation did not return within 5 s")
        });
        let elapsed = cancelled_at.elapsed();
        assert_cancelled(result);
        assert!(elapsed < BOUND, "{delay} µs: took {elapsed:?}");
        let record = session.job_record(id.as_str()).unwrap();
        assert_eq!(
            record.state,
            JobState::Cancelled,
            "{delay} µs: {:?}",
            record.diagnostic
        );
        assert!(record.outputs.is_empty());
        assert_eq!(control.terrain().used_bytes(), 0);
    }
}

#[test]
fn cancelled_bounds_preparation_interrupts_its_endless_extent_query_wherever_the_cancel_lands() {
    for delay in CANCEL_DELAYS_US {
        let mut session = session();
        add_layer(&mut session, "slow_lakes", VectorStyle::default());
        let control = control();
        let context = session.map_export_coordinate_context().unwrap();
        let capture = session
            .capture_map_export_all_layers_bounds(&context, &control)
            .unwrap();
        let (begun, started) = mpsc::channel();
        let (tx, rx) = mpsc::channel();
        std::thread::spawn(move || {
            let _ = begun.send(());
            let _ = tx.send(capture.prepare().map(drop));
        });
        started
            .recv_timeout(BOUND)
            .expect("the bounds worker did not start");
        after(delay);
        let cancelled_at = Instant::now();
        control.cancel();
        let result = rx.recv_timeout(BOUND).unwrap_or_else(|_| {
            panic!("bounds cancelled {delay} µs into preparation did not return within 5 s")
        });
        let elapsed = cancelled_at.elapsed();
        assert_cancelled(result);
        assert!(elapsed < BOUND, "{delay} µs: took {elapsed:?}");
        assert_eq!(control.terrain().used_bytes(), 0);
    }
}

#[test]
fn cancel_before_preparation_starts_returns_cancelled_without_running_sql() {
    // A cancel that is already set is refused by the first check, before any
    // statement. A cancel that lands after that check and before the snapshot
    // exists is the window the old one-shot interrupt lost (`BEGIN
    // TRANSACTION` cleared it): carto-data's
    // `cancel_set_before_prepare_cancellable_interrupts_its_first_statement`
    // covers it, and the two tests above cancel without waiting for any
    // statement, so their cancels usually land there too.
    let mut session = session();
    add_layer(&mut session, "slow_lakes", endless_filter_style());
    let export = control();
    let capture = session.capture_map_export(options(), &export).unwrap();
    let bounds = control();
    let context = session.map_export_coordinate_context().unwrap();
    let measure = session
        .capture_map_export_all_layers_bounds(&context, &bounds)
        .unwrap();
    export.cancel();
    bounds.cancel();
    let (tx, rx) = mpsc::channel();
    let started = Instant::now();
    std::thread::spawn(move || {
        let _ = tx.send((capture.prepare().map(drop), measure.prepare().map(drop)));
    });
    let (export_result, bounds_result) = rx
        .recv_timeout(BOUND)
        .expect("a cancel set before preparation was lost: no result within 5 s");
    assert_cancelled(export_result);
    assert_cancelled(bounds_result);
    assert!(started.elapsed() < BOUND, "took {:?}", started.elapsed());
}

#[test]
fn uncancelled_export_and_bounds_run_their_statements_under_the_guard() {
    let mut session = session();
    add_layer(&mut session, "lakes", VectorStyle::default());
    let control = control();
    let context = session.map_export_coordinate_context().unwrap();
    let bounds = session
        .capture_map_export_all_layers_bounds(&context, &control)
        .unwrap()
        .prepare()
        .unwrap();
    let bounds = session.finish_map_export_all_layers_bounds(bounds).unwrap();
    assert!(bounds.extent.is_some());
    let dir = tempfile::tempdir().unwrap();
    let prepared = session
        .capture_map_export(options(), &control)
        .unwrap()
        .prepare()
        .unwrap();
    let job = session.finish_map_export(prepared).unwrap();
    let path = dir.path().join("map.png");
    let result = job.run(&path, &mut |_| true);
    assert_eq!(
        result.publication.state,
        ExportCommitState::Committed,
        "{:?}",
        result.publication.diagnostic
    );
    assert!(path.exists());
    drop(result);
    assert_eq!(control.terrain().used_bytes(), 0);
}
