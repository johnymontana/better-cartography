//! Process-wide limits for the native stack shared by the CLI and both hosts.
//! The first consumer freezes the desktop defaults if no host opted in.
use std::path::Path;
use std::sync::{Mutex, OnceLock};

use crate::TerrainReadError;

/// Byte counts except for GDAL's MB-valued configuration option. None leaves
/// a library or host default intact. Roots are host-owned, existing directories.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProcessResourceProfile {
    pub picture_cache_bytes: u64,
    pub terrain_ledger_bytes: u64,
    pub terrain_submission_bytes: u64,
    pub placed_image_cache_bytes: u64,
    pub raster_window_bytes: u64,
    pub gdal_cache_mb: u32,
    pub skia_gpu_cache_bytes: u64,
    pub terrain_export_bytes: u64,
    pub duckdb_memory_bytes: Option<u64>,
    pub duckdb_threads: Option<u32>,
    pub process_memory_limit_bytes: Option<u64>,
    pub working_copy_root: Option<String>,
    pub temp_root: Option<String>,
    pub journal_root: Option<String>,
    pub tile_cache_root: Option<String>,
}

impl Default for ProcessResourceProfile {
    fn default() -> Self {
        Self {
            picture_cache_bytes: 512 << 20,
            terrain_ledger_bytes: 512 << 20,
            terrain_submission_bytes: 512 << 20,
            placed_image_cache_bytes: 512 << 20,
            raster_window_bytes: 256 << 20,
            gdal_cache_mb: 512,
            skia_gpu_cache_bytes: 128 << 20,
            terrain_export_bytes: 1 << 30,
            duckdb_memory_bytes: None,
            duckdb_threads: None,
            process_memory_limit_bytes: None,
            working_copy_root: None,
            temp_root: None,
            journal_root: None,
            tile_cache_root: None,
        }
    }
}

impl ProcessResourceProfile {
    fn validate(&self) -> Result<(), TerrainReadError> {
        let invalid = |message: &str| TerrainReadError::InvalidConfiguration(message.into());
        for size in [
            self.picture_cache_bytes,
            self.terrain_ledger_bytes,
            self.terrain_submission_bytes,
            self.placed_image_cache_bytes,
            self.raster_window_bytes,
            self.skia_gpu_cache_bytes,
            self.terrain_export_bytes,
        ] {
            if size == 0 || size > isize::MAX as u64 {
                return Err(invalid(
                    "native cache and budget sizes must be positive and addressable",
                ));
            }
        }
        // GDAL treats bare numbers >= 100000 as bytes. The terrain API
        // rejects a control larger than 2 GiB. Fail here instead of at render.
        if !(1..100_000).contains(&self.gdal_cache_mb)
            || self.terrain_export_bytes > 2 << 30
            || self.terrain_ledger_bytes > 2 << 30
            || self.process_memory_limit_bytes.is_some_and(|n| n < 4)
            || self
                .duckdb_memory_bytes
                .is_some_and(|n| n == 0 || n > i64::MAX as u64)
            || self
                .duckdb_threads
                .is_some_and(|n| n == 0 || n > i32::MAX as u32)
        {
            return Err(invalid("invalid native resource limit"));
        }
        for dir in [
            &self.working_copy_root,
            &self.temp_root,
            &self.journal_root,
            &self.tile_cache_root,
        ]
        .into_iter()
        .flatten()
        {
            let path = Path::new(dir);
            if !path.is_absolute() || !path.is_dir() {
                return Err(invalid(
                    "resource roots must be absolute paths to existing directories",
                ));
            }
        }
        Ok(())
    }
}

static PROFILE: OnceLock<ProcessResourceProfile> = OnceLock::new();
// Serialize the one-time tempfile override with *both* ways to initialize.
// No lock is taken on subsequent frame or connection reads.
static STARTUP: Mutex<()> = Mutex::new(());

pub fn process_resources() -> &'static ProcessResourceProfile {
    if let Some(profile) = PROFILE.get() {
        return profile;
    }
    let _startup = STARTUP.lock().unwrap_or_else(|e| e.into_inner());
    PROFILE.get_or_init(ProcessResourceProfile::default)
}

/// Call after bundle setup and before admission, databases or the first engine.
/// Never mutate environment variables once host threads may be running.
pub fn configure_process_resources(
    profile: ProcessResourceProfile,
) -> Result<(), TerrainReadError> {
    profile.validate()?;
    let _startup = STARTUP.lock().unwrap_or_else(|e| e.into_inner());
    if PROFILE.get().is_some() {
        return Err(TerrainReadError::InvalidConfiguration(
            "configure process resources once before starting the native runtime".into(),
        ));
    }
    if let Some(root) = &profile.temp_root {
        tempfile::env::override_temp_dir(Path::new(root)).map_err(|_| {
            TerrainReadError::InvalidConfiguration("temporary directory already configured".into())
        })?;
    }
    PROFILE.get_or_init(|| profile);
    Ok(())
}
