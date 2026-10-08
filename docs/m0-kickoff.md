# M0 kickoff — status

Tracks the first-two-weeks list in `PLAN.md` §10. Updated 2026-10-08.

| # | Item | Status | Notes |
|---|------|--------|-------|
| 1 | Identifiers, monorepo layout, licenses, CI skeleton | done | `com.bettercartography.*` org prefix is a placeholder to confirm; `.github/workflows/ci.yml` builds engine then app |
| 2 | Native deps: Homebrew for dev, vcpkg static for packaging; DuckDB + spatial import; GDAL raster read | done | Homebrew GDAL 3.13.3 / PROJ 9.9 / GEOS 3.15 / DuckDB 1.5.6 for development; `deps/build-static.sh` produced static GDAL 3.12.4 + PROJ + GEOS in 9.6 min (130 MB); `gdal` crate pinned to a git revision until a crates.io release carries GDAL 3.13 bindings; `carto import` / `carto info` / `carto sql` work |
| 3 | Skia Metal surface in an `MTKView` through UniFFI; draw projected Natural Earth; pan/zoom | done | The canvas is an `MTKView`; `Engine.render_into_texture` draws with Skia Ganesh/Metal straight into the drawable (`carto-render::metal`, same drawing code as the CPU raster). The scene is built once per committed view and redrawn under a transform while panning/pinching, rebuilt at gesture end or beyond 2× zoom drift (#1). Frame time, Natural Earth 110m (4 layers, Web Mercator), debug engine as `make app` builds it, M3 Max, macOS 27.0.1, 120 Hz display: in the app (`-CanvasBenchmark YES`, ≈1800×1200 px canvas, scripted pan + pinch) 480 gesture frames, `draw(in:)` mean 3.7 ms / p95 6.3 ms, frames presented every 8.3 ms (p95), one 41 ms frame where the 2× drift rebuilt the scene; first frame 223 ms (pipeline compile + scene build). Offscreen at 2560×1600 (`cargo run -p carto-session --example canvas_frame_time`): pan 6.0 ms engine / 7.6 ms until the GPU is done, pinch 7.5 / 9.2 ms, rebuild 36 / 38 ms. 60 fps still to be confirmed by eye on a real trackpad |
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
expressions are parsed but not yet evaluated (M1); during a gesture the canvas
redraws the last scene under a transform, so stroke widths and marker sizes grow
with the zoom until the scene is rebuilt (the per-layer picture cache in M1 refines
this); the canvas renders on the main thread, so a long engine call (a scene
rebuild, an autosave holding the engine) delays the frame.

Fixed after the first launch test: `@main` on an `NSApplicationDelegate` never
instantiates the delegate without a main nib, so the menus were missing; the
app now has an explicit `main.swift`.

Open follow-ups from the kickoff: confirm the organisation prefix. The repo is
private for now (github.com/johnymontana/better-cartography); execution is
tracked there as milestones and issues (see `scripts/roadmap/`). Resolved: `skia-safe` exposes both Ganesh and Graphite
behind feature flags; the engine uses Ganesh (ADR 0002).
