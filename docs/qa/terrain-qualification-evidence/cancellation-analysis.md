# #320 cancellation evidence review

The receipts are internally consistent and provide valid cancellation evidence for the exercised shared paths. The original fixed matrix remains **15 PASS and 3 import NOT_EXERCISED**. A separate, sampled import run proves entry into source-acquisition hashing and an owned-worker return within **0.710 ms** after cancellation. This does not establish native UI latency or interruption inside GDAL blocking I/O.

The reviewed artifact is clean source `501f43962bac9fad6746940e0a83cd4078d4608c`, tree `c768a3891f42798409c0071602f4a68857f22bc1`, with frozen artifact receipt SHA256 `54a5ae15904a0586e681a4534b203ecd298763d4eeb8d1ab2e0a29b9a76844b5`. The cancellation helper matches its recorded SHA256 `e3a048e8e5353f80124d7b69177f9cb492b2a896494a9a347beff0aacf8f80f0`; its Mach-O UUID also matches the sampled binary.

| Original case | Trials | Largest recorded conservative bound | What it proves |
|---|---:|---:|---|
| Queued | 3 PASS | 0.029875 ms | Target never executes; owned terminal cancellation and publication refusal. |
| Delivered | 3 PASS | 0.001834 ms | Already-completed delivery is refused after channel invalidation; not active computation cessation. |
| CPU | 3 PASS | 0.010917 ms | Actual three-node numeric work completed one window; closure observes cancellation, no additional completed window, owned return and publication refusal. |
| Metal | 3 PASS | 4.855583 ms | Existing hook fires after actual command commit; whole execute call includes pre-cancel work and GPU completion wait. |
| Export | 3 PASS | 3.487541 ms | Cancellation after the first encoded strip returns Uncommitted, preserves three previous files and model/history, and permits a fresh committed retry. |
| Ordinary import | 3 NOT_EXERCISED | 5.545083 ms | Entry/return barrier, zero remaining owned leases and retry/Undo hold; actual acquisition entry is not observed by these rows. |

All bounds are below the declared 1,000 ms gate for their stated scope. Every expected case/trial is present; raw result files match the report hashes and contents. There are no failed exits, watchdog terminations or discarded attempts. The original report was not changed.

## Supplemental import correlation

PID **29812**, worker `qualification-import`, is present in the retained sample at lines45–57. Its stack is `TerrainImportSnapshot::prepare → prepare_elevation_sources → acquire/acquire_detailed/acquire_one → SHA256::compress256`. This is real source acquisition in the freely running ordinary import path, not merely an entry flag or a worker paused by a test gate.

The result, early cancellation-return receipt, observation metadata, controller argv and exact command all agree on PID29812 and spec SHA256 `28c31b31eb7e2cdf6a5c935b8d7aa0977e563aea18af543464a49690019f11ae`. The spec requests ManagedCopy of the pinned large local TIFF, EPSG2056, 1,000 m SourceExtent grid and scale25,000. The controller ended the sample at monotonic224528.049667333 and atomically renamed the exact PID/spec command before recording224528.050003208. The helper had not completed before cancellation and its own closure returned Cancelled.

The timer begins immediately before `control.cancel()` and ends after the worker join. Its **710,000 ns** bound includes cleanup and any intervening I/O, with no subtraction. Publication is refused, model/history are unchanged, owned live bytes are zero, and fresh retry/commit/Undo restores the exact project. The partial receipt agrees with the final result and remains preserved.

The combined conclusion is **PASS for the sampled source-acquisition hash phase**, as one additional run. The original helper's NOT_EXERCISED and controller's review-pending statuses remain untouched in their raw files; the external review supplies the missing stack correlation. Sampling perturbs execution, and this bound excludes sampling/command-polling time. It is neither UI-click latency nor evidence of interruption during a blocked GDAL read or managed-copy write. Root's native Cancel/close/retry and full source post-hash receipts remain separate.

[Combined receipt](cancellation-combined-receipt.json) contains exact input hashes, all18 original bounds and source references. Its SHA256 is `e454199f7fe2504e7af85cd921414ac37b892b939dc4be83f5f8b00c7bdfe474`. The audit read existing evidence and helper metadata only; it performed no build, render, GUI action or full-fixture hash.
