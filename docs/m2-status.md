# M2 Terrain v1 — execution and evidence

**2026-11-01 checkpoint:** M2 is done. The milestone is closed with 27 issues and none open,
including the exit issue [#40](https://github.com/johnymontana/better-cartography/issues/40),
#476 and #320; the internal preview is `v0.2.0-m2` ([release notes](releases/m2-preview.md)).
The text below is the execution record as it stood.

**Scope reconciled 2026-10-12; acceptance remains open.** The owner-approved
[revised #40](https://github.com/johnymontana/better-cartography/issues/40) is the
Terrain v1 execution/acceptance index. Required order is **M2 v1 → M3 v1 → M3.5 v2
→ M4**, then the existing later milestones. Documentation issue
[#480](https://github.com/johnymontana/better-cartography/issues/480) closed with
[#481](https://github.com/johnymontana/better-cartography/pull/481), merged as
`f5ceee293ba19f190944776ffe0d209301002516`.
Later on October 12, the owner explicitly resumed revised M2 and requested a new
active goal. Authorized work follows the queue below; the scope amendment alone
authorized no restart or release. This record changes only documentation.
Read [AGENTS.md](../AGENTS.md) and
[the accepted M1 handoff](m1-status.md) first.

The record began on 2026-10-11 at main `dd1fc4bc696118928e220c0ab2aed22f2e58a675`.
The scope reconciliation recorded main `35df1df90edf860ef00613f994caa3cb8f78110d`.
The current integration baseline, after the v1 implementation and #36 authoring closeout,
#476 local-input integrity, #490 projection lookup and #488 contour export corrections, is main
`033e6cc2e28f90146abbef0ac8436ff10c5d0fc9`.
Scene integration, native editing and Final export are merged. The owner-reported
180-second basic workflow, #36 closeout and #476 local-input integrity are accepted;
v1 qualification remains open and distinguished below. Historical test tuples remain evidence for
those exact artifacts, not new execution on current main.

The old milestone-3 summary still described the two-cartographer Eduard exit when
this reconciliation began. The description was reconciled on October 12 to the
owner-approved scope in revised #40, preserving title, state and due date. Use the current
[milestone summary](https://github.com/johnymontana/better-cartography/milestone/3)
and #40; the earlier full-terrain boundary is historical, not an extra M2 dependency.

## Implementation order

Execution began with #309 and #310, followed by #29. The explicit
**Depends on** section of each issue controls readiness; references in its body are not extra blockers.
Dependencies must merge before implementation of dependent features begins.

| Issues | Scope | Current state |
|---|---|---|
| #309 | Typed document/coordinate contracts | Merged in [#333](https://github.com/johnymontana/better-cartography/pull/333) |
| #310 | Analytical fixtures and regression harness | Merged in [#332](https://github.com/johnymontana/better-cartography/pull/332) |
| #29 | Bounded elevation sources, units, mosaics and terrain encodings | Merged in [#334](https://github.com/johnymontana/better-cartography/pull/334) |
| #30 | Bounded CPU/Metal executor | Merged in [#337](https://github.com/johnymontana/better-cartography/pull/337) |
| #311 | Session commands, transactions and persistence | Merged in [#364](https://github.com/johnymontana/better-cartography/pull/364) |
| #31 | Shading primitives and weighted shade combination | Merged in [#392](https://github.com/johnymontana/better-cartography/pull/392) |
| #32 | Ground-unit generalization and map-scale blend | Closed by [PR #470](https://github.com/johnymontana/better-cartography/pull/470), merged as `e220e49e` after exact-current-base CI and review of [executed engineering/DPI evidence](../testdata/terrain/generalization/final-export/README.md) |
| #312 | Local light and horizon AO | Closed by [PR #474](https://github.com/johnymontana/better-cartography/pull/474), merged as `2cc3058b` after exact-current-base CI and review of [Alps/Somme, native Preview, Final export and executed portable-helper evidence](../testdata/terrain/local-illumination/README.md) |
| #33 | Tone and blends | Merged in [#406](https://github.com/johnymontana/better-cartography/pull/406) |
| #313 | Masks | Closed by [PR #473](https://github.com/johnymontana/better-cartography/pull/473), merged as `30243e4c` after exact-current-base CI, retaining the [fixed one-pixel exported-shoreline oracle](../testdata/terrain/shoreline-reference/README.md) |
| #314 | Tint | Closed by [PR #482](https://github.com/johnymontana/better-cartography/pull/482), merged as `b14fcc21` after exact-current-base CI, varying-ramp 150/300/600-DPI export and actual native RGB edit/Undo/Redo/reopen |
| #34, #316 | Contours and slope/aspect class polygons | Contours merged in [#418](https://github.com/johnymontana/better-cartography/pull/418); classes merged in [#459](https://github.com/johnymontana/better-cartography/pull/459) after exact CI and final-product native checks |
| #35, #315 | Scene integration and georeferenced raster/SVG export | Scene #462 accepted; export [#464](https://github.com/johnymontana/better-cartography/pull/464) merged as `a98be4e6` after exact CI/native/QGIS and CLI equivalence; #315 closed |
| #36 | Native authoring | Closed following [#485](https://github.com/johnymontana/better-cartography/pull/485), merged as `43d75897`; [owner-reported 180-second walkthrough and native evidence](qa/terrain-authoring-walkthrough.md) retain their recorded variations and exact #484/#485 provenance |
| #471 | Focused numeric autosave correctness | Closed by [PR #475](https://github.com/johnymontana/better-cartography/pull/475), merged as `7729226a`; exact-current-base CI, six native checks and ordinary valid Tab/Shift-Tab passed |
| #476 | Local-input integrity | Closed by [#486](https://github.com/johnymontana/better-cartography/pull/486), merged as `27c11e7c` after exact-current-base CI; earlier `d2e8237` and corrected `235b0e8` native/OS-denial records remain artifact-separated |
| #320, #40 | V1 qualification and owner acceptance | [Final Release matrix and native checks](qa/terrain-qualification-evidence/run02/RESULTS.md) complete at `230f8b9`: 88 valid previews, 44 exports, three memory cases and three export-cancel passes. All full-size preview p95 values meet the accepted <3 s limit. [PR #487](https://github.com/johnymontana/better-cartography/pull/487) records final CI/merge; [#40](https://github.com/johnymontana/better-cartography/issues/40) records owner handoff. |
| #488 | Labelled contour visual export | Closed by [#489](https://github.com/johnymontana/better-cartography/pull/489), merged `033e6cc2` after 19-stage exact CI and corrected-app Alps/Somme Final/native PNG comparison; [closeout](qa/terrain-qualification-evidence/contour-export-closeout.json) retains historical failures and incomplete CI02 |
| #490 | Projection metadata lookup race | Closed by [#491](https://github.com/johnymontana/better-cartography/pull/491), merged as `da2810de` after exact CI and bounded healthy-startup/native PNG checks; [completion provenance](qa/terrain-qualification-evidence/projection-lookup-followup.json) preserves the first disk-guard-incomplete run and original501f measurement identity |
| #317, #318, #477, #478, #479 | Required Terrain v2 | Open in milestone 12; execute after accepted M3, before M4; frozen development branches are not shipped v1 capabilities |
| #37, #319, #38, #39 | Optional dataset/neural research | Owner deferred to [separate follow-up](https://github.com/johnymontana/better-cartography/milestone/10); remains open |

The owner explicitly elected on 2026-10-11: **“Defer optional neural work;
complete required M2.”** Issues #37, #319, #38 and #39 remain open in
[Optional neural relief — deferred follow-up](https://github.com/johnymontana/better-cartography/milestone/10),
with the decision recorded on each issue and #40. This satisfies the optional-work
scope disposition; it does not claim implementation, a negative experiment or
research acceptance. Future neural work requires an explicit owner election and
scope/budget. No paid compute, data purchases or model downloads are authorized.
The October 12 amendment changes required-terrain scheduling only; it does not
resume this optional research or mark transferred work complete.

## Resume queue and retained scope

Recheck live issue dependencies, PR heads and current main before each step. The
October 12 audit found ten open M2 issues and no explicit dependency on
#317/#318/#477/#478/#479; references to them are dispositions. Milestone counters
can include pull requests and are not the issue inventory.

The #480 scope handoff, #471 focused-text correction, #32 generalization, #312
local illumination, #313 masks and #314 tint are closed after their exact-current-base
gates. #471's final native Tab/Shift-Tab and #314's actual RGB persistence checks
also passed.

1. #476 local-input integrity closed in #486 after its exact-current-base gate.
   #36 is closed with the accepted 180-second owner report and consolidated
   native evidence in #485; no repeated human attempt or retouch dependency is added.
2. Projection lookup #490 and labelled-contour export #488 are closed in #491/#489.
   Qualify #320 on the final v1 artifact; reconcile the accepted native/visual evidence with
   that source, then obtain final owner handoff acceptance. Reuse the
   recorded one-cartographer result without requiring another attempt.
3. Begin M3 #321/#41 under #50. Milestone 12 and optional milestone 10 do not block
   this transition. After M3 acceptance, complete #317 → #318 → #477 → #478 → #479
   before M4. #317 supplies compatibility tests; #318 owns integrated replacement,
   so neither feature depends on the other's acceptance in a cycle.

The owner's explicit resumption permits work on revised M2; current task authorization
controls each queue item. Scope reassignment itself grants no pending-PR merge or
release permission. Exact-current-base review/CI and native rules still apply.

| Commitment | Required owner and limit |
|---|---|
| Supported managed/local linked sources; cold offline integrity; missing/changed source/projection diagnostics | M2 #476: already-local inputs/resources, real network denial and disposable-cache removal; no silent replacement or download |
| Baseline memory/cancel, 512/2048 preview and output/persistence integrity | M2 #320; named hardware, actual Release evidence and explicit latency-miss disposition |
| Lighten/darken and painted masks on a fixed edit grid | M3.5 #317; retain frozen implementation work, not an accepted v1 feature |
| Compatible replacement/relink, retained old/new sources, ambiguous manual-override review and remote AOI preparation | M3.5 #318; hands stable interfaces to M4 #360 |
| New retouch/refresh/preparation agent actions and collaborative scenarios | M3.5 #477, using the M3 runtime/manifest and unchanged qualification standard |
| Full retouch/refresh/model contention, remote offline preparation and original 100M-cell <1-second GPU goal | M3.5 #478; not a v1 pass or waived requirement |
| Full customer workflow and two independent cartographers/Eduard comparison | M3.5 #479; required before 1.0, distinct from v1 visual sanity |

## M3 capability mapping and proposed issue wording

Older #328/#50 “required M2” references mean revised #40 under the dated owner
scope decision. #328 v1 covers **every shipped node and parameter**, masks/ramps,
contours/classes and lineage, editor graph operations/compare/presets, local-source
and dependency inspection, progress/cancel and every supported export setting.
#321 inventories source entry points and truthful availability; retouch, compatible
replacement/conflict resolution and automated offline preparation remain unavailable
until implemented/qualified. No placeholder tool may claim them complete.

Current shared API ownership anchors (source inspection, not new qualification):

| V1 adapter surface | Existing implementation |
|---|---|
| Import/settings, gestures and presets | [session terrain](../engine/crates/carto-session/src/terrain.rs), [catalog](../engine/crates/carto-session/src/terrain/catalog.rs), [editor](../engine/crates/carto-session/src/terrain/editor.rs) |
| Masks and selected-content identity | [terrain masks](../engine/crates/carto-session/src/terrain_masks.rs) |
| Contour/class generation, regeneration and lineage | [derived terrain](../engine/crates/carto-session/src/derived_terrain.rs); existing regeneration remains v1, distinct from DEM replacement/conflict review |
| Render status, cancellation and retry | [render controller](../engine/crates/carto-session/src/terrain_render/mod.rs), [typed render FFI](../engine/crates/carto-ffi/src/terrain/render.rs) |
| Local-source verification | [terrain FFI](../engine/crates/carto-ffi/src/terrain.rs) `verify_terrain_sources`; inspection does not imply refresh/relink |
| Durable physical output and coordinate context | [export capture](../engine/crates/carto-session/src/map_export/capture.rs), [context](../engine/crates/carto-session/src/map_export/context.rs), [export FFI](../engine/crates/carto-ffi/src/map_export.rs) |

#50 still requires **100% of implemented capabilities**, fully local language/vision
inference, collaboration/manual-edit preservation, critical-integrity suites and
actual-model qualification: at least 100 tasks, at least 95% on each of three runs.
Its #325 hardware/resource requirements, including actual 16-GB evidence, are unchanged.
This scheduling split neither reduces that coverage denominator nor fabricates v2
capabilities. #477 extends the same manifest/runtime/scenarios when v2 ships.

The following is proposed exact follow-up text for the M3 issue owners. **This PR
has not edited #328, #50, #321, #41 or any other-milestone issue.**

**#328 title:** `M3 capability adapters: complete Terrain v1 operations and local-input workflows`

**#328 dated scope amendment:**

> Under the owner-approved 2026-10-12 split in #40, required M2 means the accepted
> Terrain v1 baseline. Keep complete typed coverage of all shipped terrain nodes
> and parameters, masks/ramps, contours/classes and lineage, editor/compare/presets,
> local-source/dependency inspection, progress/cancel and supported exports. The
> region/stroke retouch task, replacement/relink/conflict/automated-offline-preparation
> task and those portions of the end-to-end refresh scenario transfer to #477 after
> #317/#318; they are not #328 dependencies. Keep v1 create/refine/save/reopen/export,
> local-input verification and cancel/stale/missing-asset/invalid-unit preservation
> tests. Unavailable v2 operations must be reported unavailable, never fabricated.
> Existing dependencies and local-only/complete-implemented-capability standards
> remain unchanged; no completed acceptance is implied by this amendment.

**#50 dated scope amendment:**

> “Required M2” means Terrain v1 as accepted under revised #40. Complete coverage
> remains 100% of capabilities actually implemented at the qualification commit,
> including the full #328 v1 mapping; future v2 features are unavailable until shipped.
> Retouch, source replacement/relink/conflict review and automated offline preparation,
> with their collaborative scenarios, are retained by #477 after #317/#318. Keep all
> v1 native/CLI/shared-command, local-input offline, save/reopen/export and deliberate-
> edit preservation scenarios. This changes no local-only inference rule, collaboration
> or critical-integrity gate, actual hardware/model requirement, or >=100-task / three
> runs / >=95%-each threshold. #321 records truthful availability; #477 extends the
> same production runtime and evidence when v2 is implemented. No unsupported operation
> or mocked/skipped qualification is counted as success.

## Current merged and pending evidence — 2026-10-13

- **#476 accepted baseline:** #486 merged as `27c11e7cea2f54e5bd316fcd413a92514e8cc9e1`,
  tree `424793ed689fac242bded4a5aa84a3d86a6755bc`, identical to tested merge
  `e4bd05f6353eebcc92f8569c7d36f53961822d95`, base `43d75897`, head `3c288c1e`.
  [The exact receipt](qa/terrain-qualification-evidence/accepted-476-ci.json) records all 19 stages,
  1,287 Rust passed / eight existing ignored, 114 Swift, 21 Python, maximum scene A/B +1.5%
  and immutable cache publication. Historical native source identities remain unchanged.
- **#490 accepted correction (October 13):** #491 merged as `da2810de9c12875bf9cf7a6059f2d47b856dbe16`,
  tree `05b46d2f78bde8f05b396ad04627576d8344d816`, identical to tested merge `3537b9dc`
  (base `27c11e7`, head `28c31b2`). [Completion provenance](qa/terrain-qualification-evidence/projection-lookup-followup.json)
  records 19 passed CI stages, 1,289 Rust / eight ignored, 114 app and 21 Python tests,
  maximum scene A/B +0.6%, and immutable cache publication. The first disk-guard-stopped
  attempt remains incomplete. Bounded Debug-Swift/Release-Rust native startup and fixed PNG export
  passed: 1181-square RGBA PNG/PGW/PRJ equal the same-source Debug CLI and original501f control;
  inputs unchanged. Initial background blank and subsequent raised-window Final are both retained.
  No performance transfer or repeat offline matrix is claimed; the separate final Release cohorts are recorded below.
- **#320 measured checkpoint (October 12 local / October 13 UTC):** measured source `501f439`
  and Rust+Swift Release artifacts passed pre-PR 1,296 Rust / eight existing ignored,
  116 Swift and 25 Python checks. [The report](qa/terrain-qualification.md) retains all 88
  preview attempts, 44 Final exports and three increasing-extent memory jobs. Original
  Pillow-reporting failures were corrected only by additive validation of the same outputs;
  original three import NOT_EXERCISED rows remain beside one observed hash-phase run.
  Warm 2048 p95 misses against the original 2 s reference are 2.100198/2.313709/2.158148 s.
  On October 13 the owner explicitly accepted strictly <3 s; original measurements remain unchanged.
  Native process/sampler exited 0; current presentation, Cancel/retry/parent close and
  persistence audit passed within stated limits. Map-scale timer autosave and modal import-Quit
  remain NOT_EXERCISED; explicit Save continuity and separate render-close passed. Separate #488
  candidate `fa805fe2` now exports both labelled maps with scoped output visual review and pre-PR
  1,311 passed/eight ignored, strict Clippy and formatting. Later accepted #489 merge `033e6cc2`
  passed 19-stage CI with 1,313 Rust/eight ignored,114 app and 21 Python checks, max scene A/B +0.7%,
  and corrected native Final/PNG comparisons on both maps; see [closeout](qa/terrain-qualification-evidence/contour-export-closeout.json).
  The integrated source was frozen at `230f8b9` for the separate final Release matrix: 88 valid
  previews, 44 committed exports with 132 actual files validated, 3 full-source memory jobs and 3
  export-cancel passes. All four final 2048-pixel p95 values meet the owner’s strict <3 s disposition;
  their original 2 s misses and all original `501f439` data remain explicit. The bounded working-set
  interpretation applies only to the declared series. Focused final native checks passed. PR #487 records required final CI/merge and
  #40 records owner acceptance; [current results](qa/terrain-qualification-evidence/run02/RESULTS.md).

- **#36 implementation:** [#463](https://github.com/johnymontana/better-cartography/pull/463)
  merged as `0a5162de10f5f40185b874b14a890af39a9d6949`; its final exact CI passed
  1,207 Rust tests (eight existing ignored), 99 app tests and 21 Python checks,
  maximum scene A/B +2.7%. Native lifecycle/editor evidence is linked in
  [the handoff](https://github.com/johnymontana/better-cartography/issues/36#issuecomment-6123843989).
  This implementation receipt predates the later #484 correction and accepted
  180-second owner report. Documentation closeout [#485](https://github.com/johnymontana/better-cartography/pull/485)
  merged as `43d75897db247b23611f54e049e5f6b70a9a7d9f` after exact merge
  `ebd4f8178a8a778a4a3cb3e091ecfcd5c469f166`, tree
  `d70c6779c38a62ae571f5584167ae0ca0421df22`, passed all 19 stages:
  1,271 Rust tests (eight existing ignored), 114 Swift tests in 16 suites and
  21 Python checks. The log SHA-256 is
  `9d8330cbf92786fac5618d3de0ae803afb1a94bf561fb00653c955d7d4b1c729`.
- **#315 export:** [#464](https://github.com/johnymontana/better-cartography/pull/464)
  merged as `a98be4e6d5aef806aeba04ad9a9265a6b1023048`, exact tested tree
  `5132ec36dfebeef5c6e927288ab8a6d4a870b44c`: merge
  `71b7d016d55b17701f558224fcedee4b39b7e6d4`, base
  `0a5162de10f5f40185b874b14a890af39a9d6949`, head
  `cd6496ac254fdb0a2ed7108165407174ee045351`. Final CI passed 1,267 Rust tests
  (eight existing ignored), 106 app tests, 21 Python checks and maximum A/B +1.6%.
  Native PNG/Byte and nonempty UInt16 color-relief TIFF/SVG, independent QGIS alignment,
  cancellation/retry and native/CLI pixel/georeferencing equivalence passed. The
  historical candidate narrative below predates this closure. The full log SHA-256 is
  `3a51e8c725cec54faa182454faff38c5d403848262dcb3f773dab27f31e5ac56`;
  [accepted receipt](https://github.com/johnymontana/better-cartography/pull/464#issuecomment-6126190964).
  It is not evidence of #476's OS-network-denied, cache-cleared managed-and-linked
  cold workflow.
- **Merged corrections:** render-preview redraw [#467](https://github.com/johnymontana/better-cartography/pull/467)
  (`990006e3`), fragmented-header HTTP fixture [#469](https://github.com/johnymontana/better-cartography/pull/469)
  (`ed4bf3e4`) and draft cancellation [#472](https://github.com/johnymontana/better-cartography/pull/472)
  (`35df1df9`) are on main. #471's separate correction is recorded below;
  the historical #293 remains open.
- **#471 closed:** [#475](https://github.com/johnymontana/better-cartography/pull/475)
  merged as `7729226a278418b9178c4c6e4bc293488a7776b5`, matching exact tested tree
  `2d93c927a16dc61fed30b6ac742f4d98463e9623`. Final CI passed merge
  `378db04590493b0264f56cafd5ab2a7e0059403e`, base
  `f5ceee293ba19f190944776ffe0d209301002516`, head
  `4770513cf57c2f6be2f78b58a7ae60ad162b1e68`: **1,268 Rust / eight existing
  ignored, 113 app, 21 Python**, with every required workflow stage passing.
  Full log SHA-256: `d43a4d15cb568c3af1485e012e1d1bee7c4fb0e65e9a5ee0946a74289b39c9f2`.
  The prior source-identical candidate
  `60692c9fda0a9c0b156c1a1554282d23cdde1d07` also passed exact CI merge
  `7f91d7f270b7fee5048fbecfa398598c72ded622`, base
  `35df1df90edf860ef00613f994caa3cb8f78110d`, head
  `60692c9fda0a9c0b156c1a1554282d23cdde1d07`: **1,268 Rust / eight existing
  ignored, 113 app, 21 Python**; required GPU/fixtures, schemas/lint, budget gates,
  CLI smoke, bindings/app and immutable cache publication passed. Engine source was
  unchanged, so A/B performed no comparison and has no regression percentage.
  [Prior exact receipt](https://github.com/johnymontana/better-cartography/pull/475#issuecomment-6128794903).
  Six native checks passed on the source-identical candidate: focused `3` through
  real autosave and continued `380`; invalid Tab refusal/Escape; one Undo restoring
  the complete saved project; equivalent map-scale continuation; Save/close/reopen;
  and operation selection retiring lexical spelling. The final native check also
  passed ordinary valid Tab from radius 390 to Preview Directions, Shift-Tab from
  valid 16 back to Radius, and restoration to radius 380/directions 8 with the entire
  saved project and managed assets unchanged. Candidate binaries were reverified;
  the native app sources match the final rebased head. Three old-control hidden-host
  runs passed and did not reproduce the native failure; they are not red proof.
  Actual native before/after is the regression evidence, not a human quality gate.
- **#32 closed:** [#470](https://github.com/johnymontana/better-cartography/pull/470)
  merged as `e220e49e4f5c86442559609d0b4169501546409a`, matching exact tested tree
  `e816cd29ae345f4d6f2aea85319ffb4e9f6c323f`. Final CI passed merge
  `42980a01d6602e56a85ca0f887eedb56eda57364`, base
  `7729226a278418b9178c4c6e4bc293488a7776b5`, head
  `e3687597fa51348777c59128421a05de6305bf7c`: **1,268 Rust / eight existing
  ignored, 113 app, 21 Python**, with required GPU/fixtures, every workflow stage
  and immutable cache publication passing. Engine source was unchanged, so the
  conditional A/B gate ran no comparison and has no regression percentage.
  Full log SHA-256: `f6c43990220764459641749341389e8fef634ac75b0aebe9965cbcadcad67d55`.
  The [committed bundle](../testdata/terrain/generalization/final-export/README.md)
  records 659,326 point samples and 62,658 common physical footprints with zero
  failures across actual fixed-scale 150/300/600-DPI exports. The same-frame stored
  25k/500k comparison includes an executed independent DEM-backed R1/R2/V1
  engineering assessment. Accepted #35 pan/zoom/reprojection checks preserve stored
  source/grid/settings. Those CLI exports used CPU fallback; required-Metal/full-tiled
  algorithm gates are separately recorded in accepted #464 CI. These are results
  for their exact builds, separate from PR #470's passing merge gate. #479's full
  two-cartographer/Eduard review, #40's v1 workflow/visual-sanity gates and #320
  qualification remain separate.
- **#312 downstream evidence:** the [integrated record](../testdata/terrain/local-illumination/README.md)
  retains ten Mattertal/Somme CPU comparison images and stored settings, separately
  reported actual-Metal numerical windows, historical Final exports and accepted
  #467 native visible Preview/Final behavior. The
  [executed portable helper](../testdata/terrain/local-illumination/portable-smoke-2026-10-12/README.md)
  now records six preparation and 18 export commands, all exit 0, and five actual
  Final outputs on the retained accepted #315 CLI. Within that run, Preview-only
  changes leave the PNG/pixels exact; changed Final parameters alter 1,498,102 of
  2,007,889 pixels, maximum 11 RGB codes, with exact alpha/georeferencing. Sources,
  settings and package inventories remain unchanged except for the declared fields.
  Four unique new PNGs are retained; Preview aliases Sky. Relative to historical
  outputs, the five cases differ by 18/1/10/1/3 pixels of one RGB code, with no changed
  alpha. No cross-run tolerance or cause is inferred. New stderr is empty, so this
  helper run establishes neither CPU nor Metal backend; the historical CPU fallback
  and actual-device algorithm records remain separate. Helpers and numerical criteria
  are unchanged, the execution-time `9111a790…` manifest is retained, and all earlier
  evidence stays intact. This is not a later-head binary, performance, native or
  human-qualification result; PR #474's separate merge gate is recorded below.
- **#312 closed:** [PR #474](https://github.com/johnymontana/better-cartography/pull/474)
  merged as `2cc3058b480d705ca86630542d1607da51879720`, exactly matching tested tree
  `b60af3e19e0550b8cecd832b38efb04393d4df83`. All 19 local-CI stages passed on merge
  `8ad5a1dbc5482f0340da44fc730bd32e9e26c4eb`, base
  `e220e49e4f5c86442559609d0b4169501546409a`, head
  `d4d56f9771fcc2decb541591f46c8b7a3bd6fd35`: **1,268 Rust / eight existing
  ignored, 113 app, 21 Python**, with required GPU/fixtures and immutable cache
  publication. Engine source was unchanged, so the conditional A/B gate ran no
  comparison and has no regression percentage. Full log SHA-256:
  `752eea4c0ec4906f6f9d78bc270683b18e1c7a3f7520811bc600a40e17915e6c`.
  [Acceptance reconciliation](https://github.com/johnymontana/better-cartography/issues/312#issuecomment-6130058132)
  closes the issue's own criteria; #320 qualification, #40 v1 acceptance and #479's
  full human comparison remain separate.
- **#313 closed:** [PR #473](https://github.com/johnymontana/better-cartography/pull/473)
  merged as `30243e4c8deded96a33184bab8ff332f9b773824`, exactly matching tested tree
  `2bdc98aec86787e186fc3a06dc7513e96ddcc8b0`. All 19 local-CI stages passed on merge
  `f77c933f16f9a74476d6e428ee7694826e08fb3f`, base
  `2cc3058b480d705ca86630542d1607da51879720`, head
  `d1b1a4b20681960fb93e41866468985114c3416a`: **1,270 Rust / eight existing
  ignored, 113 app, 21 Python**, with required GPU/fixtures and immutable cache
  publication. Maximum interleaved scene regression was +0.5%, within the +10%
  gate. Full log SHA-256:
  `27bc9ab38730a65f9b23339934b543ae821e00125dc570b1335a0232697881ba`.
  The unchanged shoreline test retains its declared one-pixel gate and fixture
  scope; existing composition, alpha and selective-invalidation evidence remains
  separate. This is not new #320 or human #40/#479 qualification.
- **#314 closed:** [PR #482](https://github.com/johnymontana/better-cartography/pull/482)
  merged as `b14fcc21655604dcf7d16dea9f695e896618fc13`, exactly matching tested tree
  `757af777b9516567532ee229fbf6f68ad46c1757`. All 19 local-CI stages passed on merge
  `98225f6ddb142290b1c43dfdbfe83eb901bd381b`, base
  `30243e4c8deded96a33184bab8ff332f9b773824`, head
  `0171f63d77969c47d3016516d6037e6f75309f8c`: **1,271 Rust / eight existing
  ignored, 113 app, 21 Python**, with required GPU/fixtures and immutable cache
  publication. Maximum interleaved scene regression was +1.3%, within the +10%
  gate. Full log SHA-256:
  `58979f3009a4c4a6fd12980f2384c3ff420670ed03c6e47dc50320f802c95f63`.
  The unchanged varying-color/varying-alpha ramp extension passed. Its
  managed 1 m plane, explicit reference and independent shade-0.5 oracle use the
  actual immutable Final PNG/worldfile path at 150/300/600 DPI, with predeclared
  RGBA8 intervals and common-physical-footprint comparisons. Test SHA-256:
  `53be3c416d34d092a20b65859b59d7429b9a2a970c80179448bd01460207928b`.
  Accepted foundation/#35/#315 and #473 checks separately cover composed
  lake/tint/alpha, CPU/Metal, tiling and persistence. Reopened reference, stop-height
  and alpha edits with Undo/Redo passed. The human then used the native color
  chooser to change Stop 1 RGB only; alpha stayed 0.25. One Undo/Save restored the
  entire original project, one Redo/Save restored the chosen RGB, and close/reopen
  retained Current Final and those controls. Managed assets and the logical
  contents of all 19 database tables were unchanged; storage bytes were not.
  That stop lies below the viewport, so no new visible color-difference claim is
  made from the RGB interaction. [Native RGB evidence](https://github.com/johnymontana/better-cartography/issues/314#issuecomment-6130509050)
  and [exact-CI closeout](https://github.com/johnymontana/better-cartography/pull/482#issuecomment-6130751589)
  cover tint's own criteria, not #36 human timing, #320 or #40 acceptance.

Local receipts retain detailed source/product hashes and logs:
`/tmp/m2-471-focused-text-source/exact-ci-result.json`, `/tmp/m2-471-local-ci.log`,
`/tmp/m2-471-native/native-result.json`, `/tmp/m2-471-native/tab-native-result.json`,
`/tmp/m2-v1-resume-20261012/475-exact-ci-result.json`,
`/tmp/m2-v1-resume-20261012/475-merge-result.json`,
`/tmp/m2-v1-resume-20261012/470-exact-ci-result.json`,
`/tmp/m2-v1-resume-20261012/470-merge-result.json`,
`/tmp/m2-v1-resume-20261012/474-exact-ci-result.json`,
`/tmp/m2-v1-resume-20261012/473-exact-ci-result.json`,
`/tmp/m2-v1-resume-20261012/482-exact-ci-result.json`,
`/tmp/m2-314-rgb-native/native-rgb-result.json` and `/tmp/m2-315-native`. Durable PR/issue
links above are the handoff index; a `/tmp` path alone is not a portable acceptance artifact.

## Engineering contracts to preserve

- Terrain behavior belongs in Rust session/domain crates; native UI, CLI and FFI
  remain adapters. Every project mutation uses shared apply/revert commands.
- Use the shared versioned pipeline, source/grid metadata, masks and managed-asset
  references from #309. Preserve known legacy equal-weight multidirectional
  semantics; never infer missing physical units or processing CRS from appearance.
- Large DEM, offline and retouch assets need bounded managed-file handling. The
  existing flat in-memory marker-asset path is not a large-terrain storage contract.
- Decode elevation before resampling encoded RGB terrain tiles. Separate source
  validity from zero/negative heights and black shade.
- Illumination uses processing-grid north. Stored map scale and ground-unit
  generalization are independent of view zoom and export DPI.
- Terrain kernels publish through the shared display-list image contract, with an
  explicit conversion from linear premultiplied float color to renderer pixels.
  Reuse raster continuity behavior without adopting its single global reader queue
  as the terrain scheduler.
- Source refresh is explicit, undoable and preserves editable settings/assets.
  Do not guess contour feature identity or discard unmatched overrides silently.

## Historical implementation checkpoints

The following records preserve their original commit/test/native provenance. Statements
that work was pending describe that checkpoint; the current table and October 12
reconciliation above govern readiness. Do not relabel these runs as current-main tests.

### Validation and merge policy

One issue, branch and PR; merge sequentially after full local CI on the current
main merge candidate. Hosted Actions remain unavailable. Run
`CARTO_REQUIRE_GPU=1 CARTO_REQUIRE_TERRAIN_FIXTURES=1 scripts/local-ci.sh <pr>` and record
`LOCAL CI PASSED <merge> base <base> head <head>`. Fetch and verify all three refs
immediately before merging; rerun if base or head changed. Keep benchmarking free
of other builds/renders and the local-CI worktree/cache exclusive.

The fixture foundation [#332](https://github.com/johnymontana/better-cartography/pull/332)
merged as `bb13e4fdb91e4d035f7e21f8eff5e41cc14d6f01`. Full local CI passed on
merge `bccdad10a8c46c2f21a35176f5396390093678ef`, base
`dd1fc4bc696118928e220c0ab2aed22f2e58a675`, head
`913767dee3f11c7dbec9bb2f534cbd16d2780460`; all refs and both merge parents were
rechecked immediately before merging. It passed 725 GPU-required engine tests
(eight existing ignored), 12 Python tests, 55 app tests, strict lint/schema checks,
CLI smoke and performance budgets. The largest interleaved scene regression was
+1.5%, within the +10% gate. Both pinned GLO-30 Alps/coast windows and their
GDAL 3.13.1 / PROJ 9.8.1 reference recipes were separately executed and verified.
[CI evidence](https://github.com/johnymontana/better-cartography/pull/332#issuecomment-6111979066).
This validates the harness; downstream CPU/GPU terrain algorithms and native
workflow acceptance are still pending.

The contract foundation [#333](https://github.com/johnymontana/better-cartography/pull/333)
passed its engine checks with 751 GPU-required tests and eight existing ignored.
An isolated native app opened an M1 schema-1 package, saved and reopened a schema-2
copy, preserving complete layer IDs/styles, CRS and view settings. A future schema
was rejected without rewriting the input or disrupting the existing map. Native
verification exposed a missing error explanation; the corrected AppKit adapter now
shows the unsupported version and supported range exactly once. All 57 app tests
pass, including the document read/error presentation regression and cancellation
preservation. The amended head passed full local CI on merge
`4e658ca0e4128763795b42c7186707f4a72fc907`, base
`bb13e4fdb91e4d035f7e21f8eff5e41cc14d6f01`, head
`13d57b103c3c6cb82232dcd518b3d0e09d967b80`. Current main and both merge parents
were rechecked before squash merge `afc6fc388a4eea8984a7618d53e7b05512a859fd`.
The final run included all 751 engine and 57 app tests, CLI smoke, schemas,
strict lint and performance gates.
[Final contract evidence](https://github.com/johnymontana/better-cartography/pull/333#issuecomment-6112693954).

The elevation-provider foundation [#334](https://github.com/johnymontana/better-cartography/pull/334)
merged as `64b4863e953a5c2a323ebb2ff487da20ce66e504`. Full local CI passed on merge
`789233ffac3cfdd6b3c37c9df168c6d7a2644ffb`, base
`afc6fc388a4eea8984a7618d53e7b05512a859fd`, head
`5ecff718e9d49b4fe769a210c0922d50b6456c0a`; current base/head and both tested
parents were verified immediately before merge. It passed 828 GPU-required engine
tests (eight existing ignored), 57 app tests, 19 Python tests and every CI gate;
maximum interleaved scene regression was +1.1%. All 42 native-provider integration
tests ran with pinned real fixtures present. Final-head CLI checks independently
matched coast full statistics to GDAL, rejected saved coordinate epochs and read a
live immutable HTTPS COG. Computer use of the tested app verified world rendering,
existing raster import/inspector, Undo/Redo, first Save and close/reopen. This is
provider/integration acceptance, not the pending native terrain workflow or human
review. [Detailed evidence](https://github.com/johnymontana/better-cartography/pull/334#issuecomment-6114064212).

The executor foundation [#337](https://github.com/johnymontana/better-cartography/pull/337)
merged as `304bc13` after local CI passed merge
`087f54ac7578261f321e77b5c47116fcd9299156`, base
`64b4863e953a5c2a323ebb2ff487da20ce66e504`, head
`6720e1cdb91509c77b01da826576a1e8610543c5`. Current refs and both merge parents
were rechecked before merging. All 844 GPU-required engine tests, 57 app tests,
21 Python tests, strict lint/schema checks, CLI smoke and performance gates passed;
the largest interleaved scene change was +3.2%, within +10%. The exact compiled
14,516-byte Metal payload was retained in the Debug linked dylib and arm64 Release
main executable; both isolated app copies opened a blank document and responsive
File menu through computer use. Native startup checks resource reachability;
separate required-device tests establish CPU/Metal parity and failure/cancel behavior.
[CI and final-app evidence](https://github.com/johnymontana/better-cartography/pull/337#issuecomment-6114801639).

A single quiet streamed 100M-cell Release sample on the M3 Max / 64-GiB Mac took
7.348 s on CPU and 1.633 s on Metal, with 0.044 s Metal command execution and zero
fallback. Peak tracked allocations were 6.3 MB / 12.6 MB. This uses procedural
source generation and excludes initial plan/device construction; it is not
native raster-I/O timing, process RSS, statistical #320 qualification, or a
universal sub-second result. Exact stage data and limitations are committed in
`engine/crates/carto-terrain/benches/README.md`.

The terrain authoring foundation [#364](https://github.com/johnymontana/better-cartography/pull/364)
merged as `717bda04da968f4eda3a586d8043c7e75a0bdee2`. Full local CI passed on
merge `9e8187c827d855808bbc46fd769eb223c5107b12`, base
`304bc13557fa348e550203463f1da5ddac64e73e`, head
`1432d69cd23e7860e8a50bb8e7c700f174af2d6c`: 879 engine tests (eight existing
ignored), 67 app tests and 21 Python tests, with strict lint/schema checks, CLI
smoke and performance budgets. The largest scene comparison was +1.7%, within
the +10% gate. Root completed native QA before merge. This establishes shared
authoring/persistence, not yet integrated terrain rendering or human quality
acceptance. [Exact CI evidence](https://github.com/johnymontana/better-cartography/pull/364#issuecomment-6115163020).

Each issue's evidence must distinguish:

1. Network-free analytical/unit results and CPU/GPU/full/tiled comparisons.
2. Fetched real-fixture runs with exact hashes, settings, attribution and license.
3. Agent-operated native checks against the built commit.
4. Cartographer review and measured performance on named actual hardware.

Skips are not GPU/external-fixture acceptance. Tests and images alone cannot claim
human aesthetic approval. New bugs receive concrete repro and the correct milestone;
existing M1 acceptance and later-milestone deferrals remain in force.

The shading primitives [#392](https://github.com/johnymontana/better-cartography/pull/392)
merged as `0cc9819b95a37eb394a0058fbf169b5b7f26c643`. Full local CI passed on
merge `f08e439c9fe8f564a846869bd44ea82d23865d9e`, base
`717bda04da968f4eda3a586d8043c7e75a0bdee2`, head
`6ee2d14c0119af3d91ba074fb9f547733765c517`. Both tested parents and current
GitHub refs were rechecked immediately before merging. The run passed 911 engine
tests (eight existing ignored), 67 app tests, 21 Python tests, strict lint/schema
checks, CLI smoke and all benchmark budgets; maximum interleaved scene regression
was +0.7%. Actual Metal and pinned Mattertal/Somme tests established shade and
physical slope/aspect parity at 1e-4, including full/tiled masks and explicit
fallback behavior. A native Save As/reopen retained the complete six-node
Mark/Combine/physical-field graph and preset, while managed source bytes remained
identical. Terrain appearance still awaits #35/#36 integration. The Mark V1
algorithm follows the original USGS sin-squared directional weights; GDAL 3.13.1
uses complementary weights and is recorded as a diagnostic, not a parity oracle.
[CI and native evidence](https://github.com/johnymontana/better-cartography/pull/392#issuecomment-6115404907).

The tone and blend foundation [#406](https://github.com/johnymontana/better-cartography/pull/406)
merged as `dfb14bb61a7b667205a91ccee4877135e958ddf0`. Full local CI passed merge
`e52e9f24be665bca51d00843b785962131489436`, base
`0cc9819b95a37eb394a0058fbf169b5b7f26c643`, head
`0c047ff8b08f1fbcbe6de11232f2012181fb0d11`: 938 engine tests (eight existing
ignored), 67 app tests and 21 Python tests, plus lint/schema, smoke and performance
gates. The largest interleaved scene regression was +1.6%, within +10%. Independent
synthetic and pinned Mattertal/Somme tests retain the normalized 1e-4 CPU/Metal
contract and exact same-backend tiled results. Sensitive creative graphs use
reported canonical CPU ancestors in Auto; strict Metal refuses those graphs
before reading sources. A nonamplifying companion graph exercises complete GPU
execution without fallback. Native preset apply, Undo/Redo, Save As and reopen
preserved the complete 12-node graph, destination IDs and exact managed source
hashes. The linked final app retained the verified terrain Metal payload. These
checks establish computation and native persistence; integrated canvas appearance,
export, performance qualification and human quality remain with their later issues.
[Exact CI and native evidence](https://github.com/johnymontana/better-cartography/pull/406#issuecomment-6115933511).

The contour implementation [#418](https://github.com/johnymontana/better-cartography/pull/418)
merged as `5e635e950b2df49245844cd66b5136169ba35b3a`. Full local CI passed the
current-base merge `fd7bbd61` with base `dfb14bb61a7b667205a91ccee4877135e958ddf0`
and head `d3215451e34dc749e315b4117b5ea9c61cd2b12c`: 960 engine tests (eight
existing ignored), 67 app tests and all local gates; maximum scene regression was
+1.3%. Native generation produced the same 26 stable feature IDs, attributes and
WKB as the CLI. Index styling, ordinary label edits, Undo/Redo, regeneration,
Save As/reopen, canceled work and document-close handling passed. Managed source
bytes and durable lineage remained intact. This accepts physical contours and the
shared derived-vector publication contract; class polygons and the broader M2
qualification remain separate work.
[Native acceptance](https://github.com/johnymontana/better-cartography/pull/418#issuecomment-6116159085).

The mask foundation [#419](https://github.com/johnymontana/better-cartography/pull/419)
merged as `d2c6d8d940684dbce03a9f7f5914c3c3ddf1536d`. Full local CI passed merge
`9ba0dc0e834ee280b723fc124a2ea7bba04910dc`, base
`5e635e950b2df49245844cd66b5136169ba35b3a`, head
`ca753a5a8ee9228c44a45e3e2de59f3c6733443b`; current refs and both parents were
rechecked immediately before merging. All 994 engine tests passed (8 existing
ignored), with actual GPU and pinned fixture paths; 67 app and 21 Python tests
and every lint/schema/smoke/performance gate passed. Maximum scene regression
was +0.7%. Native preset Apply/Undo/Redo, exact graph/scale restoration, preset
library edits, locks, Save As and reopen preserved typed state and managed assets.
Hiding the polygon display layer retained the explicit mask dependency and its
selected-content fingerprint. Broken references stayed editable/saveable; applying
a valid preset cleared the diagnostic, Undo restored it, and Redo/reopen verified
the repair. A test-fixture pipeline alias was corrected before the repair test;
it was not an application defect. The linked app contains the verified 81,984-byte
terrain Metal payload. Visible warning truncation is tracked by M2 #426 under
the #36 handoff. #313 remains open for tint modulation and measured canvas/export
shoreline alignment in #35/#315; this foundation does not establish appearance,
export, whole-process memory, performance qualification or human quality.
[Exact CI and native evidence](https://github.com/johnymontana/better-cartography/pull/419#issuecomment-6116566775).

After export merged in [#464](https://github.com/johnymontana/better-cartography/pull/464),
the focused #313 exported-shoreline regression passed through actual immutable
capture, tiled IR rendering, PNG encoding and emitted worldfiles. On accepted
export base `a98be4e6`, its fixed 1 m EPSG:2056 rectangle/island fixture and
fractional viewport at 150/300/600 DPI passed 144 literal-world-edge measurements.
Maximum displacement was 0.018481 output pixels for the hard mask and 0.183958
for the symmetric feather's linear 50% centre, under the predeclared one-pixel
gate. Occupancy, filter, opaque alpha, georeferencing, fixed grid/scale/Final
identity and unchanged-history controls passed. This bounds shoreline centres
on the declared grid-aligned fixture, not feather width or arbitrary subcell/
curved geometry. [Fixture and oracle](../testdata/terrain/shoreline-reference/README.md).
Accepted #35/#315 evidence separately covers canvas alignment, translucent alpha,
selective dependency invalidation and restoration. [PR #473](https://github.com/johnymontana/better-cartography/pull/473)
passed current-base exact CI and merged as `30243e4c`; its exact tuple is recorded
above. No new native, performance or human acceptance is inferred.

The class-polygon implementation (#316) merged in PR #459. Its earlier
`e5d3f65` candidate passed full local CI on merge `9bcfad0`, base `d46ed55`, with
1,089 required-GPU/fixture Rust tests (eight existing ignores), 67 app tests,
21 Python tests and all lint/schema/smoke/budget checks. Maximum interleaved
scene regression was +2.5%. Analytical and topology tests cover every binary
3×3 neighborhood, physical f64 boundaries, flat/wrapped aspect, exact cell
coverage, valid stitched geometry, unit conversion and prepared publication.
V1 retains exact cell boundaries and offers no simplification.

Native full slope/aspect and 64×64 cell crops matched CLI descriptors, IDs,
attributes and WKB exactly (408/473/97/148 polygons). Styling, actual manual label
movement, Undo/Redo, Save As/reopen and regeneration from retained inputs after
deleting the terrain layer passed. Changed bins with manual labels refused
without changing the project or history; active-job Cancel also preserved both.
Native testing found truncated/wrapped diagnostics and blocked Quit while a
class-generation sheet was open. The error correction passed a second full local
CI run (1,089 Rust, 68 app, 21 Python; maximum scene regression +0.3%) and native
layout checks, but native Quit still failed. The final candidate uses a private,
cancellable tool window associated with its document. Busy Quit, native tool
close, parent-document close, duplicate invocation, readable errors and successful
regeneration now pass. Quit also preserves a prior parent opacity edit without
publishing the in-flight class layer. The saved project, styles, manual labels and
managed sources remain intact. Final exact-current-base CI and final-product
native checks passed before merge; the final tuple is recorded below.
[Final native and CI evidence](https://github.com/johnymontana/better-cartography/issues/316#issuecomment-6119254121).

The tint foundation [#428](https://github.com/johnymontana/better-cartography/pull/428)
merged as `292db943a7b51160d75f60fb99fd5c747c84486c` after full local CI passed
merge `33a4307178bce9e2c278ff835bf5c00cd0c8745a`, base
`d2c6d8d940684dbce03a9f7f5914c3c3ddf1536d`, head
`419e9799c180f7502b2230d5c6e3a717ea486c88`. Current refs and both tested parents
were rechecked; GitHub's synthetic merge had the identical parents and tree.
All 1,022 engine tests (eight existing ignored), 67 app tests and 21 Python tests
passed, with actual Metal/pinned fixtures, strict lint/schema, CLI smoke and all
budget gates. Maximum interleaved scene regression was +0.5%. The exact linked app
retained its 97,080-byte Release terrain Metal payload. Native continuous/stepped
preset application, full-project Undo/Redo, preset creation, Save As and reopen
preserved exact graph/settings, managed bytes and the selected lake fingerprint.
Known-color and feathered-mask oracles retain the normalized 1e-4 gate. #314 stays
open for visible tint/lake composition, general controls and fixed-scale DPI
acceptance with #35/#315/#36; no canvas or human quality pass is implied.
[CI and native evidence](https://github.com/johnymontana/better-cartography/pull/428#issuecomment-6116928362).

## V1 native, human and local-input gates

Revised #40 requires local source/band/units/processing-CRS inspection, Swiss relief,
generalization/light/tone/tint and lake masks; contours/classes; vector composition;
locks/cancel/one-command Undo/Redo; reliable Save/reopen/Save As; and correct Final
PNG/TIFF/GeoTIFF/SVG. Fixed-scale 150/300/600-DPI, alpha, georeferencing and ordering
criteria remain. Accepted QGIS alignment can be reused with artifact provenance;
QGIS/Illustrator finishing is not part of the supported v1 workflow. Nonzero terrain
rotation must refuse explicitly until #171; no PDF/CMYK scope is added here.

One actual cartographer (the qualified owner is permitted) must complete #36's
prepared-input basic workflow in **<300 seconds**, recording time, waits and friction.
On October 12 the owner [reported](https://github.com/johnymontana/better-cartography/issues/36#issuecomment-6134009463)
**“yes this worked under 5 minutes”**, then
**“3 minutes”** for attempt 02. The basic workflow is accepted on that report:
180 seconds at whole-minute precision, without independent start/end timestamps.
Friction and additional help were not reported, not asserted absent. Attempt 01
remains preserved as interrupted at the Lake step with elapsed time unreported;
no agent rehearsal duration is substituted for the human report.

The [fixed card and portable starter recipe](qa/terrain-authoring-walkthrough.md)
preserve the executed, untimed October 12 rehearsal and original human handoff.
Native import actually fitted 368 × 528 cells at 30 m; the recipe does not force
that grid. Original was occluded during the rehearsal, and Cmd-Shift-S invoked
Duplicate before the actual File → Save As succeeded. Both deviations remain
recorded. Attempt 01 reported only shades 3/4/5 in the Lake menu, without Tone
curve 7; its original card and interrupted snapshot are preserved. The missing
curve's cause remains unproven; no user-error cause is inferred.

The portable helper has now been compiled/executed successfully, and the first
corrected app `a4f83123f2ce117a1193e3ccfbcdb1f2b186e634` completed the revised six-step
native replay: successive Compose defaults 7 then 10, the exact 12-node graph,
My Alps preset, Save As and reopened Current Final. An independent 17-check
snapshot audit verified the graph/values, preset equality, unchanged view and
pinned DEM/manifest integrity. Original and Current visibly differed only in the
exposed right strip; no full unobscured comparison or human timing is claimed.
The candidate's bindings/app build/existing app tests passed after fixture repair.
Extra invalid-sigma/Cancel/correct-and-add checks passed, but Undo was disabled
in the floating editor. Main-window Undo restored the exact completed project
SHA-256 `92490ae1cfd2c61cce421e357a2f253b297fb79e06867cc6fc640eeaf4982973`.
The final focus/selection correction passed its app build and 114 tests in 16
suites, plus native immediate Undo after success and SQL-focused Cancel, Escape
with immediate Redo, menu Redo/Cmd-Z, click-away dismissal and restored map-scale
focus. Undo removed temporary node 13, and reopening Compose selected existing
shade 10 instead of the stale ID. Done/Save/quit restored the same project hash.
These final targeted checks complement the first candidate's full six-step replay;
they are not a repeated full replay or human result. Source/product hashes and the
diff from `a4f8312` are retained. [PR #484](https://github.com/johnymontana/better-cartography/pull/484)
merged as `cfc7cd2711287730738a9344c373edd31f3b1f7f`, with exact merge
`db96dea27971b02e1aa942101866c6f109c243c3` passing all 19 workflow stages:
1,271 Rust tests (eight existing ignored), 114 app tests and 21 Python tests,
actual GPU and terrain fixtures required. No engine A/B comparison was required
for this app/docs-only change. The
[walkthrough record](qa/terrain-authoring-walkthrough.md#corrected-replay-and-final-focus-checks)
identifies the product, setup and native/audit receipts. The final native check
used a copy of the human artifact: reopen reached Final ready; Right/Shift-Left,
typing and Return changed Altitude 35.0 to 35.5 in the field and slider. Original
activation disabled editing controls; Current restored them. Original remained
partly occluded, while Done exposed the Current grayscale canvas and Save
completed. Comparison evidence combines the earlier visible right-strip difference
and the owner's workflow report.
[Original handoff evidence](https://github.com/johnymontana/better-cartography/issues/36#issuecomment-6131029970).

The [attempt-02 receipt and package audit](qa/terrain-authoring-walkthrough.md#human-attempt-02-reported-result-and-artifact-audit)
record the verified graph/preset/source integrity and the curve-value, view and
save-location variations. Separate technical replay supplies Save As/reopen
coverage. Accepted editor keyboard/diagnostic/export receipts and the
[final native receipt](qa/terrain-authoring-evidence/final-native-checks.json)
support the #36 closeout merged in #485 after exact-current-base CI. The owner
report and recorded variations remain unchanged. #476 owns the new local-input
integrity matrix, and #40's remaining
visual/qualification/owner gates stay separate.

Declared Alps and non-Alpine output must also pass visual sanity for seams/halos,
water/tint, missing terrain and vector/label legibility. Accepted #488 now supplies
scoped review of actual Alps/Somme PNGs and corrected native current Final output,
with exact native/CLI comparisons and label-suppression/synthetic-mask limits retained.
Its CI/native/merge are complete; revised #40 does not require a separate human signoff for this output sanity check.

#476 retains managed and explicitly linked local-input cold/offline integrity with
already-available projection resources: deny network, remove only disposable caches,
restart, recompute Final and export. Managed assets are durable inputs, never caches.
Linked-file portability limits must be visible. Missing/changed files and projection
resources must refuse with source-specific/path-specific recovery guidance while
preserving project/history; restoring the exact input/resource or importing a new
terrain layer is an acceptable v1 recovery path. A missing/changed projection resource
requires exact restoration and app restart before retry; same-process recovery is
not promised. Local candidate `235b0e8` preserves that full-path diagnostic without
alternate transforms or global cache resets. Earlier `d2e8237` evidence records
actual process-scoped denial, managed Save As/cold reopen, linked portability, six
exact PNG/GeoTIFF/SVG comparisons and missing/changed-source refusal/preservation.
Its same-process projection-restoration failure remains recorded. Corrected
`235b0e8` native restart recovery, all three managed exports and denied-process
linked saved-copy cold reopen passed. Those implementation/native checkpoints were
subsequently reviewed and accepted with exact-current-base #486 CI and merge `27c11e7c`.
The [compact local-input record](qa/terrain-local-input-evidence/README.md) keeps
actual product boundaries explicit; its earlier publication-pending wording is historical.
#476 is now accepted; no overall #320 pass follows.

### Retained full-human-review history, now owned by #479

The two-cartographer matched Eduard comparison is required M3.5 work, not an M2
blocker or a completed gate. The owner confirmed on 2026-10-11 that reviewers and
Eduard could be arranged. Preliminary agent exploration used a synthetic 512-square,
15-metre grid; it was workflow research, not quality approval. The original rubric
preparation is retained in [the historical review note](https://github.com/johnymontana/better-cartography/issues/40#issuecomment-6111871905).
#479 now owns landform/ridge/valley readability, micro-noise, seams/halos, water, tint,
retouch continuity and vector/label legibility, with independent judgments and
explicit unmatched settings. Disagreement or absent reviewers is not a pass.

Eduard 1.4.18 opened the pinned #310 Mattertal reference through native Import Grid.
A default Manual Shading document/GeoTIFF and hashes/settings remain in
`/tmp/m2-eduard-reference/{input,export}.json`; 367×528, 30-metre cells and EPSG:2056
affine were preserved. This establishes a reference path, not a finished matched map,
timed walkthrough or cartographer signoff. Eduard's angle is not assumed equivalent
to grid-north azimuth.

## V1 performance and resilience gate

#320 records actual Release commit/artifact, OS/chip/GPU/RAM, power/thermal state,
fixture/settings and cold/warm cache state; separate read/warp, compute, transfer,
composition and Final export. Measure 512/2048 previews, cold results and p50/p95
across at least ten warm samples without competing builds/renders. The original warm
2048-pixel Final p95 reference is <=2 seconds on the named machine. On October 13,
the owner explicitly accepted strictly <3 seconds for M2 preview p95; retain both
comparisons in the final report. Do not infer 16-GB support from larger hardware.

Terrain job/cache allocations stay within min(2 GiB, 25% physical RAM); report full
process peak RSS/native baseline separately and demonstrate bounded tile working
sets as source extent grows. Cancel invalidates publication immediately and stops
further scheduled compute within one second, with blocking I/O reported separately.
Corruption, lost edits, stale commits, wrong-source output, seams and georeferencing
failures cannot be waived as latency limitations. #476 supplies the actual cold/offline
local-input run. [The actual #320 measurements](qa/terrain-qualification.md) now supply
bounded runtime evidence and audited native behavior with retained limits. #488 now has
accepted exact CI/native/merge evidence. Final affected-cohort reruns, exact qualification CI
and final acceptance remain pending. The historical latency disposition is resolved. Small-fixture counters alone do not establish them.

The original 10000×10000/<1-second compute target, retouch/refresh/offline-preparation
stress and simultaneous local-model contention move intact to #478. No v1 result
claims they passed. Existing #171 rotation, #293 historical Save hang and #286 broader
performance dispositions remain open. External previews retain PLAN §7 signing,
distribution and artifact conditions; there is no broad-beta/commercial authorization,
retouch/automatic refresh/preparation claim, or Eduard-equivalence claim.

### Generalization foundation (#32)

PR [#429](https://github.com/johnymontana/better-cartography/pull/429) merged as
`4761c31f517665e11c0952e01bf52833fc18dfb3` after full local CI passed merge
`94ffddee704c9eeb43dfcacafcbb5f8854132a13`, base
`a804f60b963c146379d29d7575198219f510d1a1`, head
`dec5aa14bb5ac0e428beb43a18025c312b97f335`. GPU and pinned fixtures were required:
1046 Rust tests passed (eight existing ignored), with no runtime skips, alongside
67 app tests, 21 Python tests and all lint/schema/smoke/performance gates. Maximum
interleaved scene regression was +0.4%. The authoritative main/head refs and local
merge parents/tree were rechecked, and merged main exactly matches the tested tree.
GitHub's cached synthetic merge still named the previous base; it was not used as
current-base evidence.

Gaussian, bilateral and bounded Perona–Malik filters use physical settings; six
versioned Classic/Swiss-inspired presets blend shaded branches in stored log map
scale. Cache tests preserve upstream numeric reuse and canonical elevation for
hard masks/tint. Pinned Mattertal actual-Metal maximum differences were 0.000244141 m
in elevation and 0.000001550 in shade. Coastal filters run on Metal; coastal presets
retain explicit strict-Horn precision refusal and reported Auto fallback without
weakening the normalized 1e-4 shade gate.

Native Swiss preset save/apply, 25k→500k scale, Undo/Redo, Save As and close/reopen
preserved exact parsed graph/settings and managed hashes. Reapplying the preset
created the intended fresh destination node IDs; one Undo restored the exact prior
project. Classic500k Save As/reopen also passed. The native-tested app's source trees
exactly match the final candidate; only the six planning Markdown files from #460
differ. Its linked 105592-byte terrain Metal payload was verified. Full provenance,
project captures and procedures are in `/tmp/m2-32-native`.

Repeatable equations/settings and sampling experiments are in
`testdata/terrain/generalization/README.md`. The independent 150/300/600-dpi sampling
experiment does not establish application export acceptance. #32 stays open for
integrated Alps visual comparison and fixed-scale output through #35/#315; no
cartographer approval or final terrain appearance pass is implied.
[Final CI and native-source evidence](https://github.com/johnymontana/better-cartography/pull/429#issuecomment-6117484244).

The local-illumination foundation [#461](https://github.com/johnymontana/better-cartography/pull/461)
merged as `d46ed5510ed5d4d01f9e020c6d63868ee33bd53d`, with a tree identical to
exact tested merge `94b01e81495f8a5c08c5ad919cc29ef2e0bafe48`, base
`76f65864e3ee0f0c3819c9cfada6fb988ccc8a76`, head
`07d0073b13fe36bd586fdab105513314a2b6fd89`. Required-GPU/fixture local CI passed
1,071 engine tests (eight intentional ignores), 67 app tests and 21 Python tests;
strict lint, schema equality, CLI smoke and performance budgets passed, with a
maximum interleaved scene regression of +0.8%. Native Local/Sky/Combined presets,
full Undo/Redo, pending-draft Cancel, locked controls, Save As/reopen and unchanged
managed hashes passed. A separate quiet M3 Max Release run measured six small
129×131 Mattertal workloads on CPU and Metal, each with one warmup and ten fresh
processes: all 132 runs completed with zero fallback and stable per-case checksums.
Those measurements cover radius/ray cost on that fixture, not 100M throughput,
warm native preview latency or whole-process RSS. #312 remains open for downstream
canvas/editor/export/DPI and visual acceptance.
[Native, exact-CI and runtime evidence](https://github.com/johnymontana/better-cartography/issues/312#issuecomment-6117969726).

The class-polygon implementation [#459](https://github.com/johnymontana/better-cartography/pull/459)
merged as `cebb148820ee31cb30167f89821c82a26c9b4de2`; its tree equals verified
candidate `a1f2210da5a28c34f1dd1e6f6d1438695e5aee8f`. Final exact local CI passed
merge `c0b53b9b3d26b738097c0fe11b5ddb237ede8d7f`, base
`d46ed5510ed5d4d01f9e020c6d63868ee33bd53d`, head
`be8763adf78be137187e1b5aa739337064b472b3`: 1,089 Rust tests (eight existing
ignored), 68 app tests and 21 Python tests, plus lint/schema, smoke and performance
gates. Every interleaved scene comparison was faster than its base. Final-product
native generation, regeneration, persistence and modeless tool/Quit checks passed.
[Final native and CI evidence](https://github.com/johnymontana/better-cartography/issues/316#issuecomment-6119254121).

The #35 source integrated with merged #316 passed formatting, strict workspace Clippy and
1,190 Rust tests with actual GPU and pinned fixtures required (eight existing
intentional ignores). The source adds bounded asynchronous terrain images to the
ordinary display list, optional-database scenes, selected-mask/source revalidation,
shared color warping and immutable export snapshots. Actual Metal/CPU tests check
absolute colors, alpha and vector/mask alignment in EPSG:2056 and EPSG:3857. A
gated SceneCache regression distinguishes available completed quality from the
last successfully submitted list: Final completion cannot relabel retained Preview.
This is submission evidence, not a display-server presentation callback.
Terrain-only Zoom to All now includes stored grid metadata without opening DEM
assets or requiring a database. Nine additional regressions cover exact fitting,
Undo/Redo, deleted sources, mixed layers, transformed Swiss bounds and projection
cuts/domain refusal. A successful-CRS controller test now uses a resolved managed
fixture; unresolved-grid refusal is separately tested before history mutation.
The integrated source passed schema equality, standard bindings/Debug build and
71 hostless app tests. Its complete 121,752-byte Metal payload is embedded in the
final app and the ad-hoc signature verifies. No native launch is inferred from
hostless tests.
Before the #316 integration, six bounded 800×600 CLI GPU canvas readbacks completed
without warnings: terrain
above/below the exact Natural Earth Switzerland feature in EPSG:2056/3857, plus
terrain-only and generalized relief. Images were inspected; ordinary vector/CRS
commands preserved the complete terrain documents and managed hashes. These are
functional readbacks, not timing, native UI or cartographer acceptance.
At this checkpoint, exact-current-base CI and native Natural Earth
ordering/continuity/persistence acceptance remained pending; #35 was not yet accepted.

Initial native #35 QA observed one transient white terrain-only canvas after Zoom
to All with Final-ready status; it later recovered, and a fresh unique-layer
trial did not reproduce it. Independent deterministic tests then reproduced an
empty native picture replay after request-time completion, cross-document
same-layer-ID picture bleed, and old-Final/new-Final status ambiguity. The narrow
correction uses actual post-build immutable image identity/dimensions/destination
for picture keys, and exact submitted-image identity for fallback status. Three
SkPicture readback regressions plus the gated status case pass in the 1,190-test
required-GPU/fixture run. The original native timing is not conclusively attributed;
corrected native acceptance and exact-merge CI were still pending at that checkpoint.
[Initial blocker and regression evidence](https://github.com/johnymontana/better-cartography/issues/35#issuecomment-6119515071).

### Scene integration accepted (#35)

The final scene implementation [#462](https://github.com/johnymontana/better-cartography/pull/462)
merged as `2ceaf6cb2745b9fd96050111e068d0eb3353fca0`. Exact local CI passed
merge `d60517f5c1400491255f16b99682133c1fe3e86b`, base
`cebb148820ee31cb30167f89821c82a26c9b4de2`, head
`461bfcea1b7555e084443165dc0ef0b545a66716`. GPU and pinned terrain fixtures were
required: 1,190 Rust tests passed (eight existing ignores), 71 app tests and 21
Python tests, with strict lint/schema, CLI smoke, bindings/app builds and all
benchmark budgets. Maximum interleaved scene regression was +1.5%, below +10%.
Immediately before merge, current refs and the tested parents/tree were checked;
merged main has exactly the tested tree.

Final-product native checks passed terrain-only fitting and same-UUID documents,
terrain/vector composition in EPSG:2056 and EPSG:3857, same-document reprojection,
pan/zoom alignment, masked lake flattening, tint/alpha, previous-Final status,
rapid preset/visibility changes, independent stored generalization scale, locks,
Undo/Redo, Save As and reopen. Source hashes and original vector feature IDs,
attributes and WKB remained unchanged. Alternate layer orders were prepared as
fixtures; the unsuccessful short row drags are not claimed as a reorder test.
Close was tested with final work queued, without claiming exact GPU timing.

The later blank screenshots were separately traced to occluded windows: raising
the window exposed the already completed image without new render/worker events.
That does not establish the cause of the original transient observation. Temporary
tracing was removed; the verified clean native app retained its 121,752-byte terrain
Metal payload. #35 is closed. Final export, broader node editing, physical-DPI
qualification and the cartographers' visual review remain separate gates.
[Final native and CI evidence](https://github.com/johnymontana/better-cartography/issues/35#issuecomment-6120386913).

### Historical terrain editor implementation and local qualification (#36)

The typed modeless terrain editor exposes named inputs, algorithm-specific
controls, composition, presets, comparison and render cancellation. Its engine
candidate passed formatting, strict workspace Clippy and 1,207 Rust tests with
the GPU and pinned fixtures required (eight existing ignores). The integrated
Debug app and 99 hostless tests across 15 suites pass with the document
checkpoint correction below. Exact local merge CI passed on head `97cb8d3`,
base `2ceaf6c`, merge `570247fd148b282a83e983c0512e934e7aff848e`
(tree `c592c8bea5f8680f0b1db9be949b9645dc7bf0b8`): all workflow run
steps, 21 cache-helper tests, the Rust/app suites, smoke renders/export and
interleaved scene comparisons. The largest scene regression was 0.7% against
the 10% gate. Native inspection subsequently prompted small header/preset
selection corrections; their final-head CI is separate.

Native checking reproduced two document-boundary failures: AppKit's delayed
change-count notification could omit a just-accepted terrain edit from immediate
autosave/close, and a custom activity queued from within an AppKit-owned save
activity could deadlock Save and Quit. An initial activity-based correction
passed the timer-autosave regression and a short native Save As/Quit sequence,
but a longer curve-edit sequence reproduced another stall. The package retained
an older curve while the document remained Edited. Tracing isolated completion-
based in-place autosave under framework-owned work; direct delegated Save also
deadlocked in a hostless probe. Wrapping scheduling in `continueActivity` did not
resolve the deadlock and caused immediate-write failures. These activity-based
approaches are superseded, not accepted as a complete fix.
[Reproduced blocker and additional routes](https://github.com/johnymontana/better-cartography/issues/36#issuecomment-6122490418).

The replacement implementation tracks accepted engine model checkpoints,
including exact Undo/Redo correspondence and a separate nonundoable asset epoch.
Native save tokens acknowledge the captured model state, so an older write cannot
clear a newer accepted command or pending draft. AppKit retains ownership of
save activities and background serialization; the writer captures immutable
package contents before unblocking interaction. No custom activity barrier or
artificial change-count notification is needed. New regressions cover public
save entry points, concurrent edits after capture, recovery, copies and stale
save tokens. An actual background recovery initializer exposed main-actor assertions in
change-count and dirty-state callbacks. Those callbacks now access only locked
model state and pending-draft registration leases; the inherited recovery and
background-query regressions pass. The remaining immediate Save/Close deadlock
was reproduced natively with a valid numeric draft and no Return. Forced
top-level Undo-group closure started AppKit safety work during preflight.
Restoring normal event grouping removed that cycle; the checkpoint ledger
already supplies immediate dirty-state visibility without artificial grouping.
Caller-owned groups and native safety checks remain intact.

Other native checks passed document Undo/Redo from the terrain tool, invalid
Save As/Duplicate/actual Quit, draft cancellation and saved-package/asset equality
in the short sequence. Panel actions preserve focused text Undo before document
history; actual typing Undo/Redo and focus restoration after an invalid Duplicate
or Quit alert pass. A same-node-ID preset replacement exposed a stale algorithm
accessibility label; its narrow operation-identity correction passed native
verification. On the final lifecycle candidate, immediate Cmd-S without Return persisted a
curve midpoint from 0.60 to 0.65, and immediate Quit with another pending draft
persisted 0.70 and exited. Native reopen displayed 0.70. Invalid Quit retained
the exact rejected text and restored focus; Cancel Edit discarded only that
draft. Document Undo/Save restored 0.70 after accepting 0.75; Redo/Save restored
0.75. Managed terrain assets remained unchanged. The 99-test run includes
public save/file-presenter routes, concurrent captured writes, copies, recovery
and invalid-draft vetoes. Artificial writer gates have independent deadlines;
concurrent-write setup settles its prior event before holding I/O, while the
decisive immediate-draft Save/Close regression has no intervening yield.

Further native checks passed numeric altitude editing and a complete slider
drag, each restored with one document Undo; Save, Save As and Duplicate retained
an invalid numeric draft with a finite-number diagnostic, and Escape restored
the accepted value. Removing a referenced operation without a replacement was
refused. Explicit compatible replacement, bypass assignment, disabling and
typed-node addition remained undoable. A missing required input stayed
correctable, and reordering changed only list order, not the saved node inputs.
Saving while comparing Original left comparison and saved Current. Reset to
Original was one Undo. Preset collisions refused silent replacement; rename,
duplicate and explicit replacement persisted, and each tested Undo restored
only that command. Replacement Undo preserved the independent terrain edit.
Preset selection now follows successful save/rename/duplicate and clears when
Undo removes its selected entry; failed commands retain the selection.

Locked settings remained readable with mutation controls disabled. Verify
Sources reported matching saved revisions. A cancelled render stayed cancelled
after a canvas pan and editor reopen; explicit Retry started work again. Closing
the parent during that work returned to the other open document. These are
functional Debug checks, not Release latency/RSS qualification. Remaining
composition, diagnostic and quality checks continue with the integrated export
build; opaque request identity and draft/history races are covered separately
by engine and hostless tests.

These newly reproduced paths do not establish a fix for the older, unreproduced
M1 Save hang (#293, open in M6). #36 remains open for remaining native composition,
diagnostic and quality checks, the unaided cartographer walkthrough under
300 seconds, and Final export equivalence through #315. No human M2 approval is
inferred from automated or computer-use results.

### Historical terrain export candidate (#315; closure recorded above)

Durable Final terrain now enters the shared raster/SVG display list through
immutable, independently cancellable export jobs. Selected masks and vector
overlays use one database snapshot; metadata capture and publication validate
the document, data epoch and coordinate context. Physical page extent is fixed
before DPI rounding, with independent X/Y pixel spacing. Bounded raster strips
and SVG image fragments reuse the canvas color sampler and global output lattice.
The existing terrain-free M1 route remains available. Unsupported terrain-map
asset expansion and nonzero rotation fail explicitly; no PDF writer is added.

At `cc4a7a994597e69d114eae66526d645470e294e7`, formatting, strict workspace Clippy
and the full workspace suite passed: **1,267 passed, eight existing ignored**,
with actual GPU and pinned terrain fixtures required. The standard Debug bindings
and app build passed; **106 hostless tests in 16 suites** passed. Numerical
tests cover 150/300/600 DPI at fixed scale, fractional extent, independent
metadata/corner/centre controls, alpha/nodata/strip seams, newer edits, cancellation,
and bounded scene expansion. A real staged PNG writer test injects ENOSPC after
one encoded strip and before completion; old image/world/CRS files and history
survive, temporary output disappears and reservations are released. This is
distinct from the existing publication rename/rollback/recovery tests.

Native d5d0a779/a9d342c checks exported accepted Current while Original was being
compared; invalid text refused export and remained focused. Save-panel cancel
then retry worked, and one Undo after PNG/TIFF exports restored the complete
original project. The 100×50 mm/300 DPI outputs were 1,181×591, with matching
decoded RGB and geotransforms. Nonempty selected relief exported as transparent
UInt16 RGBA, LZW-compressed 256×256 tiles; color relief is not an elevation raster
and the container does not add source terrain precision. Native cancellation
during terrain reading preserved an existing image and both sidecars; retry
succeeded. A stored rotated fixture refused with #171 guidance and no artifact.
The corrected sheet exposes separate editable width, height, DPI and pixel
controls with current unit labels.

QGIS 3.44.15 independently overlaid the actual EPSG:3857 GeoTIFF with its original
EPSG:4326 DEM, unchanged EPSG:2056 contours/lake geometry and corner/centre
controls at overview and 1:15,000. The selected hole/island and excluded polygon
aligned without an observed shift or strip seam. Native embedded 300-DPI/mm and
linked 150-DPI/point SVGs retained physical page dimensions, named editable vector
paths/text and terrain image fragments. Exact artifacts, hashes, QGIS project,
native observations and their limits are under `/tmp/m2-315-native`.

Exact-current-base local CI and final native/CLI pixel comparison remain pending
at this checkpoint. No whole-process RSS, performance, human cartographer review,
or #40 approval is inferred. #315 remains open until its final integration gates.

## Owner-approved agent milestone split — 2026-10-14

The owner now sequences **M2 v1 → M3 Interactive Agent Preview (#670) → M3.1 Full Agent
(#50, milestone14) → M3.5 Terrain v2 (#479) → M4**. Earlier M3 references above describe
the original complete-agent scope, retained in M3.1; the interactive preview uses a bounded
safe subset and does not claim complete Terrain v1 agent coverage or visual/hardware
qualification. No Terrain v2 requirement is waived or pulled into the preview. See
[m3/671-interactive-preview-scope.md](m3/671-interactive-preview-scope.md) and
[m3.1-status.md](m3.1-status.md). M1/M2 evidence and baseline limitations are unchanged.
