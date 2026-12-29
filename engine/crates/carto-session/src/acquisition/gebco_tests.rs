use std::sync::{Arc, OnceLock};

use super::*;
use crate::{AcquisitionOptions, AreaKind, JobRequest, PlanRequest, Session};

const DATASET: &str = "gebco.2026-surface-tid";

fn plan(s: &Session, id: &str) -> AcquisitionPlan {
    s.catalog_plan(PlanRequest {
        area_rule: Default::default(),
        dataset_id: id.into(),
        area: AreaKind::TypedBounds {
            bounds: gebco::SOLENT.bounds(),
        },
        clip: true,
        layer_name: None,
        credential: CredentialRef::None,
        zoom: None,
        service_options: None,
        ogc_imagery: None,
    })
    .unwrap()
}

fn acquire(s: &mut Session, id: &str) -> String {
    let plan = plan(s, id);
    assert!(plan.acquirable, "{:?}", plan.blockers);
    assert_eq!(plan.estimates.requests.value, Some(0));
    let outcome = s
        .run_acquisition(plan, JobRequest::default(), AcquisitionOptions::default())
        .unwrap()
        .into_new()
        .unwrap();
    assert_eq!(outcome.snapshot.release.id, "GEBCO_2026");
    assert!(
        outcome
            .snapshot
            .attribution_text()
            .unwrap()
            .contains(gebco::DOI)
    );
    assert!(
        outcome
            .snapshot
            .delivered_detail
            .unwrap()
            .contains(gebco::WARNING)
    );
    assert_eq!(outcome.layer.kind, "terrain");
    outcome.layer.id
}

#[test]
fn gebco_preserves_native_signed_cells_types_and_credits_after_reopen() {
    let mut s = Session::new("Solent");
    let id = acquire(&mut s, DATASET);
    let evidence = s.gebco_evidence(&id).unwrap();
    assert!(evidence.matched, "{evidence:?}");
    assert_eq!(evidence.cells, 1152);
    assert_eq!(
        evidence
            .source_types
            .iter()
            .map(|t| (t.code.unwrap(), t.cells))
            .collect::<Vec<_>>(),
        [(0, 512), (16, 127), (17, 500), (40, 13)]
    );
    let doc = s.terrain_document(&id).unwrap();
    assert_eq!(doc.sources.len(), 1);
    assert_eq!(doc.sources[0].band.band, 1);
    assert_eq!(doc.sources[0].size, Some([144, 8]));
    let temp = tempfile::tempdir().unwrap();
    s.undo().unwrap();
    assert!(s.list_layers().is_empty());
    s.redo().unwrap();
    let project = temp.path().join("coast.carto");
    s.save_package(&project).unwrap();
    drop(s);
    let s = Session::open_package(&project).unwrap();
    assert_eq!(s.gebco_evidence(&id).unwrap(), evidence);
    assert_eq!(s.terrain_document(&id).unwrap(), doc);
    let out = temp.path().join("numeric.tif");
    s.export_gebco(&id, &out).unwrap();
    assert!(s.export_gebco(&id, &out).is_err());
    let d = Catalog::bundled().describe(DATASET).unwrap();
    let grid = native_grid(d, gebco::SOLENT, Product::for_id(DATASET).unwrap());
    let samples = grid.read_checked(&out).unwrap();
    let codes = samples.codes.unwrap();
    let mut positive_optical = 0;
    for y in 0..8 {
        for x in 0..144 {
            let i = (7 - y) * 144 + x;
            let offset = i * 2;
            assert_eq!(
                samples.metres[y * 144 + x],
                i16::from_le_bytes(
                    gebco::SOLENT_ELEVATION[offset..offset + 2]
                        .try_into()
                        .unwrap()
                )
            );
            assert_eq!(codes[y * 144 + x], i16::from(gebco::SOLENT_TID[i]));
            if codes[y * 144 + x] == 16 && samples.metres[y * 144 + x] > 0 {
                positive_optical += 1;
            }
        }
    }
    assert_eq!(positive_optical, 50);
    assert_eq!(samples.metres.iter().filter(|v| **v == 0).count(), 20);
}

#[test]
fn gebco_refuses_mismatched_or_absent_source_types_and_redacts_evidence() {
    let mut s = Session::new("Solent");
    let id = acquire(&mut s, "gebco.2026-sub-ice");
    let e = s.gebco_evidence(&id).unwrap();
    assert!(!e.matched && e.source_types.is_empty());
    assert_eq!(e.variant, Some(Variant::SubIce));
    let id = acquire(&mut s, DATASET);
    let layer = s.existing_layer(&id).unwrap();
    let Some(carto_core::LayerSource::Catalog { snapshot }) =
        &mut s.project.layer_mut(layer).unwrap().source
    else {
        panic!()
    };
    snapshot["resolved_assets"][1]["location"] =
        serde_json::json!("https://example.invalid/?token=PRIVATE");
    let e = s.gebco_evidence(&id).unwrap();
    assert_eq!(e, gebco::GebcoEvidence::unknown());
    assert!(!serde_json::to_string(&e).unwrap().contains("PRIVATE"));
    let dir = tempfile::tempdir().unwrap();
    let out = dir.path().join("refused.tif");
    assert!(s.export_gebco(&id, &out).is_err());
    assert!(!out.exists());
}

#[test]
fn gebco_cancellation_and_staging_failure_leave_no_layer() {
    let mut s = Session::new("Solent");
    let dir = tempfile::tempdir().unwrap();
    for stage in plan(&s, DATASET).stages {
        let job: Arc<OnceLock<String>> = Arc::new(OnceLock::new());
        let hook_job = job.clone();
        let registry = s.jobs();
        let options = AcquisitionOptions {
            staging_dir: Some(dir.path().to_owned()),
            stage_hook: Some(Arc::new(move |entered| {
                if entered == stage
                    && let Some(id) = hook_job.get()
                {
                    assert!(registry.cancel(id).unwrap());
                }
            })),
            ..Default::default()
        };
        let snapshot = s
            .begin_acquisition(plan(&s, DATASET), JobRequest::default(), options)
            .unwrap()
            .into_new()
            .unwrap();
        job.set(snapshot.job_id().into()).unwrap();
        let err = snapshot
            .prepare()
            .and_then(|p| s.commit_acquisition(p))
            .unwrap_err();
        assert!(matches!(err, SessionError::Cancelled), "{stage:?}: {err}");
        assert!(s.list_layers().is_empty());
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 0);
    }
    assert!(require_space(dir.path(), u64::MAX).is_err());
    let file = dir.path().join("not-a-volume");
    std::fs::write(&file, []).unwrap();
    let options = AcquisitionOptions {
        staging_dir: Some(file),
        ..Default::default()
    };
    assert!(
        s.run_acquisition(plan(&s, DATASET), JobRequest::default(), options)
            .is_err()
    );
    assert!(s.list_layers().is_empty());
}

#[test]
fn gebco_registration_rejects_half_cell_shifts_wrong_endian_and_missing_values() {
    let centre = 0.5 / CELLS_PER_DEGREE - 180.;
    ELEVATION
        .check_axis(&centre.to_le_bytes(), 0, 180.)
        .unwrap();
    TID.check_axis(&centre.to_be_bytes(), 0, 180.).unwrap();
    assert!(TID.check_axis(&centre.to_le_bytes(), 0, 180.).is_err());
    assert!(TID.check_axis(&(-180f64).to_be_bytes(), 0, 180.).is_err());
    assert!(TID.check_axis(&f64::NAN.to_be_bytes(), 0, 180.).is_err());
}
