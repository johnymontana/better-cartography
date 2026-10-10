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
