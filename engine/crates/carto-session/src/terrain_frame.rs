//! A page-local camera can be edited or discarded without changing a saved
//! view. Keep both stable IDs even when the view is missing, so the author can
//! inspect the broken link and explicitly relink this frame alone.
use crate::{
    Session, SessionError,
    scene_links::SceneLink,
    scene_view::{SceneViewSummary, target},
    terrain_source::problem,
};
use carto_core::{
    LayerKind, Project, SceneId,
    art::{ArtKind, ArtNode, PageId, group, terrain_frame::resolve},
    command::{AddArt, SetTerrainFrame},
    scene::Scene,
    scene_mesh::SceneCamera,
    scene_view::{ScenePose, SceneViewId},
};
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TerrainFrameSpec {
    /// Top-left in trim-relative page points, y down.
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
    pub scene_id: String,
    pub view_id: String,
    /// Optional map frame on this page. Never stored as a dependency.
    pub copy_map_id: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct TerrainFrameInfo {
    pub art_id: String,
    pub page_id: String,
    pub scene_id: String,
    pub view_id: String,
    pub scene_name: Option<String>,
    pub view_name: Option<String>,
    pub width: f64,
    pub height: f64,
    pub revision: u64,
    pub pose: Option<ScenePose>,
    pub problem: Option<String>,
    pub view_locked: bool,
    pub local_camera: bool,
    /// Persisted print requirements, in the order chosen by the author.
    pub required_feature_ids: Vec<String>,
}

/// Derive every consumer in page order, including nested and hidden frames.
pub(crate) fn links(project: &Project, scene: SceneId) -> Vec<(SceneViewId, SceneLink)> {
    let mut result = Vec::new();
    for page in &project.pages {
        for (index, node) in group::all_nodes(&page.items).into_iter().enumerate() {
            if let ArtKind::TerrainFrame {
                scene_id,
                view_id,
                camera_override,
                ..
            } = node.kind
                && scene_id == scene
            {
                let mode = if camera_override.is_some() {
                    "local camera, linked crop and colors"
                } else {
                    "linked camera"
                };
                result.push((
                    view_id,
                    SceneLink {
                        id: node.id.to_string(),
                        name: format!("{} · {}. {} ({mode})", page.name, index + 1, node.name),
                    },
                ));
            }
        }
    }
    result
}

impl Session {
    /// A duplicate can retain a link only inside its source document.
    /// Generic artwork paths must respect the scene authoring gate too.
    pub(crate) fn check_frame_copies(
        &self,
        nodes: &[ArtNode],
        external: bool,
    ) -> Result<(), SessionError> {
        for node in group::all_nodes(nodes) {
            if let ArtKind::TerrainFrame {
                scene_id, view_id, ..
            } = node.kind
            {
                if external {
                    return Err(problem(
                        "/art_id",
                        "invalid",
                        "A terrain frame requires its source scene. Paste it in the original document.",
                    ));
                }
                if let Some(reason) = self.scene_edit_blocker() {
                    return Err(problem("/scene_id", "read_only", reason));
                }
                self.frame_target(&scene_id.to_string(), &view_id.0.to_string())?;
            }
        }
        Ok(())
    }

    fn frame_target(
        &self,
        scene_id: &str,
        view_id: &str,
    ) -> Result<(&Scene, SceneViewId, ScenePose), SessionError> {
        let scene = target(&self.project, scene_id)?;
        let id = SceneViewSummary::parse_id(view_id)?;
        let view = scene
            .views
            .as_ref()
            .and_then(|views| views.get(id))
            .ok_or_else(|| {
                problem(
                    "/view_id",
                    "missing_target",
                    "Choose a saved view in this scene.",
                )
            })?;
        if view.locked {
            return Err(SessionError::Locked(format!(
                "Unlock saved view “{}” or choose another view.",
                view.name
            )));
        }
        if !scene.surface.is_current(&self.project) {
            return Err(problem(
                "/scene_id",
                "source_changed",
                "Repair the scene’s terrain before editing this frame.",
            ));
        }
        if let Some(LayerKind::Terrain { document }) = self
            .project
            .layer(scene.surface.layer)
            .map(|layer| &layer.kind)
        {
            self.terrain_assets.require(&document.managed_files)?;
        }
        Ok((scene, id, view.pose))
    }

    /// The source map's bounding extent already accounts for its rotation
    /// and scale policy. Densify before projecting into the terrain grid.
    /// Fit the footprint at target height with the saved camera orientation,
    /// respecting the new page aspect. The scene still controls crop/colors.
    fn copy_plan_camera(
        &self,
        page: PageId,
        map_id: &str,
        scene: &Scene,
        pose: ScenePose,
        aspect: f64,
    ) -> Result<SceneCamera, SessionError> {
        let map = self.frame_get(map_id)?;
        if map.record.page_id != page {
            return Err(problem(
                "/copy_map_id",
                "invalid",
                "Choose a map frame on this page.",
            ));
        }
        let crs = scene.surface.grid.crs.to_auth_string();
        let [left, bottom, right, top] =
            crate::art::frame::reproject_extent(map.extent, &map.crs, &crs).ok_or_else(|| {
                problem(
                    "/copy_map_id",
                    "invalid",
                    "This map extent cannot be projected into the scene grid.",
                )
            })?;
        let crop = pose.crop.unwrap_or(scene.crop);
        if left >= right
            || bottom >= top
            || left >= crop.max_x
            || right <= crop.min_x
            || bottom >= crop.max_y
            || top <= crop.min_y
        {
            return Err(problem(
                "/copy_map_id",
                "range",
                "Choose a map extent overlapping the saved terrain view.",
            ));
        }
        let mut camera = pose.camera;
        camera.target_e_m = left + (right - left) / 2.;
        camera.target_n_m = bottom + (top - bottom) / 2.;
        let (sin, cos) = camera.heading_deg.to_radians().sin_cos();
        let across = (right - left) * cos.abs() + (top - bottom) * sin.abs();
        let along = (right - left) * sin.abs() + (top - bottom) * cos.abs();
        camera.width_m = across.max(along * camera.depression_deg.to_radians().sin() * aspect);
        camera
            .validate()
            .map_err(|e| problem("/copy_map_id", "range", e))?;
        Ok(camera)
    }

    pub fn add_terrain_frame(
        &mut self,
        page_id: &str,
        frame: TerrainFrameSpec,
        expected_revision: u64,
    ) -> Result<TerrainFrameInfo, SessionError> {
        self.check_revision(Some(expected_revision))?;
        self.terrain_writable()?;
        let page = self.existing_page(page_id)?;
        let (scene, view_id, pose) = self.frame_target(&frame.scene_id, &frame.view_id)?;
        let camera_override = frame
            .copy_map_id
            .as_deref()
            .map(|id| self.copy_plan_camera(page, id, scene, pose, frame.width / frame.height))
            .transpose()?;
        let kind = ArtKind::TerrainFrame {
            w: frame.width,
            h: frame.height,
            scene_id: scene.id,
            view_id,
            camera_override,
            labels: Vec::new(),
            required_features: Vec::new(),
        };
        let mut node = ArtNode::new("Terrain Frame", kind);
        node.transform[4] = frame.x;
        node.transform[5] = frame.y;
        node.validate()
            .map_err(|e| problem("/frame", "invalid", e.to_string()))?;
        let id = node.id.to_string();
        self.commit_scene_edit(Box::new(AddArt {
            page,
            node,
            index: None,
        }))?;
        self.terrain_frame(&id)
    }

    pub fn terrain_frame(&self, art_id: &str) -> Result<TerrainFrameInfo, SessionError> {
        let record = self.art_get(art_id)?;
        let ArtKind::TerrainFrame {
            scene_id,
            view_id,
            w,
            h,
            camera_override,
            ref required_features,
            ..
        } = record.node.kind
        else {
            return Err(problem("/art_id", "type", "Choose a terrain frame."));
        };
        let scene = self.project.scene(scene_id);
        let view = scene
            .and_then(|s| s.views.as_ref())
            .and_then(|views| views.get(view_id));
        let view_locked = view.is_some_and(|v| v.locked);
        let (pose, issue) = match resolve(&self.project, &record.node.kind) {
            Ok(pose) => {
                let issue = if scene.is_some_and(|s| !s.surface.is_current(&self.project)) {
                    Some("Repair the scene’s terrain before editing this frame.".into())
                } else {
                    self.scene_edit_blocker().map(str::to_owned)
                };
                (Some(pose), issue)
            }
            Err(reason) => (None, Some(reason)),
        };
        Ok(TerrainFrameInfo {
            art_id: record.node.id.to_string(),
            page_id: record.page_id.to_string(),
            scene_id: scene_id.to_string(),
            view_id: view_id.0.to_string(),
            width: w,
            height: h,
            scene_name: scene.map(|s| s.name.clone()),
            view_name: view.map(|v| v.name.clone()),
            revision: self.revision(),
            pose,
            problem: issue,
            view_locked,
            local_camera: camera_override.is_some(),
            required_feature_ids: required_features
                .iter()
                .map(|item| item.feature_id.to_string())
                .collect(),
        })
    }

    /// Replace the frame's required landmarks. Empty selection explicitly
    /// clears the brief. This edit never changes the view or reads source data.
    pub fn set_terrain_requirements(
        &mut self,
        art_id: &str,
        feature_ids: &[String],
        expected_revision: u64,
    ) -> Result<TerrainFrameInfo, SessionError> {
        self.check_revision(Some(expected_revision))?;
        self.terrain_writable()?;
        let id = self.existing_art(art_id)?;
        self.check_art_unlocked(id)?;
        let invalid = |message: String| problem("/feature_ids", "invalid", message);
        if feature_ids.len() > carto_core::art::terrain_frame::MAX_REQUIRED_FEATURES {
            return Err(invalid(
                "Require at most eight landmarks in one terrain frame.".into(),
            ));
        }
        let ids = feature_ids
            .iter()
            .map(|value| {
                uuid::Uuid::parse_str(value).map_err(|_| invalid("Use scene feature UUIDs.".into()))
            })
            .collect::<Result<Vec<_>, _>>()?;
        if let Some(command) = SetTerrainFrame::require(&self.project, id, &ids).map_err(invalid)? {
            self.commit_scene_edit(Box::new(command))?;
        }
        self.terrain_frame(art_id)
    }

    /// A complete gesture, reset or deliberate relink is one history step.
    /// Supplying no camera resumes inheritance, including future view edits.
    pub fn set_terrain_frame(
        &mut self,
        art_id: &str,
        scene_id: &str,
        view_id: &str,
        camera_override: Option<SceneCamera>,
        expected_revision: u64,
    ) -> Result<TerrainFrameInfo, SessionError> {
        self.check_revision(Some(expected_revision))?;
        self.terrain_writable()?;
        let id = self.existing_art(art_id)?;
        self.check_art_unlocked(id)?;
        let (scene, view, _) = self.frame_target(scene_id, view_id)?;
        if let Some(command) =
            SetTerrainFrame::prepare(&self.project, id, scene.id, view, camera_override)
                .map_err(|e| problem("/art_id", "invalid", e))?
        {
            self.commit_scene_edit(Box::new(command))?;
        }
        self.terrain_frame(art_id)
    }
}

#[cfg(test)]
pub(crate) mod tests;
