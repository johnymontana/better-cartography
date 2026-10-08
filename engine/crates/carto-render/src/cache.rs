//! The scene of the last built view, reused while the view moves.
//!
//! Building a scene queries the database and converts every feature, which is
//! far too slow to repeat on each frame of a pan or a pinch. The cache keeps
//! the display list of the last build and, while only the visible extent
//! changes, hands it back with the [`ViewTransform`] that places it in the
//! new view. The backend redraws the vectors under that transform, so they
//! stay sharp (no bitmap scaling); only stroke widths and marker sizes scale
//! with the zoom until the next rebuild. This is the "stale pictures are shown
//! scaled" step of PLAN §4.7 for the whole map; the per-layer picture cache in
//! M1 refines it.

use carto_core::Project;
use carto_core::display_list::DisplayList;
use carto_data::Database;

use crate::RenderError;
use crate::scene::{ViewTransform, Viewport, build_scene};

/// How far the zoom may drift from the built scene, as a factor either way,
/// before the scene is rebuilt instead of scaled.
pub const MAX_ZOOM_DRIFT: f64 = 2.0;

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
    fn reuse(&self, project: &Project, viewport: &Viewport) -> Option<ViewTransform> {
        if self.project != *project
            || self.viewport.width_px != viewport.width_px
            || self.viewport.height_px != viewport.height_px
        {
            return None;
        }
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
    /// Rebuilds when the project, the pixel size or the zoom (beyond
    /// [`MAX_ZOOM_DRIFT`]) changed since the last build; otherwise returns the
    /// cached scene moved into `viewport`.
    pub fn scene(
        &mut self,
        db: &Database,
        project: &Project,
        viewport: Viewport,
    ) -> Result<(&DisplayList, ViewTransform), RenderError> {
        let reuse = self
            .entry
            .as_ref()
            .and_then(|e| e.reuse(project, &viewport));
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
    use super::*;
    use carto_core::Bbox;

    fn vp(extent: Bbox) -> Viewport {
        Viewport::fit(extent, 400, 200)
    }

    #[test]
    fn panning_and_small_zooms_reuse_the_scene() {
        let db = Database::open_in_memory().unwrap();
        let project = Project::new("cache");
        let mut cache = SceneCache::new();
        let start = vp(Bbox::new(0.0, 0.0, 100.0, 50.0));

        let (_, t) = cache.scene(&db, &project, start).unwrap();
        assert_eq!(t, ViewTransform::IDENTITY);
        assert_eq!(cache.builds(), 1);

        let (_, t) = cache.scene(&db, &project, start).unwrap();
        assert_eq!(t, ViewTransform::IDENTITY, "same view, same scene");

        let panned = vp(Bbox::new(20.0, -10.0, 120.0, 40.0));
        let (_, t) = cache.scene(&db, &project, panned).unwrap();
        assert_eq!(t.scale, 1.0);
        assert_eq!(t.translate, [-80.0, -40.0]);

        let zoomed = vp(Bbox::new(25.0, 12.5, 75.0, 37.5));
        let (_, t) = cache.scene(&db, &project, zoomed).unwrap();
        assert_eq!(t.scale, 2.0);
        assert_eq!(
            cache.builds(),
            1,
            "pan and 2× zoom are drawn from the cache"
        );
    }

    #[test]
    fn zoom_drift_resize_and_project_changes_rebuild() {
        let db = Database::open_in_memory().unwrap();
        let mut project = Project::new("cache");
        let mut cache = SceneCache::new();
        let start = vp(Bbox::new(0.0, 0.0, 100.0, 50.0));
        cache.scene(&db, &project, start).unwrap();

        let far = vp(Bbox::new(40.0, 20.0, 60.0, 30.0));
        let (_, t) = cache.scene(&db, &project, far).unwrap();
        assert_eq!(t, ViewTransform::IDENTITY, "5× zoom rebuilds");
        assert_eq!(cache.builds(), 2);

        let resized = Viewport::fit(far.extent, 800, 400);
        cache.scene(&db, &project, resized).unwrap();
        assert_eq!(cache.builds(), 3, "a new pixel size rebuilds");

        project.view.extent = Bbox::new(1.0, 1.0, 2.0, 2.0);
        cache.scene(&db, &project, resized).unwrap();
        assert_eq!(cache.builds(), 4, "a project change rebuilds");

        cache.invalidate();
        cache.scene(&db, &project, resized).unwrap();
        assert_eq!(cache.builds(), 5, "invalidate rebuilds");
    }
}
