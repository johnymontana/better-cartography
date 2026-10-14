//! Real legacy/unified worker coverage for the owned external checkpoint.
use crate::*;
use serde_json::json;
fn session() -> (Session, tempfile::TempDir) {
    let directory = tempfile::tempdir().unwrap();
    let input = directory.path().join("point.geojson");
    std::fs::write(&input,r#"{"type":"FeatureCollection","features":[{"type":"Feature","properties":{},"geometry":{"type":"Point","coordinates":[0,0]}}]}"#).unwrap();
    let mut session = Session::new("Export checkpoint");
    session.import_vector(&input, None).unwrap();
    (session, directory)
}
fn request(key: &str) -> JobRequest {
    JobRequest {
        idempotency_key: Some(key.into()),
        label: None,
    }
}
#[test]
fn cancelled_legacy_raster_keeps_the_old_image_and_companions() {
    let (mut session, directory) = session();
    let path = directory.path().join("map.png");
    for name in ["map.png", "map.pgw", "map.prj"] {
        std::fs::write(directory.path().join(name), name.as_bytes()).unwrap();
    }
    let control = session
        .begin_agent_run(&session.document_id().to_string())
        .unwrap();
    session.active_agent_control = Some(control.clone());
    let job = session
        .prepare_raster_export(&RasterExportOptions {
            size: ExportSize::Pixels {
                width: 16,
                height: 16,
                dpi: 72.,
            },
            world_file: true,
            ..Default::default()
        })
        .unwrap();
    session.active_agent_control = None;
    assert!(matches!(
        job.run_registered(&session.jobs, request("raster-stop"), &path, &mut |_| {
            control.stop();
            true
        }),
        Err(SessionError::Cancelled)
    ));
    for name in ["map.png", "map.pgw", "map.prj"] {
        assert_eq!(
            std::fs::read(directory.path().join(name)).unwrap(),
            name.as_bytes()
        );
    }
    assert_eq!(
        session.existing_job(&request("raster-stop")).unwrap().state,
        JobState::Cancelled
    );
}
#[test]
fn cancelled_legacy_svg_keeps_the_existing_svg() {
    let (mut session, directory) = session();
    let path = directory.path().join("map.svg");
    std::fs::write(&path, b"old svg").unwrap();
    let control = session
        .begin_agent_run(&session.document_id().to_string())
        .unwrap();
    session.active_agent_control = Some(control.clone());
    let job = session
        .prepare_svg_export(16, 16, &SvgExportOptions::default())
        .unwrap();
    session.active_agent_control = None;
    assert!(matches!(
        job.run_registered(&session.jobs, request("svg-stop"), &path, &mut |_| {
            control.stop();
            true
        }),
        Err(SessionError::Cancelled)
    ));
    assert_eq!(std::fs::read(path).unwrap(), b"old svg");
    assert_eq!(
        session.existing_job(&request("svg-stop")).unwrap().state,
        JobState::Cancelled
    );
}
#[test]
fn unified_map_export_stop_refuses_final_file_publication() {
    let (mut session, directory) = session();
    let path = directory.path().join("map.png");
    std::fs::write(&path, b"old image").unwrap();
    let control = session
        .begin_agent_run(&session.document_id().to_string())
        .unwrap();
    session.active_agent_control = Some(control.clone());
    let capture = session
        .capture_map_export_job(
            RasterExportOptions {
                size: ExportSize::Pixels {
                    width: 16,
                    height: 16,
                    dpi: 72.,
                },
                ..Default::default()
            }
            .into(),
            &map_export::MapExportControl::new().unwrap(),
            request("map-stop"),
        )
        .unwrap()
        .into_new()
        .unwrap();
    session.active_agent_control = None;
    let job = session
        .finish_map_export(capture.prepare().unwrap())
        .unwrap();
    let result = job.run(&path, &mut |_| {
        control.stop();
        true
    });
    assert_eq!(
        result.publication.state,
        map_export::ExportCommitState::Uncommitted
    );
    assert!(result.cancelled);
    assert_eq!(std::fs::read(path).unwrap(), b"old image");
    assert_eq!(
        session.existing_job(&request("map-stop")).unwrap().state,
        JobState::Cancelled
    );
}
#[test]
fn same_uuid_replacement_cannot_publish_an_old_prepared_export() {
    let (mut session, directory) = session();
    let path = directory.path().join("old.svg");
    let control = session
        .begin_agent_run(&session.document_id().to_string())
        .unwrap();
    session.active_agent_control = Some(control.clone());
    let job = session
        .prepare_svg_export(16, 16, &SvgExportOptions::default())
        .unwrap();
    session.active_agent_control = None;
    let same = session.project_json().unwrap();
    session.load_project_json(&same).unwrap();
    assert!(control.is_stopped());
    assert!(matches!(
        job.run(&path, &mut |_| true),
        Err(SessionError::Cancelled)
    ));
    assert!(!path.exists());
}
#[test]
fn export_checkpoint_that_won_before_stop_reports_real_completion() {
    let (mut session, directory) = session();
    let path = directory.path().join("issued.png");
    let control = session
        .begin_agent_run(&session.document_id().to_string())
        .unwrap();
    session.active_agent_control = Some(control.clone());
    let binding = session.agent_export_binding().unwrap();
    let JobTicket::New(handle) = session
        .register_job(JobSpec::export(
            "export.raster.run",
            request("issued-export"),
        ))
        .unwrap()
    else {
        panic!()
    };
    session.active_agent_control = None;
    binding.validate_handle(&handle).unwrap();
    handle.start().unwrap();
    let staged = map_export::StagedExport::new(
        &path,
        &carto_terrain::TerrainReadControl::new(32 << 20).unwrap(),
    )
    .unwrap();
    std::fs::write(staged.main(), b"issued output").unwrap();
    let publication = staged.publish_issued(
        || false,
        |outputs, recovery, issued| {
            publication::issue_export(Some(&binding), Some(&handle), outputs, recovery, issued)?;
            control.stop();
            Ok(())
        },
    );
    assert_eq!(publication.state, map_export::ExportCommitState::Committed);
    assert_eq!(std::fs::read(path).unwrap(), b"issued output");
    handle
        .finish(
            Ok(()),
            jobs::published(&publication.files),
            Some(json!({"rollback_scope":"document-only"})),
        )
        .unwrap();
    assert_eq!(
        session
            .existing_job(&request("issued-export"))
            .unwrap()
            .state,
        JobState::Completed
    );
}
