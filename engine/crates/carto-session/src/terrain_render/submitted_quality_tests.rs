//! Completed terrain work and the display list submitted by the canvas are
//! different events. A real scene-worker gate keeps that distinction observable
//! without depending on GPU timing or downloading an elevation fixture.
use super::tests::{authorable_setup, publish_synthetic};
use super::*;
use carto_core::{
    Bbox,
    display_list::{DisplayList, Group, Item},
};
use carto_render::{FrameKind, SceneCache, Viewport};
use std::{sync::mpsc, time::Duration};

struct SceneGate {
    entered: mpsc::Sender<()>,
    release: mpsc::Receiver<()>,
}
struct GatedSceneSource {
    controller: Arc<TerrainSceneController>,
    next: Mutex<Option<SceneGate>>,
}
impl TerrainSceneSource for GatedSceneSource {
    fn version(&self) -> u64 {
        self.controller.version()
    }
    fn layer_version(&self, layer: LayerId) -> u64 {
        self.controller.layer_version(layer)
    }
    fn compatibility(&self) -> u64 {
        self.controller.compatibility()
    }
    fn request(
        &self,
        project: &Project,
        layer: &Layer,
        grid: TerrainOutputGrid,
        database: Option<TerrainDatabaseFactory>,
    ) -> TerrainSceneReply {
        let gate = self.next.lock().unwrap().take();
        if let Some(gate) = gate {
            let _ = gate.entered.send(());
            if gate.release.recv_timeout(Duration::from_secs(5)).is_err() {
                return TerrainSceneReply {
                    warnings: vec!["submitted-quality scene gate was not released".into()],
                    ..Default::default()
                };
            }
        }
        self.controller.request(project, layer, grid, database)
    }
    fn retain_visible(&self, layers: &HashSet<LayerId>) {
        self.controller.retain_visible(layers);
    }
    fn wait(&self) {
        self.controller.wait();
    }
    fn set_observer(&self, observer: Option<SceneObserver>) {
        self.controller.set_observer(observer);
    }
}
// An assertion failure must release the blocked scene before SceneCache joins
// its worker during unwinding.
struct ReleaseOnDrop(mpsc::Sender<()>);
impl Drop for ReleaseOnDrop {
    fn drop(&mut self) {
        let _ = self.0.send(());
    }
}
fn status(controller: &TerrainSceneController, layer: LayerId) -> TerrainRenderStatus {
    controller
        .statuses()
        .into_iter()
        .find(|status| status.layer == layer)
        .unwrap()
}
fn image_qualities(group: &Group) -> Vec<Option<TerrainQuality>> {
    let mut qualities = Vec::new();
    for item in &group.items {
        match item {
            Item::Group(group) => qualities.extend(image_qualities(group)),
            Item::Image(image) => qualities.push(image.rgba.terrain_quality()),
            _ => (),
        }
    }
    qualities
}
fn complete(controller: &TerrainSceneController, layer: LayerId, quality: TerrainQuality) {
    publish_synthetic(controller, layer, quality);
    // The existing synthetic publisher bypasses collect(). Advance the same
    // scene version collect() advances after an actual worker publication.
    let mut state = controller.state.lock().unwrap();
    controller.changed(state.entries.get_mut(&layer).unwrap());
}

fn check_available_final_keeps_previous_image_label(earlier: TerrainQuality) {
    let (_directory, session, controller, layer) = authorable_setup();
    controller.synchronize(&session, earlier).unwrap();
    complete(&controller, layer, earlier);
    let source = Arc::new(GatedSceneSource {
        controller: controller.clone(),
        next: Mutex::new(None),
    });
    let mut cache = SceneCache::new();
    cache.set_terrain_source(Some(source.clone()));
    cache.set_terrain_target(Some((2, 2, 1.)));
    let viewport = Viewport::fit(Bbox::new(0., 0., 2., 2.), 2, 2);
    let preview = cache
        .settled_scene_with_optional_database(None, &session.project, viewport)
        .unwrap()
        .list
        .clone();
    assert!(preview.warnings.is_empty(), "{:?}", preview.warnings);
    assert_eq!(image_qualities(&preview.root), [Some(earlier)]);
    // Assembling a scene does not prove that any canvas submitted it.
    assert_eq!(status(&controller, layer).displayed_quality, None);
    controller.record_submitted(&session.project, &preview);
    assert_eq!(status(&controller, layer).displayed_quality, Some(earlier));

    controller
        .synchronize(&session, TerrainQuality::Final)
        .unwrap();
    complete(&controller, layer, TerrainQuality::Final);
    let completed = status(&controller, layer);
    assert_eq!(completed.stage, TerrainRenderStage::Ready);
    assert_eq!(completed.quality, TerrainQuality::Final);
    assert_eq!(completed.available_quality, Some(TerrainQuality::Final));
    assert_eq!(completed.displayed_quality, Some(earlier));

    let (entered, started) = mpsc::channel();
    let (release, receiver) = mpsc::channel();
    *source.next.lock().unwrap() = Some(SceneGate {
        entered,
        release: receiver,
    });
    let release = ReleaseOnDrop(release);
    let retained = {
        let frame = cache
            .frame_with_optional_database(None, &session.project, viewport, FrameKind::Settled)
            .unwrap();
        assert!(frame.stale, "Final scene assembly is still gated");
        frame.list.clone()
    };
    started.recv_timeout(Duration::from_secs(2)).unwrap();
    assert_eq!(image_qualities(&retained.root), [Some(earlier)]);
    controller.record_submitted(&session.project, &retained);
    let retained_status = status(&controller, layer);
    assert_eq!(
        retained_status.available_quality,
        Some(TerrainQuality::Final)
    );
    assert_eq!(retained_status.displayed_quality, Some(earlier));

    assert!(
        retained_status.compatible_fallback,
        "an older image stays previous even at the same Final quality"
    );

    drop(release);
    let final_list = cache
        .settled_scene_with_optional_database(None, &session.project, viewport)
        .unwrap()
        .list
        .clone();
    assert!(final_list.warnings.is_empty(), "{:?}", final_list.warnings);
    assert_eq!(
        image_qualities(&final_list.root),
        [Some(TerrainQuality::Final)]
    );
    // Even the newly assembled Final list must not change display provenance
    // until the successful-render boundary records that actual list.
    assert_eq!(status(&controller, layer).displayed_quality, Some(earlier));
    controller.record_submitted(&session.project, &final_list);
    assert_eq!(
        status(&controller, layer).displayed_quality,
        Some(TerrainQuality::Final)
    );

    // A subsequently submitted blank frame must clear the old display claim,
    // while retaining the useful fact that completed Final work is available.
    controller.record_submitted(&session.project, &DisplayList::default());
    let blank = status(&controller, layer);
    assert_eq!(blank.displayed_quality, None);
    assert_eq!(blank.available_quality, Some(TerrainQuality::Final));
}

#[test]
fn final_available_cannot_relabel_a_preview_frame_retained_by_scene_cache() {
    check_available_final_keeps_previous_image_label(TerrainQuality::Preview);
}

#[test]
fn final_available_cannot_relabel_an_older_final_image_as_current() {
    check_available_final_keeps_previous_image_label(TerrainQuality::Final);
}
