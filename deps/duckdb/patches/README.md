# Patches to duckdb-spatial

`deps/duckdb/build-macos.sh` applies these, in name order, to an export of
[duckdb-spatial](https://github.com/duckdb/duckdb-spatial) at
`04270fe7bb4eb412765cce8afde0276a9d81d3ba`, the revision DuckDB v1.5.6 pins.
The patched tree is compiled into the static DuckDB of the distributed Mac app.
Development builds and the CLI load the official signed extension file instead.
The first three were written for the iOS engine, which needs the same library.

The official extension is self-contained: vcpkg gives it private copies of GDAL
3.8.5, PROJ 9.1.1 and GEOS, and it embeds a `proj.db`. Linked into the app there
is one GDAL, one PROJ and one GEOS in the process, built from
`deps/native/manifest.json`.

| Patch | What it does |
|-------|--------------|
| `0001-gdal-3.13-virtual-file-interfaces.patch` | Implements GDAL 3.13's virtual file interfaces. Guarded by `GDAL_VERSION_NUM`; 3.8.5 still builds. Versions in between are not handled. |
| `0002-platform-sqlite-and-optional-embedded-proj-db.patch` | Falls back from vcpkg's `unofficial-sqlite3` to CMake's `FindSQLite3`, and adds `SPATIAL_EMBED_PROJ_DB` (default `ON`, upstream behaviour). This build passes `OFF`. |
| `0003-report-version-when-linked-statically.patch` | `duckdb_extensions()` reports the extension's revision instead of an empty version. |
| `0004-register-drivers-through-a-shared-gdal.patch` | Registers drivers with the public `GDALAllRegister()`. The function upstream calls is not exported by a shared GDAL. |

With `SPATIAL_EMBED_PROJ_DB=OFF` the extension never changes PROJ's default
context. `ST_Transform` uses the app's PROJ 9.8.1 and the `proj.db` in the app
bundle, which `initialize_bundled_runtime` configures
(`engine/crates/carto-data/src/runtime.rs`). Results can differ from the official
extension's PROJ 9.1.1 in the last digits, and where PROJ changed between the two.
