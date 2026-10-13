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

The original source-only planning rechecked size, not content. Root subsequently
verified the full hash and metadata in
`/tmp/m2-320-final-native-01/input-preflight.json` after #476 merged. That receipt
is input preparation only, not cancellation evidence. Before execution, verify the hash and metadata against the retained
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


## Supplemental same-operation owned-return handshake

The Release cancellation example now also accepts `--execute import-observed
NEW_OUT SHA_PINNED_SPEC.json`. This is a separate supplementary attempt, **not** a
replacement for any of the unchanged six-case/three-trial rows. Its ordinary
`TerrainImportSnapshot::prepare` worker runs freely under the same 128 MiB import
allowance. It has no artificial worker delay, progress hook or production API.
The operator must allocate the input/copy/retry disk space before starting it.

Use the large verified local input above, band 1, detected source CRS, metres,
managed-copy ownership, source-extent EPSG:2056 at 1000 m and scale 25000, with the
normal default pipeline. Preserve the exact JSON SHA and source pre/post hashes.
The final-artifact source/CLI/helper hashes and quiet context must accompany this
supplement; sampling overhead is disclosed rather than subtracted.

The root-owned launcher must create one fresh attempt directory, retain
stdout/stderr, use a new child process group, and enforce the existing 120-second
whole-process and 4 MiB log bounds. Stop only this child's group on a watchdog;
retain the timeout as a failed attempt. Do not use unbounded shell `wait` or retry
until a phase is captured. Helper commands below are illustrative arguments for
that bounded launcher, not a new measurement execution:

1. Start `terrain_qualification_cancel --execute import-observed NEW_OUT SPEC`.
   Its `started.json` records actual PID/profile; `import-observation.json` records
   the exact spec SHA, named worker `qualification-import`, and command contents.
   These metadata do not prove acquisition has started.
2. Take one bounded `/usr/bin/sample PID 1 1 -file SAMPLE.txt` of that known child
   (bound sample itself to 5 seconds and its output to 4 MiB). Record command,
   monotonic start/end, exit, PID, raw bytes and SHA. Sampling must show this named
   worker inside `TerrainImportSnapshot::prepare` with source fingerprint/read or
   managed-copy work. A prepare frame alone or unrelated worker is insufficient.
   Hashing is acquisition work; it is not proof of blocking GDAL I/O.
3. After retaining the sample, atomically rename a temporary command file to
   `NEW_OUT/cancel-command.txt`. Its exact contents come from
   `import-observation.json["command_contents"]` (PID, newline, spec SHA, newline).
   The helper accepts at most 128 bytes, waits at most 30 seconds, and cancels on
   missing/invalid input as well. Main-thread command polling never gates the
   import worker. If the worker finishes before the command, retain that outcome.
4. The helper times `control.cancel()` through its own worker `join()` using one
   monotonic clock, before serializing evidence or performing the retry. It
   requires the closure itself to return Cancelled, no publication, exact prior
   model/history, zero owned import leases, and fresh retry/commit/Undo restoring
   the original project. Completed-but-refused preparation is NOT_EXERCISED.
   Timeout or malformed signal cannot produce a qualified bound. Retry errors
   remain in the receipt alongside the original cancellation outcome.
5. The helper always leaves the acquisition phase `EXTERNAL_STACK_REVIEW_REQUIRED`
   and overall NOT_EXERCISED unless an invariant/bound fails. A command is never
   accepted as proof of the sampled phase. In a separate combined receipt, root
   must link the raw sample and helper receipt hashes, exact PID/spec/artifact,
   observed stack frames and command ordering. Only an observed relevant phase
   **and** `owned_worker_return_bound_status: PASS` can support the supplementary
   one-second import bound. The bound includes cleanup and any blocking I/O;
   report misses without subtracting unknown intervals. Preserve every original
   import NOT_EXERCISED row and any missed supplementary observation.

This combined evidence uses the same shared import API as the native sheet but
measures the helper's owned worker return, not native sheet dismissal latency.
The separate native Cancel/close/retry checks above still establish UI behavior.
