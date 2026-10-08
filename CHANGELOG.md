# Changelog

All notable changes to Better Cartography are recorded here. The format follows
Keep a Changelog; versions follow semantic versioning once 1.0 ships.

## [Unreleased]

### Added
- M0 foundations: monorepo layout, licenses, ADRs 0001–0008, CI, Makefile.
- Engine: project/style/display-list model with undo transactions and the `.bcarto` package
  (`carto-core`); DuckDB + spatial project database and GDAL access (`carto-data`); Skia raster
  backend and scene builder (`carto-render`); greedy label placer (`carto-labels`); CPU hillshade
  (`carto-terrain`); `carto-session`; UniFFI bindings (`carto-ffi`); `carto` CLI.
- App: AppKit/SwiftUI skeleton — `NSDocument` package with database working copy, window with
  layer sidebar and canvas, trackpad pan/zoom over an engine-rendered preview, Import Data.
- Tooling: `scripts/build-engine.sh` (XCFramework + Swift bindings), `deps/build-static.sh`
  (vcpkg static GDAL/PROJ/GEOS), `deps/fetch-duckdb.sh`, `testdata/fetch.sh`.
- Metal canvas: the map view is an `MTKView` the engine draws into with Skia's Metal (Ganesh)
  backend (`carto-render::metal`, `Engine.render_into_texture`); the scene is cached per committed
  view and redrawn under a transform during pan and pinch (#1).
