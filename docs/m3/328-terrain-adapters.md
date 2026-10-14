# #328 M3 capability adapters: complete Terrain v1 operations and local-input workflows

Engine lane. Contract: ADR 0012, **Amended 2026-10-14 (#328)** (the last block). Scope is
Terrain v1 as accepted under #40 (`docs/m2-status.md`, "M3 capability mapping"); the six
Terrain v2 rows stay `unavailable` (M3.5 #317/#318/#477) with no handler, stub or test.

## What shipped

- **Manifest** (`engine/crates/carto-session/src/capabilities/terrain.rs`): all 50
  `pending-adapter` rows owned by #328 are `implemented`, each citing its conformance
  tests; two new Network rows, `terrain.source_url.describe` and `terrain.layer_url.import`
  (version 1). `jq '[.operations[] | select(.availability.state=="pending-adapter" and
  .availability.owner=="#328")] | length' schemas/capabilities.json` prints **0**; the
  terrain domain is 52 implemented, 6 unavailable. Whole manifest after this PR: 209
  operations, implemented 82, pending-adapter 98, host-only 22, unavailable 7.
  Additive argument and result changes (all rows were pending, versions stay 1):
  `terrain.layer.import sources` is an array of `TerrainSourceRequest` objects (it was
  typed `object`, which the schema refused for an array); `terrain.pipeline.set` gains
  optional `map_scale_denominator`; `terrain.operation.cancel` takes `job_id` and returns
  `{"job_id", "acknowledged"}`; `terrain.pipeline.run`/`terrain.benchmark.run` take the
  CLI's arguments; result docs of import/contours/classes/verify/catalog/describe rows say
  what is returned; the writing preset rows and `terrain.layer.remove` carry
  `terrain_writable`.
- **Handlers** (`capabilities/adapters/terrain.rs`, appended last to `adapters::LISTS`):
  one per row. Inspections are the `Session` calls; edits call the row's preparer and
  `execute_terrain_command`; job rows run one inline job each. Read-only document →
  `denied prerequisite.terrain_writable`; non-terrain layer → `denied
  prerequisite.terrain_layer`; unknown layer/node/job → `validation_error missing_target`
  at the argument; remote locations on the local rows → `validation_error enum` naming the
  Network row. The local rows never contact the network: `terrain.source.describe`,
  `terrain.layer.import` and `terrain.pipeline.run` resolve URLs through a resolver that
  refuses them (`terrain::local_only_url_resolver`), so a linked VRT with an `https://`
  or `/vsicurl/` child is the same `validation_error`; `terrain.source.verify`,
  `terrain.mask.verify`, `terrain.contours.run` and `terrain.classes.run` on a layer
  reading a remote input (`Session::terrain_remote_input`: an HTTPS/tile source or a
  remote dependency-manifest member) are `denied prerequisite.network` before any job.
  `terrain.layer_url.import` refuses `copy_into_map: true` (`validation_error range`)
  before any job or download.
- **Preparers** (`carto-session/src/terrain/prepare.rs`, new): `prepare_terrain_replacement`,
  `prepare_terrain_edit` and one `pub(crate) prepare_terrain_<name>` per undoable row, all
  `Result<Option<Box<dyn Command>>, SessionError>`. `apply_terrain_edit`, `edit_terrain`,
  `set_terrain_pipeline`, `set_terrain_node`, `reorder_terrain_nodes`,
  `set_terrain_node_enabled`, `set_terrain_settings` and `apply_terrain_preset` are now
  prepare → `execute_terrain_command`; every pre-existing terrain test passes unchanged.
- **Change-sets** (`changeset.rs`): 12 terrain step rows appended to `STEP_ROWS` and
  `STEP_PREPARERS`, path `/terrain`, value `{"pipeline", "map_scale_denominator"}`, inverse
  `terrain.pipeline.set` (a null scale kept as null and restored exactly through
  `prepare_terrain_restore`); read-only terrain is `SessionError::TerrainReadOnly` →
  `denied prerequisite.terrain_writable` through `agent.changeset.begin` too; a commit or revert with a terrain step ends terrain previews and
  comparisons. `agent.changeset.begin`'s summary lists the terrain steps (appended
  sentence).
- **Jobs**: `JobKind::Terrain` (`jobs.rs` enum and `as_str` only; FFI mirror in
  `carto-ffi/src/jobs.rs`; `schemas/jobs.schema.json`). New entry points
  `snapshot_contours_job`, `snapshot_classes_job` (`derived_terrain.rs`),
  `verify_terrain_masks_job` (`terrain_masks.rs`), `verify_terrain_sources_job`
  (`terrain_assets.rs`), `run_terrain_pipeline_job`, `terrain_benchmark_job`
  (`terrain_execution.rs`); `snapshot_terrain_import_job` delegates to a `pub(crate)`
  variant that can mark the job inline and name `terrain.layer_url.import`. A cancelled
  read surfaced as another error is recorded as `cancelled`.
- **Moved into the session**: `Session::terrain_editor_node_summaries` (the FFI's
  `Engine.terrain_editor_node_summaries` now maps it) and
  `terrain_execution::run_terrain_pipeline` (the body of `carto terrain run`, which now
  calls it; output JSON unchanged).
- **Compare/revert**: `terrain.compare.toggle` captures the layer's original once and keeps
  it across edits (`TerrainAuthoringState.editor_baselines`, dropped on close or when the
  sources/grid no longer match); `terrain.baseline.revert` resets to it, and is
  `missing_target` at `/layer_id` when nothing was captured. The original is the terrain
  as it was when compare was first used on the layer in this session (edits before that
  call are part of it); both row summaries say so. This is an engine-level approximation of the native editor's open-time baseline (Swift keeps its
  own); no human gate applies.
- **Mask verification loop**: one implementation,
  `terrain_masks::verify_terrain_masks_with` (with `MASK_VERIFY_ATTEMPTS` and a
  `SessionAccess` trait); the FFI's `Engine.verify_terrain_masks` calls it with a
  per-step engine lock, `terrain.mask.verify` with the session it holds.
- **Fixtures**: `carto_session::terrain::test_support::{gradient_geotiff, import_spec,
  read_control, terrain_session}` (the former private helpers of `terrain/tests.rs`).
- **Swift**: test-only. `ManifestFixtureTests.pinnedRefusals` gains
  `terrain.layer.import sources` (an array of free-form objects the tool bridge carries
  as JSON text, as it does every free-form object). No `app/Sources` change.

## Acceptance

| Bullet | Evidence |
|---|---|
| Manifest conformance covers every shipped Terrain v1 operation (masks, ramps, contours/classes, presets, compare, local-source verification, export settings); v2 rows unavailable | 52 terrain rows implemented, each citing tests in `capabilities/adapters/terrain/tests.rs` (55 tests) or `changeset.rs`; `implemented_rows_have_handlers_and_handlers_have_rows`, `cited_tests_and_schemas_exist`, `session_methods_have_rows`, `edited_state_has_inspection_rows` pass; the six v2 rows are `unavailable` with `Bindings::NONE`. Every catalog node/parameter family is reachable through `terrain.catalog.list` (entries with ports and parameter domains), `terrain.node.describe` and `terrain.node.set_parameter`. Terrain export settings are not reachable through an agent tool in this PR: every `export.*` row (export.terrain.check, export.raster.run, export.svg.run, …) is still `pending-adapter` under #506, and `terrain.pipeline.run` writes no raster. Met up to the export boundary; export is #506's (Deferred). |
| Scripted agent-tool sequence creates, refines, saves, reopens and exports with native-equivalent state and preserved edits | `carto-cli/tests/terrain_capability_sequence.rs::agent_tool_sequence_creates_refines_saves_reopens_and_exports_terrain`: `carto new` → `capability invoke` `terrain.layer.import` → `terrain.builtin_preset.apply` → `terrain.node.set_parameter` → `terrain.tint.add` → `terrain.pipeline.check` → `terrain.preset.save` → new process: `terrain.pipeline.get` equals the refined pipeline, scale and preset kept, `terrain.source.verify` ready → `carto export` PNG with relief. The export step is the CLI command `carto export`, not a capability invoke: the agent-tool sequence is met up to export, which is #506's (Deferred). The Tetons variant skips (DEM not fetched here). |
| Cancel / stale revision / missing asset / invalid units have no partial commit or invented completion | `terrain_job_rows_cancel_from_the_registry_and_replay_their_key`: classes (at `prepare`), mask.verify and source.verify (at `verify`) and pipeline.run (at `run`) cancelled from a second thread end `cancelled` with nothing committed; contours, classes, source.verify and pipeline.run replay their idempotency key to the same job (import and mask.verify are covered by their own tests; `terrain.benchmark.run` is not cancellable). `terrain_jobs_cancel_stale_missing_asset_and_invalid_units_commit_nothing`: a cancel from a second thread through `Session::jobs()` at the first `prepare` event ends import and contours `cancelled`, the job record `cancelled`, revision and layers unchanged; a stale `expected_revision` registers no job; a missing DEM is `failed` with a failed job and no layer; both/neither contour intervals, a mismatched base and vertical unit "yards" are `validation_error`s. |

## Verification (this Mac: M3 Max, macOS 27.0.1, Xcode 27.0)

From `engine/`:

- `cargo fmt --all --check` — clean.
- `cargo clippy --workspace --all-targets -- -D warnings` — clean.
- `cargo test --workspace` — all pass (carto-session lib 512 passed, 3 ignored).
- `cargo test -p carto-session adapters::terrain` — 55 passed.
- `cargo test -p carto-session changeset` — 28 passed, including
  `terrain_steps_commit_revert_and_preserve_newer_manual_edits`, `terrain_steps_refuse_an_unresolved_legacy_document_and_invert_a_null_scale` and `terrain_steps_on_read_only_terrain_are_denied_terrain_writable`.
- `cargo test -p carto-session terrain` — passes (all pre-existing terrain tests).
- `CARTO_REQUIRE_GPU=1 cargo test -p carto-session terrain_render` — 71 passed;
  `CARTO_REQUIRE_GPU=1 cargo test -p carto-session terrain_render_cancel_retry_and_status_through_invoke`
  — passed on the Metal device (no skip).
- `cargo test -p carto-cli --test terrain_capability_sequence` — 2 passed (the Tetons test
  printed its skip: `testdata/downloads/tetons` is absent in this worktree).
- `make schemas`; `cargo run -p carto-session --example capabilities -- --check` and
  `cargo run -p carto-core --example schemas -- --check` — up to date; only
  `schemas/capabilities.json` and `schemas/jobs.schema.json` changed.
- CLI smoke: `carto new /tmp/smoke328.bcarto --name Demo --crs EPSG:8857`, `add`
  Natural Earth countries, `render --out /tmp/smoke328.png` (world map, inspected),
  `export -o /tmp/smoke328.svg`.
- Manual sequence on a synthetic 64 × 64 EPSG:2056 DEM (import → Swiss preset → tint →
  `carto export --extent all`): a tinted, generalized relief PNG, inspected.
- From the repo root: `make bindings`, `make app` (BUILD SUCCEEDED), `make app-test`
  (282 tests passed).

## Limitations and deferred

- **Export is #506's.** No agent tool reaches terrain export settings until #506 implements
  the `export.*` rows; the sequence test exports with `carto export`.
- Inline job rows hold the app's engine lock for the whole import, contour, class,
  verification, pipeline run or benchmark when called through `Engine.invoke`. Cancel
  still works (`Engine.cancel_job` takes no engine lock), but canvas responsiveness during
  an agent-driven run is #502/#329's threading concern. `terrain.operation.cancel` through
  `invoke` cannot reach an inline job of the same session for the same reason (its row
  summary says so; `Engine.cancel_job` and `job.registry.cancel` are the path).
- `Session::terrain_remote_input` reads the dependency manifests the package holds; a
  manifest it cannot read is left to the job, which reports it. The remote-member case of
  a stored layer is tested with an HTTPS source location (a VRT with a remote child cannot
  be imported headlessly without the network).
- The Network rows are tested headlessly for staging (`policy.download`) and argument
  validation only; a real remote COG or tile import was not run (no network here).
- The Tetons end-to-end sequence needs `python3 testdata/tetons/fetch.py --fetch all`
  (owner-run, network); it skipped here.
- `terrain.mask.verify` through `invoke` runs snapshot, preparation and publication under
  one lock, so its revalidation loop never repeats; the FFI's off-lock loop is the same
  function (`verify_terrain_masks_with`), where it can.

## Contract deviations (from the round's #328 contract)

- `terrain.pipeline.run` has no `output` argument and is `effect: inspect` (was
  `file_overwrite`): neither the CLI nor the engine writes a raster; its job is
  `JobKind::Terrain`, not `Export`.
- `terrain.source.describe` accepts `linked_file` only (a managed asset is described by
  `terrain.layer.get`); `terrain.layer.import` accepts `linked_file` and `managed`.
- `terrain.layer.import`/`contours.run`/`classes.run` results also carry `warnings`
  (import) or `feature_count` (contours/classes) beside `job_id` and `layer`.
- `terrain.layer_url.import` also takes the source-shaping arguments of
  `terrain.source_url.describe` (band, units, CRS, encoding, tile selection, attribution).
- Every handler returns `missing_target` for an unknown node or job id, and contour unit
  errors are reported at `/interval_m` (`missing_required`) or the stray base
  (`unknown_field`).
- `docs/m3-status.md` and `docs/m3/README.md` are not edited on this branch (orchestrator
  rule); `changeset::inverse` keeps its single-tuple shape (#327/#505 change it).

## Native check

None required: no `app/Sources` change. Optional, in the built app: open a map with a
terrain layer, use the terrain editor (presets, a parameter, Compare, Reset) and confirm
behaviour is unchanged, since the direct terrain calls now go through the shared
preparers.
