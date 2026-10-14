# #567: render cache and engine-lock tests prove ordering, bound only hangs

## What shipped (tests only; no engine behaviour, API, JSON or Swift change)

- `engine/crates/carto-render/src/cache.rs` test module: `HANG_GUARD` (60 s),
  `build_bound(tick) = max(HANG_GUARD, 100 x tick)` and `measured_build(db, project, viewport)`
  (a throwaway `SceneCache` settled through its render thread, so the tick covers the thread
  spawn, database clones, parallel layer builds and observer).
  - `a_slow_raster_does_not_delay_vectors_or_warn_while_pending`: the tick is measured on the
    three vectors before the raster joins; its three waits use `build_bound(tick)` (replacing
    #580's fixed `wait`), and the test now asserts that the raster read is still parked when
    the vector scene is published (`parked: AtomicBool`, set by the test reader before it
    signals `started`, cleared after the gate opens). Mutation check: opening the gate up
    front makes the test fail on that assertion.
  - `a_pending_raster_keeps_its_old_window_while_vectors_advance`: the first `settled_scene`
    is timed and bounds the two later waits.
  - `showing_a_layer_again_resumes_its_queued_raster_read`: 5 s handoff wait becomes `HANG_GUARD`.
- `engine/crates/carto-ffi/src/lib.rs` `the_canvas_draws_while_an_svg_export_is_written`
  (body and its doc comment only): the `frame < 500 ms` wall-clock assertion is gone. The
  canvas draws twice before the export (cold, then a timed warm tick), the export's listener
  holds it mid-write for at most `ceiling = max(60 s, 100 x tick)` and records `timed_out`;
  the test asserts `!timed_out`. A held engine lock makes the canvas wait out the hold, which
  then times out and fails the test.
- `engine/crates/carto-ffi/src/raster.rs` `remote_raster_metadata_and_style_validation_release_engine_lock`
  and `import_tests.rs` `interleaved_import`: `HOLD` (60 s) for the HTTP handler and the
  `started` wait, handler records `timed_out` instead of unwrapping, probe waits `HOLD + 5 s`,
  and the test asserts the probe finished and the hold did not time out.
- Unchanged on purpose: `the_scene_observer_hears_when_the_canvas_scene_is_ready` (no timing
  bound); `jobs/tests.rs` 100-200 ms `is_err()` waits (negative assertions cannot false-fail
  under load); `svg_scene_preparation_releases_the_engine_and_checks_data_changes` (same
  pattern, left out to keep lib.rs edits to one body while #575 edits that file): filed as #582.

## Verification (M3 Max, 16 cores, macOS 27.0.1)

- `cargo fmt --all --check`, `cargo clippy --workspace --all-targets -- -D warnings`: clean.
- `cargo test --workspace`: all pass (run twice).
- `cargo nextest run -p carto-render --lib cache::tests`: 17/17.
- `cargo nextest run -p carto-ffi --lib` for the SVG export, scene observer, remote raster
  metadata and both `*_commits_after_concurrent_edits` tests: pass with a Metal device and
  the 10 m fixtures (warm tick 272 us, frame 248 us during the parked export, ceiling 60 s).
- Loaded loop: `cargo build --release -p carto-ffi` in the background, then 20 runs of
  `cargo nextest run -p carto-render --lib cache::tests`: **20/20 passed**, load average
  (1 min) 42.9-74.4 over the loop (other agents' builds plus this release build), test
  binary 9.5-23.1 s per run. Measured ticks (two tests print one each; nextest interleaves them):
  72-148 ms and 174-570 ms; every bound stayed at the 60 s floor. The release build itself stopped with
  `ar: internal ranlib command failed` when the shared disk briefly filled; the loop's load
  came mostly from other agents and stayed above the 21 of the original failure throughout.
- This is evidence under one load pattern on one machine, not proof the ceiling can never trip.

## Deferred

- `cargo bench --workspace --bench scene --profile dev -- --test`: not run; the shared disk
  fell to 0.5 GB free during the loop and a further build was unsafe. Local CI runs it.
- `scripts/local-ci.sh`: the orchestrator's job.
