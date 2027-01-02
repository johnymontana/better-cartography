//! Typed transport for authored 3D scenes. No scene JSON crosses the UI boundary.
use crate::{Engine, EngineError};
use carto_session::{Bbox, terrain_scene as model};

/// Coordinates in the prepared grid's metre CRS, independent of the map view.
#[derive(Debug, Clone, Copy, PartialEq, uniffi::Record)]
pub struct TerrainSceneExtent {
    pub min_x: f64,
    pub min_y: f64,
    pub max_x: f64,
    pub max_y: f64,
}

impl From<Bbox> for TerrainSceneExtent {
    fn from(b: Bbox) -> Self {
        Self {
            min_x: b.min_x,
            min_y: b.min_y,
            max_x: b.max_x,
            max_y: b.max_y,
        }
    }
}

impl From<TerrainSceneExtent> for Bbox {
    fn from(b: TerrainSceneExtent) -> Self {
        Self::new(b.min_x, b.min_y, b.max_x, b.max_y)
    }
}

#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct TerrainSceneSummary {
    pub scene_id: String,
    pub name: String,
    pub revision: u64,
    pub layer_id: String,
    pub layer_name: Option<String>,
    pub source_current: bool,
    pub uses_linked_files: bool,
    pub project_crs: String,
    pub grid_crs: String,
    pub crop: TerrainSceneExtent,
    pub style_scale_denominator: f64,
}

impl From<model::TerrainSceneSummary> for TerrainSceneSummary {
    fn from(s: model::TerrainSceneSummary) -> Self {
        Self {
            scene_id: s.scene_id,
            name: s.name,
            revision: s.revision,
            layer_id: s.layer_id,
            layer_name: s.layer_name,
            source_current: s.source_current,
            uses_linked_files: s.uses_linked_files,
            project_crs: s.project_crs,
            grid_crs: s.grid_crs,
            crop: s.crop.into(),
            style_scale_denominator: s.style_scale_denominator,
        }
    }
}

#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct TerrainSceneSource {
    pub layer_id: String,
    pub name: String,
    pub grid_crs: String,
    pub extent: TerrainSceneExtent,
    pub style_scale_denominator: f64,
    pub uses_linked_files: bool,
}

#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct TerrainSceneCatalog {
    pub revision: u64,
    pub edit_blocker: Option<String>,
    pub scenes: Vec<TerrainSceneSummary>,
    pub sources: Vec<TerrainSceneSource>,
}

#[uniffi::export]
impl Engine {
    pub fn terrain_scenes(&self) -> Result<TerrainSceneCatalog, EngineError> {
        self.with(|session| {
            let catalog = session.terrain_scenes();
            Ok(TerrainSceneCatalog {
                revision: catalog.revision,
                edit_blocker: catalog.edit_blocker,
                scenes: catalog.scenes.into_iter().map(Into::into).collect(),
                sources: catalog
                    .sources
                    .into_iter()
                    .map(|source| TerrainSceneSource {
                        layer_id: source.layer_id,
                        name: source.name,
                        grid_crs: source.grid_crs,
                        extent: source.extent.into(),
                        style_scale_denominator: source.style_scale_denominator,
                        uses_linked_files: source.uses_linked_files,
                    })
                    .collect(),
            })
        })
    }

    pub fn create_terrain_scene(
        &self,
        layer_id: String,
        name: String,
        crop: Option<TerrainSceneExtent>,
        style_scale_denominator: Option<f64>,
        expected_revision: u64,
    ) -> Result<TerrainSceneSummary, EngineError> {
        self.with(|session| {
            session
                .create_terrain_scene(
                    &layer_id,
                    &name,
                    crop.map(Into::into),
                    style_scale_denominator,
                    expected_revision,
                )
                .map(Into::into)
        })
    }

    pub fn rename_terrain_scene(
        &self,
        scene_id: String,
        name: String,
        expected_revision: u64,
    ) -> Result<bool, EngineError> {
        self.with(|session| session.rename_terrain_scene(&scene_id, &name, expected_revision))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scene_catalog_requires_no_page_and_rejects_unknown_ids_without_a_commit() {
        let engine = Engine::new();
        let empty = engine.terrain_scenes().unwrap();
        assert!(empty.scenes.is_empty() && empty.sources.is_empty());
        assert!(
            engine
                .create_terrain_scene(
                    uuid::Uuid::new_v4().to_string(),
                    "Tetons".into(),
                    None,
                    None,
                    empty.revision,
                )
                .is_err()
        );
        assert!(
            engine
                .rename_terrain_scene(
                    uuid::Uuid::new_v4().to_string(),
                    "East face".into(),
                    empty.revision,
                )
                .is_err()
        );
        assert_eq!(engine.terrain_scenes().unwrap(), empty);
    }
}
