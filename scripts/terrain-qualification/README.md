# Terrain v1 qualification reporting (#320)

**Final combined Release measurements and native integration are complete.** [The run02 report](../../docs/qa/terrain-qualification-evidence/run02/RESULTS.md) records source `230f8b9`, both Release profiles and the full 88/44/3/3 matrix. Original measurements and failures remain separate. The owner’s strict <3 s preview limit is met. [PR #487](https://github.com/johnymontana/better-cartography/pull/487) records required final CI/merge, and [#40](https://github.com/johnymontana/better-cartography/issues/40) records owner handoff. Workloads and runner thresholds are unchanged.

## Current preview route

[PREVIEW.md](PREVIEW.md) defines the shared-canvas measurement route: the ordinary asynchronous Session/FFI canvas renders into an exact-size Metal texture, and the endpoint waits for completion on its rendering queue. It includes source/mask preparation, scheduling, numeric execution, display warp, scene assembly and GPU composition. It is neither an export nor a WindowServer presentation measurement.

Use the four unchanged maps at **512×320 and 2048×1280**, with one fresh-process cold attempt and ten same-process accepted altitude edits, **45 then 46…55°**. Every row must identify a new current Final image at the exact lattice and positive numeric execution. The original warm2048Final p95 reference is **≤2 seconds**, using a conservative inclusive clock with no overhead subtraction. Missing, failed or malformed attempts remain UNMET, not a smaller passing sample set. The owner explicitly accepted **strictly <3 seconds** on 2026-10-13; report that disposition separately while preserving the existing reducer's original 2 s result; hard memory/cancel/source/integrity gates have no such waiver.

A separate bounded native check on the same accepted app records actual visible presentation and interaction behavior at its recorded reachable backing geometry. It cannot stand in for the helper's exact512/2048 jobs, and the helper cannot claim native presentation. Existing final-artifact native checks may be reused only with their actual scope/provenance. The exact native check list is agreed before measurement, not enlarged after seeing results.

The earlier **unexecuted 88-attempt physical-window plan** is preserved byte-for-byte in [native-88-unrun-plan.md](workloads/history/native-88-unrun-plan.md) and [native-88-unrun-attempts.json](workloads/history/native-88-unrun-attempts.json). [preview-route-amendment.json](workloads/preview-route-amendment.json) records their hashes, the unchanged numerical inputs and the premeasurement boundary decision. No old attempt is relabelled as executed. The original `native-attempts.template.json` and `report.py` remain available for actual drawable logs; they still require genuine presentation evidence.

## Owner decision recorded after the original run

[The exact October 13 decision](../../docs/qa/terrain-qualification-evidence/owner-latency-disposition.json) accepts the original three misses under a strictly <3 s M2 preview p95 limit. The frozen runner/workload definitions and original raw reports are retained. A final-artifact rerun must report the original 2 s reference and accepted <3 s disposition separately, not relabel old raw statuses or subtract instrumentation. #490 changes context setup inside both measured paths; final Release reruns of the unchanged 88 preview / 44 export cohorts remain pending.

## Artifact, workload and execution prerequisites

The reporting Python environment needs **Pillow 12.3.0**, the version used for the observed `PIL.Image` output-validation dependency. Install/verify it before a future run; do not install anything during timing. The first memory run omitted Pillow and retained three `UNMET` reporting rows. Installing it afterward and rerunning only unchanged output checks validated the saved files; no measured job was repeated. [The additive receipt](../../docs/qa/terrain-qualification-evidence/memory.json) preserves that distinction.

Use the standard accepted bindings/app recipe with **both Rust and Swift Release**. Record exact source/tree/dirty state, commands/features/SDK/dependencies and executable/FFI/dylib/embedded-kernel hashes. The helper uses that same verified generated CartoEngine package; `Package.swift.in` deliberately leaves its accepted path explicit. `CANVAS_METRICS` alone does not prove Release, and historical Debug-Swift/Release-Rust QA is not Release timing. Native drawable receipts additionally use `CANVAS_METRICS` and a fresh staged QA-only `CartoTerrainQualificationLog` path. No global preference or renderer setting changes.

`workloads/manifest.json` and its four pipelines remain the predeclared definitions. They use checksum-pinned512² source windows from `testdata/terrain/sources.json`, licence attribution, fixed30m grids (Alps367×528 EPSG:2056; Somme518×537 EPSG:32631), and an8:5 display extent centered on and containing the entire processing grid. Transparent coverage outside the grid is retained. Exact512×320 and2048×1280 output lattices cover the same geography without changing stored physical parameters. The older unrun square amendment also remains in `workloads/history/`.

Each region has explicit HornLambertV1 Classic(315°,45°,z1) and Swiss100k bilateral15m/range30m + Perona–Malik60m/threshold0.8 + two MarkV1/ScaleBlend, selected synthetic rectangle-with-hole mask, fixed60m Gaussian feather, FlattenShade and varying RGBA Tint/Modulate0.7. The polygon is a workload shape, not surveyed lake data. Only its imported UUID is bound during setup. Warm edits affect the declared Classic or fine Mark altitude only; coarse Mark remains45°. These graphs have equivalent numeric Preview/Final schedules; this is a Final-quality preview cohort, not a claim about a separate editing-Preview latency target. Retouch, refresh, neural and deferred100M throughput gates are excluded.

Untimed setup uses ordinary shared import commands and the FFI viewport setter; it creates new packages, does not render, and preserves original fixtures. It records full graph/grid/scale/view/source/projection metadata, mask verification and file inventories. Build/runtime/setup assertions are recorded for the exact source `501f439` helper/artifact in the report; future executions still require their own receipts.

```sh
python3 scripts/terrain-qualification/prepare.py --execute \
  --inputs VERIFIED_LOCAL_WINDOW_DIRECTORY --cli ACCEPTED_CARTO --cli-sha256 RECORDED_HASH \
  --helper ACCEPTED_QUALIFICATION --helper-sha256 RECORDED_HASH \
  --artifact-receipt RELEASE_ARTIFACT_JSON --out NEW_FIXTURE_DIRECTORY
```

Run only in the authorized quiet slot. The quiet receipt must say `no_background_builds_or_renders: true` and record hardware/power/thermal/cache/interference context. Hardware and process inventories are retained. OS page-cache coldness is never inferred from a fresh process. Missing provenance or interference prevents qualification.

## Separate ordinary Final export measurements

`measure.py` calls `captureMapRasterExport → prepareCapturedMapExport → MapExportJob.run`. Each of the four maps runs one initial and ten repeated Final exports in one process/Engine:100×100mm/300DPI PNG1181², transparent, with world/PRJ sidecars. Ordinary aspect-fit extends the8:5 saved view vertically for this square page; export geography is distinct from the preview cohort. Each job uses the normal fresh export executor; only process/native library/filesystem state is warm, not a cross-export numeric cache. No preview throughput claim follows and there is no export2-second target.

```sh
python3 scripts/terrain-qualification/measure.py --execute \
  --preparation FIXTURE_DIRECTORY/preparation.json \
  --helper ACCEPTED_QUALIFICATION --helper-sha256 RECORDED_HASH \
  --artifact-receipt RELEASE_ARTIFACT_JSON --quiet-receipt OPERATOR_QUIET_JSON \
  --out NEW_EXPORT_MEASUREMENT_DIRECTORY
```

The shared bounded process runner retains every failure, child PID, stdout/stderr, receipt and RSS log. macOS `time -l` records absolute process high-water; sampled `ps` RSS is a lower bound and records phase transitions honestly. Neither is GPU-driver residency. The process runner never builds, downloads, launches the GUI or clears caches. Hard memory/integrity/cancel qualification remains separate from a successful measurement receipt.

## Export span meanings and pending gates

Call `MapExportControl.enable_timings()` before capture (native: `enableTimings`); read its bounded report afterward with `timings()` / `timingReportJson()`, including after a preparation/run failure. CLI `carto export ... --timings` emits one `terrain-export-timings {JSON}` stderr row for the shared path; terrain-free legacy export is explicitly refused with this flag. Default exports leave measurement disabled. Metadata is one fixed leased accumulator, not per-pixel/strip history. Reusing a control accumulates attempts; the runner uses one new control per job. No schema/project/history is changed.

- `capture_ns`, `prepare_ns`, `snapshot_finish_ns`, `run_ns` are API wall spans. Time waiting between calls is absent; helper `elapsed_seconds` includes its full capture/prepare/finish/run sequence. Opening the package is separately reported.
- `terrain_prepare_ns` and `scene_build_ns` are nested in preparation. `worker_open_ns`, `terrain_render_ns`, CPU `composition_ns`, encoder and publication spans are nested in run. Warp read/processing-warp, node CPU/GPU/upload/readback aggregates cover **completed** terrain windows; a failed window's inclusive terrain/run span is retained without fabricating unavailable sub-timings.
- PNG/TIFF encoder setup/strip writes and finish/flush use separate spans. JPEG's existing pull writer combines render and encode, and SVG's stream combines terrain pulls, vector/image encoding and spool I/O; those fields are explicitly `*_stream_inclusive_ns`, not a falsely disjoint encoder measurement. No subtraction guesses CPU work. `sidecars_ns` and `publication_ns` include their file operations; publication includes synchronization, lock wait and rename/rollback.
- Fixed counters retain successful/failed attempts, node/backend counts, deduplicated fallback-reason observations per completed warp (not fallback-node counts), completed warps/strips and overflow. Shared ledger limit/live/high-water is separate from process RSS. The ledger high-water is cumulative for that process ledger and is not reset to disguise earlier allocations. Timing records never grant a new independent2GiB budget.

Runner source alone does **not** establish increasing-source-extent bounded working sets, compute cessation ≤1 s versus in-flight blocking I/O, or final artifact resilience. The linked report supplies the executed bounded evidence and accepted #476 source-equivalence map; it keeps native audit and every unqualified route explicit. Hardware claims are limited to the machine actually tested; if a 16-GB machine is unavailable, #320 explicitly permits reporting that coverage as untested. The actual cartographer walkthrough belongs to #36/#40 and remains a separate dependency, not a new measurement gate added here. Preparation does not add the deferred 100M throughput/#478 gate or itself change the original 2 s reference. The explicit dated owner decision accepts <3 s for M2 preview p95; other gates are unchanged. The final #320 matrix must map the current issue’s criteria to PASS, honest UNMET, or only its explicitly permitted owner performance disposition; desired finer timing metrics must be labelled optional.

For native RSS, `sample_process.py --execute --pid ACTUAL_QA_PID --phase-file OPERATOR_PHASE --stop-file FRESH_SENTINEL --out NEW_JSONL` samples an already running app without launch/activation/signals; PID-incarnation changes stop recording. Mark idle, loaded,512/2048 and settled phases. Phase markers are read before and after `ps`; transitions retain their RSS in the raw record and overall peak without being assigned to a named baseline. This is bounded sampled RSS only; final qualification still needs the OS-native process high-water receipt, not a claim that100ms polling caught every peak. The export runner's `time -l` value applies only to its own export-helper process.

Instrumentation overhead is explicit: existing NodeTiming values are aggregated into fixed WarpTimings even when native receipt logging is disabled. Export phase entry still checks the optional accumulator behind a short mutex; disabled spans do not read a clock or lock on exit. Enabled timing includes bounded aggregation/clock overhead on the normal path. No zero-overhead or separate faster benchmark-path claim is made.
