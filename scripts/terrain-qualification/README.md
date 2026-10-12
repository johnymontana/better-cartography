# Terrain v1 qualification reporting (#320)

**Source preparation only. No qualification has been run.** Final acceptance requires #36/#476 and all retained #320 gates. This slice records the existing native pipeline; it does not add a renderer, change processing resolution/support, or establish measured memory/cancellation/export performance.

## Build and run later, under an exclusive slot

Use the standard accepted bindings/app recipe, with **both Rust and Swift Release** and Swift `CANVAS_METRICS`. Record exact commands, profiles, source tree, binary/dylib/kernel hashes. `CANVAS_METRICS` alone does not prove Release. Do not use historical Debug-Swift/Release-Rust QA evidence as Release timing. Set only the staged QA bundle's `CartoTerrainQualificationLog` Info.plist string to a fresh absolute JSONL path; this is not a global environment/preference. Launch and interact through the authorized native QA route.

Freeze four maps: pinned Alps Mattertal and non-Alpine Somme, each modern ClassicV1 and composed Swiss/generalization + selected mask/feather + varying tint/Modulate. Record source/license/managed hashes, exact graph/algorithm IDs, map scale, processing/display CRS, grid origin/resolution/dimensions, quality, literal extent, mask fingerprint, overlay, app, OS/chip/GPU/RAM/power/thermal and visible window/backing scale. Reuse accepted fixture/source contracts; don't silently use LegacyHorn CLI defaults.

Run each at recorded512/2048 backing-pixel lattices. Record the other dimension/aspect; the reporter checks **image** dimensions too, so a scaled smaller retained image cannot count. One resource-cold attempt and at least ten same-process warm **new** originating requests per row. Freeze view/parameter alternation beforehand; retaining the identical image does not count as recomputation. Keep filesystem warming distinct from resource-cold. Record attempted transitions even if no drawable or request appears. No concurrent build/render/benchmark, no outlier removal.

The canvas collector records Final request-to-presentation at both declared preview sizes; the shared export collector records composition and Final encoding/close/publication spans. These source-only collectors still need execution. The current issue does not impose a separate Preview-quality latency cohort, keystroke-to-first-frame clock or complete background-scene timing gate. Those would be optional diagnostic refinements, not additional acceptance blockers. Report the measured span boundaries honestly; the literal memory, cancellation, resilience, offline and exact-artifact gates below still require their stated evidence.

## What the record means

- ImagePixels carries the originating channel/generation, request monotonic Instant and queue/prepare/worker durations. It is immutable and not persisted. Clones and reused/revalidated images keep the old origin.
- An opt-in FFI call draws through the same Session/scene/native renderer and returns a bounded report of the **actual submitted list**. It never associates the current generation with older pixels by inference. Status updates after the call cannot rewrite the frozen report.
- Swift registers the actual drawable callback before commit. No callback, presentedTime0, stale/non-Final image, changed request, occlusion, reporter overflow or missing attempted sample is unqualified. Submitted and rejected records remain in the raw log.
- Rust request age is sampled inside the FFI call. Swift records `before/after` on the CA clock and the actual drawable's `presentedTime`. Lower latency is age + presented−after; upper is age + presented−before. The full uncertainty interval is retained. Use the conservative upper bound, never midpoint or a silently subtracted overhead.
- Request clock starts at the terrain controller's submitted compute request, not a user's keystroke. The scene query span is caller cache/query time, not background scene build. Renderer-submit time is CPU wall time, not GPU completion. Node CPU time is elapsed wall time. Source combines native read and processing-grid warp. Display warp contains nested node/transfer spans; do not add them into a disjoint total.
- Recorder caps:1024 frames per renderer,64 pending callbacks,16MiB global log (+bounded terminal allowance),256 terrain entries per frame. It stops with an explicit terminal record on caps. Ten-second missing-presentation receipts are failures, not a latency waiver. Each log belongs to one quiet cohort session; record all stopped/failed receipts.
- Handler registration precedes command-buffer commit; submitted-row JSON/disk I/O follows commit. Appending telemetry is still synchronous diagnostic I/O and can perturb later frames/callback delivery; bracket/presentation timestamps keep that limit explicit. Do not claim zero instrumentation perturbation or use an uninstrumented faster special path for the report.

## Offline report

After runtime, create a cohort manifest from the frozen run plan and append-only event/request mapping. Example shape (not measured data):

```json
{"cohorts":[{"name":"Alps Classic Final 2048","renderer_id":"from log","width":2048,"height":1280,"samples":[{"kind":"cold","origin_request_id":"from the recorded attempt"}]}]}
```

Before each actual edit, mark its slot `"attempted": true`. Add every warm attempt,
including IDs with no successful presentation. If no request appears, retain a null
`origin_request_id` and the observed failure reason; the reducer emits UNMET for
that row without inventing an ID. Untouched null-ID template slots remain separately
not attempted and incomplete. Repeat nonempty IDs are refused. Include receipt links
for source/artifact/cache state. Do not fabricate a ten-warm set from repeated
presentations of one request. Then:

```sh
python3 scripts/terrain-qualification/report.py --log ABSOLUTE_JSONL --manifest ABSOLUTE_COHORT_JSON --out NEW_REPORT_JSON
```

The reducer retains rejected/additional presentations, chooses the first valid presentation per assigned request, and reports all attempts. p50 is the middle-pair mean; p95 is nearest rank, so for10warm samples it is the maximum. The ≤2s target applies to warm2048Final;512 is reported without inventing a new threshold. A target miss can only receive the issue's explicit owner-approved performance disposition. Hard memory/cancel/source/persistence/georeferencing/integrity gates cannot be waived by this report.

Authored pure reporter tests can later run with `python3 -m unittest discover -s scripts/terrain-qualification -p test_report.py`. Rust origin/report/timing and native interval tests are also authored. No execution is claimed until a result names its exact source/artifact.

## Frozen four-map workload and shared Final export runner

`workloads/manifest.json` and its four pipeline files are the **unrun, predeclared** definitions. They use the checksum-pinned 512×512 source windows in `testdata/terrain/sources.json`, its license attribution, reference 30 m projected grids (Alps367×528 EPSG:2056; Somme518×537 EPSG:32631), and an8:5 display extent centered on and containing each complete grid. The display rectangle contains transparent coverage beyond the shorter grid dimension; it does not resample or enlarge the physical processing grid. The512×320 and2048×1280 sizes are exact backing **and image** lattices. The same region/extent/grid is retained between sizes. The original unrun square definition and88-slot template are preserved byte-for-byte under `workloads/history/`; the2026-10-12 manifest amendment records its hash and visible-window rationale. The2s warm2048-long-edge target is unchanged; no OS scaling change or occluded run is allowed.

Each region has explicit HornLambertV1 Classic(315°,45°,z1) and the frozen Swiss100k bilateral15m/range30m + Perona–Malik60m/threshold0.8 + two MarkV1/ScaleBlend graph. The latter adds one selected synthetic rectangle-with-hole mask, fixed60m Gaussian feather, FlattenShade, a declared varying-color/alpha ramp and Modulate strength0.7. It is a workload polygon, not surveyed lake data. Only its imported layer UUID is bound during setup; all numerical values, topology, selected `keep = true` filter and operation/node identities are fixed by the templates. No retouch, refresh, ML or new algorithms are added. These graphs have equivalent Preview/Final numeric schedules; transient editing status is still distinct and cannot satisfy a Final sample. The broader v1 resilience matrix retains the accepted Local/Sky schedule evidence separately.

Untimed setup uses accepted shared commands and a small FFI helper to persist the exact viewport (CLI render's `--extent` does not mutate the saved view). Build that helper later with the **same accepted generated CartoEngine package** and verified Release bindings/kernel; `Package.swift.in` deliberately has no guessed dependency path. Root must record the actual `swift build -c release --package-path ... --jobs 2` command, SDK/target and executable hash. No helper compilation has occurred here.

```sh
python3 scripts/terrain-qualification/prepare.py --execute \
  --inputs VERIFIED_LOCAL_WINDOW_DIRECTORY --cli ACCEPTED_CARTO --cli-sha256 RECORDED_HASH \
  --helper ACCEPTED_QUALIFICATION --helper-sha256 RECORDED_HASH \
  --artifact-receipt RELEASE_ARTIFACT_JSON --out NEW_FIXTURE_DIRECTORY
```

The setup refuses changed source/template hashes and existing outputs, stores the complete resulting project/source/projection metadata and managed-file inventory, verifies the typed graph/grid/scale, and records native selected-mask verification. It creates fresh packages and never edits original fixtures. Runtime/linkage and package assertions are **pending execution**, not proof of valid fixtures.

For each native cohort, start a fresh QA process with the stored view, using the normal canvas and a visible, unoccluded window. Record the renderer ID, source preparation request(s), exact lattice and window scale; if an intermediate initial view already warmed resources, label the attempt accordingly and retain it as unqualified for the declared cold row. Do not call OS page caches cold. Register attempt0 at45°; then accept altitude46…55° in the same process, editing the listed Classic or fine Mark node (coarse Mark stays45°). Wait for the exact new Final image after each edit. Restore/fresh-copy the fixture before another cohort. Numeric CPU+Metal executed-node count must be positive for every attempt, so an all-cache or repeated-image hit cannot count. No re-open-per-warm or alternation between only two cached graphs. Keep all attempts, failures, slow samples and raw draft/Final transitions. `native-attempts.template.json` has all88 slots predeclared; its null IDs mean NOT_RUN and the reducer refuses it until actual event mapping exists.

The export helper calls `captureMapRasterExport → prepareCapturedMapExport → MapExportJob.run`, exactly the normal immutable job path. One process/Engine makes one initial and ten repeated Final exports of each fixed durable map to100×100mm/300DPI PNG(1181²), transparent, with world/PRJ sidecars. This separate square-page export uses ordinary aspect-fit of the8:5 saved view, increasing vertical coverage; it is not the same geographic output rectangle as the native cohort. Each uses the ordinary fresh export executor; only process/native libraries/filesystem state are warm, **not** a retained cross-export numeric tile cache. No canvas/preview throughput claim follows from these export times. Each output and any failure stays in the receipt. There is no export2-second target; that threshold belongs only to2048Final previews.

```sh
python3 scripts/terrain-qualification/measure.py --execute \
  --preparation FIXTURE_DIRECTORY/preparation.json \
  --helper ACCEPTED_QUALIFICATION --helper-sha256 RECORDED_HASH \
  --artifact-receipt RELEASE_ARTIFACT_JSON --quiet-receipt OPERATOR_QUIET_JSON \
  --out NEW_EXPORT_MEASUREMENT_DIRECTORY
```

`RELEASE_ARTIFACT_JSON` must explicitly say `swift_profile: Release` and `rust_profile: Release` and record Git base/head/tree/dirty state, exact build commands/features/SDK/dependencies and executable/FFI/embedded-kernel hashes. The runner checks the helper hash and profile declarations; the operator still verifies those declarations against build receipts. The quiet receipt states no concurrent builds/renders, hardware and AC/battery/thermal context, cache state, and any interference. Before/after `sw_vers`, `sysctl`, `system_profiler`, `pmset` and process inventories are retained. Missing provenance/interference prevents qualification, even if a process exits0.

One child handles each eleven-export cohort. The runner records a process baseline before opening, loaded baseline and settled baseline; samples **that child PID's** `ps` RSS every~100ms and separately retains macOS `/usr/bin/time -l` absolute maximum RSS. Sampling itself is diagnostic overhead. The sampled peak is a lower bound, not continuous total-RSS proof; the time maximum is the separate process high-water (not GPU-driver total residency). Limits are1800s/18,000samples per cohort, oneMiB structured child receipt; a timeout/failure is retained and never retried to make a passing set. Only this runner's child process group can be stopped by its timeout. It never launches/controls the GUI or deletes caches.

## Export span meanings and pending gates

Call `MapExportControl.enable_timings()` before capture (native: `enableTimings`); read its bounded report afterward with `timings()` / `timingReportJson()`, including after a preparation/run failure. CLI `carto export ... --timings` emits one `terrain-export-timings {JSON}` stderr row for the shared path; terrain-free legacy export is explicitly refused with this flag. Default exports leave measurement disabled. Metadata is one fixed leased accumulator, not per-pixel/strip history. Reusing a control accumulates attempts; the runner uses one new control per job. No schema/project/history is changed.

- `capture_ns`, `prepare_ns`, `snapshot_finish_ns`, `run_ns` are API wall spans. Time waiting between calls is absent; helper `elapsed_seconds` includes its full capture/prepare/finish/run sequence. Opening the package is separately reported.
- `terrain_prepare_ns` and `scene_build_ns` are nested in preparation. `worker_open_ns`, `terrain_render_ns`, CPU `composition_ns`, encoder and publication spans are nested in run. Warp read/processing-warp, node CPU/GPU/upload/readback aggregates cover **completed** terrain windows; a failed window's inclusive terrain/run span is retained without fabricating unavailable sub-timings.
- PNG/TIFF encoder setup/strip writes and finish/flush use separate spans. JPEG's existing pull writer combines render and encode, and SVG's stream combines terrain pulls, vector/image encoding and spool I/O; those fields are explicitly `*_stream_inclusive_ns`, not a falsely disjoint encoder measurement. No subtraction guesses CPU work. `sidecars_ns` and `publication_ns` include their file operations; publication includes synchronization, lock wait and rename/rollback.
- Fixed counters retain successful/failed attempts, node/backend counts, deduplicated fallback-reason observations per completed warp (not fallback-node counts), completed warps/strips and overflow. Shared ledger limit/live/high-water is separate from process RSS. The ledger high-water is cumulative for that process ledger and is not reset to disguise earlier allocations. Timing records never grant a new independent2GiB budget.

This preparation does **not** establish increasing-source-extent bounded working sets, compute cessation ≤1 s versus in-flight blocking I/O, or final accepted-artifact resilience/#476 offline checks. These literal hard gates remain pending runtime evidence. Hardware claims are limited to the machine actually tested; if a 16-GB machine is unavailable, #320 explicitly permits reporting that coverage as untested. The actual cartographer walkthrough belongs to #36/#40 and remains a separate dependency, not a new measurement gate added here. Preparation does not add the deferred 100M throughput/#478 gate or weaken the 2 s target. The final #320 matrix must map the current issue’s criteria to PASS, honest UNMET, or only its explicitly permitted owner performance disposition; desired finer timing metrics must be labelled optional.

For native RSS, `sample_process.py --execute --pid ACTUAL_QA_PID --phase-file OPERATOR_PHASE --stop-file FRESH_SENTINEL --out NEW_JSONL` samples an already running app without launch/activation/signals; PID-incarnation changes stop recording. Mark idle, loaded,512/2048 and settled phases. Phase markers are read before and after `ps`; transitions retain their RSS in the raw record and overall peak without being assigned to a named baseline. This is bounded sampled RSS only; final qualification still needs the OS-native process high-water receipt, not a claim that100ms polling caught every peak. The export runner's `time -l` value applies only to its own export-helper process.

Instrumentation overhead is explicit: existing NodeTiming values are aggregated into fixed WarpTimings even when native receipt logging is disabled. Export phase entry still checks the optional accumulator behind a short mutex; disabled spans do not read a clock or lock on exit. Enabled timing includes bounded aggregation/clock overhead on the normal path. No zero-overhead or separate faster benchmark-path claim is made.
