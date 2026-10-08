# M0 kickoff — status

Tracks the first-two-weeks list in `PLAN.md` §10. Updated 2026-10-08.

| # | Item | Status | Notes |
|---|------|--------|-------|
| 1 | Identifiers, monorepo layout, licenses, CI skeleton | partial | `com.bettercartography.*` org prefix is a placeholder to confirm; `.github/workflows/ci.yml` builds engine then app. Engine job (`macos-latest`, macOS 26): 15m18s cold (run 37850159582), 2m26s from the rust-cache (run 37852393814, 2.27 GiB cache); run 37855100180 took 9m02s because rust-cache does not key on the root `engine/Cargo.toml`, so the dev-profile change restored the old cache as a full match and never re-saved it; the key now includes the `[profile]` sections. The app job never passed on `macos-latest` (newest Xcode 26.6) and moves to the `xcode-27` preview image (macOS 27, Xcode 27.0); the engine job uploads the CLI-rendered `demo-png` artifact. **Waiting on the first green run (#6)** |
| 2 | Native deps: Homebrew for dev, vcpkg static for packaging; DuckDB + spatial import; GDAL raster read | done | Homebrew GDAL 3.13.3 / PROJ 9.9 / GEOS 3.15 / DuckDB 1.5.6 for development; `deps/build-static.sh` produced static GDAL 3.12.4 + PROJ + GEOS in 9.6 min (130 MB); `gdal` crate pinned to a git revision until a crates.io release carries GDAL 3.13 bindings; `carto import` / `carto info` / `carto sql` work |
| 3 | Skia Metal surface in an `MTKView` through UniFFI; draw projected Natural Earth; pan/zoom | done | The canvas is an `MTKView`; `Engine.render_into_texture` draws with Skia Ganesh/Metal straight into the drawable (`carto-render::metal`, same drawing code as the CPU raster; `carto render --gpu` runs the same path headlessly). Frames are live while a gesture or a window resize is under way: the scene of the last build is redrawn under a transform, also into a resized drawable, and rebuilt only beyond 2× zoom drift. The view commits once per gesture (a pinch, a trackpad scroll including its momentum, or a burst of mouse-wheel ticks) as one undoable step, and the next, settled frame rebuilds the scene; so does the first frame after a resize settles (#1). Gestures are measured against the extent as drawn (grown to the view's aspect, `fit_view_extent`), so the map tracks the fingers. Frame time, Natural Earth 110m (4 layers, Web Mercator), debug engine as `make app` builds it, M3 Max, macOS 27.0.1, 120 Hz display: in the app (`-CanvasBenchmark YES`, ≈1800×1200 px canvas, scripted pan + pinch) 480 gesture frames, `draw(in:)` mean 3.7 ms / p95 6.3 ms, frames presented every 8.3 ms (p95), one 41 ms frame where the 2× drift rebuilt the scene; first frame 223 ms (pipeline compile + scene build). The replay now sends its scrolls through `scrollWheel(with:)` as events with real phases (trackpad pan, then momentum, then a pinch, then a burst of 30 mouse-wheel ticks): 3 view commits for the 3 gestures, and the 239 pan-and-momentum frames peak at 6.1 ms, with no rebuild at finger lift; the rebuild after each commit takes 52–55 ms on the settled frame. Offscreen at 2560×1600 (`cargo run -p carto-session --example canvas_frame_time`): pan 6.0 ms engine / 7.6 ms until the GPU is done, pinch 7.5 / 9.2 ms, rebuild 36 / 38 ms; a live resize (a new drawable size every frame) costs what a pan frame does and builds no scene (measured alongside pan frames on a loaded machine: 11.5 vs 12.0 ms), and one rebuild follows when it settles. 60 fps still to be confirmed by eye on a real trackpad |
| 4 | Project package save/load with `NSDocument` | done | `MapDocument` reads/writes `project.json`, `manifest.json`, `data.duckdb` (working-copy model, ADR 0003); the app opens a package produced by the CLI |
| 5 | `MLXLanguageModel` spike with one tool | not started | tracked as #4; the dev Mac now runs macOS 27.0.1 with Xcode 27.0, so the macOS 27 blocker recorded at the kickoff is gone (#4 still carries `needs-human` from then) |
| 6 | ADRs 0001–0008; `ml/` data-generation design | done | `docs/adr/`, `ml/docs/data-generation-design.md` |

Verified on 2026-10-08: `cargo test --workspace` green (31 tests), `cargo clippy -D warnings`
clean; `carto new/add/layers/render/sql/info` round trip on four Natural Earth
layers; `scripts/build-engine.sh` → XCFramework + Swift bindings; `xcodebuild`
green; the ad-hoc-signed app launches, opens the CLI-made package and quits
cleanly.

Round 1 of the roadmap loop (2026-10-08, M0): #3 style controls (c956f44), #1 Metal
canvas (d9d5f36) and #2 projection menu (3790fad) merged, each checked before merging
with `cargo fmt`/`clippy`/`test`, `make bindings && make app` and a CLI round trip on
Natural Earth. #6 (CI green on the hosted runners) is PR #96: its own run is green
(engine 8m32s with the `demo-png` artifact; app 12m05s on the `xcode-27` image) and it
waits for review and merge; until then the app job on `main` fails at "Select Xcode".
What still needs a person is listed on the M0 epic #7: clicking through import,
projection, style, pan/pinch (60 fps by eye) and save/reopen in the app.

Known issues: geographic sources are clipped to ±85.05° before projecting to
Web Mercator (general projection-domain clipping comes in M1); style SQL
expressions are parsed but not yet evaluated (M1); during a gesture or a resize
the canvas redraws the last scene under a transform, so stroke widths and marker
sizes grow with the zoom until the scene is rebuilt (the per-layer picture cache in
M1 refines this); the canvas renders on the main thread, so a long engine call (the
one scene rebuild after each gesture or resize, an autosave holding the engine)
delays that frame; before #1, pan and zoom recorded engine `SetView` steps that
`NSUndoManager` never saw, so ⌘Z after a pan undid the wrong action (#94): the Metal
canvas commits each gesture as one undo step mirrored into `NSUndoManager`, to be
confirmed by hand before #94 closes; DuckDB errors reach the `carto` CLI and the
`carto-session` test binary as "Unhandled exception in ExecuteTaskInternal" instead
of DuckDB's own message, and some bound parameters fail there (#95).

Fixed after the first launch test: `@main` on an `NSApplicationDelegate` never
instantiates the delegate without a main nib, so the menus were missing; the
app now has an explicit `main.swift`.

Open follow-ups from the kickoff: confirm the organisation prefix. The repo is
private for now (github.com/johnymontana/better-cartography); execution is
tracked there as milestones and issues (see `scripts/roadmap/`). Resolved: `skia-safe` exposes both Ganesh and Graphite
behind feature flags; the engine uses Ganesh (ADR 0002).
