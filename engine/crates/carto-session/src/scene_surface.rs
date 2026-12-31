//! Local-only inspection of an authored scene's original elevation mosaic.
//! Capture metadata under the session lock, read on the worker and admit
//! the result only into the same live document and revision.
use crate::{
    AgentDocumentControl, AgentRunControl, JobHandle, JobId, JobKind, JobRequest, JobSpec,
    JobTicket, Session, SessionError, Started,
    terrain::{TerrainReadLease, local_only_url_resolver},
    terrain_assets::{PreparedTerrainSources, TerrainSourceCheck},
    terrain_source::problem,
};
use carto_core::{
    Bbox, LayerKind, SceneId,
    scene::Scene,
    terrain::{GridWindow, ProcessingGrid, TerrainTintStop, VerticalReference},
};
use carto_data::terrain::NativeElevationProvider;
use carto_terrain::{
    TerrainMemoryReservation, TerrainReadControl, color_sampling::linear_premultiplied_to_rgba8,
    tint::PreparedTintV1,
};
use serde::{Deserialize, Serialize};

const LIMIT: u32 = 257;

/// Full-resolution sample indices from the north-west corner of the prepared
/// grid. Two adjacent 257-sample windows can share their boundary at index 256.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SceneWindow {
    pub x: u32,
    pub y: u32,
    pub width: u32,
    pub height: u32,
}

/// Registration applies equally to the physical samples, validity and tint.
/// Samples are north-first row major. The first point is a cell centre, and
/// subsequent centres advance east and south by resolution_m * stride.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct SceneSurface {
    /// In-memory owner and data epoch for combining independently read levels.
    /// A reopened package can have identical persistent IDs and revisions.
    #[serde(skip)]
    pub incarnation_id: uuid::Uuid,
    #[serde(skip)]
    data: Option<crate::DataVersion>,
    pub scene_id: String,
    pub revision: u64,
    pub generation: String,
    pub grid_crs: String,
    /// A single source with an unknown datum can be inspected in isolation.
    pub datum: Option<String>,
    pub resolution_m: f64,
    pub x: u32,
    pub y: u32,
    pub width: u32,
    pub height: u32,
    pub stride: u32,
    pub easting_m: f64,
    pub northing_m: f64,
    /// None is a physical gap, even when the map's retouch fills it.
    pub heights_m: Vec<Option<f32>>,
    /// Unassociated sRGB RGBA8. Styling may hide valid heights.
    pub rgba: Vec<u8>,
    pub valid_count: u32,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub textures: Option<crate::scene_appearance::SceneTextures>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub features: Vec<carto_core::scene_mesh::features::FeatureOverlay>,
    #[serde(skip)]
    feature_version: Option<crate::DataVersion>,
}

fn window_error() -> SessionError {
    problem(
        "/window",
        "range",
        "Choose 1–257 rows and columns with sample centres inside the scene crop.",
    )
}

// Binary search the actual f64 centres. Rounding a fractional crop to the
// closest cell can incorrectly pull a sample from outside the composition.
fn indices(
    count: u64,
    center: impl Fn(u32) -> f64,
    low: f64,
    high: f64,
) -> Result<(u32, u32), SessionError> {
    let count = u32::try_from(count).map_err(|_| {
        problem(
            "/window",
            "range",
            "Grid dimensions exceed 32-bit sample addressing.",
        )
    })?;
    let bound = |before: &dyn Fn(f64) -> bool| {
        let (mut start, mut end) = (0, count);
        while start < end {
            let mid = start + (end - start) / 2;
            if before(center(mid)) {
                start = mid + 1;
            } else {
                end = mid;
            }
        }
        start
    };
    let start = bound(&|p| p < low);
    let end = bound(&|p| p <= high);
    if start >= end {
        return Err(window_error());
    }
    Ok((start, end))
}

fn lattice(
    grid: &ProcessingGrid,
    crop: Bbox,
    requested: Option<SceneWindow>,
) -> Result<(SceneWindow, u32), SessionError> {
    let offset = |i: u32| (f64::from(i) + 0.5) * grid.resolution_m;
    let (x, end_x) = indices(
        grid.width,
        |i| grid.origin[0] + offset(i),
        crop.min_x,
        crop.max_x,
    )?;
    let (y, end_y) = indices(
        grid.height,
        |i| -grid.origin[1] + offset(i),
        -crop.max_y,
        -crop.min_y,
    )?;
    if let Some(w) = requested {
        if !(1..=LIMIT).contains(&w.width)
            || !(1..=LIMIT).contains(&w.height)
            || w.x < x
            || w.y < y
            || w.x.checked_add(w.width).is_none_or(|a| a > end_x)
            || w.y.checked_add(w.height).is_none_or(|a| a > end_y)
        {
            return Err(window_error());
        }
        return Ok((w, 1));
    }
    let cols = end_x - x;
    let rows = end_y - y;
    let stride = cols.max(rows).div_ceil(LIMIT);
    Ok((
        SceneWindow {
            x,
            y,
            width: cols.div_ceil(stride),
            height: rows.div_ceil(stride),
        },
        stride,
    ))
}

fn datum(scene: &Scene) -> Result<Option<String>, SessionError> {
    let sources = &scene.surface.sources;
    let first = &sources[0].vertical_reference;
    match first {
        VerticalReference::Unknown if sources.len() == 1 => Ok(None),
        VerticalReference::Named { name }
            if sources.iter().all(|s| &s.vertical_reference == first) =>
        {
            Ok(Some(name.clone()))
        }
        _ => Err(problem(
            "/scene_id",
            "datum",
            "Combining elevations requires a common verified vertical datum. Prepare compatible sources first.",
        )),
    }
}

pub mod build;
#[path = "scene_handoff.rs"]
pub mod handoff;
mod preview;
mod refinement;
pub use preview::{PREVIEW_HEIGHT, PREVIEW_WIDTH, PreviewPose, SceneFrame};

enum SurfaceTask {
    Inspect { inline: bool },
    Preview { focus: Option<SceneWindow> },
    Build { clip: Bbox, probe: bool },
    Handoff { clip: Bbox },
}

fn has_features(scene: &Scene) -> bool {
    scene.features.iter().any(|f| f.visible && !f.suppressed)
}

struct Proof {
    owner: AgentDocumentControl,
    agent: Option<AgentRunControl>,
    lease: TerrainReadLease,
    control: TerrainReadControl,
    scene: Scene,
    revision: u64,
    data: Option<crate::DataVersion>,
    _memory: TerrainMemoryReservation,
}

struct FocusRead {
    window: SceneWindow,
    appearance: Option<crate::scene_appearance::AppearanceCapture>,
}

pub struct SceneSurfaceSnapshot {
    focus: Option<FocusRead>,
    appearance: Option<crate::scene_appearance::AppearanceCapture>,
    features: Option<crate::scene_feature::FeatureCapture>,
    proof: Proof,
    check: TerrainSourceCheck,
    window: SceneWindow,
    stride: u32,
    datum: Option<String>,
    job: JobHandle,
}

/// Private until the document, source files and cancellation token pass a
/// final check. No native provider or database connection crosses threads.
pub struct PreparedSceneSurface {
    proof: Proof,
    sources: PreparedTerrainSources,
    result: SceneSurface,
    job: JobHandle,
}

impl Session {
    pub fn snapshot_scene_surface(
        &self,
        scene_id: &str,
        window: Option<SceneWindow>,
        expected_revision: u64,
        control: TerrainReadControl,
    ) -> Result<SceneSurfaceSnapshot, SessionError> {
        self.capture_scene_surface(
            scene_id,
            window,
            expected_revision,
            control,
            JobRequest::default(),
            SurfaceTask::Inspect { inline: false },
        )?
        .into_new()
    }

    pub fn inspect_scene_surface(
        &self,
        scene_id: &str,
        window: Option<SceneWindow>,
        expected_revision: u64,
    ) -> Result<SceneSurface, SessionError> {
        Ok(self
            .inspect_scene_surface_job(scene_id, window, expected_revision, JobRequest::default())?
            .into_new()?
            .1)
    }

    pub(crate) fn inspect_scene_surface_job(
        &self,
        scene_id: &str,
        window: Option<SceneWindow>,
        expected_revision: u64,
        request: JobRequest,
    ) -> Result<Started<(JobId, SceneSurface)>, SessionError> {
        let control = TerrainReadControl::new(256 * 1024 * 1024)?;
        match self.capture_scene_surface(
            scene_id,
            window,
            expected_revision,
            control,
            request,
            SurfaceTask::Inspect { inline: true },
        )? {
            Started::Existing(record) => Ok(Started::Existing(record)),
            Started::New(snapshot) => {
                let id = snapshot.job_id().clone();
                Ok(Started::New((
                    id,
                    self.finish_scene_surface(snapshot.prepare()?)?,
                )))
            }
        }
    }

    fn capture_scene_surface(
        &self,
        scene_id: &str,
        window: Option<SceneWindow>,
        expected_revision: u64,
        control: TerrainReadControl,
        request: JobRequest,
        task: SurfaceTask,
    ) -> Result<Started<SceneSurfaceSnapshot>, SessionError> {
        self.check_revision(Some(expected_revision))?;
        control.check_cancelled()?;
        let scene = scene_id
            .parse::<SceneId>()
            .ok()
            .and_then(|id| self.project.scene(id))
            .ok_or_else(|| problem("/scene_id", "missing_target", "3D scene not found."))?;
        let layer = scene.surface.layer;
        let Some(LayerKind::Terrain { document }) = self.project.layer(layer).map(|l| &l.kind)
        else {
            return Err(problem(
                "/scene_id",
                "missing_target",
                "Restore the scene's terrain layer first.",
            ));
        };
        let crop = match &task {
            SurfaceTask::Build { clip, .. } | SurfaceTask::Handoff { clip } => *clip,
            _ => scene.crop,
        };
        let (window, stride) = lattice(&scene.surface.grid, crop, window)?;
        let focus = match task {
            SurfaceTask::Preview { focus: Some(w) } => {
                Some(lattice(&scene.surface.grid, scene.crop, Some(w))?.0)
            }
            _ => None,
        };
        let bytes = crate::terrain_render::snapshot_bytes(document, document, &[])?;
        let charge = |w: SceneWindow| bytes + u64::from(w.width) * u64::from(w.height) * 25;
        // The selected paths are capped at 65,536 vertices. Include projected
        // coordinates, ring storage and transient SQL/GeoJSON work.
        // Private trials consume the registered terrain and appearance planes
        // only. Never fetch a vector layer omitted from this build.
        let vectors = !matches!(
            task,
            SurfaceTask::Build { .. } | SurfaceTask::Handoff { .. }
        );
        let objects = if vectors && has_features(scene) {
            16 * 1024 * 1024
        } else {
            0
        };
        let memory = control.reserve_bytes(charge(window) + focus.map_or(0, charge) + objects)?;
        if !scene.surface.is_current(&self.project) {
            return Err(problem(
                "/scene_id",
                "source_changed",
                "The prepared terrain changed. Review the scene's source before inspecting it.",
            ));
        }
        let datum = datum(scene)?;
        let appearance = self.capture_scene_appearance(scene, document)?;
        let focus = if let Some(window) = focus {
            Some(FocusRead {
                window,
                appearance: self.capture_scene_appearance(scene, document)?,
            })
        } else {
            None
        };
        let features = if vectors {
            self.capture_scene_features(scene)?
        } else {
            None
        };
        self.terrain_assets.require(&document.managed_files)?;
        let lease = self.terrain_read_guard()?.register(&control)?;
        let cancel = control.clone();
        let (operation, label, inline) = match task {
            SurfaceTask::Inspect { inline } => (
                "terrain.scene.get_surface",
                "Inspect scene coverage",
                inline,
            ),
            SurfaceTask::Build { probe: true, .. } => (
                "terrain.scene.run_guide_probe",
                "Test terrain model and guide proof",
                false,
            ),
            SurfaceTask::Handoff { .. } => (
                "terrain.scene.export_handoff",
                "Export static scene copy",
                false,
            ),
            SurfaceTask::Build { probe: false, .. } => (
                "terrain.scene.run_test_build",
                "Build private scene test",
                false,
            ),
            SurfaceTask::Preview { .. } => ("terrain.scene.preview", "Preview terrain scene", true),
        };
        let mut spec = JobSpec::import(operation, request)
            .labelled(label)
            .for_layer(layer)
            .on_cancel(move || cancel.cancel());
        spec.kind = if matches!(
            task,
            SurfaceTask::Build { .. } | SurfaceTask::Handoff { .. }
        ) {
            JobKind::Export
        } else {
            JobKind::Terrain
        };
        spec.inline = inline;
        let job =
            match self.register_job_with_read_cancellation(spec, control.cancellation_token())? {
                JobTicket::New(job) => job,
                JobTicket::Existing(record) => return Ok(Started::Existing(record)),
            };
        Ok(Started::New(SceneSurfaceSnapshot {
            focus,
            appearance,
            features,
            proof: Proof {
                owner: self.agent_document_control(),
                agent: self.active_agent_run(),
                lease,
                control,
                scene: scene.clone(),
                revision: expected_revision,
                data: self.mask_version(),
                _memory: memory,
            },
            check: TerrainSourceCheck::new(document.clone(), self.terrain_assets.clone())
                .with_url_resolver(local_only_url_resolver()),
            window,
            stride,
            datum,
            job,
        }))
    }

    pub fn finish_scene_surface(
        &self,
        prepared: PreparedSceneSurface,
    ) -> Result<SceneSurface, SessionError> {
        let PreparedSceneSurface {
            proof,
            sources,
            result,
            job,
        } = prepared;
        let summary =
            serde_json::json!({"valid_count":result.valid_count, "samples":result.heights_m.len()});
        let admitted = (|| {
            self.check_revision(Some(proof.revision))?;
            if self.project.scene(proof.scene.id) != Some(&proof.scene)
                || !proof.scene.surface.is_current(&self.project)
            {
                return Err(problem(
                    "/scene_id",
                    "source_changed",
                    "The scene or terrain changed. Inspect coverage again.",
                ));
            }
            // Only stamped file identities here. Native opens, hashing, grid
            // transforms, raster reads and tinting ran on the worker.
            self.check_scene_appearance(&result)?;
            if result.feature_version.is_some() && result.feature_version != self.mask_version() {
                return Err(problem(
                    "/features",
                    "source_changed",
                    "Feature data changed during the read. Refresh scene layers.",
                ));
            }
            sources.sources.check_source_revisions(&proof.control)?;
            self.publish_captured_runtime_state(
                &proof.owner,
                proof.agent.as_ref().map(|a| (a, proof.revision)),
                || {
                    proof.lease.check()?;
                    Ok(result)
                },
            )
        })();
        let summary = admitted.is_ok().then_some(summary);
        job.finish(admitted, Vec::new(), summary)
    }
}

impl SceneSurfaceSnapshot {
    pub fn job_id(&self) -> &JobId {
        self.job.id()
    }

    pub fn prepare(self) -> Result<PreparedSceneSurface, SessionError> {
        self.prepare_windows().map(|(surface, _)| surface)
    }

    // Both reads use one cancellation lease, provider, source proof and job.
    fn prepare_windows(
        mut self,
    ) -> Result<(PreparedSceneSurface, Option<SceneSurface>), SessionError> {
        let control = &self.proof.control;
        self.job
            .start_unless_cancelled(&|| control.check_cancelled().is_err())?;
        let (sources, result, focus) = match self.read() {
            Ok(pair) => pair,
            Err(e) => return self.job.finish(Err(e), Vec::new(), None),
        };
        Ok((
            PreparedSceneSurface {
                proof: self.proof,
                sources,
                result,
                job: self.job,
            },
            focus,
        ))
    }

    fn read(
        &mut self,
    ) -> Result<(PreparedTerrainSources, SceneSurface, Option<SceneSurface>), SessionError> {
        let proof = &self.proof;
        let control = &proof.control;
        proof.lease.check()?;
        self.job.progress("verify", 0, None);
        let sources = self.check.prepare(control)?;
        let mut provider = NativeElevationProvider::open(&sources.sources, control)?;
        let result = self.read_window(&mut provider)?;
        let focus = if let Some(focus) = self.focus.take() {
            self.window = focus.window;
            self.stride = 1;
            self.appearance = focus.appearance;
            Some(self.read_window(&mut provider)?)
        } else {
            None
        };
        provider.check_sources()?;
        sources
            .sources
            .check_source_revisions(&self.proof.control)?;
        Ok((sources, result, focus))
    }

    fn read_window(
        &mut self,
        provider: &mut NativeElevationProvider,
    ) -> Result<SceneSurface, SessionError> {
        let proof = &self.proof;
        let control = &proof.control;
        proof.lease.check()?;
        let grid = &proof.scene.surface.grid;
        let w = self.window;
        let [easting_m, northing_m] = grid
            .center(i64::from(w.x), i64::from(w.y))
            .map_err(|e| problem("/window", "range", e.to_string()))?;
        self.job.progress("sample", 0, None);
        let window = GridWindow {
            x: i64::from(w.x),
            y: i64::from(w.y),
            width: w.width,
            height: w.height,
        };
        let samples = provider.read_original_samples(window, self.stride, control)?;
        // Diagnostic tint uses absolute metre stops, never a window's extrema.
        // Neighbouring tiles therefore agree in both height and appearance.
        let stops = [
            (-500., [32, 61, 78]),
            (0., [76, 123, 109]),
            (1250., [133, 154, 109]),
            (2050., [183, 180, 128]),
            (2750., [177, 135, 95]),
            (3400., [167, 156, 145]),
            (4100., [242, 242, 237]),
        ]
        .map(|(elevation_m, [r, g, b])| TerrainTintStop {
            elevation_m,
            srgb: [
                f64::from(r) / 255.,
                f64::from(g) / 255.,
                f64::from(b) / 255.,
                1.,
            ],
        });
        let tint = PreparedTintV1::new(&stops, 0., false, control)?;
        let mut heights_m = Vec::with_capacity(samples.len());
        let mut rgba = Vec::with_capacity(samples.len() * 4);
        let mut valid_count = 0;
        for (i, height) in samples.enumerate() {
            if i.is_multiple_of(w.width as usize) {
                proof.lease.check()?;
            }
            let pixel = if let Some(z) = height {
                valid_count += 1;
                linear_premultiplied_to_rgba8(tint.sample(z).map(f64::from))?
            } else {
                [0; 4]
            };
            heights_m.push(height);
            rgba.extend_from_slice(&pixel);
        }
        let mut result = SceneSurface {
            incarnation_id: proof.owner.incarnation_id(),
            data: proof.data,
            textures: None,
            features: Vec::new(),
            feature_version: None,
            scene_id: proof.scene.id.to_string(),
            revision: proof.revision,
            generation: proof.scene.surface.generation.clone(),
            grid_crs: grid.crs.to_auth_string(),
            datum: self.datum.clone(),
            resolution_m: grid.resolution_m,
            x: w.x,
            y: w.y,
            width: w.width,
            height: w.height,
            stride: self.stride,
            easting_m,
            northing_m,
            heights_m,
            rgba,
            valid_count,
        };
        if let Some(appearance) = self.appearance.take() {
            self.job.progress("appearance", 0, None);
            appearance.apply(&mut result, provider, control)?;
        }
        if let Some(features) = self.features.take() {
            self.job.progress("features", 0, None);
            result.feature_version = Some(features.version);
            result.features = features.read(&proof.scene, control)?;
        }
        Ok(result)
    }
}

#[cfg(test)]
mod tests;
