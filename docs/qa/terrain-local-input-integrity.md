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

Restore the exact recorded file/resource to its recorded location, then verify and
recompute. To use different bytes or a different installed transform, import a new
terrain layer. Verification never silently repairs, refreshes or replaces inputs.
The CLI uses the same completion proof:

```sh
/path/to/accepted/carto terrain project /path/to/copied-map.bcarto show LAYER_ID --verify
```

It prints durable inspection and verification records, exits unsuccessfully for
invalid inputs, and does not save the package. The existing PNG, TIFF and SVG
exports reopen their immutable input snapshots; a successful inspector check is
not a waiver of export-time checks.

## Automated gate (source authored; execution pending)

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
  missing-resource attribution before native CRS parsing, then exact restoration;
  no globally installed resource is removed or changed.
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

**Pending:** no OS network-denied native proof is claimed by this source change.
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
   It is currently unexecuted; its existence is not a network-denial pass.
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
   asset and Undo/dirty-state equality. Restore the identical bytes, verify and
   recompute. Check the globally installed database hash stayed unchanged.
   Restarting with the database missing may cause an earlier startup failure and
   is not a substitute for the live ready-to-failed test. A shell environment or
   unit-test result alone does not prove that the native process used the private
   lookup. Actual OS-level network denial remains the separate gate above.
8. Save/reopen the healthy copy after restoration. Freeze the final settings/input
   inventories, screenshots, command receipts and denial evidence. Link #320
   performance and #40 basic workflow separately; no performance or human-gate
   result follows from this integrity run.
