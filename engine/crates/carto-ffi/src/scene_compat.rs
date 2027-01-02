//! Host-only protected publication. No heavy reads or writes under the mutex.
use crate::{Engine, EngineError};
use carto_session::{SessionError, scene_compat::CompatibilityReport};
use std::path::Path;

#[derive(Clone, uniffi::Record)]
pub struct SceneCompatibilityAsset {
    pub name: String,
    pub bytes: u64,
    pub sha256: String,
    pub verified: bool,
}

#[derive(Clone, uniffi::Record)]
pub struct SceneCompatibility {
    pub document_id: String,
    pub parent_id: Option<String>,
    pub revision: u64,
    pub schema_version: u32,
    pub migrated_from: Option<u32>,
    pub reader_version: u32,
    pub scene_ids: Vec<String>,
    pub views: u32,
    pub profiles: u32,
    pub issues: Vec<String>,
    pub assets: Vec<SceneCompatibilityAsset>,
    pub verified: bool,
}
impl From<CompatibilityReport> for SceneCompatibility {
    fn from(r: CompatibilityReport) -> Self {
        Self {
            document_id: r.document_id,
            parent_id: r.parent_id,
            revision: r.revision,
            schema_version: r.schema_version,
            migrated_from: r.migrated_from,
            reader_version: r.reader_version,
            scene_ids: r.scene_ids,
            views: r.views,
            profiles: r.profiles,
            issues: r.issues,
            verified: r.verified,
            assets: r
                .assets
                .into_iter()
                .map(|asset| SceneCompatibilityAsset {
                    name: asset.name,
                    bytes: asset.bytes,
                    sha256: asset.sha256,
                    verified: asset.verified,
                })
                .collect(),
        }
    }
}

#[uniffi::export]
impl Engine {
    pub fn scene_compatibility(
        &self,
        document_id: String,
        expected_revision: u64,
    ) -> Result<SceneCompatibility, EngineError> {
        let snapshot = self.with(|s| s.scene_compatibility(&document_id, expected_revision))?;
        let report = snapshot.verify()?;
        self.with(|s| snapshot.check_origin(s))?;
        Ok(report.into())
    }
    pub fn save_protected_scene_copy(
        &self,
        document_id: String,
        expected_revision: u64,
        destination: String,
    ) -> Result<SceneCompatibility, EngineError> {
        let (snapshot, lifecycle) = self.with(|s| {
            Ok((
                s.snapshot_protected_scene_copy(&document_id, expected_revision)?,
                s.agent_document_control().native_commit_control()?,
            ))
        })?;
        let prepared = snapshot.prepare()?;
        let contents = self.with(|s| s.complete_package_write(prepared))?;
        let report = contents.write_protected_scene_copy(Path::new(&destination), || {
            self.with(|s| {
                contents.check_portable_origin(s)?;
                let mut permit = lifecycle.admit()?;
                permit.published();
                Ok(())
            })
            .map_err(|e| SessionError::Constraint(e.to_string()))
        })?;
        Ok(report.into())
    }
}
