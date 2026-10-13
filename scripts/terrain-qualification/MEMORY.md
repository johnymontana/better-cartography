# Increasing-source-extent memory series

The memory helper and actual series remain uncompiled/unrun at this preparation
checkpoint. The shared Python suite ran 25 tests successfully on `b15a5f3`,
including the four pure memory tests below; this is source-level runner validation,
not memory measurements. This is the three-size memory preparation from
#320, separate from the existing real Alps/Somme preview and eleven-export cohorts.
It adds no renderer, terrain math, policy override or pass threshold. Integrate
accepted #476 and record the final exact artifact before execution.

`workloads/memory.json` freezes 512², 2048² and 4096² analytic Float32 inputs at
30 m, EPSG:2056, origin (2600000,1200000). Integer column/row indices use
`500 + (column mod 127)/8 - (row mod 113)/16`. Source creation uses at most a
256² array per block and runs outside the measured child. It creates no nodata,
downloads nothing, and records source hashes, GDAL/NumPy versions and literal
sample probes. Numerical correctness for nodata/negative heights belongs to the
accepted algorithm tests, not this memory workload.

All three use the **unchanged** frozen Alps Swiss/mask/tint pipeline: bilateral
15 m/range30 m, Perona–Malik60 m/0.8, two Mark shades at45°, stored ScaleBlend100k,
selected synthetic rectangle-with-hole, feather60 m, varying tint and modulation
0.7. The polygon fractions remain 0.25–0.75 and hole0.45–0.55 of each complete
source. Only the imported mask UUID is rebound. Stored scale100k and every
physical support remain fixed; this is a source-extent series, not a fixed
printed geographic scale or a preview-latency comparison.

| Source | Source cells | Complete source bounds | Exact8:5 output extent | Pixel pitch |
|---|---:|---|---|---:|
|512²|262,144|2600000,1184640,2615360,1200000|2595392,1184640,2619968,1200000|12 m|
|2048²|4,194,304|2600000,1138560,2661440,1200000|2581568,1138560,2679872,1200000|48 m|
|4096²|16,777,216|2600000,1077120,2722880,1200000|2563136,1077120,2759744,1200000|96 m|

Each Final PNG is2048×1280,8-bit, transparent,300DPI metadata with PGW/PRJ. The
8:5 viewport contains the full square source and transparent side margins. No
grid coarsening, omitted source region, reduced physical support or retry until
success is permitted. Output point/area sampling stays on the shared export path.

Build the existing Qualification target **later**, from accepted Release
CartoEngine bindings/kernel and both `main.swift` and `MemoryExport.swift`.
`memory-export` adds one ordinary immutable job; existing `export` still runs its
eleven unchanged1181² jobs. No special budget/cache constructor is used. The
ordinary process requests512MiB, capped by min(2GiB,physicalRAM/4), and each
ordinary export executor requests64MiB. Actual ledger values must match that
policy; a refused job is UNMET, never successful bounded execution.

Untimed setup, only in an allocated slot:

```sh
python3 scripts/terrain-qualification/memory_prepare.py --execute \
  --cli /absolute/accepted/carto --cli-sha256 RECORDED_SHA256 \
  --helper /absolute/accepted/Qualification --helper-sha256 RECORDED_SHA256 \
  --artifact-receipt /absolute/release-artifact.json \
  --out /absolute/new-memory-fixtures
```

This calls existing shared `new/add/layer/terrain add/validate/show --verify/masks
--verify` commands and the existing `freeze-view` adapter. It uses fresh managed
packages, records the full source/grid/preprocessing/PROJ descriptors and package
inventories, and verifies that read-only checks did not change bytes. The helper
and CLI SHA and accepted artifact receipt must be supplied, not inferred.

Measurement, only after setup succeeds and root allocates a quiet slot:

```sh
python3 scripts/terrain-qualification/memory_measure.py --execute \
  --preparation /absolute/new-memory-fixtures/preparation.json \
  --helper /absolute/accepted/Qualification --helper-sha256 RECORDED_SHA256 \
  --artifact-receipt /absolute/release-artifact.json \
  --quiet-receipt /absolute/quiet-context.json --out /absolute/new-memory-run
```

The artifact receipt must name actual source base/head/tree, exact Swift/Rust
Release profiles, SDK/dependencies, build commands, helper/FFI/kernel hashes and
accepted integration context. The quiet receipt must include
`"no_background_builds_or_renders": true`, hardware/power/thermal context, cache
state and any observed interference. The runner also retains before/after process
and machine metadata. Inaccurate operator context prevents qualification.

One fresh helper process handles each size exactly once, using
`captureMapRasterExport → prepareCapturedMapExport → MapExportJob.run`. It records
idle, opened, prepared, rendering and settled phase markers and fixed timing
reports. One-second idle/loaded/prepared/settled holds let the shared process
sampler observe those states; adapter elapsed includes holds and diagnostic I/O
and must not be used as a latency result. Normal engine spans exclude the holds.
Settled retains the small timing control but releases the Engine/capture/job.

`measure.py` supplies the existing bounded100ms RSS sampler and Darwin
`/usr/bin/time -l` maximum resident size. Only that runner's child process group
may be stopped at the fixed1800s/18,000-sample safety cap. The memory mode adds no
loop or retry. Each RSS sample records phase markers before and after `ps`;
transitions remain in the raw samples and overall peak but cannot contribute to
a named baseline peak. PNG decoding/hashing is done in the parent **after** the child
exits and is not reported as renderer memory. Fixed georeference validation
checks all six PGW coefficients to1e-9m and the actual CRS; complete output hashes,
dimensions, nonempty center and transparent side margins are retained.

The version1 `report.json` keeps every cohort, failure, raw command/phase/job
receipt, normal ledger limit/live/high-water, numeric CPU/Metal/cache counts,
completed strips/warps, immutable source/output inventories and independent
process RSS. `trend` aligns source cells/Float32 bytes/file bytes/TIFF block count
with process peaks and phase baselines. These expose metadata-growth context;
they do not isolate native metadata allocation or subtract it from total RSS.

Three successful coherent jobs yield `SERIES_RECORDED` with
`bounded_memory_gate: PENDING_ENGINEERING_INTERPRETATION`. Root must evaluate the
actual trend/work counters against #320 before accepting bounded tile working
sets. No total-RSS ceiling or observed-error-derived threshold is invented. Any
refusal, timeout, missing phase/provenance, changed ordinary ledger, blank output
or artifact mismatch is UNMET. All failure logs/artifacts remain; there is no
owner-disposition escape for integrity or memory correctness.

`ps` peaks are sampled lower bounds; `time -l` gives absolute helper-process
high-water, neither measures all GPU-driver residency. Actual CPU/Metal counters
describe execution; Auto is not an actual-GPU assertion. Report only observed
hardware, with unavailable16GiB coverage explicitly untested. Source-area scaling
does not replace pinned real-map latency, cancellation, offline, final CI or
the separate human walkthrough.

Four pure tests are authored in `test_memory.py` for literal full-source
georeferencing, refusal despite old work counters, changed budgets/missing
prepared evidence, and transition RSS samples excluded from baseline attribution
while retained in the overall peak. They passed as part of the 25-test Python
suite on `b15a5f3`. Revalidation command:
`python3 -m unittest discover -s scripts/terrain-qualification -p test_memory.py`.
