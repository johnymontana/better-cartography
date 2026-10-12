//! Parameter gestures select canvas quality in Session, independently of mouse
//! navigation. These tests exercise real authoring tokens and controller capture;
//! synthetic completed pixels isolate quality provenance from numerical kernels.
use super::tests::{authorable_setup, publish_synthetic, record_synthetic_submission};
use super::*;
use crate::terrain::TerrainSettings;
use std::{sync::mpsc, time::Duration};

fn requested(session: &Session, id: LayerId) -> TerrainQuality {
    let document = session.terrain_document(&id.to_string()).unwrap();
    session.terrain_render_quality(id, &document, TerrainQuality::Final)
}
fn status(controller: &TerrainSceneController, id: LayerId) -> TerrainRenderStatus {
    controller
        .statuses()
        .into_iter()
        .find(|s| s.layer == id)
        .unwrap()
}
fn capture_final(session: &Session, controller: &TerrainSceneController) {
    controller
        .synchronize(session, TerrainQuality::Final)
        .unwrap();
}
fn preview_scale(session: &mut Session, token: crate::terrain::TerrainEditToken) {
    session
        .preview_terrain_settings(
            token,
            TerrainSettings {
                map_scale_denominator: 50_000.,
            },
        )
        .unwrap();
}

#[test]
fn a_valid_unchanged_token_selects_preview_only_for_its_layer_on_a_settled_capture() {
    let (_directory, mut session, controller, id) = authorable_setup();
    let other = Layer::new(
        "Other relief",
        LayerKind::Terrain {
            document: session.terrain_document(&id.to_string()).unwrap(),
        },
    );
    let other_id = other.id;
    session.project.layers.push(other);
    capture_final(&session, &controller);
    assert_eq!(status(&controller, id).quality, TerrainQuality::Final);
    assert_eq!(status(&controller, other_id).quality, TerrainQuality::Final);
    let durable = session.project_json().unwrap();
    let undo = session.undo_label().map(str::to_owned);
    let token = session.begin_terrain_edit(&id.to_string()).unwrap();
    assert_eq!(requested(&session, id), TerrainQuality::Preview);
    assert_eq!(requested(&session, other_id), TerrainQuality::Final);
    // No FrameKind::Live or parameter change is involved: the valid token is
    // the shared quality intent, even before the first slider sample arrives.
    capture_final(&session, &controller);
    assert_eq!(status(&controller, id).quality, TerrainQuality::Preview);
    assert_eq!(status(&controller, other_id).quality, TerrainQuality::Final);
    assert_eq!(session.project_json().unwrap(), durable);
    assert_eq!(session.undo_label(), undo.as_deref());
    session.cancel_terrain_edit(token);
    capture_final(&session, &controller);
    assert_eq!(status(&controller, id).quality, TerrainQuality::Final);
}

#[test]
fn commit_and_cancel_restore_final_without_making_replaced_tokens_authoritative() {
    for commit in [false, true] {
        let (_directory, mut session, controller, id) = authorable_setup();
        let original = session.terrain_document(&id.to_string()).unwrap();
        let token = session.begin_terrain_edit(&id.to_string()).unwrap();
        preview_scale(&mut session, token);
        capture_final(&session, &controller);
        assert_eq!(status(&controller, id).quality, TerrainQuality::Preview);
        if commit {
            assert!(session.commit_terrain_edit(token).unwrap());
        } else {
            session.cancel_terrain_edit(token);
        }
        capture_final(&session, &controller);
        assert_eq!(status(&controller, id).quality, TerrainQuality::Final);
        assert_eq!(
            session
                .terrain_document(&id.to_string())
                .unwrap()
                .map_scale_denominator,
            if commit {
                Some(50_000.)
            } else {
                original.map_scale_denominator
            }
        );
        assert!(session.terrain_preview(token).is_err());
    }

    let (_directory, mut session, controller, id) = authorable_setup();
    let original = session.terrain_document(&id.to_string()).unwrap();
    let first = session.begin_terrain_edit(&id.to_string()).unwrap();
    preview_scale(&mut session, first);
    let replacement = session.begin_terrain_edit(&id.to_string()).unwrap();
    assert!(session.terrain_preview(first).is_err());
    assert_eq!(session.terrain_preview(replacement).unwrap(), original);
    session.cancel_terrain_edit(first);
    // Replacing/canceling the obsolete token must not downgrade its valid
    // replacement to Final. Only ending the replacement changes quality.
    capture_final(&session, &controller);
    assert_eq!(status(&controller, id).quality, TerrainQuality::Preview);
    session.cancel_terrain_edit(replacement);
    capture_final(&session, &controller);
    assert_eq!(status(&controller, id).quality, TerrainQuality::Final);
    assert_eq!(session.terrain_document(&id.to_string()).unwrap(), original);
}

#[test]
fn locked_changed_or_read_only_gestures_no_longer_select_preview() {
    for invalidation in ["layer_lock", "parent_lock", "changed_document", "read_only"] {
        let (_directory, mut session, controller, id) = authorable_setup();
        let parent = session.group_layers(&[id.to_string()], "Parent").unwrap();
        let token = session.begin_terrain_edit(&id.to_string()).unwrap();
        preview_scale(&mut session, token);
        capture_final(&session, &controller);
        assert_eq!(status(&controller, id).quality, TerrainQuality::Preview);
        match invalidation {
            "layer_lock" => {
                session.set_layer_locked(&id.to_string(), true).unwrap();
            }
            "parent_lock" => {
                session.set_layer_locked(&parent.id, true).unwrap();
            }
            "changed_document" => {
                session
                    .set_terrain_settings(
                        &id.to_string(),
                        TerrainSettings {
                            map_scale_denominator: 100_000.,
                        },
                    )
                    .unwrap();
            }
            "read_only" => session.set_terrain_edit_permission(false),
            _ => unreachable!(),
        }
        assert!(session.terrain_preview(token).is_err(), "{invalidation}");
        assert_eq!(
            requested(&session, id),
            TerrainQuality::Final,
            "{invalidation}"
        );
        capture_final(&session, &controller);
        assert_eq!(
            status(&controller, id).quality,
            TerrainQuality::Final,
            "{invalidation}"
        );
        // Permission restoration must not resurrect the old gesture.
        if invalidation == "layer_lock" {
            session.set_layer_locked(&id.to_string(), false).unwrap();
        } else if invalidation == "parent_lock" {
            session.set_layer_locked(&parent.id, false).unwrap();
        } else if invalidation == "read_only" {
            session.set_terrain_edit_permission(true);
        }
        assert!(session.commit_terrain_edit(token).is_err());
        assert_eq!(requested(&session, id), TerrainQuality::Final);
    }
}

#[test]
fn ended_noop_gesture_requests_final_while_explicitly_showing_retained_preview() {
    let (_directory, mut session, controller, id) = authorable_setup();
    let original = session.project_json().unwrap();
    let undo = session.undo_label().map(str::to_owned);
    let token = session.begin_terrain_edit(&id.to_string()).unwrap();
    capture_final(&session, &controller);
    assert_eq!(status(&controller, id).quality, TerrainQuality::Preview);
    publish_synthetic(&controller, id, TerrainQuality::Preview);
    record_synthetic_submission(&controller, &session.project, id);
    assert!(!session.commit_terrain_edit(token).unwrap());
    capture_final(&session, &controller);
    assert_eq!(status(&controller, id).quality, TerrainQuality::Final);
    assert_eq!(
        status(&controller, id).displayed_quality,
        Some(TerrainQuality::Preview)
    );
    assert_eq!(session.project_json().unwrap(), original);
    assert_eq!(session.undo_label(), undo.as_deref());

    let (started, running) = mpsc::channel();
    let (release, gate) = mpsc::channel();
    let blocker = controller
        .scheduler
        .submit_preview_task(PreviewChannel::unique().unwrap(), 1, move |_, _| {
            started.send(()).unwrap();
            gate.recv_timeout(Duration::from_secs(5))
                .map_err(|_| invalid("quality test gate was not released"))?;
            Ok(())
        })
        .unwrap();
    running.recv_timeout(Duration::from_secs(2)).unwrap();
    let output = TerrainOutputGrid {
        width: 2,
        height: 2,
        origin: [0., 2.],
        step: [1.; 2],
        offset: [0, 0],
        dest: [0., 0., 2., 2.],
    };
    let reply = controller.request(
        &session.project,
        session.project.layer(id).unwrap(),
        output,
        None,
    );
    assert!(reply.pending);
    assert!(reply.image.is_some());
    let pending = status(&controller, id);
    assert_eq!(pending.quality, TerrainQuality::Final);
    assert_eq!(pending.displayed_quality, Some(TerrainQuality::Preview));
    assert!(pending.compatible_fallback);
    assert_ne!(pending.stage, TerrainRenderStage::Ready);
    // Retire the queued native read before releasing the deterministic gate.
    controller.retain_visible(&HashSet::new());
    release.send(()).unwrap();
    blocker.wait().unwrap();
}
