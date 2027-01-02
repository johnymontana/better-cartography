//! Off-lock physical route inspection on the current terrain frame.
use crate::{Engine, EngineError, TerrainOperationControl};
use carto_core::measurement::MeasurementMethod;
use carto_session::scene_surface::scene_routes as session;
use std::sync::Arc;

#[derive(Clone, uniffi::Record)]
pub struct SceneRouteReport {
    pub art_id: String,
    pub revision: u64,
    pub spacing_m: f64,
    pub measurement_method: String,
    pub routes: Vec<SceneRouteReview>,
}

#[derive(Clone, uniffi::Record)]
pub struct SceneRouteReview {
    pub feature_id: String,
    pub total_m: f64,
    pub visible_m: f64,
    pub hidden_m: f64,
    pub clipped_m: f64,
    pub unknown_m: f64,
    pub required_gap: bool,
    pub run_count: u32,
    pub runs: Vec<SceneRouteRun>,
}

#[derive(Clone, uniffi::Record)]
pub struct SceneRouteRun {
    pub start_m: f64,
    pub end_m: f64,
    pub phase_pt: f64,
    pub mid_x_pt: f64,
    pub mid_y_pt: f64,
}

impl From<session::SceneRouteRun> for SceneRouteRun {
    fn from(v: session::SceneRouteRun) -> Self {
        Self {
            start_m: v.start_m,
            end_m: v.end_m,
            phase_pt: v.phase_pt,
            mid_x_pt: v.mid_x_pt,
            mid_y_pt: v.mid_y_pt,
        }
    }
}
impl From<session::SceneRouteReview> for SceneRouteReview {
    fn from(v: session::SceneRouteReview) -> Self {
        Self {
            feature_id: v.feature_id,
            total_m: v.total_m,
            visible_m: v.visible_m,
            hidden_m: v.hidden_m,
            clipped_m: v.clipped_m,
            unknown_m: v.unknown_m,
            required_gap: v.required_gap,
            run_count: v.run_count,
            runs: v.runs.into_iter().map(Into::into).collect(),
        }
    }
}
impl From<session::SceneRouteReport> for SceneRouteReport {
    fn from(v: session::SceneRouteReport) -> Self {
        Self {
            art_id: v.art_id,
            revision: v.revision,
            spacing_m: v.spacing_m,
            measurement_method: match v.measurement_method {
                MeasurementMethod::Ellipsoidal => "Ellipsoidal",
                MeasurementMethod::Planar => "Planar",
            }
            .into(),
            routes: v.routes.into_iter().map(Into::into).collect(),
        }
    }
}

#[uniffi::export]
impl Engine {
    pub fn inspect_terrain_routes(
        &self,
        art_id: String,
        feature_ids: Vec<String>,
        expected_revision: u64,
        control: Arc<TerrainOperationControl>,
    ) -> Result<SceneRouteReport, EngineError> {
        let snapshot = self.with(|s| {
            s.snapshot_scene_routes(
                &art_id,
                &feature_ids,
                expected_revision,
                control.control.clone(),
            )
        })?;
        let prepared = snapshot.prepare()?;
        let report = self.with(|s| s.finish_scene_routes(prepared))?;
        Ok(report.into())
    }
}
