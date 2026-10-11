# Better Cartography

A Mac-native application for end-to-end GIS and high-end cartography: data acquisition,
vector styling, GPU relief shading from DEMs, Illustrator-style finishing, and SVG / PDF /
high-resolution raster export — with an on-device LLM agent that drives the same tools.

**Status:** M0 (foundations) awaits its hand check (#7); M1 (styling, labels, export v1) is
under way. See [PLAN.md](PLAN.md) for the product and engineering plan, `docs/adr/` for
architecture decisions, and the GitHub milestones and issues for execution
(generated from the plan by `scripts/roadmap/generate_issues.py`). Agents and contributors:
read [AGENTS.md](AGENTS.md) first.

## Layout

| Path | What | License |
|------|------|---------|
| `engine/` | Rust workspace: project model, DuckDB + GDAL data layer, Skia renderer, labels, terrain, UniFFI bindings, `carto` CLI | Apache-2.0 |
| `app/` | The macOS app (AppKit + SwiftUI, Metal canvas, agent) | Proprietary — see `app/LICENSE` |
| `ml/` | Relief-shading model: data generation, curation export, training, Core ML conversion | Apache-2.0 |
| `skills/` | Cartography playbooks the agent reads on demand | Apache-2.0 |
| `evals/` | Agent evaluation tasks and fixtures | Apache-2.0 |
| `deps/` | Native dependency builds (vcpkg manifest for static GDAL/PROJ/GEOS, DuckDB fetch) | Apache-2.0 |
| `schemas/` | JSON schemas for the project and style documents | Apache-2.0 |
| `testdata/` | Small fixtures; large ones fetched by `testdata/fetch.sh` | per dataset |
| `docs/` | ADRs and documentation | Apache-2.0 |
| `vendor/` | Third-party crates patched for the engine (`skia-bindings`, #95), each with a `PATCH.md` | upstream's (MIT) |

The root `LICENSE` (Apache-2.0) applies to every directory except `app/` and the
third-party code in `vendor/`. `NOTICE` lists third-party components linked into the engine
that carry notices of their own (`usvg`).

## Building

Requirements: Apple silicon Mac, Xcode 27, Rust stable (see `rust-toolchain.toml`), Homebrew.

```sh
brew install gdal proj geos pkg-config cmake ninja xcodegen duckdb

# Engine + CLI
cd engine && cargo build && cargo test

# Try the CLI on a fixture
../testdata/fetch.sh
cargo run -p carto-cli -- new /tmp/demo.bcarto --name Demo
cargo run -p carto-cli -- add /tmp/demo.bcarto ../testdata/natural-earth/ne_110m_admin_0_countries.geojson
cargo run -p carto-cli -- render /tmp/demo.bcarto --out /tmp/demo.png
cargo run -p carto-cli -- export /tmp/demo.bcarto --out /tmp/demo.svg --illustrator

# App: build the engine XCFramework + Swift bindings, then generate and build the Xcode project
cd .. && scripts/build-engine.sh
cd app && xcodegen generate && open BetterCartography.xcodeproj
```

## Imported data

`carto add` (and Import Data in the app) copies a vector file into a table of the package's
`data.duckdb`; `carto describe <package> <layer>` lists what style SQL can use:

- The source's attribute columns, in order, typed as GDAL reads them: an integer field is
  `INTEGER` (or `BIGINT`), a GeoJSON property with a fractional value anywhere is `DOUBLE`
  (Natural Earth's `POP_EST` is one), text is `VARCHAR`.
- The geometry column last, typed with the source's CRS, e.g. `geom GEOMETRY('EPSG:4326')`.
- No feature id column of the engine's own: features are identified by DuckDB's `rowid`.
  The `OGC_FID` that GDAL makes up for formats without feature ids (GeoJSON, Shapefile,
  FlatGeobuf, CSV) is dropped when it only numbers the rows; it stays when it holds ids from
  the source (GeoJSON features with integer `id`s). A format's own id column, such as a
  GeoPackage's `fid`, is kept.

`deps/build-static.sh` builds relocatable static GDAL/PROJ/GEOS with vcpkg for release packaging;
development builds link the Homebrew libraries.

## Tile layers

File › Add Tile Layer… adds an XYZ or TMS raster basemap below the data, without moving
the current view. The sheet includes OpenStreetMap, OpenTopoMap and Esri World Imagery
presets, plus a custom URL. Each addition is one undo step. The CLI uses the same source:

```sh
carto add map.bcarto --xyz 'https://tile.openstreetmap.org/{z}/{x}/{y}.png' \
  --name OpenStreetMap --attribution '© OpenStreetMap contributors'
carto layers map.bcarto
carto render map.bcarto -o map.png
```

Templates use `{z}`, `{x}` and `{y}`. Use `{-y}` instead of `{y}` for TMS's bottom origin;
`{s}` requires `--subdomains a,b,c` (the first subdomain is used). `--min-zoom`, `--max-zoom`
and `--tile-size` default to 0, 19 and 256; zooms may range from 0 to 22. Below the minimum
zoom, GDAL downsamples the lowest available level. Missing tiles are transparent. Tiles
warp with the map projection, and Zoom to All continues to frame the data layers.

Saved maps cache downloaded tiles in `cache/tiles/<SHA-1 of the URL template>/` inside the
`.bcarto` package; unsaved maps have no disk tile cache. The cache is derived data and may
be removed to refetch tiles. Attribution is saved with the source and shown by `carto layers`;
include the provider's required credit in published maps. Public tile services have their
own usage limits; custom sources can use the same template with a hosted or local service.

## Raster layers and remote COGs

Add a Cloud Optimized GeoTIFF with `carto add map.bcarto 'https://…/image.tif'`,
or File › Add from URL… in the app. The package stores the URL; GDAL reads the
visible area and suitable overviews through HTTP range requests. A URL without a
file extension works too. Exports wait for complete raster windows. The canvas
builds vectors and labels while raster reads are pending, then redraws when the
images arrive; actual read errors appear with the layer name.

Recent decoded windows are cached in memory (at most 64 per layer and 256 MiB per
open scene cache), alongside GDAL's HTTP and block caches. Superseded queued
viewports are skipped. Remote COGs do not create a disk cache in the package's
`cache/` directory. GDAL HTTP/cache environment settings override the engine's
defaults, including its 10-second connection and 30-second request timeouts. HTTP
directory probing is disabled only for remote opens, so local world files and
external overviews remain available.

## Vector tiles

Use **File → Add Tile Layer… → Vector tiles (MVT)**, or add a named source layer from an
HTTP(S) XYZ template:

```sh
carto add /tmp/demo.bcarto \
  --mvt 'https://tiles.openfreemap.org/planet/20261004_113936_pt/{z}/{x}/{y}.pbf' \
  --source-layer water --name Water \
  --attribution '© OpenFreeMap © OpenMapTiles © OpenStreetMap contributors'
```

This OpenFreeMap template was verified on 2026-10-10; retrieve the current template from
[its TileJSON](https://tiles.openfreemap.org/planet) when a snapshot expires. Tile layers
use the same style rules and SQL as imported data. Attributes are JSON: a filter can be
`properties->>'class' = 'ocean'`, and a fill expression can be
`CASE properties->>'class' WHEN 'ocean' THEN '#cfe3f3' ELSE '#9cc7e6' END`.
`carto describe` and the inspector's SQL completion list up to 100 observed property keys;
completion inserts their JSON extraction expression. The attribute table and field
calculator currently apply to imported vectors; the remote tile cache is read-only.

Decoded geometry is stored in Web Mercator in a `__carto_tiles_<source hash>` table inside
`data.duckdb`. Source layers from the same URL share that table; stable feature IDs survive
re-fetches. Saved maps reopen offline in previously visited areas and zoom levels. Zooms
are selected for 512-point tiles and at most 64 tiles are requested per scene; broad views
use a lower zoom, or display a warning if the source's minimum zoom cannot fit that limit.
The cache keeps at most two million feature rows, evicting the oldest tiles. Tile buffers
are retained, so adjacent features can overlap. Gzipped tiles and absent (404/204) tiles
are supported. Tile layers do not change Zoom to Data's extent. In this first slice vector
tile fetching runs synchronously on the render thread; background loading follows the
raster loader in a subsequent change.

The deterministic tests use a local tile server. To run the optional live decoder check:

```sh
cd engine
cargo test --workspace openfreemap_water_network_smoke -- --ignored
# Optional override: CARTO_MVT_URL='https://…/{z}/{x}/{y}.pbf'
```

## PMTiles archives

Use **File → Add Tile Layer… → PMTiles** to open a local archive or an HTTP(S) URL.
The sheet lists vector source layers from the archive metadata; select one or add all
of them as an undoable group. Raster archives become a single RGBA raster layer. The
archive's zoom range and attribution are used by default.

```sh
carto tiles info /path/to/basemap.pmtiles
carto add /tmp/demo.bcarto --pmtiles /path/to/basemap.pmtiles --all-layers
carto add /tmp/demo.bcarto --pmtiles /path/to/basemap.pmtiles \
  --source-layer water --name Water
carto add /tmp/demo.bcarto --pmtiles /path/to/imagery.pmtiles --name Imagery
```

`--pmtiles` and `carto tiles info` also accept remote URLs. The engine reads only the
requested byte ranges, so adding a large archive does not download the whole file.
Local paths are saved as absolute paths; keep the archive available at that location.
Vector layers use the same JSON attribute expressions and persistent visited-tile cache
as XYZ vector tiles. Raster tiles follow the background raster loader, are warped to the
map projection, and have the usual raster style controls. Missing tiles are transparent.

PMTiles version 3 supports uncompressed, gzip and zstd directories and tiles. Vector
payloads use MVT; PNG, JPEG, WebP and AVIF raster payloads use the installed GDAL decoders.
Each open reader retains its header, root directory and metadata, with at most 64 leaf
directories (64 MiB) and 256 decoded raster tiles (256 MiB). Raster windows request at
most 64 tiles and use a bounded mosaic before warping. Remote archives are not copied
into the package: use a local archive for complete offline coverage, or the persistent
vector cache for previously visited views.

The deterministic tests generate small archives and serve them over loopback HTTP. An
optional live check reads the world tile of a public Protomaps daily build:

```sh
cd engine
cargo test --workspace pmtiles_remote_reads_a_public_archive_by_range -- --ignored
# Optional override: CARTO_PMTILES_URL='https://build.protomaps.com/YYYYMMDD.pmtiles'
```

The default build was verified on 2026-10-10. Find current archives on
[Protomaps Builds](https://maps.protomaps.com/builds/) if that snapshot expires.
