# iOS apps: Reader and iPad authoring (milestone 22) — status and handover

**2026-12-31.** [Milestone 22](https://github.com/johnymontana/better-cartography/milestone/22),
"iOS apps — Reader and iPad authoring", adds two apps. **Better Cartography Reader** is a free
universal app that opens a *published map*: a self-contained baked file written by the Mac or
iPad app. It does not link the engine. **Better Cartography** for iPad is an authoring app on
the same Rust engine as the Mac app, at full parity with it, delivered in phases. The owner
decided both on 2026-12-31 and handed implementation to a coding agent that runs on the owner's
Mac. This file is written for that agent.

Read [AGENTS.md](../AGENTS.md) first, then this file, then
[ADR 0019](adr/0019-iphone-reader-and-ipad-authoring.md) and
[the roadmap](design/ios-roadmap.md). The execution index is
[#1500](https://github.com/johnymontana/better-cartography/issues/1500).
[The handover of 2026-12-31](handover-2026-12-31.md) covers the other streams and the
development Mac.

GitHub issues and pull requests are the source of truth. This file records what the owner
decided, what the engine-on-iOS proof reported, what it did not show and what waits for the
owner. Nothing below is claimed beyond what was run, and a result that only the proof's own
notes report is labelled as such.

## State on 2026-12-31

| | State |
|---|---|
| Decisions | The owner answered two rounds of questions on 2026-12-31. The answers are fixed; they are listed below and on #1500. |
| Records | ADR 0019, the design contracts, the roadmap, the `PLAN.md` and `AGENTS.md` amendments and this file: branch `ios/records`, pull request #1503. It is merged to main before implementation starts. Main was `5434f1fc8` when this was written. |
| GitHub | Milestone 22, label `area:ios`, index #1500. Slices are filed in the milestone from the roadmap once these documents are reviewed; the owner authorized the filing. |
| Engine on iOS | A proof, in progress on branch `ios/engine-spike`, draft pull request #1501. Its stage notes report, and nobody has independently re-verified, that the native libraries pass a smoke probe in the simulator, that the engine builds a simulator static library and an XCFramework, that Rust tests run in the simulator, and that a probe with DuckDB spatial linked statically runs there. No engine frame has been drawn on iOS: the engine has not been linked into the host app and run. The work stopped at that point for the handover. Where this row and *The engine on iOS* below differ, this row wins. |
| Product code | None. There is no Reader, no iPad app and no published-map writer yet. |
| Review | `AGENTS.md`, `PLAN.md` and the handover pointer were read against the owner's decisions before they were committed. ADR 0019, the two design contracts, this file and the feasibility record were written from the final designs the same day; treat a contradiction between them as a defect to fix, not as a decision. |
| Devices | Nothing has run on a device. No signing identity is installed on the development Mac, and its only simulator runtime on 2026-12-31 was iOS 26.5. |

## What the owner decided

The owner answered these in person on 2026-12-31, in two rounds; the second overrides anything
that differs. They are fixed: do not reopen them.

| Topic | Decision |
|---|---|
| **Reader** | |
| Two apps | Two separate apps, not one: a reader and an iPad authoring app. |
| Audience and price | The Reader is free, with no purchase path. It is for the cartographer and for anyone a map is sent to. It opens a self-contained published map, not the `.bcarto` project, and needs no project data and no licence. |
| First release | All four are required: (a) offline pan and zoom, sharp at any zoom, with no network; (b) GPS position on georeferenced maps, for field use; (c) legend, layer toggles, and tap a feature to see its name and attributes; (d) notes and tracks that return to the authoring app (pins, a recorded track, review notes). |
| Layer toggles | Author-chosen groups. The published map is a baked artifact; when publishing, the author picks which groups a reader can switch on and off. The Reader does not run the full engine. |
| Devices | Universal: one app with proper layouts for iPhone and iPad. The iPad authoring app also opens published maps. |
| Name | "Better Cartography Reader", `com.bettercartography.reader`. |
| **iPad authoring** | |
| Scope | Full parity with the Mac app, in phases: P1 open, style and labels → P2 page layout and export → P3 data acquisition and terrain → P4 the local assistant where the iPad has enough memory. |
| Assistant | None in P1 to P3. P4 uses Apple's on-device system model only. MLX models are considered only after measurement on real iPads. Local-only inference ([ADR 0004](adr/0004-foundation-models-agent-runtime.md)) is unchanged. |
| Documents | iCloud Drive from day one: projects open directly from iCloud Drive on Mac and iPad in the first iPad release. The large-database sync test comes before anything else in the iPad track, and the release waits on it. Files and AirDrop also work. |
| Desktop basis | Studio v1 (Workbench, Drawing Board, Proof Room). Studio UI is active again by owner statement of 2026-12-31. |
| Pricing | Decided later. Free and ungated in TestFlight. Pricing is an open gate before any App Store release. |
| Name | "Better Cartography", `com.bettercartography.ipad`. Two App Store records. |
| **Platform** | |
| Minimum OS | 27.0 for both apps (iOS 27.0 and iPadOS 27.0), matching the macOS 27 rule ([ADR 0006](adr/0006-macos-27-apple-silicon.md)). The proof's use of the iOS 26.5 runtime is a stopgap. |
| Sources and licence | Under `app/`, proprietary like the Mac app; no Apache-2.0 reader. CI path rules change so that iOS-only changes do not start the two-hour macOS App job. |
| GEOS | An embedded dynamic framework, as on the Mac ([ADR 0007](adr/0007-monorepo-split-licensing.md) unchanged). The proof may link it statically only as a shortcut. |
| Signing | TestFlight and the App Store are available under the owner's Apple Developer Program membership. The owner supplies the team ID when device builds start. Until then work is verified in the simulator. |
| **Process** | |
| Milestone | One milestone with one index issue and three tracks, each with its own slice prefix: foundation (engine on iOS and shared code), publish and reader, iPad. |
| Scheduling | Independent of the M3.1 to M7 sequence, like Studio UI; the order of the other milestones is unchanged. Design, ADR, roadmap and a proof that the engine builds and renders on iOS come first, then feature slices. |
| #420 and #86 | The #420 admission gates are waived for the iOS apps (2026-12-31). #86 is superseded by this milestone; its document-safety tasks are carried into slices. |
| Review and merge | iOS slices follow the standing rule: one correctness review, the orchestrating agent adds `approved`, the merge queue merges. |
| Handover | Implementation goes to a new coding agent that runs locally on the owner's Mac. The records pull request is merged to main first. |

## Where things are

| What | Where |
|---|---|
| Milestone | [22, "iOS apps — Reader and iPad authoring"](https://github.com/johnymontana/better-cartography/milestone/22) |
| Index | [#1500](https://github.com/johnymontana/better-cartography/issues/1500): the owner decisions, the state, the task list and the draft acceptance. Labels `area:ios`, `type:epic`, `needs-human`. |
| Label | `area:ios`, on every issue and pull request of the milestone. |
| Records | Branch `ios/records`, pull request #1503. |
| Decision record | [ADR 0019](adr/0019-iphone-reader-and-ipad-authoring.md), with dated amendments to ADRs 0006, 0007, 0008, 0011 and 0012 and to `PLAN.md`. |
| Design contract | [`docs/design/ios.md`](design/ios.md): both apps, with the decision and requirement ids. |
| Published-map format | [`docs/design/published-map.md`](design/published-map.md): the `.bcmap` and `.bcfield` files. |
| Roadmap | [`docs/design/ios-roadmap.md`](design/ios-roadmap.md): the three tracks, the slices with their ids, dependencies and gates. Slices are filed from it. |
| Engine proof | Branch `ios/engine-spike`, draft pull request #1501. Built on main `400cf1343`. It is evidence and a source of changes, not a slice: production slices take its changes piece by piece (see *What is ready next*). |
| Proof snapshots | Branch `ios/engine-spike-checkpoint`: pushed snapshots of the proof's working tree, taken while it ran. The first is `fd60fd37c` (21:50 MST); later ones sit on top. Not for review. Use it only for something `ios/engine-spike` lacks. |
| Worktrees on the development Mac | `.claude/worktrees/ios-records` and `.claude/worktrees/ios-engine-spike`. The second holds the proof's git-ignored build products. |
| Related issues | #86 (iPad discovery, superseded), #420 (admission gates, waived), #72 (the Mac's static native dependencies, which share the native manifest: PL-D4), #1296 (Studio Q06: no file under `app/Sources` moves before it closes, PD-03), #95 (the Skia typeinfo patch), #731 (triage). |

Decision and requirement ids are used as the designs define them: `RD-D*`, `RD-*` and `PM-*`
for the published map and the Reader, `PD-D*` and `PD-*` for the iPad app, `PL-D*` and `PL-*`
for the platform. Spikes are `S1` to `S12` (published map and Reader), `S-…` (iPad) and `SP-…`
(platform). Slice ids come from the roadmap and are not repeated here.

Slices carry one of three prefixes: `[iOS F nn]` foundation, `[iOS R nn]` publish and reader,
`[iOS P nn]` iPad (PL-D30).

ADR 0019 fixes the layout: both apps under `app/iOS/` with one xcodegen spec, iOS-only scripts
under `scripts/ios/`, the native manifest and build script under `deps/native/` (PL-D18, PL-D4).
None of it is on main. The proof's `app/iOS/EngineSpike`, `app/project-ios-spike.yml` and
`deps/ios/` are the proof's own files and do not follow that layout.

## The engine on iOS: what the proof shows

The engine on iOS is on the iPad critical path only. The Reader decodes a baked published map
in Swift and links no Rust (RD-D1, PL-D1), so nothing in this section can delay the Reader.

**Claim level.** Everything in this section is reported by the stage notes written while the
proof ran on the development Mac. This section summarises them in full; the notes and their
logs are not in the repository. No second party has repeated any of it. All of it is stopgap
evidence in the sense of PL-50: minimum iOS 26.0, the iOS 26.5 simulator runtime, PROJ 9.9.0,
static GEOS and a copy of Homebrew's `proj.db`. It is rerun in the production configuration
before a slice cites it.

The proof ran in stages. Four have notes: the native libraries, the engine source, the host app
and running in the simulator. A fifth, linking DuckDB spatial statically, was still running when
this was written and had no note; its files are on the branch, and where it ended is in *State
on 2026-12-31*.

### Reported by the four stage notes

| Stage | Reported |
|---|---|
| Native libraries | GDAL 3.13.1, PROJ 9.9.0, GEOS 3.14.1 and libtiff 4.7.1 build as static arm64 libraries for the simulator from hash-checked source archives, by one script. A probe linked with only `pkg-config --static --libs gdal geos` ran to `native-smoke: PASS` in the iPhone 17 Pro simulator (iOS 26.5): 50 GDAL drivers with the 15 required ones present, a Float32 DEFLATE GeoTIFF round trip through GTiff and VRT, a GeoPackage with its R-tree, one GEOS buffer, and one PROJ transform equal to the Mac's `cs2cs` 9.9.0 within 1 mm. The only dynamic libraries are the SDK's (sqlite3, expat, xml2, iconv, z, c++, System). A clean rebuild gave byte-identical object files. The device prefix builds by the same script and passes the same archive check; the probe links for it and did not run. |
| Engine source | Every workspace crate type-checks for `aarch64-apple-ios-sim` and `aarch64-apple-ios` against the real prefixes. `scripts/build-engine-ios.sh` builds a release `libcarto_ffi.a` for the simulator (2.67 GB, LTO off, 16 codegen units) that contains GDAL, PROJ, GEOS, libtiff, Skia and the bundled DuckDB and no curl symbol, generates the Swift bindings from it, and packages `CartoEngineFFI.xcframework`. Bindings generated from the iOS archive are byte-identical with those from the host dylib. On the host, `cargo fmt`, Clippy for the workspace and the tests of the touched crates pass (599 in `carto-data` and `carto-terrain`; 88 selected in `carto-session` and `carto-ffi`; 4 for the iOS modes run on the host). |
| Skia | The typeinfo patch of #95 runs for iOS: 90 private externals localized and none left in the simulator archive, with the same 894 `C_*` exports as the macOS archive. |
| Rust tests in the simulator | Test executables link for the simulator and run under `xcrun simctl spawn`. `carto-terrain`: 179 passed, 0 failed. `carto-data` unit suite with the data directories set: 257 passed, 63 failed (40 need spatial, 17 need an HTTP transport, 4 need GDAL's network drivers, 2 PROJ-dependent and not investigated). `carto-session`, filtered to `job_cancel::`, `publication::` and `package_io::`: 36 passed, 16 failed (11 need a live cancel endpoint, 5 need spatial); all 11 `publication::` tests pass, including the `renameatx_np` swap. |
| Host app | `app/iOS/EngineSpike` builds in two forms. The host-only form uses a stand-in engine and runs on the iPhone 17 Pro and iPad Pro 11-inch (M5) simulators: the sample is copied to Documents and a Metal frame (a flat colour) is presented under the overlay. It proves the shell and nothing about the engine. The engine-linked form builds and links against the XCFramework with no undefined symbol and launches on the iPhone 17 simulator; the engine then refuses `initializeBundledRuntime` and `openPackage` with its own message, because spatial is not linked. |
| macOS unchanged | The package manifest's macOS linker settings are identical and in the same order, and a macOS executable built through the new manifest links and runs. The Mac app itself was not built. |

### Not shown when those notes were written

- **DuckDB spatial is not linked.** The bundled DuckDB carries only `core_functions`, `json` and
  `parquet`, and an iOS process cannot load an extension file. Every database open fails with
  "this build expects DuckDB's spatial extension to be linked into the engine and loaded when a
  database is created, but it is not loaded".
- **No HTTP transport.** The iOS SDK has no libcurl. Every request fails with "network transport
  is not available in this build". GDAL's own network paths (`/vsicurl/`, remote PMTiles, XYZ
  tiles) are a separate gap and fail with GDAL's error, not the engine's.
- **No map has been drawn by the engine on iOS.** Nothing that needs a database ran: runtime
  initialisation, opening a package, layer queries, vector drawing, labels and fonts, terrain.
  The one frame the engine returned is a diagnostic: with `--sample empty --skip-runtime-init`
  the engine-linked app draws the engine's untitled, empty document, a uniformly white frame.
  That exercises the link, UniFFI's checks and the Skia-to-Metal path into an iOS drawable. It
  is not a map and must not be cited as a render proof.
- **Nothing at 27.0.** Every artifact targets iOS 26.0, because only the 26.5 runtime was
  installed.
- **Nothing on a device.** No device engine library was built; the device prefix and the
  type-check are all there is.
- **Not run:** the iPad simulator with the real engine; pan and pinch (simctl cannot inject
  touches and no GUI was driven); the Mac app and `make app-test` against the two-slice
  XCFramework; `make test` and the benchmarks in the proof's worktree; the iOS jobs of any CI.

### Files

On `ios/engine-spike`. "New" marks files the proof adds; the rest are edits to existing files.

| Area | Files | What |
|---|---|---|
| Apple gates | `engine/crates/carto-data/src/terrain/range_vsi.rs`, `engine/crates/carto-session/src/{publication,package_io,job_cancel}.rs`, `engine/crates/carto-session/src/job_cancel/tests.rs`, `engine/crates/carto-ffi/src/package.rs` | `target_os = "macos"` becomes `target_vendor = "apple"` for `libc::stat`, `renameatx_np`, `getpeereid`, `SO_NOSIGPIPE` and `sun_len`. Two branches that did not type-check off macOS and Linux are restructured. The cancel socket's root is the process temp directory on iOS, and a root too long for `sockaddr_un` is refused up front. |
| Memory probe | `engine/crates/carto-terrain/src/provider.rs`, `engine/crates/carto-render/src/metal/submission.rs` | `hw.memsize` on every Apple target. Desktop caps left in place and marked. |
| No libcurl | `engine/crates/carto-data/build.rs`, `engine/crates/carto-data/src/http.rs`, `engine/crates/carto-data/src/terrain/http.rs` | On iOS: no libcurl probe, no `http_shim.c`, cfg `carto_no_http_transport`, Rust stand-ins that refuse. `CARTO_NO_HTTP_TRANSPORT=1` selects the mode on the host for tests. |
| Linked extensions | `engine/crates/carto-data/src/{runtime,db,provider_connection}.rs`, `engine/crates/carto-data/Cargo.toml`, `build.rs` | A third runtime mode, cfg `carto_duckdb_linked_extensions` (every iOS target, or the feature `linked-duckdb-extensions`): no `INSTALL`, no `LOAD`, no extension file, and each connection checks `duckdb_extensions()` for a loaded `spatial`. The contract is in the module docs of `runtime.rs`. |
| Skia | `vendor/skia-bindings/build_support/binaries_config.rs`, `vendor/skia-bindings/build.rs`, `vendor/skia-bindings/PATCH.md` | The localize step runs for `*-apple-ios*`; the from-source fallback is refused for iOS. |
| Terrain | `engine/crates/carto-terrain/src/executor/metal.rs`, `engine/crates/carto-terrain/tests/executor.rs` | No behaviour change; a test that `Auto` runs on the CPU where Metal is not built. |
| Targets | `engine/.cargo/config.toml` (`IPHONEOS_DEPLOYMENT_TARGET = "26.0"`), `rust-toolchain.toml` (two iOS targets), `scripts/check-deployment-target.sh` (an optional iOS group) | |
| Engine build | `scripts/build-engine-ios.sh` (new) | `scripts/build-engine.sh` is untouched. |
| Native build | `deps/ios/build-native.sh`, `deps/ios/smoke-native.sh`, `deps/ios/smoke/native-smoke.c` (new); `.gitignore` gains `deps/ios/out/` | |
| Swift package | `app/Packages/CartoEngine/Package.swift` | `platforms: [.macOS("27.0"), .iOS("26.0")]`; the macOS linker settings become macOS-only; iOS links only SDK frameworks and libraries. |
| Host app | `app/project-ios-spike.yml`, `app/iOS/EngineSpike/` (new): `project-host-only.yml`, `Info.plist`, `Config/EngineSpike.xcconfig`, eleven Swift files under `Sources/`, `scripts/stage-inputs.sh`, `scripts/run-in-simulator.sh` | Bundle ids `com.bettercartography.spike.ios-engine` and `….hostonly`. |
| DuckDB spatial stage, in progress, no note | `deps/ios/build-duckdb.sh`, `deps/ios/duckdb/extension_config.cmake`, `deps/ios/patches/duckdb-spatial/` (three patches and a README), `deps/ios/smoke/duckdb-smoke.c`, `engine/crates/carto-data/examples/spatial_probe.rs` (new), with further edits to `carto-data`'s `Cargo.toml`, `build.rs` and `runtime.rs` and to `scripts/build-engine-ios.sh` | It builds spatial against the engine's own GDAL, PROJ and GEOS, the third candidate in PL-D9's order. That does not settle PL-D9, which asks for the candidates to be tried in order against six criteria. |

### Reproduce

From the root of a checkout of `ios/engine-spike`. Needs Xcode with the iOS SDK; `cmake`,
`ninja`, `pkg-config` and `xcodegen` on `PATH`; a booted simulator for the steps that run. The
headers of the build scripts are the reference for options and environment. Steps 1 and 2 to
6 are the stage notes' commands. Step 1b belongs to the DuckDB stage, which has no note: the
engine build script on the branch now refuses to run without its output.

```sh
# 1. Native prefix: tiff proj geos gdal pc notices check. Output under deps/ios/out (ignored).
deps/ios/build-native.sh iphonesimulator
deps/ios/smoke-native.sh iphonesimulator     # links the probe, runs it with xcrun simctl spawn
deps/ios/build-native.sh iphoneos            # device slice
deps/ios/smoke-native.sh iphoneos            # link only

# 1b. Static DuckDB with spatial linked in, built against that prefix (DuckDB stage).
deps/ios/build-duckdb.sh iphonesimulator     # steps: sources build merge check smoke

# 2. Engine library, Swift bindings and XCFramework for the simulator.
CARTO_CARGO_JOBS=6 nice -n 10 scripts/build-engine-ios.sh
#    Options: --device | --device-only | --debug | --no-package | --no-macos | --check | --print-env
CARTO_CARGO_JOBS=6 nice -n 10 scripts/build-engine-ios.sh --check                # type-check, simulator
CARTO_CARGO_JOBS=6 nice -n 10 scripts/build-engine-ios.sh --device-only --check  # type-check, device

# 3. Host gate for the touched crates, and the iOS code paths on the host.
cd engine
cargo fmt --all --check
nice -n 10 cargo clippy --workspace --all-targets --locked -j 6 -- -D warnings
nice -n 10 cargo test --locked -j 6 -p carto-data -p carto-terrain
nice -n 10 cargo test --locked -j 6 -p carto-session -p carto-ffi --lib -- \
  job_cancel publication package_io copy_open_publishes
CARTO_NO_HTTP_TRANSPORT=1 nice -n 10 cargo test -p carto-data --features linked-duckdb-extensions \
  --lib --locked -j 6 -- a_build_without_a_transport a_bundle_for_linked linked_extensions_are_checked
cd ..

# 4. Inputs for the app. Run after step 2: it inspects the XCFramework's iOS archive.
app/iOS/EngineSpike/scripts/stage-inputs.sh \
  --tetons <Tetons.bcarto prepared with the prefix's PROJ> \
  --carto <a host carto binary> --natural-earth <testdata/natural-earth>

# 5. Project and app, engine-linked.
(cd app && xcodegen generate --spec project-ios-spike.yml)
(cd app && nice -n 10 xcodebuild -project EngineSpikeIOS.xcodeproj -scheme EngineSpike \
  -configuration Debug -sdk iphonesimulator -destination 'generic/platform=iOS Simulator' \
  -derivedDataPath build/ios-spike -jobs 8 build)

# 6. Run headless. Exit 0: the app printed "SPIKE first-frame ok <ms>". Exit 1: "SPIKE error …".
app/iOS/EngineSpike/scripts/run-in-simulator.sh --out app/build/ios-spike-run/vector \
  -- --sample vector --probe
app/iOS/EngineSpike/scripts/run-in-simulator.sh --out app/build/ios-spike-run/tetons \
  -- --sample tetons --probe
# Diagnosis only: no package, no runtime initialisation, the engine's empty document.
app/iOS/EngineSpike/scripts/run-in-simulator.sh --device "iPhone 17" \
  --out app/build/ios-spike-run/engine-empty -- --sample empty --probe --skip-runtime-init

# Host-only form (no engine; proves nothing about the engine).
(cd app/iOS/EngineSpike && xcodegen generate --spec project-host-only.yml)
(cd app/iOS/EngineSpike && nice -n 10 xcodebuild -project EngineSpikeHostOnly.xcodeproj \
  -scheme EngineSpikeHostOnly -configuration Debug -sdk iphonesimulator \
  -destination 'generic/platform=iOS Simulator' \
  -derivedDataPath ../../build/ios-spike-hostonly -jobs 8 build)
app/iOS/EngineSpike/scripts/run-in-simulator.sh --host-only -- --sample vector --probe

# Deployment targets.
bash scripts/check-deployment-target.sh
```

Notes on the steps:

- **Rust tests in the simulator.** The proof used a small helper that is not in the repository.
  It runs `cargo test --locked -j 6 --target aarch64-apple-ios-sim <selection> --no-run
  --message-format=json` from `engine/` under the environment that
  `scripts/build-engine-ios.sh --print-env` prints, takes each test executable from the JSON,
  and runs it with `xcrun simctl spawn booted <executable> [filters]`, with
  `SIMCTL_CHILD_PROJ_DATA` and `SIMCTL_CHILD_GDAL_DATA` set to `share/proj` and `share/gdal` of
  `deps/ios/out/prefix/iphonesimulator-arm64`.
- **The Tetons sample must match the prefix's PROJ.** The proof staged a copy prepared on the
  development Mac with Homebrew PROJ 9.9.0, kept at
  `app/build/ios-spike-inputs/Samples-proj-9.9.0/Tetons.bcarto` in the proof's worktree
  (git-ignored). To make one, run `python3 scripts/prepare-beta-sample.py` with a host build
  that links the same PROJ. `stage-inputs.sh` warns on a mismatch, and fails with `--strict`.
- **`--carto` and `--natural-earth`** are needed for the vector sample only while the checkout
  has no host `carto` and no fixtures (`make fixtures`).
- **`run-in-simulator.sh`** boots the device if needed, installs, launches, waits for the
  verdict line, takes `screen.png` and writes `stdout.txt`, `stderr.txt` and `oslog.txt` to
  `--out`. Exit 3 is no verdict within the timeout, 4 a crash, 2 a usage error. `first-frame ok`
  means a settled, non-stale frame was presented; it does not say the map is right. Under
  `--probe`, `SPIKE frame-pixels … distinct-colours=1` means the frame is flat.
- **Order.** `build-engine-ios.sh`, then `stage-inputs.sh`, then `xcodegen`, then `xcodebuild`,
  then `run-in-simulator.sh`. Rerun `stage-inputs.sh` after every engine rebuild.
  `scripts/build-engine.sh` rewrites the XCFramework with the macOS slice only; run
  `scripts/build-engine-ios.sh` after it to put the iOS slice back.

### Shortcuts marked `SPIKE(ios)`

`grep -rn 'SPIKE(ios)'` on the branch lists them. In its working tree late on 2026-12-31:

| File | Shortcut |
|---|---|
| `deps/ios/build-native.sh` | PROJ 9.9.0 instead of the 9.8.1 pin; the shipped `proj.db` is a copy of Homebrew's; GEOS static; no WebP, zstd or JPEG-in-TIFF codecs; no network drivers; the PROJ and libtiff source hashes are recorded only in the script. |
| `deps/ios/build-duckdb.sh` | Pins live in the script, not in the dependency manifest; the shared PROJ and GDAL for spatial are undecided; the three patches have not been put to the upstream project. |
| `engine/crates/carto-data/build.rs`, `src/http.rs`, `src/terrain/http.rs` | Stand-ins for the libcurl shim that refuse every request. |
| `engine/crates/carto-terrain/src/provider.rs`, `engine/crates/carto-render/src/metal/submission.rs` | The process terrain budget (512 MiB or a quarter of RAM) and the submission allowances are desktop values. |
| `engine/crates/carto-terrain/src/executor/metal.rs` | iOS uses the CPU stand-in although it has Metal. |
| `engine/crates/carto-session/src/job_cancel.rs` | A container temp directory is too long for a socket address, so cross-process cancellation is off on a device. |
| `app/iOS/EngineSpike/Sources/HostOnly/HostOnlyEngine.swift`, `app/iOS/EngineSpike/project-host-only.yml` | The stand-in engine and its duplicate project settings. |

The host app has further shortcuts that carry no marker: no `.bcarto` document type, no
document browser, save, undo or jobs, no handling of backgrounding or memory pressure, samples
recopied on every launch, ad-hoc signing with no team.

### Known gaps against the decisions

| Gap | In the proof | Decided or planned | What closes it |
|---|---|---|---|
| DuckDB spatial | Not linked in the four noted stages. | DuckDB v1.5.6 built statically with spatial as a linked extension, under the linked runtime mode (PL-D8, PL-D10). Which GDAL and PROJ spatial uses is decided by evidence (PL-D9). | PL-13 to PL-18 pass in the simulator, including a typed DuckDB error reaching the caller and the `ST_Transform` parity table. |
| HTTP transport | None. | A host transport: a UniFFI callback implemented with `URLSession`; never a static curl (PL-D11). iPad P1 and P2 need no network; P3 does. | PL-19, and the transport slice before P3. |
| 26.0 against 27.0 | 26.0 in the engine configuration, the native libraries, the package manifest and the proof's specs. | 27.0 for every artifact in one equality group (owner decision, PL-D3, PL-03). | The iOS 27 runtime is installed and everything is rebuilt and rerun at 27.0 (PL-50). |
| GEOS | Static: `libgeos.a` and `libgeos_c.a` inside `libcarto_ffi.a`. | One embedded, signed dynamic framework that static GDAL and spatial resolve against; no static fallback (owner decision, PL-D7, PL-12). Not yet shown to link (SP-3). | `otool -L` lists the framework and no GEOS object code is in the engine archive or the app binary. |
| PROJ version | 9.9.0, the development Mac's Homebrew version. | 9.8.1, the audited pin ([ADR 0009](adr/0009-versioned-terrain-contracts.md), `deps/preview/native-dependencies.json`). | The prefix is rebuilt with 9.8.1 and reports it at run time (PL-09). |
| `proj.db` identity | A copy of Homebrew's 9.9.0 file. The file the build generates differs from it in two bytes: the SQLite header field at offset 96 that records the version of the SQLite library that wrote it. So two correct builds give two hashes. | One canonical `proj.db`, the one in the pinned PROJ 9.8.1 bottle, checked at build and at launch (PL-D5, PL-07, PL-08). Its size and hash are not recorded yet (SP-8). | The manifest pins the file and the launch check refuses any other. |
| Terrain pins | A terrain layer opens only with the PROJ version and `proj.db` SHA-256 that prepared it (`engine/crates/carto-data/src/terrain/projection.rs`). The proof ships 9.9.0 so that a sample prepared on the development Mac opens; a sample prepared under 9.8.1 is refused by it, and the reverse. | Fixtures prepared under 9.8.1; a mismatch shown as relief unavailable with the reason (PD-32). Pinning developer Macs is an owner decision. | A sample prepared under 9.8.1 draws relief on a 9.8.1 iOS build. |
| Codecs | libtiff has Deflate, LZW, PackBits, PixarLog, CCITT and LogLuv. GDAL has no WebP, zstd or LZMA. A GeoTIFF compressed with JPEG, WebP, zstd, LZMA or LERC does not open. | zstd, xz, libwebp, libjpeg-turbo and libpng built into the prefix, and a codec matrix run on the Mac and in the simulator (PL-D6, PL-10). | The matrix passes on both. |
| PROJ grids | None shipped. The Tetons sample records none. | None in P1, refused by name (PL-11). How grids reach an iPad is an owner decision. | The owner decides before P1 reaches TestFlight. |
| Memory and terrain | Desktop caps; CPU relief only. | A process resource profile passed once before the first engine starts (PL-D14, PD-D18); Metal terrain kernels before P3 (PL-D16, PD-D29). | PL-22 to PL-25, measured on a device. |
| Deployment-target check | The proof's version skips an iOS entry it cannot parse. | One equality group with no skip-if-absent (PL-D3). | PL-03. |

## What is ready next

In the order that unblocks the most. Slice ids, dependencies and acceptance are in
[the roadmap](design/ios-roadmap.md); this list gives only the order and what "done" looks
like. Two paths are independent: the published map and the Reader need no engine on iOS; the
iPad app needs it.

1. **Records.** #1503 is on main. Done when every slice in the roadmap has
   an issue in milestone 22, #1500 lists them in dependency order, #86 is closed as superseded
   with its document-safety tasks mapped to slices, and #420 carries the dated waiver. File a
   slice that has no issue from the roadmap's text.
2. **Design package.** Runnable SwiftUI concept apps for the Reader and the iPad app in
   `design/ios-v1`, with `--demo <state>` states and captured boards, by the method of
   `design/native-v0.2` and `design/studio-v1`. Done when every Reader screen and every P1
   iPad board exists, so that each UI pull request can name its board (RD-31, PD-37).
3. **Engine on iOS.** First the CI classification, so that an iOS-only pull request runs Guard
   and takes no Mac slot; it lands before any file exists under `app/iOS/` (PL-D20,
   PL-D32, PL-33). Then finish the proof: spatial linked and a sample with data drawn in the
   simulator. Then repeat it in the production configuration: the iOS 27 runtime, a 27.0
   minimum, PROJ 9.8.1 with the canonical `proj.db`, GEOS as a framework, the Mac's codecs.
   Then take the proof's changes into slices: toolchain and Apple gates, the native manifest
   and build script shared with #72, static DuckDB with spatial, packaging, the app scaffold,
   engine tests in the simulator, the resource profile. Done when a tester opens the Tetons
   sample in the iPad simulator and sees it drawn by the same engine as the Mac, and the golden
   subset runs there with a required number of comparisons (PL-D23, PL-38, PL-39).
4. **Publish step on the Mac.** Engine first, CLI before UI: the published-map writer and a
   reference reader in the engine, conformance fixtures and a hostile corpus, then the Mac's
   Publish UI with its check, findings, recipient preview and Outdated state (PM-01 to PM-30).
   Format 1.0 is frozen once, after spikes S1, S2, S5 and S10 and the owner's answers on
   sharpness, rights and file names. Done when the CLI writes a valid file for the Tetons view,
   the Natural Earth world and a page fixture, and the reference reader renders, locates and
   identifies over it.
5. **Reader.** In the order of the four requirements: open and pan offline, position, tap a
   feature and legend, toggle groups, then notes and tracks with their return to the Mac, then
   hardening and submission (RD-01 to RD-31). It needs engine-made fixtures, its boards and the
   CI classification, not the engine on iOS. TestFlight needs the owner's team ID.
6. **iPad P1 to P4.** The iCloud sync test is first (PD-D11, gate G5): the harness and the
   protocol are agent work, the run needs the owner's team ID, a Mac and an iPad. Then the
   foundations both hosts share: contract tests on the Mac and one edit core (PD-D4), the
   identity policy (PD-D10), the capability overlay (PD-D23). P1, open, style and labels, is
   the first TestFlight build, after gates G0 to G4 and a passing strategy for G5. P2 page
   layout and export, P3 data acquisition and terrain, and P4 the assistant follow in that
   order, each behind the previous phase's gate.

Prepared for the owner rather than done by an agent: every device step (the sync test run, the
memory measurement, GPS and background track recording), signing, the App Store records, the
export-compliance answer and pricing.

## Decisions waiting for the owner

These are the open questions of the three designs, with each design's recommendation. They are
not decided. They are numbered as in [ADR 0019](adr/0019-iphone-reader-and-ipad-authoring.md),
*Open owner decisions*; this table adds what each one blocks. Fixed decisions are under *What
the owner decided* and are not repeated.

**Published map and Reader**

| | Decision | Recommendation | Blocks |
|---|---|---|---|
| 1 | Does "sharp to a stated depth" meet requirement (a)? A baked raster is sharp, by default, to 4× magnification on a 3× phone, and the Reader stops at 8×; relief is limited by the DEM and engine caps. True any-zoom sharpness needs a later, optional vector plane (RD-D29). | Accept in writing. Otherwise: a higher default density (sharp to 6×, about 2.25 times the bytes), or wait for the vector plane, which depends on the foundation track. | The format freeze and every publish and Reader feature slice. |
| 2 | Which data-rights classes gate a published map, and does a credit line drawn permanently by the Reader count as visible attribution (RD-D14, RD-D15, PM-17)? | `Printing(credits)` for pixels the engine renders from data; `Redistribution` for attribute values, titles and label strings; both for a tile service's own pixels; accept the Reader-drawn line. Confirm with counsel. | Coding the publish rights gate as final. |
| 3 | Cut lines for the first App Store release: ladder view sheets in the publish UI, photos on notes, GPX export from the Reader. | Hold ladder sheets in the UI until spike S1 shows acceptable sizes; photos only if the field-data work is on schedule; GPX export in 1.1. | The scope of the publish UI and field-data slices. |
| 4 | Which sample maps ship inside the Reader, and are their rights cleared? | A Natural Earth world map and the Tetons sample, both from public-domain sources; nothing made from restricted sources. | The Reader's submission. |
| 5 | The wording that says the position dot is an aid, not a navigation instrument. | One plain sentence on the Position sheet and in the store text: the position depends on the phone's location accuracy and the map's registration, and must not be the only means of navigation where safety depends on it. | The Position sheet and the store text. |
| 6 | File names and type identifiers: `.bcmap` as `com.bettercartography.bcmap`, `.bcfield` as `com.bettercartography.bcfield`. | Confirm. They follow `com.bettercartography.bcarto.project` and cannot change after the first release. | The format freeze and the type declarations. |
| 7 | Onward sharing is advisory only, with no encryption or enforcement, and the file may carry an author-typed hint on where to return field data. | Accept both. | Two manifest fields of format 1.0. |
| 8 | The default opener of a published map on an iPad with both apps. | The Reader, at owner rank; the iPad app imports the type at alternate rank (RD-D30). | The type declarations of both apps. |

**iPad authoring**

| | Decision | Recommendation | Blocks |
|---|---|---|---|
| 9 | Hardware floor and document envelope of the first release (PD-D26). | The iPad design: M1 or later with 8 GB, database up to 2 GB qualified. The platform plan: fix the floor only after a device is measured (SP-4), because an App Store update cannot narrow the supported devices; TestFlight only until then. | The first App Store release; the memory budgets of gate G3. |
| 10 | iCloud container: does the iPad app get an app-named container shared with the Mac, under what name, and when does the Mac join? | The designs differ. The iPad design (PD-D7): open in place from folders the user chooses, no container in the first release. The platform plan (PL-D25): one container, `iCloud.com.bettercartography`, from the first document slice, with the Mac on ordinary iCloud Drive folders until it has a provisioning profile that carries iCloud. | The iPad app's entitlements and the set-up of the sync test. |
| 11 | If whole-package replacement fails the sync rule even with the database carried forward, may saves on file-provider locations write `project.json` and `manifest.json` in place, relying on per-file atomic renames and the consistency stamp (PD-D12)? | Yes, on file-provider locations only and after the sync test shows it passes; local storage keeps whole-package replacement. | The save strategy of the iPad document layer; gate G5. |
| 12 | May the Mac's document identity registry stop forking and writing identity into a package at open, and adopt the shared location-plus-digest policy (PD-D10)? It changes a Mac document-safety contract (#496, #521). | Yes, for all locations. | P1: no iPad build reaches a tester before it. |
| 13 | Under touch, are committed view changes (pan, zoom) on the Undo stack (PD-D30)? | Not on iPad; then enable the three-finger undo gestures on the canvas. | Those gestures. |
| 14 | Fonts: may users add font files, and may the app bundle fonts? | User-added fonts registered for the process; bundle only redistributable fonts that the samples need; always report substitutes. | Font handling in P1. |
| 15 | How PROJ grids reach an iPad. The Mac release carries the whole PROJ data directory, about 775 MB on the development Mac. | None in P1, refused by name (PL-11). Decide before P1 reaches TestFlight, once grid use in real documents is counted. | P1 in TestFlight. |
| 16 | Is opening published maps required in the first TestFlight build of the iPad app? | No; by App Store release. | The scope of that build. |
| 17 | Pricing of the iPad app. | None. The designs make no recommendation. | Any App Store submission of the iPad app. |
| 18 | The export-compliance declaration of the iPad app. The engine carries DuckDB's mbedTLS and `ring`. | Decide from the inventory of a release binary (SP-7), after SQL admission refuses DuckDB's encryption statements. Take advice if unsure. | The first upload of any iPad build, TestFlight included. |
| 19 | P4: the qualification bar for the system model, and whether edit tools ship at first or inspections only (PD-D27). | Inspections first; the nine reversible edits after an iPad eval subset passes a bar the owner sets. | The scope of P4. |
| 20 | Where models are hosted if an MLX profile ever qualifies on an iPad. | Defer until one qualifies. | Nothing now. |

**Platform and process**

| | Decision | Recommendation | Blocks |
|---|---|---|---|
| 21 | Pin developer Macs to PROJ 9.8.1. | Yes, with the bottle CI pins. Until then, fixtures that cross devices come only from CI. | Terrain documents prepared locally opening on an iOS build. |
| 22 | Apply the new `proj.db` launch check (PL-08) to the current Mac preview in the same slice. | Yes: a correct bundle is unaffected and a wrong one should refuse. | That slice's scope. |
| 23 | iOS and the merge gate. (a) Until P1 exit, does an iPad build failure block Mac pull requests that touch shared files? (b) When is the iOS job required for engine-affecting changes? | (a) No: advisory, repaired by the iPad track; revisit at P1 exit. (b) Only on evidence: iPad P1 in TestFlight, warm median under 45 minutes, under 2 % non-code failures in the last 50 runs, approved queue at or below 10, cache within its limit. | (a) CI settings for shared files. (b) Nothing now. |
| 24 | Publish a prebuilt iOS native prefix as a release asset. It would redistribute binaries that include LGPL GEOS. | Not now; use a bounded CI cache. | Nothing now. |
| 25 | The licensor line in `app/LICENSE` (its `TODO(M0)`). | The same name as the App Store seller. | The slice that retitles the file. |

Only the owner can supply, and none of it blocks simulator work: the team ID and a signing
identity; a test iPad at the hardware floor and a second with more memory; the two App IDs with
their capabilities and the two App Store records; the agreements, the privacy policy and
support addresses, and the age-rating and content-rights answers. All of it blocks the first
device install, the sync test run and the first TestFlight build.

## Working on the owner's development Mac for iOS

[The handover of 2026-12-31](handover-2026-12-31.md#working-on-the-owners-development-mac)
describes the machine: git over HTTPS, the private PROJ 9.8.1 copy for host tests, local CI,
worktrees and disk, and other work in the same checkout. All of it applies here. What iOS adds:

**Xcode and runtimes.** Xcode 27.3 with the iOS 27.3 SDK. On 2026-12-31 the only simulator
runtime installed was iOS 26.5. A binary with a 27.0 minimum builds for
`generic/platform=iOS Simulator` but cannot launch there. Download the iOS 27 runtime with
`xcodebuild -downloadPlatform iOS` and confirm with `xcrun simctl list runtimes` before
raising any minimum. Raising it means changing every place `scripts/check-deployment-target.sh`
lists, and the native prefix (`IOS_DEPLOYMENT_TARGET`, not exercised above 26.0).

**Tools.** `cmake` 4.4.4, `ninja` 1.13.2 and `pkg-config` 3.0.10 from Homebrew, and `xcodegen`.
The two Rust targets come from `rust-toolchain.toml` on the proof's branch.

**The native prefix is not in git.** `deps/ios/out` is git-ignored. Rebuild it with
`deps/ios/build-native.sh iphonesimulator` (5 min 37 s from scratch with 8 jobs, while other
builds ran) and `deps/ios/build-native.sh iphoneos` (8 min 36 s). The script checks each source
archive's hash, runs compilers under `nice -n 10`, and refuses to start a library when less
than 25 GiB is free. Deleting `deps/ios/out/build` forces a full rebuild; the prefixes need
neither `build/` nor `src/`. The engine library takes about 19 minutes cold with 6 jobs and 2
minutes warm.

**Sizes.**

| What | Size |
|---|---|
| `deps/ios/out` after the native stage | 736 MB (build 402 MB, sources 169 MB, two prefixes 134 MB, downloads 31 MB). The DuckDB stage adds to it. |
| One prefix | 67 MB: libraries 49 MB, PROJ data 10 MB, headers 6.7 MB, GDAL data 1.3 MB. |
| `libcarto_ffi.a`, simulator, release | 2.67 GB. |
| `CartoEngineFFI.xcframework` with a simulator and a macOS slice | 3.6 GB. |
| `engine/target` in the proof's worktree | 34 GB, of which the simulator target is 12 GB. |
| A simulator debug test tree | 8.3 GB; deleted after use. |
| A release tree for the device | About 12 GB; not built, for lack of disk. |
| `app/build/ios-spike` | 2.9 GB, including Xcode's copy of the engine archive. The engine-linked debug app is 248 MB. |

Free space fell from 80 GiB to between 31 and 44 GiB while the proof ran beside other builds.
Check `df -h .` in the worktree before a build, and delete `engine/target/aarch64-apple-ios*`,
`app/build/ios-spike*` and `deps/ios/out/build` when a worktree is done.

**Simulators.** Everything runs through `xcrun simctl`. `simctl boot` starts a device without
opening Simulator.app, so nothing appears on screen and no GUI is driven. The proof used
"iPhone 17 Pro" for the native probe, "iPhone 17" for the engine-linked app and "iPad Pro
11-inch (M5)" for the host-only app. A booted device may belong to another job: give each job
its own device and never shut down one you did not boot.

**No signing.** No signing identity is installed, so nothing can be installed on a device. With
`CODE_SIGNING_ALLOWED=NO` the host app's Swift compiles for a device; it does not link, because
no device engine library has been built.

**Two PROJ versions are in play on this Mac.** Host tests need the audited 9.8.1 (see the
handover). Homebrew has 9.9.0, and the proof's iOS prefix follows Homebrew. A sample's relief
opens only on the version that prepared it, so check which PROJ made a sample before reading a
missing relief as an iOS fault.

## Hazards learned

- **A cross configure finds the Mac's libraries.** CMake's default search path on Apple silicon
  includes `/opt/homebrew`. The native script sets `CMAKE_FIND_ROOT_PATH` to the prefix and the
  SDK with the `ONLY` modes. The production script must fail when any `CMakeCache.txt` names a
  host path (PL-05).
- **A simulator process can read the Mac's disk.** A library configured with a real prefix
  finds its data there, which hides a missing bundle resource. The prefix is configured with a
  path that must not exist, and the host must always set the GDAL data directory and the PROJ
  search path itself.
- **`proj.db` is not reproducible byte for byte.** The generating SQLite stamps its version
  into the header, so a rebuilt file has a different hash, and terrain layers pin the hash.
  Ship one canonical file and check it; never ship the file a build generated (PL-D5).
- **A missing relief may have nothing to do with iOS.** The engine refuses a terrain layer
  whose recorded PROJ version or `proj.db` hash differs from the runtime's.
- **`pipefail` hides the truth about archives.** `grep -q` closes the pipe and fails the
  pipeline; `nm` exits non-zero on an archive with members that have no symbols; `vtool` does
  not read archives (use `otool -l`). One of these made the staging script read a merged engine
  archive as unmerged, which would have linked GDAL twice. Count matches and ignore `nm`'s
  status.
- **Do not link the engine archive with `-all_load` or `-force_load`.** PROJ and libtiff
  members are in it twice; a normal archive link takes the first copy.
- **Scope the cross environment to the target.** Use `PKG_CONFIG_*_<target>` forms so that
  build scripts compiled for the Mac in the same cargo call are unaffected. Leave `GDAL_VERSION`
  unset: with it set, `gdal-sys` carries on with no link directive when pkg-config fails. Do
  not set a pkg-config sysroot; the prefix's `.pc` files hold absolute paths.
- **Use the bindings the iOS build generates.** Bindings in another checkout can be older than
  its sources. `scripts/build-engine-ios.sh` refuses a macOS library whose interface differs
  from the iOS one; every slice must export the same FFI surface, because UniFFI checks one
  checksum per function at first use.
- **A green simulator run can prove nothing.** Golden tests pass with zero comparisons when
  spatial or the Natural Earth fixtures are missing. Require the fixtures and count the
  comparisons (PL-D23, PL-38).
- **`simctl launch --stdout=` can write nothing and say nothing.** It did so for a path outside
  the checkout. Keep captures under `app/build/`. The redirected files are appended to across
  launches; remove them before a run, or a wait loop matches the previous verdict.
- **A container path is too long for a Unix socket.** The device temp directory plus the socket
  name exceeds the 104 bytes of `sockaddr_un`, so cross-process job cancellation cannot work on
  a device. In-process cancellation is unaffected.
- **`cargo test -p carto-data` alone rebuilds DuckDB.** It selects a different DuckDB feature
  set than the workspace and recompiles the bundled DuckDB once, about 9 minutes. Mind it when
  timing.
- **Until the CI classification lands, iOS costs Mac slots.** A pull request that adds only iOS
  files under `app/` starts both Mac jobs and takes one of the three Mac slots. Land the
  classification first (PL-D32). `rust-toolchain.toml` is an app-affecting file too: the slice
  that adds the iOS targets takes the full gate, and every install then downloads two more
  `rust-std` components.
- **Gate issues must not be labelled `blocked`.** The round planner treats an open dependency
  labelled `blocked` as satisfied and picks an issue labelled only `needs-human`. Decision
  gates carry `type:epic` and `needs-human` (PL-D31).
- **Build products in a checkout you do not own can vanish.** The main checkout's `app/build`,
  which held the sample the proof staged from, was gone partway through the proof. Stage from
  a copy inside your own worktree.
