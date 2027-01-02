//! The scene worker builds drafts outside the session lock. Returning them
//! grants no mutation permission. Apply uses the ordinary frame edit.
use crate::{Engine, EngineError, SceneCamera, TerrainOperationControl};
use carto_session::scene_surface::scene_compare as session;
use std::sync::Arc;

#[derive(Clone, Copy, uniffi::Enum)]
pub enum SceneVisibility {
    Clear,
    Occluded,
    Outside,
    Unknown,
    Borderline,
}

#[derive(Clone, uniffi::Record)]
pub struct SceneVisibilityCounts {
    pub clear: u32,
    pub occluded: u32,
    pub outside: u32,
    pub unknown: u32,
    pub borderline: u32,
}

#[derive(Clone, uniffi::Record)]
pub struct SceneAnchorReview {
    pub feature_id: String,
    pub easting_m: f64,
    pub northing_m: f64,
    pub derived: bool,
    pub status: SceneVisibility,
    pub x: Option<f64>,
    pub y: Option<f64>,
    pub area: Option<SceneVisibilityCounts>,
}

#[derive(Clone, uniffi::Record)]
pub struct SceneCameraCandidate {
    pub name: String,
    pub camera: SceneCamera,
    pub anchors: Vec<SceneAnchorReview>,
    pub water: Option<SceneVisibilityCounts>,
    pub rgba: Vec<u8>,
}

#[derive(Clone, uniffi::Record)]
pub struct SceneComparison {
    pub art_id: String,
    pub revision: u64,
    pub width: u32,
    pub height: u32,
    pub spacing_m: f64,
    pub routes_omitted: bool,
    pub candidates: Vec<SceneCameraCandidate>,
}

impl From<session::VisibilityCounts> for SceneVisibilityCounts {
    fn from(v: session::VisibilityCounts) -> Self {
        Self {
            clear: v.clear,
            occluded: v.occluded,
            outside: v.outside,
            unknown: v.unknown,
            borderline: v.borderline,
        }
    }
}

impl From<session::Visibility> for SceneVisibility {
    fn from(v: session::Visibility) -> Self {
        use session::Visibility;
        match v {
            Visibility::Clear => Self::Clear,
            Visibility::Occluded => Self::Occluded,
            Visibility::Outside => Self::Outside,
            Visibility::Unknown => Self::Unknown,
            Visibility::Borderline => Self::Borderline,
        }
    }
}

impl From<session::SceneAnchorReview> for SceneAnchorReview {
    fn from(v: session::SceneAnchorReview) -> Self {
        Self {
            feature_id: v.feature_id,
            easting_m: v.easting_m,
            northing_m: v.northing_m,
            derived: v.derived,
            status: v.status.into(),
            x: v.x,
            y: v.y,
            area: v.area.map(Into::into),
        }
    }
}

impl From<session::SceneCameraCandidate> for SceneCameraCandidate {
    fn from(v: session::SceneCameraCandidate) -> Self {
        Self {
            name: v.name,
            camera: v.camera.into(),
            anchors: v.anchors.into_iter().map(Into::into).collect(),
            water: v.water.map(Into::into),
            rgba: v.rgba,
        }
    }
}

impl From<session::SceneComparison> for SceneComparison {
    fn from(v: session::SceneComparison) -> Self {
        Self {
            art_id: v.art_id,
            revision: v.revision,
            width: v.width,
            height: v.height,
            spacing_m: v.spacing_m,
            routes_omitted: v.routes_omitted,
            candidates: v.candidates.into_iter().map(Into::into).collect(),
        }
    }
}

#[uniffi::export]
impl Engine {
    pub fn compare_terrain_frame(
        &self,
        art_id: String,
        feature_ids: Vec<String>,
        expected_revision: u64,
        control: Arc<TerrainOperationControl>,
    ) -> Result<SceneComparison, EngineError> {
        let snapshot = self.with(|session| {
            session.snapshot_scene_comparison(
                &art_id,
                &feature_ids,
                expected_revision,
                control.control.clone(),
            )
        })?;
        let prepared = snapshot.prepare()?;
        let report = self.with(|session| session.finish_scene_comparison(prepared))?;
        Ok(report.into())
    }
}
