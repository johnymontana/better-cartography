use std::env;

fn main() {
    // Terrain pins horizontal PROJ operations directly. Follow pkg-config's
    // selected prefix, including the relocated preview dependency build.
    println!("cargo:rerun-if-env-changed=GDAL_STATIC");
    println!("cargo:rustc-check-cfg=cfg(carto_no_http_transport)");
    println!("cargo:rustc-check-cfg=cfg(carto_duckdb_linked_extensions)");
    println!("cargo:rustc-check-cfg=cfg(carto_duckdb_static)");
    let target_os = env::var("CARGO_CFG_TARGET_OS").unwrap_or_default();
    let ios = target_os == "ios";
    let statik = ios || env::var_os("GDAL_STATIC").is_some();
    // iOS has no libcurl. Refuse HTTP requests until the host registers a
    // transport. The environment switch exercises the refusal on the Mac.
    println!("cargo:rerun-if-env-changed=CARTO_NO_HTTP_TRANSPORT");
    let http_transport = !ios && env::var_os("CARTO_NO_HTTP_TRANSPORT").is_none();
    if !http_transport {
        println!("cargo:rustc-cfg=carto_no_http_transport");
    }

    // DuckDB's spatial extension cannot be installed or loaded from a file on
    // iOS; there it is linked into the DuckDB library (src/runtime.rs, "Where
    // DuckDB's extensions come from"). The feature selects the same mode for
    // another target whose DuckDB is built that way. The distributed Mac app
    // is built with `--cfg carto_duckdb_static` (Cargo.toml), which implies it.
    let static_duckdb = env::var_os("CARGO_CFG_CARTO_DUCKDB_STATIC").is_some();
    if ios || static_duckdb || env::var_os("CARGO_FEATURE_LINKED_DUCKDB_EXTENSIONS").is_some() {
        println!("cargo:rustc-cfg=carto_duckdb_linked_extensions");
    }
    if ios && !ios_native_dependencies() {
        return;
    }
    if static_duckdb && !ios {
        mac_static_duckdb();
    }

    let mut config = pkg_config::Config::new();
    if statik {
        config.statik(true);
    }
    config
        .atleast_version("9.2") // ONLY_BEST requires PROJ 9.2.
        .probe("proj")
        .expect("PROJ development metadata is required (brew install proj, or set PKG_CONFIG_PATH to the bundled native prefix)");

    let gdal = pkg_config::Config::new()
        .cargo_metadata(false)
        .probe("gdal")
        .expect("GDAL development metadata is required for terrain projection grids");
    let curl = http_transport.then(|| {
        let mut curl = pkg_config::Config::new();
        if statik {
            curl.statik(true);
        }
        curl.atleast_version("7.85")
            .probe("libcurl")
            .expect("libcurl development metadata is required for cancellable terrain HTTP")
    });
    let mut tiff = pkg_config::Config::new();
    if statik {
        tiff.statik(true);
    }
    let tiff = tiff
        // The cumulative allocator cap used by projection_grid.c was not in
        // 4.6.0; require the first stable release series that includes it.
        .atleast_version("4.7")
        .probe("libtiff-4")
        .expect("libtiff development metadata is required to bound projection grid caches");
    println!("cargo:rerun-if-changed=src/terrain/http_shim.c");
    println!("cargo:rerun-if-changed=src/terrain/projection_grid.c");
    let mut build = cc::Build::new();
    if http_transport {
        build.file("src/terrain/http_shim.c");
    }
    build
        .file("src/terrain/projection_grid.c")
        .includes(gdal.include_paths)
        .includes(curl.map(|curl| curl.include_paths).unwrap_or_default())
        .includes(tiff.include_paths)
        .warnings_into_errors(true)
        .compile("carto_terrain_http");
}

/// What the static DuckDB with spatial calls and libduckdb-sys does not name:
/// the C++ runtime, GEOS from the same native prefix as GDAL, and macOS's own
/// SQLite, Expat and zlib (deps/duckdb/build-macos.sh).
fn mac_static_duckdb() {
    for name in ["DUCKDB_LIB_DIR", "DUCKDB_STATIC"] {
        println!("cargo:rerun-if-env-changed={name}");
    }
    let directory = env::var_os("DUCKDB_LIB_DIR").unwrap_or_default();
    assert!(
        env::var("DUCKDB_STATIC").as_deref() == Ok("1")
            && std::path::Path::new(&directory)
                .join("libduckdb_static.a")
                .is_file(),
        "carto-data: --cfg carto_duckdb_static needs the variables printed by deps/duckdb/build-macos.sh env"
    );
    for library in ["c++", "gdal", "geos_c", "geos", "sqlite3", "expat", "z"] {
        println!("cargo:rustc-link-lib={library}");
    }
}

/// The two cross-target checks use host GDAL metadata. A real build must
/// never produce a staticlib from that metadata: libduckdb-sys would silently
/// request a dynamic DuckDB, leaving missing symbols for the app to discover.
fn ios_native_dependencies() -> bool {
    for name in [
        "DUCKDB_LIB_DIR",
        "DUCKDB_STATIC",
        "GDAL_VERSION",
        "PKG_CONFIG_ALLOW_CROSS",
    ] {
        println!("cargo:rerun-if-env-changed={name}");
    }
    let target = env::var("TARGET").expect("Cargo sets TARGET");
    let Some(directory) = env::var_os("DUCKDB_LIB_DIR") else {
        if env::var_os("GDAL_VERSION").is_some_and(|version| !version.is_empty())
            && env::var("PKG_CONFIG_ALLOW_CROSS").as_deref() == Ok("1")
        {
            println!(
                "cargo:warning=carto-data: {target} type-check only. Set DUCKDB_LIB_DIR and DUCKDB_STATIC=1 with an iOS native prefix to build."
            );
            // cargo check emits only metadata. rustc must bundle this native
            // archive when writing an rlib, so a build without it fails.
            println!("cargo:rustc-link-lib=static=duckdb_static");
            return false;
        }
        panic!(
            "carto-data: set DUCKDB_LIB_DIR to the static DuckDB with linked spatial for {target}"
        );
    };
    let library = std::path::Path::new(&directory).join("libduckdb_static.a");
    println!("cargo:rerun-if-changed={}", library.display());
    assert!(
        library.is_file(),
        "carto-data: missing {}",
        library.display()
    );
    assert!(
        env::var("DUCKDB_STATIC").as_deref() == Ok("1"),
        "carto-data: DUCKDB_STATIC must be 1 for {target}"
    );
    // Replace pkg-config's default macOS search path for cross builds.
    let target_u = target.replace('-', "_");
    let mut configured = false;
    for name in [
        format!("PKG_CONFIG_LIBDIR_{target}"),
        format!("PKG_CONFIG_LIBDIR_{target_u}"),
        "TARGET_PKG_CONFIG_LIBDIR".into(),
        "PKG_CONFIG_LIBDIR".into(),
    ] {
        println!("cargo:rerun-if-env-changed={name}");
        configured |= env::var_os(name).is_some_and(|dir| !dir.is_empty());
    }
    assert!(
        configured,
        "carto-data: set PKG_CONFIG_LIBDIR_{target_u} to the target prefix's lib/pkgconfig"
    );
    // libduckdb-sys names no C++ runtime when linking a prebuilt library.
    println!("cargo:rustc-link-lib=c++");
    true
}
