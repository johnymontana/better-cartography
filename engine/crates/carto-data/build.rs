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
