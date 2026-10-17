//! Actual local sources and controller publication boundaries; no screen draw
//! is needed to retire a known-invalid Final result.
use super::*;
use crate::terrain::{TerrainGridRequest, TerrainImportSpec, TerrainSourceRequest};
use carto_terrain::TerrainReadControl;
use std::{fs, sync::mpsc, time::Duration};

fn control() -> TerrainReadControl {
    TerrainReadControl::new(128 << 20).unwrap()
}
fn setup() -> (
    tempfile::TempDir,
    Session,
    Arc<TerrainSceneController>,
    LayerId,
    LayerId,
    TerrainOutputGrid,
) {
    let (directory, mut session, old, managed) = super::tests::authorable_setup();
    let document = session.terrain_document(&managed.to_string()).unwrap();
    let mut source = TerrainSourceRequest::linked(
        directory
            .path()
            .join("controller-gesture.tif")
            .to_str()
            .unwrap(),
    );
    source.vertical_unit = Some(VerticalUnit::Metres);
    let imported = session
        .snapshot_terrain_import(
            TerrainImportSpec {
                sources: vec![source],
                ownership: crate::TerrainSourceOwnership::Linked,
                processing: TerrainGridRequest::Explicit {
                    grid: document.processing.unwrap().grid,
                },
                preprocessing: document.preprocessing.unwrap(),
                map_scale_denominator: 25_000.,
                pipeline: None,
                parent: None,
                index: None,
            },
            control(),
        )
        .unwrap()
        .prepare()
        .unwrap();
    let linked = Session::parse_id(
        &session
            .commit_terrain_import(imported, "Linked relief")
            .unwrap()
            .id,
    )
    .unwrap();
    old.close();
    session.project.crs = Crs::Epsg { code: 2056 };
    let scheduler =
        Arc::new(TerrainScheduler::new(Backend::Cpu, 128 << 20, 512 << 20, 8, 0).unwrap());
    let controller = TerrainSceneController::new(scheduler).unwrap();
    controller
        .synchronize(&session, TerrainQuality::Final)
        .unwrap();
    session.terrain_scene = Some(controller.clone());
    let output = TerrainOutputGrid {
        width: 10,
        height: 10,
        origin: [2_600_030., 1_199_970.],
        step: [10.; 2],
        offset: [0, 0],
        dest: [10., 20., 10., 10.],
    };
    (directory, session, controller, managed, linked, output)
}
fn render(
    session: &Session,
    controller: &TerrainSceneController,
    id: LayerId,
    output: TerrainOutputGrid,
) -> Arc<TerrainTaskOutput<Rendered>> {
    controller
        .synchronize(session, TerrainQuality::Final)
        .unwrap();
    controller.request(
        &session.project,
        session.project.layer(id).unwrap(),
        output,
        None,
    );
    controller.wait();
    controller.collect();
    let state = controller.state.lock().unwrap();
    let entry = &state.entries[&id];
    assert_eq!(entry.stage, TerrainRenderStage::Ready, "{:?}", entry.error);
    entry.ready.as_ref().unwrap().clone()
}
fn verify(session: &mut Session, id: LayerId) -> crate::TerrainSourceVerification {
    let result = session
        .snapshot_terrain_sources(&id.to_string())
        .unwrap()
        .verify(&control())
        .unwrap();
    session.finish_terrain_source_verification(result).unwrap()
}
fn no_image(controller: &TerrainSceneController, id: LayerId, output: TerrainOutputGrid) {
    let state = controller.state.lock().unwrap();
    let entry = &state.entries[&id];
    assert!(entry.ready.is_none());
    assert!(entry.submitted_quality.is_none());
    assert!(entry.submitted_image.is_none());
    assert!(entry.handle.is_none());
    assert!(entry.requested.is_none());
    assert!(entry.blocked_capacity_epoch.is_none());
    assert!(reply(entry, output).image.is_none());
}

#[cfg(unix)]
#[test]
fn controlled_source_verification_reports_unreadable_linked_input_without_quarantining_final() {
    use std::os::unix::fs::PermissionsExt;

    struct RestorePermissions {
        path: std::path::PathBuf,
        permissions: fs::Permissions,
    }
    impl Drop for RestorePermissions {
        fn drop(&mut self) {
            let _ = fs::set_permissions(&self.path, self.permissions.clone());
        }
    }

    for unreadable_folder in [false, true] {
        let (directory, mut session, controller, _, linked, output) = setup();
        let id = linked.to_string();
        session.rename_layer(&id, "Temporary manual name").unwrap();
        session.undo().unwrap();
        assert!(session.can_undo() && session.can_redo());
        let ready = render(&session, &controller, linked, output);
        let compatibility = controller.compatibility.load(Ordering::Acquire);
        let version = controller.version.load(Ordering::Acquire);
        let before = session.project_json().unwrap();
        let revision = session.revision();
        let history = (
            session.history.undo_step_id(),
            session.history.redo_step_id(),
        );
        session.take_change_events();
        let run = session
            .begin_agent_run(&session.document_id().to_string())
            .unwrap();
        let request = crate::InvokeRequest::new(
            "terrain.source.verify",
            serde_json::json!({"layer_id":linked}),
        )
        .with_idempotency_key(Some("unreadable linked DEM".into()));
        let path = directory.path().join("controller-gesture.tif");
        let blocked = if unreadable_folder {
            directory.path().to_owned()
        } else {
            path.clone()
        };
        let restore = RestorePermissions {
            permissions: fs::metadata(&blocked).unwrap().permissions(),
            path: blocked.clone(),
        };
        fs::set_permissions(&blocked, fs::Permissions::from_mode(0o000)).unwrap();
        // A privileged/readable fixture is not evidence of unreadable-input handling.
        assert_eq!(
            fs::File::open(&path).unwrap_err().kind(),
            std::io::ErrorKind::PermissionDenied
        );
        if unreadable_folder {
            assert_eq!(
                fs::canonicalize(&path).unwrap_err().kind(),
                std::io::ErrorKind::PermissionDenied
            );
        }
        let outcome = session.invoke_agent_controlled(&run, request.clone());
        let crate::Outcome::Failed { message } = outcome else {
            panic!(
                "unreadable input must fail verification: {}",
                outcome.to_json()
            );
        };
        assert!(message.contains(path.to_str().unwrap()), "{message}");
        assert!(message.contains("permission denied"), "{message}");
        assert!(
            message.contains("available and readable, then verify again"),
            "{message}"
        );
        let jobs = session
            .job_list()
            .into_iter()
            .filter(|job| job.operation_id.as_deref() == Some("terrain.source.verify"))
            .collect::<Vec<_>>();
        assert_eq!(jobs.len(), 1);
        assert_eq!(jobs[0].state, crate::JobState::Failed);
        assert!(jobs[0].result.is_none());
        assert_eq!(jobs[0].diagnostic.as_deref(), Some(message.as_str()));
        assert!(
            session
                .jobs()
                .retirement_snapshot()
                .physical_live_job_ids
                .is_empty()
        );
        assert_eq!(session.project_json().unwrap(), before);
        assert_eq!(session.revision(), revision);
        assert_eq!(
            (
                session.history.undo_step_id(),
                session.history.redo_step_id()
            ),
            history
        );
        assert!(session.take_change_events().is_empty());
        assert_eq!(
            controller.compatibility.load(Ordering::Acquire),
            compatibility
        );
        assert_eq!(controller.version.load(Ordering::Acquire), version);
        {
            let state = controller.state.lock().unwrap();
            let entry = &state.entries[&linked];
            assert_eq!(entry.stage, TerrainRenderStage::Ready);
            assert!(Arc::ptr_eq(entry.ready.as_ref().unwrap(), &ready));
            assert!(reply(entry, output).image.is_some());
        }

        fs::set_permissions(&blocked, restore.permissions.clone()).unwrap();
        drop(restore);
        assert!(fs::File::open(&path).is_ok());
        // A retry keeps the original physical outcome even after access is restored.
        let replay = session.invoke_agent_controlled(&run, request);
        let crate::Outcome::Success { result, .. } = replay else {
            panic!("replay must return the original job record");
        };
        assert_eq!(result["id"], jobs[0].id.as_str());
        assert_eq!(result["state"], "failed");
        assert_eq!(result["diagnostic"], message);
        let fresh = session.invoke_agent_controlled(
            &run,
            crate::InvokeRequest::new(
                "terrain.source.verify",
                serde_json::json!({"layer_id":linked}),
            )
            .with_idempotency_key(Some("readable linked DEM".into())),
        );
        let crate::Outcome::Success { result, .. } = fresh else {
            panic!("a fresh verification must read the restored file");
        };
        assert_eq!(result["ready"], true);
        assert_eq!(result["diagnostics"], serde_json::json!([]));
        assert_ne!(result["job_id"], jobs[0].id.as_str());
        assert_eq!(session.project_json().unwrap(), before);
        assert_eq!(session.revision(), revision);
        assert_eq!(
            (
                session.history.undo_step_id(),
                session.history.redo_step_id()
            ),
            history
        );
        assert!(session.take_change_events().is_empty());
        assert!(
            session
                .jobs()
                .retirement_snapshot()
                .physical_live_job_ids
                .is_empty()
        );
    }
}

#[test]
fn controlled_source_verification_stop_and_close_refuse_prepared_runtime_invalidation() {
    for close in [false, true] {
        let (_directory, mut session, controller, _, linked, output) = setup();
        let ready = render(&session, &controller, linked, output);
        let compatibility = controller.compatibility.load(Ordering::Acquire);
        let version = controller.version.load(Ordering::Acquire);
        let before = session.project_json().unwrap();
        session.take_change_events();
        let run = session
            .begin_agent_run(&session.document_id().to_string())
            .unwrap();
        let document = session.agent_document_control();
        let registry = session.jobs();
        let (entered, reached) = mpsc::channel();
        let (released, release) = mpsc::channel();
        session.terrain_job_before_publication =
            Some(Arc::new(crate::jobs::TerrainJobPublicationGate {
                entered,
                release: Mutex::new(release),
            }));
        let outcome = std::thread::scope(|scope| {
            let task = scope.spawn(|| {
                session.invoke_agent_controlled(
                    &run,
                    crate::InvokeRequest::new(
                        "terrain.source.verify",
                        serde_json::json!({"layer_id":linked}),
                    ),
                )
            });
            reached
                .recv_timeout(Duration::from_secs(30))
                .expect("actual successful verification prepared its cache edits");
            assert_eq!(
                registry.retirement_snapshot().physical_live_job_ids.len(),
                1
            );
            if close {
                document.invalidate();
            } else {
                run.stop();
            }
            assert_eq!(
                registry.retirement_snapshot().physical_live_job_ids.len(),
                1
            );
            released.send(()).unwrap();
            task.join().unwrap()
        });
        assert!(
            matches!(outcome, crate::Outcome::Cancelled { .. }),
            "{}",
            outcome.to_json()
        );
        assert_eq!(session.project_json().unwrap(), before);
        assert!(session.take_change_events().is_empty());
        assert_eq!(
            controller.compatibility.load(Ordering::Acquire),
            compatibility
        );
        assert_eq!(controller.version.load(Ordering::Acquire), version);
        assert!(Arc::ptr_eq(
            controller.state.lock().unwrap().entries[&linked]
                .ready
                .as_ref()
                .unwrap(),
            &ready
        ));
        assert!(
            registry
                .retirement_snapshot()
                .physical_live_job_ids
                .is_empty()
        );
    }
}

#[test]
fn source_verification_capture_retains_originating_run_and_refuses_agent_revision_change() {
    for stopped_origin in [false, true] {
        let (_directory, mut session, controller, _, linked, output) = setup();
        let ready = render(&session, &controller, linked, output);
        let origin = session
            .begin_agent_run(&session.document_id().to_string())
            .unwrap();
        let later = session
            .begin_agent_run(&session.document_id().to_string())
            .unwrap();
        // These direct snapshot captures qualify the off-lock shared API's
        // binding; the separate test above invokes the actual controlled row.
        session.active_agent_control = Some(origin.clone());
        let result = session
            .snapshot_terrain_sources(&linked.to_string())
            .unwrap()
            .verify(&control())
            .unwrap();
        session.active_agent_control = Some(later.clone());
        if stopped_origin {
            origin.stop();
        } else {
            session
                .rename_layer(&linked.to_string(), "Manual name survives")
                .unwrap();
        }
        let before = session.project_json().unwrap();
        let compatibility = controller.compatibility.load(Ordering::Acquire);
        let refused = session.finish_terrain_source_verification(result);
        if stopped_origin {
            assert!(matches!(
                refused,
                Err(SessionError::Command(
                    carto_core::command::CommandError::Cancelled
                ))
            ));
        } else {
            assert!(matches!(refused, Err(SessionError::StaleRevision { .. })));
        }
        assert!(!later.is_stopped(), "a later run cannot lend its admission");
        assert_eq!(session.project_json().unwrap(), before);
        assert_eq!(
            controller.compatibility.load(Ordering::Acquire),
            compatibility
        );
        assert!(Arc::ptr_eq(
            controller.state.lock().unwrap().entries[&linked]
                .ready
                .as_ref()
                .unwrap(),
            &ready
        ));
    }
}

#[test]
fn explicit_failed_verification_retires_final_without_draw_and_exact_restore_recomputes() {
    let (directory, mut session, controller, managed, linked, output) = setup();
    let good_managed = render(&session, &controller, managed, output);
    let original = render(&session, &controller, linked, output);
    assert!(
        original
            .image
            .rgba
            .chunks_exact(4)
            .any(|pixel| pixel[3] == 255)
    );
    let summary = session.terrain_summary(&linked.to_string()).unwrap();
    let details = summary.source_details.join("\n");
    assert!(details.contains("not portable"));
    assert!(details.contains("Recorded PROJ"));
    assert!(details.contains("proj.db SHA-256"));
    assert!(details.contains("Band 1 · metres"));
    super::tests::record_synthetic_submission(&controller, &session.project, linked);
    let before = session.project_json().unwrap();
    let generation = session.terrain_generation();
    let compatibility = controller.compatibility.load(Ordering::Acquire);
    let path = directory.path().join("controller-gesture.tif");
    let bytes = fs::read(&path).unwrap();
    let mut changed = bytes.clone();
    *changed.last_mut().unwrap() ^= 1;
    fs::write(&path, changed).unwrap();
    let failed = verify(&mut session, linked);
    assert!(!failed.ready);
    assert!(failed.diagnostics[0].contains(path.to_str().unwrap()));
    assert!(failed.diagnostics[0].contains("Restore the exact recorded file"));
    no_image(&controller, linked, output);
    assert!(controller.compatibility.load(Ordering::Acquire) > compatibility);
    assert_eq!(
        controller
            .statuses()
            .into_iter()
            .find(|s| s.layer == linked)
            .unwrap()
            .stage,
        TerrainRenderStage::Failed
    );
    assert!(Arc::ptr_eq(
        controller.state.lock().unwrap().entries[&managed]
            .ready
            .as_ref()
            .unwrap(),
        &good_managed
    ));
    assert_eq!(session.project_json().unwrap(), before);
    assert_eq!(session.terrain_generation(), generation);
    // A different view/quality cannot recover a known-bad input from old preparation.
    controller
        .synchronize(&session, TerrainQuality::Final)
        .unwrap();
    controller.request(
        &session.project,
        session.project.layer(linked).unwrap(),
        output,
        None,
    );
    controller.wait();
    controller.collect();
    assert!(
        controller.state.lock().unwrap().entries[&linked]
            .ready
            .is_none()
    );
    fs::remove_file(&path).unwrap();
    let missing = verify(&mut session, linked);
    assert!(!missing.ready);
    assert!(missing.diagnostics[0].contains(path.to_str().unwrap()));
    assert!(missing.diagnostics[0].contains("import a new terrain layer"));
    fs::write(&path, &bytes).unwrap();
    assert!(verify(&mut session, linked).ready);
    let restored = render(&session, &controller, linked, output);
    assert_eq!(restored.image.rgba, original.image.rgba);
    assert_ne!(
        restored.image.rgba.cache_identity(),
        original.image.rgba.cache_identity()
    );
    assert_eq!(session.project_json().unwrap(), before);
    // Only the two imports are durable history; verification added no command.
    assert!(session.undo().unwrap().is_some());
    assert!(session.terrain_document(&linked.to_string()).is_err());
    assert!(session.redo().unwrap().is_some());
    assert_eq!(
        crate::revision::content_json(&session.project_json().unwrap()),
        crate::revision::content_json(&before)
    );
}

#[test]
fn retired_worker_cannot_refill_the_new_preparation_generation_or_publish_a_late_stage() {
    let (directory, mut session, controller, _managed, linked, output) = setup();
    let _ready = render(&session, &controller, linked, output);
    let (snapshot, channel, generation) = {
        let state = controller.state.lock().unwrap();
        let entry = &state.entries[&linked];
        (entry.snapshot.clone(), entry.channel, entry.generation)
    };
    // This is the real prepared provider held by a worker just before storing
    // into its cache. The late store deliberately ignores cancellation.
    let prepared = snapshot.prepared.lock().unwrap().take().unwrap();
    let (release, gate) = mpsc::channel();
    let weak = Arc::downgrade(&controller);
    let old = snapshot.prepared.clone();
    let worker = std::thread::spawn(move || {
        gate.recv_timeout(Duration::from_secs(10)).unwrap();
        *old.lock().unwrap() = Some(prepared);
        if let Some(controller) = weak.upgrade() {
            controller.set_stage(linked, channel, generation, TerrainRenderStage::Executing);
            controller.finish_error(linked, channel, generation, invalid("obsolete completion"));
        }
    });
    fs::remove_file(directory.path().join("controller-gesture.tif")).unwrap();
    assert!(!verify(&mut session, linked).ready);
    no_image(&controller, linked, output);
    controller
        .synchronize(&session, TerrainQuality::Final)
        .unwrap();
    let next = controller.state.lock().unwrap().entries[&linked]
        .snapshot
        .prepared
        .clone();
    assert!(!Arc::ptr_eq(&snapshot.prepared, &next));
    release.send(()).unwrap();
    worker.join().unwrap();
    assert!(snapshot.prepared.lock().unwrap().is_some());
    assert!(next.lock().unwrap().is_none());
    assert_eq!(
        controller
            .statuses()
            .into_iter()
            .find(|s| s.layer == linked)
            .unwrap()
            .stage,
        TerrainRenderStage::Idle
    );
}

#[test]
fn cancelled_budget_foreign_and_obsolete_verifications_never_quarantine_current_pixels() {
    let (_directory, mut session, controller, _managed, linked, output) = setup();
    let original = render(&session, &controller, linked, output);
    let cancelled = control();
    cancelled.cancel();
    assert!(matches!(
        session
            .snapshot_terrain_sources(&linked.to_string())
            .unwrap()
            .verify(&cancelled),
        Err(SessionError::Terrain(TerrainReadError::Cancelled))
    ));
    assert!(matches!(
        session
            .snapshot_terrain_sources(&linked.to_string())
            .unwrap()
            .verify(&TerrainReadControl::new(1).unwrap()),
        Err(SessionError::Terrain(
            TerrainReadError::BudgetExceeded { .. }
        ))
    ));
    let completed_control = control();
    let completed = session
        .snapshot_terrain_sources(&linked.to_string())
        .unwrap()
        .verify(&completed_control)
        .unwrap();
    completed_control.cancel();
    assert!(matches!(
        session.finish_terrain_source_verification(completed),
        Err(SessionError::Terrain(TerrainReadError::Cancelled))
    ));
    let older = session
        .snapshot_terrain_sources(&linked.to_string())
        .unwrap()
        .verify(&control())
        .unwrap();
    let _newer = session
        .snapshot_terrain_sources(&linked.to_string())
        .unwrap();
    assert!(session.finish_terrain_source_verification(older).is_err());
    assert!(Arc::ptr_eq(
        controller.state.lock().unwrap().entries[&linked]
            .ready
            .as_ref()
            .unwrap(),
        &original
    ));
    let result = session
        .snapshot_terrain_sources(&linked.to_string())
        .unwrap()
        .verify(&control())
        .unwrap();
    assert!(
        Session::new("foreign")
            .finish_terrain_source_verification(result.clone())
            .is_err()
    );
    // Exact same IDs/document after replacement must still reject the old incarnation.
    let json = session.project_json().unwrap();
    session.load_project_json(&json).unwrap();
    assert!(session.finish_terrain_source_verification(result).is_err());
}

#[test]
fn completion_rechecks_input_identity_removal_and_close_without_mutating_history() {
    for change in ["processing", "remove", "close"] {
        let (_directory, mut session, _controller, _managed, linked, _output) = setup();
        let result = session
            .snapshot_terrain_sources(&linked.to_string())
            .unwrap()
            .verify(&control())
            .unwrap();
        match change {
            "processing" => {
                let LayerKind::Terrain { document } =
                    &mut session.project.layer_mut(linked).unwrap().kind
                else {
                    unreachable!()
                };
                document.processing.as_mut().unwrap().grid.origin[0] += 1.;
            }
            "remove" => session.remove_terrain_layer(&linked.to_string()).unwrap(),
            _ => session.close_terrain_authoring(),
        }
        let before = session.project_json().unwrap();
        assert!(session.finish_terrain_source_verification(result).is_err());
        assert_eq!(session.project_json().unwrap(), before);
    }
}

fn import_linked_paths(
    session: &mut Session,
    model: LayerId,
    paths: &[&std::path::Path],
) -> LayerId {
    let document = session.terrain_document(&model.to_string()).unwrap();
    let sources = paths
        .iter()
        .map(|path| {
            let mut request = TerrainSourceRequest::linked(path.to_str().unwrap());
            request.vertical_unit = Some(VerticalUnit::Metres);
            request
        })
        .collect();
    let prepared = session
        .snapshot_terrain_import(
            TerrainImportSpec {
                sources,
                ownership: crate::TerrainSourceOwnership::Linked,
                processing: TerrainGridRequest::Explicit {
                    grid: document.processing.unwrap().grid,
                },
                preprocessing: document.preprocessing.unwrap(),
                map_scale_denominator: 25_000.,
                pipeline: None,
                parent: None,
                index: None,
            },
            control(),
        )
        .unwrap()
        .prepare()
        .unwrap();
    Session::parse_id(
        &session
            .commit_terrain_import(prepared, "Shared-input check")
            .unwrap()
            .id,
    )
    .unwrap()
}

#[test]
fn failed_source_retires_all_exact_consumers_including_source_subsets_only() {
    let (directory, mut session, controller, managed, linked, output) = setup();
    let path = directory.path().join("controller-gesture.tif");
    let other = directory.path().join("independent.tif");
    fs::copy(&path, &other).unwrap();
    let independent = import_linked_paths(&mut session, linked, &[&other]);
    let combined = import_linked_paths(&mut session, linked, &[&path, &other]);
    // Imported source IDs/manifests differ; sharing is physical input identity,
    // not UUID equality or whole-document equality.
    assert_ne!(
        session
            .terrain_document(&linked.to_string())
            .unwrap()
            .sources[0]
            .id,
        session
            .terrain_document(&combined.to_string())
            .unwrap()
            .sources[0]
            .id
    );
    let good_managed = render(&session, &controller, managed, output);
    let good_independent = render(&session, &controller, independent, output);
    let _one = render(&session, &controller, linked, output);
    let _two = render(&session, &controller, combined, output);
    super::tests::record_synthetic_submission(&controller, &session.project, linked);
    super::tests::record_synthetic_submission(&controller, &session.project, combined);
    let before = session.project_json().unwrap();
    let generation = session.terrain_generation();
    let original = fs::read(&path).unwrap();
    let mut changed = original.clone();
    *changed.last_mut().unwrap() ^= 1;
    fs::write(&path, changed).unwrap();
    assert!(!verify(&mut session, combined).ready);
    no_image(&controller, linked, output);
    no_image(&controller, combined, output);
    for (id, expected) in [(managed, good_managed), (independent, good_independent)] {
        assert!(Arc::ptr_eq(
            controller.state.lock().unwrap().entries[&id]
                .ready
                .as_ref()
                .unwrap(),
            &expected
        ));
    }
    assert_eq!(session.project_json().unwrap(), before);
    assert_eq!(session.terrain_generation(), generation);
    fs::write(&path, original).unwrap();
    assert!(verify(&mut session, combined).ready);
    render(&session, &controller, combined, output);
    render(&session, &controller, linked, output);
}

#[test]
fn unqualified_pending_preparation_restarts_without_diagnosing_unrelated_input() {
    let (directory, mut session, controller, managed, linked, output) = setup();
    let _ready = render(&session, &controller, managed, output);
    let _selected = render(&session, &controller, linked, output);
    // Model an off-lock prepared result whose inventory has not been installed
    // yet. The old worker retains it and attempts a late cache/stage publication.
    let (snapshot, prepared, channel, generation) = {
        let mut state = controller.state.lock().unwrap();
        let entry = state.entries.get_mut(&managed).unwrap();
        let prepared = entry.snapshot.prepared.lock().unwrap().take().unwrap();
        entry.ready = None;
        entry.stage = TerrainRenderStage::Preparing;
        (
            entry.snapshot.clone(),
            prepared,
            entry.channel,
            entry.generation,
        )
    };
    fs::remove_file(directory.path().join("controller-gesture.tif")).unwrap();
    assert!(!verify(&mut session, linked).ready);
    {
        let state = controller.state.lock().unwrap();
        let entry = &state.entries[&managed];
        assert_eq!(entry.stage, TerrainRenderStage::Idle);
        assert!(entry.error.is_none());
        assert_ne!(entry.channel, channel);
    }
    *snapshot.prepared.lock().unwrap() = Some(prepared);
    controller.set_stage(managed, channel, generation, TerrainRenderStage::Ready);
    controller
        .synchronize(&session, TerrainQuality::Final)
        .unwrap();
    assert!(!Arc::ptr_eq(
        &snapshot.prepared,
        &controller.state.lock().unwrap().entries[&managed]
            .snapshot
            .prepared
    ));
    // This managed copy is healthy despite the now-missing original linked file.
    render(&session, &controller, managed, output);
}

#[test]
fn failed_existing_vrt_child_retires_direct_and_manifest_consumers() {
    let (directory, mut session, controller, managed, linked, output) = setup();
    let path = directory.path().join("controller-gesture.tif");
    let xml = r#"<VRTDataset rasterXSize="16" rasterYSize="16">
<SRS>EPSG:2056</SRS><GeoTransform>2600000,10,0,1200000,0,-10</GeoTransform>
<VRTRasterBand dataType="Float32" band="1"><SimpleSource><SourceFilename relativeToVRT="1">controller-gesture.tif</SourceFilename><SourceBand>1</SourceBand>
<SrcRect xOff="0" yOff="0" xSize="16" ySize="16"/><DstRect xOff="0" yOff="0" xSize="16" ySize="16"/></SimpleSource></VRTRasterBand></VRTDataset>"#;
    let first = directory.path().join("first.vrt");
    let second = directory.path().join("second.vrt");
    fs::write(&first, xml).unwrap();
    fs::write(&second, xml).unwrap();
    let first = import_linked_paths(&mut session, linked, &[&first]);
    let second = import_linked_paths(&mut session, linked, &[&second]);
    let independent = render(&session, &controller, managed, output);
    for id in [linked, first, second] {
        render(&session, &controller, id, output);
    }
    let before = session.project_json().unwrap();
    fs::remove_file(&path).unwrap();
    assert!(!verify(&mut session, first).ready);
    for id in [linked, first, second] {
        no_image(&controller, id, output);
    }
    assert!(Arc::ptr_eq(
        controller.state.lock().unwrap().entries[&managed]
            .ready
            .as_ref()
            .unwrap(),
        &independent
    ));
    assert_eq!(session.project_json().unwrap(), before);
}

#[test]
fn changed_nested_vrt_cannot_attribute_its_new_missing_child_to_a_healthy_recorded_child() {
    let (directory, mut session, controller, managed, linked, output) = setup();
    let vrt = |child: &str| {
        format!(
            r#"<VRTDataset rasterXSize="16" rasterYSize="16">
<SRS>EPSG:2056</SRS><GeoTransform>2600000,10,0,1200000,0,-10</GeoTransform>
<VRTRasterBand dataType="Float32" band="1"><SimpleSource><SourceFilename relativeToVRT="1">{child}</SourceFilename><SourceBand>1</SourceBand>
<SrcRect xOff="0" yOff="0" xSize="16" ySize="16"/><DstRect xOff="0" yOff="0" xSize="16" ySize="16"/></SimpleSource></VRTRasterBand></VRTDataset>"#
        )
    };
    let root = directory.path().join("root.vrt");
    let nested = directory.path().join("nested.vrt");
    fs::write(&root, vrt("nested.vrt")).unwrap();
    fs::write(&nested, vrt("controller-gesture.tif")).unwrap();
    let root_layer = import_linked_paths(&mut session, linked, &[&root]);
    let good_linked = render(&session, &controller, linked, output);
    let good_managed = render(&session, &controller, managed, output);
    render(&session, &controller, root_layer, output);
    {
        let state = controller.state.lock().unwrap();
        let prepared = state.entries[&root_layer].snapshot.prepared.lock().unwrap();
        let manifests = prepared.as_ref().unwrap().sources.manifests();
        assert!(manifests.iter().flat_map(|manifest| &manifest.members).any(|member| {
            member.key == "root/0/0"
                && matches!(&member.location, TerrainLocation::LinkedFile { path } if path.ends_with("controller-gesture.tif"))
        }));
    }
    let before = session.project_json().unwrap();
    let generation = session.terrain_generation();
    // The unchanged root descriptor still traverses key root/0/0, but the
    // changed nested descriptor now uses it for a different, missing input.
    fs::write(&nested, vrt("new-missing-child.tif")).unwrap();
    assert!(!verify(&mut session, root_layer).ready);
    no_image(&controller, root_layer, output);
    for (id, expected) in [(linked, good_linked), (managed, good_managed)] {
        let state = controller.state.lock().unwrap();
        assert!(Arc::ptr_eq(
            state.entries[&id].ready.as_ref().unwrap(),
            &expected
        ));
        assert_eq!(state.entries[&id].stage, TerrainRenderStage::Ready);
        assert!(state.entries[&id].error.is_none());
    }
    assert_eq!(session.project_json().unwrap(), before);
    assert_eq!(session.terrain_generation(), generation);
}

#[test]
fn projection_failure_retires_every_consumer_of_the_recorded_database() {
    let (_directory, session, controller, managed, linked, output) = setup();
    for id in [managed, linked] {
        render(&session, &controller, id, output);
    }
    let document = session.terrain_document(&linked.to_string()).unwrap();
    let operation = &document.sources[0]
        .preparation
        .as_ref()
        .unwrap()
        .horizontal_operation;
    let dependency = carto_data::terrain::TerrainInputIdentity::ProjectionResource {
        version: operation.proj_version.clone(),
        name: "proj.db".into(),
        sha256: operation.proj_db_sha256.clone(),
    };
    let before = session.project_json().unwrap();
    // The actual missing-resource attribution/ordering is exercised in the
    // private-PROJ subprocess test. This checks its controller publication seam.
    controller
        .verified_sources(
            &session.project,
            linked,
            Some("Required proj.db unavailable; restore the recorded installation".into()),
            Some(&dependency),
        )
        .unwrap();
    for id in [managed, linked] {
        no_image(&controller, id, output);
    }
    assert_eq!(session.project_json().unwrap(), before);
    let mut corrected = document;
    corrected.sources[0]
        .preparation
        .as_mut()
        .unwrap()
        .horizontal_operation
        .proj_db_sha256 = "0".repeat(64);
    assert!(!dependency_in_document(&corrected, &dependency));
}
