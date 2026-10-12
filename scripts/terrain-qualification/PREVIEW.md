# Shared-canvas preview measurement

The Swift helper is **uncompiled** and qualification is **unexecuted** for #320. The original88 native
attempts remain unrun history. No threshold or workload has changed.

## Boundary and actual APIs

`Preview.swift` calls the public generated
`Engine.renderIntoTextureWithReport(... frame: .settled)` and listens to
`Engine.setSceneObserver`. Both are the ordinary native canvas entry points:

- `carto-ffi/src/terrain/render.rs::render_into_texture_with_report` forwards to
  `carto-session/src/lib.rs::render_into_texture_with_report` / `draw_canvas`.
- `draw_canvas` synchronizes the terrain controller, sets its exact output target,
  requests the asynchronous optional-DB scene and calls the existing Skia Metal
  `render_scene`. It records the actual submitted display-list image identity.
- `carto-session/src/terrain_render/mod.rs::request` performs normal queued source,
  plan and selected-mask preparation, provider opening, numeric execution and
  display warp. Nothing in the helper invokes terrain math or bypasses that path.
- `carto-render/src/metal.rs::draw_into` resolves/flushes/submits the normal surface.
  Return from the FFI call does **not** mean GPU completion. The helper appends a
  command buffer on the same Metal queue, blits one pixel from the actual canvas
  texture into a retained256-byte shared buffer, registers its completion callback
  before commit, waits and checks its terminal status/error. This matches the
  existing `metal/offscreen.rs::Offscreen::finish` timing boundary and includes
  that readback overhead. It never creates a drawable.

The texture is private BGRA8Unorm, render-target/shader-read, exactly512×320 or
2048×1280 at scale1. This is an actual GPU canvas composition, not a CLI/FFI export
or CPU-only reconstruction. Numeric terrain nodes may use the existing explicit
CPU fallback; device identity and CPU/Metal node counts/reasons are recorded.
Same-queue completion establishes that preceding submitted work has finished; it
does not inspect every private Skia command buffer or replace visual validation.

The timer starts **before** the typed warm parameter edit/accepted Command, or
before the first settled draw for the cold row. It stops after the first current
Final image's submission and GPU completion. Source/mask preparation, queueing,
normal worker/warp work, asynchronous scene assembly, canvas composition, observer
wakeups and wait/telemetry overhead are all included. Package open/device/texture
setup are separately reported and outside this request latency, as in the prior
plan. No terrain draw occurs during that setup.

Rust also reports the originating request age sampled inside the qualifying FFI
call. The helper brackets that call; age plus GPUcompletion−after is the lower
bound, and age plus GPUcompletion−before the upper bound. The reducer uses the
**larger of the full inclusive elapsed span and that request upper bound**. It
never subtracts instrumentation, estimated scheduling overhead or a baseline.

Queue, preparation, worker, source/processing warp, crop, CPU/node wall,
upload/GPU/readback and display-warp spans remain diagnostic aggregates. Canvas
query/submit spans are accumulated across frames. Query time is only caller-side
cache/scene-query wall time; background scene assembly is covered by the inclusive
timer, not mislabelled as that query span. Nested stages are not summed as disjoint
work. A failed job retains the last available report without invented sub-timings.

## Workload, admission and failure retention

Each of the eight map/size cohorts is a fresh helper process. One Engine, device,
queue, texture and ordinary cache/budget serve its11 slots: cold45°, then accepted
46…55° edits through `beginTerrainEdit`, typed parameter replacement,
`previewTerrainPipeline`, `commitTerrainEdit`. Only the frozen node changes; no
draw occurs while the temporary edit is active. Final settled preview rendering
uses the durable accepted graph. Warm cache retention follows normal production
invalidation, including any source preparation it chooses to repeat.

The qualifying report must have exactly the expected layer, target and image
dimensions, current origin request, new clone-stable image identity, Ready stage,
Final quality, positive CPU+Metal node execution and unsaturated timings. Stale,
scaled or repeatedly presented images do not count. The ordinary512MiB requested
process ledger remains under the existing RAM cap; no helper setting increases
it or the normal cache budget. The helper adds only its one output texture,
256-byte marker and bounded receipt state outside the engine ledger; process RSS
includes those adapter allocations. Marker bytes are not a visual correctness oracle.

The callback only signals a coalescing condition; it owns no Engine and never
reenters the Session mutex. Engine calls remain on one thread. Each drawn frame
finishes on the queue before texture reuse, so the helper cannot accumulate an
unbounded GPU queue. Each attempt admits at most1024 frames and checks a120-second
elapsed deadline between calls and when waiting for GPU completion. A synchronous
FFI call itself cannot be interrupted by this helper; the existing child runner
provides the outer1800-second/18,000-sample/log watchdog and owned-process-group
cleanup. These bounds are **not** alternate performance thresholds.

All11 declared slots remain in the receipt. A failure stops new work in that
cohort; subsequent slots explicitly remain unattempted/UNMET. A startup failure,
missing row, malformed receipt, absent Metal device, duplicate request/image,
changed project/package or budget violation prevents qualification. No retries,
outlier removal or replacement samples create a passing set. The before/after
in-memory projects must differ only at the declared final altitude; original
package inventories must remain unchanged. Raw failed receipts/logs stay intact.

## Execute later

Build the helper in Release with the same accepted Release Rust bindings/kernel
and recorded package path. Prepare the unchanged four maps as in README, then:

```sh
python3 scripts/terrain-qualification/preview.py --execute \
  --preparation FIXTURE_DIRECTORY/preparation.json \
  --helper ACCEPTED_QUALIFICATION --helper-sha256 RECORDED_HASH \
  --artifact-receipt RELEASE_ARTIFACT_JSON --quiet-receipt OPERATOR_QUIET_JSON \
  --out NEW_PREVIEW_MEASUREMENT_DIRECTORY
```

This reuses `measure.py` only for its bounded process/RSS lifecycle. `preview.py`
validates preview receipts separately; it never treats export success as preview
success. Setup and execution helper/artifact hashes must agree. Receipt profile
declarations still require independent verification against actual build records.
Sampling and telemetry perturbation remain included; no zero-overhead claim.

p50 is middle-pair mean and p95 nearest rank, so ten warm attempts use their
maximum for p95. All four2048 cohorts retain the **≤2-second Final preview target**.
512 is reported without inventing a target. A miss is UNMET pending the issue's
explicit owner performance disposition. RSS, increasing extent, cancellation,
offline integrity and other hard gates remain separate and cannot be waived here.

## Separate native behavior/presentation check

On the same accepted final app, record an actually visible, unoccluded canvas and
the actual backing geometry. Use the existing canvas collector/native controls
to verify initial completion and one accepted edit/retained-image transition on
the agreed Classic/composed cases. Preserve any failed/skipped drawable records.
This bounded check covers native delivery/presentation behavior; it does not
claim88 physical-window measurements or substitute different geometry for the
helper's exact512/2048 samples. GUI/WindowServer scheduling, physical presentation
and keystroke latency are explicitly outside the helper endpoint.

Independent source reviews found no blocker. The pure Python suite passed
**25 tests** on2026-10-12, including four new adversarial preview-receipt tests:

```sh
python3 -m unittest discover -s scripts/terrain-qualification -p 'test_*.py' -v
```

These tests cover slow samples, missing/failed/duplicate rows, current-image/GPU
admission and budget/identity rejection. They do not create performance or native
evidence. Swift compilation with the accepted generated bindings is still pending.
The first real cohort must validate the observer/completion contract before the
remaining runs proceed, with every failed attempt preserved.
