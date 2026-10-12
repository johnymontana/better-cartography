# Bounded cancellation receipts (#320)

**Source only; uncompiled/unrun.** The example uses the existing scheduler, real CPU/Metal executors, immutable map export and Session import preparation. It adds no production behavior, timing hook, alternate sampler, native UI or dependency. It is automatically an ordinary Cargo example in carto-session; the library is unchanged. The Python wrapper records exactly three trials of each of six cases, including every failed or unexercised attempt. No retry-until-green or mean/p95 can hide a >1-second result.

The case definition is `cancellation-cases.json`. It does not change the four real-map/native latency manifest. The procedural 2048² exact plane and compiled Gaussian60m→Classic→Color CPU graph are bounded cancellation fixtures. Work is in ordinary256² windows, cache0, at most64 actual windows, with the normal process terrain ledger. Metal uses modern Classic→Color, RequireMetal, and the already-public post-submit cancellation hook. Missing Metal is NOT_EXERCISED. Neither fixture replaces independent numerical or real-map acceptance.

| Case | Start/completion evidence | Receipt limit |
|---|---|---|
| queued | Sole worker blocked in a bounded tool-owned task; target really queued, then cancelled and released. Target execution counter remains0 and no publication. | Cancellation-to-terminal includes releasing/completing the blocker. This is a publication/scheduling barrier, not running compute. |
| delivered | Actual result received before exact-channel invalidation; `publish` must refuse without callback. | No pending compute existed. Measures invalidation-to-refusal, not arithmetic cessation. |
| cpu | First real numeric window completed, job still has work; cancel the same handle, await its terminal result after worker closure returns. Counts actual Cpu nodes/completed windows and records the closure’s terminal outcome before the scheduler can replace/discard it. Requires closure-observed Cancelled with fewer than64 completed windows; a completed-but-refused result is NOT_EXERCISED. | Includes thread scheduling and cleanup, no I/O. Does not claim interruption at an individual arithmetic instruction. If all64 windows already completed, NOT_EXERCISED. |
| metal | Fresh control, actual available device, RequireMetal; only the existing `command.commit()` hook can set its cancellation bit. `waitUntilCompleted` precedes Cancelled return. | Entire execute-call elapsed is a conservative upper bound including pre-cancel work. No guessed cancel instant; >1s is FAIL pending a narrower authorized measurement, not excused. No native-click/preemption claim. |
| export | Actual prepared composed terrain package; cancel at callback after the first encoded strip and before the last. Await `run` return. | Includes cleanup/in-flight I/O; no subtraction. Requires numeric work, one encoded strip, Uncommitted/Cancelled, unchanged old PNG/PGW/PRJ, no staging survivors, unchanged model/history, released job leases and successful fresh-control retry. Does not claim cancellation from inside an encoder/native read. |
| import | Owned worker signals entry immediately before public `prepare`; cancel and join that worker; attempt commit if it produced a value, then retry with a new control and Undo. | No public native-acquisition progress seam exists. Return bound/refusal/model/lease/retry evidence is recorded separately, but the case remains **NOT_EXERCISED** for running native import even if those checks pass. Entry is not proof that I/O started. Uses current native import's own128MiB ledger, not a false aggregate-budget claim. |

Durations use one process's `Instant`; critical cancellation intervals contain no receipt serialization/file writes. Worker-result receipt timestamps are measured before subsequent hashing/retry. Scheduler metadata can remain live until scheduler/worker teardown; those rows explicitly report live bytes without claiming zero or RSS. The Metal/export/import cases check their relevant live leases after result/owner drop. OS/process memory qualification is a separate runner. Native responsive editing, close, Cancel UI and retry remain root's final-artifact matrix.

Each child creates a fresh result directory. Setup/admission errors become FAIL rows, not nonexistent successful attempts. Python retains missing/malformed receipts, Debug artifacts, wrong identities, nonzero exits and watchdogs. A120-second safety limit and4MiB log limit bound each helper process (polling can overshoot the log limit; the final size check also fails a fast oversized exit); the1-second cancellation gate is unchanged. Timeout terminates only the wrapper's newly-created process group. Timed-out temporary native resources may survive for inspection; the receipt never claims cleanup in that case. Native app processes are never launched, signalled or inspected by this tool.

## Build/run only after root releases execution

From the exact accepted source/worktree after ordinary feature-union checks and verified immutable cache preparation:

```sh
cd engine
CARGO_BUILD_JOBS=2 cargo build --release -p carto-session --example terrain_qualification_cancel
cd ..
python3 scripts/terrain-qualification/cancel.py --execute \
  --helper "$M2_320_CANCEL_HELPER" --helper-sha256 "$M2_320_CANCEL_HELPER_SHA" \
  --preparation "$M2_320_SETUP/preparation.json" \
  --artifact-receipt "$M2_320_CANCEL_ARTIFACT" --quiet-receipt "$M2_320_QUIET" \
  --out "$M2_320_CANCEL_RUN"
```

The helper is `engine/target/release/examples/terrain_qualification_cancel`. Record its SHA, Rust Release profile, linked native/kernel provenance and exact head/tree. The existing four-map preparation supplies the unchanged composed Alps export package and the pinned original Classic import spec/source. All output paths must be new. The wrapper rechecks source inventories and frozen import graph/grid/settings; it never saves source packages. The final report is intentionally partial and normally includes three NOT_EXERCISED import phase rows. No whole-#320 PASS is emitted.

The separate [native import-cancel recipe](NATIVE-IMPORT-CANCEL.md) reuses the
existing local large-TIFF fixture and distinguishes UI cancellation, observed
acquisition and owned worker return. Its earlier native receipt does not establish
final-artifact latency; the final run remains pending.

Pure classification tests in `test_cancel.py` passed as part of the 25-test Python
suite recorded at preparation checkpoint `b15a5f34`. The Rust example itself
remains uncompiled/unrun and is opt-in, never executed by `cargo test`.
Independent source review checked the conservative bounds and invariants; actual
phases may still fail to be exercised. Retain that result and identify the missing
evidence rather than inferring execution from the source review.
