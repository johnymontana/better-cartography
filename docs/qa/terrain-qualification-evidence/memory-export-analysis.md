# #320 memory and Final-export receipt analysis

**Read-only assessment: no actionable discrepancy.** The three-size series supports bounded working sets for its declared workload on the recorded 64-GiB M3 Max. All **44/44 Final export attempts and 132 PNG/PGW/PRJ files** have complete, consistent receipts. This is an engineering interpretation of existing measurements, not a rerun or final #320 acceptance.

Source is `501f43962bac9fad6746940e0a83cd4078d4608c`; both Rust and Swift are Release. The [machine-readable audit](memory-export-analysis.json) retains raw byte counts, per-phase ledgers, counters, process references and input hashes. It reproduces every RSS summary from raw samples, checks PID/phase attribution and Darwin `time -l` maxima, reconciles raw attempt rows with reports, and verifies small compressed output hashes, PNG headers and sidecar records. No image decoding, build, render, GUI operation or multi-GB product hashing occurred in this review.

## Original failure and additive output verification

The original [memory report](raw-archive.json) (original `/tmp/m2-320-final-qualification-01/memory/report.json`), SHA-256 `b6935be0b2a980162c9f94efe65200bc500d43fe02a1528bad4d20de8d09d8ca`, remains **UNMET and byte-identical**. Each of its three unmet lists contains exactly `artifact_check_failed:No module named 'PIL'`. All child processes had already exited 0, committed one Final job, and retained their measurements and files.

The [additive validation](raw-archive.json) (original `/tmp/m2-320-final-qualification-01/memory-output-validation.json`) records task-local Pillow 12.3.0 installed after timing. Its checker source SHA matches the frozen `memory_measure.py`; unchanged `check_job` returns no reasons for all three, and unchanged `check_output` reports PASS. Its PNG/PGW/PRJ hashes agree exactly with the original report inventories and current small files. Thus the postprocessing dependency failure is resolved by validation of the **same outputs**, without replacing the failed record, rerunning a job or moving its timing boundary. The engineering disposition here is additional evidence; it does not rewrite the original reducer's status.

## Increasing-source-extent result

| Source | Cells | Process peak RSS, MiB | Admission high-water, MiB | Sampled loaded / prepared / settled RSS, MiB | Executed CPU / Metal nodes |
|---|---:|---:|---:|---:|---:|
| 512² | 262,144 | 145.734 | 144.874 | 69.109 / 101.516 / 145.469 | 144 / 16 |
| 2048² | 4,194,304 | 253.781 | 190.689 | 69.047 / 103.375 / 252.891 | 2,781 / 309 |
| 4096² | 16,777,216 | 253.734 | 190.689 | 69.453 / 102.141 / 252.969 | 11,349 / 1,261 |

The source area grows **64×**, while process peak RSS grows **1.741×** and tracked high-water **1.316×**. More importantly, the final **4× area increase from 2048² to 4096²** leaves RSS approximately 253.8→253.7 MiB and tracked high-water approximately 190.7→190.7 MiB. CPU/Metal node executions rise 2,781/309→11,349/1,261 rather than becoming an empty or cached-only result. Every job completes five strips and 40 warps. Canonical CPU preparation is explicitly reported; nonzero Metal counters do not turn the mixed graph into an all-GPU claim.

All three use the same Swiss/mask/tint graph, 30-m source resolution, stored scale 100k and physical supports. Sources are synthetic tiled Float32 inputs (1/16/64 MiB uncompressed; 4/64/256 TIFF blocks). The fixed 2048×1280 page contains each complete square source with transparent side margins; output pitch changes 12/48/96 m. The additive checks confirm exact six-coefficient georeferencing, EPSG:2056, nonempty centre and declared transparent margins. No crop, source-grid coarsening, reduced support or refused-job substitute is present in the receipts. These settings define an extent/memory series, not a constant printed-scale or preview-latency comparison.

The ordinary application ledger is **512 MiB** for every phase/job, below the issue cap **min(2 GiB, physical RAM/4) = 2 GiB** on this 64-GiB machine. No special budget override appears. High-water never exceeds that ledger and neither aggregate nor warp counters saturate. Loaded tracked live bytes are 472; prepared live bytes are about 67.245 MiB and differ by only 270 bytes across the series. After each job/Engine leaves scope, live tracked bytes return to **472**, the retained timing control. This supports bounded admitted tile/cache resources and release of the job's reservations.

The cap is an **application admission policy**, not a total-RSS or GPU-driver hard limit. The run remains far below the cap and does not independently stress refusal at the cap. Source review and existing admission tests establish enforcement; these measurements substantiate successful bounded operation under the normal policy.

## Baseline and scope limits

All three RSS sample streams reproduce the reported per-phase maxima and helper PIDs. Each sample records phase before and after `ps`; a transition cannot be attributed to a baseline (none occurred during these particular sample reads). Sampling remains roughly 100 ms, so short peaks are missed; Darwin `time -l` supplies the separate whole-process maximum. Opening, prepared and settled holds permit baseline observation and are included in adapter elapsed, which **must not be used as export latency for this memory series**.

Loaded/prepared RSS is nearly flat, consistent with small metadata/preparation growth; it does not isolate metadata allocation. Settled RSS remains elevated despite releasing tracked resources, so this is **not proof of allocator/native-cache return to the OS or a repeated-process leak test**. The three single observations support this declared range, not an asymptotic proof or arbitrary DEM/graph-size guarantee. Compression, fixed output size and the selected graph remain part of the scope. OS page caches were not asserted cold. No 16-GiB machine, total GPU-driver residency, multitasking contention or cancellation result is inferred.

## Forty-four Final exports

The [original export report](raw-archive.json) (original `/tmp/m2-320-final-qualification-01/exports/report.json`) retains four cohorts, each indices 0–10 exactly once: one first-process attempt labelled `cold`, then ten `warm` attempts. That label is **not filesystem/page-cache cold**. Each cohort keeps one Engine but creates a fresh ordinary capture, control, immutable job and executor per attempt. Every attempt records nonzero numeric work, one capture/prepare/run/commit, five strips, 25 warps, no cancellation/diagnostic/error, and unsaturated counters. Every terminal row records 11 attempts and zero failures. All ten warm values reproduce the recorded median/nearest-rank p95/max; no outlier is omitted.

| Workload | Committed attempts | CPU / Metal / cached nodes per attempt | Process-cumulative ledger peak, MiB | Warm inclusive p50 / p95 / max, seconds |
|---|---:|---:|---:|---:|
| alps-mattertal-classic | 11 / 11 | 0 / 30 / 66 | 89.662 | 3.171558 / 3.187297 / 3.187297 |
| alps-mattertal-swiss-mask-tint | 11 / 11 | 135 / 15 / 330 | 132.616 | 3.955391 / 3.993160 / 3.993160 |
| coast-somme-classic | 11 / 11 | 0 / 50 / 78 | 91.539 | 2.114749 / 2.130834 / 2.130834 |
| coast-somme-swiss-mask-tint | 11 / 11 | 225 / 25 / 390 | 139.605 | 2.707705 / 2.720744 / 2.720744 |

All 44 recorded outputs have actual 1181×1181 RGBA8 PNG headers and retained matching world/CRS sidecars (100×100 mm, 300 DPI on the shared Final path). The 132 file sizes/hashes match recorded inventories; each cohort's eleven PNG hashes are identical. This is receipt/output identity, not a new pixel/golden/QGIS comparison. Existing accepted numerical/format evidence remains in [the reuse map](evidence-reuse.md).

These export intervals include capture, preparation, rendering, encoding and publication, but exclude receipt serialization after the job. They are **not native 2048-preview latency** and are not judged against its two-second target. Per-stage spans are retained; nested source/warp/run timings overlap and must not be summed as independent stages. The cumulative process ledger peaks are stable within each cohort and live bytes return to 472 after each job. Mixed Swiss graphs retain their explicit CPU warning/fallback-reason observations; Classic numeric nodes here execute on Metal.

The frozen artifact, helper SHA, workload preparation and exclusive-slot receipts match both reports. Actual host desktop/Codex activity and no observed competing build/render are disclosed by those receipts, not rewritten as an idle operating system. Supplemental import cancellation, final exact-current-base CI, native presentation/visual sanity and owner handoff remain separate gates.
