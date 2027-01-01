//! Inspect selected draped routes on exactly the terrain, crop and film
//! used by the page. A required section is never joined across a gap.
use super::{PreparedSceneSurface, SceneSurfaceSnapshot, SurfaceTask, route};
use crate::{
    JobId, JobRequest, Session, SessionError, Started, page_terrain::raster_size,
    terrain_source::problem,
};
use carto_core::{
    ArtKind,
    feature_override::SourcePath,
    measurement::{MeasurementMethod, MeasurementPolicy},
    scene_feature::{SceneHeight, SceneRole},
    scene_mesh::features::FeatureOverlay,
    scene_view::ScenePose,
};
use carto_terrain::{TerrainMemoryReservation, TerrainReadControl};
use serde::Serialize;
use std::collections::BTreeMap;
use uuid::Uuid;

/// Total outside width, including the inset stroke. Both page and inspector
/// solve the entire casing footprint.
pub(crate) const ROUTE_CASING_PT: f64 = 3.;

pub(crate) fn supported(f: &FeatureOverlay) -> bool {
    matches!(
        &f.path,
        SourcePath::LineString(_) | SourcePath::MultiLineString(_)
    ) && f.height == SceneHeight::Ground
        && f.color.a > 0
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct SceneRouteReport {
    pub art_id: String,
    pub revision: u64,
    pub spacing_m: f64,
    pub measurement_method: MeasurementMethod,
    pub routes: Vec<SceneRouteReview>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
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

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct SceneRouteRun {
    /// Cumulative ground metres in source order, including earlier parts.
    pub start_m: f64,
    pub end_m: f64,
    pub phase_pt: f64,
    /// Centre of the visible polyline in frame-local points before placement.
    pub mid_x_pt: f64,
    pub mid_y_pt: f64,
}

pub(crate) struct RouteMeasures {
    pub policy: MeasurementPolicy,
    pub edges: BTreeMap<Uuid, Vec<f64>>,
}

pub struct SceneRoutesSnapshot {
    art_id: String,
    pose: ScenePose,
    size_pt: [f64; 2],
    surface: SceneSurfaceSnapshot,
    targets: Vec<Uuid>,
    measures: RouteMeasures,
}

pub struct PreparedSceneRoutes {
    surface: PreparedSceneSurface,
    report: SceneRouteReport,
    _memory: TerrainMemoryReservation,
}

fn invalid_target() -> SessionError {
    problem(
        "/feature_ids",
        "unsupported",
        "Choose 1–8 distinct visible ground routes from this scene. Bridges, tunnels and altitude-bearing paths require separate review.",
    )
}

impl Session {
    pub fn inspect_terrain_routes(
        &self,
        art_id: &str,
        feature_ids: &[String],
        expected_revision: u64,
        control: TerrainReadControl,
    ) -> Result<SceneRouteReport, SessionError> {
        let snapshot =
            self.snapshot_scene_routes(art_id, feature_ids, expected_revision, control)?;
        self.finish_scene_routes(snapshot.prepare()?)
    }

    pub(crate) fn inspect_terrain_routes_job(
        &self,
        art_id: &str,
        feature_ids: &[String],
        expected_revision: u64,
        request: JobRequest,
    ) -> Result<Started<(JobId, SceneRouteReport)>, SessionError> {
        let snapshot = match self.capture_routes(
            art_id,
            feature_ids,
            expected_revision,
            TerrainReadControl::new(256 * 1024 * 1024)?,
            request,
        )? {
            Started::Existing(record) => return Ok(Started::Existing(record)),
            Started::New(snapshot) => snapshot,
        };
        let id = snapshot.surface.job_id().clone();
        Ok(Started::New((
            id,
            self.finish_scene_routes(snapshot.prepare()?)?,
        )))
    }

    pub fn snapshot_scene_routes(
        &self,
        art_id: &str,
        feature_ids: &[String],
        expected_revision: u64,
        control: TerrainReadControl,
    ) -> Result<SceneRoutesSnapshot, SessionError> {
        self.capture_routes(
            art_id,
            feature_ids,
            expected_revision,
            control,
            JobRequest::default(),
        )?
        .into_new()
    }

    fn capture_routes(
        &self,
        art_id: &str,
        feature_ids: &[String],
        expected_revision: u64,
        control: TerrainReadControl,
        request: JobRequest,
    ) -> Result<Started<SceneRoutesSnapshot>, SessionError> {
        self.check_revision(Some(expected_revision))?;
        control.check_cancelled()?;
        let frame = self.terrain_frame(art_id)?;
        let pose = frame.pose.ok_or_else(|| {
            problem(
                "/art_id",
                "missing_target",
                "Relink this terrain frame to a saved view.",
            )
        })?;
        self.check_comparison_clip(art_id, frame.width, frame.height)?;
        if !(1..=8).contains(&feature_ids.len()) {
            return Err(invalid_target());
        }
        let scene = crate::scene_view::target(&self.project, &frame.scene_id)?;
        let mut targets = Vec::with_capacity(feature_ids.len());
        for name in feature_ids {
            let id = Uuid::parse_str(name).map_err(|_| invalid_target())?;
            if targets.contains(&id)
                || !scene.features.iter().any(|f| {
                    f.id == id
                        && f.visible
                        && !f.suppressed
                        && f.role == SceneRole::Route
                        && f.height == SceneHeight::Ground
                })
            {
                return Err(invalid_target());
            }
            targets.push(id);
        }
        let measures = RouteMeasures {
            policy: self.measurement_policy().policy,
            edges: targets.iter().map(|&id| (id, Vec::new())).collect(),
        };
        // The settled page draws lettered placements on the native lattice
        // and reduces it for other placements of the very same scene.
        let lettering = matches!(
            self.project.art(self.existing_art(art_id)?).map(|n| &n.kind),
            Some(ArtKind::TerrainFrame { labels, .. }) if !labels.is_empty()
        );
        Ok(self
            .capture_scene_surface(
                &frame.scene_id,
                None,
                expected_revision,
                control,
                request,
                SurfaceTask::Routes { lettering },
            )?
            .map(|surface| SceneRoutesSnapshot {
                art_id: frame.art_id,
                pose,
                size_pt: [frame.width, frame.height],
                surface,
                targets,
                measures,
            }))
    }

    pub fn finish_scene_routes(
        &self,
        prepared: PreparedSceneRoutes,
    ) -> Result<SceneRouteReport, SessionError> {
        let surface = prepared.surface;
        if surface.job.cancel_requested() || surface.proof.control.check_cancelled().is_err() {
            return surface
                .job
                .finish(Err(SessionError::Cancelled), Vec::new(), None);
        }
        self.finish_scene_surface(surface)?;
        Ok(prepared.report)
    }
}

impl SceneRoutesSnapshot {
    pub fn prepare(mut self) -> Result<PreparedSceneRoutes, SessionError> {
        let surface = self.surface.prepare_with_routes(Some(&mut self.measures))?;
        let grid = &surface.result;
        let control = &surface.proof.control;
        let film = raster_size(self.size_pt[0], self.size_pt[1]);
        let work = (|| {
            // The solver reserves its own temporary memory. Keep the returned
            // polyline and at most eight 2,048-run summaries bounded too.
            let memory = control.reserve_bytes(2 * 1024 * 1024)?;
            let mut routes = Vec::with_capacity(self.targets.len());
            for id in &self.targets {
                if !surface.job.progress(
                    "routes",
                    routes.len() as u64,
                    Some(self.targets.len() as u64),
                ) {
                    return Err(SessionError::Cancelled);
                }
                control.check_cancelled()?;
                let feature = grid
                    .features
                    .iter()
                    .find(|f| f.feature_id == *id && supported(f))
                    .ok_or_else(invalid_target)?;
                let edges = &self.measures.edges[id];
                let solution = route::solve(
                    grid,
                    self.pose,
                    film,
                    self.size_pt,
                    feature,
                    ROUTE_CASING_PT,
                    Some(edges),
                    control,
                )?;
                let total = edges.iter().sum::<f64>();
                let accounted = solution.visible_m
                    + solution.hidden_m
                    + solution.unknown_m
                    + solution.clipped_m;
                let tolerance = self.measures.policy.tolerance_m;
                if !total.is_finite()
                    || total <= 0.
                    || !accounted.is_finite()
                    || (accounted - total).abs() > tolerance
                    || (solution.total_m - total).abs() > tolerance
                {
                    return Err(problem(
                        "/feature_ids",
                        "measurement",
                        "The visible and missing sections do not account for the complete ground route.",
                    ));
                }
                let runs = solution
                    .runs
                    .iter()
                    .map(summarize)
                    .collect::<Result<Vec<_>, _>>()?;
                routes.push(SceneRouteReview {
                    feature_id: id.to_string(),
                    total_m: total,
                    visible_m: solution.visible_m,
                    hidden_m: solution.hidden_m,
                    unknown_m: solution.unknown_m,
                    clipped_m: solution.clipped_m,
                    required_gap: solution.hidden_m > 0.
                        || solution.unknown_m > 0.
                        || solution.clipped_m > 0.,
                    run_count: runs.len() as u32,
                    runs,
                });
            }
            control.check_cancelled()?;
            Ok((memory, routes))
        })();
        let (memory, routes) = match work {
            Ok(value) => value,
            Err(error) => return surface.job.finish(Err(error), Vec::new(), None),
        };
        let report = SceneRouteReport {
            art_id: self.art_id,
            revision: grid.revision,
            spacing_m: grid.resolution_m * f64::from(grid.stride),
            measurement_method: self.measures.policy.method,
            routes,
        };
        Ok(PreparedSceneRoutes {
            surface,
            report,
            _memory: memory,
        })
    }
}

fn summarize(run: &route::RouteRun) -> Result<SceneRouteRun, SessionError> {
    let length = |edge: &[[f64; 2]]| (edge[1][0] - edge[0][0]).hypot(edge[1][1] - edge[0][1]);
    let mut left = run.points_pt.windows(2).map(length).sum::<f64>() * 0.5;
    for pair in run.points_pt.windows(2) {
        let span = length(pair);
        if span > 0. && left <= span {
            let at = |i: usize| pair[0][i] + (pair[1][i] - pair[0][i]) * (left / span);
            return Ok(SceneRouteRun {
                start_m: run.start_m,
                end_m: run.end_m,
                phase_pt: run.phase_pt,
                mid_x_pt: at(0),
                mid_y_pt: at(1),
            });
        }
        left -= span;
    }
    Err(problem(
        "/feature_ids",
        "projection",
        "A visible route section has no usable projected span. Review the camera.",
    ))
}

#[cfg(test)]
pub(crate) mod tests;
