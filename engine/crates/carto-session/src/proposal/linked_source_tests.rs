//! Real pinned GDAL inputs, actual proposal Apply and native compensation.
//! These tests are source-integrity/admission evidence, not model/native GUI QA.
use super::tests::{proposal_test_guard, spec};
use super::*;
use crate::ConflictKind;
use crate::terrain::*;
use gdal::{DriverManager, raster::Buffer, spatial_ref::SpatialRef};
use std::{fs, path::Path, sync::mpsc, time::Duration};

fn write_dem(path: &Path, elevation: f32) {
    let mut dataset = DriverManager::get_driver_by_name("GTiff")
        .unwrap()
        .create_with_band_type::<f32, _>(path, 16, 16, 1)
        .unwrap();
    dataset
        .set_spatial_ref(&SpatialRef::from_epsg(3857).unwrap())
        .unwrap();
    dataset
        .set_geo_transform(&[0., 1., 0., 16., 0., -1.])
        .unwrap();
    dataset
        .rasterband(1)
        .unwrap()
        .write(
            (0, 0),
            (16, 16),
            &mut Buffer::new((16, 16), vec![elevation; 256]),
        )
        .unwrap();
    dataset.close().unwrap();
}
fn applied_terrain() -> (Session, tempfile::TempDir, String) {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("dem.tif");
    write_dem(&path, 1.);
    let mut s = Session::new("Linked proposal compensation");
    s.project.crs = carto_core::Crs::Epsg { code: 3857 };
    s.project.view.extent = Bbox::new(0., 0., 16., 16.);
    let mut source = TerrainSourceRequest::linked(path.to_str().unwrap());
    source.vertical_unit = Some(VerticalUnit::Metres);
    let prepared = s
        .snapshot_terrain_import(
            TerrainImportSpec {
                sources: vec![source],
                ownership: crate::TerrainSourceOwnership::Linked,
                processing: TerrainGridRequest::SourceExtent {
                    crs: carto_core::Crs::Epsg { code: 3857 },
                    resolution_m: 1.,
                },
                preprocessing: initial_preprocessing(),
                map_scale_denominator: 25_000.,
                pipeline: None,
                parent: None,
                index: None,
            },
            carto_terrain::TerrainReadControl::new(128 << 20).unwrap(),
        )
        .unwrap()
        .prepare()
        .unwrap();
    let id = s.commit_terrain_import(prepared, "Relief").unwrap().id;
    let mut request = spec(&s, &id);
    request.steps = vec![ChangeStep {
        operation: "terrain.scale.set".into(),
        arguments: json!({"layer_id":id,"map_scale_denominator":50_000.}),
    }];
    s.begin_proposal(request).unwrap();
    drop(
        s.preview_proposal(
            "proposal-1",
            ProposalPreviewOptions {
                width: 32,
                height: 32,
                extent: None,
            },
        )
        .unwrap(),
    );
    assert!(matches!(
        s.apply_proposal("proposal-1").unwrap(),
        ChangeSetOutcome::Committed(_)
    ));
    s.rename_layer(&id, "Manual relief name").unwrap();
    s.take_change_events();
    (s, directory, id)
}
fn revert(s: &Session, key: &str) -> ProposalRowRevertSpec {
    ProposalRowRevertSpec {
        operation_id: key.into(),
        proposal_operation_id: "proposal-1".into(),
        row_id: 0,
        expected_revision: s.revision(),
    }
}
#[test]
fn proposal_terrain_row_reopens_linked_inputs_for_status_and_compensation() {
    let _serial = proposal_test_guard();
    let (mut s, directory, id) = applied_terrain();
    let path = directory.path().join("dem.tif");
    let original_file = fs::read(&path).unwrap();
    let status = s.check_proposal("proposal-1").unwrap();
    assert_eq!(status.rows[0].path, "/terrain");
    assert_eq!(
        status.rows[0].revert_state,
        ProposalRowRevertState::Available
    );
    let document = s.terrain_document(&id).unwrap();
    let data = s.proposal_data();
    let before = s.project_json().unwrap();
    let revision = s.revision();
    let history = (s.history.undo_step_id(), s.history.redo_step_id());
    let jobs = s.jobs().list();
    // A valid GeoTIFF with different samples keeps every durable source
    // descriptor and DataVersion unchanged. Only real pinned reopening sees it.
    write_dem(&path, 2.);
    assert_eq!(s.terrain_document(&id).unwrap(), document);
    assert_eq!(s.proposal_data(), data);
    let status = s.check_proposal("proposal-1").unwrap();
    assert_eq!(
        status.rows[0].revert_state,
        ProposalRowRevertState::Conflict
    );
    assert_eq!(status.rows[0].conflicts[0].kind, ConflictKind::ReadChanged);
    assert!(status.reason.unwrap().contains("integrity verification"));
    let refused = s.revert_proposal_row(revert(&s, "changed-source")).unwrap();
    let ChangeSetOutcome::Conflict(record) = refused else {
        panic!("changed linked file must refuse, not restore terrain")
    };
    assert_eq!(record.conflicts[0].kind, ConflictKind::ReadChanged);
    assert_eq!(s.project_json().unwrap(), before);
    assert_eq!(s.revision(), revision);
    assert_eq!(
        (s.history.undo_step_id(), s.history.redo_step_id()),
        history
    );
    assert!(s.take_change_events().is_empty());
    assert_eq!(
        s.jobs().list(),
        jobs,
        "refusal adds no job or job-state change"
    );
    // Restoring the exact recorded bytes is a real repair. A fresh preflight
    // can then authorize the typed whole-terrain inverse in one native group.
    fs::write(&path, original_file).unwrap();
    assert_eq!(
        s.check_proposal("proposal-1").unwrap().rows[0].revert_state,
        ProposalRowRevertState::Available
    );
    let owner = s.agent_document_control();
    let native = owner.native_commit_control().unwrap();
    let ordering = owner.native_history_control();
    let lease = ordering.begin_native_edit(owner.incarnation_id()).unwrap();
    s.set_change_origin(crate::ChangeOrigin::Agent);
    let request = revert(&s, "restored-source");
    let result = s
        .with_native_edit(&owner, &native, |s| Ok(s.revert_proposal_row(request)))
        .unwrap()
        .unwrap();
    assert!(matches!(result, ChangeSetOutcome::Committed(_)));
    drop(lease);
    assert_eq!(s.revision(), revision + 1);
    assert_eq!(s.layer(&id).unwrap().name, "Manual relief name");
    assert_eq!(
        s.terrain_document(&id).unwrap().map_scale_denominator,
        Some(25_000.)
    );
    assert_eq!(s.undo_label(), Some("Assistant: Revert proposal change"));
    assert_eq!(s.take_change_events().len(), 1);
    s.undo().unwrap();
    assert_eq!(
        s.terrain_document(&id).unwrap().map_scale_denominator,
        Some(50_000.)
    );
    assert_eq!(s.layer(&id).unwrap().name, "Manual relief name");
}
#[test]
fn proposal_terrain_source_proof_is_retained_until_final_native_validation() {
    let _serial = proposal_test_guard();
    for boundary in ["source", "close", "revoked"] {
        let (mut s, directory, id) = applied_terrain();
        let before = s.project_json().unwrap();
        let revision = s.revision();
        let history = (s.history.undo_step_id(), s.history.redo_step_id());
        let owner = s.agent_document_control();
        let native = owner.native_commit_control().unwrap();
        let ordering = owner.native_history_control();
        let lease = ordering.begin_native_edit(owner.incarnation_id()).unwrap();
        let (entered, reached) = mpsc::channel();
        let (release, resume) = mpsc::channel();
        s.terrain_job_before_publication = Some(Arc::new(crate::jobs::TerrainJobPublicationGate {
            entered,
            release: Mutex::new(resume),
        }));
        let request = revert(&s, "source-boundary");
        let captured_owner = owner.clone();
        let captured_native = native.clone();
        s.set_change_origin(crate::ChangeOrigin::Agent);
        let worker = std::thread::spawn(move || {
            let result = s.with_native_edit(&captured_owner, &captured_native, |s| {
                Ok(match s.revert_proposal_row(request) {
                    Ok(result) => result.into_outcome(),
                    Err(error) => error.into_outcome(),
                })
            });
            (s, result.unwrap().to_json())
        });
        reached
            .recv_timeout(Duration::from_secs(20))
            .expect("real pinned hash/native reopen and command preparation reached the boundary");
        let (done, finished) = mpsc::channel();
        let control = std::thread::spawn(move || {
            match boundary {
                "source" => fs::write(
                    directory.path().join("dem.tif"),
                    b"changed after actual reopen",
                )
                .unwrap(),
                "close" => owner.invalidate(),
                "revoked" => {
                    native.stop();
                }
                _ => unreachable!(),
            }
            done.send(directory).unwrap();
        });
        let action = finished.recv_timeout(Duration::from_secs(3));
        release.send(()).unwrap();
        control.join().unwrap();
        let directory = action.expect(
            "source work holds no admission/publication gate that blocks Close or revocation",
        );
        let (mut s, outcome) = worker.join().unwrap();
        drop(lease);
        let outcome: serde_json::Value = serde_json::from_str(&outcome).unwrap();
        if boundary == "source" {
            assert_eq!(outcome["outcome"], "stale_revision");
        } else {
            assert!(["denied", "cancelled"].contains(&outcome["outcome"].as_str().unwrap()));
        }
        assert_eq!(s.project_json().unwrap(), before, "{boundary}");
        assert_eq!(s.revision(), revision, "{boundary}");
        assert_eq!(
            (s.history.undo_step_id(), s.history.redo_step_id()),
            history
        );
        assert_eq!(
            s.terrain_document(&id).unwrap().map_scale_denominator,
            Some(50_000.)
        );
        assert!(s.take_change_events().is_empty());
        drop((s, directory));
    }
}

#[cfg(unix)]
#[test]
fn proposal_source_io_failure_is_not_reported_as_integrity_or_commit() {
    use std::os::unix::fs::PermissionsExt;
    let _serial = proposal_test_guard();
    let (mut s, directory, _id) = applied_terrain();
    let path = directory.path().join("dem.tif");
    struct Restore {
        path: std::path::PathBuf,
        permissions: fs::Permissions,
    }
    impl Drop for Restore {
        fn drop(&mut self) {
            fs::set_permissions(&self.path, self.permissions.clone())
                .expect("restore actual linked fixture permissions");
        }
    }
    let restore = Restore {
        path: path.clone(),
        permissions: fs::metadata(&path).unwrap().permissions(),
    };
    fs::set_permissions(&path, fs::Permissions::from_mode(0o000)).unwrap();
    assert_eq!(
        fs::File::open(&path).unwrap_err().kind(),
        std::io::ErrorKind::PermissionDenied,
        "This regression requires an actual denied read under the test UID"
    );
    let before = s.project_json().unwrap();
    let history = (
        s.revision(),
        s.history.undo_step_id(),
        s.history.redo_step_id(),
    );
    assert!(matches!(
        s.check_proposal("proposal-1"),
        Err(ProposalError::Session(SessionError::Terrain(
            carto_terrain::TerrainReadError::Io(_)
        )))
    ));
    assert!(matches!(
        s.revert_proposal_row(revert(&s, "unreadable-source")),
        Err(ProposalError::Session(SessionError::Terrain(
            carto_terrain::TerrainReadError::Io(_)
        )))
    ));
    assert_eq!(s.project_json().unwrap(), before);
    assert_eq!(
        (
            s.revision(),
            s.history.undo_step_id(),
            s.history.redo_step_id()
        ),
        history
    );
    assert!(s.take_change_events().is_empty());
    drop(restore);
    assert_eq!(
        s.check_proposal("proposal-1").unwrap().rows[0].revert_state,
        ProposalRowRevertState::Available
    );
}
