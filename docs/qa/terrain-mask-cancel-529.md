# Vector-mask cancel under load (#529)

Evidence that `carto-data`'s `tests/terrain_masks.rs` passes 50 consecutive times under
concurrent load with the re-arming interrupt guard, and that no cancel exceeds the 5 s bound.

- **Commit:** `2fd1d0e` on `issue-529-mask-cancel-rearm` (engine code identical to the PR head;
  later commits on the branch only add documentation).
- **Machine:** Apple M3 Max, 16 cores, 64 GB, macOS 27.0.1, shared with other agents' builds.
- **Date:** 2026-10-14 (UTC), 2026-10-13 local.
- **Binary:** `engine/target/debug/deps/terrain_masks-<hash>` from
  `cargo test -p carto-data --test terrain_masks --no-run` (debug test profile).
- **Load:** `cargo build --release -p carto-ffi` started in the background at about
  03:03:11Z (66 crates compiled, `Finished release ... in 5m 59s`, exit 0 at 03:09:10Z), plus
  eight `yes > /dev/null` processes for the whole loop. The first run started 20 s after the
  build; the build was still running at the start of **every one** of the 50 runs (it finished
  after the loop), so no run was measured without it. Other agents' builds were also running:
  the 5-minute load average was 34.8 to 75.6 during the loop.
- **Each run:** `perl -e 'alarm 60; exec @ARGV' <binary> --nocapture` (macOS has no `timeout`);
  a non-zero exit or the alarm counts as a failure. Wall time measured around the process.
- **Cancel latency:** printed by the two cancel tests (`eprintln!`, visible with `--nocapture`),
  measured from `cancel()` to the worker's result arriving on the channel.
  - *during setup*: `cancel_interrupts_a_native_filter_without_committing_a_partial_snapshot`,
    which cancels as soon as the 64 MiB prepare scratch is charged, i.e. just before the SQL is
    prepared and the stream registered (the window that lost the interrupt in #529).
  - *before start*: `cancel_before_the_native_filter_query_starts_returns_cancelled`, which
    cancels right after spawning the worker.

## Result

**50 of 50 runs passed** (11 tests each, exit 0, no alarm).

| Measure | min | median | p95 | max |
|---|---|---|---|---|
| Wall time per run (s) | 1.898 | 2.933 | 3.460 | 3.559 |
| Cancel latency, during setup (ms) | 0.779 | 35.077 | 100.983 | 115.571 |
| Cancel latency, before start (ms) | 0.015 | 0.303 | 38.205 | 61.421 |

**Maximum observed cancel latency: 115.571 ms** (run 16), against the tests' 5 s bound. The
spread under load reflects scheduling of the 5 ms guard thread and DuckDB's task threads on an
oversubscribed machine; unloaded runs show about 1 to 10 ms.

Regression check: with the guard temporarily changed back to interrupt once and stop (the old
`QueryCancellation` behaviour), the unit test
`interrupt_guard::tests::cancel_set_before_the_guard_and_query_exist_still_interrupts` failed
after 5.01 s with "a cancel set before the query started did not interrupt it within 5 s",
instead of hanging. The change was reverted before committing.

## Runs

| Run | Wall (s) | Exit | Load avg (5 min) | During setup (ms) | Before start (ms) |
|---|---|---|---|---|---|
| 1 | 2.882 | 0 | 34.83 | 96.269 | 0.050 |
| 2 | 3.144 | 0 | 37.33 | 43.388 | 21.093 |
| 3 | 3.060 | 0 | 37.33 | 74.526 | 0.306 |
| 4 | 2.953 | 0 | 40.03 | 9.107 | 0.661 |
| 5 | 3.013 | 0 | 42.83 | 3.937 | 20.930 |
| 6 | 2.912 | 0 | 42.83 | 49.123 | 0.192 |
| 7 | 2.778 | 0 | 45.56 | 7.922 | 0.596 |
| 8 | 3.175 | 0 | 45.56 | 2.790 | 1.133 |
| 9 | 3.077 | 0 | 62.09 | 53.080 | 0.146 |
| 10 | 3.290 | 0 | 62.81 | 113.690 | 4.531 |
| 11 | 3.323 | 0 | 62.81 | 86.536 | 11.437 |
| 12 | 3.341 | 0 | 65.78 | 75.793 | 0.050 |
| 13 | 3.288 | 0 | 69.00 | 8.601 | 0.195 |
| 14 | 3.398 | 0 | 69.00 | 45.454 | 0.816 |
| 15 | 3.086 | 0 | 72.61 | 5.552 | 45.666 |
| 16 | 3.279 | 0 | 72.72 | 115.571 | 0.015 |
| 17 | 3.324 | 0 | 72.72 | 8.383 | 0.205 |
| 18 | 2.886 | 0 | 73.54 | 6.941 | 0.019 |
| 19 | 2.976 | 0 | 73.54 | 8.784 | 15.801 |
| 20 | 3.345 | 0 | 74.78 | 54.544 | 0.026 |
| 21 | 3.140 | 0 | 75.60 | 31.018 | 29.476 |
| 22 | 3.309 | 0 | 75.60 | 103.841 | 0.077 |
| 23 | 3.033 | 0 | 74.83 | 7.125 | 0.300 |
| 24 | 3.508 | 0 | 74.68 | 9.145 | 0.210 |
| 25 | 3.509 | 0 | 74.68 | 9.157 | 37.758 |
| 26 | 3.144 | 0 | 74.39 | 39.136 | 1.113 |
| 27 | 2.473 | 0 | 72.35 | 15.859 | 0.892 |
| 28 | 2.528 | 0 | 72.35 | 9.825 | 5.558 |
| 29 | 2.618 | 0 | 71.28 | 97.490 | 36.085 |
| 30 | 2.516 | 0 | 71.28 | 61.907 | 0.811 |
| 31 | 2.792 | 0 | 70.62 | 53.381 | 0.189 |
| 32 | 2.664 | 0 | 70.62 | 68.290 | 0.241 |
| 33 | 2.550 | 0 | 71.53 | 56.833 | 0.101 |
| 34 | 2.689 | 0 | 71.53 | 80.932 | 0.089 |
| 35 | 2.586 | 0 | 70.37 | 57.524 | 0.025 |
| 36 | 2.801 | 0 | 70.37 | 14.203 | 0.130 |
| 37 | 3.128 | 0 | 70.18 | 70.708 | 0.075 |
| 38 | 3.559 | 0 | 70.00 | 10.777 | 17.954 |
| 39 | 3.401 | 0 | 70.00 | 8.908 | 4.931 |
| 40 | 2.776 | 0 | 69.20 | 74.651 | 0.206 |
| 41 | 2.881 | 0 | 67.34 | 0.779 | 0.070 |
| 42 | 2.718 | 0 | 67.34 | 63.605 | 38.571 |
| 43 | 2.488 | 0 | 67.00 | 39.750 | 0.337 |
| 44 | 2.081 | 0 | 67.00 | 22.569 | 1.846 |
| 45 | 2.167 | 0 | 67.16 | 46.422 | 61.421 |
| 46 | 2.070 | 0 | 67.16 | 22.449 | 7.769 |
| 47 | 2.093 | 0 | 68.90 | 9.809 | 0.129 |
| 48 | 2.202 | 0 | 68.90 | 11.440 | 0.139 |
| 49 | 1.898 | 0 | 68.90 | 8.676 | 0.259 |
| 50 | 2.029 | 0 | 69.47 | 25.479 | 0.050 |

## Retained limitations

- DuckDB checks its interrupt flag between chunks and tasks. A single very long scalar call
  (for example a spatial function on one huge geometry) can delay the interrupt well beyond one
  guard tick; the 5 s bound is for this fixture, not a general guarantee.
- PROJ/GDAL work before the SQL stays interruptible only at the existing `check_cancelled`
  points (unchanged by #529).
- A cancel test that times out leaks its worker thread inside the test binary on purpose: the
  test fails with a message instead of hanging.
