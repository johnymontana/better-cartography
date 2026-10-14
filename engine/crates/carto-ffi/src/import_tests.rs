//! Prepared imports leave history untouched until their main-actor commit (#288).
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicBool, Ordering},
    mpsc,
};
use std::time::Duration;

/// How long the HTTP handler holds the metadata response and the test waits
/// for the worker or the probe: a hang guard only. The awaited work is
/// microseconds; the property is that the probe finishes while the response
/// is still held, so the hold never timed out (#567).
const HOLD: Duration = Duration::from_secs(60);

use crate::{
    Engine, EngineError, LayerSummary, PmtilesSpec, PreparedPmtilesImport, PreparedRasterImport,
};

enum Prepared {
    Raster(Arc<PreparedRasterImport>),
    Pmtiles(Arc<PreparedPmtilesImport>),
}

impl Prepared {
    fn commit(&self, engine: &Engine) -> Result<LayerSummary, EngineError> {
        match self {
            Self::Raster(prepared) => engine.import_prepared_raster(prepared.clone(), None),
            Self::Pmtiles(prepared) => engine.add_prepared_pmtiles(
                prepared.clone(),
                PmtilesSpec {
                    name: "Archive".into(),
                    source_layer: None,
                    all_layers: true,
                    min_zoom: None,
                    max_zoom: None,
                    attribution: None,
                },
            ),
        }
    }
}

/// Hold metadata at a real HTTP boundary while another edit completes.
/// Preparation must neither lock the engine nor change its history, even
/// after the worker returns but before the UI commits the prepared import.
fn interleaved_import(pmtiles: bool) {
    let dir = tempfile::tempdir().unwrap();
    let local = dir.path().join("base.tif");
    carto_data::raster::test_rasters::write_rgb(&local);
    let (mime, bytes) = if pmtiles {
        (
            "application/octet-stream",
            carto_data::pmtiles::test_archives::archive(
                carto_data::pmtiles::TileType::Mvt,
                &[(0, 0, 0, carto_data::tiles::test_tiles::mvt())],
                serde_json::json!({"vector_layers":[{"id":"water"},{"id":"roads"}]}),
            ),
        )
    } else {
        ("image/tiff", std::fs::read(&local).unwrap())
    };
    let (started_tx, started) = mpsc::channel();
    let (release_tx, release_rx) = mpsc::channel();
    let release_rx = Mutex::new(release_rx);
    let first = AtomicBool::new(true);
    let timed_out = Arc::new(AtomicBool::new(false));
    let gave_up = timed_out.clone();
    let server = carto_testkit::tiles::TileServer::start(move |_| {
        if first.swap(false, Ordering::SeqCst) {
            started_tx.send(()).unwrap();
            let elapsed = release_rx.lock().unwrap().recv_timeout(HOLD).is_err();
            gave_up.store(elapsed, Ordering::SeqCst);
        }
        Some((mime, bytes.clone()))
    });
    struct Release(mpsc::Sender<()>);
    impl Drop for Release {
        fn drop(&mut self) {
            let _ = self.0.send(());
        }
    }
    let release = Release(release_tx);
    let engine = Engine::new();
    let base = engine
        .import_raster(local.to_string_lossy().into_owned(), None)
        .unwrap();
    let original = engine.project_json().unwrap();
    let worker_engine = engine.clone();
    let address = server.url(if pmtiles {
        "/map.pmtiles"
    } else {
        "/remote.tif"
    });
    let worker = std::thread::spawn(move || {
        if pmtiles {
            worker_engine
                .prepare_pmtiles_import(address)
                .map(Prepared::Pmtiles)
        } else {
            worker_engine
                .prepare_raster_import(address)
                .map(Prepared::Raster)
        }
    });
    started
        .recv_timeout(HOLD)
        .expect("metadata reached HTTP gate");
    let probe_engine = engine.clone();
    let (finished_tx, finished) = mpsc::channel();
    let probe = std::thread::spawn(move || {
        probe_engine.project_json().unwrap();
        probe_engine.set_layer_visibility(base.id, false).unwrap();
        finished_tx
            .send(probe_engine.project_json().unwrap())
            .unwrap();
    });
    let edited = finished.recv_timeout(HOLD + Duration::from_secs(5));
    drop(release);
    probe.join().unwrap();
    let prepared = worker.join().unwrap().unwrap();
    // A held lock lets the probe finish only after the handler gave up, so
    // both must hold: the probe finished and the hold did not time out.
    assert!(
        !timed_out.load(Ordering::SeqCst),
        "metadata preparation must release engine lock"
    );
    let edited = edited.expect("metadata preparation must release engine lock");
    assert_eq!(
        engine.project_json().unwrap(),
        edited,
        "preparation must not mutate history"
    );
    let imported = prepared.commit(&engine).unwrap();
    assert_eq!(imported.kind, if pmtiles { "group" } else { "raster" });
    let committed = engine.project_json().unwrap();
    assert!(
        prepared
            .commit(&engine)
            .unwrap_err()
            .to_string()
            .contains("already used")
    );
    assert_eq!(engine.project_json().unwrap(), committed);
    engine.undo().unwrap();
    assert_eq!(
        crate::content_json(&engine.project_json().unwrap()),
        crate::content_json(&edited),
        "import is the newest undo step"
    );
    engine.undo().unwrap();
    assert_eq!(
        crate::content_json(&engine.project_json().unwrap()),
        crate::content_json(&original),
        "earlier edit remains independent"
    );
    engine.redo().unwrap();
    assert_eq!(
        crate::content_json(&engine.project_json().unwrap()),
        crate::content_json(&edited)
    );
    engine.redo().unwrap();
    assert_eq!(
        crate::content_json(&engine.project_json().unwrap()),
        crate::content_json(&committed)
    );
}

#[test]
fn prepared_remote_raster_commits_after_concurrent_edits() {
    interleaved_import(false);
}

#[test]
fn prepared_pmtiles_group_commits_after_concurrent_edits() {
    interleaved_import(true);
}
