# #506 — output, previews and shared registry adapters

The retained source checkpoint `49789dc8` is preserved by
`codex/506-preserved-49789dc8`. Its three preview rows were uncompiled and did
not complete #506. This implementation ports that source to the current #44,
#579 and native-history contracts and adds the remaining output/registry scope.
Validation below is pending until an exact command/result receipt is recorded.

## Operation and parameter coverage

| Rows | Shared behavior |
| --- | --- |
| `render.png.render`, `render.svg.render`, `render.warnings.list` | Immutable terrain-aware Final display-list capture; bounded CPU/optional Metal PNG, embedded SVG and factual scene warnings |
| `export.raster.run` | PNG, JPEG and GeoTIFF; pixel/physical page dimensions, DPI, view/all/custom extent, transparency, world/CRS sidecars, TIFF 8/16 bits and none/LZW/Deflate, JPEG quality |
| `export.svg.run` | Scene-size or physical pages; DPI, extent, precision, px/pt/mm attributes, Illustrator IDs, editable/outlined text, embedded/linked images |
| Both output rows | Optional standalone Terrain v1 color relief; durable Current pipeline/settings, Final quality, shared masks/overlays and source proof; real publication artifacts |
| `export.extent.check`, `export.layout.get`, `export.terrain.check`, `export.timing.get` | Established extent provenance, physical lattice/geotransform, terrain selection and actual recorded phase timings (null where unavailable) |
| `export.job.cancel`, `job.registry.list`, `job.registry.observe`, `job.registry.cancel` | Exact document/registry/job identity over the existing registry; bounded inspection and observation; acknowledgement separate from physical settlement |
| `export.raster_remote.run`, `export.svg_remote.run`, `render.png_remote.render`, `render.svg_remote.render`, `export.extent_remote.check` | Explicit network-capable variants of the same shared operations, with a distinct Network prerequisite; file output also binds the exact destination |

Terrain output settings are owned by #506. #610 consumes these rows for its
integrated create/refine/save/reopen/export scenario and owns derived lineage.
Exporting reads accepted Terrain v1 graph/generalization settings; it does not
create an alternate terrain-settings model or change the document. Export scale
is determined by the extent and physical page; DPI changes sampling. The stored
terrain generalization scale remains independent, as in the accepted native UI.

## Execution, effects and resources

Schema, scope, file authorization and revision checks run through the ordinary
capability dispatcher. Capture is short; all-layer bounds, SQL/scene preparation,
Final terrain sampling, encoding and filesystem publication run outside the
live Engine lock. Run-owned cancellation tokens remain attached across those
physical worker phases. Immediate reversible edits retain the existing controlled
history and event-attribution path. The host-selected preview boundary is
unchanged; #691 owns full native Chat activation.

The controlled-dispatch audit adds exactly `export.raster.run`,
`export.svg.run`, `export.raster_remote.run`, and `export.svg_remote.run` to
`SAFE_JOBS`, using that run-owned #579 contract. The only additional safe actions
are `export.job.cancel` and `job.registry.cancel`: both acknowledge cancellation
of the exact document/registry/job identity and retain physical settlement.
The preview scope allowlist is unchanged. The three registry rows and export
cancel alias are version 2 because their bounded envelopes/identity arguments
change the prior manifest contract (ADR 0012).

Terrain-free raster and scene-unit SVG retain the existing M1 writers, including
asset and cached vector-tile behavior. Their shared scene builder now applies
the same bounded row/style/IR/label admission as Final output; legacy SVG also
uses the existing Writer's XML/glyph/image admission with retained grants.
Its 64 MiB serialization allowance is backed incrementally in 1 MiB work
chunks with the existing twofold workspace slack, held through actual document
and file writing. A small SVG does not reserve the full 128 MiB maximum.
Legacy output and terrain-free preview IR use that same incremental backing:
their existing 32 MiB scene-work ceiling and 64 MiB maximum twofold workspace
remain unchanged. Actual asset bytes retain a separate grant. The retained
admission travels with prepared IR, export jobs and strip workers until their
display lists drop, including failed, cancelled and closed-document paths.
Native Final/Terrain capture keeps its established fixed scene grant.
Authorized derived tile-cache preparation runs on the captured private
connection before the read transaction begins. The immutable scene then reads
cached rows without another transactional cache write; snapshot validation is
unchanged. Stop checks before/after each actual request and between layers
retain physical ownership of a pending fetch and prevent later acquisition.
Terrain and physical SVG use the existing
bounded Final exporter. The same #497 registry, #579 staged publication and
pinned-directory/issued-effect controller own all outputs. File effects report
actual artifacts and are explicitly separate from map Undo. Cancellation before
publication preserves existing files/sidecars; an issued write reports its actual
completion or retained recovery. A repeated operation key returns its original
job instead of repeating the effect.

The exact project/data/revision barrier runs after worker preparation, before
handing immutable IR to the established writer. Subsequent manual edits may
coexist with export of that captured revision, as in the native snapshot
contract; the receipt reports that revision. Stop/document/run identity still
gate external publication. No divergent late revision policy is added.

Previews are 1–1024 pixels/points per side, with an 8 MiB encoded-output cap.
They create no files or synthetic output jobs. Native allocation grants stay
alive through worker completion and preview transport serialization. A requested
GPU backend never silently falls back to CPU. Output retains established
format/work/memory limits and truthfully refuses unsupported rotated maps.

Output rows do not acquire implicit network authority from a file-write
approval. Local-authority preflight refuses known remote dependencies and generic
GDAL raster files before bounds or source reads: a local filename can contain a
VRT or other driver metadata with external dependencies. Its diagnostic names
the network-capable variant. Those variants preserve the native local
PNG/JPEG/TIFF/worldfile workflows as well as remote inputs; their ordinary policy
decision binds network authority and, for output, the exact destination. No
download occurs in the model inference path.
Network-backed vector tiles also require that variant even when a region is
already cached, because the native tile builder can acquire missing coverage.
Local PMTiles retain the local route.

For Terrain v1, #506 retains the existing rejecting URL resolver through each
immutable TerrainRenderCapture and TerrainSourceCheck in local output/previews.
This closes the physical-read gap when a linked nested descriptor changes after
capture. Native source workflows and explicitly approved network variants retain
their existing resolver defaults. #611 still owns authoritative bounded,
cancellable pre-job inspection of current descriptors/generated-source lineage
and typed network refusals across the other terrain capabilities; #506 ports
only the resolver-retention seam, and does not close #611.
#683 separately owns cancellation transport to a foreign process. Same-process
cancellation or a truthful foreign-owner refusal does not close #683.

## Deterministic checks prepared

- Format/settings conformance compares actual PNG/JPEG/TIFF8/TIFF16 artifacts,
  decoded pixels and georeferencing against the native-shared writers. SVG
  artifacts cover px/pt/mm, physical pages, embedded/linked images and writer
  options. The source document, revision and native Undo label stay unchanged.
- Real GDAL Terrain v1 fixture compares Final pixels, CRS/geotransforms, TIFF
  depth and actual SVG companion bytes between agent and native-shared output.
- Real local PNG/JPEG/TIFF sources produce equivalent artifacts through the
  network-capable path. Local calls and unapproved network calls make no request
  or file effect; actual loopback GDAL transport runs after approval. A nested
  Terrain VRT changed after capture is refused by the retained local worker
  resolver before any connection, for both output and preview.
- Stop at capture, prepared-scene and pre-publication boundaries preserves old
  files. A real first-strip Stop settles a physical cancelled job, and replay
  does not write again. A separate FFI test holds an actual progress callback,
  proves a live Engine read can finish while held, then Stops the same output.
- Preview conformance covers immutable source checks, warnings, dimensions,
  closed options, native/GPU ownership, cancellation and output limits.
- Registry checks cover typed identity, bounded pages/events, gaps/cursors,
  factual known/unknown outcomes and observer preservation. Actual controlled
  `job.registry.cancel` and `export.job.cancel` calls refuse a wrong registry,
  acknowledge the current owner, retain Cancelling/physical ownership until
  preparation is dropped, and settle Cancelled without writing.
- Actual amplified styles refuse in the separate legacy scene and SVG XML
  allowances before replacing old files. Tile regressions cover authorized
  uncached acquisition, zero local/unapproved requests, native PNG/SVG artifact
  equivalence, cached reuse, and bounded PNG/SVG previews without files. A held
  tile response checks physical Cancelling ownership and no later fetch on Stop.

These are prepared tests until the exact receipt below is filled. Mocked,
skipped or source-only checks do not qualify hardware, model quality or UI.

## Validation receipt

Focused checks on 2026-10-15 after rebasing onto `309747ff`. The output and
retained-admission checks include the incremental SVG backing fix `aea23f40`;
registry, preview and FFI receipts precede that narrow writer fix. The final
native-oracle fixture isolation below still awaits combined validation.

- `CARTO_REQUIRE_GPU=1 CARTO_REQUIRE_TERRAIN_FIXTURES=1 cargo test -p carto-session --lib output_`: 30 passed,
  zero failed/ignored (25.05 s). Includes actual loopback HTTP/GDAL, nested VRT,
  source proofs, real files and controlled physical Stop boundaries.
- `cargo test -p carto-session --lib job_registry_`: 7 passed, zero
  failed/ignored (0.42 s), including foreign journal facts and bounded payloads.
- `CARTO_REQUIRE_GPU=1 cargo test -p carto-session --features offscreen --lib preview_`:
  18 passed, zero failed/ignored (0.72 s). Actual CPU/Metal Final-terrain pixels
  agree within two 8-bit codes, and completed GPU/output grants release.
- `CARTO_REQUIRE_GPU=1 cargo test -p carto-ffi --lib render_preview::`: 2 passed,
  zero failed/ignored (0.38 s). An actual held strip-progress callback leaves a
  live Engine read free to return; Stop preserves the original output and the
  physical registry settles Cancelled. Native wrappers match ordinary invocation.
- `cargo test -p carto-render --lib retained_admission_`: two passed, zero
  failed/ignored. Actual reservations cross chunk boundaries, retain the ceiling,
  refuse insufficient budget before buffer growth, and release on drop.
- `cargo test -p carto-session --lib output_legacy_`: three passed, zero
  failed/ignored (0.15 s). A real tiny SVG writes under a tight private ledger
  while grants remain live across both write callbacks; success, insufficient
  budget and cancellation release them. Both amplification refusals remain.
- The five new legacy scene/XML amplification, tile authority/cache compatibility,
  pending-request Stop and derived-cache snapshot-barrier regressions passed.
  The tile preview SVG comparison initially used unlike attributes: a 64-point
  Final preview emits 85.333 CSS px, while legacy native SVG emits 64 px. It now
  requests point attributes explicitly on both sides and compares exact bytes;
  independent px/pt/mm dimension checks remain in preview conformance.

The initial sandbox could not bind loopback sockets; transport checks were rerun
with local test socket access. The immutable cache seed invalidated vendored
Skia correctly; the official prebuilt at the pinned vendor revision was used,
without a Skia source build. No initial failed/source-only attempt is counted as
passing evidence.

Strict `cargo clippy --workspace --all-targets -- -D warnings`,
`cargo fmt --all --check` and canonical capability-schema equality passed on
`aea23f40`. No lint allowances were added. Core schemas are unchanged and their
canonical check passed; capability/output/job/preview schemas were regenerated.
The first required GPU/terrain workspace run stopped at session tests: 762 passed,
one failed, three ignored. A tiny SVG requested a fixed 128 MiB grant while only
133,469,400 bytes remained in the process-shared 512 MiB ledger. This was a real
bounded refusal, not a passing gate. Incremental backing resolves that case.
The next required run passed it but stopped at a separate native-reference
fixture: 763 session tests passed, one failed, three ignored. Its independent
reference preview requested 9,732,096 bytes with only 4,599,000 available on the
production shared ledger, before any adapter call. That expected-byte generator
now uses the existing private 512 MiB control seam; actual adapter calls still
use the production ledger, and all expected artifacts/refusal/lifetime assertions
remain unchanged. Neither failed workspace attempt is qualified as passing.

The combined pre-PR run then passed all 1,954 Rust tests with GPU and terrain
fixtures required, plus strict Clippy and canonical schemas. The full native
bundle exposed three stale Swift expectations that export was still pending.
Those SDK routing tests now require implemented metadata and the actual
file-overwrite approval outcome, with an owned destination, no output, no job and
unchanged revision. The original transcript confirms that the real policy gate
returned `needs_approval`; no export was granted or executed by these tests.
The failed bundle is retained at
`/tmp/m31-prepr-native04-20261015/app-tests.log`; separate scope/SQLite failures
belong to #695. These revised routing assertions remain unrun until the next
focused/full native checks.

A later unchanged-memory combined run, final05, exposed another concurrent
shared-ledger refusal: `render_remote_preview_requires_its_own_network_approval`
requested 9,633,792 bytes with only 6,706,704 available in the shared 512 MiB
budget; 771 session tests passed, one failed and three were ignored. Its failed
receipt remains `/tmp/m31-prepr-final05-20261015/rust-workspace.log`. This failure
is not a passing gate; the earlier same-source success does not qualify it away.
The fixed 64 MiB IR claim on each tiny concurrent legacy scene is now replaced
by the incremental backing above. No default test concurrency, actual adapter
budget, refusal, artifact or lifetime assertion changes. New deterministic tests
prepare and write tiny PNG/SVG IR under a 16 MiB private ledger, and render a
tiny preview with real pressure held in a 64 MiB ledger. They also retain its
actual transport grant, release cancelled prepared IR, and refuse an insufficient
scene budget without changing the document or creating preview jobs. This source
delta is formatted but uncompiled; its focused/full and paired native validation
remain pending in the coordinated combined worktree.

Pending generated-schema equality, required workspace
tests, independent review, current exact-merge local CI and coordinated native
QA. This receipt does not qualify actual model behavior, 16 GB hardware or a
remote production HTTPS endpoint.

## Native handoff

1. Open a local Natural Earth map and the pinned Terrain v1 fixture. Record the
   exact app/engine build, model/runtime/tool IDs and approved output directory.
2. With full-agent scope activated only by #691's host integration, ask Chat to
   export current view, all layers and custom bounds to PNG/JPEG/TIFF8/TIFF16 and
   SVG. Exercise both dimensions and physical pages, 150/300/600 DPI, transparent
   paper, world files, each TIFF compression and embedded/linked SVG.
3. Inspect the actual artifacts against File → Export using identical settings:
   decoded pixels, CRS, geotransform, DPI, physical page, editable vector/text
   structure and linked companions. Inspect standalone relief and mixed overlays.
   Repeat with local PNG/JPEG/worldfile and an approved remote Terrain v1 source:
   local-authority refusal must name the network-capable variant, whose separate
   approval precedes actual transport and preserves native writer behavior.
4. Export over pre-existing image/sidecars. Stop during a real preparation and
   during strip progress; inspect the files and final registry state. Retry the
   same operation key and confirm no second write. After a successful export,
   map Undo must not claim that it restored overwritten external files.
5. Edit the map before the preparation finish barrier, switch/close documents,
   and repeat with same-UUID replacement. Verify refusal before the barrier or a
   factual immutable captured-revision result after it, plus preserved newer
   manual edits/history. Stop must still gate the actual issuance boundary.
6. Keep the preview host scope selected in a preview-only configuration and
   verify output tools remain unavailable. Foreign-process cancellation is
   qualified separately under #683; 16 GB/model/human gates remain independent.

## New regression compilation and early-refusal correction

Combined pre-PR final07 at merge `5ce4b1b6` stopped in strict Clippy because
the new legacy-output regression passed `&JobId` to the public `&str` lookup.
The test now uses the job's public string spelling; production and assertions
are unchanged. The failure remains in
`/tmp/m31-prepr-final07-20261015/clippy.log`.

Final08 at merge `348e9195`, tree
`e3e36f0dc016cd163f42c45d0156e3754dd720dc`, passed formatting, strict workspace
Clippy and both canonical schema checks. The full Rust run then passed 773 of
the 774 active session tests but failed the new one-MiB negative preview case:
actual capture metadata already required 1,053,592 bytes, so the intended
budget refusal happened at capture before its test-only unwrap could reach
preparation. This is an invalid phase assumption in the new regression, not a
successful full-workspace receipt. The exact failed log remains at
`/tmp/m31-prepr-final08-20261015/rust-workspace.log`.

The negative case now chains actual capture and preparation as one fallible
operation. It keeps the same one-MiB limit, required budget-error diagnostic,
zero retained bytes, unchanged project and no synthetic jobs. A valid earlier
refusal is no longer unwrapped as success. The positive actual preview/workspace
retention, cancellation and legacy-file tests remain unchanged. The original
remote-preview shared-ledger failure passed in this run; the new native FFI
classification/admission lifecycle tests also passed. A complete passing final
source run and exact-current-main CI remain required.

## Actual combined pre-PR validation — 2026-10-15

The independently reviewed final source passed combined pre-PR validation at
merge `a842ba9e4b9cc7556259f5ac8aa2e12bfd2a5701`, tree
`ff0e862cb33184076ef1d6852e2cbe1ed71d1184`, based on main `309747ff`.
Formatting, strict workspace/all-target Clippy, both canonical schema checks and
the full Rust workspace passed with GPU and pinned terrain fixtures required.
Current paired Release engine bindings were generated; full Debug native tests
passed 221 app tests in 32 suites and 468 agent tests in 75 suites, with no SQLite
unlink warning found. The app and production headless runner both built.

Exact candidate heads, commands, exit codes, durations and log hashes are in
[506-prepr09.json](506-prepr09.json). This is a combined pre-PR receipt,
not the mandatory exact-current-main full local CI: benchmark budgets, interleaved
scene regression, CLI and actual-process gates remain required before merge.
The evidence-only commit following this run changes no executable source.
Full native Chat activation, actual model/corpus/16 GB and human gates remain
separate; no such qualification is claimed here.

Actual native baseline output inspection is preserved in
[506-native06-output-baseline.json](506-native06-output-baseline.json): a
600×300 RGBA PNG has transparent/nonzero pixels and 11811 pixels/metre (300 dpi),
with world-file and CRS companions; physical SVG is 50.8×25.4mm with a
144×72-point viewBox and real vector paths. This baseline predates the final
incremental admission follow-up; the final shared writer/admission/runtime checks
are the prepr09 run above. The complete native Chat export matrix still requires
#691's full host scope. The preview host remains restricted.
