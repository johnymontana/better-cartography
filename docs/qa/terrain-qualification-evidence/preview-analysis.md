# Independent preview-receipt audit — #320

**All 88 declared attempts completed and satisfy recorded current-Final/GPU-completion admission; the latency result remains UNMET.** Three of four 2048 cohorts miss the unchanged two-second warm-p95 target. No missing/duplicate/failed attempt was dropped.

Source `501f43962bac9fad6746940e0a83cd4078d4608c`, tree `c768a3891f42798409c0071602f4a68857f22bc1`, accepted base `27c11e7cea2f54e5bd316fcd413a92514e8cc9e1`; Swift/Rust Release. Eight fresh helper processes, one cold state at 45° followed by ten accepted warm edits at 46°…55° each. Independent recomputation uses max(full elapsed, request-age upper bound); warm p50 is the middle-pair mean and ten-sample p95 is the maximum.

| Cohort | Cold s | Warm p50 s | Warm p95 s | 2048 target |
|---|---:|---:|---:|---|
| alps-mattertal-classic-512 | 0.948353 | 0.882494 | 0.912242 | NOT_APPLICABLE_512 |
| alps-mattertal-classic-2048 | 2.152955 | 2.089966 | 2.100198 | UNMET |
| alps-mattertal-swiss-mask-tint-512 | 1.345593 | 1.088941 | 1.099338 | NOT_APPLICABLE_512 |
| alps-mattertal-swiss-mask-tint-2048 | 2.527772 | 2.296233 | 2.313709 | UNMET |
| coast-somme-classic-512 | 0.816675 | 0.760634 | 0.775679 | NOT_APPLICABLE_512 |
| coast-somme-classic-2048 | 2.021045 | 1.962244 | 1.967518 | PASS |
| coast-somme-swiss-mask-tint-512 | 1.218280 | 0.937003 | 0.948629 | NOT_APPLICABLE_512 |
| coast-somme-swiss-mask-tint-2048 | 2.430266 | 2.141798 | 2.158148 | UNMET |

The misses are Alps Classic +0.100198 s (+5.01%), Alps Swiss/mask/tint +0.313709 s (+15.69%), and Somme Swiss/mask/tint +0.158148 s (+7.91%). All 30 warm samples in those three cohorts exceed 2 s; Somme Classic’s ten remain within target. These results require the explicit owner performance disposition allowed by #320 or further approved work; this audit grants no disposition. No latency gate is assigned to the 512 cohorts.

## Admission and preservation

- Exactly 8 cold + 80 warm outcomes; indices 0…10 and altitudes 45…55 occur once per cohort. All processes exited 0, with 11 finished / 0 failures and no timeout/log-bound issue.
- Every row has a fresh request and immutable image identity **within its process**, matching current origin, Ready/Final, exact 512×320 or 2048×1280 image and target dimensions, nonstale scene, actual Metal completion and readback marker. Identities may restart in another process. All 88 show positive numeric Metal execution; Classic also has 0 CPU nodes. Composed cold/warm work includes explicit canonical CPU preparation, so this is not an all-GPU algorithm claim. A one-pixel marker is completion evidence, not visual correctness.
- Independently compared all eight before/after project pairs: each before equals preparation; only the declared altitude 45°→55° changes after. Source/grid/view/mask/style/asset-reference fields remain exact. The runner’s full before/after package-inventory checks all passed. No new package/source hashing was performed during root’s export timing window; byte preservation is a reviewed recorded-run proof. All 24 small raw attempts/model JSON files match recorded hashes and their embedded report data.
- All 88 ledgers use the ordinary 512-MiB limit, below the issue cap of 2 GiB on 64 GiB RAM. Maximum recorded ledger high-water is 337.150 MiB. Helper absolute peak RSS ranges 137.469–362.578 MiB. These are distinct accounting systems, not additive or directly comparable; this does not replace increasing-extent memory qualification.

## Stage evidence and likely concentration of cost

Warm median milliseconds, 2048 cohorts only. Source/native read+processing warp and node spans are nested inside total warp/worker time; do not sum the columns.

| Cohort | Prepare | Worker | Warp inclusive | Source nested | Node wall | GPU nodes | Queue | Canvas submit total |
|---|---:|---:|---:|---:|---:|---:|---:|---:|
| alps-mattertal-classic-2048 | 77.751 | 2084.448 | 2004.337 | 642.797 | 22.794 | 1.518 | 0.011 | 2.322 |
| alps-mattertal-swiss-mask-tint-2048 | 76.008 | 2290.827 | 2214.201 | 818.376 | 51.765 | 0.833 | 0.011 | 2.719 |
| coast-somme-classic-2048 | 79.551 | 1957.192 | 1875.656 | 477.786 | 34.069 | 2.498 | 0.011 | 2.284 |
| coast-somme-swiss-mask-tint-2048 | 77.800 | 2136.673 | 2057.685 | 622.464 | 71.965 | 1.254 | 0.011 | 2.410 |

Recorded worker/warp spans dominate the inclusive latency. Comparing each map’s 512 and 2048 runs, source time and numeric node time stay similar while warp/worker time grows by roughly 1.2 s. This is consistent with output-grid warp/sampling/composition overhead being the main size-dependent cost, not GPU node arithmetic or queue delay. It is an inference from nested aggregates, not a causal profile or permission to subtract costs. Warm upload/readback are small; the compact JSON preserves their medians and all other stage fields.

## Hardware/context and publication limits

Named machine: Apple M3 Max, 16 CPU / 40 GPU cores, 64 GiB, Mac15,8, macOS 27.0.1 build 26A434. AC power/charged; no thermal or performance warning level was recorded. That is not a measured temperature or guaranteed thermal grade. 16-GB hardware is untested. Root’s quiet receipt reports no competing builds/renders/GUI; ordinary desktop and Codex activity remained, and instrumentation/background effects are not subtracted.

The endpoint is GPU-complete shared-canvas texture, not physical presentation, UI-event latency or a screenshot. Fresh-process cold does not imply cold OS page cache. Actual native presentation, cancellation, increasing-extent memory, final CI and #40 visual/owner gates remain separate. Raw system metadata remains local: this summary excludes serials/UUIDs, PIDs, unrelated process inventories and private paths.

The sanitized [compact audit](preview-analysis.json) includes exact report/artifact hashes, all cohort statistics and retained limits. This audit only read receipts/source and wrote these analysis files; it performed no build, rendering, GUI action, issue mutation or threshold change.
