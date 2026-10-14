# #505 M3 capability adapters: imports, table inspection, joins, field calculator and derived SQL layers

Engine lane of #505, the data half of #326 (`docs/m3-readiness-review.md` §4). The contract
is recorded in ADR 0012, **Amended 2026-10-14 (#505)**. No Swift, FFI export or CLI
subcommand changed. Swift derives the tools from `schemas/capabilities.json` (#502) and calls
`Engine.invoke`; the CLI reaches every row through `carto capability invoke`.

## What shipped

- `engine/crates/carto-session/src/capabilities/adapters/data.rs` (new) has the handlers of
  the 17 `data.*`/`table.*` rows and of `asset.file.import`/`asset.file.list`.
  `adapters/tile.rs` (new) has `tile.xyz.add`, `tile.mvt.add`, `tile.pmtiles.import` and
  `tile.pmtiles.describe`. `adapters/mod.rs` gains `mod data; mod tile;` and
  `data::HANDLERS, tile::HANDLERS,` at the end of `LISTS`. Each handler reads every
  declared argument and makes one `Session` call. Engine errors come back as `Err`, and
  `invoke::outcome_of_error` maps them (`Locked`/`NotVectorLayer`/`NotRasterLayer` to
  `denied prerequisite.*`, `LayerNotFound` to `missing_target`).
- `capabilities/data.rs`, `asset.rs`, `tile.rs`: the 23 rows owned by #505 are
  `Availability::Implemented`. Their ids, arguments and versions are unchanged, and no row
  has a CRS argument. Each row's `tests` lists its conformance tests. The new job methods
  are listed in the session bindings. Four `result` docs were wrong and now describe the
  actual shape: `data.layer.describe`, `data.join_file.describe`, `data.join.apply` and
  `data.database.import`. `schemas/capabilities.json` was regenerated. Compared with main,
  only availability, tests, bindings, those four docs and the `agent.changeset.begin`
  summary differ.
- Imports are idempotent by key: `Session::import_vector_job`, `import_file_job` and
  `add_prepared_pmtiles_job` (in `lib.rs` and `pmtiles.rs`) sit beside
  `import_prepared_raster_job`, and all four use `run_inline_import`. That helper takes the
  registration and finish body that used to be inside `import_prepared_raster_job`. Each
  import is a `JobKind::Import` job with `operation_id` set to the row id, stage `commit`,
  label `Import <file or name>` and result `{"layer_id"}`. The handlers pass
  `Arguments::idempotency_key()`. When a key is retried, the handler returns
  `{"layer_id", "job_id", "existing": true}` at the current revision. A failed recorded job
  ends in `failed` and names its state.
- `lib.rs`: `add_column`, `set_column` and `drop_column` are split into
  `pub(crate) prepare_add_column`, `prepare_set_column(…, backup)` and
  `prepare_drop_column(…, backup)`, all with the #44 `Option<Box<dyn Command>>` signature.
  The public calls are prepare followed by `execute_data`. `fresh_undo_table` names a
  backup table for a preparer that only holds `&self`.
- `joins.rs`: `join_table` is now `join_command` (the checks) plus the snapshot import
  plus execute. `prepare_join_table(&self, …)` returns the same command, holding
  `JoinColumns.source` and a snapshot name that no other join uses. The command imports
  the file the first time it runs, refuses duplicate keys, and drops the snapshot if the
  join fails (`data_commands.rs`).
- `changeset.rs`: `data.column.add` and `data.join.apply` are appended to `STEP_ROWS` and
  `STEP_PREPARERS`. The new `REVERT_PREPARERS` holds `data.column.remove`. `begin` refuses
  any row outside `STEP_ROWS`, checked explicitly. `inverse` now returns a list, with one
  `data.column.remove` per column a step added, and a revert removes each column once.
  `current_value` reads `/columns/<name>`, which is `null` or
  `{"name", "data_type", "digest"}`. The digest is the MD5 of the values in feature-id order,
  read through the guarded `query_json`. `/columns` is the list of every non-geometry
  column. The `agent.changeset.begin` summary lists both rows. The pin test also checks
  that every `REVERT_PREPARERS` id is an undoable row that `begin` refuses.
- `capabilities/registry.rs`: `Arguments::local_path`. A `path` argument that is a URL or
  a GDAL network path (`/vsicurl/…`, also wrapped in `/vsizip/`) is refused with
  `validation_error format` at that argument. This keeps every network read behind the
  rows that carry the `network` prerequisite (`policy.download`).
- `carto-data`: `ColumnInfo`, `TablePage`, `TableRow`, `JoinSummary`, `RasterInfo`,
  `VectorInfo` and `VectorLayerInfo` derive `Serialize`, and so does
  `carto_session::LayerSchema`. A CRS is written as its authority string. `CellValue`
  serializes as a plain JSON scalar.

### Behaviour by row (invoke results)

| Row | Result | Policy |
|-----|--------|--------|
| `data.file.import`, `data.vector.import`, `data.raster.import` | the new `LayerSummary` (`layer.tree.list` row), or the retry object | runs as asked |
| `data.raster_url.import`, `tile.pmtiles.import` | the same | `needs_approval policy.download` |
| `tile.xyz.add`, `tile.mvt.add` | `LayerSummary`; no job, the key is ignored, no tile fetched | `policy.download` |
| `data.file.describe` | `{"kind": "raster"\|"vector"\|"unknown", "raster", "vector"}` | inspect |
| `data.layer.describe` | `LayerSchema` (`crs` from the geometry column type) | inspect |
| `data.raster_layer.describe` | `RasterInfo` | inspect |
| `data.column.add` / `set` | `{}`; SQL refused at `/expression` (`format`) | runs as asked |
| `data.column.remove` | `{}` | `policy.staged_destructive_edit` |
| `data.column.check`, `table.filter.check` | `null` or the objection string | inspect |
| `data.join_file.describe` | `[{"name", "data_type"}]` | inspect |
| `data.join.apply` | `JoinSummary` | runs as asked |
| `table.page.query` | `{"columns", "rows": [{"feature_id", "cells"}], "total"}`; `limit` 1–1000, 20 by default; `offset` 0; `sort` `COL[:asc\|:desc]` | inspect |
| `data.database.import` | `{"table", "rows", "geometry_column"}`, at the unchanged revision | `policy.file_overwrite` |
| `data.database.query` | one JSON object per row; SQL refused at `/query` | inspect |
| `asset.file.import` | the asset name, at the unchanged revision | `policy.file_overwrite` |
| `asset.file.list`, `tile.pmtiles.describe` | `[AssetInfo]`, `PmtilesInfo` | inspect |

"Derived SQL layers" in the issue title is served by computed columns
(`data.column.add`/`set`) and joins. The manifest has no derived-layer row, so none was
added. The M4 catalog (`data.catalog.query`) stays `unavailable`.

## Verification (headless, this branch rebased on `d9a1b6f`)

From `engine/`:

- `cargo fmt --all --check`: clean.
- `cargo clippy --workspace --all-targets -- -D warnings`: clean.
- `cargo test --workspace --no-fail-fast`: 69 suites, 1584 passed, 0 failed, 8 ignored.
  Natural Earth fixtures were present, so the Natural Earth tests ran.
- `cargo test -p carto-session --lib -- capabilities:: changeset import_job pmtiles`: 110
  passed (before the rebase). The run after the rebase is included in the workspace run.
- `cargo run -p carto-session --example capabilities -- --check` and
  `cargo run -p carto-core --example schemas -- --check`: everything up to date.
- Manifest matrix, using `jq` on `schemas/capabilities.json`:

  ```text
  main:   {"pending":148,"owner505":23}
  branch: {"pending":125,"owner505":0}
  ```

  That is 23 fewer pending rows, and all 23 rows owned by #505 are `implemented`.

New tests, all in `carto-session`:

- `capabilities::adapters::data::tests`:
  - Imports: `data_vector_import_matches_session_and_retries_by_key`,
    `data_file_import_matches_session_and_retries_by_key` (vector and raster routing),
    `data_raster_import_matches_session_and_retries_by_key`, and
    `data_raster_url_import_is_a_staged_download_read_over_loopback`. The last one uses a
    GeoTIFF from `carto_testkit::tiles::TileServer` on 127.0.0.1, skips and passes when no
    loopback socket can be bound, and nothing reaches the internet.
  - Inspections: `data_file_describe_matches_session`,
    `data_layer_describe_matches_session`,
    `natural_earth_layers_describe_and_page_through_invoke_as_directly` (countries and
    populated places; skipped with "run make fixtures" when they are absent) and
    `data_raster_layer_describe_matches_session`.
  - Field calculator: `data_column_add_matches_session_and_undoes`,
    `data_column_set_matches_session_and_undoes`,
    `data_column_remove_is_staged_and_matches_session` and
    `data_column_check_matches_session`.
  - Tables and SQL: `table_filter_check_matches_session`,
    `table_page_query_matches_session_and_bounds_pages` (default 20, limit 0 and 1001
    give `range`, offset −1 gives `range`, an unknown sort or geometry column gives `enum`,
    a malformed sort gives `format`, an unknown field gives `unknown_field`, NaN gives
    `validation_error`) and `sql_escapes_are_refused_by_the_shared_guard`. The SQL test
    covers `…; DROP TABLE …`, `read_csv('/etc/passwd')` and `FROM 'https://…'` on column
    add, set and check, the table filter and filter check. Each is refused in
    `one_select`'s words with nothing committed.
  - Joins: `data_join_file_describe_matches_session` and
    `data_join_apply_matches_session_and_undoes`.
  - Other: `data_edits_refuse_locked_layers`,
    `data_database_import_and_query_match_carto_import_and_sql`, `asset_rows_match_session`
    and `path_arguments_refuse_remote_locations`.
  - Every action test compares the invoke result with the direct `Session` call: the same
    `LayerSummary` fields, `describe_layer` and `query_table` page, revision +1, one change
    event with the expected facet (`tree` for imports, `data` for columns and joins), one
    undo step. Every row also passes `assert_reads_every_argument` with all its parameters
    given. Import tests check that the job record ends `completed` and that `cancel_job` on
    it is `false`.
- `capabilities::adapters::tile::tests`: `tile_xyz_add_matches_session_without_fetching`,
  `tile_mvt_add_matches_session_without_fetching`,
  `tile_pmtiles_import_matches_session_and_retries_by_key` and
  `tile_pmtiles_describe_matches_tiles_info`. The PMTiles tests use `pmtiles.rs`'s
  `archive(dir)` builder.
- `changeset::data_step_tests`:
  - `column_add_and_join_steps_commit_revert_and_undo`: `begin` imports nothing, commit is
    one undo step and one event, undo and redo work, revert removes each column once, and
    undoing the revert restores the values.
  - `an_edited_added_column_is_a_revert_conflict`: a user edit since commit gives
    `value_changed`, and after the user undoes the edit the revert goes through.
  - `data_steps_refuse_what_their_direct_calls_refuse`: `data.column.remove` and
    `data.column.set` are refused at `/steps/0/operation` (`enum`), a smuggled statement is
    refused at `/steps/0/arguments/expression` (`format`), and a locked layer is refused.
- `import_job_tests::import_jobs_return_the_recorded_job_for_a_retried_key` (`lib.rs`):
  the record's kind, operation id, label, stage and result; a failed import is recorded
  failed and is not rerun under its key; the plain calls record no job.

### CLI smoke (`target/debug/carto`, package `/tmp/c505smoke.bcarto`, EPSG:8857)

- `capability invoke … data.vector.import --args '{"path":".../ne_110m_admin_0_countries.geojson"}' --idempotency-key k1`
  returns `success`, revision 2, and the new layer. Running the same command again in a
  second process returns `success`, revision 2, with
  `{"layer_id": <same>, "job_id": …, "existing": true}`. The retry was found through the
  #538 job journal. `layer.tree.list` shows one layer.
- `data.layer.describe` reports `crs` EPSG:4326, 177 rows and 169 columns.
- `table.page.query` with `{"limit":3,"sort":"POP_EST:desc","filter":"POP_EST > 1e8"}`
  returns a total of 14 and ids `[139, 98, 4]`.
- `limit` 1001 returns `validation_error /limit range`. A filter of
  `true); DROP TABLE …; SELECT (1` returns `validation_error /filter format` "Multiple
  statements provided".
- `data.column.add` of `POP_EST / 1e6` returns `success`, revision 3. An expression that
  reads `read_csv('/etc/passwd')` returns `validation_error /expression format` with
  "SQL can only read the layer's own tables: it reads the table function read_csv()".
- `changeset apply --spec <data.column.add step> --dry-run` prepares the change-set: path
  `/columns/pop_k`, `before` null. Without `--dry-run` it is `committed`, revision 4, and
  `after` is `{"name":"pop_k","data_type":"DOUBLE","digest":…}`.
- `agent.changeset.begin` with a `data.column.remove` step returns
  `validation_error /steps/0/operation enum`.
- `data.column.remove` without approval returns
  `needs_approval staged_destructive_edit`. With `--approval <id>` it returns `success`,
  revision 5, and the column is gone.
- `tile.xyz.add` without approval returns `needs_approval download`.
- Rendering: `new /tmp/c505render.bcarto --crs EPSG:8857`, `add` the 110m countries,
  `render --out /tmp/c505render.png` (1600×1000, inspected: a world map in Equal Earth)
  and `export -o /tmp/c505render.svg` (1600×1000).

The change-set ledger lives in session memory. A revert in a second CLI process therefore
finds no record, which is the #44 design. Revert is covered in-process by the change-set
tests above.

## Deviations from the shared contract

- The plain `import_vector`, `import_file` and `add_prepared_pmtiles` do not delegate
  through `JobRequest::default()`, so they record no job, as before. Delegating made every
  CLI, app and fixture import a journaled job. It broke four tests in `jobs/tests.rs` and
  `job_journal/tests.rs` (files PR #587 owned), and the agent context filled up with
  finished imports. Only the `*_job` methods, which the invoke rows use, register a job.
  `import_raster` keeps the job it already had.
- `data.column.set` and `data.column.remove` are not change-set step rows.
  `data.column.remove` is a staged destructive edit, which the pin test refuses as a step.
  For `data.column.set`, the value before the edit is a whole column, which the
  value-based revert cannot carry; its History undo restores the values exactly. The
  follow-up issue for a snapshot-based revert of set steps is #595.
- `Arguments::local_path` is a new argument check: a remote `path` gets
  `validation_error format`. Without it, a URL given as a path would reach the network
  through GDAL or DuckDB without `policy.download`. No new validation code was added
  (`format` already exists).
- `tile.pmtiles.describe` still accepts an `http(s)://` archive as an inspection with no
  `network` prerequisite. That is the row as #321 declared it, and this PR did not change
  it.
- `table.page.query` gives an unknown sort column `enum` at `/sort` and a malformed sort
  `format`.
- `#555`: the open CTE-visibility questions in `check_reads` are unchanged. Every SQL
  argument here goes through that guard as it is.

## Native check

None needed. `FieldCalculatorSheet`, `JoinTableSheet`, `TileLayerSheet` and the import
paths are unchanged. Native, CLI and agent state equivalence is shown by the Rust tests
that compare direct `Session` calls with `invoke`, and by the CLI smoke above. Nothing in
this issue needs the GUI, a model, Metal or the network.

## Deferred

- A snapshot-based change-set revert for `data.column.set` (#595, owner decision).
