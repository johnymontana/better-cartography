//! Only explicitly keyed project-table objects enter a 3D scene. Refreshes
//! resolve the original key on the worker and compare its source signature.
use crate::{DataVersion, Session, SessionError, scene_view::target, terrain_source::problem};
use carto_core::{
    LayerId, LayerKind, Project, VectorSource,
    scene::Scene,
    scene_feature::{SceneFeature, SceneHeight, SetSceneFeatures},
    scene_mesh::features::FeatureOverlay,
};
use carto_data::db::PendingDatabase;
use serde::{Deserialize, Serialize};

mod resolve;
use resolve::{Source, SourceBudget};
#[cfg(test)]
mod tests;

pub type FeatureSource = crate::scene_appearance::SceneMaskSource;
#[derive(Debug, Clone, Serialize)]
pub struct SceneFeatureCatalog {
    pub revision: u64,
    pub candidates: Vec<FeatureSource>,
    pub features: Vec<SceneFeature>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "action", rename_all = "snake_case", deny_unknown_fields)]
pub enum SceneFeatureEdit {
    Add {
        layer_id: String,
        key_column: String,
        key: String,
        height: SceneHeight,
    },
    Visible {
        feature_id: String,
        visible: bool,
    },
    Height {
        feature_id: String,
        height: SceneHeight,
    },
    Move {
        feature_id: String,
        index: u32,
    },
    Remove {
        feature_id: String,
    },
}

impl Session {
    pub fn scene_features(&self, scene_id: &str) -> Result<SceneFeatureCatalog, SessionError> {
        let scene = target(&self.project, scene_id)?;
        Ok(SceneFeatureCatalog {
            revision: self.revision(),
            candidates: self.scene_appearance(scene_id)?.candidates,
            features: scene.features.clone(),
        })
    }

    pub(crate) fn resolve_scene_feature(
        &self,
        scene: &Scene,
        layer: LayerId,
        key_column: &str,
        key: &str,
        height: SceneHeight,
    ) -> Result<SceneFeature, SessionError> {
        let db = self.db.as_ref().ok_or(SessionError::NoDatabase)?;
        let source = Source::capture(
            &self.project,
            layer,
            key_column,
            key,
            &mut SourceBudget::default(),
        )?;
        let (binding, _, _) = source.read(db, scene, height)?;
        Ok(binding)
    }

    pub fn edit_scene_feature(
        &mut self,
        scene_id: &str,
        edit: SceneFeatureEdit,
        expected_revision: u64,
    ) -> Result<bool, SessionError> {
        self.check_revision(Some(expected_revision))?;
        self.terrain_writable()?;
        let scene = target(&self.project, scene_id)?;
        self.check_unlocked(scene.surface.layer)?;
        let mut next = scene.features.clone();
        let find = |id: &str| {
            scene
                .features
                .iter()
                .position(|f| f.id.to_string() == id)
                .ok_or_else(|| {
                    problem(
                        "/feature_id",
                        "missing_target",
                        "Select a feature from this scene.",
                    )
                })
        };
        match edit {
            SceneFeatureEdit::Add {
                layer_id,
                key_column,
                key,
                height,
            } => {
                if !scene.surface.is_current(&self.project) {
                    return Err(problem(
                        "/scene_id",
                        "source_changed",
                        "Restore the terrain before adding features.",
                    ));
                }
                let layer = self.existing_layer(&layer_id)?;
                let feature =
                    self.resolve_scene_feature(scene, layer, &key_column, &key, height)?;
                next.push(feature);
            }
            SceneFeatureEdit::Height { feature_id, height } => {
                next[find(&feature_id)?].height = height
            }
            SceneFeatureEdit::Visible {
                feature_id,
                visible,
            } => next[find(&feature_id)?].visible = visible,
            SceneFeatureEdit::Remove { feature_id } => {
                next.remove(find(&feature_id)?);
            }
            SceneFeatureEdit::Move { feature_id, index } => {
                if index as usize >= next.len() {
                    return Err(problem(
                        "/index",
                        "range",
                        "Choose a position in the scene list.",
                    ));
                }
                let item = next.remove(find(&feature_id)?);
                next.insert(index as usize, item);
            }
        }
        if next == scene.features {
            return Ok(false);
        }
        self.commit_scene_edit(Box::new(SetSceneFeatures::new(scene, next)))?;
        Ok(true)
    }

    pub(crate) fn capture_scene_features(
        &self,
        scene: &Scene,
        held: std::collections::BTreeSet<uuid::Uuid>,
    ) -> Result<Option<FeatureCapture>, SessionError> {
        let mut sources = Vec::new();
        let mut budget = SourceBudget::default();
        for f in scene.features.iter().filter(|f| f.visible && !f.suppressed) {
            match Source::capture(&self.project, f.layer, &f.key_column, &f.key, &mut budget) {
                Ok(source) => sources.push((f.clone(), source)),
                Err(SessionError::Validation(_)) if held.contains(&f.id) => continue,
                Err(error) => return Err(error),
            }
        }
        if sources.is_empty() {
            return Ok(None);
        }
        Ok(Some(FeatureCapture {
            sources,
            held,
            db: self
                .db
                .as_ref()
                .ok_or(SessionError::NoDatabase)?
                .pending_clone()?,
            version: self.mask_version().ok_or(SessionError::NoDatabase)?,
        }))
    }
}

pub(crate) struct FeatureCapture {
    sources: Vec<(SceneFeature, Source)>,
    // Only page/review reads may omit a broken binding if its saved label
    // keeps the original identity and explicitly reports it for repair.
    held: std::collections::BTreeSet<uuid::Uuid>,
    db: PendingDatabase,
    pub version: DataVersion,
}

impl FeatureCapture {
    pub fn read(
        self,
        scene: &Scene,
        control: &carto_terrain::TerrainReadControl,
        mut routes: Option<&mut crate::scene_surface::scene_routes::RouteMeasures>,
    ) -> Result<Vec<FeatureOverlay>, SessionError> {
        control.check_cancelled()?;
        let db = self.db.initialize()?;
        let mut overlays = Vec::new();
        let mut left = 65_536usize;
        for (binding, source) in self.sources {
            control.check_cancelled()?;
            let (live, mut overlay, row_id) = match source.read(&db, scene, binding.height) {
                Ok(found) => found,
                Err(SessionError::Validation(_) | SessionError::Data(_))
                    if self.held.contains(&binding.id) =>
                {
                    continue;
                }
                Err(error) => return Err(error),
            };
            if live.geometry_hash != binding.geometry_hash
                || live.role != binding.role
                || live.source_version != binding.source_version
            {
                if self.held.contains(&binding.id) {
                    continue;
                }
                return Err(problem(
                    "/key",
                    "source_changed",
                    format!(
                        "Feature “{}” changed. Review its link or hide it in Scene Layers.",
                        binding.key
                    ),
                ));
            }
            overlay.feature_id = binding.id;
            left=left.checked_sub(overlay.path.vertex_count()).ok_or_else(||problem("/features","range","A draft can show up to 65,536 selected source vertices. Hide some features."))?;
            if let Some(routes) = routes.as_deref_mut()
                && let Some(lengths) = routes.edges.get_mut(&binding.id)
            {
                if !crate::scene_surface::scene_routes::supported(&overlay) {
                    return Err(problem(
                        "/feature_ids",
                        "unsupported",
                        format!(
                            "Route “{}” is hidden or lacks a visible ground stroke. Review its scene style.",
                            binding.key
                        ),
                    ));
                }
                let grid = scene.surface.grid.crs.to_auth_string();
                let link =
                    source.route_source(row_id, &binding.geometry_hash, &grid, &overlay.path);
                let result =
                    carto_data::measurement::route_segments_m(&db, link, &routes.policy, control);
                control.check_cancelled()?;
                *lengths = result.map_err(|e| {
                    problem(
                        "/feature_ids",
                        e.code,
                        format!("Route “{}”. {}", binding.key, e.message),
                    )
                })?;
            }
            overlays.push(overlay);
        }
        Ok(overlays)
    }
}
