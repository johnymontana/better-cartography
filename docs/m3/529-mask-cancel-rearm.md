# #529 Vector-mask cancel can hang when cancel precedes query registration

## What shipped

- `engine/crates/carto-data/src/interrupt_guard.rs` (new, crate-private): `InterruptGuard::new(conn,
  cancelled, name)` and `TICK` (5 ms). The watcher re-issues `duckdb_interrupt` every tick while
  the token is set, until the guard is dropped (Drop stops and joins the thread). DuckDB's
  `ClientContext::InitialCleanup` clears the interrupt flag at the start of every `Prepare` and
  `PendingQuery`, so the old one-shot watchers lost a cancel that landed between the last
  `check_cancelled` and the statement's setup; that is the 96-minute local-CI hang.
- `terrain/vector_masks.rs`: `QueryCancellation` removed; `prepare_in_transaction` uses the guard;
  `prepare` re-checks cancellation once the Arrow stream is registered.
- `derived_vector.rs` and `derived_vector/classes.rs`: their identical one-shot
  `QueryCancellation` replaced by the guard. `prepare_contours`/`prepare_classes` now return
  `TerrainReadError::Cancelled` (not the DuckDB "interrupted" I/O error) when a cancel stopped
  one of their statements, matching the vector-mask path.
- `tests/terrain_masks.rs`: the existing cancel test cancels on a real signal (the 64 MiB
  prepare-scratch reservation, charged just before the SQL) instead of after a fixed 100 ms
  sleep; the new `cancel_before_the_native_filter_query_starts_returns_cancelled` cancels right
  after spawning. Both receive the worker's result through `mpsc` with a 5 s `recv_timeout` and
  panic with a message on timeout, never joining a possibly hung worker.
- Unit tests next to the guard: cancel set before the guard and query exist (regression test:
  fails in 5 s with the old one-shot behaviour), cancel while the query runs, uncancelled guard
  leaves queries alone.

No public API, FFI, CLI or Swift change.

## Survey of other cancel tests (task 4)

No other engine test uses sleep-then-cancel. The remaining `sleep` sites
(`carto-terrain/tests/mask_execution.rs`, `carto-terrain/tests/executor.rs`,
`carto-session/src/terrain_render/tests.rs`) are poll loops inside blocked test providers gated
by `recv_timeout`; `carto-data/tests/terrain_http.rs` already uses the channel plus
`recv_timeout` idiom. The other `sleep` calls under `engine/crates` are not cancel tests: the
`carto-testkit` HTTP fixture's accept poll, the export publication lock retry, and
`carto-session/examples/terrain_qualification_cancel.rs`, an operator-driven qualification tool
that polls for a cancel command file (it cancels a terrain import worker, not a DuckDB query,
and is not run by `cargo test`). Nothing else changed.

## Verification

From `engine/`:

- `cargo fmt --all --check`: clean.
- `cargo clippy --workspace --all-targets -- -D warnings`: clean.
- `CARTO_REQUIRE_GPU=1 cargo test --workspace`: exit 0, 1378 passed, 0 failed (66 suites).
- `cargo test -p carto-data --test terrain_masks`: 11 passed.
- Regression check: with the guard temporarily reverted to one-shot, the unit test
  `cancel_set_before_the_guard_and_query_exist_still_interrupts` failed after 5.01 s with its
  message (bounded, not a hang). Reverted before committing.
- 50 consecutive runs of the `terrain_masks` binary under `cargo build --release -p carto-ffi`
  plus eight `yes` processes: 50/50 passed, wall time max 3.559 s, maximum cancel latency
  115.571 ms. Table: [`../qa/terrain-mask-cancel-529.md`](../qa/terrain-mask-cancel-529.md).
- CLI smoke (`new`, `add` Natural Earth countries, `render`, `export` SVG): all wrote their
  outputs; the PNG shows the world map in EPSG:8857.

## Evidence row for `docs/m3-status.md`

Append as the last row of "Evidence other than PRs and receipts":

| #529 | 50-run vector-mask cancel proof under load | [`qa/terrain-mask-cancel-529.md`](qa/terrain-mask-cancel-529.md) |

## Native check

None: no app change.

## Deferred

None in scope. Retained limitations (stated in the QA file): DuckDB interrupts between chunks,
so one very long scalar call can delay a cancel past one tick; PROJ/GDAL work before the SQL is
interruptible only at existing `check_cancelled` points.

## Contract deviations

- `mod interrupt_guard;` sits in alphabetical order in `carto-data/src/lib.rs` (after
  `pub mod join;`), not as the last line: `cargo fmt` reorders module declarations.
- `prepare_contours` and `prepare_classes` map an error to `Cancelled` when the token is set,
  so the round contract's "same guarantee" holds literally (an interrupted DuckDB statement
  otherwise surfaced as `TerrainReadError::Io`). The class-polygon path had the same one-shot
  watcher and was fixed too.
- The `docs/m3-status.md` row is in this file for the orchestrator to fold in, per the
  shared-file rule, rather than edited on the branch.
