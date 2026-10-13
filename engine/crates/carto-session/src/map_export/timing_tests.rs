use super::*;
use crate::{ExportSize, RasterFormat, Session, TerrainSourceOwnership};
use carto_core::Bbox;
use carto_terrain::TerrainReadControl;

fn control() -> MapExportControl {
    MapExportControl::from_terrain(TerrainReadControl::new(256 << 20).unwrap())
}
fn options() -> MapExportOptions {
    MapExportOptions {
        size: ExportSize::Pixels {
            width: 32,
            height: 32,
            dpi: 72.,
        },
        extent: Some(Bbox::new(0., 0., 32., 32.)),
        format: MapExportFormat::Raster {
            format: RasterFormat::Png,
            bits: 8,
            background: None,
            world_file: false,
        },
        terrain_layer: None,
    }
}
fn run(s: &Session, c: &MapExportControl, path: &std::path::Path) -> MapExportResult {
    s.finish_map_export(
        s.capture_map_export(options(), c)
            .unwrap()
            .prepare()
            .unwrap(),
    )
    .unwrap()
    .run(path, &mut |_| true)
}
#[test]
fn export_reporting_preserves_actual_output_and_records_one_shared_job() {
    let (dir, s, _) = super::tests::setup(TerrainSourceOwnership::ManagedCopy);
    let ordinary = control();
    assert!(ordinary.timings().is_none());
    let a = dir.path().join("ordinary.png");
    assert_eq!(
        run(&s, &ordinary, &a).publication.state,
        ExportCommitState::Committed
    );
    let measured = control();
    measured.enable_timings().unwrap();
    let b = dir.path().join("measured.png");
    assert_eq!(
        run(&s, &measured, &b).publication.state,
        ExportCommitState::Committed
    );
    assert_eq!(std::fs::read(a).unwrap(), std::fs::read(b).unwrap());
    let t = measured.timings().unwrap();
    assert_eq!(
        (
            t.capture_attempts,
            t.prepare_attempts,
            t.run_attempts,
            t.committed_runs
        ),
        (1, 1, 1, 1)
    );
    assert_eq!(
        (
            t.completed_warps,
            t.completed_strips,
            t.failed_or_cancelled_runs
        ),
        (1, 1, 0)
    );
    assert!(t.cpu_nodes + t.metal_nodes + t.cached_nodes > 0);
    assert!(!t.saturated);
    assert!(t.run_ns >= t.publication_ns);
    assert!(t.prepare_ns >= t.scene_build_ns);
    assert!(t.ledger_high_water_bytes <= t.ledger_limit_bytes);
}
#[test]
fn reporting_keeps_failed_preparation_and_releases_its_fixed_lease() {
    let c = control();
    let ledger = c.terrain().clone();
    let before = ledger.used_bytes();
    c.enable_timings().unwrap();
    let admitted = ledger.used_bytes();
    assert!(admitted > before);
    c.enable_timings().unwrap();
    assert_eq!(ledger.used_bytes(), admitted);
    c.cancel();
    assert!(
        Session::new("cancelled")
            .capture_map_export(options(), &c)
            .is_err()
    );
    let t = c.timings().unwrap();
    assert_eq!(t.capture_attempts, 1);
    assert_eq!(t.run_attempts, 0);
    drop(c);
    assert_eq!(ledger.used_bytes(), before);
    let tiny = MapExportControl::from_terrain(TerrainReadControl::new(1).unwrap());
    assert!(tiny.enable_timings().is_err());
    assert!(tiny.timings().is_none());
}

#[test]
fn progress_cancel_preserves_partial_run_and_encoder_evidence() {
    let (dir, s, _) = super::tests::setup(TerrainSourceOwnership::ManagedCopy);
    let c = control();
    c.enable_timings().unwrap();
    let mut o = options();
    o.size = ExportSize::Pixels {
        width: 512,
        height: 512,
        dpi: 72.,
    };
    let job = s
        .finish_map_export(s.capture_map_export(o, &c).unwrap().prepare().unwrap())
        .unwrap();
    let path = dir.path().join("cancelled.png");
    std::fs::write(&path, b"previous complete output").unwrap();
    let result = job.run(&path, &mut |_| false);
    assert_eq!(result.publication.state, ExportCommitState::Uncommitted);
    assert!(result.cancelled);
    assert_eq!(std::fs::read(&path).unwrap(), b"previous complete output");
    let t = c.timings().unwrap();
    assert_eq!(
        (t.run_attempts, t.committed_runs, t.failed_or_cancelled_runs),
        (1, 0, 1)
    );
    assert_eq!(t.completed_strips, 1);
    assert_eq!(t.completed_warps, 2);
    assert!(t.encoder_write_ns > 0);
    assert_eq!(
        t.publication_ns, 0,
        "cancelled before the publication phase"
    );
}
