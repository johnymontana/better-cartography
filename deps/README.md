# Native dependencies

Two paths, one manifest:

- **Development:** `brew install gdal proj geos pkg-config duckdb`. The Rust `gdal` crate finds
  GDAL through `gdal-config`; the `duckdb` crate builds DuckDB from source (`bundled`) and the
  spatial / httpfs extensions are installed on first use into `~/.duckdb`.
- **Packaging:** `./build-static.sh` builds static, relocatable GDAL/PROJ/GEOS with vcpkg using
  `vcpkg.json` and the `arm64-osx-release` triplet. Release builds of the engine link these so
  the app bundle has no Homebrew dependency. GEOS is LGPL-2.1: the release build links it as a
  dynamic library inside the app bundle (`Frameworks/libgeos.dylib`) to keep the obligations
  simple; the vcpkg static build is used for everything else. See ADR 0007.
- **DuckDB for packaging:** `fetch-duckdb.sh` (M0, to write) downloads the pinned `libduckdb`
  dylib and the matching `spatial`, `httpfs`, `parquet` and `json` extension files for
  `osx_arm64` so they can be signed and shipped inside the bundle, with
  `SET extension_directory` pointed at them at startup.
- **Little CMS 2 (ICC colour, #860):** the engine's ICC transforms use the `lcms2` crate (MIT)
  with its `static` feature, which compiles the Little CMS 2.19 C source bundled in `lcms2-sys`
  into the engine and never asks pkg-config, so Homebrew's `little-cms2` is not linked even when
  it is installed (`otool -L target/debug/carto` and the XCFramework show no `liblcms2`). Its MIT
  notice is the crate's `vendor/LICENSE`, recorded under `static` in
  `preview/native-dependencies.json` and collected with the carto-ffi dependency closure by
  `scripts/collect-preview-licenses.py`. No ICC profile is bundled: which third-party CMYK
  profiles (FOGRA, GRACoL, SWOP) may be redistributed is the owner's decision (D-1 on #68), so a
  document's CMYK profile is an ICC file the user adds to the package's assets.
