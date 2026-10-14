use carto_core::{Crs, LayerId, terrain::*};
use carto_data::{Database, terrain::vector_masks::*};
use carto_terrain::{TerrainReadControl, TerrainReadError};
use std::sync::mpsc;
use std::time::{Duration, Instant};

const BOUND: Duration = Duration::from_secs(5);
/// `PREPARE_SCRATCH` in vector_masks.rs, reserved just before the mask SQL runs.
const PREPARE_SCRATCH: u64 = 64 * 1024 * 1024;
type WorkerResult = Result<PreparedVectorMask, TerrainReadError>;
/// A 10^16-row cross join in the filter: the query only ends when interrupted.
fn spawn_endless_filter(
    db: Database,
    mut r: VectorMaskRequest,
    g: ProcessingGrid,
    c: TerrainReadControl,
) -> (std::thread::JoinHandle<()>, mpsc::Receiver<WorkerResult>) {
    r.filter =
        Some("keep AND (SELECT count(*) FROM range(100000000) a, range(100000000) b)>0".into());
    let (tx, rx) = mpsc::channel();
    let worker = std::thread::spawn(move || {
        let _ = tx.send(prepare_vector_mask(&db, r, g, &c));
    });
    (worker, rx)
}
/// Polls `ready` every 5 ms for at most 5 s.
fn wait_until(ready: impl Fn() -> bool, failure: &str) {
    let deadline = Instant::now() + BOUND;
    while !ready() {
        assert!(Instant::now() < deadline, "{failure} within 5 s");
        std::thread::sleep(Duration::from_millis(5));
    }
}
/// Bounded wait for the worker. On timeout the worker is deliberately leaked
/// (never joined): the test fails with a message instead of hanging.
fn await_worker(rx: &mpsc::Receiver<WorkerResult>) -> WorkerResult {
    match rx.recv_timeout(BOUND) {
        Ok(result) => result,
        Err(_) => panic!("vector-mask worker did not observe cancellation within 5 s"),
    }
}
fn setup() -> (Database, VectorMaskRequest, ProcessingGrid) {
    let db = Database::open_in_memory().unwrap();
    db.execute_batch("CREATE TABLE lakes (keep BOOLEAN, geom GEOMETRY('EPSG:3857')); INSERT INTO lakes VALUES (true,ST_GeomFromText('POLYGON((0 0,4 0,4 4,0 4,0 0),(1 1,1 2,2 2,2 1,1 1))')), (false,ST_GeomFromText('POLYGON((4 0,8 0,8 4,4 4,4 0))')); ").unwrap();
    let r = VectorMaskRequest {
        layer: LayerId::new(),
        table: "lakes".into(),
        geometry_column: "geom".into(),
        source_crs: Crs::Epsg { code: 3857 },
        filter: Some("keep".into()),
    };
    let g = ProcessingGrid {
        crs: Crs::Epsg { code: 3857 },
        origin: [0., 4.],
        resolution_m: 1.,
        width: 8,
        height: 4,
    };
    (db, r, g)
}
fn control() -> TerrainReadControl {
    TerrainReadControl::new(128 * 1024 * 1024).unwrap()
}
fn full() -> GridWindow {
    GridWindow {
        x: 0,
        y: 0,
        width: 8,
        height: 4,
    }
}
fn values(t: &TerrainTile) -> &[f32] {
    if let TerrainValues::Mask(v) = &t.values {
        v
    } else {
        panic!("not mask")
    }
}
#[test]
fn projected_hole_filter_fraction_and_partition_have_independent_expected_coverage() {
    let (db, r, g) = setup();
    let c = control();
    let prepared = prepare_vector_mask(&db, r.clone(), g.clone(), &c).unwrap();
    let tile = prepared.read_window(full(), &c).unwrap();
    assert_eq!(values(&tile)[0], 1.);
    assert_eq!(values(&tile)[2 * 8 + 1], 0.);
    assert_eq!(values(&tile)[4], 0.);
    assert!(tile.valid.iter().all(|v| *v));
    for (x, width) in [(5, 3), (0, 3), (3, 2)] {
        let w = GridWindow {
            x,
            y: 0,
            width,
            height: 4,
        };
        let part = prepared.read_window(w, &c).unwrap();
        for row in 0..4 {
            for col in 0..width {
                assert_eq!(
                    values(&part)[(row * width + col) as usize],
                    values(&tile)[row as usize * 8 + x as usize + col as usize]
                );
            }
        }
    }
    db.execute_batch(
        "UPDATE lakes SET geom=ST_GeomFromText('POLYGON((0.5 0,4 0,4 4,0.5 4,0.5 0))') WHERE keep",
    )
    .unwrap();
    let half = prepare_vector_mask(&db, r, g, &c).unwrap();
    let tile = half.read_window(full(), &c).unwrap();
    assert_eq!(values(&tile)[0], 0.5);
    assert_eq!(values(&tile)[1], 1.);
}
#[test]
fn selected_geometry_content_not_global_database_mutation_drives_revision() {
    let (db, r, g) = setup();
    let c = control();
    let initial = prepare_vector_mask(&db, r.clone(), g.clone(), &c).unwrap();
    db.execute_batch("CREATE TABLE unrelated(value INTEGER); INSERT INTO unrelated VALUES (42); ALTER TABLE lakes ADD COLUMN note VARCHAR; UPDATE lakes SET note='changed';").unwrap();
    let same = prepare_vector_mask(&db, r.clone(), g.clone(), &c).unwrap();
    assert_eq!(initial.fingerprint(), same.fingerprint());
    db.execute_batch("UPDATE lakes SET keep=true WHERE NOT keep")
        .unwrap();
    let changed = prepare_vector_mask(&db, r.clone(), g.clone(), &c).unwrap();
    assert_ne!(initial.fingerprint(), changed.fingerprint());
    db.execute_batch("UPDATE lakes SET keep=false WHERE rowid=1")
        .unwrap();
    let undone = prepare_vector_mask(&db, r, g, &c).unwrap();
    assert_eq!(initial.fingerprint(), undone.fingerprint());
}
#[test]
fn empty_is_valid_zero_but_missing_invalid_and_injected_filters_are_errors() {
    let (db, mut r, g) = setup();
    let c = control();
    r.filter = Some("false".into());
    let empty = prepare_vector_mask(&db, r.clone(), g.clone(), &c).unwrap();
    assert_eq!(empty.features, 0);
    let tile = empty.read_window(full(), &c).unwrap();
    assert!(values(&tile).iter().all(|v| *v == 0.));
    assert!(tile.valid.iter().all(|v| *v));
    r.filter = Some("true); DROP TABLE lakes; SELECT (true".into());
    assert!(prepare_vector_mask(&db, r.clone(), g.clone(), &c).is_err());
    assert_eq!(db.row_count("lakes").unwrap(), 2);
    r.filter = None;
    db.execute_batch("UPDATE lakes SET geom=ST_GeomFromText('POINT(0 0)') WHERE rowid=0")
        .unwrap();
    assert!(prepare_vector_mask(&db, r.clone(), g.clone(), &c).is_err());
    r.table = "missing".into();
    assert!(prepare_vector_mask(&db, r, g, &c).is_err());
}
#[test]
fn fresh_budget_cancellation_and_resolution_changes_are_not_silent_masks() {
    let (db, r, g) = setup();
    let c = control();
    let prepared = prepare_vector_mask(&db, r.clone(), g.clone(), &c).unwrap();
    assert!(
        c.used_bytes() > 0 && c.used_bytes() < 1024 * 1024,
        "prepared metadata stays charged"
    );
    let small = TerrainReadControl::new(1024).unwrap();
    assert!(matches!(
        prepared.read_window(full(), &small),
        Err(TerrainReadError::BudgetExceeded { .. })
    ));
    assert_eq!(small.used_bytes(), 0);
    let cancelled = control();
    cancelled.cancel();
    assert!(matches!(
        prepare_vector_mask(&db, r.clone(), g.clone(), &cancelled),
        Err(TerrainReadError::Cancelled)
    ));
    let mut finer = g;
    finer.resolution_m = 0.5;
    finer.width = 16;
    finer.height = 8;
    let fine = prepare_vector_mask(&db, r, finer, &c).unwrap();
    assert_ne!(prepared.fingerprint(), fine.fingerprint());
    let tile = fine
        .read_window(
            GridWindow {
                x: 0,
                y: 0,
                width: 16,
                height: 8,
            },
            &c,
        )
        .unwrap();
    assert_eq!(values(&tile)[0], 1.);
    assert_eq!(values(&tile)[4 * 16 + 2], 0.);
}

#[test]
fn reprojection_uses_one_pinned_operation_and_polygon_union_is_order_independent() {
    let (db, mut r, g) = setup();
    let c = control();
    db.execute_batch("UPDATE lakes SET geom=ST_GeomFromText('POLYGON((0.5 0,4 0,4 4,0.5 4,0.5 0))') WHERE keep; INSERT INTO lakes SELECT true,geom FROM lakes WHERE keep;").unwrap();
    let projected = prepare_vector_mask(&db, r.clone(), g.clone(), &c).unwrap();
    let expected = projected.read_window(full(), &c).unwrap();
    assert_eq!(values(&expected)[0], 0.5);
    db.execute_batch("CREATE TABLE geographic AS SELECT keep,ST_Transform(geom,'EPSG:3857','EPSG:4326',always_xy:=true)::GEOMETRY('EPSG:4326') AS geom FROM lakes ORDER BY rowid DESC").unwrap();
    r.table = "geographic".into();
    r.source_crs = Crs::Epsg { code: 4326 };
    let geographic = prepare_vector_mask(&db, r, g, &c).unwrap();
    let actual = geographic.read_window(full(), &c).unwrap();
    assert_eq!(values(&actual), values(&expected));
    assert_eq!(actual.valid, expected.valid);
    assert!(!geographic.operation().pipeline.is_empty());
}

#[test]
fn cancel_interrupts_a_native_filter_without_committing_a_partial_snapshot() {
    let (db, r, g) = setup();
    let c = control();
    let cancel = c.clone();
    let (worker, rx) = spawn_endless_filter(db, r, g, c);
    // The 64 MiB prepare scratch is charged right before the SQL is issued:
    // cancel exactly in the window where the query is not registered yet.
    wait_until(
        || cancel.used_bytes() >= PREPARE_SCRATCH,
        "the vector-mask worker never reached its SQL",
    );
    cancel.cancel();
    let cancelled_at = Instant::now();
    let result = await_worker(&rx);
    let latency = cancelled_at.elapsed();
    worker.join().unwrap();
    // Printed with --nocapture; docs/qa/terrain-mask-cancel-529.md records it.
    eprintln!("cancel latency (during setup): {latency:?}");
    assert!(matches!(result, Err(TerrainReadError::Cancelled)));
    assert!(latency < BOUND);
    assert_eq!(cancel.used_bytes(), 0);
}

#[test]
fn cancel_before_the_native_filter_query_starts_returns_cancelled() {
    let (db, r, g) = setup();
    let c = control();
    let cancel = c.clone();
    let (worker, rx) = spawn_endless_filter(db, r, g, c);
    // Lands anywhere from the first cancellation check to the stream.
    cancel.cancel();
    let cancelled_at = Instant::now();
    let result = await_worker(&rx);
    let latency = cancelled_at.elapsed();
    worker.join().unwrap();
    // Printed with --nocapture; docs/qa/terrain-mask-cancel-529.md records it.
    eprintln!("cancel latency (before start): {latency:?}");
    assert!(matches!(result, Err(TerrainReadError::Cancelled)));
    assert!(latency < BOUND);
    assert_eq!(cancel.used_bytes(), 0);
}

#[test]
fn thousands_of_features_and_multifragment_geometry_stream_with_bounded_worker_memory() {
    let (db, mut request, mut grid) = setup();
    db.execute_batch("CREATE TABLE many AS SELECT true AS keep, ST_MakeEnvelope((i%80)::DOUBLE,(i//80)::DOUBLE,(i%80)+0.5,(i//80)+1)::GEOMETRY('EPSG:3857') AS geom FROM range(5120) t(i)").unwrap();
    request.table = "many".into();
    grid.origin = [0., 64.];
    grid.width = 80;
    grid.height = 64;
    let c = control();
    let prepared = prepare_vector_mask(&db, request.clone(), grid.clone(), &c).unwrap();
    assert_eq!(prepared.features, 5120);
    let tile = prepared
        .read_window(
            GridWindow {
                x: 0,
                y: 0,
                width: 80,
                height: 64,
            },
            &c,
        )
        .unwrap();
    assert!(tile.valid.iter().all(|v| *v));
    assert!(values(&tile).iter().all(|v| *v == 0.5));
    drop(tile);
    // >4 KiB WKB crosses multiple fragments; square edges remain an independent oracle.
    let mut points = Vec::new();
    for (a, b) in [
        ([10., 10.], [20., 10.]),
        ([20., 10.], [20., 20.]),
        ([20., 20.], [10., 20.]),
        ([10., 20.], [10., 10.]),
    ] {
        for i in 0..256 {
            let f = i as f64 / 256.;
            points.push(format!(
                "{} {}",
                a[0] * (1. - f) + b[0] * f,
                a[1] * (1. - f) + b[1] * f
            ));
        }
    }
    points.push("10 10".into());
    db.execute_batch(&format!(
        "DELETE FROM many; INSERT INTO many VALUES(true,ST_GeomFromText('POLYGON(({}))'))",
        points.join(",")
    ))
    .unwrap();
    let large = prepare_vector_mask(&db, request.clone(), grid.clone(), &c).unwrap();
    let tile = large
        .read_window(
            GridWindow {
                x: 0,
                y: 0,
                width: 80,
                height: 64,
            },
            &c,
        )
        .unwrap();
    assert_eq!(values(&tile).iter().filter(|v| **v == 1.).count(), 100);
    drop(tile);
    drop(large);
    drop(prepared);
    assert_eq!(c.used_bytes(), 0);
    let tiny = TerrainReadControl::new(1024 * 1024).unwrap();
    assert!(matches!(
        prepare_vector_mask(&db, request, grid, &tiny),
        Err(TerrainReadError::BudgetExceeded { .. })
    ));
    assert_eq!(tiny.used_bytes(), 0);
}

#[test]
fn regional_mask_clips_crossing_geometry_and_ignores_distant_out_of_domain_polygons() {
    let db = Database::open_in_memory().unwrap();
    // A local Swiss lake and a distant polygon near the opposite side of the globe.
    db.execute_batch("CREATE TABLE world(geom GEOMETRY('EPSG:4326')); INSERT INTO world VALUES(ST_GeomFromText('POLYGON((8.99 46.9,9.01 46.9,9.01 47.1,8.99 47.1,8.99 46.9))'))").unwrap();
    let request = VectorMaskRequest {
        layer: LayerId::new(),
        table: "world".into(),
        geometry_column: "geom".into(),
        source_crs: Crs::Epsg { code: 4326 },
        filter: None,
    };
    let grid = ProcessingGrid {
        crs: Crs::Epsg { code: 32632 },
        origin: [499_000., 5_210_000.],
        resolution_m: 100.,
        width: 20,
        height: 100,
    };
    let c = control();
    let local = prepare_vector_mask(&db, request.clone(), grid.clone(), &c).unwrap();
    let w = GridWindow {
        x: 0,
        y: 0,
        width: 20,
        height: 100,
    };
    let expected = local.read_window(w, &c).unwrap();
    assert!(values(&expected).iter().any(|v| *v > 0.));
    db.execute_batch("INSERT INTO world VALUES(ST_GeomFromText('POLYGON((-82 10,-79 10,-79 20,-82 20,-82 10))'))").unwrap();
    let worldwide = prepare_vector_mask(&db, request.clone(), grid.clone(), &c).unwrap();
    assert_eq!(worldwide.features, 1);
    assert_eq!(worldwide.fingerprint(), local.fingerprint());
    assert_eq!(
        values(&worldwide.read_window(w, &c).unwrap()),
        values(&expected)
    );
    // This polygon crosses the processing AOI but has vertices far outside the
    // regional operation. Clipping must retain its local interior before warp.
    db.execute_batch("DELETE FROM world; INSERT INTO world VALUES(ST_GeomFromText('POLYGON((-82 -30,12 -30,12 60,-82 60,-82 -30))'))").unwrap();
    let enclosing = prepare_vector_mask(&db, request, grid, &c).unwrap();
    let tile = enclosing.read_window(w, &c).unwrap();
    assert!(values(&tile).iter().all(|v| *v == 1.));
}

#[test]
fn shared_table_aliases_hash_only_selected_geometry_and_restored_ids_restore_coverage() {
    let db = Database::open_in_memory().unwrap();
    db.execute_batch("CREATE TABLE shared_lakes (rowid BIGINT PRIMARY KEY, side VARCHAR, geom GEOMETRY('EPSG:3857')); INSERT INTO shared_lakes VALUES (10,'left',ST_GeomFromText('POLYGON((0 0,4 0,4 4,0 4,0 0))')), (20,'right',ST_GeomFromText('POLYGON((4 0,8 0,8 4,4 4,4 0))')); ").unwrap();
    let (_, _, grid) = setup();
    let c = control();
    let requests: Vec<_> = ["left", "right"]
        .into_iter()
        .map(|side| VectorMaskRequest {
            layer: LayerId::new(),
            table: "shared_lakes".into(),
            geometry_column: "geom".into(),
            source_crs: Crs::Epsg { code: 3857 },
            filter: Some(format!("side='{side}'")),
        })
        .collect();
    let first = prepare_vector_masks(&db, requests.clone(), grid.clone(), &c).unwrap();
    let original = first.masks[0].read_window(full(), &c).unwrap();
    db.execute_batch("UPDATE shared_lakes SET geom=ST_GeomFromText('POLYGON((0.5 0,4 0,4 4,0.5 4,0.5 0))') WHERE rowid=10").unwrap();
    let changed = prepare_vector_masks(&db, requests.clone(), grid.clone(), &c).unwrap();
    assert_ne!(first.masks[0].fingerprint(), changed.masks[0].fingerprint());
    assert_eq!(first.masks[1].fingerprint(), changed.masks[1].fingerprint());
    let clipped = changed.masks[0].read_window(full(), &c).unwrap();
    assert_eq!(values(&original)[0], 1.);
    assert_eq!(values(&clipped)[0], 0.5);
    // Geometry editors must restore stable feature IDs with their content. This
    // immutable-generation/explicit-ID fixture models that command invariant;
    // DuckDB's mutable implicit rowid is deliberately not treated as stable here.
    db.execute_batch("UPDATE shared_lakes SET geom=ST_GeomFromText('POLYGON((0 0,4 0,4 4,0 4,0 0))') WHERE rowid=10").unwrap();
    let restored = prepare_vector_masks(&db, requests, grid, &c).unwrap();
    assert_eq!(
        first.masks[0].fingerprint(),
        restored.masks[0].fingerprint()
    );
    assert_eq!(
        restored.masks[0].read_window(full(), &c).unwrap().values,
        original.values
    );
}

#[test]
fn shared_export_snapshot_preserves_mask_and_overlay_generation_without_ending_transaction() {
    let (db, request, grid) = setup();
    let c = control();
    let original = prepare_vector_mask(&db, request.clone(), grid.clone(), &c).unwrap();
    let snapshot = db.capture_read_snapshot().unwrap().prepare().unwrap();
    db.execute_batch("UPDATE lakes SET keep=false").unwrap();
    let masks =
        prepare_vector_masks_in_snapshot(&snapshot, vec![request.clone()], grid.clone(), &c)
            .unwrap();
    assert_eq!(masks.masks[0].fingerprint(), original.fingerprint());
    assert_eq!(
        snapshot
            .database()
            .conn()
            .query_row("SELECT count(*) FROM lakes WHERE keep", [], |row| row
                .get::<_, u64>(0),)
            .unwrap(),
        1,
        "overlay queries after mask staging still see the captured generation"
    );
    snapshot.validate().unwrap();
    let cancelled = control();
    cancelled.cancel();
    assert!(matches!(
        prepare_vector_masks_in_snapshot(
            &snapshot,
            vec![request.clone()],
            grid.clone(),
            &cancelled
        ),
        Err(TerrainReadError::Cancelled)
    ));
    snapshot.validate().unwrap();
    drop(snapshot);
    let current = prepare_vector_mask(&db, request, grid, &c).unwrap();
    assert_eq!(current.features, 0);
    assert_ne!(current.fingerprint(), original.fingerprint());
}
