//! Reviewed builds. Snapshot, prepare, admit, then issue the actual
//! rename off-lock. Only the metadata admission touches the live session.
//! A trial receipt is never a production export or rights approval.
use super::{
    JobHandle, JobRequest, PreparedSceneSurface, SceneSurface, SceneSurfaceSnapshot, Session,
    SessionError, SurfaceTask, TerrainReadControl,
};
use crate::{
    publication::PublicationStage,
    scene_glb::{GlbComponents, GlbMetrics, MaterialSelection},
    scene_profile::ResolvedProfile,
};
use serde::{Deserialize, Serialize};
use serde_json::json;
use std::{
    path::{Path, PathBuf},
    time::Instant,
};

mod folder;
pub(crate) mod kit;
mod recovery;
pub(super) use folder::PrivateOutput;
pub(super) use recovery::directory as stage_directory;
pub(crate) use recovery::recover_on_open;

const TEST_WRITER: &str = "scene-private-trial/1";
const PROBE_WRITER: &str = "scene-development-probe/1";
const GLB_WRITER: &str = "scene-terrain-glb/1";
const MATERIAL_WRITER: &str = "scene-terrain-material/1";
pub(crate) const MAX_ARTIFACT_BYTES: u64 = 128 << 20;
const MAX_RECEIPT_BYTES: u64 = 1 << 20;
type Files = Vec<(&'static str, Vec<u8>)>;
type Products = (Files, Option<GlbMetrics>, Option<GlbComponents>);

fn problem(message: &str) -> SessionError {
    SessionError::Other(message.into())
}

#[derive(Debug, Clone, Serialize)]
pub struct BuildValidation {
    pub revision: u64,
    pub fingerprint: String,
    pub artifact_limit: u64,
    pub dependencies: u32,
}
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BuildArtifact {
    pub name: String,
    pub sha256: String,
    pub bytes: u64,
}
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BuildReceipt {
    pub version: u32,
    pub job_id: String,
    pub writer: String,
    pub engine_version: String,
    pub scene_id: String,
    pub profile_id: String,
    pub revision: u64,
    pub fingerprint: String,
    pub terrain_generation: String,
    pub water_fingerprint: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub glb: Option<GlbMetrics>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub components: Option<GlbComponents>,
    pub profile: serde_json::Value,
    pub registration: serde_json::Value,
    pub decisions: serde_json::Value,
    pub warnings: Vec<String>,
    pub artifacts: Vec<BuildArtifact>,
    pub artifact_bytes: u64,
    pub peak_reserved_bytes: u64,
    pub preparation_ms: u64,
}
pub struct SceneBuild {
    snapshot: SceneSurfaceSnapshot,
    resolved: ResolvedProfile,
    journal: Option<PathBuf>,
    data: Option<crate::DataVersion>,
}
pub struct PreparedSceneBuild {
    surface: PreparedSceneSurface,
    data: Option<crate::DataVersion>,
    folder: folder::PrivateOutput,
    receipt: BuildReceipt,
}
pub struct IssuedSceneBuild {
    job: JobHandle,
    folder: folder::PrivateOutput,
    receipt: BuildReceipt,
}

impl Session {
    // The surface test reads the scene's visible water mask and records its
    // fingerprint. An omitted layer is outside the profile's freshness key.
    fn check_build_water(
        &self,
        scene_id: &str,
        resolved: &ResolvedProfile,
    ) -> Result<(), SessionError> {
        let scene = crate::scene_view::target(&self.project, scene_id)?;
        if let Some(water) = scene
            .appearance
            .filter(|style| style.water_visible)
            .and_then(|style| style.water_layer)
            && !resolved.profile.settings.layers.iter().any(|rule| {
                rule.layer_id == water && rule.mode != carto_core::scene_profile::TransferMode::Omit
            })
        {
            return Err(problem(
                "The private test uses the visible water mask. Include it in the profile or hide water in the scene before building.",
            ));
        }
        Ok(())
    }

    /// Cheap profile review only. The worker subsequently verifies the actual
    /// source files and polygon data. No public artifact is authorized here.
    pub fn validate_scene_build(
        &self,
        scene_id: &str,
        profile_id: &str,
        expected_revision: u64,
    ) -> Result<BuildValidation, SessionError> {
        let resolved = self.resolve_scene_profile(scene_id, profile_id, expected_revision)?;
        self.check_build_water(scene_id, &resolved)?;
        Ok(BuildValidation {
            revision: expected_revision,
            fingerprint: resolved.fingerprint,
            artifact_limit: resolved.profile.settings.byte_limit.min(MAX_ARTIFACT_BYTES),
            dependencies: resolved.dependencies.len() as u32,
        })
    }
    pub fn capture_scene_build(
        &self,
        scene_id: &str,
        profile_id: &str,
        expected_revision: u64,
        control: TerrainReadControl,
    ) -> Result<SceneBuild, SessionError> {
        control.check_cancelled()?;
        if self.active_agent_run().is_some() {
            return Err(problem(
                "Choose a private build destination in Studio or the CLI.",
            ));
        }
        let resolved = self.resolve_scene_profile(scene_id, profile_id, expected_revision)?;
        self.capture_resolved_build(scene_id, expected_revision, control, resolved, false)
    }
    pub(crate) fn capture_resolved_build(
        &self,
        scene_id: &str,
        expected_revision: u64,
        control: TerrainReadControl,
        resolved: ResolvedProfile,
        probe: bool,
    ) -> Result<SceneBuild, SessionError> {
        control.check_cancelled()?;
        self.check_build_water(scene_id, &resolved)?;
        let clip = resolved.profile.settings.clip;
        self.capture_surface_build(
            scene_id,
            expected_revision,
            control,
            resolved,
            SurfaceTask::Build { clip, probe },
        )
    }

    pub(crate) fn capture_glb_surface(
        &self,
        scene_id: &str,
        expected_revision: u64,
        control: TerrainReadControl,
        resolved: ResolvedProfile,
        selection: Option<MaterialSelection>,
    ) -> Result<SceneBuild, SessionError> {
        let clip = resolved.profile.settings.clip;
        self.capture_surface_build(
            scene_id,
            expected_revision,
            control,
            resolved,
            SurfaceTask::Glb {
                clip,
                selection,
                kit: false,
            },
        )
    }

    fn capture_surface_build(
        &self,
        scene_id: &str,
        expected_revision: u64,
        control: TerrainReadControl,
        resolved: ResolvedProfile,
        task: SurfaceTask,
    ) -> Result<SceneBuild, SessionError> {
        let snapshot = self
            .capture_scene_surface(
                scene_id,
                None,
                expected_revision,
                control,
                JobRequest::default(),
                task,
            )?
            .into_new()?;
        let journal = self
            .job_journal_root
            .as_ref()
            .map(|root| recovery::directory(root, self.document_id()));
        Ok(SceneBuild {
            snapshot,
            resolved,
            journal,
            data: self.mask_version(),
        })
    }
    /// Admit an external effect at the same boundary as other host exports.
    /// A Stop after this point cannot retroactively undo the rename.
    pub fn finish_scene_build(
        &self,
        prepared: PreparedSceneBuild,
    ) -> Result<IssuedSceneBuild, SessionError> {
        let PreparedSceneBuild {
            surface,
            folder,
            receipt,
            data,
        } = prepared;
        let PreparedSceneSurface {
            proof,
            sources,
            result,
            job,
        } = surface;
        let admission = (|| {
            self.check_revision(Some(proof.revision))?;
            proof.control.check_cancelled()?;
            if self.active_agent_run().is_some()
                || self.project.scene(proof.scene.id) != Some(&proof.scene)
                || !proof.scene.surface.is_current(&self.project)
            {
                return Err(problem(
                    "The scene changed. Review the profile before retrying.",
                ));
            }
            // A data connection can change without a project revision. Check
            // the live source fingerprints again before admitting publication.
            if data != self.mask_version() {
                return Err(problem("The profile inputs changed. Review and retry."));
            }
            if let Some(parts) = &receipt.components {
                let approval = serde_json::from_value(receipt.decisions["approvals"].clone())?;
                let checked = self.authorize_scene_material(
                    &receipt.scene_id,
                    &receipt.profile_id,
                    proof.revision,
                    parts.material,
                    &approval,
                )?;
                if checked.resolved.fingerprint != receipt.fingerprint {
                    return Err(problem(
                        "The reviewed material inputs changed. Review again.",
                    ));
                }
            } else if matches!(receipt.writer.as_str(), PROBE_WRITER | GLB_WRITER) {
                let approval = serde_json::from_value(receipt.decisions["approvals"].clone())?;
                let checked = self.authorize_scene_transfer(
                    &receipt.scene_id,
                    &receipt.profile_id,
                    proof.revision,
                    &approval,
                )?;
                if receipt.writer == GLB_WRITER {
                    crate::scene_glb::check_profile(&proof.scene, &checked.resolved)?;
                } else {
                    checked.authorize_guide_probe()?;
                }
                if checked.resolved.fingerprint != receipt.fingerprint {
                    return Err(problem(
                        "The reviewed sources changed. Discard this experiment.",
                    ));
                }
            } else {
                self.resolve_scene_profile(&receipt.scene_id, &receipt.profile_id, proof.revision)?;
            }
            self.check_scene_appearance(&result)?;
            sources.sources.check_source_revisions(&proof.control)?;
            if job.cancel_requested() {
                return Err(SessionError::Cancelled);
            }
            self.publish_captured_runtime_state(&proof.owner, None, || {
                proof.lease.check()?;
                proof.control.check_cancelled()?;
                job.mark_external_issued();
                Ok(())
            })
        })();
        match admission {
            Ok(()) => Ok(IssuedSceneBuild {
                job,
                folder,
                receipt,
            }),
            Err(e) => job.finish(Err(e), Vec::new(), None),
        }
    }
}

impl SceneBuild {
    pub fn prepare(self, path: &Path) -> Result<PreparedSceneBuild, SessionError> {
        self.run(
            path,
            TEST_WRITER,
            0,
            serde_json::json!([]),
            None,
            |s, _, control, _| {
                control.check_cancelled()?;
                let range = s.heights_m.iter().flatten().copied().fold(
                    None,
                    |range: Option<(f32, f32)>, z| {
                        Some(range.map_or((z, z), |(low, high)| (low.min(z), high.max(z))))
                    },
                );
                let report = serde_json::to_vec(&json!({
                    "kind":"private-surface-check","valid_samples":s.valid_count,
                    "width":s.width,"height":s.height,"height_range_m":range,
                    "spacing_m":s.resolution_m*f64::from(s.stride)
                }))?;
                Ok((vec![("measurement.json", report)], None, None))
            },
        )
    }
    /// Private probes only. Retain both memory grants until the encoded
    /// products have been consumed by the staging writer.
    pub(crate) fn prepare_with(
        self,
        path: &Path,
        working_bytes: u64,
        approvals: serde_json::Value,
        writer: impl FnOnce(
            &SceneSurface,
            &ResolvedProfile,
            &TerrainReadControl,
            &JobHandle,
        ) -> Result<Files, SessionError>,
    ) -> Result<PreparedSceneBuild, SessionError> {
        self.run(
            path,
            PROBE_WRITER,
            working_bytes,
            approvals,
            None,
            |s, profile, control, job| {
                writer(s, profile, control, job).map(|files| (files, None, None))
            },
        )
    }

    pub(crate) fn prepare_glb(
        self,
        path: &Path,
        working_bytes: u64,
        approvals: serde_json::Value,
        selection: Option<&MaterialSelection>,
        writer: impl FnOnce(
            &SceneSurface,
            &ResolvedProfile,
            &TerrainReadControl,
            &JobHandle,
        ) -> Result<(Files, GlbMetrics, Option<GlbComponents>), SessionError>,
    ) -> Result<PreparedSceneBuild, SessionError> {
        self.run(
            path,
            if selection.is_some() {
                MATERIAL_WRITER
            } else {
                GLB_WRITER
            },
            working_bytes,
            approvals,
            selection,
            |s, profile, control, job| {
                writer(s, profile, control, job)
                    .map(|(files, metrics, parts)| (files, Some(metrics), parts))
            },
        )
    }

    fn run(
        self,
        path: &Path,
        version: &str,
        working_bytes: u64,
        approvals: serde_json::Value,
        selection: Option<&MaterialSelection>,
        writer: impl FnOnce(
            &SceneSurface,
            &ResolvedProfile,
            &TerrainReadControl,
            &JobHandle,
        ) -> Result<Products, SessionError>,
    ) -> Result<PreparedSceneBuild, SessionError> {
        let started = Instant::now();
        let surface = self.snapshot.prepare()?;
        let job = &surface.job;
        let control = &surface.proof.control;
        let resolved = self.resolved;
        let terrain = &surface.result;
        let stage = |name: &str, n| -> Result<(), SessionError> {
            control.check_cancelled()?;
            if !job.progress(name, n, Some(5)) {
                return Err(SessionError::Cancelled);
            }
            control.check_cancelled()?;
            Ok(())
        };
        let work = (|| {
            stage("reserve", 1)?;
            let limit = resolved.profile.settings.byte_limit.min(MAX_ARTIFACT_BYTES);
            let process = carto_terrain::process_terrain_budget()?.control();
            let required = (MAX_RECEIPT_BYTES * 4)
                .checked_add(working_bytes)
                .ok_or_else(|| problem("Invalid scene scratch reservation."))?;
            let _metadata = process.reserve_bytes(required)?;
            let _scratch = control.reserve_bytes(required)?;
            let folder = folder::PrivateOutput::new(path, self.journal.as_deref())?;
            stage("generate", 2)?;
            let (products, glb, components) = writer(terrain, &resolved, control, job)?;
            stage("stage", 3)?;
            let artifacts = folder.store(version, products, limit, control)?;
            let artifact_bytes = artifacts.iter().map(|a| a.bytes).sum();
            let mut warnings = terrain
                .textures
                .as_ref()
                .map(|t| t.warnings.clone())
                .unwrap_or_default();
            let mut decisions = if glb.is_some() {
                warnings.push("Share terrain.glb with credits.json only. The private receipt contains geographic coordinates.".into());
                json!({
                    "private_only":true,"authorized_fields":[],"approvals":approvals,
                    "production_products":folder::GLB_FILES,"artifact_limit_bytes":limit,
                    "warning_codes":["geometry_only","private_registration"],
                    "omitted":["appearance","water","overlays","labels","camera","source attributes"],
                    "axes":["east","up","south"],"units":"metres",
                    "inverse":["origin_e + X","origin_n - Z","pivot_m + Y / height_factor"],
                    "simplification":"none","max_conversion_error_m":0.01
                })
            } else {
                warnings.push(
                    "Private development output. No distribution or production approval.".into(),
                );
                json!({"private_only":true,"authorized_fields":[],"approvals":approvals,"production_products":"omitted",
                    "artifact_limit_bytes":limit,"warning_codes":["development_only"]})
            };
            if let (Some(bindings), Some(geometry), Some(parts)) = (selection, &glb, &components) {
                parts.record(&mut decisions, &mut warnings, bindings, geometry)?;
            }
            if terrain.datum.is_none() {
                warnings.push("Vertical reference unverified.".into());
            }
            let receipt = BuildReceipt {
                version: 1,
                job_id: job.id().as_str().into(),
                writer: version.into(),
                engine_version: env!("CARGO_PKG_VERSION").into(),
                scene_id: terrain.scene_id.clone(),
                profile_id: resolved.profile.id.to_string(),
                revision: surface.proof.revision,
                fingerprint: resolved.fingerprint.clone(),
                terrain_generation: terrain.generation.clone(),
                glb,
                components,
                water_fingerprint: terrain
                    .textures
                    .as_ref()
                    .and_then(|t| t.water_fingerprint.clone()),
                profile: serde_json::to_value(&resolved)?,
                registration: json!({"crs":terrain.grid_crs,"vertical":terrain.datum,
                    "origin_center_m":[terrain.easting_m,terrain.northing_m],"spacing_m":terrain.resolution_m*f64::from(terrain.stride),
                    "samples":[terrain.width,terrain.height],"valid_samples":terrain.valid_count}),
                decisions,
                warnings,
                artifacts,
                artifact_bytes,
                peak_reserved_bytes: control.peak_bytes(),
                preparation_ms: started.elapsed().as_millis() as u64,
            };
            stage("verify artifacts", 4)?;
            folder.verify(&receipt, control)?;
            stage("awaiting revision check", 5)?;
            Ok((folder, receipt))
        })();
        match work {
            Ok((folder, receipt)) => Ok(PreparedSceneBuild {
                surface,
                folder,
                receipt,
                data: self.data,
            }),
            Err(e) => surface.job.finish(Err(e), Vec::new(), None),
        }
    }
}
impl IssuedSceneBuild {
    pub fn publish(self) -> Result<BuildReceipt, SessionError> {
        let Self {
            job,
            mut folder,
            receipt,
        } = self;
        let stage: &mut PublicationStage = &mut folder.stage;
        stage.mark_issued();
        job.record_external_issued(stage.outputs(), Some(stage.recovery_directory()));
        match stage.publish() {
            Ok(()) => {
                let summary = json!({"writer":receipt.writer,"artifact_bytes":receipt.artifact_bytes,"fingerprint":receipt.fingerprint});
                job.finish(Ok(receipt), stage.outputs(), Some(summary))
            }
            Err(failure) if failure.published => {
                let message = failure.error.to_string();
                job.finish_unknown(message.clone(), stage.outputs(), failure.recovery_directory);
                Err(SessionError::Other(message))
            }
            Err(failure) => job.finish(Err(failure.error), stage.outputs(), None),
        }
    }
}

/// Verify a private build after reopening. SHA-256 checks content integrity,
/// not authenticity. No attempt is made to adopt the receipt as project state.
pub fn verify_scene_build(path: &Path) -> Result<BuildReceipt, SessionError> {
    folder::inspect(path, &TerrainReadControl::new(MAX_RECEIPT_BYTES * 4)?)
}

#[cfg(test)]
mod tests;
