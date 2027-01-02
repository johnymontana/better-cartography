use super::*;
use carto_terrain::TerrainReadControl;
use std::{sync::mpsc, time::Duration};

fn scheduler() -> Arc<TerrainScheduler> {
    Arc::new(TerrainScheduler::new(Backend::Cpu, 8 << 20, 256 << 20, 8, 0).unwrap())
}
fn layer(name: &str) -> Layer {
    Layer::new(
        name,
        LayerKind::Terrain {
            document: TerrainDocument::from_legacy(
                carto_core::RasterSource::File {
                    path: "not-opened-in-controller-tests.tif".into(),
                    managed: None,
                },
                LegacyTerrainPipeline::default(),
            ),
        },
    )
}
fn setup(scheduler: Arc<TerrainScheduler>) -> (Session, Arc<TerrainSceneController>, LayerId) {
    let mut session = Session::new("controller");
    let layer = layer("terrain");
    let id = layer.id;
    session.project.layers.push(layer);
    let controller = TerrainSceneController::new(scheduler).unwrap();
    controller
        .synchronize(&session, TerrainQuality::Final)
        .unwrap();
    session.terrain_scene = Some(controller.clone());
    (session, controller, id)
}
fn channel(controller: &TerrainSceneController, id: LayerId) -> PreviewChannel {
    controller.state.lock().unwrap().entries[&id].channel
}
fn grid() -> TerrainOutputGrid {
    TerrainOutputGrid {
        width: 2,
        height: 2,
        origin: [0., 2.],
        step: [1.; 2],
        offset: [0, 0],
        dest: [0., 0., 2., 2.],
    }
}
fn bounded(f: impl FnOnce() + Send + 'static) {
    let (done, receiver) = mpsc::channel();
    std::thread::spawn(move || {
        f();
        let _ = done.send(());
    });
    receiver
        // Catches a deadlock, not slowness: a loaded Mac takes about 4 s for the
        // longest of these tests.
        .recv_timeout(Duration::from_secs(60))
        .expect("controller operation deadlocked");
}

#[test]
fn documents_share_budget_but_close_only_their_unique_channels() {
    bounded(|| {
        let scheduler = scheduler();
        let (_a, a, aid) = setup(scheduler.clone());
        let (_b, b, bid) = setup(scheduler.clone());
        assert_ne!(channel(&a, aid), channel(&b, bid));
        assert!(Arc::ptr_eq(&a.scheduler, &b.scheduler));
        let (started, running) = mpsc::channel();
        let (release, gate) = mpsc::channel();
        let first = scheduler
            .submit_preview_task::<(), _>(channel(&a, aid), 1, move |_, control| {
                let _lease = control.reserve_bytes(4096)?;
                started.send(()).unwrap();
                gate.recv().unwrap();
                control.check_cancelled()
            })
            .unwrap();
        running.recv().unwrap();
        let second = scheduler
            .submit_preview_task(channel(&b, bid), 1, |_, _| Ok(7u32))
            .unwrap();
        a.close();
        release.send(()).unwrap();
        assert!(matches!(first.wait(), Err(TerrainReadError::Cancelled)));
        assert_eq!(second.wait().unwrap().publish(|v| **v).unwrap(), 7);
        assert_eq!(scheduler.state().unwrap().preview_channels, 1);
        b.close();
        assert_eq!(scheduler.state().unwrap().preview_channels, 0);
    });
}

#[test]
fn late_admission_after_close_is_retired_and_does_not_leak_registry_entries() {
    bounded(|| {
        let scheduler = scheduler();
        for _ in 0..1030 {
            let (_session, controller, id) = setup(scheduler.clone());
            let old = channel(&controller, id);
            // Deterministic split at request's lock-release/admission boundary.
            controller.close();
            let handle = scheduler
                .submit_preview_task::<Rendered, _>(old, 1, |_, _| {
                    Err(invalid("obsolete synthetic job"))
                })
                .unwrap();
            controller.install_handle(id, old, 1, handle);
            assert_eq!(scheduler.state().unwrap().preview_channels, 0);
        }
    });
}

#[test]
fn delayed_hidden_channel_release_cannot_cancel_a_re_request() {
    bounded(|| {
        let scheduler = scheduler();
        let (_session, controller, id) = setup(scheduler.clone());
        let old = channel(&controller, id);
        controller
            .state
            .lock()
            .unwrap()
            .entries
            .get_mut(&id)
            .unwrap()
            .requested = Some(grid());
        controller.retain_visible(&HashSet::new());
        let new = channel(&controller, id);
        assert_ne!(old, new);
        let (started, running) = mpsc::channel();
        let (release, gate) = mpsc::channel();
        let handle = scheduler
            .submit_preview_task(new, 1, move |_, control| {
                started.send(()).unwrap();
                gate.recv().unwrap();
                control.check_cancelled()?;
                Ok(11u32)
            })
            .unwrap();
        running.recv().unwrap();
        // Equivalent to a hide retirement delayed past the new admission.
        scheduler.release_channel(old).unwrap();
        release.send(()).unwrap();
        assert_eq!(handle.wait().unwrap().publish(|v| **v).unwrap(), 11);
    });
}

#[test]
fn rejected_replacement_preparation_keeps_existing_entries_and_channels_atomic() {
    let scheduler = scheduler();
    let (mut session, controller, id) = setup(scheduler.clone());
    let before = channel(&controller, id);
    let control = scheduler.budget().control();
    let remaining = scheduler.budget().limit() - scheduler.budget().used_bytes();
    let _occupied = control.reserve_bytes(remaining - 1).unwrap();
    session.project.layers = vec![layer("replacement")];
    assert!(matches!(
        controller.synchronize(&session, TerrainQuality::Final),
        Err(TerrainReadError::BudgetExceeded { .. })
    ));
    let state = controller.state.lock().unwrap();
    assert_eq!(state.entries.len(), 1);
    assert_eq!(state.entries[&id].channel, before);
}

#[test]
fn command_still_commits_and_withdraws_preview_when_metadata_budget_is_exhausted() {
    let scheduler = scheduler();
    let (mut session, controller, id) = setup(scheduler.clone());
    let control = scheduler.budget().control();
    let remaining = scheduler.budget().limit() - scheduler.budget().used_bytes();
    let occupied = control.reserve_bytes(remaining).unwrap();
    session
        .set_layer_visibility(&id.to_string(), false)
        .unwrap();
    assert!(!session.project.layer(id).unwrap().visible);
    assert!(session.can_undo());
    assert!(controller.state.lock().unwrap().entries[&id].stale_model);
    drop(occupied);
    session.undo().unwrap();
    assert!(session.project.layer(id).unwrap().visible);
}

#[test]
fn data_epoch_does_not_invalidate_an_unmasked_document() {
    let scheduler = scheduler();
    let (mut session, controller, id) = setup(scheduler);
    let before = channel(&controller, id);
    session.invalidate_data();
    let state = controller.state.lock().unwrap();
    assert_eq!(state.entries[&id].channel, before);
    assert!(!state.entries[&id].stale_model);
}

#[test]
fn rotation_is_an_explicit_capture_diagnostic_not_a_north_up_image() {
    let (mut session, controller, id) = setup(scheduler());
    session.project.view.rotation_deg = 20.;
    session.terrain_model_changed();
    controller
        .synchronize(&session, TerrainQuality::Final)
        .unwrap();
    let state = controller.state.lock().unwrap();
    let error = state.entries[&id].snapshot.capture_error.as_ref().unwrap();
    assert!(error.contains("zero view rotation"));
    assert!(error.contains("#171"));
}

fn rendered(quality: TerrainQuality, control: &TerrainReadControl) -> Rendered {
    Rendered {
        mask_identity: [0; 32],
        display_identity: [0; 32],
        quality,
        image: ImageItem {
            width: 2,
            height: 2,
            rgba: carto_core::display_list::ImagePixels::with_terrain_owner(
                vec![255u8; 16],
                Arc::new(()),
                quality,
            ),
            dest: grid().dest.map(|v| v as f32),
        },
        grid: grid(),
        stats: warp::empty_stats(control).unwrap(),
    }
}
pub(super) fn publish_synthetic(
    controller: &TerrainSceneController,
    id: LayerId,
    quality: TerrainQuality,
) {
    let current_channel = channel(controller, id);
    let generation = controller.state.lock().unwrap().entries[&id].generation + 1;
    let delivery = controller
        .scheduler
        .submit_preview_task(current_channel, generation, move |_, control| {
            Ok(rendered(quality, control))
        })
        .unwrap()
        .wait()
        .unwrap();
    delivery
        .publish(|value| {
            let mut state = controller.state.lock().unwrap();
            let entry = state.entries.get_mut(&id).unwrap();
            entry.ready = Some(value);
            entry.requested = Some(grid());
            entry.generation = generation;
            entry.stage = TerrainRenderStage::Ready;
        })
        .unwrap();
}

pub(super) fn record_synthetic_submission(
    controller: &TerrainSceneController,
    project: &Project,
    id: LayerId,
) {
    let image = controller.state.lock().unwrap().entries[&id]
        .ready
        .as_ref()
        .unwrap()
        .image
        .clone();
    let mut list = DisplayList::default();
    list.root.push(Item::Group(Group {
        id: Some(id.to_string()),
        items: vec![Item::Image(image)],
        ..Group::default()
    }));
    controller.record_submitted(project, &list);
}

#[test]
fn delayed_quality_changes_keep_the_compatible_image_without_satisfying_new_quality() {
    bounded(|| {
        let scheduler = scheduler();
        let (session, controller, id) = setup(scheduler.clone());
        for (before, after) in [
            (TerrainQuality::Preview, TerrainQuality::Final),
            (TerrainQuality::Final, TerrainQuality::Preview),
        ] {
            controller.synchronize(&session, before).unwrap();
            publish_synthetic(&controller, id, before);
            record_synthetic_submission(&controller, &session.project, id);
            let compatibility = controller.compatibility();
            let old_channel = channel(&controller, id);
            controller.synchronize(&session, after).unwrap();
            assert_eq!(controller.compatibility(), compatibility);
            assert_ne!(channel(&controller, id), old_channel);
            let (started, running) = mpsc::channel();
            let (release, gate) = mpsc::channel();
            let blocker = scheduler
                .submit_preview_task(PreviewChannel::unique().unwrap(), 1, move |_, _| {
                    started.send(()).unwrap();
                    gate.recv().unwrap();
                    Ok(())
                })
                .unwrap();
            running.recv().unwrap();
            // A real request is queued behind the gate. The intentionally
            // unresolved source is never read in this publication-only test.
            let response = controller.request(
                &session.project,
                session.project.layer(id).unwrap(),
                grid(),
                None,
            );
            assert!(response.pending);
            assert!(response.image.is_some());
            let status = &controller.statuses()[0];
            assert_eq!(status.quality, after);
            assert_eq!(status.displayed_quality, Some(before));
            assert!(status.compatible_fallback);
            assert_ne!(status.stage, TerrainRenderStage::Ready);
            controller.retain_visible(&HashSet::new());
            release.send(()).unwrap();
            blocker.wait().unwrap();
        }
    });
}

#[test]
fn same_view_retries_transient_queue_pressure_only_after_capacity_wakeup() {
    bounded(|| {
        let scheduler =
            Arc::new(TerrainScheduler::new(Backend::Cpu, 8 << 20, 256 << 20, 1, 0).unwrap());
        let (session, controller, id) = setup(scheduler.clone());
        let (started, running) = mpsc::channel();
        let (release, gate) = mpsc::channel();
        let blocker = scheduler
            .submit_preview_task(PreviewChannel::unique().unwrap(), 1, move |_, _| {
                started.send(()).unwrap();
                gate.recv().unwrap();
                Ok(())
            })
            .unwrap();
        running.recv().unwrap();
        let queued = scheduler
            .submit_preview_task(PreviewChannel::unique().unwrap(), 1, |_, _| Ok(()))
            .unwrap();
        let (wakeup, woke) = mpsc::channel();
        controller.set_observer(Some(Arc::new(move || {
            let _ = wakeup.send(());
        })));
        let layer = session.project.layer(id).unwrap();
        controller.request(&session.project, layer, grid(), None);
        let status = controller.statuses().remove(0);
        assert_eq!(status.stage, TerrainRenderStage::WaitingForCapacity);
        for _ in 0..3 {
            controller.request(&session.project, layer, grid(), None);
        }
        assert_eq!(controller.statuses()[0].generation, status.generation);
        assert!(
            woke.try_recv().is_err(),
            "a refused request must not spin redraws"
        );
        release.send(()).unwrap();
        woke.recv_timeout(Duration::from_secs(2)).unwrap();
        blocker.wait().unwrap();
        queued.wait().unwrap();
        controller.request(&session.project, layer, grid(), None);
        assert!(controller.statuses()[0].generation > status.generation);
        assert_ne!(
            controller.statuses()[0].stage,
            TerrainRenderStage::WaitingForCapacity
        );
    });
}

#[test]
fn panicking_reentrant_observer_does_not_poison_controller_or_mask_cache() {
    bounded(|| {
        let (session, controller, id) = setup(scheduler());
        let weak = Arc::downgrade(&controller);
        controller.set_observer(Some(Arc::new(move || {
            let controller = weak.upgrade().unwrap();
            let snapshot = controller.state.lock().unwrap().entries[&id]
                .snapshot
                .clone();
            assert!(snapshot.masks.try_lock().is_ok());
            panic!("test observer failure");
        })));
        controller.set_stage(
            id,
            channel(&controller, id),
            0,
            TerrainRenderStage::Executing,
        );
        controller
            .synchronize(&session, TerrainQuality::Preview)
            .unwrap();
        assert!(
            controller.state.lock().unwrap().entries[&id]
                .snapshot
                .masks
                .lock()
                .is_ok()
        );
    });
}

/// Gate a real admitted job immediately after its initial cancellation check.
/// Mutators below must retire it without synchronize/request/another draw. The
/// delayed stage call models a worker already past that check when UI edits land.
struct DelayedStageJob {
    release: Option<mpsc::Sender<()>>,
    finished: mpsc::Receiver<bool>,
    control: TerrainReadControl,
}
impl DelayedStageJob {
    fn finish(mut self) {
        self.release.take().unwrap().send(()).unwrap();
        assert!(
            self.finished.recv_timeout(Duration::from_secs(2)).unwrap(),
            "the admitted task must observe cancellation after the command"
        );
    }
}
impl Drop for DelayedStageJob {
    fn drop(&mut self) {
        // Do not strand a worker if an assertion fails before finish().
        if let Some(release) = self.release.take() {
            let _ = release.send(());
        }
    }
}
fn delayed_stage_job(controller: &Arc<TerrainSceneController>, id: LayerId) -> DelayedStageJob {
    publish_synthetic(controller, id, TerrainQuality::Final);
    let (channel, generation) = {
        let mut state = controller.state.lock().unwrap();
        let entry = state.entries.get_mut(&id).unwrap();
        entry.generation += 1;
        entry.stage = TerrainRenderStage::Executing;
        (entry.channel, entry.generation)
    };
    let (started, running) = mpsc::channel();
    let (release, gate) = mpsc::channel();
    let (finished, completed) = mpsc::channel();
    let weak = Arc::downgrade(controller);
    let handle = controller
        .scheduler
        .submit_preview_task(channel, generation, move |_, control| {
            control.check_cancelled()?;
            started.send(control.clone()).unwrap();
            gate.recv().unwrap();
            if let Some(controller) = weak.upgrade() {
                controller.set_stage(id, channel, generation, TerrainRenderStage::Executing);
            }
            let check = control.check_cancelled();
            finished.send(check.is_err()).unwrap();
            check?;
            Ok(rendered(TerrainQuality::Final, control))
        })
        .unwrap();
    let control = running.recv_timeout(Duration::from_secs(2)).unwrap();
    controller.install_handle(id, channel, generation, handle);
    DelayedStageJob {
        release: Some(release),
        finished: completed,
        control,
    }
}
fn assert_retired_without_draw(controller: &TerrainSceneController, id: LayerId) {
    let state = controller.state.lock().unwrap();
    let entry = &state.entries[&id];
    assert!(entry.stale_model);
    assert!(entry.handle.is_none());
    assert!(
        entry.ready.is_none(),
        "incompatible last-good image must be withdrawn"
    );
    assert!(entry.requested.is_none());
    assert_eq!(entry.stage, TerrainRenderStage::Idle);
    drop(state);
    let status = controller
        .statuses()
        .into_iter()
        .find(|s| s.layer == id)
        .unwrap();
    assert_eq!(status.stage, TerrainRenderStage::Idle);
    assert!(status.displayed_quality.is_none());
    assert!(!status.compatible_fallback);
}
pub(super) fn authorable_setup() -> (
    tempfile::TempDir,
    Session,
    Arc<TerrainSceneController>,
    LayerId,
) {
    use crate::terrain::{TerrainGridRequest, TerrainImportSpec, TerrainSourceRequest};
    use gdal::{DriverManager, raster::Buffer, spatial_ref::SpatialRef};
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("controller-gesture.tif");
    let mut dataset = DriverManager::get_driver_by_name("GTiff")
        .unwrap()
        .create_with_band_type::<f32, _>(&path, 16, 16, 1)
        .unwrap();
    dataset
        .set_spatial_ref(&SpatialRef::from_epsg(2056).unwrap())
        .unwrap();
    dataset
        .set_geo_transform(&[2_600_000., 10., 0., 1_200_000., 0., -10.])
        .unwrap();
    dataset
        .rasterband(1)
        .unwrap()
        .write(
            (0, 0),
            (16, 16),
            &mut Buffer::new((16, 16), (0..256).map(|i| i as f32).collect()),
        )
        .unwrap();
    dataset.close().unwrap();
    let mut source = TerrainSourceRequest::linked(path.to_str().unwrap());
    source.vertical_unit = Some(VerticalUnit::Metres);
    let mut session = Session::new("gesture controller");
    let prepared = session
        .snapshot_terrain_import(
            TerrainImportSpec {
                sources: vec![source],
                ownership: crate::TerrainSourceOwnership::ManagedCopy,
                processing: TerrainGridRequest::SourceExtent {
                    crs: Crs::Epsg { code: 2056 },
                    resolution_m: 10.,
                },
                preprocessing: crate::terrain::initial_preprocessing(),
                map_scale_denominator: 25_000.,
                pipeline: None,
                parent: None,
                index: None,
            },
            TerrainReadControl::new(32 << 20).unwrap(),
        )
        .unwrap()
        .prepare()
        .unwrap();
    let id = Session::parse_id(
        &session
            .commit_terrain_import(prepared, "Relief")
            .unwrap()
            .id,
    )
    .unwrap();
    let controller = TerrainSceneController::new(scheduler()).unwrap();
    controller
        .synchronize(&session, TerrainQuality::Final)
        .unwrap();
    session.terrain_scene = Some(controller.clone());
    (directory, session, controller, id)
}

#[test]
fn late_worker_stage_cannot_resurrect_hidden_work_without_a_redraw() {
    bounded(|| {
        let (mut session, controller, id) = setup(scheduler());
        let job = delayed_stage_job(&controller, id);
        session
            .set_layer_visibility(&id.to_string(), false)
            .unwrap();
        assert_eq!(
            job.control.check_cancelled(),
            Err(TerrainReadError::Cancelled)
        );
        assert_retired_without_draw(&controller, id);
        job.finish();
        // In particular, late Executing must not leave wait() asleep forever.
        assert_retired_without_draw(&controller, id);
        controller.wait();
    });
}

#[test]
fn replacing_an_active_gesture_retires_its_pixels_before_any_new_preview_or_draw() {
    bounded(|| {
        let (_directory, mut session, controller, id) = authorable_setup();
        let original = session.terrain_document(&id.to_string()).unwrap();
        let first = session.begin_terrain_edit(&id.to_string()).unwrap();
        session
            .preview_terrain_settings(
                first,
                crate::terrain::TerrainSettings {
                    map_scale_denominator: 50_000.,
                },
            )
            .unwrap();
        controller
            .synchronize(&session, TerrainQuality::Final)
            .unwrap();
        let job = delayed_stage_job(&controller, id);
        let second = session.begin_terrain_edit(&id.to_string()).unwrap();
        assert_eq!(session.terrain_preview(second).unwrap(), original);
        assert!(session.terrain_preview(first).is_err());
        assert_eq!(
            job.control.check_cancelled(),
            Err(TerrainReadError::Cancelled)
        );
        assert_retired_without_draw(&controller, id);
        job.finish();
        assert_retired_without_draw(&controller, id);
        assert_eq!(session.terrain_document(&id.to_string()).unwrap(), original);
    });
}

#[test]
fn locking_layer_or_ancestor_revokes_its_gesture_and_pending_pixels_without_draw() {
    bounded(|| {
        for lock_parent in [false, true] {
            let (_directory, mut session, controller, id) = authorable_setup();
            let group = session.group_layers(&[id.to_string()], "parent").unwrap();
            let original = session.terrain_document(&id.to_string()).unwrap();
            let token = session.begin_terrain_edit(&id.to_string()).unwrap();
            session
                .preview_terrain_settings(
                    token,
                    crate::terrain::TerrainSettings {
                        map_scale_denominator: 50_000.,
                    },
                )
                .unwrap();
            controller
                .synchronize(&session, TerrainQuality::Final)
                .unwrap();
            let job = delayed_stage_job(&controller, id);
            let target = if lock_parent {
                group.id
            } else {
                id.to_string()
            };
            session.set_layer_locked(&target, true).unwrap();
            assert!(session.terrain_preview(token).is_err());
            assert_eq!(session.terrain_render_document(id, &original), &original);
            assert_eq!(
                job.control.check_cancelled(),
                Err(TerrainReadError::Cancelled)
            );
            assert_retired_without_draw(&controller, id);
            job.finish();
            assert_retired_without_draw(&controller, id);
            session.set_layer_locked(&target, false).unwrap();
            assert!(
                session.commit_terrain_edit(token).is_err(),
                "unlock must not revive an abandoned draft"
            );
            assert_eq!(session.terrain_document(&id.to_string()).unwrap(), original);
        }
    });
}

#[test]
fn layer_and_ancestor_scale_range_edits_retire_pending_windows_without_draw() {
    bounded(|| {
        for change_parent in [false, true] {
            let (mut session, controller, id) = setup(scheduler());
            let group = session.group_layers(&[id.to_string()], "parent").unwrap();
            controller
                .synchronize(&session, TerrainQuality::Final)
                .unwrap();
            let job = delayed_stage_job(&controller, id);
            let target = if change_parent {
                group.id
            } else {
                id.to_string()
            };
            session
                .set_layer_scale_range(&target, Some(1.0e15), None)
                .unwrap();
            assert_eq!(
                job.control.check_cancelled(),
                Err(TerrainReadError::Cancelled)
            );
            assert_retired_without_draw(&controller, id);
            job.finish();
            assert_retired_without_draw(&controller, id);
        }
    });
}

#[test]
fn ordinary_model_commands_cancel_obsolete_work_at_the_command_boundary() {
    bounded(|| {
        for action in [
            "hide_parent",
            "remove_layer",
            "remove_parent",
            "move_to_hidden_parent",
            "crs",
            "rotation",
        ] {
            // A successful CRS command now fits the stored terrain grid. Use
            // an authored fixture here; an unresolved legacy layer must refuse
            // that command and is covered by bounds_tests instead.
            let (_directory, mut session, controller, id) = authorable_setup();
            let group = session.group_layers(&[id.to_string()], "parent").unwrap();
            let destination =
                Layer::new("hidden destination", LayerKind::Group { children: vec![] });
            let destination_id = destination.id;
            session.project.layers.push(destination);
            session
                .set_layer_visibility(&destination_id.to_string(), false)
                .unwrap();
            controller
                .synchronize(&session, TerrainQuality::Final)
                .unwrap();
            let job = delayed_stage_job(&controller, id);
            match action {
                "hide_parent" => session.set_layer_visibility(&group.id, false).unwrap(),
                "remove_layer" => session.remove_layer(&id.to_string()).unwrap(),
                "remove_parent" => session.remove_layer(&group.id).unwrap(),
                "move_to_hidden_parent" => {
                    session
                        .move_layer(&id.to_string(), Some(&destination_id.to_string()), 0)
                        .unwrap();
                }
                "crs" => {
                    session.set_crs("EPSG:4326").unwrap();
                }
                "rotation" => {
                    // Rotation has no public setter yet (#171). Exercise the
                    // common model boundary used when a future command sets it.
                    session.project.view.rotation_deg = 15.;
                    session.terrain_model_changed();
                }
                _ => unreachable!(),
            }
            assert_eq!(
                job.control.check_cancelled(),
                Err(TerrainReadError::Cancelled),
                "{action}"
            );
            assert_retired_without_draw(&controller, id);
            job.finish();
            assert_retired_without_draw(&controller, id);
        }
    });
}

#[test]
fn accepted_pipeline_and_scale_commands_retire_effective_images_without_draw() {
    bounded(|| {
        for change_scale in [false, true] {
            let (_directory, mut session, controller, id) = authorable_setup();
            let job = delayed_stage_job(&controller, id);
            if change_scale {
                session
                    .set_terrain_settings(
                        &id.to_string(),
                        crate::terrain::TerrainSettings {
                            map_scale_denominator: 50_000.,
                        },
                    )
                    .unwrap();
            } else {
                let mut pipeline = session.terrain_document(&id.to_string()).unwrap().pipeline;
                let TerrainOperation::Classic { azimuth_deg, .. } =
                    &mut pipeline.nodes[0].operation
                else {
                    panic!("initial import must use its versioned Classic recipe");
                };
                *azimuth_deg = 135.;
                session
                    .set_terrain_pipeline(&id.to_string(), pipeline)
                    .unwrap();
            }
            assert_eq!(
                job.control.check_cancelled(),
                Err(TerrainReadError::Cancelled)
            );
            assert_retired_without_draw(&controller, id);
            job.finish();
            assert_retired_without_draw(&controller, id);
        }
    });
}

#[test]
fn retained_image_pan_preserves_world_placement_with_offset_destination_and_culls_edges() {
    let (_session, controller, id) = setup(scheduler());
    publish_synthetic(&controller, id, TerrainQuality::Final);
    let mut state = controller.state.lock().unwrap();
    let entry = state.entries.get_mut(&id).unwrap();
    entry.stage = TerrainRenderStage::Executing;
    let requested = TerrainOutputGrid {
        width: 2,
        height: 2,
        origin: [-1., 3.],
        step: [1.; 2],
        offset: [0, 0],
        dest: [10., 20., 4., 4.],
    };
    // A one-world-unit pan moves the retained 2x2 world image two screen
    // points in each axis. Destination stores width/height, not max edges.
    let response = reply(entry, requested);
    assert!(response.pending);
    let image = response.image.unwrap();
    assert_eq!(image.dest, [12., 22., 4., 4.]);
    assert_eq!(image.width, 2);
    assert_eq!(image.height, 2);
    assert_eq!(&*image.rgba, &[255u8; 16]);

    // Sharing only an edge has zero overlap. Test all four sides so a
    // nonzero screen origin cannot accidentally be used as a width/height.
    for origin in [[-2., 2.], [2., 2.], [0., 4.], [0., 0.]] {
        let outside = reply(
            entry,
            TerrainOutputGrid {
                origin,
                ..requested
            },
        );
        assert!(outside.pending);
        assert!(outside.image.is_none(), "offscreen origin {origin:?}");
    }
    // A narrow genuine overlap must still retain the correctly placed image.
    let overlap = reply(
        entry,
        TerrainOutputGrid {
            origin: [-1.75, 2.],
            ..requested
        },
    );
    assert_eq!(overlap.image.unwrap().dest, [13.5, 20., 4., 4.]);
}

#[test]
fn an_old_scene_cannot_readmit_work_after_current_lineage_was_synchronized() {
    let (mut session, controller, id) = setup(scheduler());
    let parent = session.group_layers(&[id.to_string()], "parent").unwrap();
    controller
        .synchronize(&session, TerrainQuality::Final)
        .unwrap();
    let old_project = session.project.clone();
    session.set_layer_visibility(&parent.id, false).unwrap();
    controller
        .synchronize(&session, TerrainQuality::Final)
        .unwrap();
    let generation = controller.statuses()[0].generation;
    let response = controller.request(&old_project, old_project.layer(id).unwrap(), grid(), None);
    assert!(!response.pending);
    assert!(response.image.is_none());
    assert_eq!(controller.statuses()[0].generation, generation);
    assert_eq!(controller.statuses()[0].stage, TerrainRenderStage::Idle);
    assert!(
        controller.state.lock().unwrap().entries[&id]
            .handle
            .is_none()
    );
}

// These source/provider integration cases use an explicit admission budget and
// a longer deadlock watchdog than the synthetic controller-only tests. They do
// not assert a performance threshold or depend on a sleep to order mutations.
fn bounded_native(f: impl FnOnce() + Send + 'static) {
    let (done, receiver) = mpsc::channel();
    std::thread::spawn(move || {
        f();
        let _ = done.send(());
    });
    receiver
        .recv_timeout(Duration::from_secs(30))
        .expect("native controller operation deadlocked");
}

fn masked_setup() -> (
    tempfile::TempDir,
    Session,
    Arc<TerrainSceneController>,
    LayerId,
    TerrainOutputGrid,
) {
    use carto_core::{VectorSource, VectorStyle};
    let (directory, mut session, _old_controller, id) = authorable_setup();
    session.project.crs = Crs::Epsg { code: 2056 };
    let database = carto_data::Database::open_in_memory().unwrap();
    // Geometry updates may replace DuckDB physical rows. Keep feature IDs
    // explicit so restoring geometry/filter content truly restores every
    // fingerprint input, rather than expecting a new pseudo-rowid to match.
    database.execute_batch("CREATE TABLE lakes(rowid BIGINT PRIMARY KEY, keep BOOLEAN, geom GEOMETRY('EPSG:2056')); INSERT INTO lakes VALUES(1,true, ST_GeomFromText('POLYGON((2600040 1199920,2600080 1199920,2600080 1199960,2600040 1199960,2600040 1199920))')); CREATE TABLE other(value INTEGER); INSERT INTO other VALUES(1);").unwrap();
    session.data.set(database.try_clone().unwrap());
    session.db = Some(database);
    let vector = Layer::new(
        "lakes",
        LayerKind::Vector {
            source: VectorSource::Table {
                table: "lakes".into(),
                geometry_column: "geom".into(),
                crs: Crs::Epsg { code: 2056 },
                derived: None,
            },
            style: VectorStyle::default(),
            label_overrides: Default::default(),
        },
    );
    let vector_id = vector.id;
    session.project.layers.push(vector);
    let mut pipeline = session.terrain_document(&id.to_string()).unwrap().pipeline;
    let shade = pipeline.nodes[0].id;
    let color = pipeline.nodes[1].id;
    let mask = TerrainNodeId::new();
    let flatten = TerrainNodeId::new();
    pipeline.nodes.push(TerrainNode {
        id: mask,
        enabled: true,
        bypass: None,
        operation: TerrainOperation::VectorMaskV1 {
            layer: vector_id,
            filter: Some("keep".into()),
        },
    });
    pipeline.nodes.push(TerrainNode {
        id: flatten,
        enabled: true,
        bypass: None,
        operation: TerrainOperation::FlattenShadeV1 {
            shade: TerrainInput::Node { id: shade },
            mask: TerrainInput::Node { id: mask },
        },
    });
    pipeline
        .nodes
        .iter_mut()
        .find(|node| node.id == color)
        .unwrap()
        .operation = TerrainOperation::ShadeToColorV1 {
        shade: TerrainInput::Node { id: flatten },
    };
    session
        .set_terrain_pipeline(&id.to_string(), pipeline)
        .unwrap();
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
    (directory, session, controller, id, output)
}

fn database_factory(session: &Session) -> TerrainDatabaseFactory {
    let db = session.db.as_ref().unwrap();
    let version = TerrainDatabaseVersion {
        database_id: db.id(),
        revision: session.data_revision,
    };
    let retained = Mutex::new(db.try_clone().unwrap());
    TerrainDatabaseFactory::new(
        Some(version),
        Arc::new(move || Ok(retained.lock().unwrap().try_clone()?)),
    )
}
fn render_ready(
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
        Some(database_factory(session)),
    );
    controller.wait();
    controller.collect();
    let state = controller.state.lock().unwrap();
    let entry = &state.entries[&id];
    assert_eq!(entry.stage, TerrainRenderStage::Ready, "{:?}", entry.error);
    assert!(!entry.stale_dependencies);
    entry.ready.as_ref().unwrap().clone()
}
fn mutate_data(session: &mut Session, sql: &str) {
    session.db.as_ref().unwrap().execute_batch(sql).unwrap();
    // The direct SQL keeps the fixture focused. This is the same boundary all
    // accepted Session data commands and data Undo/Redo call after mutation.
    session.invalidate_data();
}
fn assert_quarantined(controller: &TerrainSceneController, id: LayerId, output: TerrainOutputGrid) {
    let state = controller.state.lock().unwrap();
    let entry = &state.entries[&id];
    assert!(entry.stale_model);
    assert!(entry.stale_dependencies);
    assert!(
        entry.ready.is_some(),
        "retain bytes privately pending proof"
    );
    assert!(entry.handle.is_none());
    assert!(
        reply(entry, output).image.is_none(),
        "unverified image cannot escape"
    );
    drop(state);
    let status = controller
        .statuses()
        .into_iter()
        .find(|s| s.layer == id)
        .unwrap();
    assert!(status.displayed_quality.is_none());
    assert!(status.statistics.is_none());
    assert!(!status.compatible_fallback);
}

#[test]
fn unrelated_data_epoch_quarantines_then_reuses_exact_verified_pixels_and_mask_identity() {
    bounded_native(|| {
        let (_directory, mut session, controller, id, output) = masked_setup();
        let first = render_ready(&session, &controller, id, output);
        assert!(first.image.rgba.chunks_exact(4).any(|p| p[3] != 0));
        assert!(
            first
                .image
                .rgba
                .chunks_exact(4)
                .any(|p| p[3] != 0 && p[0] != 255)
        );
        mutate_data(&mut session, "UPDATE other SET value=2");
        // No draw/synchronize has happened since this mutation.
        assert_quarantined(&controller, id, output);
        let revalidated = render_ready(&session, &controller, id, output);
        assert_eq!(revalidated.mask_identity, first.mask_identity);
        assert_eq!(revalidated.display_identity, first.display_identity);
        assert_eq!(revalidated.image.rgba.as_ptr(), first.image.rgba.as_ptr());
        assert_eq!(revalidated.image.rgba, first.image.rgba);

        mutate_data(
            &mut session,
            "UPDATE lakes SET geom=ST_GeomFromText('POLYGON((2600100 1199920,2600140 1199920,2600140 1199960,2600100 1199960,2600100 1199920))')",
        );
        assert_quarantined(&controller, id, output);
        let moved = render_ready(&session, &controller, id, output);
        assert_ne!(moved.mask_identity, first.mask_identity);
        assert_ne!(moved.image.rgba.as_ptr(), first.image.rgba.as_ptr());
        assert_ne!(moved.image.rgba, first.image.rgba);

        mutate_data(&mut session, "UPDATE lakes SET keep=false");
        let filtered = render_ready(&session, &controller, id, output);
        assert_ne!(filtered.mask_identity, moved.mask_identity);
        assert_ne!(filtered.image.rgba, moved.image.rgba);

        // Restoring selected content restores its semantic identity naturally;
        // no global epoch number becomes a permanent mask cache key.
        mutate_data(
            &mut session,
            "UPDATE lakes SET keep=true,geom=ST_GeomFromText('POLYGON((2600040 1199920,2600080 1199920,2600080 1199960,2600040 1199960,2600040 1199920))')",
        );
        let feature_id: i64 = session
            .db
            .as_ref()
            .unwrap()
            .conn()
            .query_row("SELECT rowid FROM lakes", [], |row| row.get(0))
            .unwrap();
        assert_eq!(
            feature_id, 1,
            "restoration must retain the original feature ID"
        );
        let restored = render_ready(&session, &controller, id, output);
        assert_eq!(restored.mask_identity, first.mask_identity);
        assert_eq!(restored.image.rgba, first.image.rgba);
    });
}

#[test]
fn a_second_epoch_during_revalidation_cannot_publish_the_old_request() {
    bounded_native(|| {
        let (_directory, mut session, controller, id, output) = masked_setup();
        let first = render_ready(&session, &controller, id, output);
        mutate_data(&mut session, "UPDATE other SET value=2");
        controller
            .synchronize(&session, TerrainQuality::Final)
            .unwrap();
        let original_factory = database_factory(&session);
        let (entered, started) = mpsc::channel();
        let (release, gate) = mpsc::channel();
        let gate = Mutex::new(gate);
        let factory = TerrainDatabaseFactory::new(
            original_factory.version,
            Arc::new(move || {
                entered.send(()).unwrap();
                gate.lock().unwrap().recv().unwrap();
                original_factory.open()
            }),
        );
        controller.request(
            &session.project,
            session.project.layer(id).unwrap(),
            output,
            Some(factory),
        );
        started.recv_timeout(Duration::from_secs(5)).unwrap();
        let generation = controller.statuses()[0].generation;
        mutate_data(&mut session, "UPDATE lakes SET keep=false");
        assert_quarantined(&controller, id, output);
        release.send(()).unwrap();
        // The scheduler is one serial worker. This marker establishes that all
        // old worker callbacks have returned, without a timing sleep/redraw.
        controller
            .scheduler
            .submit_preview_task(PreviewChannel::unique().unwrap(), 1, |_, _| Ok(()))
            .unwrap()
            .wait()
            .unwrap();
        controller.collect();
        assert_quarantined(&controller, id, output);
        assert_eq!(controller.statuses()[0].generation, generation);
        assert_eq!(controller.statuses()[0].stage, TerrainRenderStage::Idle);
        let current = render_ready(&session, &controller, id, output);
        assert_ne!(current.mask_identity, first.mask_identity);
        assert_ne!(current.image.rgba, first.image.rgba);
    });
}

#[test]
fn editor_cancel_survives_redraw_and_retry_rejects_old_channel_identity() {
    bounded(|| {
        let (mut session, controller, id) = setup(scheduler());
        let first = controller.statuses()[0].request_id.clone();
        assert!(
            session
                .cancel_terrain_render(&id.to_string(), &first)
                .unwrap()
        );
        let cancelled = controller.statuses()[0].clone();
        assert_eq!(cancelled.stage, TerrainRenderStage::Cancelled);
        assert_ne!(cancelled.request_id, first);
        let layer = session.project.layer(id).unwrap();
        for _ in 0..4 {
            let reply = controller.request(&session.project, layer, grid(), None);
            assert!(!reply.pending);
        }
        assert_eq!(controller.statuses()[0].request_id, cancelled.request_id);
        assert!(
            session
                .retry_terrain_render(&id.to_string(), &first)
                .is_err()
        );
        assert!(
            session
                .retry_terrain_render(&id.to_string(), &cancelled.request_id)
                .unwrap()
        );
        let resumed = controller.statuses()[0].clone();
        assert_eq!(resumed.stage, TerrainRenderStage::Idle);
        assert_ne!(resumed.request_id, cancelled.request_id);
        assert!(
            session
                .cancel_terrain_render(&id.to_string(), &cancelled.request_id)
                .is_err()
        );
        assert!(!session.can_undo());
    });
}
#[test]
fn editor_cancel_retires_worker_and_late_delivery_without_touching_other_document() {
    bounded(|| {
        let scheduler = scheduler();
        let (mut session, controller, id) = setup(scheduler.clone());
        let (_other, other, other_id) = setup(scheduler.clone());
        let before_other = other.statuses()[0].request_id.clone();
        let old_channel = channel(&controller, id);
        let (started, start) = mpsc::channel();
        let (done, finished) = mpsc::channel();
        let task = scheduler
            .submit_preview_task::<(), _>(old_channel, 1, move |_, control| {
                started.send(()).unwrap();
                while control.check_cancelled().is_ok() {
                    std::thread::sleep(Duration::from_millis(1));
                }
                done.send(()).unwrap();
                Err(TerrainReadError::Cancelled)
            })
            .unwrap();
        start.recv_timeout(Duration::from_secs(2)).unwrap();
        let token = controller.statuses()[0].request_id.clone();
        session
            .cancel_terrain_render(&id.to_string(), &token)
            .unwrap();
        finished.recv_timeout(Duration::from_secs(2)).unwrap();
        drop(task);
        controller.finish_error(id, old_channel, 1, invalid("late failure"));
        assert_eq!(
            controller.statuses()[0].stage,
            TerrainRenderStage::Cancelled
        );
        assert!(controller.statuses()[0].diagnostic.is_none());
        assert_eq!(other.statuses()[0].layer, other_id);
        assert_eq!(other.statuses()[0].request_id, before_other);
    });
}

#[test]
fn editor_cancel_is_retained_across_quality_only_replacement_and_pan() {
    bounded(|| {
        let (mut session, controller, id) = setup(scheduler());
        let token = controller.statuses()[0].request_id.clone();
        session
            .cancel_terrain_render(&id.to_string(), &token)
            .unwrap();
        for quality in [
            TerrainQuality::Preview,
            TerrainQuality::Final,
            TerrainQuality::Preview,
        ] {
            controller.synchronize(&session, quality).unwrap();
            let status = controller.statuses()[0].clone();
            assert_eq!(status.stage, TerrainRenderStage::Cancelled);
            let mut moved = grid();
            moved.origin[0] += 10.;
            assert!(
                !controller
                    .request(
                        &session.project,
                        session.project.layer(id).unwrap(),
                        moved,
                        None
                    )
                    .pending
            );
            assert_eq!(controller.statuses()[0].request_id, status.request_id);
            assert_eq!(controller.scheduler.state().unwrap().queued, 0);
        }
        // A real model edit intentionally removes suppression.
        if let LayerKind::Terrain { document } = &mut session.project.layer_mut(id).unwrap().kind {
            document.map_scale_denominator = Some(50_000.);
        }
        session.terrain_model_changed();
        controller
            .synchronize(&session, TerrainQuality::Final)
            .unwrap();
        assert_eq!(controller.statuses()[0].stage, TerrainRenderStage::Idle);
    });
}

/// Canvas terrain renders are mirrored as jobs (#497): one job per request,
/// stage changes as events, a retry a new job, and cancel routed to this
/// controller. Statuses are injected where only a running worker would
/// produce them; the cancel goes through the real controller.
#[test]
fn terrain_render_statuses_are_mirrored_as_jobs_and_cancel_routes_to_the_controller() {
    bounded(|| {
        let (mut session, controller, id) = setup(scheduler());
        let real = controller.statuses()[0].clone();
        let status = |stage, request: &str, windows: Option<u64>| TerrainRenderStatus {
            stage,
            request_id: request.to_string(),
            statistics: windows.map(|executed_windows| {
                let control = TerrainReadControl::new(1 << 20).unwrap();
                let mut stats = super::warp::empty_stats(&control).unwrap();
                stats.executed_windows = executed_windows;
                stats
            }),
            ..real.clone()
        };
        // Idle is no job; a request first seen finished is none either.
        session.mirror_terrain_jobs(&[status(TerrainRenderStage::Idle, "a", None)]);
        session.mirror_terrain_jobs(&[status(TerrainRenderStage::Ready, "b", None)]);
        assert!(session.jobs().list().is_empty());

        let recorder = Arc::new(RecordingJobs::default());
        session.set_job_observer(Some(recorder.clone()));
        session.mirror_terrain_jobs(&[status(TerrainRenderStage::Queued, "c", None)]);
        session.mirror_terrain_jobs(&[status(TerrainRenderStage::Queued, "c", None)]);
        session.mirror_terrain_jobs(&[status(TerrainRenderStage::Executing, "c", Some(3))]);
        session.mirror_terrain_jobs(&[status(TerrainRenderStage::Ready, "c", Some(9))]);
        let records = session.jobs().list();
        assert_eq!(records.len(), 1);
        let job = &records[0];
        assert_eq!(job.kind, crate::JobKind::TerrainRender);
        assert_eq!(job.operation_id, None);
        assert_eq!(job.label, "Terrain render terrain");
        assert_eq!(job.state, crate::JobState::Completed);
        assert_eq!(
            job.progress,
            Some(crate::JobProgress {
                stage: "ready".into(),
                done: 9,
                total: None
            })
        );
        let states: Vec<_> = recorder
            .0
            .lock()
            .unwrap()
            .iter()
            .map(|e| e.job.state)
            .collect();
        assert_eq!(
            states,
            [
                crate::JobState::Queued,
                crate::JobState::Running,
                crate::JobState::Completed
            ],
            "an unchanged status emits nothing"
        );
        // The same request running again (a retry) is a new job.
        session.mirror_terrain_jobs(&[status(TerrainRenderStage::Queued, "c", None)]);
        let records = session.jobs().list();
        assert_eq!(records.len(), 2);
        let retried = records
            .iter()
            .find(|r| !r.state.is_terminal())
            .unwrap()
            .clone();
        assert_ne!(retried.id, job.id);
        // Its request replaced by another: superseded, cancelled.
        session.mirror_terrain_jobs(&[status(TerrainRenderStage::Preparing, "d", None)]);
        let superseded = session.jobs().record(retried.id.as_str()).unwrap();
        assert_eq!(superseded.state, crate::JobState::Cancelled);

        // A live job whose request goes idle under the same id (the
        // controller retired it: a model edit mid-render) ends cancelled.
        session.mirror_terrain_jobs(&[status(TerrainRenderStage::Executing, "e", Some(2))]);
        let executing = session
            .jobs()
            .list()
            .into_iter()
            .find(|r| !r.state.is_terminal())
            .unwrap();
        session.mirror_terrain_jobs(&[status(TerrainRenderStage::Idle, "e", None)]);
        let retired = session.jobs().record(executing.id.as_str()).unwrap();
        assert_eq!(retired.state, crate::JobState::Cancelled);
        assert_eq!(
            retired.diagnostic.as_deref(),
            Some("the terrain render was retired")
        );
        assert!(session.jobs().list().iter().all(|r| r.state.is_terminal()));

        // Cancel through the registry reaches this controller: put the
        // controller's real request in the executing stage, so every
        // reconcile mirrors it as running, then cancel the job.
        let set_stage = |stage| {
            controller
                .state
                .lock()
                .unwrap()
                .entries
                .get_mut(&id)
                .unwrap()
                .stage = stage;
        };
        set_stage(TerrainRenderStage::Executing);
        session.mirror_terrain_jobs(&[status(
            TerrainRenderStage::Executing,
            &real.request_id,
            None,
        )]);
        let live = session
            .jobs()
            .list()
            .into_iter()
            .find(|r| {
                !r.state.is_terminal()
                    && r.progress.as_ref().is_some_and(|p| p.stage == "executing")
            })
            .unwrap();
        assert!(session.cancel_job(live.id.as_str()).unwrap());
        assert_eq!(
            controller.statuses()[0].stage,
            TerrainRenderStage::Cancelled,
            "the controller cancelled its request"
        );
        // The next reconcile (job_list) sees the cancelled status under the
        // renamed request and ends the same job.
        let ended = session
            .job_list()
            .into_iter()
            .find(|r| r.id == live.id)
            .unwrap();
        assert_eq!(ended.state, crate::JobState::Cancelled);
        assert!(ended.cancel_requested);
        assert!(!session.can_undo());
        // Cancel of the finished job is refused.
        assert!(!session.cancel_job(live.id.as_str()).unwrap());

        // A render still waiting for capacity is cancelled at once:
        // queued→cancelled, never queued→cancelling.
        let renamed = controller.statuses()[0].request_id.clone();
        assert!(
            session
                .retry_terrain_render(&id.to_string(), &renamed)
                .unwrap()
        );
        set_stage(TerrainRenderStage::WaitingForCapacity);
        let waiting = session
            .job_list()
            .into_iter()
            .find(|r| !r.state.is_terminal())
            .unwrap();
        assert_eq!(waiting.state, crate::JobState::Queued);
        assert!(session.cancel_job(waiting.id.as_str()).unwrap());
        assert_eq!(
            controller.statuses()[0].stage,
            TerrainRenderStage::Cancelled
        );
        let cancelled = session.jobs().record(waiting.id.as_str()).unwrap();
        assert_eq!(cancelled.state, crate::JobState::Cancelled);
        assert!(cancelled.cancel_requested);
        let waiting_states: Vec<_> = recorder
            .0
            .lock()
            .unwrap()
            .iter()
            .filter(|e| e.job.id == waiting.id)
            .map(|e| e.job.state)
            .collect();
        assert_eq!(
            waiting_states,
            [crate::JobState::Queued, crate::JobState::Cancelled],
            "a queued render never passes through cancelling"
        );
        assert!(session.job_list().iter().all(|r| r.state.is_terminal()));
        // Every job the controller's statuses produced moved only along
        // the state machine's transitions.
        let mut last = std::collections::HashMap::new();
        for event in recorder.0.lock().unwrap().iter() {
            if let Some(before) = last.insert(event.job.id.clone(), event.job.state) {
                assert!(
                    before == event.job.state || before.can_become(event.job.state),
                    "job {} went {} -> {}",
                    event.job.id,
                    before.as_str(),
                    event.job.state.as_str()
                );
            }
        }
    });
}

#[derive(Default)]
struct RecordingJobs(Mutex<Vec<crate::JobEvent>>);
impl crate::JobObserver for RecordingJobs {
    fn job_event(&self, event: &crate::JobEvent) {
        self.0.lock().unwrap().push(event.clone());
    }
}

#[derive(Default)]
struct ResourceHost {
    used: Arc<AtomicU64>,
    worker_output: Arc<AtomicU64>,
    refused: std::sync::atomic::AtomicBool,
    epoch: AtomicU64,
}
#[derive(Debug)]
struct ResourceGrant {
    used: Arc<AtomicU64>,
    worker_output: Arc<AtomicU64>,
    bytes: u64,
}
impl carto_terrain::NativeResourceGrant for ResourceGrant {}
impl Drop for ResourceGrant {
    fn drop(&mut self) {
        self.used.fetch_sub(self.bytes, Ordering::AcqRel);
        if self.bytes == 4096 {
            self.worker_output.fetch_sub(self.bytes, Ordering::AcqRel);
        }
    }
}
impl carto_terrain::NativeResourceAdmission for ResourceHost {
    fn reserve(
        &self,
        request: carto_terrain::NativeResourceRequest,
    ) -> Result<Arc<dyn carto_terrain::NativeResourceGrant>> {
        if self.refused.load(Ordering::Acquire) {
            return Err(TerrainReadError::ResourceRefused {
                reason: "model weights occupy shared budget".into(),
                scope_id: request.context.scope_id(),
                capacity_epoch: self.epoch.load(Ordering::Acquire),
            });
        }
        self.used.fetch_add(request.bytes, Ordering::AcqRel);
        if request.bytes == 4096 {
            self.worker_output
                .fetch_add(request.bytes, Ordering::AcqRel);
        }
        Ok(Arc::new(ResourceGrant {
            used: self.used.clone(),
            worker_output: self.worker_output.clone(),
            bytes: request.bytes,
        }))
    }
    fn capacity_epoch(&self, _: u64) -> u64 {
        self.epoch.load(Ordering::Acquire)
    }
}
fn resource_scheduler(host: &Arc<ResourceHost>) -> Arc<TerrainScheduler> {
    let budget = carto_terrain::TerrainMemoryBudget::new(8 << 20, 256 << 20).unwrap();
    budget.install_resources(host.clone()).unwrap();
    Arc::new(TerrainScheduler::with_budget(Backend::Cpu, budget, 8, 0).unwrap())
}

#[test]
fn host_refusal_waits_for_capacity_and_covers_recovery_before_publication() {
    bounded(|| {
        let host = Arc::new(ResourceHost::default());
        let scheduler = resource_scheduler(&host);
        let (session, controller, id) = setup(scheduler.clone());
        let context = carto_terrain::NativeResourceContext::preview();
        let (wakeup, woke) = mpsc::channel();
        controller.set_observer(Some(Arc::new(move || {
            let _ = wakeup.send(());
        })));
        let refusal = || TerrainReadError::ResourceRefused {
            reason: "model weights retained".into(),
            scope_id: context.scope_id(),
            capacity_epoch: 0,
        };
        controller.finish_error(id, channel(&controller, id), 0, refusal());
        assert_eq!(
            controller.statuses()[0].stage,
            TerrainRenderStage::WaitingForCapacity
        );
        scheduler.budget().capacity_notifier().notify();
        assert!(
            woke.try_recv().is_err(),
            "own cleanup cannot spin failed redraws"
        );
        host.epoch.store(1, Ordering::Release);
        scheduler.budget().capacity_notifier().notify();
        woke.recv_timeout(Duration::from_secs(2)).unwrap();
        controller.finish_error(id, channel(&controller, id), 0, refusal());
        woke.recv_timeout(Duration::from_secs(2)).unwrap();
        controller
            .synchronize(&session, TerrainQuality::Preview)
            .unwrap();
        while woke.try_recv().is_ok() {}
        scheduler.budget().capacity_notifier().notify();
        assert!(woke.try_recv().is_err());
        assert!(
            controller.state.lock().unwrap().entries[&id]
                .blocked_resource_epoch
                .is_none()
        );
    });
}

#[test]
fn closed_document_cannot_free_host_accounting_of_stalled_physical_worker() {
    bounded(|| {
        let host = Arc::new(ResourceHost::default());
        let scheduler = resource_scheduler(&host);
        let (_session, controller, id) = setup(scheduler.clone());
        let baseline = host.used.load(Ordering::Acquire);
        let (started, running) = mpsc::channel();
        let (release, gate) = mpsc::channel();
        let handle = scheduler
            .submit_preview_task(channel(&controller, id), 1, move |_, control| {
                let physical_output = control.reserve_bytes(4096)?;
                started.send(()).unwrap();
                gate.recv().unwrap();
                control.check_cancelled()?;
                Ok(physical_output)
            })
            .unwrap();
        running.recv_timeout(Duration::from_secs(2)).unwrap();
        let during = host.used.load(Ordering::Acquire);
        assert!(during >= baseline + 4096);
        controller.close();
        assert_eq!(
            host.worker_output.load(Ordering::Acquire),
            4096,
            "logical channel cancellation cannot release the physical worker output"
        );
        release.send(()).unwrap();
        assert!(matches!(handle.wait(), Err(TerrainReadError::Cancelled)));
        assert_eq!(host.worker_output.load(Ordering::Acquire), 0);
        assert!(host.used.load(Ordering::Acquire) <= baseline);
    });
}

#[test]
fn actual_controller_admission_arbitrates_with_retained_host_weights() {
    bounded(|| {
        let host = Arc::new(ResourceHost::default());
        let scheduler = resource_scheduler(&host);
        let (session, controller, id) = setup(scheduler.clone());
        let baseline = host.used.load(Ordering::Acquire);
        let layer = session.project.layer(id).unwrap();
        let (wakeup, woke) = mpsc::channel();
        controller.set_observer(Some(Arc::new(move || {
            let _ = wakeup.send(());
        })));
        host.refused.store(true, Ordering::Release);
        controller.request(&session.project, layer, grid(), None);
        let refused = controller.statuses()[0].clone();
        assert_eq!(refused.stage, TerrainRenderStage::WaitingForCapacity);
        assert!(
            refused
                .diagnostic
                .as_deref()
                .unwrap()
                .contains("model weights occupy shared budget")
        );
        assert_eq!(
            host.used.load(Ordering::Acquire),
            baseline,
            "failed allocation rolls back both ledgers"
        );
        for _ in 0..10 {
            controller.request(&session.project, layer, grid(), None);
        }
        assert_eq!(controller.statuses()[0].generation, refused.generation);
        assert!(woke.try_recv().is_err());
        host.refused.store(false, Ordering::Release);
        host.epoch.store(1, Ordering::Release);
        scheduler.budget().capacity_notifier().notify();
        woke.recv_timeout(Duration::from_secs(2)).unwrap();
        controller.request(&session.project, layer, grid(), None);
        assert!(controller.statuses()[0].generation > refused.generation);
        assert_eq!(
            controller.state.lock().unwrap().entries[&id]
                .snapshot
                .quality,
            TerrainQuality::Final
        );
        controller.close();
    });
}
