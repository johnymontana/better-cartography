# M0 kickoff — status

Tracks the first-two-weeks list in `PLAN.md` §10. Updated 2026-10-08.

| # | Item | Status | Notes |
|---|------|--------|-------|
| 1 | Identifiers, monorepo layout, licenses, CI skeleton | done | `com.bettercartography.*` org prefix is a placeholder to confirm; `.github/workflows/ci.yml` builds engine then app |
| 2 | Native deps: Homebrew for dev, vcpkg static for packaging; DuckDB + spatial import; GDAL raster read | done | Homebrew GDAL 3.13.3 / PROJ 9.9 / GEOS 3.15 / DuckDB 1.5.6 for development; `deps/build-static.sh` produced static GDAL 3.12.4 + PROJ + GEOS in 9.6 min (130 MB); `gdal` crate pinned to a git revision until a crates.io release carries GDAL 3.13 bindings; `carto import` / `carto info` / `carto sql` work |
| 3 | Skia Metal surface in an `MTKView` through UniFFI; draw projected Natural Earth; pan/zoom | partial | Skia CPU raster backend, scene builder and `carto render` done (Natural Earth in Equal Earth renders correctly); the canvas shows an engine-rendered bitmap with trackpad pan/zoom; **the Metal drawable hand-off is the remaining M0 work** |
| 4 | Project package save/load with `NSDocument` | done | `MapDocument` reads/writes `project.json`, `manifest.json`, `data.duckdb` (working-copy model, ADR 0003); the app opens a package produced by the CLI |
| 5 | `MLXLanguageModel` spike with one tool | blocked | needs a macOS 27 machine; dev Mac is on 26.7 |
| 6 | ADRs 0001–0008; `ml/` data-generation design | done | `docs/adr/`, `ml/docs/data-generation-design.md` |

Verified on 2026-10-08: `cargo test --workspace` green (31 tests), `cargo clippy -D warnings`
clean; `carto new/add/layers/render/sql/info` round trip on four Natural Earth
layers; `scripts/build-engine.sh` → XCFramework + Swift bindings; `xcodebuild`
green; the ad-hoc-signed app launches, opens the CLI-made package and quits
cleanly.

Known issues: geographic sources are clipped to ±85.05° before projecting to
Web Mercator (general projection-domain clipping comes in M1); style SQL
expressions are parsed but not yet evaluated (M1); the canvas re-renders a CPU
bitmap per gesture until the Metal surface lands.

Fixed after the first launch test: `@main` on an `NSApplicationDelegate` never
instantiates the delegate without a main nib, so the menus were missing; the
app now has an explicit `main.swift`.

Open follow-ups from the kickoff: confirm the organisation prefix. The repo is
private for now (github.com/johnymontana/better-cartography); execution is
tracked there as milestones and issues (see `scripts/roadmap/`). Resolved: `skia-safe` exposes both Ganesh and Graphite
behind feature flags; the engine uses Ganesh (ADR 0002).
