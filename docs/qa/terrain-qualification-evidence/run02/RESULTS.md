# Final combined Release measurements — 2026-10-13

**The fixed Release measurements and focused native integration check are complete.** [PR #487](https://github.com/johnymontana/better-cartography/pull/487) records the required final current-base local CI and merge; [#40](https://github.com/johnymontana/better-cartography/issues/40) tracks owner acceptance of the bounded v1 handoff. Source `230f8b983acf14e320aa095b9d84c80b4a43849a`, tree `44fb5f9b711a1a96116e9ba27bfb94f1a97026f8`, incorporates accepted #490 and #488 on base `033e6cc2`. Swift and Rust are both Release, arm64, with `CANVAS_METRICS`. Artifact SHA-256 is `fd865bf2227e07f2a3a170d51ff0c9e0f1fc0abf662a8cac967bb6e245931fe8`. [Build/source/product provenance](provenance.json) keeps the first bindings attempt and its successful retry separate; no pre-PR or historical test count is reclassified as final #487 CI.

The M3 Max / 64 GiB host, unchanged fixed workloads, exact untouched starting-package copies and [four closed quiet windows](quiet-and-sequence.json) are recorded. All four commands and closures exited 0. Task-local Pillow 12.3.0 and system GDAL were checked before timing. No builds, GUI or competing renderer were observed in the reserved window; point snapshots do not prove continuous exclusivity, controlled temperature or an OS-cold cache. The original `501f439` measurements and all historical payloads remain unchanged. This is a separate final-artifact follow-up, not a causal speedup/regression comparison.

## Preview latency

All **88 attempts in eight complete valid cohorts** reached current Final shared-canvas GPU completion, including the same-queue one-pixel blit. Each cohort retains one process-cold 45° job and ten real accepted 46–55° edits; p50 is the middle-pair mean and nearest-rank p95 of ten warm samples is their maximum. No outlier was removed.

| Workload | Canvas | Cold s | Warm p50 s | Warm p95 s | Original ≤2 s | Owner <3 s |
|---|---:|---:|---:|---:|---|---|
| alps-mattertal-classic | 512×320 | 0.981068 | 0.896520 | 0.910031 | Reported | Not applicable |
| alps-mattertal-classic | 2048×1280 | 2.187301 | 2.126069 | 2.157774 | UNMET | Accepted |
| alps-mattertal-swiss-mask-tint | 512×320 | 1.334924 | 1.092774 | 1.101392 | Reported | Not applicable |
| alps-mattertal-swiss-mask-tint | 2048×1280 | 2.556809 | 2.318257 | 2.323526 | UNMET | Accepted |
| coast-somme-classic | 512×320 | 0.827914 | 0.761232 | 0.770191 | Reported | Not applicable |
| coast-somme-classic | 2048×1280 | 2.070585 | 1.992407 | 2.034106 | UNMET | Accepted |
| coast-somme-swiss-mask-tint | 512×320 | 1.215032 | 0.940704 | 0.943199 | Reported | Not applicable |
| coast-somme-swiss-mask-tint | 2048×1280 | 2.451216 | 2.171510 | 2.184494 | UNMET | Accepted |

All four 2048-pixel cohorts miss the original two-second reference, and the unchanged raw reducer remains `UNMET`. They all satisfy the owner’s October 13 decision: **“For the 2 second target here, anything under 3 seconds is acceptable.”** The accepted limit is strictly <3 s, applied only after full validity/completeness. [Analysis](preview-analysis.json) and [all 88 outcomes](preview-attempts.json) retain both dispositions and all stage/request/image/ledger records. GPU completion is not physical WindowServer presentation or UI-event latency; the native check remains separate.

## Ordinary immutable Final exports

All **44/44 jobs committed** at 100×100 mm, 300 dpi, 1181×1181 RGBA8. Each cohort retains the initial export and ten repeated jobs. No two-/three-second threshold applies to export latency.

| Workload | Warm p50 s | Warm p95 s | Committed |
|---|---:|---:|---:|
| alps-mattertal-classic | 3.198246 | 3.234859 | 11/11 |
| alps-mattertal-swiss-mask-tint | 3.982354 | 3.987082 | 11/11 |
| coast-somme-classic | 2.141163 | 2.171282 | 11/11 |
| coast-somme-swiss-mask-tint | 2.725356 | 2.756181 | 11/11 |

[Post-run verification](export-output-validation.json) checked **132 actual files: 44 PNGs plus 88 PGW/PRJ sidecars** against their recorded sizes/hashes, decoded every PNG with Pillow, and validated CRS through GDAL. Parsed world-file coefficients exactly match the declared square-page aspect fit; no new tolerance was introduced. All eleven encoded and decoded images within each workload are identical. This establishes file integrity/dimensions/georeferencing/content presence, not a fresh visual or numerical algorithm oracle. [All 44 records](export-attempts.json) retain actual backend counts, composition/encoder/publication spans and [phase medians](export-analysis.json). Nested spans overlap and must not be summed.

## Bounded working sets

The three fresh-process jobs use the same 30 m Swiss/mask/tint graph and 2048×1280 output covering each complete square source in an 8:5 extent. Every job committed without coarsening, refusal or blank substitution, under the ordinary **512 MiB ledger** and issue cap **min(2 GiB,RAM/4)=2 GiB**.

| Source | Process peak RSS MiB | Ledger high-water MiB | Prepared ledger MiB | CPU / Metal nodes | Settled ledger |
|---|---:|---:|---:|---:|---:|
| 512² | 145.391 | 144.874 | 67.245 | 144 / 16 | 472 B |
| 2048² | 251.984 | 190.689 | 67.245 | 2781 / 309 | 472 B |
| 4096² | 256.812 | 190.689 | 67.245 | 11349 / 1261 | 472 B |

Across 64× source area, peak RSS grows 1.766× and ledger 1.316×. The final 4× area increase grows RSS 1.916% while ledger differs by 12 bytes; prepared live storage spans 270 bytes across the full series. Numeric work rises and every existing Pillow/GDAL output check passes. All nine saved output hashes were rechecked after timing. These observations **support bounded working sets for this declared graph and three-size range**, rather than a universal/asymptotic allocation proof.

[All job/phase/output records](memory-attempts.json) preserve the raw `SERIES_RECORDED` / `PENDING_ENGINEERING_INTERPRETATION` status; [this engineering interpretation](memory-analysis.json) is additive. Process RSS, sampled phase RSS and application ledger are distinct. Transition samples remain overall but are excluded from named phase peaks; no baseline subtraction improves the result. Native/allocator retention after release, total GPU-driver residency, a 512 MiB total-RSS guarantee and untested 16 GiB hardware are not inferred. Original `501f439` Pillow failures plus their additive validation remain untouched.

## Selected cancellation follow-up

All three existing export trials canceled after the first actual encoded strip and returned through owned-run cleanup in **3.843333 / 3.382833 / 3.250542 ms**, below the unchanged 1 s bound. Each refused publication, preserved all three prior target files and model/history, restored the retained control’s 472 B lease baseline before a fresh retry, and committed that retry. [All trial receipts](export-cancel-attempts.json) and [analysis](export-cancel-analysis.json) are retained. The raw late `live_after_cancel=100824` field is evaluated after retry; it is distinct from the captured pre-retry 472 B timing/invariant and is not falsely reported as zero.

The bound includes cleanup/I/O after the first strip; it does not time cancellation inside context initialization, blocking native I/O or a native click. The original 18-case matrix, three import `NOT_EXERCISED` rows and separate independently sampled hash-phase supplement remain historical and unchanged.

## Final Release native integration

The [native acceptance receipt](native/acceptance.json) records an actual CUA check of the frozen app at the existing QA identity. The disposable Alps composed map displayed current Final terrain. Typing 46 into the focused fine-light altitude and pressing Command-S immediately saved exactly that parameter. One Undo and Save restored the complete original project. After normal quit and relaunch, the reopened map displayed current Final terrain and the restored 45° value.

Source assets remained byte-identical. The manifest changed only its normal modification timestamp; the serialized DuckDB bytes changed, but [the database comparison](native/database-comparison.json) verified identical schema, CRS, DDL, row IDs, attributes and geometry WKB. No native latency or quit exit code is inferred. The earlier full native audit, accepted labelled-contour visual checks, and owner's three-minute walkthrough remain separately scoped and need no repetition.

![Reopened final Release map](native/reopened-final.png)

## Qualification and handoff records

The declared measurements and native checks support the accepted preview limit, output integrity, bounded working sets and selected cancellation criteria. [The summary](summary.json) preserves the exact artifact and all recorded limits. Required full current-base local CI and the guarded merge are recorded in [PR #487](https://github.com/johnymontana/better-cartography/pull/487); final owner acceptance is recorded in [#40](https://github.com/johnymontana/better-cartography/issues/40). Neither is inferred from the measurements alone. Accepted analytical/Metal/full-tiled/DPI/shoreline/export/offline/authoring evidence remains linked in the parent report.
