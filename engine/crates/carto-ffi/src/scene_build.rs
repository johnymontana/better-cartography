//! Validate on the live document. Initialize sources, encode, verify and
//! promote the private test folder on the caller's worker, off the engine lock.
use crate::{Engine, EngineError, TerrainOperationControl};
use carto_session::scene_glb::GlbMaterial;
use carto_session::scene_surface::build::{BuildReceipt, BuildValidation};
use std::{path::Path, sync::Arc};

#[derive(Debug, Clone, uniffi::Record)]
pub struct SceneBuildValidation {
    pub revision: u64,
    pub fingerprint: String,
    pub artifact_limit: u64,
    pub dependencies: u32,
}

impl From<BuildValidation> for SceneBuildValidation {
    fn from(value: BuildValidation) -> Self {
        Self {
            revision: value.revision,
            fingerprint: value.fingerprint,
            dependencies: value.dependencies,
            artifact_limit: value.artifact_limit,
        }
    }
}

#[derive(Debug, Clone, uniffi::Record)]
pub struct SceneBuildProduct {
    pub name: String,
    pub sha256: String,
    pub bytes: u64,
}

#[derive(Debug, Clone, uniffi::Record)]
pub struct SceneGlbMetrics {
    pub vertices: u32,
    pub triangles: u32,
    pub decoded_bytes: u64,
    pub max_coordinate_error_m: f64,
    pub max_simplification_error_m: f64,
    pub origin_m: Vec<f64>,
    pub height_factor: f64,
    pub pivot_m: f64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum SceneGlbMaterial {
    Baked,
    Relightable,
}

impl From<SceneGlbMaterial> for GlbMaterial {
    fn from(material: SceneGlbMaterial) -> Self {
        match material {
            SceneGlbMaterial::Baked => Self::Baked,
            SceneGlbMaterial::Relightable => Self::Relightable,
        }
    }
}

#[derive(Debug, Clone, uniffi::Record)]
pub struct SceneGlbComponents {
    pub material: SceneGlbMaterial,
    pub water: bool,
    pub water_vertices: u32,
    pub water_triangles: u32,
    pub routes: u32,
    pub route_vertices: u32,
    pub route_triangles: u32,
    pub texture_bytes: u64,
}

#[derive(Debug, Clone, uniffi::Record)]
pub struct SceneBuildReport {
    pub job_id: String,
    pub profile_id: String,
    pub scene_id: String,
    pub revision: u64,
    pub fingerprint: String,
    pub writer: String,
    pub engine_version: String,
    pub artifact_bytes: u64,
    pub peak_reserved_bytes: u64,
    pub preparation_ms: u64,
    pub products: Vec<SceneBuildProduct>,
    pub warnings: Vec<String>,
    pub glb: Option<SceneGlbMetrics>,
    pub components: Option<SceneGlbComponents>,
}
impl From<BuildReceipt> for SceneBuildReport {
    fn from(r: BuildReceipt) -> Self {
        Self {
            job_id: r.job_id,
            profile_id: r.profile_id,
            scene_id: r.scene_id,
            revision: r.revision,
            fingerprint: r.fingerprint,
            writer: r.writer,
            engine_version: r.engine_version,
            artifact_bytes: r.artifact_bytes,
            peak_reserved_bytes: r.peak_reserved_bytes,
            preparation_ms: r.preparation_ms,
            warnings: r.warnings,
            glb: r.glb.map(|g| SceneGlbMetrics {
                vertices: g.vertices,
                triangles: g.triangles,
                decoded_bytes: g.decoded_bytes,
                max_coordinate_error_m: g.max_coordinate_error_m,
                max_simplification_error_m: g.max_simplification_error_m,
                origin_m: g.origin_m.to_vec(),
                height_factor: g.height_factor,
                pivot_m: g.pivot_m,
            }),
            components: r.components.map(|c| SceneGlbComponents {
                material: match c.material {
                    GlbMaterial::Baked => SceneGlbMaterial::Baked,
                    GlbMaterial::Relightable => SceneGlbMaterial::Relightable,
                },
                water: c.water,
                water_vertices: c.water_vertices,
                water_triangles: c.water_triangles,
                routes: c.routes,
                route_vertices: c.route_vertices,
                route_triangles: c.route_triangles,
                texture_bytes: c.texture_bytes,
            }),
            products: r
                .artifacts
                .into_iter()
                .map(|item| SceneBuildProduct {
                    name: item.name,
                    sha256: item.sha256,
                    bytes: item.bytes,
                })
                .collect(),
        }
    }
}
#[uniffi::export]
impl Engine {
    pub fn validate_scene_build(
        &self,
        scene_id: String,
        profile_id: String,
        expected_revision: u64,
    ) -> Result<SceneBuildValidation, EngineError> {
        self.with(|s| {
            s.validate_scene_build(&scene_id, &profile_id, expected_revision)
                .map(Into::into)
        })
    }
    pub fn test_scene_build(
        &self,
        scene_id: String,
        profile_id: String,
        expected_revision: u64,
        folder: String,
        control: Arc<TerrainOperationControl>,
    ) -> Result<SceneBuildReport, EngineError> {
        let capture = self.with(|s| {
            s.capture_scene_build(
                &scene_id,
                &profile_id,
                expected_revision,
                control.control.clone(),
            )
        })?;
        let ready = capture.prepare(Path::new(&folder))?;
        let issued = self.with(|s| s.finish_scene_build(ready))?;
        Ok(issued.publish()?.into())
    }
    /// Private feasibility check. Only a reviewed transfer can reach a writer.
    pub fn run_guide_probe(
        &self,
        scene_id: String,
        profile_id: String,
        expected_revision: u64,
        approval: crate::SceneTransferApproval,
        folder: String,
        control: Arc<TerrainOperationControl>,
    ) -> Result<SceneBuildReport, EngineError> {
        let reviewed = approval.into();
        let capture = self.with(|s| {
            s.capture_guide_probe(
                &scene_id,
                &profile_id,
                expected_revision,
                &reviewed,
                control.control.clone(),
            )
        })?;
        let ready = capture.prepare(Path::new(&folder))?;
        let issued = self.with(|s| s.finish_scene_build(ready))?;
        Ok(issued.publish()?.into())
    }
    pub fn verify_scene_build(&self, folder: String) -> Result<SceneBuildReport, EngineError> {
        Ok(carto_session::scene_surface::build::verify_scene_build(Path::new(&folder))?.into())
    }

    pub fn validate_scene_glb(
        &self,
        scene_id: String,
        profile_id: String,
        expected_revision: u64,
    ) -> Result<SceneBuildValidation, EngineError> {
        self.with(|s| {
            s.validate_scene_glb(&scene_id, &profile_id, expected_revision)
                .map(Into::into)
        })
    }

    /// Only the reviewed geometry and credits are portable. The receipt
    /// preserves private registration in the chosen local folder.
    pub fn export_scene_glb(
        &self,
        scene_id: String,
        profile_id: String,
        expected_revision: u64,
        approval: crate::SceneTransferApproval,
        folder: String,
        control: Arc<TerrainOperationControl>,
    ) -> Result<SceneBuildReport, EngineError> {
        let reviewed = approval.into();
        let capture = self.with(|s| {
            s.capture_scene_glb(
                &scene_id,
                &profile_id,
                expected_revision,
                &reviewed,
                control.control.clone(),
            )
        })?;
        let ready = capture.prepare(Path::new(&folder))?;
        let issued = self.with(|s| s.finish_scene_build(ready))?;
        Ok(issued.publish()?.into())
    }

    pub fn validate_scene_material(
        &self,
        scene_id: String,
        profile_id: String,
        expected_revision: u64,
        material: SceneGlbMaterial,
    ) -> Result<SceneBuildValidation, EngineError> {
        self.with(|s| {
            s.validate_scene_material(&scene_id, &profile_id, expected_revision, material.into())
                .map(Into::into)
        })
    }

    #[allow(clippy::too_many_arguments)]
    pub fn export_scene_material(
        &self,
        scene_id: String,
        profile_id: String,
        expected_revision: u64,
        material: SceneGlbMaterial,
        approval: crate::SceneTransferApproval,
        folder: String,
        control: Arc<TerrainOperationControl>,
    ) -> Result<SceneBuildReport, EngineError> {
        let reviewed = approval.into();
        let capture = self.with(|s| {
            s.capture_scene_material(
                &scene_id,
                &profile_id,
                expected_revision,
                material.into(),
                &reviewed,
                control.control.clone(),
            )
        })?;
        let ready = capture.prepare(Path::new(&folder))?;
        let issued = self.with(|s| s.finish_scene_build(ready))?;
        Ok(issued.publish()?.into())
    }
}
