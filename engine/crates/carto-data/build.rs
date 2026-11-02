fn main() {
    // Terrain pins horizontal PROJ operations directly. Follow pkg-config's
    // selected prefix, including the relocated preview dependency build.
    println!("cargo:rerun-if-env-changed=GDAL_STATIC");
    let mut config = pkg_config::Config::new();
    // The release prefix contains static GDAL and PROJ together. pkg-config
    // supplies PROJ's private dependencies when that build mode is selected.
    if std::env::var_os("GDAL_STATIC").is_some() {
        config.statik(true);
    }
    config
        .atleast_version("9.2") // ONLY_BEST requires PROJ 9.2.
        .probe("proj")
        .expect("PROJ development metadata is required (brew install proj, or set PKG_CONFIG_PATH to the bundled native prefix)");

    let gdal = pkg_config::Config::new()
        .cargo_metadata(false)
        .probe("gdal")
        .expect("GDAL development metadata is required for terrain HTTP transport");
    let mut curl = pkg_config::Config::new();
    if std::env::var_os("GDAL_STATIC").is_some() {
        curl.statik(true);
    }
    let curl = curl
        .atleast_version("7.85")
        .probe("libcurl")
        .expect("libcurl development metadata is required for cancellable terrain HTTP");
    let mut tiff = pkg_config::Config::new();
    if std::env::var_os("GDAL_STATIC").is_some() {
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
    println!("cargo:rerun-if-changed=src/intake/offline.c");
    cc::Build::new()
        .file("src/intake/offline.c")
        .file("src/terrain/http_shim.c")
        .file("src/terrain/projection_grid.c")
        .includes(gdal.include_paths)
        .includes(curl.include_paths)
        .includes(tiff.include_paths)
        .warnings_into_errors(true)
        .compile("carto_terrain_http");
}
