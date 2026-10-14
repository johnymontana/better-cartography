# #532 Map-export snapshot cancel uses a one-shot DuckDB interrupt that the next statement clears

## What shipped

- `engine/crates/carto-data/src/db/read_snapshot.rs`:
  - `DatabaseReadCapture::prepare_cancellable(self, control: &TerrainReadControl, name)` arms
    #531's re-arming `InterruptGuard` on `control.cancellation_token()` before the snapshot's
    first statement (`LOAD spatial`, the helper macros, `BEGIN TRANSACTION`,
    `current_transaction_id()`, the `duckdb_tables()` touch). The snapshot keeps the guard for
    its whole life. `prepare()` keeps its old behaviour (no guard). Both share
    `prepare_guarded`, so the SQL is not duplicated.
  - `DatabaseReadSnapshot::disarm(&mut self)` stops the guard and joins its watcher. `Drop`
    disarms before the `ROLLBACK`, so a cancelled snapshot's rollback is not interrupted.
    `validate` now documents that a caller who wants it to run after a cancel must disarm
    first. On the export path this never comes up, because validation only runs when the
    scene build succeeded.
  - `DatabaseReadCapture::interrupt()` is removed. Its only callers were the two one-shot
    registrations below. `InterruptGuard` and `TICK` stay crate-private, and `lib.rs` is
    unchanged.
- `engine/crates/carto-session/src/map_export/control.rs`: the one-shot machinery is gone
  (`type Interrupt`, the stored closure, and the interrupt calls in `cancel` and `register`).
  `cancel` now only sets the shared terrain token, and the snapshot's guard watches that token.
  `register(&self) -> Result<PreparationLease, SessionError>` still checks for a cancel first
  and still refuses a second concurrent preparation, with the same error text.
  `PreparationInterrupt` is renamed `PreparationLease`. The new
  `cancelled_or(result)` maps any `Err` returned while the control is cancelled to
  `SessionError::Terrain(TerrainReadError::Cancelled)`. This is the #531 `prepare_contours`
  idiom. Without it, DuckDB's "INTERRUPT Error" would surface as `Data`/`Render` and the export
  job would end `failed` instead of `cancelled`.
- `map_export/capture.rs` `MapExportCapture::prepare` and `map_export/context.rs`
  `MapExportBoundsCapture::prepare` (whose body moved into `prepare_unrecorded`) use
  `prepare_cancellable` (watcher threads `map-export-snapshot-cancel` and
  `map-export-bounds-cancel`) and wrap their result in `cancelled_or`. In the export snapshot
  the guard covers these statements: the terrain-mask prepare (which arms its own guard on the
  same connection; that is harmless because `duckdb_interrupt` only stores an atomic), the
  overlay and style queries of `build_export_scene`, and `validate`. In the bounds snapshot it
  covers `Session::project_data_bounds`'s extent aggregate.
- New `map_export/cancel_tests.rs`, appended to `map_export/mod.rs` as the last module. The
  fixture is an in-memory `lakes` table with no terrain, plus a `slow_lakes` view whose rows wait
  on `(SELECT count(*) FROM range(1e8) a, range(1e8) b) > 0`. The tests:
  - `cancelled_export_job_interrupts_its_endless_overlay_query_wherever_the_cancel_lands`: an
    export job whose style filter is the endless predicate, with `"generalize": false` so the
    interrupted query is not hidden as a generalization warning. For each of 14 cancel offsets
    from 0 µs to 300 ms after the job reports `running`, it calls `Session::cancel_job`. Each
    offset must return `Terrain(Cancelled)` within 5 s (via mpsc and `recv_timeout`), end with
    the job record `cancelled` and empty outputs, and leave the export ledger at 0 bytes.
  - `cancelled_bounds_preparation_interrupts_its_endless_extent_query_wherever_the_cancel_lands`:
    the same sweep for All-layers bounds over `slow_lakes`, using `MapExportControl::cancel`.
  - `cancel_before_preparation_starts_returns_cancelled_without_running_sql`.
  - `uncancelled_export_and_bounds_run_their_statements_under_the_guard`: bounds plus a full
    PNG export through `finish_map_export` and `run` still commit.
- carto-data unit tests in `read_snapshot.rs`:
  - `cancel_set_before_prepare_cancellable_interrupts_its_first_statement`: the token is set
    before the snapshot exists, and preparation or the endless query on the snapshot fails
    within 5 s.
  - `cancelled_snapshot_disarms_before_rollback_and_a_fresh_capture_works`: an endless query on
    the snapshot is cancelled after spawn and the snapshot is dropped. A fresh
    `capture_read_snapshot().prepare()` then validates and runs.
  - `disarmed_snapshot_runs_statements_although_its_token_is_set`.

There is no FFI, CLI, manifest, schema, Swift or `Session` method change. `jobs.rs`, `db.rs`,
`export_rows/`, `vector_masks.rs` and `interrupt_guard.rs` are untouched.

## Verification

From `engine/`:

- `cargo fmt --all --check`: clean.
- `cargo clippy --workspace --all-targets -- -D warnings`: clean.
- `cargo test -p carto-data --lib read_snapshot`: 5 passed.
- `cargo test -p carto-session --lib map_export`: 48 passed. Separately, `map_export::cancel_tests`
  passed 5 consecutive runs (1.8–2.7 s each).
- `cargo test -p carto-session --lib jobs::`: 19 passed.
- `CARTO_REQUIRE_GPU=1 cargo test --workspace`: exit 0, 1444 passed, 0 failed.
- `cargo run -p carto-session --example capabilities -- --check`: up to date. No `Session`
  method was added, so the manifest and `EXCLUDED` are untouched.
- Regression proof, run on the committed tests:
  - With `prepare_cancellable` temporarily replaced by `prepare` (no guard), both sweeps
    failed after 5 s with their messages: "an export cancelled 0 µs into preparation did not
    return within 5 s" and "bounds cancelled 250 µs into preparation did not return within
    5 s".
  - With `origin/main`'s one-shot `control.rs`/`capture.rs`/`context.rs`/`read_snapshot.rs`
    restored, both sweeps failed with
    `Data(Other("could not register the style SQL macro __carto_ramp: INTERRUPT Error:
    Interrupted!"))`. That is the other half of the bug: the interrupted statement was
    reported as a data failure instead of a cancel.
  - The code was restored before pushing.
- CLI smoke (`new` in EPSG:8857, `add` Natural Earth countries, `render`, `export` SVG): all
  four wrote their outputs, and the PNG shows the world map.
- From the repo root, `make bench-scene-ab BASE=origin/main` (fixtures present, clean tree), all
  within the +10 % tolerance on a shared machine:

  | Benchmark | Change |
  | --- | --- |
  | build_scene Natural Earth 110m | +1.4 % |
  | render_rgba Natural Earth 110m | +0.6 % |
  | build_scene 1M lines 1:25k | +4.6 % |
  | first frame 1M points | −3.3 % |

  The scene benchmarks do not prepare an export snapshot, so they only show that the carto-data
  rebuild is neutral.

## Native check

None: no app change.

## Deferred

Nothing is deferred in scope. One limitation is retained, as in #529: DuckDB checks the
interrupt between chunks, so a single very long scalar call can delay a cancel past one tick.
The tests therefore assert the 5 s bound, not 5 ms.

## Contract deviations

- `register` is still taken only when the capture holds a database, as before. That keeps the
  existing behaviour of preparations with no database; the planner's sketch took the lease
  unconditionally.
- The session sweeps cancel at fixed offsets (0 µs to 300 ms) after preparation starts. The
  contract's idiom is to cancel right after spawn, with no sleep before `cancel()`. A cancel
  right after spawn is almost always caught by the up-front `check_cancelled` before any SQL
  runs, so it never reached the one-shot window, and the first draft of these tests passed
  without the guard. The 0 µs offset is that idiom; the later offsets land during snapshot
  setup, between statements and inside the endless statement. Every offset still waits through
  mpsc with `recv_timeout(5 s)`, and a hung worker is leaked, never joined.
- `cancel_before_preparation_starts_returns_cancelled_without_running_sql` does not reproduce
  the one-shot loss on its own, because the pre-set token is refused before `register`. The
  pre-set-token case for the snapshot itself is the carto-data test
  `cancel_set_before_prepare_cancellable_interrupts_its_first_statement`.
