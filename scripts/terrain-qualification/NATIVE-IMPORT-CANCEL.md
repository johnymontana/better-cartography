# Native import cancellation — final-artifact recipe (#320)

This is a preparation recipe, not an executed result. Use the accepted final
Release artifact after #476 and the qualification build, in the root-owned native
slot. It supplements [the bounded cancellation runner](CANCELLATION.md); it does
not change its trials, one-second gate or `NOT_EXERCISED` classification.

## Reusable input and earlier evidence

An existing disposable local source is available; no download or new large DEM is
needed. The retained #311 receipt `/tmp/m2-311-native/fixtures.json` records:

| Input | Recorded value |
|---|---|
| Path | `/tmp/m2-311-native/large-dem.tif` |
| Bytes | 1,040,481,654 |
| SHA-256 | `54b6e2473c3d760da4c6f66f5ded7a726e6360e74e290436ca3dcdaa84ffac08` |
| Native metadata | One Float32 band, EPSG:2056, no nodata, 16000 × 16000 |
| Transform | `[2600000, 30, 0, 1120000, 0, -30]` |

The size was rechecked during source planning; the entire 1 GB content was **not**
rehashed. Before execution, verify the hash and metadata against the retained
receipt, then use a fresh task-owned copy (APFS clone is fine). Keep the historical
input/package untouched. This is a long local-file acquisition fixture with a
coarse 480 × 480 processing grid, not a 256M-cell compute, memory or throughput
qualification. Allow space for the source clone and up to one managed copy during
retry; do not rely on clone blocks remaining shared after writing.

`/tmp/m2-311-native/native-checks-2.json` already records Prepare followed by
Escape/close with no late layer/error, and successful retry/Add/Save of this
source on old head `022df861`. Its 1.035-second computer-use batch included Escape
and Cmd-W and was explicitly not a controlled timing. It proves an older native
workflow, not final-artifact cancellation latency or actual acquisition entry.
The normal `MetadataRequestTests` separately cover delayed success/failure,
document close, callback release and no late layer/Undo using deterministic gates.
Those tests are not native TIFF acquisition.

## Exact native steps

1. Record the final app/source/kernel/profiles receipt, actual app PID, hardware,
   OS, free disk and quiet state. Make a fresh saved empty map in a new result
   directory; preserve its project/manifest/assets inventory and visible Undo
   state. Do not reuse a human or integrity-test document.
2. Open **File → Import Terrain**. Choose the verified disposable `large-dem.tif`,
   Local file, band **1**, detected source CRS, **Metres**, **Copy elevation into
   map** enabled, Processing CRS **EPSG:2056**, Cell size **1000**, Map scale
   **25000**. Name it `Import cancellation retry`. Record the actual values.
3. Click **Prepare**. Capture the visible `Preparing elevation…` state before
   **Cancel**. If it already says Ready, record `NOT_EXERCISED` for an active
   preparation; retain that attempt. Do not count a completed preparation as an
   active cancellation or silently replace the attempt.
4. Click **Cancel** while preparation is pending. Record monotonic input/return
   timestamps if available, sheet disappearance, document responsiveness and
   visible layer/Undo state. Keep the document open through the known worker's
   completion if that completion is observable. Check that no late layer, error,
   Undo entry or package asset appears; save and compare the durable project and
   asset inventory. Manifest save timestamps may change and must be reported.
5. Reopen the sheet with the same values, **Prepare**, wait for Ready (expected
   **480 × 480 at 1000 m**), then **Add** exactly once. Verify one layer/one Undo
   entry and managed source hash. Undo once, save, and verify the prior project
   content and no retained added asset in the saved package. A canceled control
   must not poison this fresh retry.
6. For the separate close barrier, use another fresh map and start the same
   preparation, then cancel/dismiss and close its document before late completion.
   A surviving control document must remain usable; no late layer/error may move
   to it. Record the actual phase, without claiming active native I/O if unknown.

## Minimum receipt and phase limits

Retain app/provenance hashes, source pre/post hash and bytes, exact import options,
before/after package inventories, attempt index/outcome, screen/AX observations,
timestamps and their uncertainty, retry/Undo result, close result, errors, and
all unexercised/failed attempts. Name each observation's endpoint separately:

- `Preparing elevation…` means the task was dispatched; it is **not** proof that
  a native read or managed copy began. For actual work-phase evidence, retain a
  contemporaneous bounded sample of the known QA process showing that import's
  `TerrainImportSnapshot::prepare` beneath source fingerprint/read or managed
  copy code. A stack in hashing proves that phase, not blocking GDAL I/O. Sampling
  affects the run and must be disclosed; it is not the quiet latency cohort.
- Sheet dismissal and `isLoading = false` are UI cancellation endpoints.
  `MetadataRequest.cancel()` intentionally retires callbacks without joining its
  detached native worker. Dismissal, idle CPU, or an absent stack in a later sample
  cannot establish an owned worker-return timestamp or cleanup deadline.
- The existing public cancellation helper records a conservative joined-worker
  return bound, refusal, released leases and fresh retry, but cannot observe entry
  into acquisition. Keep its three import rows `NOT_EXERCISED` for that phase.
  Pair these receipts without pretending they time the same native operation.
  If actual import cessation/return cannot be observed in the final app, report
  that exact remaining bound as unmeasured; do not infer a one-second pass from
  the UI, add sleeps to manufacture a phase, or subtract in-flight I/O.

The source boundaries are `TerrainImportSheet.prepare` / `invalidate`,
`MetadataRequest.start` / `cancel`, the FFI `begin_terrain_import` and
`TerrainImportSnapshot::prepare`. Local fingerprints check cancellation between
64 KiB reads; managed persistence uses the same operation control. This explains
what to observe but supplies no new execution evidence. No instrumentation,
production cancellation API, fixture generation, render or threshold change is
introduced by this recipe.
