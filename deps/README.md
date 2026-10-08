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
