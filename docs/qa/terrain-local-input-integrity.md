# Terrain v1 local-input integrity (#476)

This contract covers a managed copy of a local DEM, or a linked DEM already present
at its recorded local path, with the recorded PROJ installation and required grids
available locally. A managed DEM and its dependency manifests travel in the map
package. A linked DEM remains external; Save As does not make it portable. Remote
AOI materialization, source replacement/relinking and automatic grid downloads
remain outside this contract (#318).

The document retains source identity/hash, band and units, preprocessing, fixed
processing CRS/grid, dependency manifests and pinned processing transforms. The
Sources and processing disclosure shows these recorded values without opening
files. Verify Sources performs bounded hashing/native reopening on the existing
worker path. Completion must still belong to this live session, layer inputs and
latest verification request. An invalid source retires that layer's render request,
prepared-cache generation, available/submitted image and scene compatibility at
completion, before any subsequent canvas request. It is runtime invalidation, not
an edit or a new source revision. Cancellation and insufficient-memory failures do
not establish invalid input and do not retire a good image.

Restore an ordinary linked input to its exact recorded bytes and location, then
verify and recompute. If a recorded projection resource was missing or changed,
restore its exact bytes and restart the app before retrying: native database
handles may remain invalid after restoration. The full-path diagnostic remains
actionable until restart, and no alternate transform is selected. To use different
bytes or a different installed transform, import a new terrain layer. Verification
never silently repairs, refreshes or replaces inputs.
The CLI uses the same completion proof:

```sh
/path/to/accepted/carto terrain project /path/to/copied-map.bcarto show LAYER_ID --verify
```

It prints durable inspection and verification records, exits unsuccessfully for
invalid inputs, and does not save the package. The existing PNG, TIFF and SVG
exports reopen their immutable input snapshots; a successful inspector check is
not a waiver of export-time checks.

## Automated gate and artifact boundaries

- `carto-session::terrain_render::source_verification_tests`: actual local managed
  and linked sources, Final image → changed/missing linked bytes → explicit
  verification with no draw; unrelated managed image survives; exact restoration
  recomputes equal pixels; model/generation/Undo remain unchanged. Detached old
  preparation stores cannot populate the new cache generation or publish stages.
  Canceled, budget-rejected, obsolete, foreign, removed, replaced and closed checks
  cannot publish.
- Shared-source tests use independently imported source IDs and a two-source
  composition: only layers referencing the failed path/revision are retired.
  Existing linked VRT child inventories are matched after verified restoration.
  A still-preparing worker without a published inventory restarts as Idle (no
  false failure diagnosis); a completed proven-unrelated image is retained.
- `carto-data::terrain::projection::private_database_missing_precedes_crs_parsing`
  uses a child process and an exact private copy of installed proj.db. It checks
  missing-resource attribution before native CRS parsing, persistent actionable
  restart guidance after exact restoration on the same live worker, and a second
  process reopening the exact saved source and display operation. No globally
  installed resource is removed or changed.
- `carto-data::terrain::projection` named-resource test: missing private resource,
  changed hash, and a nonexistent required grid produce actionable local names
  without changing the machine's installed resource files.
- `carto-cli/tests/terrain_authoring.rs`: actual `show --verify` succeeds for a
  managed copy after original deletion; missing package asset fails with its
  durable path, while every remaining package byte is preserved. A second actual
  CLI case refuses a same-path, same-length changed linked input and accepts exact
  restoration without saving the package.
- Existing managed Save As/reopen, linked same-path identity, immutable export
  lifetime/cancellation, alpha/georeferencing and pinned projection tests remain
  required. These do not substitute for the actual OS-denied native run below.

## Native/offline proof prerequisites and procedure

Earlier `d2e8237` native receipts establish actual denied-network managed/linked
results below. Corrected `235b0e8` projection restart and managed three-format replay passed;
its separate denied-process linked cold reopen passed too. Final review and
exact-current-base CI remain pending. These are separate artifacts, and this
record does not close #476.
Root/operator owns all app launches, projection-resource setup and evidence.
Use the existing fixed QA 3 app identity/path; do not create another bundle.

1. Record accepted source, exact CI merge/base/head, app/executable/linked kernel
   hashes and machine/OS/PROJ identity. Use a new evidence directory and cloned
   packages. A suitable existing managed seed is the final accepted #315 map with
   original Mattertal Float32 EPSG:4326 DEM, fixed EPSG:2056 grid, mask and contour
   overlays; inspect and freeze the actual current package rather than assuming
   that an earlier working copy still has the desired settings. Preserve all
   source files and package inventories. Make a second layer/package through the
   typed import API using Linked ownership and the identical local DEM bytes,
   band, units, grid, preprocessing, pipeline and scale; record its absolute path.
2. Record baseline source/settings inventories and Final PNG, GeoTIFF and SVG
   exports for each ownership mode with identical extent/page/DPI/alpha settings.
   Include mask, contour and vector-overlay identities. Record decoded pixels,
   GeoTIFF CRS/geotransform/bands, PNG world/projection sidecars, and SVG image and
   overlay metadata separately from codec/file hashes.
3. Establish **actual process-scoped OS network denial**, not merely PROJ_NETWORK=OFF.
   On a host providing `/usr/bin/sandbox-exec`, an operator may qualify a private
   profile `(version 1) (allow default) (deny network*)` and launch the accepted
   QA executable directly under it. Verify that this mechanism is supported on
   the actual OS and effective for the actual QA process/children; retain launch
   argv/profile/hash/PIDs and a network-denial probe/log tied to the confinement.
   A denied helper probe alone does not prove a separately launched app is denied.
   If the host cannot establish effective denial, keep this acceptance incomplete;
   do not weaken it to an environment-variable or airplane-mode claim.
   The source-prepared [same-PID launcher](../../scripts/terrain-offline/README.md)
   records a successful loopback positive control, explicit denied socket probe,
   then execs the QA binary in that exact confined PID and verifies its live path.
   Successful controls and same-PID QA launches were recorded for the earlier
   native matrix; each new candidate run must retain its own confinement receipt.
4. Quit the QA process. On the **disposable copies only**, inventory then clear
   only `cache/` if present. Preserve `project.json`, `data.duckdb`, manifests and
   every `assets/terrain` file: those are inputs, not disposable caches. Record
   exactly what was removed (including an absent/empty cache). Relaunch under the
   established denial to clear in-memory executors/native handles. Cold-open,
   Verify Sources, recompute visible Current Final and export the three formats
   again. Compare the recorded identities, decoded pixels/alpha and georeferencing
   to the accepted baselines; report any difference without fitting a tolerance.
5. Managed case: Save As, close, cold-reopen the copy and repeat Final/export with
   the original import file unavailable. Linked case: separately show its external
   path/portable warning and healthy cold verification while that exact file is
   retained. Neither package may adopt a new source hash, grid or policy.
6. On a **copied linked input**, rename/remove the file and invoke Verify Sources
   while an old Final image exists. Capture the full path, exact-restore/new-layer
   guidance, Failed state and removal of available/displayed Final status/image
   before any pan. Retry/export must refuse, preserving an existing export target.
   Restore exact bytes and verify/recompute successfully. Repeat with a same-path,
   same-length changed-byte file, then restore original bytes. Check project,
   managed assets, dirty state and Undo are unchanged by each verification.
7. Use the already-required **proj.db** for the projection-negative proof; a
   new external grid is not required. Start the fixed QA 3 process with a private
   exact copy of its recorded PROJ database. For the current development QA app
   (`CartoBundledRuntime` absent), pass `PROJ_DATA=/private/probe/proj` and
   `PROJ_NETWORK=OFF` only in that process's launch environment, before engine
   use. First reach healthy Final and verify that the process actually opened the
   private database (record PID/open path and database hash). GDAL initializes its
   explicit search path from this configuration; later terrain contexts inherit
   that path. Do not change the global environment, Homebrew resources, or any
   other app. A packaged app with `CartoBundledRuntime=true` instead uses its own
   Resources/proj directory; do not assume the environment overrides that path.
   With the same QA process and an old Final visible, rename only the private
   proj.db, then Verify Sources without panning. Require a full named-resource/
   lookup-path diagnostic, exact-restore guidance, Failed status and no stale
   current Final for any layer sharing that recorded database. Capture project,
   asset and Undo/dirty-state equality. Restore identical bytes; Verify must now
   state that the recorded hash matches but an app restart is required. Quit,
   cold-launch the corrected app under verified denial using the same private
   resource path, then Verify, reach current Final and export PNG/GeoTIFF/SVG.
   Compare to the frozen baselines and check the globally installed database hash
   stayed unchanged. No same-process cache cleanup or changed transform is used.
   Restarting with the database missing may cause an earlier startup failure and
   is not a substitute for the live ready-to-failed test. A shell environment or
   unit-test result alone does not prove that the native process used the private
   lookup. Actual OS-level network denial remains the separate gate above.
8. Save/reopen the healthy copy after restoration. Freeze the final settings/input
   inventories, screenshots, command receipts and denial evidence. Link #320
   performance and #40 basic workflow separately; no performance or human-gate
   result follows from this integrity run.

## Recorded local evidence

Earlier `d2e8237233c8e156968e6517c8969f8e090cc4b0` completed managed Save As with a
controlled original path unavailable, fresh denied-process reopen, and separate
linked-file testing. Loopback success followed by EPERM and same-PID verified QA
exec establish OS denial; PROJ_NETWORK=OFF alone is not counted. Only absent or
empty disposable package caches were cleared, preserving all managed assets.

At 100 × 50 mm, 300 dpi, 1181 × 591 pixels, all six native managed/linked PNG-world,
Byte-LZW GeoTIFF and embedded SVG outputs exactly match the baseline decoded
pixels/alpha/georeferencing or SVG image/vector structure. Codec bytes also match.
Each export reported one canonical CPU warning; no broader backend or performance
claim follows. Contour display was hidden in this fixture; their 26 durable
features, two lake features and one Natural Earth feature remain exact.

Missing linked files and one-byte same-path/same-length changes refused Verify
and export, retired prior Final without pan, and preserved package and existing
export target. Exact restoration recovered Verify and visible current Final using
cache hits (0 CPU/0 Metal nodes); Undo/Redo stayed disabled. Normal Save rewrote
DuckDB/manifest bytes, while six read-only SELECTs on disposable clones confirmed
all 29 FIDs, every attribute and WKB exact against both prepared data and the
independent #315 records. Project JSON and assets stayed exact.

The old product's exact proj.db restoration still failed in process with SQLite
code 10. That receipt is retained. The corrected candidate uses a fixed runtime
identity latch and explicit restore/restart guidance; it neither resets global
native state nor changes saved projection/source math. At local commit
`235b0e839f5e2c7bf4ec5ea13086c1ea943007c3`, fmt, strict workspace all-target Clippy,
1,287 Rust tests (eight existing ignored; GPU and terrain fixtures required),
Release bindings/CLI and the Debug Swift app build passed. The earlier 114 Swift
tests are unchanged-source historical evidence, not a corrected-product rerun.
The corrected native run first retired old Final on missing proj.db and retained
full-path restart guidance after exact restoration. A new denied process then
verified sources, showed current Final (7 CPU nodes, 1 Metal node, 5,369,100 cache
hits) and completed all three managed exports exactly equal to the baseline.
Package/history and global/private database hashes stayed unchanged. The Verify
action restarted an initial draw within the fresh process; no OS cache-cold or
zero-reuse claim follows. A further denied process cold-opened the saved linked
copy, showed its path/portability warning, verified the recorded source hash and
reached visible current Final with the same reported node/cache counts. Both final
package inventories stayed byte-exact and Undo/Redo disabled; normal Quit exited
zero. Its linked database is byte-identical to the earlier 29-record audit. No
linked exports were repeated on the corrected candidate: those six-format results
remain explicitly historical, with exact source-equivalence proof. Final review,
publication approval and exact-current-base CI remain pending.

The [compact evidence index](terrain-local-input-evidence/README.md) records
fixture settings, source/product identities, exact source-receipt hashes, native
text, comparisons and remaining gates. No DEM, database, app, build product or
generated binding is included. #320 reuses integrity results without treating
them as timing evidence; #40 retains its own visual sanity and owner acceptance.
