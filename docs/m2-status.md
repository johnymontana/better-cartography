# M2 terrain — execution and evidence

M2 is in progress. This record begins on 2026-10-11 from main
`dd1fc4bc696118928e220c0ab2aed22f2e58a675`, the published M1 internal preview.
The contract, fixture, DEM provider and tiled executor foundations are merged.
Terrain authoring, shading primitives, tone/blends, contours, generalization and
the mask/tint foundations are merged. Integrated terrain rendering is now accepted;
general authoring, Final export, qualification and customer acceptance remain pending.
[Issue #40](https://github.com/johnymontana/better-cartography/issues/40) is the
authoritative execution and acceptance index. Read `AGENTS.md` and
[the M1 handoff](m1-status.md) before changing code.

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
| #32 | Ground-unit generalization and map-scale blend | Foundation merged in [#429](https://github.com/johnymontana/better-cartography/pull/429); integrated visual/DPI acceptance remains open |
| #312 | Local light and horizon AO | Foundation merged in [#461](https://github.com/johnymontana/better-cartography/pull/461); exact local CI, native authoring and small-fixture Release cost measurements passed; integrated appearance/Final export acceptance remains open |
| #33 | Tone and blends | Merged in [#406](https://github.com/johnymontana/better-cartography/pull/406) |
| #313, #314 | Masks and tint | Mask foundation merged in [#419](https://github.com/johnymontana/better-cartography/pull/419); tint foundation merged in [#428](https://github.com/johnymontana/better-cartography/pull/428); downstream acceptance remains open |
| #34, #316 | Contours and slope/aspect class polygons | Contours merged in [#418](https://github.com/johnymontana/better-cartography/pull/418); classes merged in [#459](https://github.com/johnymontana/better-cartography/pull/459) after exact CI and final-product native checks |
| #35, #315 | Scene integration and georeferenced raster/SVG export | Scene/Zoom-to-All accepted in [#462](https://github.com/johnymontana/better-cartography/pull/462); #315 export implementation, full workspace checks and native/QGIS checks pass, with exact-merge CI pending |
| #36, #317, #318 | Native authoring, retouch, source refresh and offline integrity | #36 implementation is in progress after #35; retouch and source management await their listed dependencies |
| #320, #40 | Integrated qualification and human acceptance | Pending implementation |
| #37, #319, #38, #39 | Optional dataset/neural research | Owner deferred to [separate follow-up](https://github.com/johnymontana/better-cartography/milestone/10); remains open |

The owner explicitly elected on 2026-10-11: **“Defer optional neural work;
complete required M2.”** Issues #37, #319, #38 and #39 remain open in
[Optional neural relief — deferred follow-up](https://github.com/johnymontana/better-cartography/milestone/10),
with the decision recorded on each issue and #40. This satisfies the optional-work
scope disposition; it does not claim implementation, a negative experiment or
research acceptance. Future neural work requires an explicit owner election and
scope/budget. No paid compute, data purchases or model downloads are authorized.
Required M2 implementation, performance, native and human gates remain unchanged.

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

## Validation and merge evidence

One issue, branch and PR; merge sequentially after full local CI on the current
main merge candidate. Hosted Actions remain unavailable. Run
`CARTO_REQUIRE_GPU=1 scripts/local-ci.sh <pr>` and record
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

## Required native and human gates

The complete #40 flow includes source/units/processing-CRS setup, Swiss relief,
generalization/light/tone/tint, lake masks and local retouch; contours and class
polygons; styled vector composition; locks/undo/save/reopen/Save As; explicit DEM
replacement with conflict review; and offline cold recomputation with caches removed.

Final-quality PNG/TIFF/GeoTIFF and SVG must retain fixed physical scale and pass
150/300/600-dpi, alpha, georeferencing and layer-order checks. QGIS alignment is an
independent QA check. PDF implementation and nonzero terrain view rotation are outside
M2; the latter must fail explicitly instead of emitting misleading georeferencing.

Two cartographers must independently record whether the pinned Alps result is
comparable to Eduard. Freeze the matched inputs/settings and the rubric before review:
landform fidelity, ridge/valley readability, micro-noise, seams/halos, water treatment,
tint balance, and vector/label legibility. Include a non-Alpine sample and synthetic
edge cases. Disagreement is not automatic success. A separate native authoring
walkthrough must be completed by a cartographer in under five minutes from its
recorded start state, including compute waits and any friction.

The owner confirmed on 2026-10-11 that both reviewers and Eduard can be arranged.
Eduard is available locally. Preliminary agent exploration used a **synthetic**
512-square, 15-metre grid to inspect the layer stack, macro/micro generalization,
illumination, aerial perspective, curves and layer masks. This is workflow research,
not the Alps comparison or a quality signoff. No review outcome is recorded yet.
The criterion-by-criterion rubric and independent overall comparable decision are
recorded in [the review preparation](https://github.com/johnymontana/better-cartography/issues/40#issuecomment-6111871905).

Eduard 1.4.18 also opened the pinned #310 projected Mattertal reference through
its native Import Grid flow. A separate default Manual Shading document and
GeoTIFF were saved under `/tmp/m2-eduard-reference`, with input/export hashes and
settings in `input.json` and `export.json`. The export preserves the 367×528
grid, 30-metre cells and EPSG:2056 affine exactly. This preliminary reference
establishes a reproducible comparison path; it is not a matched finished map,
the timed walkthrough or either cartographer's quality approval. Eduard's displayed
illumination angle is not presumed equivalent to our grid-north azimuth.

## Performance and resilience gate

Issue #320 owns reproducible Release measurements: commit, OS, chip/GPU, RAM,
thermal/power state, fixture/settings and cold/warm cache state; separate read/warp,
compute, transfer, composition and export stages. Record at least ten warm samples
and p50/p95. Do not infer 16-GB support from higher-memory hardware.

Terrain-owned allocations must stay within min(2 GiB, 25% physical RAM); report total
process/baseline allocations separately. Cancellation prevents document commit
immediately and stops scheduled compute within one second, with blocking I/O reported
separately. The 10000-square classic compute goal and 2048-pixel warm preview p95 target
need measured results or explicit owner-approved disposition. Never waive corruption,
lost edits, stale commits, seams or wrong georeferencing as performance limitations.

Implementation, qualification and human results remain pending unless explicitly
linked to actual issue/PR evidence above. The historical Save hang #293, broader performance
#286, rotation #171 and other approved M1 deferrals are not resolved by M2 planning.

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

### Terrain editor implementation and local qualification (#36)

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

### Terrain export candidate (#315)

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
