//! A terrain frame is a one-way link. Opening a file keeps an unresolved
//! link for repair. New links require the exact view in its owning scene.
use super::{ArtError, ArtField, ArtKind, ArtNode, MAX_ART_EXTENT_PT, group};
mod label;
mod requirements;
use crate::{
    Project, SceneId,
    command::CommandError,
    scene_mesh::SceneCamera,
    scene_view::{ScenePose, SceneView, SceneViewId},
};
pub use label::{LABEL_HALO, LABEL_HALO_PT, LABEL_INK, LABEL_SIZE_PT, LABEL_WEIGHT, TerrainLabel};
pub use requirements::{MAX_REQUIRED_FEATURES, TerrainRequirement};

pub(super) fn validate(
    w: f64,
    h: f64,
    scene: SceneId,
    view: SceneViewId,
    camera: Option<SceneCamera>,
    labels: &[TerrainLabel],
    required_features: &[TerrainRequirement],
) -> Result<(), ArtError> {
    if ![w, h]
        .into_iter()
        .all(|side| side as f32 > 0. && side <= MAX_ART_EXTENT_PT)
    {
        return Err(ArtError::new(
            ArtField::SizePt,
            format!("Choose positive terrain frame sides up to {MAX_ART_EXTENT_PT} pt."),
        ));
    }
    if scene.0.is_nil() {
        return Err(ArtError::new(ArtField::SceneId, "Choose a scene."));
    }
    if view.0.is_nil() {
        return Err(ArtError::new(ArtField::ViewId, "Choose a saved view."));
    }
    if let Some(camera) = camera {
        camera
            .validate()
            .map_err(|e| ArtError::new(ArtField::CameraOverride, e))?;
    }
    label::validate(labels).map_err(|e| ArtError::new(ArtField::TerrainLabels, e))?;
    requirements::validate(required_features)
        .map_err(|e| ArtError::new(ArtField::RequiredFeatures, e))
}

fn saved<'a>(project: &'a Project, kind: &ArtKind) -> Result<&'a SceneView, String> {
    let ArtKind::TerrainFrame {
        scene_id, view_id, ..
    } = kind
    else {
        return Err("Choose a terrain frame.".into());
    };
    project
        .scene(*scene_id)
        .ok_or("The scene is missing. Relink this terrain frame to another saved view.")?
        .views
        .as_ref()
        .and_then(|views| views.get(*view_id))
        .ok_or_else(|| {
            "The saved view is missing. Relink this terrain frame to a view of its scene.".into()
        })
}

/// Always inherit the saved crop and colour policy, even after a camera
/// edit. A lock prevents edits but leaves the current illustration visible.
pub fn resolve(project: &Project, kind: &ArtKind) -> Result<ScenePose, String> {
    let mut pose = saved(project, kind)?.pose;
    if let ArtKind::TerrainFrame {
        camera_override: Some(camera),
        ..
    } = kind
    {
        camera.validate()?;
        pose.camera = *camera;
    }
    Ok(pose)
}

pub(crate) fn editable(project: &Project, kind: &ArtKind) -> Result<u64, String> {
    let view = saved(project, kind)?;
    if view.locked {
        return Err(format!(
            "Saved view “{}” is locked. Unlock it or choose another view.",
            view.name
        ));
    }
    Ok(view.revision)
}

pub(crate) fn check_insert(project: &Project, nodes: &[ArtNode]) -> Result<(), CommandError> {
    for node in group::all_nodes(nodes) {
        if matches!(node.kind, ArtKind::TerrainFrame { .. }) {
            editable(project, &node.kind).map_err(CommandError::Other)?;
        }
    }
    Ok(())
}

/// Hidden, nested and locally overridden frames still consume the view.
pub(crate) fn check_unused(
    project: &Project,
    scene: SceneId,
    view: Option<SceneViewId>,
) -> Result<(), String> {
    for page in &project.pages {
        for node in group::all_nodes(&page.items) {
            if let ArtKind::TerrainFrame {
                scene_id, view_id, ..
            } = node.kind
                && scene_id == scene
                && view.is_none_or(|id| id == view_id)
            {
                return Err(format!(
                    "Relink or remove terrain frame “{}” on page “{}” before deleting its {}.",
                    node.name,
                    page.name,
                    if view.is_some() {
                        "saved view"
                    } else {
                        "scene"
                    }
                ));
            }
        }
    }
    Ok(())
}
