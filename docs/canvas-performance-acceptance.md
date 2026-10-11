# Canvas performance acceptance (#114)

The Release measurements in [engine/README.md](../engine/README.md#canvas-rendering)
measure an offscreen Metal texture. They do not establish smooth presentation in an
`MTKView`, real trackpad behavior, or the M2 Air target. The steps below complete that
review reproducibly. Do not close #114 solely because the offscreen numbers pass.

## M1 review, 2026-10-11

The cartographer tested the optimized Release app with the default-style Natural Earth
10m document on this M3 Max and reported **“Smooth overall; no obvious jumps.”** The
requested interactions were pan, flick/momentum, pinch toward Europe and window resizing.
The Studio Display cadence was 60 Hz; the initial window was 1120 × 632 points, with a
900 × 600-point canvas at 2×. The user also opened the attribute pane during review.
Builds were paused. This is a visual result, not a claim of sustained 60 fps.

The [25 native gesture summaries](performance/2026-10-11-native-trackpad.txt) retain the
observed draw and presentation timings. Per-gesture draw p95 ranged from 0.42 to 50.04 ms,
with a 317.25 ms maximum in the first recorded gesture. Presentation p95 reached 83.33 ms.
The log aggregates gestures without identifying pan versus pinch and includes pauses
between interactions; gaps of at least 100 ms therefore remain labelled **idle or hitch**.
They cannot be classified from these summaries alone. The offscreen Release runs separately
identify labelled-pinch and scene-arrival costs above the 16.67 ms budget.

[#286](https://github.com/johnymontana/better-cartography/issues/286) records these budget
misses and the remaining profiling work. An Animation Hitches attempt was not valid:
`xctrace --launch` resolved a different worktree's app with the same bundle identifier;
the subsequent attach reported a kperf lock conflict and an unsupported GPU counter
profile. Neither attempt establishes hitch-free presentation. A clean Instruments trace
and a controlled 120 Hz run remain outstanding. An M2 Air was not available. The M1
acceptance permits an issue explaining the 60 fps shortfall; #286 preserves that work for
the PLAN §5 M6 performance pass without claiming the target was achieved.

## Build the app to measure

Build both halves in Release. Changing Xcode's configuration alone leaves a previously
packaged Debug Rust engine in the app. From the repository root:

```sh
(cd engine && cargo build --release --workspace)
scripts/build-engine.sh release
(cd app && xcodegen generate && xcodebuild \
  -project BetterCartography.xcodeproj -scheme BetterCartography \
  -destination 'platform=macOS,arch=arm64' -configuration Release -derivedDataPath build \
  ARCHS=arm64 ONLY_ACTIVE_ARCH=YES CODE_SIGN_IDENTITY=- CODE_SIGNING_REQUIRED=YES \
  ENABLE_HARDENED_RUNTIME=NO \
  'SWIFT_ACTIVE_COMPILATION_CONDITIONS=$(inherited) CANVAS_METRICS' build)
```

The local performance build disables hardened runtime because its ad-hoc signature
cannot satisfy library validation for Homebrew GDAL. Otherwise macOS terminates the
app before launch. This command-line setting applies only to this development artifact;
the project’s normal Release and distribution settings remain unchanged.

`CANVAS_METRICS` enables only the canvas frame logging and optional scripted replay.
Swift remains optimized (`-O`), the Rust release profile uses thin LTO, and the agent
spike and other `DEBUG` behavior stay disabled. Without this flag, the normal Release
app has neither the counters nor the replay. Debug builds retain both as before.

The metrics append to `/tmp/BetterCartography-canvas.log` and the `canvas` category of
`com.bettercartography.app` in Console. Each gesture records `draw(in:)` time and
presentation intervals. Intervals of 100 ms or longer are reported separately as
**idle or hitch** gaps; correlate them with the interaction and Instruments instead of
assuming they were idle. The counters are diagnostics, not a display-refresh guarantee.

## Prepare the same map

```sh
testdata/fetch.sh --10m
TASK_CANVAS_CLI="$PWD/engine/target/release/carto"
TASK_CANVAS_PACKAGE="/tmp/Natural Earth 10m.bcarto"
"$TASK_CANVAS_CLI" new "$TASK_CANVAS_PACKAGE" --name 'Natural Earth 10m' --crs EPSG:3857
"$TASK_CANVAS_CLI" add "$TASK_CANVAS_PACKAGE" testdata/natural-earth/ne_10m_admin_0_countries.geojson --name Countries
"$TASK_CANVAS_CLI" add "$TASK_CANVAS_PACKAGE" testdata/natural-earth/ne_10m_rivers_lake_centerlines.geojson --name Rivers
"$TASK_CANVAS_CLI" add "$TASK_CANVAS_PACKAGE" testdata/natural-earth/ne_10m_populated_places.geojson --name Places
"$TASK_CANVAS_CLI" layers "$TASK_CANVAS_PACKAGE"
```

The fetched 2026-10-10 fixtures have 258 countries, 1,455 rivers and 7,342 places. Use
all three with their default import styles, including the Places layer’s automatic
name labels. Add no basemap, extra label rules, filters or scale ranges.
Save and reopen the package in the app before testing. Keep the original package and
use a fresh copy for each scripted sample because the replay commits and autosaves its
view changes. Record the commit, build flags, Mac/GPU/RAM, macOS, display refresh rate,
canvas dimensions in points and pixels, power mode, and any other running workload.
Pause builds and other GPU-intensive work during measurements. Quit other instances of
Better Cartography so their messages cannot interleave in the shared canvas log.

## Scripted display-paced sample

After choosing the display and sizing the window, quit the test app and reopen that
same saved window state with a fresh package copy and the replay flag:

```sh
# Use a new destination for each sample.
TASK_CANVAS_SAMPLE="$(mktemp -d /tmp/carto-canvas-sample.XXXXXX)/Natural Earth 10m.bcarto"
cp -R "$TASK_CANVAS_PACKAGE" "$TASK_CANVAS_SAMPLE"
open -n -a "$PWD/app/build/Build/Products/Release/Better Cartography.app" \
  "$TASK_CANVAS_SAMPLE" --args -CanvasBenchmark YES
```

The replay runs once per canvas: pan, momentum, pinch, wheel ticks, then time to settle.
It reports **three view commits for three gestures**. Save the log under a unique name
after each run. Repeat at least three times on the 60 Hz display, then on the built-in
ProMotion display set to 120 Hz if available. Reopen without `-CanvasBenchmark YES` for
the manual pass below; if the flag was saved in defaults, pass `-CanvasBenchmark NO`.
A new window starts replay immediately, so prepare its placement and dimensions first.

## Real trackpad and resize pass

Use Instruments' **Animation Hitches** template with the app selected, and keep its
canvas `frame` signposts visible. Record a trace and perform the following in order:

1. At the world view, pan slowly for five seconds, reverse direction, then flick and
   lift the fingers. The map should follow the fingers and momentum continuously.
   One Undo must restore the view before that complete pan, including momentum.
2. Pinch from world toward Europe, continuing beyond a 2× change while the fingers stay
   down. Watch the frame where the newly built scene replaces the cached drawing.
   Repeat zooming out. The pointer anchor should stay fixed, without a jump at handoff.
3. Repeat pan and pinch over Europe, then a city. After each gesture, watch the settled
   rebuild and test one Undo and Redo. Keep the data and styles unchanged.
4. Drag a window edge back and forth for five seconds, from full width to roughly 70%
   and back. Watch for a hitch while new MSAA targets are allocated and when resize
   settles. Repeat once with the attribute pane visible.
5. If the integrated build includes the Labels tool, separately select and move a
   label, rotate it with and without Shift, resize/pinch, and select it again. Check
   the outline against the text after the rebuild; do not include this changed map in
   the baseline frame measurements.

For a 60 fps acceptance claim, continuously moving intervals should generally fit the
16.67 ms frame budget and look smooth. On a 120 Hz display, record the actual 8.33 ms
presentation cadence separately; 60 fps does not imply every 120 Hz refresh was filled.
Report p95, maximum, any gaps of 100 ms or more, and the visible result. Inspect the
mid-pinch scene arrival and live-resize peaks individually, even when the overall p95
passes. If a visible hitch remains, attach the trace and exact interaction to a follow-up
issue rather than describing the whole run as smooth. Repeat on an M2 Air when available.

## Record before closing

| Check | Result required |
|---|---|
| Release engine and optimized app | Commit, build log and flags |
| Offscreen 10m and 1M points | Raw logs and the README measurements |
| 60 Hz real trackpad | Frame log, visible result and trace |
| 120 Hz display | Same, or explicit unavailable hardware |
| Rebuild and live resize | Individual hitch review and follow-up if needed |
| M2 Air | Measurements, or explicit unavailable hardware |

The gate noise/runtime task is already documented in the #114 comments and #120/#133:
interleaving base/head replaced the noisy sequential comparison. Hosted GitHub Actions
need not be rerun to repeat that historical check; local CI handles current regression
gates while the Actions budget is unavailable.
