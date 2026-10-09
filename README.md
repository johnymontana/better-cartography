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
third-party code in `vendor/`.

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

`deps/build-static.sh` builds relocatable static GDAL/PROJ/GEOS with vcpkg for release packaging;
development builds link the Homebrew libraries.
