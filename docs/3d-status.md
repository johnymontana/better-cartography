# 3D scenes and publishing (milestone 21) — status and remaining work

**2027-01-02.** [Milestone 21](https://github.com/johnymontana/better-cartography/milestone/21),
"3D cartographic scenes and publishing", adds reusable 3D scenes to `.bcarto` projects: a scene
that exists without a page, model export (GLB and an artist kit), linked print views (Terrain
Frames and full-size proofs), survey import and drone photogrammetry, static web delivery and
physical relief. Its execution index is
[#1229](https://github.com/johnymontana/better-cartography/issues/1229). The owner selected the
milestone in full on 2026-12-31. It is built now but stays post-1.0: it gates no release and is
not a 1.0 commitment.

[#1267](https://github.com/johnymontana/better-cartography/issues/1267), the owner's selection
gate, and every issue labelled `needs-human` stay open for the owner. Implementation proceeds
while they are open, and no merge or agent action marks them satisfied. The one exception is
#1300, which the owner decided on 2026-12-31 and which closed with #1458. Read
[AGENTS.md](../AGENTS.md) first.

## What works today

The first 25 slices are on main. #1269 merged on 2027-01-01 and the other 24 on 2027-01-02,
as one local CI train.

| Area | On main | Issues |
|---|---|---|
| Scenes | Studio → View → 3D Scenes: create, rename, copy, relink and remove scenes; inspect elevation, coverage and gaps; navigate a bounded preview with Metal and a CPU reference; save and protect named views; style with linked colour and water masks; bind map features | #1269 #1271 #1275 #1277 #1278 #1279 #1280 #1283 #1286 |
| Preview budget | bounded work while navigating, and a finer centre that keeps the surrounding ridges | #1281 (code merged; open until its click path is checked in the running app) |
| Publishing | profiles, private staged builds with Stop, review of layer loss and rights before a transfer | #1297 #1298 #1299 |
| Models | true-scale GLB, relightable and painted GLBs with separate water and routes, artist kits | #1300 #1301 #1302 #1303 |
| Print | linked Terrain Frames on a page, required landmarks, route clipping, upright labels, preflight findings, a 300 ppi draft in Proof Room, full-page sRGB PNG | #1311 to #1317 |
| Protection | the authoring gate, protected copies and flattened handoff | #1343 (part; its remainder is in wave 6) |

**Scenes are read-only in release builds.** `scene_edit_blocker` in
`engine/crates/carto-session/src/terrain_scene.rs` allows scene edits only in debug or test
builds, or in a build compiled with `CARTO_SCENE_AUTHORING=1`, and only on a protected copy of
the project. `CARTO_SCENE_READ_ONLY` withdraws authoring at run time. The distributed Mac app
does not set the variable, so its users can open a project that holds scenes and cannot change
them.

The stack took project schema versions 33 to 39. The Reader's publish profiles take 40, so the
next slice that persists a new record takes 41.

**What was checked.** A local CI train of 32 pull requests, this stack included, ran every step of
`ci.yml` on main's tree at `f539e6d46`. The hosted Mac smoke suite ran on the 3D stack alone,
before the last fix in #1611 (every knockout was charged as a full canvas layer, which could stop
an ordinary map from drawing). The Studio suite covers the scene journeys with scripted input.
Nobody has walked through the scenes by hand on the merged tree, and the 3D renderers have no
golden images.

## Unfinished work left on branches

| Branch | What it holds | State |
|---|---|---|
| `issue-1318` (`f23f8fca4`) | #1318, self-contained SVG export: about 20 files. Folds the PNG export into a shared export module. | One commit, never compiled, no pull request. Merge main into it, then build and test. |
| `issue-1319` (`7a869f705`) | #1319, the render half of PDF export: 8 files under `engine/crates/carto-render/src/pdf`. | One commit, never compiled, no pull request. It needs #1318's export module, so move it onto #1318 first. |
| `design/studio-3d-scenes` | The 3D Studio design prototype, draft #1442. | Reference for the boards. Its Mac walk-through has not been run. |

## Remaining issues, by wave

Names, row counts and file counts for issues without code are the estimates of the planning
pass of 2026-12-31, made from the issue pointers and the layout. They were not checked against a
build.

Kinds: **agent** can be implemented by an agent; **person** needs a person before it counts;
**blocked** waits on another issue. "Needs" lists come from the index #1229 and match each
issue's own *Depends on* line.

Slices inside a group stack on each other and land as a short train of two to five pull
requests. "In parallel" means the module directories differ and only the shared registration
files overlap (see *Hazards*). Run at most two 3D build worktrees at once and one local CI run
at a time: a build tree takes 10 GB or more.

### Wave 1 — finish the existing slices

- **P08 #1318 — self-contained SVG export.** Agent; existing work above. Remaining: build,
  tests, a row for SVG export with its `TABLE` entry and citation, `make schemas`, a pull
  request. No schema bump, no menu item.
- **P09 #1319 — production PDF.** Agent. Needs #1318's export module. Remaining: session export,
  `page_export/pdf.rs`, FFI `terrain_proof.rs`, CLI `page.rs`, the Studio export sheet, one
  `page` row with `TABLE` entry and citation. No schema bump. Evidence needs a second PDF reader
  besides Poppler, and Stop during encoding. Geographic registration stays with #455 and this
  PDF path adds none. The acceptance text of #1319 still lists "plan-only georeferencing on a
  mixed page" among its checks; say in the pull request how that item was handled.
- **P10 #1320 — PDF/X-4 terrain page.** Agent. Needs #1319. Extends the ADR 0016 checks to
  terrain images, local effects and overlays: `carto-render/src/pdf/pdfx.rs`,
  `carto-session/src/print_delivery.rs` and `preflight/`,
  `app/Sources/Layout/PrintPreflightReview.swift`. The independent callas report needs a person;
  the acceptance text allows flagging it outstanding for P11.
- **S08 #1281 — preview budget.** Its code is merged. Check its click path in the running app,
  then close it.
- **A01 #1267 — select a bounded first release.** Person. Stays open.

P08 to P10 run beside wave 2: they work in `carto-render/src/pdf`, `svg` and `page_export`, and
wave 2 works in the fabrication modules.

### Wave 2 — physical relief

Delivers a sized fabrication profile, a watertight solid and a 3MF file that two slicers
read. The owner's order puts it straight after the existing slices; B01, B02 and B05 need only
#1300, #1299 and each other, so they can start now. One lane, serial,
stacked, one train of three. The 3MF writer can be developed against the #1336 branch while
#1336 is in review. B03, B04 and B06 are not placed in the stated order; the recommendation is
a second lane beside wave 3 (his second answer below).

- **B01 #1335 — size a relief, true and exaggerated heights.** Agent. Needs #1300, #1299. A
  fabrication profile record (one horizontal scale, orientation, process limits, base, rim,
  vertical factor) in `carto-core` with a command; derived millimetre sizes; session module,
  FFI, CLI, a Studio panel in the scene workspace. Schema: yes, 41 if first.
  3 to 4 `terrain` rows. About 30 to 35 files. Acceptance is numeric (12 × 8 km at 1:50,000
  is 240 × 160 mm; 220 mm bed warning).
- **B02 #1336 — watertight solid.** Agent. Needs #1335. A new geometry module (`carto-terrain`
  or `carto-core` `scene_mesh`): sample the approved grid at physical tolerance, weld, add
  walls and a planar bottom, check orientation, volume, edge use and self-intersection; a
  defect overlay in the preview. Schema: none if the void policy lives in the B01 profile.
  1 to 2 rows. About 30 files. Acceptance compares against an independent mesh checker: name
  the tool in the pull request.
- **B05 #1339 — 3MF in two slicers.** Agent. Needs #1336. A 3MF package writer (millimetres,
  named objects, build items, transforms) with validation before commit, through the staged
  build of E02 and `carto-session/src/delivery.rs`; single body first. A zip dependency may be
  needed, and `Cargo.lock` is a hot file. No schema bump. 1 to 2 rows. About 25 files.
  Evidence needs two named slicers installed on the Mac, reading the file without auto-repair.
- **B03 #1337 — emboss a trail, cut a groove, tactile key.** Agent. Needs #1336, #1283.
  Project selected lines onto the solid, simplify in millimetres, raise or cut, add markers
  and an external key; recompute thickness and topology. General mesh booleans are the risk;
  embossing in the height grid before solidification avoids them where the geometry allows.
  Schema: yes (emboss settings per feature). 2 to 3 rows. About 35 files. Not beside D04.
- **B04 #1338 — split into numbered parts.** Agent. Needs #1337. Cut on a shared seam grid,
  closed mating walls, optional keyed connectors with calibrated clearance, ids and transforms
  per part. Schema: yes (numbering and placement are saved). 2 rows. About 30 files.
  Acceptance: the 240 mm example split for a 220 mm bed reassembles within 0.1 mm.
- **B06 #1340 — multipart STL kit compared with 3MF.** Agent. Needs #1338, #1339. One checked
  binary STL per part in millimetres, with unit note, transforms, a numbered assembly guide,
  feature key, clearances and checksums; the same split through 3MF; a staged folder write
  that keeps the previous complete kit. No schema bump. 1 to 2 rows. About 25 files. Evidence
  needs both formats in two slicers. Q04 depends on it.

### Wave 3 — survey

Imports existing survey products and inserts a reviewed site into regional terrain. It
follows relief in the owner's order. D01 goes first because every other D issue builds on its
records; then D02 and D03 in parallel (mesh reader and preview against geodesy and
statistics); then D04; then D05.

- **D01 #1306 — import orthomosaic, DSM and ground grid.** Agent. Needs #1286, #1300. A new
  `carto-core` record (`ReconstructionV1` and product records: role, CRS, vertical reference,
  date, hashes, coverage, licence) with commands; session import beside `asset_import.rs` and
  `terrain_source.rs`; `carto-data` raster readers. Schema: yes, the next free number. 4 to 5
  `terrain` rows, FFI, CLI, a Studio import sheet, possibly one menu item. About 40 files.
- **D02 #1307 — inspect an imported textured cliff (OBJ or GLB).** Agent. Needs #1306. A
  bounded OBJ and GLB reader (main has a GLB writer only), manifest-checked axes, scale,
  origin, CRS and winding, an isolated preview with overhangs. The preview of ADR 0017 is a
  height grid, so arbitrary triangles need a new render path in `carto-render/src/scene_mesh`
  and probably an ADR amendment. Schema: likely. 2 to 3 rows. About 35 to 40 files.
- **D03 #1308 — check registration against withheld survey points.** Agent. Needs #1306.
  Horizontal and vertical transforms, geoid resources, epoch and units in
  `carto-core/src/geo.rs` and `carto-data`; residual statistics kept apart from reprojection
  pixels. Schema: yes. 2 to 3 rows, FFI, CLI, a Studio review panel. About 30 files. PROJ is
  pinned at 9.8.1 (ADR 0009); geoid grids must be local files, with no download in this path.
- **D04 #1309 — insert a high-detail site into regional terrain.** Agent. Needs #1307, #1308,
  #1283. The largest survey slice: a composite surface with product priority, clip and mask,
  imagery blend, and feature binding to ground, surface or mesh. It works in
  `carto-render/src/terrain_scene.rs`, `feature_pick.rs`, `carto-session/src/scene_surface/`
  and `scene_feature`, the files of the refinement and the Metal path, so it starts only after
  the existing slices have landed. Schema: yes. 2 to 3 rows. About 45 files. Not beside B03.
- **D05 #1310 — compare two flight dates, replace a site reversibly.** Agent. Needs #1309.
  Sibling solutions stay immutable; one command swaps references, and Undo and Redo keep label
  offsets, cameras and product ids. Files: `carto-session/src/revision.rs`, `changeset.rs`, a
  compare view in Studio. Schema: probably none. 2 rows. About 25 files.

### Wave 4 — photogrammetry

Inventories drone photographs and drives one user-installed local photogrammetry worker
through planning, alignment, dense products and recovery. It follows survey because D06 needs
#1310. D06 can be built while the owner qualifies the worker (D07). D08 to D11 are serial:
they share one adapter and the jobs and journal files. If D07 is undecided when D06 merges,
D08 can be built against a fake worker and kept as a draft; otherwise move on to wave 5.

- **D06 #1322 — inventory hundreds of photographs.** Agent. Needs #1310, #1300. Streamed
  hashing and oriented thumbnails with bounded concurrency; a private manifest; exclusion
  flags for blur, duplicates and missing metadata. A new inventory record in `carto-core` and
  a session module beside `asset_import.rs`. Image metadata parsing may need a new dependency
  (licence check; `Cargo.lock` is hot). Schema: yes. 3 to 4 rows. About 35 files. The 480-entry
  fixture is generated, not committed.
- **D07 #1323 — qualify one local photogrammetry worker.** Person. Needs #1322. Install one
  worker (the plan names NodeODM/ODM); document API, version, container setup, the
  redistribution and licence review (#403, open in M6), locality and retention; measure
  capacity on named hosts (500 images, 32 GB RAM plus swap guidance). Output: a reproducible
  setup, a sample request and a capability matrix, or a defer decision.
- **D08 #1324 — plan a private local reconstruction.** Agent; its real-worker acceptance waits
  on D07. Needs #1323, #1298. A versioned adapter to the approved worker on a loopback-only
  endpoint (no redirects, no fallback), probes, typed job states, private staging, a resource
  estimate and explicit transfer consent. Files: `carto-session/src/jobs.rs`, `offline.rs`, a
  new adapter module, `carto-data/src/http.rs`. Test that a non-loopback endpoint is refused.
  Schema: yes. 3 to 4 rows. About 35 files.
- **D09 #1325 — inspect alignment, correct control, retry.** Agent. Needs #1324, #1308. A
  structure-from-motion request with camera priors and masks; sparse poses, connected
  components, match counts and residuals from worker reports; control observations across
  photos; retry from the real restart boundary. Same adapter and jobs files as D08. Schema:
  yes. 3 rows. About 35 files.
- **D10 #1326 — build and inspect dense products.** Agent. Needs #1325, #1307. Recipes mapped
  to the worker's supported stereo and orthorectification settings; dependency tracking and
  product hashes; a bounded preview with holes and confidence; an optional point cloud. Files:
  `terrain_source.rs`, `carto-data`, the D08 adapter. Schema: likely. 3 rows. About 35 files.
- **D11 #1327 — stop, recover after restart, adopt products.** Agent. Needs #1326, #1310.
  Journal ids and private staging across launches (`job_journal.rs`, `job_cancel.rs`), job
  states, status polling after a disconnect, atomic promotion of selected products
  (`package_io`), cleanup per policy. Schema: probably none. 2 to 3 rows. About 35 files.
  Fault-injection tests: Stop at upload, solve and adoption; a crash during staging.

### Wave 5 — web

Delivers a static, self-hosted terrain tour and a mesh viewer. It was blocked at its first
issue: W01's first task reuses the static delivery of #89, which is open in the Post-1.0
milestone with no comments and starts with publisher discovery by a person. The owner
removed the block (his fourth answer below): W01 implements the minimal static bundle contract itself,
#89 later adopts or extends it, and nothing waits on #89. W04
also needs D04. Order: W01, W02, W03, then W04 and W05 in parallel (the mesh viewer against
the static-site verifier).

- **W01 #1329 — author a portable terrain tour.** Agent; no longer blocked on #89 (decision
  4). Needs #1300 and #1299; the issue also lists #89, which the owner's answer replaces. The
  primitives exist in `carto-session` (`pmtiles.rs`, `vector_tiles.rs`, `publication.rs`,
  `delivery.rs`), but there is no MapLibre bundle contract, so W01 writes the minimal one
  first. Then: a tour record
  (start view, limits, stops, approved layers) with commands, a Studio tour editor, CLI.
  Schema: yes. 4 to 5 rows. About 40 files.
- **W02 #1330 — tiled DEM with continuous routes.** Agent. Needs #1329; technically
  independent of #89 but sequenced after W01. One documented MapLibre raster-DEM encoding,
  seam buffering, stable public ids, nodata, a rebuild of all levels from redacted inputs.
  Files: `carto-data/src/raster_pmtiles.rs`, `carto-session/src/pmtiles.rs` and
  `vector_tiles.rs`, `carto-terrain` sampling. No schema bump. 1 to 2 rows. About 25 files.
- **W03 #1331 — self-contained MapLibre viewer.** Agent. Needs #1330. Bundle a pinned local
  MapLibre GL JS and PMTiles reader, styles, fonts, sprites and credits; camera limits;
  picking synchronised with an accessible list; keyboard controls and text equivalents. It
  brings third-party JavaScript into the repository: decide where it lives, pin versions and
  add notices (#403). No schema bump. About 30 files plus assets. Evidence needs a real
  browser run with graphics disabled and an interrupted tile load.
- **W04 #1332 — interactive mesh tour with an overhang.** Agent. Needs #1331, #1309, #1302. A
  bounded GLB (from G02) with a pinned local Three.js viewer, a sanitised feature index, orbit
  constraints, authored cameras, depth-based picking and the shared accessible alternative.
  Schema: possibly (tour mode). 1 to 2 rows. About 30 files plus assets.
- **W05 #1333 — verify and update a versioned static site.** Agent. Needs #1331. Index, hashed
  local assets, manifest, checksums, notices and host instructions; a verifier for base paths,
  media types, CORS, byte ranges, cache policy and unexpected connections. Files:
  `carto-session/src/delivery.rs` and `publication.rs`. Files only, no upload; test with a
  loopback static server. No schema bump. 2 rows. About 25 files.

### Wave 6 — recovery

Shows that one scene rebuilds all four deliveries and that interrupted deliveries recover
without leaking restricted data. It sits late because Q04 is the join point of every family:
it needs #1303, #1320, #1327, #1332, #1333 and #1340 merged. The Q01 remainder and the
groundwork for the Q05 harness under `scripts/` can run in parallel before that.

- **Q01 #1343 — remainder.** Agent. Backup and recovery, interrupted upgrade, absent source,
  expired entitlement, a clean-machine round trip, and the same protection for each new
  product type (reconstruction, tour, fabrication).
- **Q04 #1346 — rebuild four deliveries after a reflight and a shoreline edit.** Agent;
  blocked until the six issues above are merged. A small deterministic cross-destination
  fixture (cliff, ground grid, shoreline, trail, two lookouts, closure) with expected
  dependency sets, tested through the session and CLI: `changeset.rs`, `export_presets.rs`, a
  fixture beside `testdata/tetons`. No schema bump, no rows. About 15 to 20 files.
- **Q05 #1347 — audit distributed bytes, recover interrupted deliveries.** Agent. Needs #1346.
  A repeatable harness under `scripts/` with seeded private content that decodes nested
  packages, textures, PDFs, tile archives, thumbnails and logs, checks requested URLs and
  exercises Stop at every writer stage; fault injection in `job_journal.rs` and `offline.rs`.
  Positive controls must catch contaminated samples. No schema bump. About 15 to 20 files.
  Uses #403.

### Wave 7 — qualification

Q02 and Q03 run in parallel (engine, agent and evals against app accessibility). Both need
only existing slices, so they could start after wave 1 if the owner allows it. Then come the
owner's spikes P11, D12, W06 and B07, then Q06, then the epic. They are last because each
needs a finished family and evidence that an agent cannot produce.

- **Q02 #1344 — the assistant compares views without moving pinned type.** Agent. Needs
  #1314, #1299. Inspect and action schemas for view comparison in
  `carto-session/src/capabilities` and `proposal`, agent tools in `app/Packages/CartoAgent`,
  conformance cases and eval tasks under `evals/`. No schema bump. 2 to 3 rows. About 30 files
  plus eval tasks. Acceptance needs the extended local suite (at least 100 tasks, 95 %
  supported correctness, #404) run with an installed local model, and network-denied evidence.
- **Q03 #1345 — scene edit and delivery with keyboard and VoiceOver.** Agent. Needs #1315,
  #1302. An accessibility audit and fixes across `app/Sources/Document/Studio*.swift` and
  `app/Sources/Layout/Terrain*.swift`: named controls with units, focus return, keyboard
  equivalents, announcements, reduced motion, layouts at 800 × 500 and 900/1,100 points. App
  only; no schema bump, no rows. About 25 files; the checklist grows with each destination.
  Acceptance needs a person running VoiceOver.
- **P11 #1321 — qualify real publication proofs.** Person. Needs #1317, #1318, #1320. No code.
  8 to 12 working authors, counterbalanced tool order, two independent blind reviewers, Tetons
  and a low-relief case, a physical press proof and an independent callas PDF/X-4 preflight.
  Target: at least 25 % lower median paired revision time with no lower quality grade.
- **D12 #1328 — qualify a real 480-photo flight.** Person. Needs #1327, #1302. No code. A
  licensed real flight (320 nadir, 160 oblique) with withheld survey checks, run on named
  machines, and a deliberately broken variant (disconnected groups, blur, datum error). A
  generated inventory cannot count.
- **W06 #1334 — qualify viewers on desktop and mobile browsers.** Person. Needs #1332, #1333.
  No code. Named Safari, Chromium, Firefox, iOS Safari and Android Chrome versions and
  devices; a separate static host; 5 s and 4 MB to first usable view on the named phone at
  10 Mbps and 100 ms RTT; keyboard, screen reader and reduced motion.
- **B07 #1341 — printed coupon.** Person. Needs #1340. No code. A named material, printer,
  orientation and process; tolerances frozen before printing; a coupon measured by hand;
  tactile route-finding with intended readers. Slicer-only evidence cannot pass.
- **Q06 #1348 — signed release review.** Person. Needs #1321, #1328, #1334, #1341, #1343,
  #1344, #1345, #1347. No code. A signed candidate on a clean Mac; hashes, OS, hardware,
  reader versions, measured limits, unsupported profiles, signatories and a launch or defer
  decision per destination; a rehearsal of disabling creation while repair and export keep
  working. Simulated or skipped evidence cannot pass. Points to #393, #396, #397, #398.
- **#1229 — epic.** Person. Owner acceptance after #1348. The index lists only #1223 as its
  dependency; in practice it closes last.
- **G04 #1304 — tabletop USDZ (optional).** Person first: the owner approves a recipient and
  names the tested OS and app. Needs #1303. Then agent work: a USDZ writer beside
  `carto-session/src/scene_glb`, one or two rows, CLI and a Studio export option; no schema
  bump expected; about 20 to 25 files. Acceptance needs a check on the target Apple device.
- **G05 #1305 — OBJ and MTL for a legacy recipient (optional).** Person first: a named
  recipient and importer. Needs #1302. Then agent work: an OBJ/MTL writer beside `scene_glb`,
  a staged folder write that preserves the previous complete folder, one or two rows, CLI and
  a Studio option; no schema bump expected; about 20 files. Evidence: the named importer opens
  the bundle offline from a directory with spaces.

## What only a person can do

Eight open issues carry the `needs-human` label: #1229, #1267, #1321, #1323, #1328, #1334,
#1341 and #1348. G04 and G05 do not carry it but cannot start without a named recipient. The
arrangements marked long lead gate the last wave and take calendar time, so the plan
recommends starting them now.

| What | Issue | What the person supplies | What it gates |
|---|---|---|---|
| Selection record | #1267 A01 | A decision register on the issue (scene, GLB and print against the simplest aligned DEM kit; selected slice, exclusions, accountable owner, budget, schedule), or a statement there that the selection of 2026-12-31 replaces the discovery | Closing #1267. Every S, E, G and P issue formally descends from it. |
| #89 decision | #89, for #1329 W01 | Whether W01 may implement the minimal static bundle contract itself, whether #89 is done first, or whether the web wave is deferred | W01 to W06, and through Q04 the recovery and qualification waves |
| Worker install (long lead) | #1323 D07 | One local photogrammetry worker chosen and installed; API, version, container setup and the redistribution and licence review (#403) documented; capacity measured on named hosts; the capability matrix or a defer decision published | Real-worker acceptance of D08 to D11, D12, and Q04 through #1327 |
| Licensed flight (long lead) | #1328 D12 | A licensed real flight of 320 nadir and 160 oblique photographs with withheld survey checks; it and a deliberately broken variant run on named machines; sensitive evidence kept private | #1348 |
| Authors and press proof (long lead) | #1321 P11 | 8 to 12 working authors recruited, two independent blind reviewers, a physical press proof, timed paired revisions on named machines | #1348 |
| Slicers and printer (long lead) | #1339 B05, #1340 B06, #1341 B07 | Two named slicers installed on the Mac (B05, B06). Material, printer, orientation and process chosen, tolerances frozen, a coupon printed and measured, tactile route-finding with intended readers (B07) | Acceptance of B05 and B06; #1348 through B07 |
| Browsers and host (long lead) | #1334 W06 | Named browser versions and devices, a separate static host, first usable view measured on the named phone, keyboard, screen reader and reduced motion checks | #1348 |
| Preflight (long lead) | #1320 P10, #1321 P11 | An independent callas PDF/X-4 preflight report | Evidence for P10 (or an explicit "outstanding" note) and P11. M5's #914 waits on the same tool. |
| Local model | #1344 Q02 | The local model installed (the 4B pair), so the 100-task suite can run | Acceptance of Q02 |
| VoiceOver pass | #1345 Q03 | A real VoiceOver pass | Acceptance of Q03 |
| Second PDF reader | #1319 P09 | A second PDF reader besides Poppler | Evidence for P09 |
| Signed release review | #1348 Q06 | The signed candidate built and tested on a clean Mac; hashes, versions, limits and signatories collected; disabling creation rehearsed; launch or defer decided per destination | #1229 |
| Owner acceptance | #1229 | Acceptance of the epic after #1348 | Closing the milestone |
| Optional exports | #1304 G04, #1305 G05 | A named and approved recipient, with OS and app for G04 and the importer for G05. G04 also needs a check on the target Apple device. | Any work on G04 or G05 |

## What the owner decided on 2026-12-31

1. Physical relief (#1335, #1336, #1339) is the next step after the existing slices.
2. The rest of physical relief (#1337, #1338, #1340) follows #1339 as a second lane beside the
   survey wave.
3. P09 #1319 and P10 #1320 close the existing slices, in parallel with physical relief.
4. W01 #1329 implements the minimal static bundle contract itself; #89 later adopts or extends
   it, and nothing waits on #89.
5. #1300 is a go on one M4 Max only: bounded GLB geometry and linked Terrain Frames. The 16 GB
   and 24 GB Macs are excluded, and no release claim is made.
6. He arranges four groups himself: photogrammetry (the worker and the licensed flight), print
   proofing (the authors, the press proof and the callas preflight), fabrication (two slicers, a
   printer and a material) and web review (browsers, phones and a static host). Each final issue
   stays blocked until its arrangement exists.
7. G04 #1304 and G05 #1305 stay open and unscheduled. No agent starts them.

**Still open:** how the selection is recorded on #1267. The issue still says to pause without an
affirmative selection, and #1229 still asks for one under #420; both texts predate his direction.
Changing them is his.

## Hazards

### Rules that apply to every slice

- **Shared registration files.** No two slices are fully disjoint. Every slice adds lines to
  `schemas/capabilities.json`, `schemas/project.schema.json`,
  `engine/crates/carto-session/src/lib.rs`, `capabilities/mod.rs`,
  `capabilities/adapters/mod.rs`, `engine/crates/carto-ffi/src/lib.rs` and
  `engine/crates/carto-cli/src/main.rs`; to `engine/crates/carto-core/src/project.rs` when it
  raises the schema; to `app/Sources/App/MainMenu.swift` when it adds a menu item; and most add
  to `app/StudioSmokeTests/StudioSceneSmoke.swift` and `scripts/studio-ui-smoke.sh`. The slice
  that merges second merges main, runs `make schemas` again and takes the next schema number.
  Never merge the JSON by hand: it is generated, and `committed_capabilities_json_is_up_to_date`
  fails when the committed file differs from the registry.
- **Schema numbers.** A slice takes a number only when it persists a new record, in merge
  order. The next free number is 41. Another stream that lands first takes it.
- **The conformance table.** Every `page.*` and `art.*` row needs an entry in `TABLE` in
  `engine/crates/carto-session/src/capabilities/adapters/context_page_tests.rs` (#911), and an
  implemented row must cite a test that names it
  (`m5_capability_rows_cite_conformance_tests` in `engine/crates/carto-testkit/src/m5.rs`). Two
  slices that each add rows can pass side by side and fail together on main. Check both after
  merging main.
- **Closing keywords on issues that must stay open.** A commit that says "Closes #N" closes the
  issue when it reaches main, whatever the pull request body says. Write `Refs` for an issue
  that waits for a person, and reopen it if a merge closes it.
- **The Studio route inventory.** `StudioRouteTests` requires every menu item to have a row in
  `docs/design/studio-routes.md`. Add the row in the pull request that adds the menu item.
- **Hot files shared with the other streams.** Q02 shares the `CartoAgent` tool files with
  M5.2. Q03 and every Studio panel share `MapWindowController.swift`, `StudioWindow.swift` and
  `MainMenu.swift` with milestone 20. `Cargo.lock` and the schema JSON are shared with
  everyone.
- **CI authors scenes, releases do not.** The App job in `.github/workflows/ci.yml` sets
  `CARTO_SCENE_AUTHORING: '1'`, so a passing gate does not show what a distributed build allows.
- **Do not revert a single 3D pull request.** Several middle commits of the stack were never
  built alone. Roll back with the authoring gate or by reverting a range.
- **D04 and B03 never at the same time.** Both work in `scene_surface`, `scene_feature` and
  the mesh preview.

### Open problems that are not owner decisions

- **New ground that may need ADRs and could stretch a wave:** arbitrary-mesh rendering (D02,
  D04) beyond the height grid of ADR 0017, mesh booleans (B03), vendored JavaScript viewers
  (W03, W04) and offline geoid grids (D03).
- **Hardware and tools only the owner has:** a 16 GB Mac (ADR 0018 used one M4 Max; #509 and
  #511 are unmet), callas pdfToolbox, slicers, a printer and phones.

The stacking, restack and landing notes of 2026-12-31 are in this file's history before
2027-01-02.
