//! A protected fork is a new editable document. The original is the
//! recovery point. Neither normal publication nor recovery adopts its URL,
//! downgrades a scene or writes to any pre-existing file.
use crate::{
    AgentDocumentControl, DataVersion, ManagedAssetLease, PackageContents, PackageWriteSnapshot,
    PreparedPackageRead, Session, SessionError, TerrainSourceCheck,
    package_io::{inventory, portable},
    terrain_assets::fail,
};
use carto_core::{Assets, Project, SCHEMA_VERSION, terrain::ManagedTerrainFile};
use carto_terrain::TerrainReadControl;
use serde::Serialize;
use sha2::{Digest, Sha256};
use std::{fs, io::Read, path::Path};

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct CompatibilityAsset {
    pub name: String,
    pub bytes: u64,
    pub sha256: String,
    pub verified: bool,
}

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct CompatibilityReport {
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
    pub assets: Vec<CompatibilityAsset>,
    pub verified: bool,
}

/// Capture references while locked. Hash private leases and check pinned
/// dependencies on a worker. Never resolve a network or external file URL.
pub struct CompatibilityRead {
    owner: AgentDocumentControl,
    project: Project,
    data: Option<DataVersion>,
    assets: Assets,
    managed: Vec<(ManagedTerrainFile, Option<ManagedAssetLease>)>,
    tiles: Vec<(String, TerrainSourceCheck)>,
    report: CompatibilityReport,
}

fn current_data(s: &Session) -> Option<DataVersion> {
    s.db.as_ref().map(|db| DataVersion {
        database_id: db.id(),
        revision: s.data_revision,
    })
}

fn intact(lease: &ManagedAssetLease) -> std::io::Result<bool> {
    let descriptor = lease.descriptor();
    let before = fs::symlink_metadata(lease.path())?;
    if !before.is_file() || before.len() != descriptor.bytes {
        return Ok(false);
    }
    let mut file = fs::File::open(lease.path())?.take(descriptor.bytes.saturating_add(1));
    let mut digest = Sha256::new();
    let length = std::io::copy(&mut file, &mut digest)?;
    Ok(length == descriptor.bytes && format!("{:x}", digest.finalize()) == descriptor.sha256)
}

impl Session {
    pub fn scene_compatibility(
        &self,
        document_id: &str,
        expected_revision: u64,
    ) -> Result<CompatibilityRead, SessionError> {
        self.check_link_document(document_id, expected_revision)?;
        let p = self.project();
        let mut issues = Vec::new();
        let tiles = portable::layer_dependencies(self, &mut issues)?;
        if !self.image_links().links.is_empty() {
            issues.push("Linked images require collection. Use a protected copy to embed eligible links or repair them first.".into());
        }
        for scene in self.terrain_scenes().scenes {
            if !scene.source_current {
                issues.push(format!(
                    "Repair the terrain binding for “{}” before continuing.",
                    scene.name
                ));
            }
        }
        let managed = inventory(p)?
            .into_iter()
            .map(|f| {
                let lease = self
                    .terrain_assets
                    .require(std::slice::from_ref(&f))
                    .ok()
                    .and_then(|mut v| v.pop());
                (f, lease)
            })
            .collect();
        let report = CompatibilityReport {
            document_id: p.document_id.to_string(),
            parent_id: p.parent_document_id.map(|id| id.to_string()),
            revision: p.revision,
            schema_version: p.schema_version,
            migrated_from: self.migrated_from_schema,
            reader_version: SCHEMA_VERSION,
            scene_ids: p.scenes.iter().map(|s| s.id.to_string()).collect(),
            views: p
                .scenes
                .iter()
                .filter_map(|s| s.views.as_ref())
                .map(|v| v.entries.len() as u32)
                .sum(),
            profiles: p.scenes.iter().map(|s| s.profiles.len() as u32).sum(),
            issues,
            assets: Vec::new(),
            verified: false,
        };
        Ok(CompatibilityRead {
            owner: self.agent_document_control(),
            data: current_data(self),
            project: p.clone(),
            assets: self.assets.clone(),
            managed,
            tiles,
            report,
        })
    }

    pub fn snapshot_protected_scene_copy(
        &self,
        document_id: &str,
        expected_revision: u64,
    ) -> Result<PackageWriteSnapshot, SessionError> {
        if self.active_agent_run().is_some() {
            return Err(fail(
                "Only the author can choose a protected copy destination.",
            ));
        }
        // The conventional writer may omit an unavailable pinned catalog
        // download. For a clean-machine handoff every managed identity matters.
        self.terrain_assets.require(&inventory(self.project())?)?;
        self.snapshot_portable_package(document_id, expected_revision)
    }
}

impl CompatibilityRead {
    pub fn check_origin(&self, s: &Session) -> Result<(), SessionError> {
        if self.owner.is_closed()
            || self.owner.incarnation_id() != s.agent_document_control().incarnation_id()
            || self.data != current_data(s)
            || !self.assets.same(&s.assets)
        {
            return Err(fail(
                "The document changed while inspecting dependencies. Run the check again.",
            ));
        }
        s.check_link_document(&self.report.document_id, self.report.revision)
    }

    pub fn verify(&self) -> Result<CompatibilityReport, SessionError> {
        let mut report = self.report.clone();
        let control = TerrainReadControl::new(128 * 1024 * 1024)?;
        for (name, check) in &self.tiles {
            if let Err(e) = check.prepare(&control) {
                report.issues.push(format!(
                    "Restore the pinned elevation tiles for “{name}”. {e}"
                ));
            }
        }
        for (file, lease) in &self.managed {
            if self.owner.is_closed() {
                return Err(SessionError::Cancelled);
            }
            let verified = lease.as_ref().is_some_and(|l| intact(l).unwrap_or(false));
            if !verified {
                report.issues.push(format!(
                    "Restore {} from an intact backup or import a replacement source.",
                    file.path
                ));
            }
            report.assets.push(CompatibilityAsset {
                name: file.path.clone(),
                bytes: file.bytes,
                sha256: file.sha256.clone(),
                verified,
            });
        }
        let assets = self.assets.for_package(&self.project);
        if let Err(e) = portable::verify_images(&self.project, &assets) {
            report.issues.push(e.to_string());
        }
        for (name, asset) in assets.iter() {
            report.assets.push(CompatibilityAsset {
                name: format!("assets/{name}"),
                bytes: asset.bytes.len() as u64,
                sha256: format!("{:x}", Sha256::digest(&*asset.bytes)),
                verified: true,
            });
        }
        report.verified = report.issues.is_empty();
        Ok(report)
    }
}

impl PackageContents {
    /// The fresh reader gets only the staged bytes. Any mismatch abandons
    /// the unpublished candidate. The caller rechecks the live document and
    /// obtains its native publication permit at the very end of preparation.
    pub fn write_protected_scene_copy(
        &self,
        destination: &Path,
        issue: impl FnOnce() -> Result<(), SessionError>,
    ) -> Result<CompatibilityReport, SessionError> {
        if !destination
            .extension()
            .is_some_and(|s| s.eq_ignore_ascii_case("bcarto"))
        {
            return Err(fail("Choose a new .bcarto package for the protected copy."));
        }
        let parent = destination
            .parent()
            .ok_or_else(|| fail("Choose a new package name."))?;
        let absolute =
            fs::canonicalize(parent).map_err(|e| crate::terrain_assets::io(parent, e))?;
        if parent.ancestors().chain(absolute.ancestors()).any(|d| {
            d.extension()
                .is_some_and(|s| s.eq_ignore_ascii_case("bcarto"))
        }) {
            return Err(fail(
                "Choose a destination outside an existing map package.",
            ));
        }
        let (_,report)=self.write_portable_verified(destination,|candidate|{
            let staged=PreparedPackageRead::open(candidate)?;
            if !staged.diagnostics().is_empty(){return Err(fail(staged.diagnostics().join("\n")))}
            let session=staged.into_session()?;
            if session.project()!=self.project() || !self.matches_collected_assets(&session.assets) {
                return Err(fail("The reopened project or its assets differ from the captured copy. Keep the original."));
            }
            let report=session.scene_compatibility(&session.document_id().to_string(),session.revision())?.verify()?;
            if !report.verified{return Err(fail(report.issues.join("\n")))}
            // Exercise the complete registered read offline, including polygon
            // and terrain dependencies. No renderer, installed solver or cache.
            for scene in &report.scene_ids {
                session.inspect_scene_surface(scene,None,report.revision)?;
            }
            drop(session);
            issue()?;
            Ok(report)
        })?;
        Ok(report)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::terrain::test_support::terrain_session;
    use carto_core::package::PROJECT_FILE;

    fn capture(s: &Session) -> Result<PackageContents, SessionError> {
        let snapshot =
            s.snapshot_protected_scene_copy(&s.document_id().to_string(), s.revision())?;
        s.complete_package_write(snapshot.prepare()?)
    }

    #[test]
    fn protected_copy_reopens_without_caches_and_refuses_missing_assets() {
        let (source, mut s, layer) = terrain_session();
        let scene = s
            .create_terrain_scene(&layer, "Tetons", None, None, s.revision())
            .unwrap()
            .scene_id;
        let dir = tempfile::tempdir().unwrap();
        let dest = dir.path().join("Test.bcarto");
        let id = s.document_id().to_string();
        let rev = s.revision();
        let content = capture(&s).unwrap();
        let result = content
            .write_protected_scene_copy(&dest, || content.check_portable_origin(&s))
            .unwrap();
        assert!(result.verified);
        assert_eq!(result.scene_ids.as_slice(), std::slice::from_ref(&scene));
        assert_eq!(result.parent_id.as_ref(), Some(&id));
        assert_ne!(result.document_id, id);
        assert_eq!(s.document_id().to_string(), id);
        assert_eq!(s.revision(), rev);
        assert!(s.package_dir().is_none());
        let asset = result
            .assets
            .iter()
            .find(|a| a.name.starts_with("assets/terrain/"))
            .unwrap();
        assert!(asset.verified && asset.sha256.len() == 64);
        drop(content);
        drop(s);
        drop(source);
        let reopened = Session::open_package(&dest).unwrap();
        assert!(
            reopened
                .inspect_scene_surface(&scene, None, reopened.revision())
                .unwrap()
                .valid_count
                > 0
        );
        assert_eq!(
            reopened
                .scene_compatibility(&result.document_id, result.revision)
                .unwrap()
                .verify()
                .unwrap(),
            result
        );
        drop(reopened);
        std::fs::remove_file(dest.join(&asset.name)).unwrap();
        let broken = Session::open_package(&dest).unwrap();
        let report = broken
            .scene_compatibility(&result.document_id, result.revision)
            .unwrap()
            .verify()
            .unwrap();
        assert!(!report.verified);
        assert!(
            report
                .assets
                .iter()
                .any(|a| !a.verified && a.name == asset.name)
        );
        assert!(!report.issues.is_empty());
        assert!(capture(&broken).is_err());
    }

    #[test]
    fn interrupted_upgrade_preserves_legacy_bytes_and_recovery_never_replaces() {
        let dir = tempfile::tempdir().unwrap();
        let original = dir.path().join("Legacy.bcarto");
        let copy = dir.path().join("Recovered.bcarto");
        fs::create_dir(&original).unwrap();
        let mut json: serde_json::Value =
            serde_json::from_str(&Project::new("Guide").to_json().unwrap()).unwrap();
        json["schema_version"] = 4.into();
        for key in ["document_id", "parent_document_id", "revision", "pages"] {
            json.as_object_mut().unwrap().remove(key);
        }
        let bytes = json.to_string();
        let source = original.join(PROJECT_FILE);
        fs::write(&source, &bytes).unwrap();
        let session = Session::open_package(&original).unwrap();
        assert_eq!(session.migrated_from_schema, Some(4));
        let content = capture(&session).unwrap();
        assert!(
            content
                .write_protected_scene_copy(&copy, || Err(SessionError::Cancelled))
                .is_err()
        );
        assert!(!copy.exists());
        assert_eq!(fs::read_to_string(&source).unwrap(), bytes);
        assert!(
            content
                .write_protected_scene_copy(&original.join("Nested.bcarto"), || Ok(()))
                .is_err()
        );
        let recovered = content
            .write_protected_scene_copy(&copy, || content.check_portable_origin(&session))
            .unwrap();
        assert_eq!(recovered.migrated_from, None);
        let recovery_bytes = fs::read(copy.join(PROJECT_FILE)).unwrap();
        assert!(
            content
                .write_protected_scene_copy(&copy, || Ok(()))
                .is_err()
        );
        assert_eq!(fs::read(copy.join(PROJECT_FILE)).unwrap(), recovery_bytes);
        assert_eq!(fs::read_to_string(&source).unwrap(), bytes);
        let mut future: serde_json::Value = serde_json::from_slice(&recovery_bytes).unwrap();
        future["schema_version"] = (SCHEMA_VERSION + 1).into();
        fs::write(copy.join(PROJECT_FILE), future.to_string()).unwrap();
        assert!(Session::open_package(&copy).is_err());
        assert_eq!(fs::read_to_string(&source).unwrap(), bytes);
    }
}
