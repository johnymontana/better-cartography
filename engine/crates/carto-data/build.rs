use std::env;

fn main() {
    // Terrain pins horizontal PROJ operations directly. Follow pkg-config's
    // selected prefix, including the relocated preview dependency build.
    println!("cargo:rerun-if-env-changed=GDAL_STATIC");
    println!("cargo:rustc-check-cfg=cfg(carto_no_http_transport)");
    println!("cargo:rustc-check-cfg=cfg(carto_duckdb_linked_extensions)");
    let target_os = env::var("CARGO_CFG_TARGET_OS").unwrap_or_default();
    let ios = target_os == "ios";
    // An iOS build (device or simulator) has no dynamic libraries to find:
    // GDAL, PROJ and libtiff come as static archives from a cross-compiled
    // prefix, whatever GDAL_STATIC says. The release prefix for the Mac also
    // contains static GDAL and PROJ together. pkg-config supplies each
    // library's private dependencies when that build mode is selected, and
    // the `pkg-config` crate links what it finds as `lib<name>.a` in the
    // prefix statically and leaves the rest (the SDK's libz, libsqlite3,
    // libc++ and frameworks) to the final link.
    let statik = ios || env::var_os("GDAL_STATIC").is_some();
    cross_pkg_config_check(ios);
    // SPIKE(ios): the iOS SDK ships no libcurl, so an iOS build neither probes
    // for it nor compiles the libcurl shim. `src/http.rs` and
    // `src/terrain/http.rs` define the shim's two entry points in Rust instead
    // and every request reports that the network transport is not available
    // in this build. Production needs a real transport behind the same two
    // functions: either a callback into a host URLSession client, or a static
    // libcurl with a TLS backend in the iOS prefix (then drop this gate and
    // the cfg below). CARTO_NO_HTTP_TRANSPORT selects the same mode on any
    // target, so the refusal can be tested on the host.
    println!("cargo:rerun-if-env-changed=CARTO_NO_HTTP_TRANSPORT");
    let http_transport = !ios && env::var_os("CARTO_NO_HTTP_TRANSPORT").is_none();
    if !http_transport {
        println!("cargo:rustc-cfg=carto_no_http_transport");
    }

    // DuckDB's spatial extension cannot be installed or loaded from a file on
    // iOS; there it is linked into the DuckDB library (src/runtime.rs, "Where
    // DuckDB's extensions come from"). The feature selects the same mode for
    // another target whose DuckDB is built that way.
    if ios || env::var_os("CARGO_FEATURE_LINKED_DUCKDB_EXTENSIONS").is_some() {
        println!("cargo:rustc-cfg=carto_duckdb_linked_extensions");
    }
    if ios {
        linked_duckdb_check();
    }

    let mut config = pkg_config::Config::new();
    if statik {
        config.statik(true);
    }
    config
        .atleast_version("9.2") // ONLY_BEST requires PROJ 9.2.
        .probe("proj")
        .expect("PROJ development metadata is required (brew install proj, or set PKG_CONFIG_PATH to the bundled native prefix; for iOS run scripts/build-engine-ios.sh, which points pkg-config at deps/ios/out/prefix/<sdk>-<arch>)");

    let gdal = pkg_config::Config::new()
        .cargo_metadata(false)
        .probe("gdal")
        .expect("GDAL development metadata is required for terrain HTTP transport");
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

/// On iOS the `duckdb` dependency has no `bundled` feature (Cargo.toml), so
/// libduckdb-sys links whatever `DUCKDB_LIB_DIR` and `DUCKDB_STATIC` name and
/// compiles nothing. The library must be the static DuckDB that
/// `deps/ios/build-duckdb.sh` builds for the target: one `libduckdb_static.a`
/// holding DuckDB, its generated extension loader and the core_functions,
/// json, parquet and spatial extensions.
///
/// Without those variables libduckdb-sys asks for a dynamic `libduckdb`. A
/// test binary then fails at the link with "library not found", but the
/// `staticlib` the app links (`libcarto_ffi.a`) is written without any DuckDB
/// in it and only the app's link fails, with thousands of undefined symbols.
/// So refuse here, by name.
///
/// rustc copies a static library into the rlib of the crate whose build script
/// names it, and libduckdb-sys's script reruns only when one of its variables
/// changes. `deps/ios/build-duckdb.sh` therefore puts the library in a
/// directory named after its content: a rebuilt DuckDB is a new
/// `DUCKDB_LIB_DIR`. Replacing the file in place would keep linking the old
/// copy, and nothing in this script could notice.
///
/// The extension's own dependencies are GDAL, PROJ, GEOS, expat and zlib.
/// They are the same archives the engine links: gdal-sys emits GDAL's static
/// pkg-config closure (which names GEOS) and this script emits PROJ's. Apple's
/// linker resolves archives in any order, so no ordering is needed here.
fn linked_duckdb_check() {
    for name in ["DUCKDB_LIB_DIR", "DUCKDB_STATIC"] {
        println!("cargo:rerun-if-env-changed={name}");
    }
    let target = env::var("TARGET").unwrap_or_default();
    let sdk = if target.ends_with("-sim") {
        "iphonesimulator"
    } else {
        "iphoneos"
    };
    let how = format!(
        "Build it with `deps/ios/build-duckdb.sh {sdk}` and use scripts/build-engine-ios.sh, or \
         set what `deps/ios/build-duckdb.sh {sdk} env` prints."
    );
    let Some(directory) = env::var_os("DUCKDB_LIB_DIR") else {
        panic!(
            "carto-data: DUCKDB_LIB_DIR is not set for {target}. An iOS build links a static \
             DuckDB that has the spatial extension compiled in. {how}"
        );
    };
    let library = std::path::Path::new(&directory).join("libduckdb_static.a");
    assert!(
        library.is_file(),
        "carto-data: {} does not exist. {how}",
        library.display()
    );
    assert!(
        env::var("DUCKDB_STATIC").is_ok_and(|value| value != "0"),
        "carto-data: DUCKDB_STATIC must be 1 for {target}: libduckdb-sys otherwise links a \
         dynamic libduckdb, which an iOS build does not have. {how}"
    );
    // DuckDB is C++, and libduckdb-sys names no C++ runtime when it links a
    // prebuilt library.
    println!("cargo:rustc-link-lib=c++");
}

/// The `pkg-config` crate refuses to run for a cross build unless it is told
/// the search path belongs to the target. It reads, most specific first,
/// `<VAR>_<target>`, `<VAR>_<target with underscores>`, `TARGET_<VAR>` and
/// `<VAR>` for `PKG_CONFIG_ALLOW_CROSS`, `PKG_CONFIG_LIBDIR`,
/// `PKG_CONFIG_PATH` and `PKG_CONFIG_SYSROOT_DIR`. For iOS the right setting
/// is `PKG_CONFIG_ALLOW_CROSS_<target>=1` with
/// `PKG_CONFIG_LIBDIR_<target>=<prefix>/lib/pkgconfig`: LIBDIR replaces
/// pkg-config's default search path, so a Homebrew `.pc` file for macOS can
/// never be picked up, and the prefix's `.pc` files carry absolute paths, so
/// no `PKG_CONFIG_SYSROOT_DIR` is wanted (it would be prepended to them).
/// `scripts/build-engine-ios.sh` sets exactly this.
fn cross_pkg_config_check(ios: bool) {
    if !ios {
        return;
    }
    let target = env::var("TARGET").unwrap_or_default();
    let target_u = target.replace('-', "_");
    let mut names = Vec::new();
    for base in ["PKG_CONFIG_LIBDIR", "PKG_CONFIG_SYSROOT_DIR", "PKG_CONFIG"] {
        names.extend([
            format!("{base}_{target}"),
            format!("{base}_{target_u}"),
            format!("TARGET_{base}"),
            base.to_string(),
        ]);
    }
    for name in &names {
        println!("cargo:rerun-if-env-changed={name}");
    }
    if names.iter().all(|name| env::var_os(name).is_none()) {
        println!(
            "cargo:warning=carto-data: no PKG_CONFIG_LIBDIR is set for {target}; pkg-config will \
             read this Mac's own .pc files, which is enough to type-check but cannot link for \
             iOS. Use scripts/build-engine-ios.sh or set PKG_CONFIG_LIBDIR_{target_u} to the iOS \
             prefix's lib/pkgconfig."
        );
    }
}
