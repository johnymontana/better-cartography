//! Inspect without opening DuckDB, migrating a project in place or issuing an
//! identity. Opening checks the bytes it actually copied, even after inspection.
use super::{
    MAX_JSON, Session, SessionError, contained, contains_vectors, fail, inventory, io, package,
    read_small,
};
use carto_core::{
    Project, SCHEMA_VERSION,
    package::{Consistency, ManifestInfo, PackageError},
    project::supported_schema_version,
};
use serde::{Deserialize, Serialize};
use std::{
    fs,
    path::{Path, PathBuf},
};

#[derive(Debug, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum StampState {
    Consistent,
    Absent,
    Torn,
}

#[derive(Debug, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum CompatibilityStatus {
    Compatible,
    NeedsNewer,
    MissingFiles,
    Torn,
}

/// The schema on the manifest and the minimum reader stored in project.json
/// are reported separately. A pre-identity project has no stored id or revision.
#[derive(Debug, Serialize)]
pub struct PackageCompatibility {
    pub status: CompatibilityStatus,
    pub schema_version: Option<u32>,
    pub minimum_reader: Option<u32>,
    pub reader_version: u32,
    pub engine_version: Option<String>,
    pub document_id: Option<String>,
    pub revision: Option<u64>,
    pub database_bytes: u64,
    pub stamp: StampState,
    pub unknown_keys: Vec<String>,
    pub missing_files: Vec<String>,
}

#[derive(Default, Deserialize)]
struct ProjectInfo {
    schema_version: Option<u32>,
    document_id: Option<String>,
    revision: Option<u64>,
}

pub(super) struct PackageHeader {
    manifest: Option<ManifestInfo>,
    bytes: Option<Vec<u8>>,
    info: ProjectInfo,
    project_torn: bool,
}

fn optional_file(root: &Path, name: &str, limit: u64) -> Result<Option<Vec<u8>>, SessionError> {
    let path = contained(root, Path::new(name))?;
    if !path.try_exists().map_err(|e| io(&path, e))? {
        return Ok(None);
    }
    read_small(&path, limit).map(Some)
}

impl PackageHeader {
    pub(super) fn read(root: &Path) -> Result<Self, SessionError> {
        let manifest: Option<ManifestInfo> =
            optional_file(root, package::MANIFEST_FILE, 64 * 1024)?
                .map(|bytes| serde_json::from_slice(&bytes))
                .transpose()?;
        let bytes = optional_file(root, package::PROJECT_FILE, MAX_JSON)?;
        // A partial download can truncate a stamped project halfway through
        // its JSON. Check its digest before calling the typed project reader.
        let info: ProjectInfo = bytes
            .as_deref()
            .and_then(|b| serde_json::from_slice(b).ok())
            .unwrap_or_default();
        // A newer reader requirement and a torn write are independent.
        // Check only the revision and exact file contents in the stamp.
        let project_torn = match manifest.as_ref().and_then(|m| m.consistency.as_ref()) {
            None => false,
            Some(Err(_)) => true,
            Some(Ok(stamp)) => {
                use sha2::{Digest, Sha256};
                info.revision != Some(stamp.revision)
                    || bytes
                        .as_ref()
                        .is_none_or(|b| stamp.project_sha256 != format!("{:x}", Sha256::digest(b)))
            }
        };
        Ok(Self {
            manifest,
            bytes,
            info,
            project_torn,
        })
    }

    fn unsupported(&self) -> Option<u32> {
        [
            self.manifest.as_ref().and_then(|m| m.schema_version),
            self.info.schema_version,
        ]
        .into_iter()
        .flatten()
        .find(|&version| !supported_schema_version(version.into()))
    }

    fn stamp(&self) -> Option<&Consistency> {
        self.manifest.as_ref()?.consistency.as_ref()?.as_ref().ok()
    }

    pub(super) fn checked_project(&self) -> Result<&[u8], SessionError> {
        if let Some(version) = self.unsupported() {
            return Err(PackageError::UnsupportedSchema(version).into());
        }
        if self.project_torn {
            return Err(PackageError::PackageTorn.into());
        }
        self.bytes
            .as_deref()
            .ok_or_else(|| fail("The map's project.json is missing from the package"))
    }

    pub(super) fn database_path(&self, root: &Path) -> Result<Option<PathBuf>, SessionError> {
        let path = contained(root, Path::new(package::DATABASE_FILE))?;
        if path.try_exists().map_err(|e| io(&path, e))? {
            return Ok(Some(path));
        }
        // A legacy export cannot substitute for a missing stamped database.
        if self.stamp().is_some() {
            return Ok(None);
        }
        let mut legacy = fs::read_dir(root)
            .map_err(|e| io(root, e))?
            .filter_map(Result::ok)
            .filter(|e| {
                e.file_name()
                    .to_str()
                    .is_some_and(|n| n.starts_with("export-") && n.ends_with(".duckdb"))
            })
            .map(|e| e.path());
        Ok(match (legacy.next(), legacy.next()) {
            (first, None) => first,
            _ => None,
        })
    }

    pub(super) fn stamp_state(&self, database: Option<(String, u64)>) -> StampState {
        if self.project_torn {
            return StampState::Torn;
        }
        match self.stamp() {
            None => StampState::Absent,
            Some(stamp) if stamp.matches_database(database) => StampState::Consistent,
            Some(_) => StampState::Torn,
        }
    }
}

impl Session {
    /// Check a package at rest without importing data, changing the document
    /// or following linked resources. A file-provider host coordinates this
    /// read and decides when to retry a torn package.
    pub fn package_compatibility(directory: &Path) -> Result<PackageCompatibility, SessionError> {
        let root = fs::canonicalize(directory).map_err(|e| io(directory, e))?;
        let header = PackageHeader::read(&root)?;
        let source = header.database_path(&root)?;
        let database = source
            .as_deref()
            .map(package::database_fingerprint)
            .transpose()?
            .flatten();
        let database_bytes = database.as_ref().map_or(0, |(_, len)| *len);
        let mut missing_files = Vec::new();
        if header.manifest.is_none() {
            missing_files.push(package::MANIFEST_FILE.to_owned());
        }
        if header.bytes.is_none() {
            missing_files.push(package::PROJECT_FILE.to_owned());
        }
        let mut unknown_keys = Vec::new();
        let mut requires_database = header.stamp().is_some_and(|s| s.database_bytes > 0);
        if let Ok(bytes) = header.checked_project() {
            let project = Project::from_json(
                std::str::from_utf8(bytes).map_err(|_| fail("project.json is not UTF-8"))?,
            )?;
            unknown_keys.extend(project.unknown_keys().cloned());
            requires_database |= contains_vectors(&project.layers);
            let managed = inventory(&project)?.into_iter().map(|file| file.path);
            let artwork = project
                .art_asset_names()
                .into_iter()
                .map(|name| format!("{}/{name}", package::ASSETS_DIR));
            for file in managed.chain(artwork) {
                let path = contained(&root, Path::new(&file))?;
                match fs::metadata(&path) {
                    Ok(meta) if meta.is_file() => {}
                    Ok(_) => missing_files.push(file),
                    Err(e) if e.kind() == std::io::ErrorKind::NotFound => missing_files.push(file),
                    Err(e) => return Err(io(&path, e)),
                }
            }
        } else if let Some(keys) = header
            .bytes
            .as_deref()
            .and_then(package::inspect_unknown_keys)
        {
            unknown_keys = keys;
        }
        if database.is_none() && requires_database {
            missing_files.push(package::DATABASE_FILE.to_owned());
        }
        let stamp = header.stamp_state(database);
        let status = if header.unsupported().is_some() {
            CompatibilityStatus::NeedsNewer
        } else if stamp == StampState::Torn {
            CompatibilityStatus::Torn
        } else if missing_files
            .iter()
            .any(|name| name != package::MANIFEST_FILE)
        {
            CompatibilityStatus::MissingFiles
        } else {
            CompatibilityStatus::Compatible
        };
        let manifest = header.manifest.unwrap_or_default();
        Ok(PackageCompatibility {
            status,
            schema_version: manifest.schema_version.or(header.info.schema_version),
            minimum_reader: header.info.schema_version,
            reader_version: SCHEMA_VERSION,
            engine_version: manifest.engine_version,
            document_id: header.info.document_id,
            revision: header.info.revision,
            database_bytes,
            stamp,
            unknown_keys,
            missing_files,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::PreparedPackageRead;
    use crate::capabilities::conformance::session_with_layer;

    fn assert_torn(path: &Path) {
        let report = Session::package_compatibility(path).unwrap();
        assert_eq!(report.status, CompatibilityStatus::Torn);
        assert_eq!(report.stamp, StampState::Torn);
        assert!(matches!(
            PreparedPackageRead::open_cli(path),
            Err(SessionError::Package(PackageError::PackageTorn))
        ));
        assert!(matches!(
            Session::open_package(path),
            Err(SessionError::Package(PackageError::PackageTorn))
        ));
    }

    #[test]
    fn package_compatibility_reports_one_missing_asset_for_grouped_embedded_images() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("Images.bcarto");
        let mut session = Session::new("Images");
        let page = session
            .add_page(crate::PageSpec {
                name: None,
                size_pt: [300., 400.],
                margins_pt: None,
                bleed_pt: None,
                index: None,
            })
            .unwrap()
            .id
            .to_string();
        let png = carto_data::placed_image::test_images::quadrants("PNG", 8, 4, &[]);
        let ids = [20., 60.].map(|x| {
            let spec = serde_json::from_value(serde_json::json!({
                "path": "", "at_pt": [x,20.], "width_pt": 20.
            }))
            .unwrap();
            session
                .add_image_bytes(&page, "map.png", png.clone(), spec)
                .unwrap()
                .node
                .id
                .to_string()
        });
        session.art_group(&ids, None).unwrap();
        session.save_package(&path).unwrap();
        assert_eq!(
            Session::package_compatibility(&path).unwrap().status,
            CompatibilityStatus::Compatible
        );
        fs::remove_file(path.join("assets/map.png")).unwrap();
        let report = Session::package_compatibility(&path).unwrap();
        assert_eq!(report.status, CompatibilityStatus::MissingFiles);
        assert_eq!(report.stamp, StampState::Consistent);
        assert_eq!(report.missing_files, ["assets/map.png"]);
    }

    #[test]
    fn package_compatibility_lists_unknown_keys_without_opening_future_content() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let project = root.join(package::PROJECT_FILE);
        let manifest = root.join(package::MANIFEST_FILE);
        let mut json = serde_json::to_value(Project::new("Future")).unwrap();
        json["x_future"] = serde_json::json!({"futureData":42});
        let upgraded = Project::from_json(&json.to_string()).unwrap();
        let mut saved = package::save(&upgraded, root).unwrap();
        saved.schema_version = 99;
        fs::write(&manifest, saved.to_json().unwrap()).unwrap();
        let report = Session::package_compatibility(root).unwrap();
        assert_eq!(report.status, CompatibilityStatus::NeedsNewer);
        assert_eq!(report.stamp, StampState::Consistent);
        assert_eq!(report.unknown_keys, ["x_future"]);
        assert!(Session::open_package(root).is_err());

        // A future reader might use an entirely different layer representation.
        json["schema_version"] = 99.into();
        json["layers"] = serde_json::json!({"unknown_layout": ["nested"]});
        fs::write(&project, json.to_string()).unwrap();
        carto_testkit::unstamp_fixture(root);
        let report = Session::package_compatibility(root).unwrap();
        assert_eq!(report.status, CompatibilityStatus::NeedsNewer);
        assert_eq!(report.unknown_keys, ["x_future"]);
        assert!(Session::open_package(root).is_err());
    }

    #[test]
    fn package_compatibility_checks_database_bytes_even_at_the_same_length() {
        let (mut session, dir, _) = session_with_layer();
        let path = dir.path().join("Map.bcarto");
        session.save_package(&path).unwrap();
        let report = Session::package_compatibility(&path).unwrap();
        assert_eq!(report.status, CompatibilityStatus::Compatible);
        assert_eq!(report.stamp, StampState::Consistent);
        assert_eq!(report.document_id, Some(session.document_id().to_string()));
        assert_eq!(report.revision, Some(session.revision()));
        let db = path.join(package::DATABASE_FILE);
        let mut bytes = fs::read(&db).unwrap();
        assert_eq!(report.database_bytes, bytes.len() as u64);
        bytes[0] ^= 1;
        fs::write(&db, &bytes).unwrap();
        assert_torn(&path);
        assert_eq!(fs::read(&db).unwrap(), bytes);
        fs::write(&db, &bytes[..4096]).unwrap();
        assert_torn(&path);
        fs::rename(db, path.join("export-legacy.duckdb")).unwrap();
        assert_torn(&path);
        assert_eq!(
            Session::package_compatibility(&path).unwrap().missing_files,
            [package::DATABASE_FILE]
        );
    }

    #[test]
    fn package_compatibility_checks_empty_legacy_partial_and_future_packages() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("Empty.bcarto");
        Session::new("Empty").save_package(&path).unwrap();
        let manifest = path.join(package::MANIFEST_FILE);
        let project = path.join(package::PROJECT_FILE);
        let saved: serde_json::Value =
            serde_json::from_slice(&fs::read(&manifest).unwrap()).unwrap();
        let current = Session::package_compatibility(&path).unwrap();
        assert_eq!(current.stamp, StampState::Consistent);
        assert_eq!(current.database_bytes, 0);
        assert!(current.missing_files.is_empty());
        for field in [
            serde_json::json!({}),
            serde_json::json!(null),
            serde_json::json!({"revision":1}),
        ] {
            let mut broken = saved.clone();
            broken["consistency"] = field;
            fs::write(&manifest, broken.to_string()).unwrap();
            assert_torn(&path);
        }
        let mut future = saved.clone();
        future["schema_version"] = 99.into();
        fs::write(&manifest, future.to_string()).unwrap();
        let report = Session::package_compatibility(&path).unwrap();
        assert_eq!(report.status, CompatibilityStatus::NeedsNewer);
        assert_eq!(report.stamp, StampState::Consistent);
        assert_eq!(report.schema_version, Some(99));
        assert_eq!(report.reader_version, SCHEMA_VERSION);
        assert!(matches!(
            Session::open_package(&path),
            Err(SessionError::Package(PackageError::UnsupportedSchema(99)))
        ));
        fs::write(&manifest, saved.to_string()).unwrap();
        let mut json: serde_json::Value =
            serde_json::from_slice(&fs::read(&project).unwrap()).unwrap();
        json["x_future"] = serde_json::json!({"label":"ink"});
        fs::write(&project, json.to_string()).unwrap();
        assert_torn(&path);
        carto_testkit::unstamp_fixture(&path);
        let report = Session::package_compatibility(&path).unwrap();
        assert_eq!(report.stamp, StampState::Absent);
        assert_eq!(report.unknown_keys, ["x_future"]);
        let mut reopened = Session::open_package(&path).unwrap();
        reopened.set_crs("EPSG:4326").unwrap();
        reopened.save_package(&path).unwrap();
        let report = Session::package_compatibility(&path).unwrap();
        assert_eq!(report.stamp, StampState::Consistent);
        assert_eq!(report.unknown_keys, ["x_future"]);
        let mut changed =
            serde_json::from_slice::<serde_json::Value>(&fs::read(&manifest).unwrap()).unwrap();
        changed["consistency"]["revision"] = 33.into();
        fs::write(&manifest, changed.to_string()).unwrap();
        assert_torn(&path);
        fs::remove_file(project).unwrap();
        assert_torn(&path);
        assert_eq!(
            Session::package_compatibility(&path).unwrap().missing_files,
            [package::PROJECT_FILE]
        );
    }

    #[test]
    fn package_compatibility_reports_a_higher_reader_for_a_layer_blur() {
        use carto_core::{
            Layer,
            art::{Effect, EffectKind},
            command::{History, SetLayerEffects},
        };
        let dir = tempfile::tempdir().unwrap();
        let mut project = Project::new("Shoreline");
        let coast = Layer::group("Coast", vec![]);
        let id = coast.id;
        project.replace_layers(vec![coast]);
        package::save(&project, dir.path()).unwrap();
        let original = Session::package_compatibility(dir.path()).unwrap();
        let blur = Effect::new(EffectKind::blur(3.0));
        History::new()
            .execute(&mut project, Box::new(SetLayerEffects::new(id, vec![blur])))
            .unwrap();
        package::save(&project, dir.path()).unwrap();
        let changed = Session::package_compatibility(dir.path()).unwrap();
        assert_eq!(original.minimum_reader, Some(6));
        assert_eq!(changed.minimum_reader, Some(11));
        assert_eq!(changed.schema_version, changed.minimum_reader);
    }
}
