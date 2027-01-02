//! Authored 3D scenes (#1269), independent of the 2D renderer's scene cache.
//! Catalog reads compare prepared metadata and managed leases only. Reading a
//! list must never re-open a linked file, contact a provider, or create a page.

use std::collections::BTreeMap;

use carto_core::command::Command;
use carto_core::scene::{CreateScene, RenameScene, Scene, SurfaceBinding};
use carto_core::terrain::{TerrainDocument, TerrainLocation};
use carto_core::{Bbox, Layer, LayerId, LayerKind, SceneId};
use serde::Serialize;

use crate::terrain_source::problem;
use crate::{Session, SessionError};

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct TerrainSceneSummary {
    pub scene_id: String,
    pub name: String,
    pub revision: u64,
    pub layer_id: String,
    pub layer_name: Option<String>,
    /// The prepared layer still has the bound generation and all managed
    /// assets. This does not claim to have verified an external file.
    pub source_current: bool,
    pub uses_linked_files: bool,
    pub project_crs: String,
    pub grid_crs: String,
    /// Processing-grid metres, regardless of the map's display projection.
    pub crop: Bbox,
    pub style_scale_denominator: f64,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct TerrainSceneSource {
    pub layer_id: String,
    pub name: String,
    pub grid_crs: String,
    pub extent: Bbox,
    pub style_scale_denominator: f64,
    pub uses_linked_files: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct TerrainSceneCatalog {
    /// Pass the revision of this exact read back with either edit.
    pub revision: u64,
    /// Empty for authoring. Reading and exporting remain available.
    pub edit_blocker: Option<String>,
    pub scenes: Vec<TerrainSceneSummary>,
    pub sources: Vec<TerrainSceneSource>,
}

fn scene_name(name: &str) -> Result<&str, SessionError> {
    let name = name.trim();
    carto_core::scene::validate_scene_name(name).map_err(|e| problem("/name", "format", e))?;
    Ok(name)
}

fn linked(document: &TerrainDocument) -> bool {
    document
        .sources
        .iter()
        .any(|source| !matches!(source.location, TerrainLocation::Managed { .. }))
}

impl TerrainSceneSummary {
    fn from_scene(scene: &Scene, layer: Option<&Layer>, source_current: bool) -> Self {
        Self {
            scene_id: scene.id.to_string(),
            name: scene.name.clone(),
            revision: scene.revision,
            layer_id: scene.surface.layer.to_string(),
            layer_name: layer.map(|l| l.name.clone()),
            source_current,
            uses_linked_files: matches!(layer.map(|l| &l.kind),
                Some(LayerKind::Terrain { document }) if linked(document)),
            project_crs: scene.project_crs.to_auth_string(),
            grid_crs: scene.surface.grid.crs.to_auth_string(),
            crop: scene.crop,
            style_scale_denominator: scene.style_scale_denominator,
        }
    }
}

impl Session {
    pub fn terrain_scenes(&self) -> TerrainSceneCatalog {
        // Several compositions can share one source. Compute its ordered
        // generation once, even if the layer is locked after authoring.
        fn collect(
            session: &Session,
            layers: &[Layer],
            surfaces: &mut BTreeMap<LayerId, SurfaceBinding>,
            sources: &mut Vec<TerrainSceneSource>,
        ) {
            for layer in layers {
                match &layer.kind {
                    LayerKind::Group { children } => collect(session, children, surfaces, sources),
                    LayerKind::Terrain { document } => {
                        let Some(scale) = document.map_scale_denominator else {
                            continue;
                        };
                        if session
                            .terrain_assets
                            .require(&document.managed_files)
                            .is_err()
                        {
                            continue;
                        }
                        let Ok(surface) = SurfaceBinding::from_layer(&session.project, layer.id)
                        else {
                            continue;
                        };
                        if session.project.lock_holder(layer.id).is_none() {
                            sources.push(TerrainSceneSource {
                                layer_id: layer.id.to_string(),
                                name: layer.name.clone(),
                                grid_crs: surface.grid.crs.to_auth_string(),
                                extent: surface.extent(),
                                style_scale_denominator: scale,
                                uses_linked_files: linked(document),
                            });
                        }
                        surfaces.insert(layer.id, surface);
                    }
                    _ => {}
                }
            }
        }
        let mut surfaces = BTreeMap::new();
        let mut sources = Vec::new();
        collect(self, &self.project.layers, &mut surfaces, &mut sources);
        let scenes = self
            .project
            .scenes
            .iter()
            .map(|scene| {
                let id = scene.surface.layer;
                TerrainSceneSummary::from_scene(
                    scene,
                    self.project.layer(id),
                    surfaces.get(&id) == Some(&scene.surface),
                )
            })
            .collect();
        TerrainSceneCatalog {
            revision: self.revision(),
            edit_blocker: self.scene_edit_blocker().map(str::to_owned),
            scenes,
            sources,
        }
    }

    pub fn create_terrain_scene(
        &mut self,
        layer_id: &str,
        name: &str,
        crop: Option<Bbox>,
        style_scale_denominator: Option<f64>,
        expected_revision: u64,
    ) -> Result<TerrainSceneSummary, SessionError> {
        self.check_revision(Some(expected_revision))?;
        self.terrain_writable()?;
        let layer = self.existing_layer(layer_id)?;
        self.check_unlocked(layer)?;
        let selected = self.project.layer(layer);
        let Some(LayerKind::Terrain { document }) = selected.map(|l| &l.kind) else {
            return Err(problem(
                "/layer_id",
                "type",
                "Choose a prepared terrain layer.",
            ));
        };
        self.terrain_assets.require(&document.managed_files)?;
        let scale = document.map_scale_denominator.ok_or_else(|| {
            problem(
                "/layer_id",
                "missing_target",
                "Prepare the terrain layer and its map scale first.",
            )
        })?;
        let scale = style_scale_denominator.unwrap_or(scale);
        if !scale.is_finite() || scale <= 0. {
            return Err(problem(
                "/style_scale_denominator",
                "range",
                "Choose a positive, finite scale denominator.",
            ));
        }
        let scene = Scene::new(&self.project, layer, scene_name(name)?.into(), crop, scale)
            .map_err(|e| problem("", "engine", e))?;
        // A deserialized grid can have numerically plausible dimensions but
        // an angular or non-metric CRS. Check the grid itself, never interpret
        // the scene crop as degrees in the display projection.
        let grid = &scene.surface.grid;
        carto_data::terrain::processing_grid_extent(grid, &grid.crs.to_auth_string())?;
        let summary = TerrainSceneSummary::from_scene(&scene, selected, true);
        self.commit_scene_edit(Box::new(CreateScene::new(scene)))?;
        Ok(summary)
    }

    pub fn rename_terrain_scene(
        &mut self,
        scene_id: &str,
        name: &str,
        expected_revision: u64,
    ) -> Result<bool, SessionError> {
        self.check_revision(Some(expected_revision))?;
        self.terrain_writable()?;
        let scene = scene_id
            .parse::<SceneId>()
            .ok()
            .and_then(|id| self.project.scene(id))
            .ok_or_else(|| problem("/scene_id", "missing_target", "3D scene not found."))?;
        let name = scene_name(name)?;
        if scene.name == name {
            return Ok(false);
        }
        self.commit_scene_edit(Box::new(RenameScene::new(scene.id, name.into())))?;
        Ok(true)
    }

    // Private builds are enabled by a development configuration. A host
    // may withdraw creation privileges, but cannot enable a release binary.
    pub(crate) fn scene_edit_blocker(&self) -> Option<&'static str> {
        let development =
            cfg!(any(debug_assertions, test)) || option_env!("CARTO_SCENE_AUTHORING") == Some("1");
        let read_only = std::env::var_os("CARTO_SCENE_READ_ONLY").is_some();
        scene_access(
            development && !read_only,
            self.package_dir.is_some() || self.migrated_from_schema.is_some(),
            self.project.parent_document_id.is_some(),
            !self.project.scenes.is_empty(),
        )
    }

    // Roll back the command if it would leave a valid but unsavable document.
    pub(crate) fn commit_scene_edit(&mut self, edit: Box<dyn Command>) -> Result<(), SessionError> {
        if let Some(reason) = self.scene_edit_blocker() {
            return Err(problem("/scene_id", "read_only", reason));
        }
        self.history
            .transaction(&mut self.project, edit.label(), |history, project| {
                history.execute(project, edit)?;
                if !crate::package_io::fits_after_import(project.clone())? {
                    return Err(SessionError::Other(
                        "This scene would exceed the project metadata limit.".into(),
                    ));
                }
                Ok(())
            })
    }
}

fn scene_access(
    authoring: bool,
    opened: bool,
    copy: bool,
    has_scenes: bool,
) -> Option<&'static str> {
    if !authoring {
        Some(
            "This build allows scene inspection and existing exports only. Use an opted-in development build to edit scenes.",
        )
    } else if opened && !copy && !has_scenes {
        Some(
            "Save a protected copy and open it before adding experimental scenes. The original stays compatible.",
        )
    } else {
        None
    }
}

#[cfg(test)]
mod access_tests {
    use super::*;
    #[test]
    fn legacy_documents_require_a_copy_and_read_only_overrides_authoring() {
        assert!(scene_access(true, true, false, false).is_some());
        assert!(scene_access(true, true, true, false).is_none());
        assert!(scene_access(true, false, false, false).is_none());
        assert!(scene_access(true, true, false, true).is_none());
        assert!(scene_access(false, true, true, true).is_some());
    }
}
