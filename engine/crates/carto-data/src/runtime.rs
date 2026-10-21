//! Explicit native resources for a packaged app. Configure once at startup,
//! before creating a session or using GDAL/DuckDB; never mutate the process
//! environment after Cocoa or Rust worker threads have started.

use std::ffi::{CStr, CString, c_char};
use std::path::{Path, PathBuf};
use std::sync::{Arc, LazyLock, Mutex, PoisonError};

use duckdb::{Config, Connection};
use gdal::cpl::CslStringList;

use crate::{DataError, quote_literal};

#[derive(Debug)]
pub(crate) struct Resources {
    root: PathBuf,
    gdal: PathBuf,
    proj: PathBuf,
    extensions: PathBuf,
    spatial: PathBuf,
    /// Loaded only by [`crate::provider_connection`] (#340), never by a
    /// project, user or agent connection.
    httpfs: PathBuf,
}

#[derive(Default)]
struct Runtime {
    started: bool,
    resources: Option<Arc<Resources>>,
}

static RUNTIME: LazyLock<Mutex<Runtime>> = LazyLock::new(Mutex::default);

struct SearchPathTokens(*mut *mut c_char);
impl Drop for SearchPathTokens {
    fn drop(&mut self) {
        unsafe { gdal_sys::CSLDestroy(self.0) };
    }
}

/// Mark native runtime use. A late attempt to change resource locations is
/// rejected rather than changing the meaning of already-open databases/CRSs.
pub fn begin_use() {
    let _ = resources();
}

pub(crate) fn resources() -> Option<Arc<Resources>> {
    let mut state = RUNTIME.lock().unwrap_or_else(PoisonError::into_inner);
    state.started = true;
    state.resources.clone()
}

/// Owned startup search paths for our private PROJ contexts. Never query
/// OSRGetPROJSearchPaths: its default branch tokenizes proj_info().searchpath
/// after PROJ releases the lock protecting that shared, replaceable buffer.
/// A concurrent native version query can invalidate it even if all Rust callers
/// share a mutex. With no explicit configuration, use the context's own defaults.
///
/// Configure overrides before native work begins, through the bundled initializer
/// or CPL PROJ_DATA/PROJ_LIB (including startup environment variables). Raw foreign
/// OSRSetPROJSearchPaths calls are not an introspectable configuration contract.
pub(crate) fn projection_search_paths() -> Result<Option<Vec<CString>>, DataError> {
    if let Some(resources) = resources() {
        return Ok(Some(vec![
            CString::new(path_text(&resources.proj)?)
                .map_err(|_| DataError::Other("bundled PROJ path contains NUL".into()))?,
        ]));
    }
    // CPL applies its normal config/environment precedence. Copy before another
    // CPL call; supported startup configuration remains immutable during workers.
    let configured = unsafe {
        let mut value = gdal_sys::CPLGetConfigOption(c"PROJ_DATA".as_ptr(), std::ptr::null());
        if value.is_null() {
            value = gdal_sys::CPLGetConfigOption(c"PROJ_LIB".as_ptr(), std::ptr::null());
        }
        if value.is_null() {
            return Ok(None);
        }
        CStr::from_ptr(value).to_owned()
    };
    // Match GDAL's startup tokenization, including order and empty-token handling.
    // An explicitly empty override is refused rather than enabling defaults.
    #[cfg(windows)]
    let separator = c";";
    #[cfg(not(windows))]
    let separator = c":";
    let paths = SearchPathTokens(unsafe {
        gdal_sys::CSLTokenizeString2(configured.as_ptr(), separator.as_ptr(), 0)
    });
    let mut owned = Vec::new();
    if !paths.0.is_null() {
        let mut index = 0;
        while index < 129 {
            let path = unsafe { *paths.0.add(index) };
            if path.is_null() {
                break;
            }
            owned.push(unsafe { CStr::from_ptr(path) }.to_owned());
            index += 1;
        }
    }
    if owned.is_empty() || owned.len() > 128 {
        return Err(DataError::Other(
            "explicit PROJ_DATA/PROJ_LIB must contain 1 to 128 local search paths".into(),
        ));
    }
    Ok(Some(owned))
}

/// Initialize a self-contained app's `Contents/Resources` directory. The
/// DuckDB extension lives under `duckdb/<engine version>/<engine platform>/`;
/// querying the linked engine prevents a stale hard-coded version from using
/// an incompatible extension. Missing resources are errors, never a reason to
/// download an extension or fall back to a developer's Homebrew installation.
pub fn initialize_bundled_runtime(directory: &Path) -> Result<(), DataError> {
    let root = directory.canonicalize().map_err(|e| {
        DataError::Other(format!(
            "could not open bundled runtime resources {}: {e}",
            directory.display()
        ))
    })?;
    let mut state = RUNTIME.lock().unwrap_or_else(PoisonError::into_inner);
    if let Some(resources) = &state.resources {
        return if resources.root == root {
            Ok(())
        } else {
            Err(DataError::Other(
                "bundled runtime was already initialized from another directory; restart the app"
                    .into(),
            ))
        };
    }
    if state.started {
        return Err(DataError::Other("bundled runtime must be initialized before the first engine or database call; restart the app".into()));
    }
    let probe = Connection::open_in_memory_with_flags(offline_config()?)?;
    let version: String = probe.query_row("SELECT version()", [], |r| r.get(0))?;
    let platform: String = probe.query_row("PRAGMA platform", [], |r| r.get(0))?;
    let resources = Resources::discover(root, &version, &platform)?;
    // DuckDB performs its normal signature and version checks. Do not rewrite
    // or macOS-codesign the official extension's signed byte stream.
    resources.load_spatial(&probe)?;
    resources.configure_gdal()?;
    state.resources = Some(Arc::new(resources));
    Ok(())
}

pub(crate) fn offline_config() -> Result<Config, DataError> {
    Ok(Config::default()
        .enable_autoload_extension(false)?
        .with("allow_unsigned_extensions", "false")?)
}

impl Resources {
    fn discover(root: PathBuf, version: &str, platform: &str) -> Result<Self, DataError> {
        for value in [version, platform] {
            if value.is_empty()
                || !value
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))
            {
                return Err(DataError::Other(
                    "the linked DuckDB reported an invalid version/platform".into(),
                ));
            }
        }
        let gdal = required(&root, Path::new("gdal"), true)?;
        required(&root, Path::new("gdal/gdalvrt.xsd"), false)?;
        let proj = required(&root, Path::new("proj"), true)?;
        required(&root, Path::new("proj/proj.db"), false)?;
        let extensions = required(&root, Path::new("duckdb"), true)?;
        let spatial = required(
            &root,
            &Path::new("duckdb")
                .join(version)
                .join(platform)
                .join("spatial.duckdb_extension"),
            false,
        )?;
        let httpfs = required(
            &root,
            &Path::new("duckdb")
                .join(version)
                .join(platform)
                .join("httpfs.duckdb_extension"),
            false,
        )?;
        Ok(Self {
            root,
            gdal,
            proj,
            extensions,
            spatial,
            httpfs,
        })
    }

    pub(crate) fn config(&self) -> Result<Config, DataError> {
        Ok(offline_config()?.with("extension_directory", path_text(&self.extensions)?)?)
    }

    pub(crate) fn load_spatial(&self, conn: &Connection) -> Result<(), DataError> {
        // Absolute LOAD deliberately bypasses ~/.duckdb and any user cache.
        conn.execute_batch(&format!("LOAD {};", quote_literal(path_text(&self.spatial)?)))
            .map_err(|e| DataError::Other(format!("could not load bundled DuckDB spatial extension {}: {e}. Reinstall the complete app bundle", self.spatial.display())))?;
        Ok(())
    }

    /// Load the bundled signed `httpfs` into `conn`, by absolute path like
    /// spatial. Only an isolated provider connection calls this (#340).
    pub(crate) fn load_httpfs(&self, conn: &Connection) -> Result<(), DataError> {
        conn.execute_batch(&format!("LOAD {};", quote_literal(path_text(&self.httpfs)?)))
            .map_err(|e| DataError::Other(format!("could not load bundled DuckDB httpfs extension {}: {e}. Reinstall the complete app bundle", self.httpfs.display())))?;
        Ok(())
    }

    fn configure_gdal(&self) -> Result<(), DataError> {
        let mut paths = CslStringList::new();
        paths.add_string(path_text(&self.proj)?)?;
        gdal::config::set_config_option("GDAL_DATA", path_text(&self.gdal)?)?;
        // GDAL's explicit PROJ API updates the search path used by its thread
        // contexts. CPL config is thread-safe; neither call writes environ.
        // SAFETY: the NUL-terminated list and its strings outlive this call;
        // GDAL copies the search paths and does not mutate the input list.
        unsafe { gdal_sys::OSRSetPROJSearchPaths(paths.as_ptr().cast()) };
        gdal::spatial_ref::SpatialRef::from_epsg(4326).map_err(|e| {
            DataError::Other(format!(
                "could not read bundled PROJ database {}: {e}. Reinstall the complete app bundle",
                self.proj.display()
            ))
        })?;
        Ok(())
    }
}

fn path_text(path: &Path) -> Result<&str, DataError> {
    path.to_str().filter(|s| !s.contains('\0')).ok_or_else(|| {
        DataError::Other(format!(
            "bundled runtime path is not valid UTF-8: {}",
            path.display()
        ))
    })
}

fn required(root: &Path, relative: &Path, directory: bool) -> Result<PathBuf, DataError> {
    let path = root.join(relative);
    let resolved = path.canonicalize().map_err(|e| {
        DataError::Other(format!(
            "missing bundled runtime resource {}: {e}. Reinstall the complete app bundle",
            path.display()
        ))
    })?;
    if !resolved.starts_with(root)
        || if directory {
            !resolved.is_dir()
        } else {
            !resolved.is_file()
        }
    {
        return Err(DataError::Other(format!(
            "invalid bundled runtime resource {}: expected a {} inside the app bundle",
            path.display(),
            if directory { "directory" } else { "file" }
        )));
    }
    path_text(&resolved)?;
    Ok(resolved)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture(root: &Path) {
        for file in [
            "gdal/gdalvrt.xsd",
            "proj/proj.db",
            "duckdb/v1.5.6/osx_arm64/spatial.duckdb_extension",
            "duckdb/v1.5.6/osx_arm64/httpfs.duckdb_extension",
        ] {
            let path = root.join(file);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, []).unwrap();
        }
    }

    #[test]
    fn bundle_layout_requires_the_linked_engine_version_and_complete_resources() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().canonicalize().unwrap();
        fixture(&root);
        let resources = Resources::discover(root.clone(), "v1.5.6", "osx_arm64").unwrap();
        assert_eq!(
            resources.spatial,
            root.join("duckdb/v1.5.6/osx_arm64/spatial.duckdb_extension")
        );
        assert_eq!(
            resources.httpfs,
            root.join("duckdb/v1.5.6/osx_arm64/httpfs.duckdb_extension")
        );
        assert!(
            Resources::discover(root.clone(), "v1.5.7", "osx_arm64")
                .unwrap_err()
                .to_string()
                .contains("v1.5.7")
        );
        // httpfs sits beside spatial; a bundle without it does not start.
        let httpfs = root.join("duckdb/v1.5.6/osx_arm64/httpfs.duckdb_extension");
        std::fs::remove_file(&httpfs).unwrap();
        assert!(
            Resources::discover(root.clone(), "v1.5.6", "osx_arm64")
                .unwrap_err()
                .to_string()
                .contains("httpfs.duckdb_extension")
        );
        std::fs::write(&httpfs, []).unwrap();
        std::fs::remove_file(root.join("proj/proj.db")).unwrap();
        assert!(
            Resources::discover(root, "v1.5.6", "osx_arm64")
                .unwrap_err()
                .to_string()
                .contains("proj.db")
        );
    }

    #[cfg(unix)]
    #[test]
    fn bundle_resources_cannot_escape_through_a_symlink() {
        let temp = tempfile::tempdir().unwrap();
        let outside = tempfile::NamedTempFile::new().unwrap();
        let root = temp.path().canonicalize().unwrap();
        fixture(&root);
        std::fs::remove_file(root.join("proj/proj.db")).unwrap();
        std::os::unix::fs::symlink(outside.path(), root.join("proj/proj.db")).unwrap();
        let error = Resources::discover(root, "v1.5.6", "osx_arm64")
            .unwrap_err()
            .to_string();
        assert!(error.contains("inside the app bundle"), "{error}");
    }

    #[test]
    fn bundled_runtime_loads_without_a_user_extension_cache() {
        // The child owns process-global GDAL/runtime configuration, so this
        // regression can run alongside ordinary development-mode tests.
        let probe = Connection::open_in_memory_with_flags(offline_config().unwrap()).unwrap();
        let version: String = probe
            .query_row("SELECT version()", [], |r| r.get(0))
            .unwrap();
        let platform: String = probe
            .query_row("PRAGMA platform", [], |r| r.get(0))
            .unwrap();
        let installed = std::env::var_os("CARTO_RUNTIME_FIXTURE_DIR").map(PathBuf::from);
        let source = match &installed {
            Some(root) => root.clone(),
            None => {
                let Some(home) = std::env::var_os("HOME").map(PathBuf::from) else {
                    return;
                };
                home.join(".duckdb/extensions")
            }
        };
        let spatial = if installed.is_some() {
            source.join("duckdb")
        } else {
            source.clone()
        }
        .join(&version)
        .join(&platform)
        .join("spatial.duckdb_extension");
        let httpfs = spatial.with_file_name("httpfs.duckdb_extension");
        let gdal = installed.as_ref().map_or_else(
            || PathBuf::from("/opt/homebrew/share/gdal"),
            |p| p.join("gdal"),
        );
        let proj = installed.as_ref().map_or_else(
            || PathBuf::from("/opt/homebrew/share/proj"),
            |p| p.join("proj"),
        );
        if !spatial.is_file()
            || !httpfs.is_file()
            || !gdal.join("gdalvrt.xsd").is_file()
            || !proj.join("proj.db").is_file()
        {
            assert!(
                installed.is_none(),
                "CARTO_RUNTIME_FIXTURE_DIR must contain complete bundle Resources: {}",
                source.display()
            );
            eprintln!(
                "skipped packaged-runtime fixture: set CARTO_RUNTIME_FIXTURE_DIR to complete bundle Resources"
            );
            return;
        }
        let temp = tempfile::Builder::new()
            .prefix("carto runtime's resources ")
            .tempdir()
            .unwrap();
        let root = temp.path().canonicalize().unwrap();
        for (from, relative) in [
            (gdal.join("gdalvrt.xsd"), PathBuf::from("gdal/gdalvrt.xsd")),
            (proj.join("proj.db"), PathBuf::from("proj/proj.db")),
            (
                spatial,
                Path::new("duckdb")
                    .join(&version)
                    .join(&platform)
                    .join("spatial.duckdb_extension"),
            ),
            (
                httpfs,
                Path::new("duckdb")
                    .join(version)
                    .join(platform)
                    .join("httpfs.duckdb_extension"),
            ),
        ] {
            let to = root.join(relative);
            std::fs::create_dir_all(to.parent().unwrap()).unwrap();
            std::fs::copy(from, to).unwrap();
        }
        for mode in ["bundled", "late"] {
            let output = std::process::Command::new(std::env::current_exe().unwrap())
                .args([
                    "--exact",
                    "runtime::tests::bundled_runtime_subprocess",
                    "--nocapture",
                ])
                .env("CARTO_RUNTIME_TEST_RESOURCES", &root)
                .env("CARTO_RUNTIME_TEST_MODE", mode)
                // An explicit bundle must win over ambient PROJ overrides.
                .env("PROJ_DATA", root.join("unavailable-proj-data"))
                .env("PROJ_LIB", root.join("unavailable-proj-lib"))
                .env("http_proxy", "http://127.0.0.1:9")
                .env("https_proxy", "http://127.0.0.1:9")
                .output()
                .unwrap();
            assert!(
                output.status.success(),
                "{mode}: {}\n{}",
                String::from_utf8_lossy(&output.stdout),
                String::from_utf8_lossy(&output.stderr)
            );
        }
    }

    #[test]
    fn bundled_runtime_subprocess() {
        let Some(root) = std::env::var_os("CARTO_RUNTIME_TEST_RESOURCES") else {
            return;
        };
        let root = PathBuf::from(root);
        if std::env::var("CARTO_RUNTIME_TEST_MODE").as_deref() == Ok("late") {
            begin_use();
            assert!(
                initialize_bundled_runtime(&root)
                    .unwrap_err()
                    .to_string()
                    .contains("before the first engine")
            );
            return;
        }
        initialize_bundled_runtime(&root).unwrap();
        initialize_bundled_runtime(&root).unwrap();
        assert_eq!(
            projection_search_paths().unwrap().unwrap(),
            vec![CString::new(root.join("proj").to_str().unwrap()).unwrap()]
        );
        let db = crate::Database::open_in_memory().unwrap();
        let point: String = db
            .conn()
            .query_row("SELECT ST_AsText(ST_Point(1, 2))", [], |r| r.get(0))
            .unwrap();
        assert_eq!(point, "POINT (1 2)");
        let cloned = db.try_clone().unwrap();
        assert_eq!(
            cloned
                .conn()
                .query_row("SELECT ST_X(ST_Point(3, 4))", [], |r| r.get::<_, f64>(0))
                .unwrap(),
            3.0
        );
        let config: (bool, bool, bool) = db.conn().query_row("SELECT current_setting('autoinstall_known_extensions'), current_setting('autoload_known_extensions'), current_setting('allow_unsigned_extensions')", [], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?))).unwrap();
        assert_eq!(config, (false, false, false));
        // Even an empty extension directory cannot redirect absolute LOAD to
        // a user cache or trigger INSTALL. The official signature is checked.
        let empty = tempfile::tempdir().unwrap();
        let conn = Connection::open_in_memory_with_flags(
            offline_config()
                .unwrap()
                .with("extension_directory", empty.path().to_str().unwrap())
                .unwrap(),
        )
        .unwrap();
        resources().unwrap().load_spatial(&conn).unwrap();
        assert_eq!(std::fs::read_dir(empty.path()).unwrap().count(), 0);
        let file = empty.path().join("runtime.duckdb");
        let persistent = crate::Database::open(&file).unwrap();
        let vector = empty.path().join("point.geojson");
        std::fs::write(&vector, r#"{"type":"FeatureCollection","features":[{"type":"Feature","properties":{},"geometry":{"type":"Point","coordinates":[8,47]}}]}"#).unwrap();
        assert_eq!(persistent.import_vector(&vector, "point").unwrap().rows, 1);
        // JSON and Parquet are statically linked in our DuckDB build. With
        // automatic extension loading disabled, both must still work without
        // an INSTALL request or a separately shipped extension file.
        let json: String = persistent
            .conn()
            .query_row("SELECT to_json(struct_pack(n := 1))", [], |r| r.get(0))
            .unwrap();
        assert_eq!(json, "{\"n\":1}");
        let parquet = empty.path().join("point.parquet");
        persistent
            .conn()
            .execute_batch(&format!(
                "COPY point TO {} (FORMAT PARQUET);",
                quote_literal(parquet.to_str().unwrap())
            ))
            .unwrap();
        assert_eq!(
            persistent
                .import_vector(&parquet, "parquet_point")
                .unwrap()
                .rows,
            1
        );
        let csv = empty.path().join("table.csv");
        std::fs::write(&csv, "code,value\nA,1\n").unwrap();
        assert_eq!(persistent.import_table(&csv, "csv_table").unwrap().rows, 1);
        let gpkg = empty.path().join("point.gpkg");
        {
            use gdal::vector::{Geometry, LayerAccess, LayerOptions, OGRwkbGeometryType};
            let driver = gdal::DriverManager::get_driver_by_name("GPKG").unwrap();
            let mut dataset = driver.create_vector_only(&gpkg).unwrap();
            let srs = gdal::spatial_ref::SpatialRef::from_epsg(4326).unwrap();
            let mut layer = dataset
                .create_layer(LayerOptions {
                    name: "points",
                    srs: Some(&srs),
                    ty: OGRwkbGeometryType::wkbPoint,
                    ..Default::default()
                })
                .unwrap();
            layer
                .create_feature(Geometry::from_wkt("POINT (8 47)").unwrap())
                .unwrap();
        }
        assert_eq!(
            persistent.import_vector(&gpkg, "gpkg_point").unwrap().rows,
            1
        );
        let transformed: String = persistent.conn().query_row("SELECT ST_AsText(ST_Transform(ST_Point(8, 47), 'EPSG:4326', 'EPSG:3857', always_xy := true))", [], |r| r.get(0)).unwrap();
        assert!(transformed.starts_with("POINT (890555."), "{transformed}");
        let raster = empty.path().join("gradient.tif");
        crate::raster::test_rasters::write_gradient(&raster);
        let reader = crate::RasterReader::open(&raster).unwrap();
        assert_eq!(reader.info().width, 256);
        assert_eq!(reader.info().height, 256);
        drop(persistent);
        assert_eq!(
            crate::Database::open(&file)
                .unwrap()
                .row_count("point")
                .unwrap(),
            1
        );
        assert!(!crate::crs_catalog::catalog().is_empty());
        assert_eq!(
            gdal::config::get_config_option("GDAL_DATA", "").unwrap(),
            root.join("gdal").to_str().unwrap()
        );
        let other = tempfile::tempdir().unwrap();
        assert!(
            initialize_bundled_runtime(other.path())
                .unwrap_err()
                .to_string()
                .contains("already initialized")
        );
    }

    #[test]
    fn missing_bundle_extension_does_not_fall_back_to_a_user_install() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().canonicalize().unwrap();
        fixture(&root);
        let resources = Resources::discover(root, "v1.5.6", "osx_arm64").unwrap();
        std::fs::remove_file(&resources.spatial).unwrap();
        let conn = Connection::open_in_memory_with_flags(offline_config().unwrap()).unwrap();
        let error = resources.load_spatial(&conn).unwrap_err().to_string();
        assert!(
            error.contains("bundled DuckDB spatial extension"),
            "{error}"
        );
    }
}
