# #497 Engine job registry — evidence

Branch `issue-497-engine-job-registry`, PR #533. ADR 0012 "Jobs and cancellation" carries
the amendment that matches the merged code.

## What shipped

- `engine/crates/carto-session/src/jobs.rs`: `JobRegistry` (one per `Session`, `Arc`-shared,
  own mutex), `JobId`, `JobKind`, `JobState`, `JobProgress`, `JobOutput`, `JobRecord`,
  `JobEvent`, `JobRequest`, `JobSpec`, `JobTicket`, `Started<T>`, `Admission`,
  `JobAdmission`, `JobObserver`, `JobHandle`; `Session::{register_job, cancel_job, job_list,
  job_record, set_job_observer, set_job_admission, jobs}`; `Drop for Session` closes the
  registry (queued/terrain → `cancelled`, running → `unknown_effect`).
- Exports: `RasterExportJob::run_job`, `SvgExportJob::run_job` (beside the unchanged `run`);
  `Session::export_raster`/`export_svg` register; `Session::capture_map_export_job` with the
  handle riding `MapExportCapture → PreparedMapExport → MapExportJob` and the outcome taken
  from the publication; `capture_map_export` delegates, so the CLI, FFI and map_export tests
  go through the registry unchanged.
- Imports: `Session::snapshot_terrain_import_job` (handle rides the snapshot and the prepared
  import, ended by `commit_terrain_import`), `Session::import_prepared_raster_job` (inline;
  `import_prepared_raster` delegates).
- Terrain renders: `terrain_render_status` mirrors controller statuses as jobs; `cancel_job`
  routes terrain jobs to `cancel_terrain_render`.
- FFI `carto-ffi/src/jobs.rs`: `JobState`, `JobKind`, `JobProgress`, `JobOutput`,
  `JobRecord`, `JobEvent`, the `JobObserver` callback interface, `Engine.{job_list,
  job_record, cancel_job, set_job_observer}` (observer kept across `replace_session`),
  `MapExportCapture.job_id`, `MapExportJob.job_id`, `TerrainImportOperation.job_id`; the
  FFI `RasterExportJob.run`/`SvgExportJob.run` register in the engine's current registry,
  resolved when `run` starts (review round 2), so the app's exports appear with no Swift
  change.
- CLI `carto-cli/src/jobs.rs`: `carto job list <package> [--json]`, `carto job cancel
  <package> <job_id>`; `carto export --idempotency-key`; `carto --events export` prints job
  events. Both export paths (legacy and shared map export) are jobs.
- Manifest: `job.registry.list`, `job.registry.cancel`, new `job.registry.observe` with
  bindings and tests; job bindings cited in `export.raster.run`, `export.svg.run`,
  `terrain.layer.import`, `data.raster.import`, `data.raster_url.import`;
  `schemas/jobs.schema.json` generated. The `job list`/`job cancel` CLI bindings are
  marked process-local in the row summaries (#538).
- Swift: `app/Tests/JobObserverTests.swift` (hostless, Swift Testing).

## Verification (this Mac: Apple M3 Max, macOS 27.0.1, Xcode 27.0)

From `engine/`:

- `cargo fmt --all --check` — clean.
- `cargo clippy --workspace --all-targets -- -D warnings` — clean.
- `cargo test -p carto-session --lib -- jobs:: terrain_render_statuses` — 20 passed (the 19
  `jobs::tests`, schema test included, and
  `terrain_render::tests::terrain_render_statuses_are_mirrored_as_jobs_and_cancel_routes_to_the_controller`).
- `cargo test -p carto-ffi --lib -- jobs::` — 4 passed.
- `cargo test -p carto-session --lib capabilities` — 18 passed.
- `cargo test -p carto-ffi` — passed, including `jobs::tests::engine_job_observer_sees_export_lifecycle_and_cancel_job_acknowledges`
  and `jobs::tests::job_observer_survives_session_replacement`, and the capability export tests.
- `cargo test -p carto-cli` — passed, including `jobs::tests::job_commands_list_and_cancel_a_running_export`,
  `jobs::tests::export_prints_job_events_with_events_flag` and `tests/jobs.rs`
  (`carto --events export … --idempotency-key`, `carto job list|cancel` through the binary).
- `cargo run -p carto-session --example capabilities -- --check` — 184 operations, all three
  files up to date.
- `CARTO_REQUIRE_GPU=1 cargo test --workspace` — every suite ok (Metal present on this Mac,
  so the GPU tests ran rather than skipped).

From the repository root: `make bindings`, `make app` (BUILD SUCCEEDED), `make app-test`
(see the PR for the result line).

The existing export, map_export and terrain_render tests pass unchanged through the
registry (no existing test was edited).

## Review round 1 (fix attempt 1)

Tests added: `jobs::tests::terrain_churn_never_evicts_a_keyed_export_record`,
`a_superseded_terrain_render_is_never_recorded_completed`,
`closed_terrain_renderer_ends_live_terrain_jobs_on_the_next_list`,
`an_inline_job_is_refused_rather_than_held`,
`an_error_after_a_cancel_request_is_failed_and_cancelled_publishes_nothing`,
`map_export_cancelled_through_the_registry_at_row_one_publishes_nothing`,
`map_export_cancelled_through_the_registry_at_the_publish_boundary_publishes_nothing`
(carto-session) and `jobs::tests::cancel_job_is_acknowledged_while_the_engine_lock_is_held`
(carto-ffi). Every worker wait is `mpsc::recv_timeout(5 s)` (#529 idiom).

## Review round 2 (fix attempt 2)

- Cancelling a queued terrain render (waiting for capacity) records `cancelled` at once,
  never queued→`cancelling`; `cancel_job` reconciles straight after the controller's
  acknowledgement, so a running render's job ends without waiting for the next list.
- A live terrain job whose request goes `idle` under the same request id (the controller
  retired it: a model, visibility or CRS change mid-render) ends `cancelled` with the
  diagnostic "the terrain render was retired".
- A closed registry refuses `register` (`JobRefused { reason: "session closed" }`), mirrors
  no terrain render and drops its observer and admission hook after queuing the close
  events; the FFI export job objects resolve the engine's current registry when `run`
  starts, so an export prepared before revert/open is listed, cancellable and observed in
  the new session.
- `job.registry.list` with `job_id` is documented as a one-element array (result schema
  unchanged: always an array of records).
- Stage wording: terrain imports report `prepare`, `commit`; a raster import `commit` only;
  map exports `prepare`, `rows` (publication's outcome is the terminal event); raster and
  SVG exports `strips`/`files`.

Tests extended: `terrain_render_statuses_are_mirrored_as_jobs_and_cancel_routes_to_the_controller`
(retired-to-idle and queued-stage cancel), `closing_the_session_marks_live_jobs_unknown_effect`
(closed registry refuses and stays silent); added
`carto-ffi jobs::tests::export_prepared_before_session_replacement_runs_in_the_current_registry`.

## Review round 3 (fix attempt 3)

- **Acceptance rescoping withdrawn.** Earlier rounds ticked the #497 acceptance item "the
  CLI lists and cancels a running export" and added an "in-process" carve-out to the issue
  text. That was not an owner decision. The issue's original wording is restored and the
  item (and the matching `carto job list|cancel` task) is unticked. Cross-process listing
  and cancel are not delivered here; #538 tracks them.
- The in-process path that does exist is tested end to end:
  `carto-cli jobs::tests::job_commands_list_and_cancel_a_running_export` starts a raster
  export through the CLI's export entry point (`run_registered` with the request
  `carto export` builds), lists it with the `carto job list` code (text and `--json`),
  cancels it with the `carto job cancel` code (`acknowledged`, then `cancelling`, then
  `cancelled` with no file), and shows that a second session opened from the same package,
  as a second `carto` process would, lists `no jobs`.
- **No `queued → completed`.** `JobState::can_become` encodes the state machine, and the
  registry refuses any other change of state (the record and the events are unchanged). A
  mirrored terrain render that went from queued to ready between two reconciles, or a
  handle finished without `start`, now passes through `running` with its own event:
  `queued, running, completed`. `queued → failed` and `queued → cancelled` stay direct, as
  the state machine allows. Tests: `jobs::tests::the_state_machine_rejects_queued_to_completed`,
  `jobs::tests::a_terrain_render_mirrored_from_queued_to_ready_passes_through_running`, and
  `terrain_render_statuses_are_mirrored_as_jobs_and_cancel_routes_to_the_controller` now
  checks every state change it observed against `can_become`.

## Acceptance status (#497)

- Existing export and terrain render tests pass unchanged through the registry; cancel
  tests at each boundary leave no late file or late state change: met.
- Retried operation ids yield one job and one output: met. "The CLI lists and cancels a
  running export": **not met.** Only a job started in the same process as `carto job
  list|cancel` is visible to it. A running export of another `carto` process or of the app
  cannot be listed or cancelled from the CLI. Tracked by #538.
- Job events are consumed by one fake observer test in Rust and one in the app's unit
  tests: met.

## Native check (human)

The app does not show job events yet; nothing new is visible. Check that nothing regressed:

1. `make run`; open any map with a vector layer.
2. File › Export… (⇧⌘E), format PNG, Export; confirm the file is written and opens.
3. Export again and press Cancel while the progress bar runs; confirm no file is left at
   the destination.
4. File › Import Terrain…, choose a GeoTIFF DEM (e.g. under testdata/terrain), Import; confirm the terrain layer appears
   and its render completes.

## Deferred / excluded

- Persistence of job records across a crash (the consumer contract is #324's ledger:
  a non-terminal job with no terminal event is to be recorded `unknown_effect`).
- Cross-process `carto job list|cancel` and cross-process idempotency keys: a CLI process
  has its own session, so `job list` prints `no jobs` for a freshly opened package and
  `job cancel` fails with `job not found`. The acceptance item "the CLI lists and cancels
  a running export" is **not met** by this PR (see "Acceptance status" below); #538
  tracks it.
- `invoke` outcomes for jobs (`job_started`/`job_progress`) are #43's; resource policy in the
  admission hook is #325's; showing job events in the app is later UI work.
- Vector imports (`import_vector`) are not prepared operations and are not jobs.
- Stage `publish` is not reported separately for map exports (publication happens inside
  the run; its outcome is the terminal event), and a raster import reports no `prepare`
  stage (it is prepared before its job is registered). The contract's stage lists are
  therefore met only in part: terrain imports `prepare`, `commit`; raster import `commit`;
  map export `prepare`, `rows`; raster export `strips`; SVG export `files`.

## Contract deviations

- `close_jobs` records terminal states but does not call `on_cancel`: the existing
  `map_export_is_immutable_after_close_and_refuses_changed_linked_source` test requires an
  export published from a closed session to still commit.
- The FFI calls no `close_jobs` (it is `pub(crate)`); replacing the session drops the old
  one, whose `Drop` closes its registry.
- Manifest owner of the job rows is `#43` (the pending adapter), as #496's rows: the
  validator rejects a pending owner different from the row owner.
- Raster import jobs use `data.raster.import`/`data.raster_url.import`, `Kind::Action` rows.
- Export progress is recorded before the listener runs, and a cancel acknowledged while the
  listener runs stops that step (`listener(p) && !cancel_requested`).
- (Review round 1) `finish` no longer records an arbitrary error after a cancel request as
  `cancelled`: only cancellation errors with nothing published are `cancelled`; every
  other error is `failed`, matching the contract.
- (Review round 1) Terminal records are kept in two rings of 64 (exports/imports, terrain
  renders) rather than the contract's single "last 64 terminal records", so `job_list`
  returns up to 128 terminal records, both rings in end order.
- (Review round 2) `job.registry.list` keeps its optional `job_id` argument (not in the
  contract); with it the result is a one-element array.
- (Review round 2) A closed registry refuses `register` with `JobRefused { reason: "session
  closed" }`.
- (Review round 1) `JobSpec` gained `inline: bool` (`run_inline()`); an admission `Hold`
  of an inline job is `JobRefused`.
- (Review round 1) `JobRegistry` gained `register_export` and `is_live_terrain_render`;
  `RasterExportJob`/`SvgExportJob` gained `run_registered`; `JobSpec::export_to`.
