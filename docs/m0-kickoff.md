# M0 kickoff — status

Tracks the first-two-weeks list in `PLAN.md` §10. Updated 2026-10-09.

| # | Item | Status | Notes |
|---|------|--------|-------|
| 1 | Identifiers, monorepo layout, licenses, CI skeleton | done | `com.bettercartography.*` org prefix is a placeholder to confirm; `.github/workflows/ci.yml` builds engine then app, green on the hosted runners since #6 (PR #96, run 37862271259). Engine job on `macos-latest` (macos-26-arm64): 8m32s cold, 1m58s from the rust-cache (869 MB), and it uploads the CLI-rendered `demo-png` artifact. App job on the `xcode-27` preview image (xcode-27-arm64, macOS 27, Xcode 27.0 pinned): 12m05s cold, 4m16s from its 1.75 GB release cache. The cache keys include the `[profile]` sections of `engine/Cargo.toml`, which rust-cache does not hash. One App job on `main` has failed since (46cd72c, run 37868168069): the restored release cache had been linked against Homebrew GDAL at `Cellar/gdal/3.13.3_3`, which the runner image no longer had, so the XCFramework link step stopped at `ld: library 'gdal' not found`; the next runs (1c8b51f, 4d37626) were green. Putting `brew list --versions gdal` into the cache keys would keep a stale cache from being restored. The same stale cache failed the App job on `main` three more times on 2026-10-09 (ab16abe, be540a1 and 8e771f2: `ld: library 'gdal' not found`, search path `Cellar/gdal/3.13.3_3`); 3b433ce and cfc3e84 (run 37894682207) are green on both jobs, the latter from a cold cache since #20 changed the `[profile]` sections |
| 2 | Native deps: Homebrew for dev, vcpkg static for packaging; DuckDB + spatial import; GDAL raster read | done | Homebrew GDAL 3.13.3 / PROJ 9.9 / GEOS 3.15 / DuckDB 1.5.6 for development; `deps/build-static.sh` produced static GDAL 3.12.4 + PROJ + GEOS in 9.6 min (130 MB); `gdal` crate pinned to a git revision until a crates.io release carries GDAL 3.13 bindings; `carto import` / `carto info` / `carto sql` work |
| 3 | Skia Metal surface in an `MTKView` through UniFFI; draw projected Natural Earth; pan/zoom | done | The canvas is an `MTKView`; `Engine.render_into_texture` draws with Skia Ganesh/Metal straight into the drawable (`carto-render::metal`, same drawing code as the CPU raster; `carto render --gpu` runs the same path headlessly). Frames are live while a gesture or a window resize is under way: the scene of the last build is redrawn under a transform, also into a resized drawable, and rebuilt only beyond 2× zoom drift. The view commits once per gesture (a pinch, a trackpad scroll including its momentum, or a burst of mouse-wheel ticks) as one undoable step, and the next, settled frame rebuilds the scene; so does the first frame after a resize settles (#1). Gestures are measured against the extent as drawn (grown to the view's aspect, `fit_view_extent`), so the map tracks the fingers. Frame time, Natural Earth 110m (4 layers, Web Mercator), debug engine as `make app` builds it, M3 Max, macOS 27.0.1, 120 Hz display: in the app (`-CanvasBenchmark YES`, ≈1800×1200 px canvas, scripted pan + pinch) 480 gesture frames, `draw(in:)` mean 3.7 ms / p95 6.3 ms, frames presented every 8.3 ms (p95), one 41 ms frame where the 2× drift rebuilt the scene; first frame 223 ms (pipeline compile + scene build). The replay now sends its scrolls through `scrollWheel(with:)` as events with real phases (trackpad pan, then momentum, then a pinch, then a burst of 30 mouse-wheel ticks): 3 view commits for the 3 gestures, and the 239 pan-and-momentum frames peak at 6.1 ms, with no rebuild at finger lift; the rebuild after each commit takes 52–55 ms on the settled frame. Offscreen at 2560×1600 (`cargo run -p carto-session --example canvas_frame_time`): pan 6.0 ms engine / 7.6 ms until the GPU is done, pinch 7.5 / 9.2 ms, rebuild 36 / 38 ms; a live resize (a new drawable size every frame) costs what a pan frame does and builds no scene (measured alongside pan frames on a loaded machine: 11.5 vs 12.0 ms), and one rebuild follows when it settles. 60 fps still to be confirmed by eye on a real trackpad; since #10 (f304379) the scene is built on a render thread, never during a frame, and the canvas draws from Skia pictures with 4× MSAA (Natural Earth 1:10 m pans at about 11 ms a frame offscreen), with the on-screen check tracked in #114 |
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
merged after the cached re-run (row 1).
What still needs a person is listed on the M0 epic #7: clicking through import,
projection, style, pan/pinch (60 fps by eye) and save/reopen in the app.

Round 2 of the roadmap loop (2026-10-08, M1): #19 display-list text with fonts, halos
and text on path (46cd72c), #25 golden-image and SVG snapshot harness (1c8b51f) and #8
styles compiled to one DuckDB query per layer (4d37626) merged, each rebased onto main
and checked with `cargo fmt`/`clippy`/`test` and a CLI round trip on Natural Earth; #8
also with `make bindings && make app`, since it adds `Engine.lastRenderWarnings()`. CI
on main is green at 4d37626 (run 37872375807). #22, the SVG writer, is PR #98: its own
run (37871695132) is green on both jobs, but the round's review ended with two must-fix
findings open and no approval, and the branch conflicts with main since #8 merged, so
the issue carries `needs-human`. What M1 still needs from a person is on its epic #28:
opening an exported SVG in Illustrator, and the reference map, which waits on #20, #14,
#15 and #24.

Round 3 of the roadmap loop (2026-10-09, M1): #9 every rule in its scale range, with
symbol levels (be540a1), #15 the layer tree (3b433ce), #12 clipping to each projection's
domain (8e771f2) and #20 the label engine v1 (cfc3e84) merged, each rebased onto main and
checked with `cargo fmt`/`clippy`/`test` and a CLI round trip on Natural Earth; #15 also
with `make bindings && make app`, since it changes `carto-ffi` and the app's sidebar. CI
on main is green at cfc3e84 (run 37894682207; the App job failed on ab16abe, be540a1 and
8e771f2 from the stale GDAL cache of row 1). Label work left over from #20 is #106. #22,
the SVG writer, is still PR #98 with `needs-human`, and this round's merges touch the
files it conflicts in (CHANGELOG, `engine/README.md`, `carto-session`, `carto-ffi`) once
more. What M1 still needs from a person is on its epic #28: opening an exported SVG in
Illustrator once #22 lands, and hand checks in the app of the layer tree (dragging rows,
inline rename, ⌘Z after a drag), of rules switching with the zoom and of labels on the
canvas.

Round 4 of the roadmap loop (2026-10-09, M1): #95 DuckDB errors keep their message in every
binary that links Skia (0202cef; `skia-bindings` vendored in `vendor/` with a build-script
patch), #106 label follow-ups: curved `follow_shape`, obstacle fills, SQL halos and leader
style (2b9e067) and #10 the render thread with per-layer and picture caches, 4× MSAA and
bbox pushdown (f304379) merged, each rebased onto main and checked with `cargo
fmt`/`clippy`/`test`, `make bindings && make app` and a CLI round trip on Natural Earth. CI
on main is green at 0202cef and 2b9e067 (runs 37937816629 and 37940895469; the App job
failed on 569f87b and 528de87 from the stale GDAL cache of row 1); the run on f304379
(37953418394) had its Engine job green and its App job still building, from a cold cache
since #10 changed the `[profile]` sections, when this was written. #107, the SVG writer
follow-ups, is PR #109: approved, its own run green (37934946436), not merged because the
landing machine had under 6 GB of disk free; it now conflicts with main in `CHANGELOG.md`
and `carto-render/src/lib.rs` and stays `agent-ready` for a finishing pass. Follow-ups
opened this round: #112 (bind the render
parameters and drop the #95 retry in `scene.rs`; also the multi-line style warnings), #114
(60 fps on screen and release-profile frame times, needs a person), #115 (the #113 review's
findings: late builds, geographic windows, oversized features, mid-gesture rebuild timing)
and #116 (curved follow-shape text kept inside its polygon). What M1 still needs from a
person is on its epic #28: the Illustrator check of the exported SVG (main's ids, and
#109's `_xHH_` encoding), the 1:10 m canvas at 60 fps in the app (#114) and a look at the
app's error sheets now that DuckDB's messages come through (#95).

Known issues: geographic sources are clipped to each map projection's domain since #12
(cut at `lon_0 ± 180°`, a cap for azimuthal, transverse and oblique projections; the
methods outside the table in `engine/README.md`, layers stored in a projected CRS and
long edges in the data are not clipped or densified, and Natural Earth's own ±180° seams
stay stroked where the map is not cut there); style SQL expressions are evaluated per
feature by DuckDB since #8, and every rule in its scale range draws since #9 (one query
per rule in range, where `PLAN.md` §4.6 says one per layer; an expression DuckDB rejects
draws defaults and reports a warning, which `carto render` prints and the app does not
show yet; the app's inspector still edits only a layer's first rule and has no controls
for the label fields #106 added, #14); labels are placed since #20, curved along a
polygon's shape, kept off obstacle fills and haloed from SQL since #106, but a curved
label is held inside its polygon by its baseline only, so glyphs can spill out where the
polygon narrows (#116); since #10 the canvas never waits for a scene build: the render
thread builds it while the canvas redraws the last scene under a transform, so stroke
widths and marker sizes grow with the zoom, and the rules chosen for the previous scale
stay on screen, until the new scene arrives; the first frame of each new scene still
records its Skia pictures on the main thread (about 33 ms on 1:10 m), a layer draws at
most 2 M coordinates on the canvas, so one feature larger than that leaves its layer
blank, a build the view has moved past can briefly reach the screen, and the query
window treats only four CRS names as geographic (#115); 60 fps on screen is unconfirmed
(#114); before #1, pan and zoom recorded engine `SetView` steps that `NSUndoManager`
never saw, so ⌘Z after a pan undid the wrong action (#94): the Metal canvas commits each
gesture as one undo step mirrored into `NSUndoManager`, to be confirmed by hand before
#94 closes; DuckDB errors keep their message in every binary since #95 (0202cef:
`libskia-bindings.a` carried its own hidden `typeinfo for std::exception`, so DuckDB's
typed catches missed in every binary that links Skia; `skia-bindings` is now vendored
with a build-script patch that localizes those symbols, which a `skia-safe` upgrade must
re-apply, `vendor/skia-bindings/PATCH.md`), but #8's workarounds stay: `scale_denominator`
and `view_bbox` are inlined as literals rather than bound, `query_rule` in `scene.rs`
still retries a failed styled query once, and a style warning now carries DuckDB's whole
multi-line message, position context included (#112).

Fixed after the first launch test: `@main` on an `NSApplicationDelegate` never
instantiates the delegate without a main nib, so the menus were missing; the
app now has an explicit `main.swift`.

Open follow-ups from the kickoff: confirm the organisation prefix. The repo is
private for now (github.com/johnymontana/better-cartography); execution is
tracked there as milestones and issues (see `scripts/roadmap/`). Resolved: `skia-safe` exposes both Ganesh and Graphite
behind feature flags; the engine uses Ganesh (ADR 0002).
