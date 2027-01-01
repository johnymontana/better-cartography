# Patches to duckdb-spatial for the iOS build

`deps/ios/build-duckdb.sh` applies these, in name order, to an export of
[duckdb-spatial](https://github.com/duckdb/duckdb-spatial) at
`04270fe7bb4eb412765cce8afde0276a9d81d3ba`, the revision DuckDB v1.5.6 pins.
The patched tree is compiled into the static DuckDB the engine links on iOS.
The Mac build is not affected: it loads the official signed extension file.

The official extension is self-contained. vcpkg builds it private copies of
GDAL 3.8.5, PROJ 9.1.1 and GEOS, and it embeds a `proj.db`. Linked statically
into the app there is one GDAL, one PROJ and one GEOS in the process image:
the engine's, from `deps/ios/build-native.sh` (GDAL 3.13.1, PROJ 9.9.0, GEOS
3.14.1 at the time of writing).

| Patch | What it does |
|-------|--------------|
| `0001-gdal-3.13-virtual-file-interfaces.patch` | Implements GDAL 3.13's `VSIVirtualHandle` and `VSIFilesystemHandler` (byte-count `Read`/`Write`, `ClearErr`/`Error`, `Open` returning `VSIVirtualHandleUniquePtr`, const `IsLocal`, `Rename` with a progress callback) and registers the handler through `std::shared_ptr`. Guarded by `GDAL_VERSION_NUM`; 3.8.5 still builds. Versions between 3.8.5 and 3.13 are not handled. |
| `0002-platform-sqlite-and-optional-embedded-proj-db.patch` | Falls back from vcpkg's `unofficial-sqlite3` to CMake's `FindSQLite3`. Adds `SPATIAL_EMBED_PROJ_DB` (default `ON`, upstream behaviour); the iOS build passes `OFF`. |
| `0003-report-version-when-linked-statically.patch` | `duckdb_extensions()` reports the extension's revision instead of an empty version. |

## What changes in behaviour with `SPATIAL_EMBED_PROJ_DB=OFF`

Upstream compiles a 9.1.1 `proj.db` into the extension, exposes it through an
in-memory SQLite VFS, and points PROJ's **default context** at it when the
extension loads. With a shared PROJ that would redirect the engine's own PROJ
use to a database of the wrong version. With the option off:

- `proj_db.c` and `memvfs.c` are not compiled (the embedded database is
  8.3 MB) and the extension never touches PROJ's default context.
- The extension's contexts come from `proj_context_create`, so they use the
  application's PROJ configuration: the default context's search path, else
  `PROJ_DATA`, else PROJ's compiled-in default. The engine sets the default
  context's search path in `initialize_bundled_runtime`
  (`engine/crates/carto-data/src/runtime.rs`).
- `ST_Transform` runs the engine's PROJ (9.9.0) with the engine's `proj.db`,
  not a private 9.1.1. Without any PROJ configuration it fails with "Could
  not create projection", as the engine's own reprojection does.
- In the simulator, eight transforms of one point gave bit-identical results
  through `ST_Transform` and through the engine's GDAL. Against the Mac's
  extension file (PROJ 9.1.1) seven were bit-identical and one (EPSG:5070,
  Albers) differed by 7e-10 m and 4e-9 m
  (`engine/crates/carto-data/examples/spatial_probe.rs`).

## What sharing GDAL changes, patch or no patch

- `ST_Read`, `ST_Drivers` and `COPY ... (FORMAT GDAL)` see the drivers of the
  prefix's GDAL (12 vector drivers in the spike's build, 54 in the official
  extension).
- When the extension loads it calls `CPLSetErrorHandler` with a handler that
  ignores ordinary errors (GDAL still records them for `CPLGetLastErrorMsg`)
  and throws on `CE_Fatal`. That handler is process-wide, so it is also the
  default for the engine's own GDAL calls, which until then used GDAL's
  default handler that prints to stderr. Handlers pushed with
  `CPLPushErrorHandler`, as the engine does around its GDAL work, still take
  precedence on their thread.
- The extension registers one `/vsiduckdb-<uuid>/` file system handler per
  connection in the shared GDAL.
- Readers behave as GDAL 3.13.1 does, not 3.8.5. Seen in the simulator: a
  GeoJSON feature with `{"type":"Polygon","coordinates":[]}` is read as an
  empty polygon, where the official extension returns NULL
  (`st_read.null_and_empty` in the probe). The `carto-session` test
  `geometry_diagnostics_report_retained_invalid_null_and_empty_observations`
  pins the NULL and fails on iOS.
- The prefix's GDAL has no curl, so `ST_Read` of an `http(s)://` path fails
  ("Could not open GDAL dataset") where the official extension fetches it.

## Changing a patch

Edit a copy of the exported tree and write the diff with paths relative to
the extension's root (`a/...`, `b/...`; `patch -p1` applies them). The text
above the first `---` line of each file is its description. After changing
one, `deps/ios/build-duckdb.sh <sdk>` exports the tree again and rebuilds.
