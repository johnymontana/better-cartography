//! The `.bcarto` document package on disk.
//!
//! ```text
//! MyMap.bcarto/
//!   manifest.json   schema version, engine version, timestamps
//!   project.json    the Project (stable key order; diffs well)
//!   data.duckdb     imported tables and indexes
//!   assets/         symbols, images, style presets
//!   cache/          derived rasters and tile cache; safe to delete
//!   preview.png     Quick Look thumbnail
//! ```

use std::fs;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use thiserror::Error;

use crate::project::{
    BASE_SCHEMA_VERSION, Project, SUPPORTED_SCHEMA_VERSIONS, supported_schema_version,
};

pub const PROJECT_FILE: &str = "project.json";
pub const MANIFEST_FILE: &str = "manifest.json";
pub const DATABASE_FILE: &str = "data.duckdb";
pub const ASSETS_DIR: &str = "assets";
pub const CACHE_DIR: &str = "cache";
pub const PREVIEW_FILE: &str = "preview.png";
pub const EXTENSION: &str = "bcarto";

/// Integrity of the exact bytes published beside the manifest. A package
/// without a database has zero bytes and the digest of the empty string.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Consistency {
    pub revision: u64,
    pub project_sha256: String,
    pub database_bytes: u64,
    pub database_sha256: String,
}

impl Consistency {
    pub fn matches_database(&self, database: Option<(String, u64)>) -> bool {
        match database {
            None => {
                self.database_bytes == 0
                    && self.database_sha256 == format!("{:x}", Sha256::digest([]))
            }
            Some((hash, bytes)) => {
                bytes != 0 && self.database_bytes == bytes && self.database_sha256 == hash
            }
        }
    }

    /// Package I/O already hashes the database while copying it.
    pub fn new(
        revision: u64,
        project: &[u8],
        database: Option<(String, u64)>,
    ) -> Result<Self, PackageError> {
        // Zero denotes an absent database. A present, empty file is truncated.
        if matches!(database, Some((_, 0))) {
            return Err(PackageError::PackageTorn);
        }
        let (database_sha256, database_bytes) =
            database.unwrap_or_else(|| (format!("{:x}", Sha256::digest([])), 0));
        Ok(Self {
            revision,
            project_sha256: format!("{:x}", Sha256::digest(project)),
            database_bytes,
            database_sha256,
        })
    }
}

/// Read-only inspection. Bound the work to the original file length, even
/// when a file provider is replacing the database during inspection.
pub fn database_fingerprint(path: &Path) -> Result<Option<(String, u64)>, PackageError> {
    use std::io::{Read, copy};
    let metadata = match fs::symlink_metadata(path) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        result => result.map_err(io_err(path))?,
    };
    if !metadata.is_file() {
        return Err(PackageError::PackageTorn);
    }
    let file = fs::File::open(path).map_err(io_err(path))?;
    let mut hash = Sha256::new();
    let bytes =
        copy(&mut file.take(metadata.len().saturating_add(1)), &mut hash).map_err(io_err(path))?;
    if bytes != metadata.len() {
        return Err(PackageError::PackageTorn);
    }
    Ok(Some((format!("{:x}", hash.finalize()), bytes)))
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Manifest {
    pub schema_version: u32,
    pub engine_version: String,
    /// Seconds since the Unix epoch.
    pub created: u64,
    pub modified: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub consistency: Option<Consistency>,
}

/// Read the integrity and version fields even if a later writer changed
/// other metadata. Only omission means an old, unstamped package.
#[derive(Default, Deserialize)]
pub struct ManifestInfo {
    pub schema_version: Option<u32>,
    pub engine_version: Option<String>,
    #[serde(default, deserialize_with = "read_stamp")]
    pub consistency: Option<Result<Consistency, serde_json::Error>>,
}

fn read_stamp<'de, D: serde::Deserializer<'de>>(
    de: D,
) -> Result<Option<Result<Consistency, serde_json::Error>>, D::Error> {
    let value = serde_json::Value::deserialize(de)?;
    Ok(Some(serde_json::from_value(value)))
}

impl Manifest {
    pub fn new() -> Self {
        let now = now_secs();
        Manifest {
            schema_version: BASE_SCHEMA_VERSION,
            engine_version: env!("CARGO_PKG_VERSION").to_string(),
            created: now,
            modified: now,
            consistency: None,
        }
    }

    pub fn to_json(&self) -> serde_json::Result<String> {
        serde_json::to_string_pretty(self)
    }
}

impl Default for Manifest {
    fn default() -> Self {
        Self::new()
    }
}

fn now_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

#[derive(Debug, Error)]
pub enum PackageError {
    #[error("I/O error at {path}: {source}")]
    Io {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
    #[error("invalid JSON in {path}: {source}")]
    Json {
        path: PathBuf,
        #[source]
        source: serde_json::Error,
    },
    #[error(
        "unsupported project schema version {0}; supported versions are {SUPPORTED_SCHEMA_VERSIONS}"
    )]
    UnsupportedSchema(u32),
    #[error(
        "PackageTorn: project.json or data.duckdb does not match the saved manifest. Wait for sync or restore an intact copy."
    )]
    PackageTorn,
}

fn io_err(path: &Path) -> impl FnOnce(std::io::Error) -> PackageError + '_ {
    move |source| PackageError::Io {
        path: path.to_path_buf(),
        source,
    }
}

pub fn database_path(dir: &Path) -> PathBuf {
    dir.join(DATABASE_FILE)
}

// Syntactic inspection of future packages cannot use ProjectWire. Kept in
// sync with the reader's generated properties by the test below.
const PROJECT_FIELDS: &[&str] = &[
    "catalog_sources",
    "color",
    "crs",
    "document_id",
    "export_presets",
    "graphic_styles",
    "layers",
    "measurement_policy",
    "name",
    "pages",
    "parent_document_id",
    "publish_profiles",
    "revision",
    "scenes",
    "schema_version",
    "swatches",
    "symbols",
    "terrain_presets",
    "text_styles",
    "view",
    "visibility",
];

/// Inspect only object names when the typed reader has refused a package.
/// Skip values, never migrate or interpret a future project's contents.
pub fn inspect_unknown_keys(bytes: &[u8]) -> Option<Vec<String>> {
    use crate::project::{MAX_PROJECT_JSON_DEPTH, json_depth};
    use std::collections::BTreeMap;
    let text = std::str::from_utf8(bytes).ok()?;
    if json_depth(text) > MAX_PROJECT_JSON_DEPTH {
        return None;
    }
    let fields: BTreeMap<String, serde::de::IgnoredAny> = serde_json::from_str(text).ok()?;
    Some(
        fields
            .into_keys()
            .filter(|k| !PROJECT_FIELDS.contains(&k.as_str()))
            .collect(),
    )
}

/// Write `project.json`, create or update `manifest.json`, and make sure the
/// package directories exist. Does not touch the database.
pub fn save(project: &Project, dir: &Path) -> Result<Manifest, PackageError> {
    // Validate and serialize before even creating directories. An invalid typed
    // document (including future versions/NaN) cannot rewrite an existing file.
    let project_path = dir.join(PROJECT_FILE);
    let json = project.to_json().map_err(|source| PackageError::Json {
        path: project_path.clone(),
        source,
    })?;
    let stamp = Consistency::new(
        project.revision,
        json.as_bytes(),
        database_fingerprint(&database_path(dir))?,
    )?;
    for sub in ["", ASSETS_DIR, CACHE_DIR] {
        let p = dir.join(sub);
        fs::create_dir_all(&p).map_err(io_err(&p))?;
    }

    let manifest_path = dir.join(MANIFEST_FILE);
    let mut manifest = match fs::read_to_string(&manifest_path) {
        Ok(text) => {
            serde_json::from_str::<Manifest>(&text).map_err(|source| PackageError::Json {
                path: manifest_path.clone(),
                source,
            })?
        }
        Err(_) => Manifest::new(),
    };
    manifest.schema_version = project.schema_version;
    manifest.engine_version = env!("CARGO_PKG_VERSION").to_string();
    manifest.modified = now_secs();
    manifest.consistency = Some(stamp);

    fs::write(&project_path, json).map_err(io_err(&project_path))?;
    let mjson = manifest.to_json().map_err(|source| PackageError::Json {
        path: manifest_path.clone(),
        source,
    })?;
    fs::write(&manifest_path, mjson).map_err(io_err(&manifest_path))?;
    Ok(manifest)
}

pub fn load(dir: &Path) -> Result<Project, PackageError> {
    let manifest_path = dir.join(MANIFEST_FILE);
    let stamp = match fs::read(&manifest_path) {
        Ok(bytes) => {
            let manifest: ManifestInfo =
                serde_json::from_slice(&bytes).map_err(|source| PackageError::Json {
                    path: manifest_path,
                    source,
                })?;
            if let Some(version) = manifest.schema_version
                && !supported_schema_version(u64::from(version))
            {
                return Err(PackageError::UnsupportedSchema(version));
            }
            manifest
                .consistency
                .transpose()
                .map_err(|_| PackageError::PackageTorn)?
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
        Err(e) => return Err(io_err(&manifest_path)(e)),
    };
    let project_path = dir.join(PROJECT_FILE);
    let bytes = match fs::read(&project_path) {
        Err(e) if stamp.is_some() && e.kind() == std::io::ErrorKind::NotFound => {
            return Err(PackageError::PackageTorn);
        }
        result => result.map_err(io_err(&project_path))?,
    };
    if let Some(stamp) = stamp.as_ref()
        && (stamp.project_sha256 != format!("{:x}", Sha256::digest(&bytes))
            || !stamp.matches_database(database_fingerprint(&database_path(dir))?))
    {
        return Err(PackageError::PackageTorn);
    }
    let text = std::str::from_utf8(&bytes).map_err(|e| {
        io_err(&project_path)(std::io::Error::new(std::io::ErrorKind::InvalidData, e))
    })?;
    let project = load_json(text).map_err(|e| match e {
        LoadError::Json(source) => PackageError::Json {
            path: project_path.clone(),
            source,
        },
        LoadError::Unsupported(v) => PackageError::UnsupportedSchema(v),
    })?;
    if stamp.is_some_and(|s| s.revision != project.revision) {
        return Err(PackageError::PackageTorn);
    }
    Ok(project)
}

enum LoadError {
    Json(serde_json::Error),
    Unsupported(u32),
}

fn load_json(text: &str) -> Result<Project, LoadError> {
    #[derive(Deserialize)]
    struct Version {
        schema_version: u32,
    }
    let v: Version = serde_json::from_str(text).map_err(LoadError::Json)?;
    if !supported_schema_version(u64::from(v.schema_version)) {
        return Err(LoadError::Unsupported(v.schema_version));
    }
    // Project Deserialize owns migration/version checks for every loading path.
    Project::from_json(text).map_err(LoadError::Json)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn inspection_fields_match_the_project_schema_and_keep_the_depth_limit() {
        let schema = schemars::schema_for!(Project);
        let mut keys: Vec<_> = schema
            .get("properties")
            .unwrap()
            .as_object()
            .unwrap()
            .keys()
            .collect();
        keys.sort();
        assert_eq!(keys, PROJECT_FIELDS);
        let depth = crate::project::MAX_PROJECT_JSON_DEPTH;
        let deep = format!(
            r#"{{"future":{}1{}}}"#,
            "[".repeat(depth),
            "]".repeat(depth)
        );
        assert_eq!(inspect_unknown_keys(deep.as_bytes()), None);
    }

    #[test]
    fn save_and_load_round_trip() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().join("Test.bcarto");
        let p = Project::new("Round trip");
        let m1 = save(&p, &dir).unwrap();
        assert!(dir.join(ASSETS_DIR).is_dir());
        assert!(dir.join(CACHE_DIR).is_dir());
        let back = load(&dir).unwrap();
        assert_eq!(back, p);
        let m2 = save(&p, &dir).unwrap();
        assert_eq!(m1.created, m2.created);
    }

    #[test]
    fn a_present_stamp_requires_all_fields_and_a_project() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path();
        let manifest = dir.join(MANIFEST_FILE);
        let saved = save(&Project::new("Original"), dir).unwrap();
        for stamp in [serde_json::Value::Null, serde_json::json!({"revision":0})] {
            let mut damaged = serde_json::to_value(&saved).unwrap();
            damaged["consistency"] = stamp;
            fs::write(&manifest, damaged.to_string()).unwrap();
            assert!(matches!(load(dir), Err(PackageError::PackageTorn)));
        }
        fs::write(&manifest, saved.to_json().unwrap()).unwrap();
        fs::remove_file(dir.join(PROJECT_FILE)).unwrap();
        assert!(matches!(load(dir), Err(PackageError::PackageTorn)));
    }

    #[test]
    fn a_zero_byte_database_cannot_be_stamped_or_replace_a_saved_project() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path();
        let mut project = Project::new("Original");
        let original = save(&project, dir).unwrap();
        let before = fs::read(dir.join(PROJECT_FILE)).unwrap();
        fs::write(database_path(dir), []).unwrap();
        project.name = "Edited".into();
        assert!(matches!(
            save(&project, dir),
            Err(PackageError::PackageTorn)
        ));
        assert_eq!(fs::read(dir.join(PROJECT_FILE)).unwrap(), before);
        assert_eq!(
            fs::read_to_string(dir.join(MANIFEST_FILE)).unwrap(),
            original.to_json().unwrap()
        );
    }

    #[test]
    fn unknown_top_level_keys_survive_save() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path();
        let path = dir.join(PROJECT_FILE);
        let mut json = serde_json::to_value(Project::new("Original")).unwrap();
        json["x_future"] = serde_json::json!({"steps": [false, 12, null, "ink"]});
        fs::write(&path, json.to_string()).unwrap();
        let mut project = load(dir).unwrap();
        project.name = "Revised".into();
        save(&project, dir).unwrap();
        let revised: serde_json::Value = serde_json::from_slice(&fs::read(path).unwrap()).unwrap();
        assert_eq!(revised["name"], "Revised");
        assert_eq!(revised["x_future"], json["x_future"]);
    }

    #[test]
    fn unknown_numbers_keep_their_spelling_and_nested_structure() {
        let raw =
            r#"{"count":123456789012345678901234567890,"scale":[0.12345678901234567890,-0.0]}"#;
        let original = Project::new("Older reader").to_json().unwrap();
        let json = original.replacen('{', &format!(r#"{{"x_future":{raw},"#), 1);
        let revised = Project::from_json(&json).unwrap();
        assert!(revised.to_json().unwrap().contains(raw));
    }

    #[test]
    fn rejects_newer_schema() {
        let text = r#"{"schema_version": 999, "name": "x", "crs": {"kind":"epsg","code":3857}, "view": {"extent": {"min_x":0,"min_y":0,"max_x":1,"max_y":1}, "rotation_deg": 0}, "layers": []}"#;
        assert!(matches!(load_json(text), Err(LoadError::Unsupported(999))));
    }

    #[test]
    fn save_and_load_keep_identity_and_revision() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().join("Id.bcarto");
        let mut p = Project::new("Identity");
        p.revision = 9;
        save(&p, &dir).unwrap();
        let back = load(&dir).unwrap();
        assert_eq!(back.document_id, p.document_id);
        assert_eq!(back.revision, 9);
        assert_eq!(back.schema_version, BASE_SCHEMA_VERSION);
        assert_eq!(BASE_SCHEMA_VERSION, 6);
    }
}
