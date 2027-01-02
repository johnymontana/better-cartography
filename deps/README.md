# Native dependencies

Development uses Homebrew. Distribution builds everything from pinned sources.

- **Development:** `brew install gdal proj geos pkg-config duckdb`. The Rust `gdal` crate finds
  GDAL through `gdal-config`; the `duckdb` crate builds DuckDB from source (`bundled`) and the
  spatial / httpfs extensions are installed on first use into `~/.duckdb`.
- **The distributed Mac app:** `native/build.sh macosx` builds GDAL, PROJ, GEOS and their codecs as
  shared libraries from the sources pinned in `native/manifest.json`, the same pins as the iOS
  build. GEOS is LGPL-2.1 and stays a separate library in the app bundle (ADR 0007).
- **DuckDB for the distributed Mac app:** `duckdb/build-macos.sh` builds a static DuckDB with
  `core_functions`, `json`, `parquet` and `spatial` compiled in, against those libraries.
  `RUSTFLAGS="--cfg carto_duckdb_static"` makes the engine link it. Apple's notarization cannot
  accept DuckDB's official extension files. See [docs/releasing.md](../docs/releasing.md).
- **Little CMS 2 (ICC colour, #860):** the engine's ICC transforms use the `lcms2` crate (MIT)
  with its `static` feature, which compiles the Little CMS 2.19 C source bundled in `lcms2-sys`
  into the engine and never asks pkg-config, so Homebrew's `little-cms2` is not linked even when
  it is installed (`otool -L target/debug/carto` and the XCFramework show no `liblcms2`). Its MIT
  notice is the crate's `vendor/LICENSE`, collected with the carto-ffi dependency closure by
  `scripts/collect-preview-licenses.py`. No ICC profile is bundled: which third-party CMYK
  profiles (FOGRA, GRACoL, SWOP) may be redistributed is the owner's decision (D-1 on #68), so a
  document's CMYK profile is an ICC file the user adds to the package's assets.

`build-static.sh`, `vcpkg.json` and `triplets/` are an earlier static build. No release uses them.
