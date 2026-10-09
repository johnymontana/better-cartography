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
- Style editing (#3): undoable `SetStyle` command; style JSON get/set with validation and a
  fill/stroke/width view of the first rule in `carto-session`, `carto-ffi` and `carto style
  get|set`; a debounced fill/stroke/width inspector under the app's layer list.
- Metal canvas: the map view is an `MTKView` the engine draws into with Skia's Metal (Ganesh)
  backend (`carto-render::metal`, `Engine.render_into_texture`); the scene is cached and redrawn
  under a transform during pan, pinch and window resizes, and rebuilt once the view settles. Each
  gesture commits the view once, as an undoable step. `carto render --gpu` draws through the same
  Metal path headlessly (#1).
- Projection menu (#2): undoable `SetCrs` command; `set_crs` in `carto-session`, `carto-ffi`
  and `carto crs` validates the CRS with GDAL (no file or network access) and with DuckDB's
  PROJ, zooms to the data in it as one undo step and records nothing when the CRS is
  unchanged; a Map › Projection menu in the app with Web Mercator, Equal Earth, WGS 84,
  Robinson and a Custom… sheet.
- Display-list text (#19): `TextItem` gains a font (`FontSpec`: family, weight, italic,
  variation axes, OpenType features), tracking, a halo, alignment and an optional path; the
  Skia backends shape it with SkParagraph against the system fonts and draw the halo first,
  then the glyphs, on a straight baseline or along the path (`carto-render::text`;
  `cargo run -p carto-render --example text_sample -- out.png` renders a sample sheet).
- Golden-image and SVG snapshot harness (#25): `carto-testkit` (dev-only) compares renderings
  with reference PNGs by a perceptual DSSIM under a calibrated threshold and SVG text after
  normalization, rewrites references with `UPDATE_GOLDEN=1` and leaves actual and diff images
  in `engine/target/golden-diffs`, which CI uploads on failure; golden scenes for the raster
  backend in `carto-render/tests/golden.rs`, with the Metal backend checked against them.
- Data-driven styles (#8): a vector layer's rule compiles to one DuckDB query per render, with
  a column per `{"sql": …}` property and the filter as `WHERE`
  (`carto_data::style_query`); `color_ramp`, `interpolate_linear`, `step` and `size_by_scale`
  macros; `scale_denominator` and `view_bbox` (in the layer's CRS) in every expression. Style
  SQL DuckDB rejects, and values that can't be used, draw defaults and report warnings
  (`Session::last_render_warnings`, `carto render` on stderr, `Engine.lastRenderWarnings()`).
- Rules, scale ranges and symbol levels (#9): a vector layer draws every rule whose
  `min_scale`…`max_scale` holds the view's scale denominator (`Rule::applies_at`), one DuckDB
  query each with its filter, in rule order; rules out of range run no query. Every symbol
  layer of a symbol now draws, bottom to top (before, only the last fill, stroke and marker
  did, so a two-stroke casing drew one stroke). `"symbol_levels": true` on a style draws the
  layer one symbol-layer index at a time, in a group per level, so every casing lies under
  every fill. `carto render --extent minx,miny,maxx,maxy` renders another extent without
  saving it. Golden scenes `rules-3857`, `-city` and `-world` cover a road network at three
  zooms.
