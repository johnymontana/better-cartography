//! The scene of the last built view, reused while the view moves.
//!
//! Building a scene queries the database and converts every feature, which is
//! far too slow to repeat on each frame of a pan, a pinch or a window resize.
//! The cache keeps the display list of the last build and, on a
//! [`FrameKind::Live`] frame, hands it back with the [`ViewTransform`] that
//! places it in the new viewport, whatever its pixel size (M0 scenes hold
//! every feature, so a larger viewport still shows the whole map). The
//! backend redraws the vectors under that transform, so they stay sharp (no
//! bitmap scaling); only stroke widths and marker sizes scale with the zoom
//! until the next rebuild. A [`FrameKind::Settled`] frame, drawn once the view
//! is at rest, always gets a scene built for exactly its viewport. This is the
//! "stale pictures are shown scaled" step of PLAN §4.7 for the whole map; the
//! per-layer picture cache in M1 refines it.

use carto_core::Project;
use carto_core::display_list::DisplayList;
use carto_data::Database;

use crate::RenderError;
use crate::scene::{ViewTransform, Viewport, build_scene};

/// How far the zoom may drift from the built scene, as a factor either way,
/// before a live frame rebuilds the scene instead of scaling it.
pub const MAX_ZOOM_DRIFT: f64 = 2.0;

/// Whether the view is moving, which decides how stale a scene may be drawn.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FrameKind {
    /// Mid-gesture or mid-resize: draw the cached scene under a transform if
    /// the project is unchanged and the zoom drifted at most
    /// [`MAX_ZOOM_DRIFT`], even at another pixel size.
    Live,
    /// The view at rest: draw a scene built for exactly this viewport,
    /// rebuilding the cached one if the extent or the pixel size changed.
    Settled,
}

#[derive(Debug, Default)]
pub struct SceneCache {
    entry: Option<Entry>,
    builds: u64,
}

#[derive(Debug)]
struct Entry {
    /// The project the scene was built from, view included: committing a new
    /// view, editing a layer, undo and redo all rebuild.
    project: Project,
    viewport: Viewport,
    list: DisplayList,
}

impl Entry {
    /// The transform to reuse this scene for `viewport`, if it may be reused.
    fn reuse(
        &self,
        project: &Project,
        viewport: &Viewport,
        kind: FrameKind,
    ) -> Option<ViewTransform> {
        if self.project != *project {
            return None;
        }
        if self.viewport == *viewport {
            return Some(ViewTransform::IDENTITY);
        }
        if kind == FrameKind::Settled {
            return None;
        }
        // `transform_to` holds across pixel sizes: its scale is the ratio of
        // the two viewports' pixels per map unit.
        let t = self.viewport.transform_to(viewport);
        let drift_ok = t.scale.is_finite()
            && t.translate.iter().all(|v| v.is_finite())
            && (1.0 / MAX_ZOOM_DRIFT..=MAX_ZOOM_DRIFT).contains(&t.scale);
        drift_ok.then_some(t)
    }
}

impl SceneCache {
    pub fn new() -> Self {
        Self::default()
    }

    /// Forget the cached scene. Call when the data behind the project changes
    /// without the project itself changing (e.g. a database is attached).
    pub fn invalidate(&mut self) {
        self.entry = None;
    }

    /// How many scenes have been built; for tests and diagnostics.
    pub fn builds(&self) -> u64 {
        self.builds
    }

    /// The scene to draw for `viewport`, and the transform to draw it with.
    /// Rebuilds when the project changed since the last build, and otherwise
    /// as `kind` says: a live frame when the zoom drifted beyond
    /// [`MAX_ZOOM_DRIFT`], a settled frame whenever the viewport (extent or
    /// pixel size) differs. Otherwise returns the cached scene moved into
    /// `viewport`.
    pub fn scene(
        &mut self,
        db: &Database,
        project: &Project,
        viewport: Viewport,
        kind: FrameKind,
    ) -> Result<(&DisplayList, ViewTransform), RenderError> {
        let reuse = self
            .entry
            .as_ref()
            .and_then(|e| e.reuse(project, &viewport, kind));
        let (entry, transform) = match (reuse, &mut self.entry) {
            (Some(t), Some(entry)) => (entry, t),
            (_, slot) => {
                let list = build_scene(db, project, &viewport)?;
                self.builds += 1;
                let entry = slot.insert(Entry {
                    project: project.clone(),
                    viewport,
                    list,
                });
                (entry, ViewTransform::IDENTITY)
            }
        };
        Ok((&entry.list, transform))
    }
}

#[cfg(test)]
mod tests {
    use super::FrameKind::{Live, Settled};
    use super::*;
    use carto_core::Bbox;

    fn vp(extent: Bbox) -> Viewport {
        Viewport::fit(extent, 400, 200)
    }

    #[test]
    fn live_pans_and_small_zooms_reuse_the_scene() {
        let db = Database::open_in_memory().unwrap();
        let project = Project::new("cache");
        let mut cache = SceneCache::new();
        let start = vp(Bbox::new(0.0, 0.0, 100.0, 50.0));

        let (_, t) = cache.scene(&db, &project, start, Settled).unwrap();
        assert_eq!(t, ViewTransform::IDENTITY);
        assert_eq!(cache.builds(), 1);

        for kind in [Live, Settled] {
            let (_, t) = cache.scene(&db, &project, start, kind).unwrap();
            assert_eq!(t, ViewTransform::IDENTITY, "same view, same scene");
        }

        let panned = vp(Bbox::new(20.0, -10.0, 120.0, 40.0));
        let (_, t) = cache.scene(&db, &project, panned, Live).unwrap();
        assert_eq!(t.scale, 1.0);
        assert_eq!(t.translate, [-80.0, -40.0]);

        let zoomed = vp(Bbox::new(25.0, 12.5, 75.0, 37.5));
        let (_, t) = cache.scene(&db, &project, zoomed, Live).unwrap();
        assert_eq!(t.scale, 2.0);
        assert_eq!(
            cache.builds(),
            1,
            "pan and 2× zoom are drawn from the cache"
        );
    }

    #[test]
    fn live_resizes_reuse_the_scene_until_the_size_settles() {
        let db = Database::open_in_memory().unwrap();
        let project = Project::new("cache");
        let mut cache = SceneCache::new();
        let extent = Bbox::new(0.0, 0.0, 100.0, 50.0);
        cache.scene(&db, &project, vp(extent), Settled).unwrap();

        // A wider window shows more map at the same zoom; a larger one at the
        // same aspect zooms in. Live frames draw both from the cache.
        let wider = Viewport::fit(extent, 600, 200);
        let (_, t) = cache.scene(&db, &project, wider, Live).unwrap();
        assert_eq!(t.scale, 1.0);
        assert_eq!(t.translate, [100.0, 0.0], "centred in the wider view");
        let larger = Viewport::fit(extent, 600, 300);
        let (_, t) = cache.scene(&db, &project, larger, Live).unwrap();
        assert_eq!(t.scale, 1.5);
        assert_eq!(cache.builds(), 1, "live resizes are drawn from the cache");

        // Beyond the drift bound a live resize rebuilds too.
        let huge = Viewport::fit(extent, 1000, 500);
        let (_, t) = cache.scene(&db, &project, huge, Live).unwrap();
        assert_eq!(t, ViewTransform::IDENTITY);
        assert_eq!(cache.builds(), 2, "a 2.5× larger view rebuilds");

        // Once the size settles, the scene is built for it exactly, once.
        cache.scene(&db, &project, larger, Settled).unwrap();
        assert_eq!(cache.builds(), 3, "the settled size rebuilds");
        cache.scene(&db, &project, larger, Settled).unwrap();
        assert_eq!(cache.builds(), 3, "and is then reused");
    }

    #[test]
    fn zoom_drift_settling_and_project_changes_rebuild() {
        let db = Database::open_in_memory().unwrap();
        let mut project = Project::new("cache");
        let mut cache = SceneCache::new();
        let start = vp(Bbox::new(0.0, 0.0, 100.0, 50.0));
        cache.scene(&db, &project, start, Settled).unwrap();

        let far = vp(Bbox::new(40.0, 20.0, 60.0, 30.0));
        let (_, t) = cache.scene(&db, &project, far, Live).unwrap();
        assert_eq!(t, ViewTransform::IDENTITY, "5× zoom rebuilds");
        assert_eq!(cache.builds(), 2);

        let panned = vp(Bbox::new(41.0, 20.0, 61.0, 30.0));
        cache.scene(&db, &project, panned, Live).unwrap();
        assert_eq!(cache.builds(), 2, "a live pan reuses the scene");
        cache.scene(&db, &project, panned, Settled).unwrap();
        assert_eq!(
            cache.builds(),
            3,
            "a settled frame of a moved view rebuilds"
        );

        project.view.extent = Bbox::new(1.0, 1.0, 2.0, 2.0);
        cache.scene(&db, &project, panned, Live).unwrap();
        assert_eq!(cache.builds(), 4, "a project change rebuilds");

        cache.invalidate();
        cache.scene(&db, &project, panned, Live).unwrap();
        assert_eq!(cache.builds(), 5, "invalidate rebuilds");
    }
}
