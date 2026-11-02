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

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Manifest {
    pub schema_version: u32,
    pub engine_version: String,
    /// Seconds since the Unix epoch.
    pub created: u64,
    pub modified: u64,
}

impl Manifest {
    pub fn new() -> Self {
        let now = now_secs();
        Manifest {
            schema_version: BASE_SCHEMA_VERSION,
            engine_version: env!("CARGO_PKG_VERSION").to_string(),
            created: now,
            modified: now,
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

    fs::write(&project_path, json).map_err(io_err(&project_path))?;
    let mjson = manifest.to_json().map_err(|source| PackageError::Json {
        path: manifest_path.clone(),
        source,
    })?;
    fs::write(&manifest_path, mjson).map_err(io_err(&manifest_path))?;
    Ok(manifest)
}

pub fn load(dir: &Path) -> Result<Project, PackageError> {
    let project_path = dir.join(PROJECT_FILE);
    let text = fs::read_to_string(&project_path).map_err(io_err(&project_path))?;
    load_json(&text).map_err(|e| match e {
        LoadError::Json(source) => PackageError::Json {
            path: project_path.clone(),
            source,
        },
        LoadError::Unsupported(v) => PackageError::UnsupportedSchema(v),
    })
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
