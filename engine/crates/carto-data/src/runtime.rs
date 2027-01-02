//! Explicit native resources for a packaged app. Configure once at startup,
//! before creating a session or using GDAL/DuckDB; never mutate the process
//! environment after Cocoa or Rust worker threads have started.
//!
//! # Where DuckDB's extensions come from
//!
//! Every project connection needs `spatial`; only the isolated test provider
//! connection asks for `httpfs`. A build gets them in one of three ways:
//!
//! 1. **Installed** (development and the CLI; no bundled runtime): `INSTALL
//!    spatial` into DuckDB's per-user cache when a database is opened, then
//!    `LOAD spatial` by name on every connection.
//! 2. **Bundled files** (a packaged Mac app with an ad-hoc signature, after
//!    [`initialize_bundled_runtime`]): the official signed extension files
//!    under `duckdb/<version>/<platform>/`, loaded by absolute path. Nothing
//!    is installed or downloaded.
//! 3. **Linked** ([`extensions_linked`]: every iOS build, the distributed Mac
//!    app built with `--cfg carto_duckdb_static`, or the
//!    `linked-duckdb-extensions` feature): the extensions are compiled into
//!    the DuckDB library the engine links. An iOS process cannot load an
//!    extension file, and a notarized Mac app refuses DuckDB's (#71, #72).
//!    In this mode the engine issues no `INSTALL`, no `LOAD`
//!    and looks for no extension file; automatic installation and loading are
//!    switched off on every connection. [`initialize_bundled_runtime`] still
//!    requires the GDAL data and `proj/proj.db`, but no `duckdb/` directory.
//!
//! Linked mode requires DuckDB to load spatial itself at database creation.
//! Every connection checks for spatial's functions. The Mac's bundled DuckDB
//! links json and parquet but lacks spatial, so it can exercise this refusal
//! on the host. The spatial probe compares the linked library with the Mac.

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
    extensions: Extensions,
}

/// Where a packaged app's DuckDB extensions come from (see the module docs).
#[derive(Debug)]
enum Extensions {
    /// The official signed extension files inside the bundle.
    Files {
        directory: PathBuf,
        spatial: PathBuf,
        /// Loaded only by [`crate::provider_connection`] (#340), never by a
        /// project, user or agent connection.
        httpfs: PathBuf,
    },
    /// Compiled into the DuckDB library; the bundle carries no extension file.
    Linked,
}

/// Whether this build's DuckDB has its extensions linked in (mode 3 of the
/// module docs) instead of installing or loading extension files. `build.rs`
/// sets `carto_duckdb_linked_extensions` for every iOS target and for the
/// `linked-duckdb-extensions` feature.
pub const fn extensions_linked() -> bool {
    cfg!(carto_duckdb_linked_extensions)
}

/// Whether this process gets `spatial` from DuckDB's per-user installation
/// cache (mode 1): no bundled runtime, and nothing linked in.
pub(crate) fn installs_extensions() -> bool {
    !extensions_linked() && resources().is_none()
}

/// The configuration of a connection that has no bundled runtime. Linked
/// extensions never need DuckDB's automatic installation or loading, which
/// would otherwise try to download a missing extension.
pub(crate) fn unbundled_config() -> Result<Config, DataError> {
    if extensions_linked() {
        offline_config()
    } else {
        Ok(Config::default())
    }
}

/// Check that `extension` is loaded in `conn`'s database, for a build whose
/// extensions are linked into DuckDB. Nothing is installed or loaded here:
/// the linked DuckDB library must have loaded it when the database instance
/// was created (see the module docs).
///
/// The evidence is a function only that extension registers. `duckdb_extensions()`
/// would also list the files in `~/.duckdb`, which a connection without file
/// access must not read: it failed on every Mac where DuckDB had been used.
pub(crate) fn require_linked_extension(
    conn: &Connection,
    extension: &str,
) -> Result<(), DataError> {
    let sql = match extension {
        // httpfs registers settings and no function.
        "httpfs" => "SELECT count(*) > 0 FROM duckdb_settings() WHERE name = 's3_region'",
        _ => "SELECT count(*) > 0 FROM duckdb_functions() WHERE lower(function_name) = ?",
    };
    let witness: &[&str] = match extension {
        "httpfs" => &[],
        "spatial" => &["st_isempty"],
        "json" => &["json_valid"],
        "parquet" => &["read_parquet"],
        other => {
            return Err(DataError::Other(format!(
                "no check is known for the linked DuckDB extension {other}"
            )));
        }
    };
    let loaded = conn
        .query_row(sql, duckdb::params_from_iter(witness), |r| r.get::<_, bool>(0))
        .map_err(|e| {
            DataError::Other(format!(
                "could not check whether DuckDB's {extension} extension is linked into this build: {e}"
            ))
        })?;
    if loaded {
        Ok(())
    } else {
        Err(DataError::Other(format!(
            "this build expects DuckDB's {extension} extension to be linked into the engine and \
             loaded when a database is created, but it is not loaded; the engine library was \
             built without it"
        )))
    }
}

#[derive(Default)]
struct Runtime {
    started: bool,
    resources: Option<Arc<Resources>>,
}

static RUNTIME: LazyLock<Mutex<Runtime>> = LazyLock::new(Mutex::default);

// Public PROJ C ABI, from the libproj this crate already links.
#[cfg(carto_duckdb_linked_extensions)]
unsafe extern "C" {
    fn proj_context_set_search_paths(
        context: *mut std::ffi::c_void,
        count: std::ffi::c_int,
        paths: *const *const c_char,
    );
}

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
    let resources = Resources::discover(root, &version, &platform, extensions_linked())?;
    // DuckDB performs its normal signature and version checks. Do not rewrite
    // or macOS-codesign the official extension's signed byte stream. With
    // linked extensions this only checks that spatial is already loaded.
    resources.load_spatial(&probe)?;
    resources.configure_gdal()?;
    state.resources = Some(Arc::new(resources));
    Ok(())
}

/// Apply to work connections, never to the transient bundled-runtime probe,
/// which must run before the host chooses the process profile (PD-06).
pub(crate) fn work_config(mut config: Config) -> Result<Config, DataError> {
    let profile = carto_terrain::process_resources();
    if let Some(bytes) = profile.duckdb_memory_bytes {
        config = config.max_memory(&format!("{bytes}B"))?;
    }
    if let Some(threads) = profile.duckdb_threads {
        config = config.threads(threads.into())?;
    }
    if let Some(root) = &profile.temp_root {
        // DuckDB owns and cleans its spill directory. Independent databases
        // must never share it or use the host's scratch root directly.
        use std::sync::atomic::{AtomicU64, Ordering};
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let id = NEXT.fetch_add(1, Ordering::Relaxed);
        let spill = Path::new(root).join(format!("duckdb-{}-{id}", std::process::id()));
        config = config.with("temp_directory", path_text(&spill)?)?;
    }
    Ok(config)
}

pub(crate) fn offline_config() -> Result<Config, DataError> {
    Ok(Config::default()
        .enable_autoload_extension(false)?
        .with("allow_unsigned_extensions", "false")?)
}

impl Resources {
    /// `linked` is [`extensions_linked`]: such a bundle needs the GDAL and
    /// PROJ data but carries no `duckdb/` directory, and none is looked for.
    fn discover(
        root: PathBuf,
        version: &str,
        platform: &str,
        linked: bool,
    ) -> Result<Self, DataError> {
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
        if linked {
            return Ok(Self {
                root,
                gdal,
                proj,
                extensions: Extensions::Linked,
            });
        }
        let directory = required(&root, Path::new("duckdb"), true)?;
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
            extensions: Extensions::Files {
                directory,
                spatial,
                httpfs,
            },
        })
    }

    pub(crate) fn config(&self) -> Result<Config, DataError> {
        match &self.extensions {
            Extensions::Files { directory, .. } => {
                Ok(offline_config()?.with("extension_directory", path_text(directory)?)?)
            }
            Extensions::Linked => offline_config(),
        }
    }

    pub(crate) fn load_spatial(&self, conn: &Connection) -> Result<(), DataError> {
        let spatial = match &self.extensions {
            Extensions::Files { spatial, .. } => spatial,
            Extensions::Linked => return require_linked_extension(conn, "spatial"),
        };
        // Absolute LOAD deliberately bypasses ~/.duckdb and any user cache.
        conn.execute_batch(&format!("LOAD {};", quote_literal(path_text(spatial)?)))
            .map_err(|e| DataError::Other(format!("could not load bundled DuckDB spatial extension {}: {e}. Reinstall the complete app bundle", spatial.display())))?;
        Ok(())
    }

    /// Load the bundled signed `httpfs` into `conn`, by absolute path like
    /// spatial. Only an isolated provider connection calls this (#340).
    pub(crate) fn load_httpfs(&self, conn: &Connection) -> Result<(), DataError> {
        let httpfs = match &self.extensions {
            Extensions::Files { httpfs, .. } => httpfs,
            Extensions::Linked => return require_linked_extension(conn, "httpfs"),
        };
        conn.execute_batch(&format!("LOAD {};", quote_literal(path_text(httpfs)?)))
            .map_err(|e| DataError::Other(format!("could not load bundled DuckDB httpfs extension {}: {e}. Reinstall the complete app bundle", httpfs.display())))?;
        Ok(())
    }

    /// The bundled spatial and httpfs extension files.
    #[cfg(test)]
    fn extension_files(&self) -> (&Path, &Path) {
        match &self.extensions {
            Extensions::Files {
                spatial, httpfs, ..
            } => (spatial, httpfs),
            Extensions::Linked => panic!("this bundle has no extension files"),
        }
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
        #[cfg(carto_duckdb_linked_extensions)]
        {
            // GDAL's setting only reaches its own contexts. If the spatial
            // extension shares this PROJ, its contexts copy the default,
            // so configure that too before native work starts.
            let path = CString::new(path_text(&self.proj)?)
                .map_err(|_| DataError::Other("bundled PROJ path contains NUL".into()))?;
            let pointers = [path.as_ptr()];
            // SAFETY: a null context is PROJ's default context; PROJ copies the
            // one NUL-terminated path before returning.
            unsafe { proj_context_set_search_paths(std::ptr::null_mut(), 1, pointers.as_ptr()) };
        }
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
        let resources = Resources::discover(root.clone(), "v1.5.6", "osx_arm64", false).unwrap();
        assert_eq!(
            resources.extension_files().0,
            root.join("duckdb/v1.5.6/osx_arm64/spatial.duckdb_extension")
        );
        assert_eq!(
            resources.extension_files().1,
            root.join("duckdb/v1.5.6/osx_arm64/httpfs.duckdb_extension")
        );
        assert!(
            Resources::discover(root.clone(), "v1.5.7", "osx_arm64", false)
                .unwrap_err()
                .to_string()
                .contains("v1.5.7")
        );
        // httpfs sits beside spatial; a bundle without it does not start.
        let httpfs = root.join("duckdb/v1.5.6/osx_arm64/httpfs.duckdb_extension");
        std::fs::remove_file(&httpfs).unwrap();
        assert!(
            Resources::discover(root.clone(), "v1.5.6", "osx_arm64", false)
                .unwrap_err()
                .to_string()
                .contains("httpfs.duckdb_extension")
        );
        std::fs::write(&httpfs, []).unwrap();
        std::fs::remove_file(root.join("proj/proj.db")).unwrap();
        assert!(
            Resources::discover(root, "v1.5.6", "osx_arm64", false)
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
        let error = Resources::discover(root, "v1.5.6", "osx_arm64", false)
            .unwrap_err()
            .to_string();
        assert!(error.contains("inside the app bundle"), "{error}");
    }

    /// The bundle of a build with linked extensions (iOS): GDAL and PROJ data
    /// only, no `duckdb/` directory.
    fn linked_fixture(root: &Path) {
        for file in ["gdal/gdalvrt.xsd", "proj/proj.db"] {
            let path = root.join(file);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, []).unwrap();
        }
    }

    #[test]
    fn a_bundle_for_linked_extensions_needs_gdal_and_proj_data_but_no_extension_files() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().canonicalize().unwrap();
        linked_fixture(&root);
        let resources = Resources::discover(root.clone(), "v1.5.6", "osx_arm64", true).unwrap();
        assert!(matches!(resources.extensions, Extensions::Linked));
        assert_eq!(resources.gdal, root.join("gdal"));
        assert_eq!(resources.proj, root.join("proj"));
        // The same directory is not a bundle for a build that loads files.
        let error = Resources::discover(root.clone(), "v1.5.6", "osx_arm64", false)
            .unwrap_err()
            .to_string();
        assert!(error.contains("duckdb"), "{error}");
        // No extension directory is configured, and nothing can be installed
        // or loaded automatically.
        let conn = Connection::open_in_memory_with_flags(resources.config().unwrap()).unwrap();
        let config: (bool, bool, bool) = conn
            .query_row(
                "SELECT current_setting('autoinstall_known_extensions'), \
                 current_setting('autoload_known_extensions'), \
                 current_setting('allow_unsigned_extensions')",
                [],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .unwrap();
        assert_eq!(config, (false, false, false));
        // The data files are still required.
        for file in ["gdal/gdalvrt.xsd", "proj/proj.db"] {
            std::fs::remove_file(root.join(file)).unwrap();
            let error = Resources::discover(root.clone(), "v1.5.6", "osx_arm64", true)
                .unwrap_err()
                .to_string();
            assert!(error.contains(file), "{error}");
            std::fs::write(root.join(file), []).unwrap();
        }
    }

    #[test]
    fn linked_extensions_are_checked_and_never_installed_or_loaded() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().canonicalize().unwrap();
        linked_fixture(&root);
        let resources = Resources::discover(root, "v1.5.6", "osx_arm64", true).unwrap();
        let extensions = tempfile::tempdir().unwrap();
        let conn = Connection::open_in_memory_with_flags(
            resources
                .config()
                .unwrap()
                .with("extension_directory", extensions.path().to_str().unwrap())
                .unwrap(),
        )
        .unwrap();
        // DuckDB loads what is compiled into it when the database is created:
        // this library links parquet and json, which is what an iOS library
        // must do for spatial too.
        require_linked_extension(&conn, "parquet").unwrap();
        require_linked_extension(&conn, "json").unwrap();
        // A development DuckDB does not link spatial or httpfs. The linked
        // mode says so; it does not install or load a copy from a cache.
        let spatial_linked = cfg!(any(target_os = "ios", carto_duckdb_static));
        if spatial_linked {
            resources.load_spatial(&conn).unwrap();
            resources.load_httpfs(&conn).unwrap_err();
        } else {
            for (name, error) in [
                ("spatial", resources.load_spatial(&conn).unwrap_err()),
                ("httpfs", resources.load_httpfs(&conn).unwrap_err()),
            ] {
                let error = error.to_string();
                assert!(
                    error.contains(name) && error.contains("linked into the engine"),
                    "{error}"
                );
            }
            assert!(
                conn.query_row("SELECT ST_Point(1, 2)", [], |_| Ok(()))
                    .is_err()
            );
        }
        if extensions_linked() && !spatial_linked {
            // The host feature must also gate the real unbundled open path.
            let Err(error) = crate::Database::open_in_memory() else {
                panic!("development DuckDB unexpectedly opened without linked spatial");
            };
            assert!(error.to_string().contains("spatial extension to be linked"));
        }
        assert_eq!(std::fs::read_dir(extensions.path()).unwrap().count(), 0);
    }

    #[test]
    fn the_linked_extension_check_reads_no_extension_directory() {
        // As on a Mac where DuckDB itself has installed an extension.
        let extensions = tempfile::tempdir().unwrap();
        let conn = Connection::open_in_memory_with_flags(
            offline_config()
                .unwrap()
                .with("extension_directory", extensions.path().to_str().unwrap())
                .unwrap(),
        )
        .unwrap();
        let (version, platform): (String, String) = conn
            .query_row(
                "SELECT version(), (SELECT platform FROM pragma_platform())",
                [],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .unwrap();
        std::fs::create_dir_all(extensions.path().join(version).join(platform)).unwrap();
        conn.execute_batch("SET disabled_filesystems = 'LocalFileSystem'")
            .unwrap();
        require_linked_extension(&conn, "json").unwrap();
        require_linked_extension(&conn, "parquet").unwrap();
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
        let resources = Resources::discover(root, "v1.5.6", "osx_arm64", false).unwrap();
        std::fs::remove_file(resources.extension_files().0).unwrap();
        let conn = Connection::open_in_memory_with_flags(offline_config().unwrap()).unwrap();
        // A DuckDB with spatial linked in (iOS) has loaded it by now and
        // answers `LOAD` of any spatial file, present or not, as already done:
        // there is no file whose absence it could notice, and nothing it
        // could install. Such a build never uses the bundled-files mode
        // (`extensions_linked`), which is what this test is about.
        if require_linked_extension(&conn, "spatial").is_ok() {
            return;
        }
        let error = resources.load_spatial(&conn).unwrap_err().to_string();
        assert!(
            error.contains("bundled DuckDB spatial extension"),
            "{error}"
        );
    }
}
