//! Compare provisional cameras on the same lattice and raster as the page.
//! Only a separate, revision-checked terrain-frame edit can apply a camera.
pub use super::visibility::{Visibility, VisibilityCounts};
use super::{
    PreparedSceneSurface, PreviewPose, SceneSurfaceSnapshot, SurfaceTask,
    visibility::{classify, polygon_samples, water_samples},
};
use crate::{
    JobId, JobRequest, Session, SessionError, Started, page_terrain::raster_size,
    terrain_source::problem,
};
use carto_core::{
    ArtKind,
    feature_override::SourcePath,
    scene_feature::{SceneHeight, SceneRole},
    scene_mesh::{SceneCamera, features::FeatureOverlay},
    scene_view::ScenePose,
};
use carto_terrain::{TerrainMemoryReservation, TerrainReadControl};
use serde::Serialize;
use uuid::Uuid;

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct SceneComparison {
    pub art_id: String,
    pub revision: u64,
    pub width: u32,
    pub height: u32,
    pub spacing_m: f64,
    pub routes_omitted: bool,
    pub candidates: Vec<SceneCameraCandidate>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct SceneCameraCandidate {
    pub name: String,
    pub camera: SceneCamera,
    pub anchors: Vec<SceneAnchorReview>,
    /// Registered water at coverage >= 128, independent of selected polygons.
    pub water: Option<VisibilityCounts>,
    /// Local draft only. Never send image data through the inspect response.
    #[serde(skip)]
    pub rgba: Vec<u8>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct SceneAnchorReview {
    pub feature_id: String,
    pub easting_m: f64,
    pub northing_m: f64,
    pub derived: bool,
    pub status: Visibility,
    /// Frame pixels from the top left. First pixel centre is (0.5, 0.5).
    pub x: Option<f64>,
    pub y: Option<f64>,
    /// Counts of grid centres in this polygon, including unknowns and clips.
    pub area: Option<VisibilityCounts>,
}

pub struct SceneComparisonSnapshot {
    art_id: String,
    targets: Vec<Uuid>,
    pose: ScenePose,
    size: [u32; 2],
    surface: SceneSurfaceSnapshot,
}

pub struct PreparedSceneComparison {
    surface: PreparedSceneSurface,
    report: SceneComparison,
    _memory: TerrainMemoryReservation,
}

fn invalid_target() -> SessionError {
    problem(
        "/feature_ids",
        "invalid",
        "Choose 1–8 distinct visible ground points or areas from this scene.",
    )
}

impl Session {
    pub fn compare_terrain_frame(
        &self,
        art_id: &str,
        feature_ids: &[String],
        expected_revision: u64,
        control: TerrainReadControl,
    ) -> Result<SceneComparison, SessionError> {
        let snapshot =
            self.snapshot_scene_comparison(art_id, feature_ids, expected_revision, control)?;
        self.finish_scene_comparison(snapshot.prepare()?)
    }

    pub(crate) fn compare_terrain_frame_job(
        &self,
        art_id: &str,
        feature_ids: &[String],
        expected_revision: u64,
        request: JobRequest,
    ) -> Result<Started<(JobId, SceneComparison)>, SessionError> {
        let snapshot = match self.capture_comparison(
            art_id,
            feature_ids,
            expected_revision,
            TerrainReadControl::new(256 * 1024 * 1024)?,
            request,
        )? {
            Started::Existing(record) => return Ok(Started::Existing(record)),
            Started::New(snapshot) => snapshot,
        };
        let job_id = snapshot.surface.job_id().clone();
        Ok(Started::New((
            job_id,
            self.finish_scene_comparison(snapshot.prepare()?)?,
        )))
    }

    pub fn snapshot_scene_comparison(
        &self,
        art_id: &str,
        feature_ids: &[String],
        expected_revision: u64,
        control: TerrainReadControl,
    ) -> Result<SceneComparisonSnapshot, SessionError> {
        self.capture_comparison(
            art_id,
            feature_ids,
            expected_revision,
            control,
            JobRequest::default(),
        )?
        .into_new()
    }

    fn capture_comparison(
        &self,
        art_id: &str,
        feature_ids: &[String],
        expected_revision: u64,
        control: TerrainReadControl,
        request: JobRequest,
    ) -> Result<Started<SceneComparisonSnapshot>, SessionError> {
        self.check_revision(Some(expected_revision))?;
        control.check_cancelled()?;
        let frame = self.terrain_frame(art_id)?;
        if let Some(reason) = frame.problem {
            return Err(problem("/art_id", "unavailable", reason));
        }
        if frame.view_locked {
            return Err(SessionError::Locked(
                "Unlock this saved view before comparing cameras.".into(),
            ));
        }
        let pose = frame.pose.ok_or_else(|| {
            problem(
                "/art_id",
                "missing_target",
                "Relink the terrain frame first.",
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
                        && f.height == SceneHeight::Ground
                        && matches!(f.role, SceneRole::Marker | SceneRole::Area)
                })
            {
                return Err(invalid_target());
            }
            targets.push(id);
        }
        Ok(self
            .capture_scene_surface(
                &frame.scene_id,
                None,
                expected_revision,
                control,
                request,
                SurfaceTask::Compare,
            )?
            .map(|surface| SceneComparisonSnapshot {
                art_id: frame.art_id,
                targets,
                pose,
                size: raster_size(frame.width, frame.height),
                surface,
            }))
    }

    /// Terrain depths describe the rectangular frame. Reject extra page or
    /// group clips rather than treating clipped samples as visible.
    pub(super) fn check_comparison_clip(
        &self,
        art_id: &str,
        width: f64,
        height: f64,
    ) -> Result<(), SessionError> {
        let id = self.existing_art(art_id)?;
        self.check_art_unlocked(id)?;
        check_frame_clip(&self.project, id, width, height)
    }

    pub fn finish_scene_comparison(
        &self,
        prepared: PreparedSceneComparison,
    ) -> Result<SceneComparison, SessionError> {
        let surface = prepared.surface;
        if surface.job.cancel_requested() || surface.proof.control.check_cancelled().is_err() {
            return surface
                .job
                .finish(Err(SessionError::Cancelled), Vec::new(), None);
        }
        // This also checks owner, live scene, elevation stamps, vector data,
        // water registration, read lease and revision before publishing.
        self.finish_scene_surface(surface)?;
        Ok(prepared.report)
    }
}

pub(super) fn check_frame_clip(
    project: &carto_core::Project,
    id: carto_core::ArtId,
    width: f64,
    height: f64,
) -> Result<(), SessionError> {
    let issue = || {
        problem(
            "/art_id",
            "clip",
            "Use a visible terrain frame fully inside the page with no group clip or mask.",
        )
    };
    let chain = project.art_chain(id).ok_or_else(issue)?;
    if chain.iter().any(|n| {
        !n.visible
            || matches!(
                &n.kind,
                ArtKind::Group { clip: Some(_), .. } | ArtKind::Group { mask: Some(_), .. }
            )
    }) {
        return Err(issue());
    }
    let page = project
        .art_location(id)
        .and_then(|p| project.page(p.page))
        .ok_or_else(issue)?;
    let world = project.world_transform(id).ok_or_else(issue)?;
    let [left, top, right, bottom] =
        carto_core::art::transformed_box(&world, [0., 0., width, height]);
    if left < 0. || top < 0. || right > page.size_pt[0] || bottom > page.size_pt[1] {
        return Err(issue());
    }
    Ok(())
}

impl SceneComparisonSnapshot {
    pub fn prepare(self) -> Result<PreparedSceneComparison, SessionError> {
        let mut surface = self.surface.prepare()?;
        // This preview draws raster features only. A page route needs the
        // complete stroke-footprint solve before it can be shown.
        let features = &mut surface.result.features;
        let before = features.len();
        features.retain(|f| {
            !matches!(
                &f.path,
                SourcePath::LineString(_) | SourcePath::MultiLineString(_)
            )
        });
        let routes_omitted = features.len() != before;
        let [width, height] = self.size;
        let control = &surface.proof.control;
        let work = (|| {
            let memory = control.reserve_bytes(u64::from(width) * u64::from(height) * 4 * 3)?;
            // Resolve every ID against the fresh, geometry-verified overlays
            // once. No camera or view crop can move these points.
            let selected = self
                .targets
                .iter()
                .map(|id| {
                    surface
                        .result
                        .features
                        .iter()
                        .find(|f| f.feature_id == *id && f.color.a > 0)
                        .ok_or_else(invalid_target)
                })
                .collect::<Result<Vec<_>, _>>()?;
            let points = selected
                .iter()
                .map(|f| match &f.path {
                    SourcePath::Point(p) => Ok(*p),
                    SourcePath::MultiPoint(p) => p.first().copied().ok_or_else(invalid_target),
                    path => area_anchor(path).ok_or_else(|| {
                        problem(
                            "/feature_ids",
                            "geometry",
                            "An area has no usable interior point. Repair its geometry first.",
                        )
                    }),
                })
                .collect::<Result<Vec<_>, _>>()?;
            let mut candidates = Vec::new();
            for (name, pose) in proposals(self.pose) {
                if !surface
                    .job
                    .progress("compare", candidates.len() as u64, None)
                {
                    return Err(SessionError::Cancelled);
                }
                control.check_cancelled()?;
                candidates.push(candidate(
                    &surface, name, pose, self.size, &selected, &points,
                )?);
            }
            control.check_cancelled()?;
            Ok((memory, candidates))
        })();
        let (memory, candidates) = match work {
            Ok(result) => result,
            Err(error) => return surface.job.finish(Err(error), Vec::new(), None),
        };
        let report = SceneComparison {
            art_id: self.art_id,
            revision: surface.proof.revision,
            width,
            height,
            spacing_m: surface.result.resolution_m * f64::from(surface.result.stride),
            routes_omitted,
            candidates,
        };
        Ok(PreparedSceneComparison {
            surface,
            report,
            _memory: memory,
        })
    }
}

fn proposals(pose: ScenePose) -> Vec<(&'static str, ScenePose)> {
    let mut poses = vec![("Current", pose)];
    if pose.camera.depression_deg < 90. {
        let mut higher = pose;
        higher.camera.depression_deg = (pose.camera.depression_deg + 15.).min(90.);
        poses.push(("Higher", higher));
    }
    let mut reverse = pose;
    reverse.camera.heading_deg = (pose.camera.heading_deg + 180.).rem_euclid(360.);
    poses.push(("Reverse", reverse));
    poses
}

fn candidate(
    surface: &PreparedSceneSurface,
    name: &str,
    pose: ScenePose,
    size: [u32; 2],
    selected: &[&FeatureOverlay],
    points: &[[f64; 2]],
) -> Result<SceneCameraCandidate, SessionError> {
    let control = &surface.proof.control;
    let grid = &surface.result;
    let frame = size.map(f64::from);
    let samples = classify(grid, pose, frame, points, control)?;
    let mut anchors = Vec::new();
    for ((feature, point), sample) in selected.iter().zip(points).zip(samples) {
        control.check_cancelled()?;
        let derived = matches!(
            &feature.path,
            SourcePath::Polygon(_) | SourcePath::MultiPolygon(_)
        );
        let area = derived
            .then(|| polygon_samples(grid, pose, frame, feature, control))
            .transpose()?;
        anchors.push(SceneAnchorReview {
            feature_id: feature.feature_id.to_string(),
            easting_m: point[0],
            northing_m: point[1],
            derived,
            status: sample.status,
            x: sample.frame_px.map(|p| p[0]),
            y: sample.frame_px.map(|p| p[1]),
            area,
        });
    }
    let water = (pose.show_colors
        && grid
            .textures
            .as_ref()
            .is_some_and(|t| t.water_fingerprint.is_some()))
    .then(|| water_samples(grid, pose, frame, control))
    .transpose()?;
    let preview = grid.preview_at(PreviewPose::View(pose), size[0], size[1], control)?;
    Ok(SceneCameraCandidate {
        name: name.into(),
        camera: pose.camera,
        anchors,
        water,
        rgba: preview.image.rgba().to_vec(),
    })
}

/// Choose the widest interior span across parts. Place the horizontal
/// scanline between the two vertex ordinates bracketing the middle so it
/// cannot touch a vertex. Even-odd pairs exclude holes independent of winding.
pub(crate) fn area_anchor(path: &SourcePath) -> Option<[f64; 2]> {
    let parts = match path {
        SourcePath::Polygon(p) => std::slice::from_ref(p),
        SourcePath::MultiPolygon(parts) => parts.as_slice(),
        _ => return None,
    };
    let mut best = None;
    let mut width = 0.;
    for part in parts {
        let ys = || part.iter().flatten().map(|p| p[1]);
        let mut low = ys().fold(f64::INFINITY, f64::min);
        let mut high = ys().fold(f64::NEG_INFINITY, f64::max);
        let middle = low.midpoint(high);
        for y in ys() {
            if y <= middle {
                low = low.max(y);
            } else {
                high = high.min(y);
            }
        }
        let y = low.midpoint(high);
        if !(low < y && y < high) {
            continue;
        }
        let mut crossings = Vec::new();
        for edge in part.iter().flat_map(|ring| ring.windows(2)) {
            let ([x1, y1], [x2, y2]) = (edge[0], edge[1]);
            if (y1 < y) != (y2 < y) {
                crossings.push(x1 + (x2 - x1) * ((y - y1) / (y2 - y1)));
            }
        }
        crossings.sort_unstable_by(f64::total_cmp);
        for pair in crossings.chunks_exact(2) {
            let x = pair[0].midpoint(pair[1]);
            if pair[1] - pair[0] > width && pair[0] < x && x < pair[1] {
                width = pair[1] - pair[0];
                best = Some([x, y]);
            }
        }
    }
    best
}

#[cfg(test)]
pub(crate) mod tests;
