# iOS feasibility research: the evidence behind ADR 0019

Date: 2026-12-31 · Index: #1500, milestone 22 · Research baseline: main `400cf1343`; pointers
re-checked at main `5434f1fc8` · Decision record:
[ADR 0019](../../adr/0019-iphone-reader-and-ipad-authoring.md) · Slices:
[the roadmap](../ios-roadmap.md) · Current state: [the status document](../../ios-status.md)

This records what was read, run and measured before the owner decided on 2026-12-31 to build the
free Reader and the iPad authoring app. It holds evidence, not decisions: ADR 0019 decides and the
roadmap schedules. Ids such as PL-D10, RD-D9 and PD-D14 name the design decisions that a finding led
to. It is a source and toolchain review on one Mac: nothing ran on an iPhone or an iPad, and no
number below is a device number.

## Conclusion

Both apps are feasible, with different risk.

- **Reader.** The renderer cannot be separated from the database and the FFI surface cannot be
  reduced (3.2, 6.8), so a reader built on the engine would carry the whole native stack. A baked
  published map, written by the engine and decoded by a small Swift app, needs engine work only on
  the authoring side; its limits follow from 2.7, 2.9 and 2.10.
- **iPad app.** When the research ended it stood on one unproven step: DuckDB spatial linked
  statically for iOS beside GDAL 3.13 and the pinned PROJ (1.6 to 1.11). The proof described in the
  last section later reported a first result for that step, with PROJ 9.9.0 and not the pin. The
  rest is known work with a named file: two compile errors, macOS-only gates, a memory probe, the
  Skia patch, libcurl, desktop-sized memory caps and an AppKit-bound Swift layer.

## Method

Ten areas were studied read-only at `400cf1343`. One of them, a cross-compile probe, ran `cargo` for
both iOS targets on the unmodified tree and on a disposable copy. A second pass re-read the code
behind every disputed or load-bearing claim and settled the contradictions below; it ran no builds.
Every repository pointer was then re-checked at `5434f1fc8`.

- **Labels.** *measured*: a command was run and its output is quoted. *read*: read in source, not
  executed. *inferred*: concluded from reading, not tested. *web*: an external page (section 8).
- **Hardware.** Product performance numbers are the repository's own records, taken on an Apple M3
  Max (16 CPU and 40 GPU cores, 64 GiB; `engine/README.md:1039`,
  `docs/qa/terrain-qualification.md:15`). Probe build times were taken on the development Mac (Apple
  M4 Max, 64 GiB by `sysctl`) with `-j 6`.
- **Pointers.** A path that starts with `carto-` is under `engine/crates/`, and `…/` stands for
  `app/Packages/CartoAgent/Sources/CartoAgent/`. A bare file name such as `db.rs` or `package_io.rs`
  is unique under `engine/crates/`. Where a count moved between the two commits, both are given. The
  change that adds this file also amends `PLAN.md`, `AGENTS.md` and ADRs 0006, 0007, 0008, 0011 and
  0012, so a pointer into them names the section and any line number is the line at `5434f1fc8`.

## 1. Native dependencies and the cross-compile probe

- **1.1 (measured)** `cargo check --target aarch64-apple-ios-sim` on the unmodified tree passes for
  carto-core (15 s cold), carto-labels (4 s), carto-terrain (3 s) and carto-catalog (10 s); the
  device target takes 8, 3, 1 and 10 s. Run with `IPHONEOS_DEPLOYMENT_TARGET=26.0` and `--locked -j
  6`.
- **1.2 (measured)** carto-data, carto-render, carto-session and carto-ffi fail. With `--keep-going`
  the only failing build unit is gdal-sys: its build script cannot cross-probe pkg-config, and no
  iOS GDAL exists.
- **1.3 (measured)** Bundled DuckDB (libduckdb-sys 1.10506.0, 352 C++ files) compiles for iOS
  unchanged in 126 s (simulator) and 107 s (device); `libduckdb.a` is 72,934,784 bytes. Prebuilt
  Skia 0.153.3 exists for both iOS targets with the project's features (14,951,622 and 14,988,085
  bytes).
- **1.4 (measured, then read)** Exactly two Rust compile errors: `libc::stat64`
  (`carto-data/src/terrain/range_vsi.rs:401-404`) and a `!` fallback compared with an integer
  (`carto-session/src/publication.rs:338-342`). On a disposable copy with the native libraries
  stubbed, four cfg lines changed to `target_vendor = "apple"` made all four crates check.
- **1.5 (measured)** On that copy a simulator static library built in 100 s (debug `libcarto_ffi.a`,
  1,190,201,016 bytes; Mac debug 1,227,417,944). Linking it failed on exactly 459 undefined symbols:
  libgdal 393, libproj 38, libtiff 20, libcurl 8. The target directory peaked at 11 GB.
- **1.6 (measured)** The engine needs the GDAL 3.13 API: 3.12 bindings fail at `bOperateInBufType`
  (`carto-data/src/terrain/native.rs:547`). vcpkg's gdal port is 3.12.4 and `gdal-src` bundles
  3.12.1 (PL-D4).
- **1.7 (read; SDK listed)** `carto-data/build.rs:11-46` requires `proj` >= 9.2, `gdal`, `libcurl`
  >= 7.85 and `libtiff-4` >= 4.7 and always compiles `http_shim.c`, which includes `<curl/curl.h>`.
  The iOS 27.3 SDK has no libcurl (PL-D11).
- **1.8 (read)** Spatial is loaded at run time in two modes: `INSTALL spatial` then `LOAD spatial`
  for development and the CLI (`carto-data/src/db.rs:237-249, 316`), or an extension file loaded by
  absolute path from a bundled runtime that also requires `proj/proj.db` on disk
  (`carto-data/src/runtime.rs:115, 148-152, 167-187, 202-207`). Neither works on iOS; the engine
  needs a third, linked mode (PL-D10).
- **1.9 (measured; read)** That extension file is a macOS shared library (`otool`: platform 1, minos
  11.0; 59,630,990 bytes for v1.5.6). The duckdb crate's bundled build links only core_functions,
  json and parquet. duckdb-spatial at the pinned revision `04270fe7` has iOS conditionals; read, not
  built (PL-D8).
- **1.10 (measured; inferred)** Spatial runs its own PROJ: `duckdb -c "LOAD spatial; SELECT
  DuckDB_PROJ_Version(), DuckDB_PROJ_Compiled_Version()"` printed `9.1.1 | Rel. 9.1.1, December 1st,
  2022` on DuckDB v1.5.6 while `pkg-config --modversion proj` printed 9.9.0. Inferred: one shared
  PROJ on iOS would move `ST_Transform` off 9.1.1 and may shift reprojected coordinates relative to
  the Mac (PL-D9, RD-D11).
- **1.11 (read)** Terrain layers open only on the PROJ that prepared them: any version difference
  returns `SourceChanged` (`carto-data/src/terrain/projection.rs:1179-1189`), audited grids are
  pinned to 9.8.1 (`:868`) and the `proj.db` SHA-256 is recorded (`:744`). The release pin is GDAL
  3.13.1, PROJ 9.8.1 and GEOS 3.14.1 (`deps/preview/native-dependencies.json:3-10`); the development
  Mac and the Tetons sample have PROJ 9.9.0 (PL-D5).
- **1.12 (read; measured by the probe)** The Skia patch for #95 is skipped on iOS
  (`vendor/skia-bindings/build_support/binaries_config.rs:237-240` returns unless the target is
  `darwin`). Both iOS archives held 62 private externals including `__ZTISt9exception`; the patch's
  `ld -r` and `libtool -static` steps, run by hand, reduced 62 to 0 (PL-D12).
- **1.13 (read)** Compiles for iOS but refuses at run time as written: the atomic exchange and
  publisher (`carto-session/src/package_io.rs:634-663`; `carto-session/src/publication.rs:310-341`);
  job-cancel peer authentication and its `/tmp` socket (`carto-session/src/job_cancel.rs:225-227,
  363-398`); the memory probe reading `/proc/meminfo` (`carto-terrain/src/provider.rs:143-156`); the
  Metal terrain executor (`carto-terrain/src/executor/metal.rs:750-757`) (PL-D13, PL-D16).
- **1.14 (read)** Packaging is macOS-only: `scripts/build-engine.sh:16-43` builds the host and a
  single-slice XCFramework; `app/Packages/CartoEngine/Package.swift:11, 28-33` declares macOS 27 and
  links `ApplicationServices` and Homebrew libraries; `rust-toolchain.toml:4` lists one target;
  `deps/triplets/` holds one triplet. The static Mac path is still open as #72 (PL-D17).
- **1.15 (read)** Memory caps are desktop-sized constants: `GDAL_CACHEMAX` 512
  (`carto-data/src/raster.rs:40`), 512 MiB picture and page image caches
  (`carto-render/src/picture.rs:50`; `page/image.rs:25`), 512 MiB submission allowance
  (`carto-render/src/metal/submission.rs:14-15`), terrain budget the smaller of 512 MiB and RAM/4
  (`carto-terrain/src/provider.rs:166-177`). DuckDB connections set no memory limit
  (`carto-data/src/db.rs:149-155`) (PL-D14, PD-D18).
- **1.16 (read)** GEOS is LGPL-2.1 and the Mac release links it dynamically (`deps/README.md:10-12`,
  ADR 0007); the owner kept that rule for iOS (PL-D7).

## 2. Document format and package I/O

- **2.1 (measured)** A `.bcarto` is a directory package (`carto-core/src/package.rs:1-30`). The
  Tetons sample is 14,832,846 bytes: DEM 12,971,409 (87%), `data.duckdb` 1,847,296 (41 features,
  three tables), `project.json` 12,999. Its 800x1000 PNG export is 442,286 bytes; the package is
  33.5 times its rendered output.
- **2.2 (read)** No rendered product is stored: `PREVIEW_FILE` (`carto-core/src/package.rs:29`) is
  used nowhere, relief is recomputed per view and labels are placed per render. The exception is the
  generalized copies `<table>__gen<bucket>` in the project database (`carto-data/src/db.rs:727-728,
  781-788`).
- **2.3 (read)** Opening always makes a private working copy and writes to it
  (`carto-session/src/package_io.rs:860-936`; `attach_database`,
  `carto-session/src/lib.rs:2260-2267`, drops undo tables). `Database::open_read_only`
  (`db.rs:257-260`) is not on this path, so an in-place read-only open is new code (RD-D1).
- **2.4 (read)** Ordinary save is not gated: the host owns the candidate URL
  (`app/Sources/Document/DocumentPackageIO.swift:9-18`) and `write_contents`
  (`package_io.rs:461-467`) has no cfg gate. The gated publisher of 1.13 serves exports
  (`carto-session/src/lib.rs:1967`), data delivery (`carto-session/src/delivery.rs:126-128`), Save
  As Portable (`package_io.rs:602`) and asset import (`asset_import.rs:49`) (PD-D9).
- **2.5 (read)** The engine's schema constant is 31, supporting "1–13 and 15–31"
  (`carto-core/src/project.rs:21-48`); a newer document is refused whole (`:619`) with no degraded
  open (PD-D13).
- **2.6 (read; inferred)** Unknown files in a package survive Save and Save As (test at
  `carto-ffi/src/package.rs:450`, not run here). Inferred, not run: unknown top-level `project.json`
  keys are dropped on save (`project.rs:575`) (PD-D14).
- **2.7 (read)** A CRS is an EPSG code or any PROJ string (`carto-core/src/geo.rs:3-9`) and each
  page frame has its own CRS, scale and rotation (`carto-core/src/art/frame.rs:74-85`), so a reader
  without PROJ cannot place a position in general (RD-D9).
- **2.8 (read)** Georeferencing exists only in raster exports: a world file and `.prj`
  (`carto-session/src/lib.rs:960-976`) and the single-frame raster
  (`carto-session/src/page_export/frame_raster.rs:44-60`). A multi-frame page gets none
  (`docs/adr/0015-page-and-artwork-coordinates.md:98`).
- **2.9 (read)** Fonts are named, never stored: text uses the system font manager
  (`carto-render/src/text.rs:39`), a grep for any call that loads font data found none, and a
  package has no font directory.
- **2.10 (read; inferred)** A layer carries a blend mode, opacity and a scale range
  (`project.rs:1217-1244`), blend modes read the canvas texture back
  (`carto-render/src/metal.rs:46-49`) and labels compete across layers. Inferred: separately baked
  layer images do not composite to what the engine draws (RD-D7).
- **2.11 (read)** A baked map can reuse raster export of any extent and size
  (`carto-ffi/src/lib.rs:560-573`), `style_rules` and `symbol_sample_png` for a legend
  (`carto-ffi/src/style.rs:1054-1066`), offline readiness (`carto-session/src/offline.rs`) and the
  rights gate of Save As Portable (`package_io.rs:269-285`). Missing: a tile writer (the only
  PMTiles writer is a test fixture, `carto-data/src/pmtiles.rs:567-569`), a manifest and container,
  a lon/lat-to-pixel record and a note or track type (RD-D2, RD-D14).
- **2.12 (measured)** Vector import is `ST_Read(path)` with no layer argument (`db.rs:509-543`). For
  a GPX with one waypoint and one track, plain `ST_Read` returned the waypoint row only and the
  track appeared only with `layer='tracks'`: one GPX would import notes and silently drop the track.
  KML is refused here (`carto-data/src/vector.rs:128-136`) (RD-D19, RD-D20).
- **2.13 (read)** A portable copy gets a new document id and records its parent
  (`package_io.rs:309-310`), a lineage a returned file can follow. A publish pattern already existed
  in planning (#89 and the 3D plan on branch `issue-1223-3d-plan`): destination, recipient preview,
  field allowlist, attribution, manifest, Outdated builds (RD-D21, RD-D22).
- **2.14 (read)** The type `com.bettercartography.bcarto.project` conforms to `com.apple.package`
  and `public.composite-content` and is exported only by the Mac target (`app/project.yml:181-185`);
  an iOS app must declare it (PL-D19).

## 3. FFI and session surface

- **3.1 (measured)** The FFI is UniFFI 0.32.2 proc-macros (`carto-ffi/src/lib.rs:9`): one `Engine`
  object with 587 methods (529 throw, none async), 56 other objects, 120 records, 55 enums, 9
  callback interfaces and 7 free functions, counted in the generated `carto_ffi.swift` (gitignored;
  `make bindings`).
- **3.2 (measured)** The generated Swift verifies 722 per-function checksums (`grep -c
  uniffi_carto_ffi_checksum_`), so every platform slice must export the identical surface and a slim
  engine cannot share these bindings (PL-D17).
- **3.3 (read)** Every call is synchronous, errors are one flat `EngineError::Failed(String)`
  (`carto-ffi/src/lib.rs:62-67`) and callbacks arrive on engine threads, some with the engine lock
  held (`carto-ffi/src/jobs.rs:139-145`).
- **3.4 (read)** The engine draws with Skia Ganesh Metal into the host's drawable:
  `render_into_texture` takes device, queue and texture as `u64` (`carto-ffi/src/lib.rs:1302-1312`),
  and the Swift renderer imports only CartoEngine, MetalKit and os
  (`app/Sources/Canvas/MapCanvasRenderer.swift:2-4`). No Mac-only type crosses the FFI; that the
  contract ports to iOS is inferred. The call has no rotation argument (PD-D5).
- **3.5 (read)** The canvas hit test needs a settled frame of the committed view
  (`carto-session/src/feature_hits.rs:35-49`) and each settled pan is an undoable document change
  (`app/Sources/Canvas/MapCanvasViewController.swift:713-724`). `view.feature.query` has no typed
  binding (`"ffi": []` in `schemas/capabilities.json`) (PD-D30).
- **3.6 (read)** No point-level lon/lat transform crosses the FFI: `carto_data::transform_points` is
  unexported (`carto-data/src/window.rs:76-80`).
- **3.7 (measured)** `schemas/capabilities.json` had 467 rows at `400cf1343` (419 implemented, 41
  host-only, 5 pending-adapter, 2 unavailable) and has 497 at `5434f1fc8` (433, 57, 5, 2).
  `host-only` is documented as AppKit (`carto-session/src/capabilities/mod.rs:254`; ADR 0012) and
  conformance tests resolve bindings against the Mac sources (`capabilities/tests.rs:1260, 1305`)
  (PD-D23).
- **3.8 (read; inferred)** Start-up is `initializeBundledRuntime` (optional),
  `installNativeResources` (`app/Sources/App/main.swift:16-36`), then a job journal directory per
  document. The install hook calls the terrain budget (`carto-terrain/src/resources.rs:157`), so a
  host that copies the Mac start-up fails at launch until the probe of 1.13 has an Apple branch.
- **3.9 (read)** Terrain on the canvas refuses any non-zero view rotation
  (`carto-session/src/terrain_render/mod.rs:296-297`, #171).

## 4. Mac app architecture and what can be shared

- **4.1 (measured)** `app/Sources` at `400cf1343`: 327 Swift files, 78,805 lines; 134 import AppKit,
  201 CartoEngine, 64 CartoAgent; 125 reference `MapDocument`; no `#if os(`, no `canImport(`, no
  touch code. At `5434f1fc8`: 347 files, 84,702 lines; 140, 212, 66; 129; still none.
- **4.2 (measured by script, on 325 files and 77,927 lines)** Pure: 130 files, 22,511 lines (28%).
  Coupled only to `MapDocument` or `MapWindowController`: 35, 10,178 (13%). Shim-able AppKit: 92,
  25,713 (32%). Hard AppKit: 68, 19,525 (25%, an upper bound).
- **4.3 (read; counted)** `MapDocument` is the NSDocument subclass and the per-document service
  locator (`app/Sources/Document/MapDocument.swift:20`): `document.engine` 499 uses,
  `document.state` 445, `document.isLocked` 122; about 212 call sites use NSDocument-only members
  (PD-D3, PD-D4).
- **4.4 (read)** Neutral today: `DocumentState` (`app/Sources/Document/DocumentState.swift:2-5`),
  the layout tool and model layer (`LayoutWorkspaceModel*`, `PenTool`, `NodeTool`; 36 files, 7,517
  lines) and the Metal renderer (PD-D2).
- **4.5 (read, SDK)** `UIDocument` fits the URL-based read and write design but has only
  `SaveForCreating` and `SaveForOverwriting` (`UIDocument.h:24-25`), while the Mac forks identity on
  `NSDocument.SaveOperationType` (`app/Sources/Document/DocumentPackageIO.swift:45-144`) (PD-D7,
  PD-D10).
- **4.6 (read, SDK)** The security-scoped bookmark options at
  `app/Sources/Document/LinkedImageGrants.swift:34, 53` and
  `app/Sources/Catalog/CatalogFolder.swift:40` are `API_UNAVAILABLE(ios)` (`NSURL.h:758, 762, 781`).
- **4.7 (read)** Canvas input is mouse, trackpad and keyboard only
  (`app/Sources/Canvas/MapCanvasView.swift:58-234`); hit tolerance is 4 pt and handles are 7 pt
  (PD-D21).
- **4.8 (measured by script)** Presentation and file access run through AppKit from models:
  `NSHostingController` 41 sites, `presentAsSheet` 18, synchronous `runModal()` 36 in 22 files,
  `NSOpenPanel` 15, `NSSavePanel` 14, `NSAlert` 20. iOS has no synchronous modal, so control flow
  changes, not only types (PD-D5).
- **4.9 (read)** The Mac shell is AppKit by recorded decision
  (`app/Sources/Document/MapWindowController.swift:94, 166, 221`; ST-03,
  `docs/design/studio.md:24`); the rule was written for the Mac window (PD-D19).
- **4.10 (measured)** The parity baseline is one file: `docs/design/studio-routes.md:5` counts 85
  original menu declarations and `python3 -B design/studio-v1/verify.py` printed "64 tasks feed Q06,
  92 menu routes, 19 boards". The 92 rows are the iPad checklist (PD-D24).
- **4.11 (read; grep)** No iPhone or iPad design existed: `design/` holds 42 Mac boards, all 800 pt
  or wider (thresholds at `app/Sources/Document/MapShellLayout.swift:11-14`). `app/Sources` has no
  localization API and no `CLLocationManager`; "Dynamic Type" appears nowhere in `docs/design` or
  `PLAN.md`.
- **4.12 (read; counted)** Tests and CI assume macOS: 86 of the 152 Swift files under `app/Tests`
  import AppKit at `400cf1343` (86 of 157 at `5434f1fc8`), there is no XCUITest, and the App job
  builds only `platform=macOS` (`.github/workflows/ci.yml:521, 528`).

## 5. Agent runtime on iPad memory

- **5.1 (read)** CartoAgent declares macOS only (`app/Packages/CartoAgent/Package.swift:16`),
  imports CartoEngine in 23 files and links MLX, HuggingFace and Tokenizers in its one target
  (`:27-38`), so it cannot build for iOS before the engine has iOS slices (PD-D27).
- **5.2 (read, checkouts and SDK)** Its dependencies declare iOS (mlx-swift-lm 3.32.3, iOS 17).
  FoundationModels in the iOS 27.3 SDK matches macOS: `SystemLanguageModel` from 26.0; the
  `LanguageModel` protocol, `LanguageModelExecutor` and `MLXLanguageModel` from 27.0.
- **5.3 (read)** Every shipped MLX profile is refused at 16 GiB or less, which is every iPad
  (general knowledge, not a repository fact): `qwen3-4b-pair` reserves `kv_cache_bytes`
  3,758,096,384 (`…/Catalog/Resources/model-catalog.json:269-275`) against the 1 GiB KV budget of
  `memory-16gb` (`…/Coordination/ResourceProfile.swift:91-93, 115-120`). Only the system-model
  profile is admitted.
- **5.4 (measured on the M3 Max; `docs/m3-status.md:309-322`)** One typed read took 10.9 to 13.6 s
  for Qwen3-4B, 15.7 to 19.3 s for Qwen3-VL-4B and 4.1 to 4.2 s for the system model. No resident
  memory was measured for any model, and the 16 GB qualification #509 is unmet
  (`docs/m3-status.md:571`).
- **5.5 (derived, not measured)** KV cache is about 144 KiB per token for Qwen3-4B, so 8,192 tokens
  is about 1.13 GiB; real proposal flows peaked at 7,703 to 8,954 input tokens (#803).
- **5.6 (read)** The system model runs out of process (`docs/m3-status.md:337-338`), so its memory
  is not the app's. Policy called it "never the only qualified profile" (`:231-233`); the owner's
  decision for iPad phase P4 overrides that for iOS.
- **5.7 (read)** The process resource policy behind the engine's native hook sits in CartoAgent
  behind MLX (`…/Coordination/ResourceProfile.swift:68`;
  `…/Coordination/ResourceCoordinator.swift:200-201`); an iPad app without the agent still needs it
  (PL-D15, PD-D6).
- **5.8 (read)** A tiering hook exists: `AgentCapabilityScope.interactivePreview` lists 45
  operations, 36 inspections and 9 reversible edits (`…/Tools/AgentCapabilityScope.swift:36`), and
  the app works with no model (`…/Store/ModelSetupStore.swift:6-13`).
- **5.9 (read)** The local-only guard forbids `URLSession`, `URLRequest` and `NWConnection`
  (`scripts/check-agent-local-only.sh:29`) in a list ending with `app/Sources` (`:30-45`): shared
  sources there cannot use URLSession, and a new iOS source root is unscanned until added.
- **5.10 (read)** MLX cannot run in the iOS simulator (MLX's own iOS article), so any model
  measurement needs a physical iPadOS 27 device.

## 6. Rendering and performance

- **6.1 (measured, M3 Max, Release, 2560x1600)** Cached pan 3.25 ms p50 and cached pinch 19.82 ms
  p50 for labelled Natural Earth 10m; 27.40 ms pan for one million points; scene rebuilds 108.95 ms
  and 823.39 ms. The record says these do not establish 60 fps (`engine/README.md:1055-1072`).
- **6.2 (measured, M3 Max)** Live relief at 2048x1280: cold 2.02 to 2.53 s, warm p95 1.967518 to
  2.313709 s; at 512 px cold 0.82 to 1.35 s (`docs/qa/terrain-qualification.md:23-32`). Maximum RSS
  733,036,544 bytes, OS peak footprint 1,062,750,080 bytes (`:79`). A 16 GB machine was not tested
  (`:15`).
- **6.3 (measured, Tetons fixture, debug build)** The 800x1000 export took 39.4 s
  (`docs/qa/tetons-fixture/receipt.json:233`); terrain ledger high water 154,533,044 bytes for PNG
  and 288,470,648 for SVG against 536,870,912 (`:310-312, 359-361`).
- **6.4 (read)** The canvas never waits for the database: a frame draws the cached scene under a
  view transform while a render thread rebuilds (`carto-render/src/cache.rs:1-12`). Relief is never
  persisted (`docs/adr/0009-versioned-terrain-contracts.md:194, 302`).
- **6.5 (read)** There is no CPU fallback on iOS as written: the frame path asks for the terrain
  budget when the display list uses terrain or native resources are installed
  (`carto-render/src/metal.rs:182-195`) and returns its error for the whole frame.
- **6.6 (read; computed, not run)** Terrain frame admission charges the BGRA target with MSAA and
  resolve plus four times that per isolated group (`carto-render/src/metal/submission.rs:99-145`): a
  2064x2752 target with one isolated group needs 568 MB and exceeds the 512 MiB allowance (PD-D17).
- **6.7 (read)** Export: PNG streams in 32 MiB strips (`carto-session/src/page_export.rs:69`), the
  PDF writer returns the whole document in memory (`carto-render/src/pdf/mod.rs:279-292`) and frame
  terrain may reserve 1 GiB (`carto-session/src/page_export/terrain.rs:68`).
- **6.8 (read)** The renderer cannot be separated from DuckDB and GDAL: carto-render depends on
  carto-data and carto-terrain (`carto-render/Cargo.toml:10-13`) and `DisplayList` derives no
  serializer (`carto-core/src/display_list.rs:20`) (RD-D1, PL-D1).
- **6.9 (read)** No harness proves Mac and iOS render alike: golden tests run only through host
  `cargo test` and print `skipped` and pass when spatial or Natural Earth is absent
  (`carto-render/tests/golden.rs:478, 804`). A debug engine is no basis for relief timing:
  carto-terrain and carto-session are unoptimized in the dev profile (`engine/Cargo.toml:51-71`)
  (PL-D23).

## 7. Process and records

- **7.1 (read)** Before 2026-12-31 the records excluded this work: `PLAN.md` §3.9 listed iPad
  authoring as a 1.0 non-goal (line 315), §5 placed iPad discovery #86 after 1.0 (line 703), and ADR
  0011 decision 8 called it a conditional candidate. No record mentioned an iPhone reader.
- **7.2 (read)** An ADR is required because `PLAN.md` §4.2 rows 6 (UI) and 10 (minimum platform)
  change (`AGENTS.md`, Conventions). The highest ADR on main is 0016, 0013 is used twice
  (`docs/adr/README.md:20-21`) and open draft pull requests #1445, #1456 and #1458 claim 0017 and
  0018; hence 0019.
- **7.3 (read)** `PLAN.md` section numbers are frozen (ADR 0011, closing paragraph): new scope takes
  a new subsection and sequence changes are dated paragraphs in §5. The precedent for owner-promoted
  work is the Studio UI paragraph in `AGENTS.md` (PL-D28).
- **7.4 (read)** Licence follows location: Apache-2.0 covers every directory except `app/` (ADR
  0007; `NOTICE:4-5`). `app/LICENSE:1` is titled for the macOS application and `:16-17` has a TODO
  for the owning legal entity (PL-D18).
- **7.5 (measured)** Location also decides CI: `scripts/local_ci_plan.py` classed a Swift file under
  `app/` as needing the App job, a file under a new top-level directory as needing no app build, and
  a records-only change as needing no hosted CI (`:27-28`) (PL-D20).
- **7.6 (measured)** Adding `.iOS` to a Swift package breaks a merge-gate check:
  `scripts/check-deployment-target.sh:12-13` matches exactly `platforms: [.macOS("…")]` and fails on
  an empty match (`:23-24`); the two-platform form gave no match (PL-D3).
- **7.7 (read)** CI expectations are hard-coded: three jobs
  (`scripts/tests/test_local_ci_plan.py:90-93`; `scripts/merge-queue.sh:173-174`), Xcode 27
  (`.github/actions/select-xcode/action.yml:15-16`), 90 and 120 minute budgets
  (`.github/workflows/ci.yml:137, 447`) (PL-D21).
- **7.8 (read)** The planner skips `in-progress`, `blocked` and `type:epic` and counts an open
  dependency labelled `blocked` as satisfied (`scripts/roadmap/README.md:56-62`), so an owner gate
  must not be labelled `blocked`. Seven sampled slice issues ran 913 to 1,675 characters (PL-D31).
- **7.9 (read)** Commerce as written sells Pro and Studio seats for two registered Macs (`PLAN.md`
  §7, lines 776-787). No entitlement code exists: #395, #407 and #409 are open. The Reader needs
  none; iPad pricing is an owner gate (PL-D27).
- **7.10 (measured)** No signing material exists: no `DEVELOPMENT_TEAM` in the repository and
  `security find-identity -v -p codesigning` printed "0 valid identities found". Simulator builds
  work; device and TestFlight builds wait for the owner (PL-D24).
- **7.11 (measured, repeated on 2026-12-31)** Toolchain: Xcode 27.3 (27C47) with the iOS 27.3 SDK,
  but the only simulator runtime is iOS 26.5 (23F77), so a 27.0-minimum app cannot launch locally.
  The Rust iOS targets are installed; `rust-toolchain.toml:4` does not list them.

## 8. External platform rules

Web sources were read on 2026-12-31, some through a summarizing fetch. Re-read the live text before
relying on them; the repository cannot verify them.

- **8.1 (web)** Guideline 3.1.1 bars an app's own mechanisms, such as licence keys, from unlocking
  features, and 3.1.3(b) needs the same item offered in-app. The Stripe and signed-licence model
  cannot unlock a paid iPad app; a free reader with no purchase path is unaffected (PL-D27).
- **8.2 (web)** Guideline 2.5.2 and code signing rule out loading downloaded or unsigned executable
  code, which is what the extension path of 1.8 does. iOS has no notarized direct distribution
  outside the EU alternatives, so ADR 0008 stays a Mac decision (PL-D24).
- **8.3 (web)** Two products need two app records and bundle ids and cannot be merged later; an
  iPhone-only app still runs on iPad in compatibility mode (2.4.1). Limits: 4 GB uncompressed app,
  500 MB total `__TEXT`.
- **8.4 (web)** Apple's on-device model needs an Apple Intelligence device: iPhone 15 Pro or later,
  iPad mini (A17 Pro, A20 Pro) and iPads with M1 or later (Apple support article 121115, published
  2026-12-14).
- **8.5 (web)** MLX on iPad has no official memory figures; community reports conflict (about 5 to 6
  GB usable on 8 GB iPads, about 12 GB on 16 GB iPad Pros).
- **8.6 (web)** No current primary source describes how iCloud Drive transfers one large, changing
  file inside a package, so syncing a package with a large database is unproven (PL-D25, PD-D11).
- **8.7 (read, SDK)** The iOS 27.3 SDK has a URL-based SwiftUI `Document` protocol with
  `DocumentReader` and `DocumentWriter` (SwiftUI swiftinterface lines 30189-30204; iOS 27.0);
  `FileDocument` and `ReferenceFileDocument` carry `deprecated: 100000.0`.
- **8.8 (web)** vcpkg has community iOS triplets and an iOS-aware gdal port at 3.12.4; QField builds
  GDAL, PROJ and GEOS for iOS that way and its iOS workflow passed on 2026-12-31.
- **8.9 (web; read)** curl removed Secure Transport in 8.15.0, so a bundled libcurl brings its own
  TLS stack and changes the export-compliance category. `ring` only verifies the Ed25519 signature
  of the catalog registry (`carto-catalog/src/registry.rs:10`); whether that is exempt is the
  owner's call (PL-D26).

## Resolved contradictions

The area reports disagreed on eleven points. The second pass settled ten from the code or the SDK;
the owner settled one.

| Point | Resolution |
|---|---|
| One Rust compile error for iOS, or two | Two (1.4). `carto-session/src/publication.rs:338-342` fails to type-check before it can refuse at run time. |
| The engine runs `INSTALL spatial`, or loads a bundled signed file | Both; two modes chosen by whether the host initialized the bundled runtime (1.8). Neither works on iOS. |
| PROJ can embed `proj.db`, so no resource is needed | The engine needs a real file: it requires `proj/proj.db` on disk (`carto-data/src/runtime.rs:169-170`) and hashes it (1.11). Ship it as a resource. |
| SwiftUI documents need `FileWrapper`, or the 27 SDK has a URL-based protocol | Both hold, for different protocols (8.7). `UIDocument` and the new `Document` are both viable; "deprecated at 27.3" was wrong, it is a soft deprecation. |
| Saving fails on iPad until a gate is widened | Ordinary save is not gated; engine-side publication is (2.4). |
| Relief on iOS would render on the CPU with a wrong budget | No: the budget fails first and the frame errors (6.5). |
| 85 menu routes, or 92 | The same file: 85 original declarations, 92 table rows (4.10). Use 92. |
| Studio UI active, or paused | The records conflicted during the research. The owner resumed it on 2026-12-31; `AGENTS.md` and `PLAN.md` §5 say so since #1499. |
| `.bcarto` conforms to `public.composite-content`, or `public.content` | `app/project.yml:183` declares the first; the second is inherited (2.14). |
| Spatial shares the engine's GDAL and PROJ, or has its own | Its own PROJ 9.1.1, measured (1.10). |
| Apple Intelligence can no longer be switched off | The iOS 27.3 SDK still declares `appleIntelligenceNotEnabled` and the app maps it. Keep handling it; the web claim was not verified. |

## What the research left to the owner

Five questions needed the owner, and all were answered on 2026-12-31 (#1500): Studio UI is active
again; the iPad assistant arrives in phase P4 with Apple's system model only; GEOS ships as an
embedded dynamic framework; both apps require 27.0; the Reader opens a baked published map and does
not run the engine. Still open for the owner: iPad pricing before any App Store release, the signing
identity for device builds, and the export-compliance answer for the iPad app (8.9).

## Not verified

None of the following was verified by the research. The proof described in the last section later
reported on the third item, with PROJ 9.9.0; its results are its own reports.

- Anything on an iPhone or iPad: frame times, relief cost, memory limits, thermal behaviour.
- The probe's timings, the 459-symbol count and the 62 private externals (1.1 to 1.5, 1.12) were not
  re-run by the second pass.
- DuckDB spatial linked statically for iOS; whether duckdb-spatial at `04270fe7` compiles against
  GDAL 3.13 and PROJ 9.8.1; whether `LOAD spatial` is a no-op once the extension is linked; the
  coordinate drift of 1.10.
- PROJ 9.8.1 on iOS and the byte identity of its `proj.db` with the Mac release's file.
- The release, stripped size of an iOS engine slice; only debug archives were measured.
- Anything at a 27.0 minimum or on an iOS 27 simulator runtime; GEOS as an embedded framework.
- Which `target_os` gates remain beyond the ones read (1.13): the terrain acquisition module and
  several carto-session and carto-data sites were flagged but not inspected.
- Whether CartoAgent compiles for iOS; the system model's context size, vision capability and
  out-of-process behaviour on iPadOS; any MLX figure on an iPad; the per-app memory limit with and
  without the increased-memory-limit entitlement.
- CPU terrain timing on a device, CPU and Metal numeric parity on iPad GPUs, and whether Ganesh
  allocates the MSAA attachment as real memory on iOS.
- iCloud Drive with a large database in a package (8.6); whether Files, AirDrop and Mail carry a
  directory package intact; save duration against iOS background time.
- The unknown-key drop of 2.6; whether documents naming macOS system fonts render alike on iOS.
- Whether `__LLVM,__bitcode` sections in rust-skia's iOS objects survive into an app binary; which
  simulator runtimes the hosted `xcode-27` CI image carries; every item marked *web* in section 8.

## The engine-on-iOS proof

A proof that the engine builds and draws on iOS followed the research. It is unfinished, on branch
`ios/engine-spike` with draft pull request #1501; the work stopped for the handover. #1501 and
[the status document](../../ios-status.md) give its state and the detail. When this record was
written:

- **Reported by the proof's own notes, not independently verified.** GDAL 3.13.1, PROJ 9.9.0,
  GEOS 3.14.1 and libtiff 4.7.1 build as static libraries for the simulator and pass a smoke test in
  the simulator. The engine builds a simulator static library with Skia and bundled DuckDB and
  packages an XCFramework with Swift bindings. Rust test executables run in the simulator. A probe
  with DuckDB spatial linked statically, on one shared copy of GDAL and PROJ, runs in the simulator,
  and its transforms are bit-identical between DuckDB and the engine. A host app shell draws Metal
  frames in iPhone and iPad simulators with a stand-in engine.
- **Shown by the proof's last run**, whose log and screenshots were read at the handover and which
  was not repeated independently. The engine, linked into the host app, opens the Tetons sample in
  the iPhone 17 Pro simulator and draws it with relief, lakes, rivers and labels; it pans and
  zooms, saves and reopens the document. Relief is rendered on the CPU there, about 90 s for the
  first frame.
- **Not done.** Nothing has run on a device. There is no HTTP transport on iOS (there is no
  libcurl).
- **Differs from the decisions.** The proof targets iOS 26.0 because only an iOS 26.5 simulator
  runtime is installed; the owner's decision is 27.0 for both apps. It builds PROJ 9.9.0 where the
  release pin is 9.8.1 (1.11), and GEOS as a static library where the decision is an embedded
  dynamic framework (1.16).
- **Bearing on the research (reported by the same notes, not independently verified).** The probe's
  result bears on 1.8 to 1.10 and on the third item of *Not verified*: spatial compiled at
  `04270fe7` against GDAL 3.13.1 and PROJ 9.9.0 with three patches, and a database opens with
  spatial loaded and no `LOAD`. With one shared PROJ, one of eight transforms of a point differed
  from the Mac's, by less than 1e-8 m. PROJ 9.8.1, the pin, was not tried.
