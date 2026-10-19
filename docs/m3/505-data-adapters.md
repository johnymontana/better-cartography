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
  ends in `failed` and names its state. Review fix 1 added `Session::add_tile_layer_job`
  (`tile_layers.rs`) and `add_vector_tile_layer_job` (`vector_tiles.rs`) on the same
  helper, so `tile.xyz.add` and `tile.mvt.add` are inline import jobs too (label
  `Add <name>`, no server contacted), and `Session::existing_job(&JobRequest)` (`jobs.rs`,
  the registry's own job of that key, then a journaled one), which the raster, raster URL
  and PMTiles rows ask before they read the source's metadata: a retry reads nothing
  again, so a server that has gone or a file that has moved still answers with the
  recorded layer. Review fix 2: the plain `import_vector`, `import_file` and
  `add_prepared_pmtiles` delegate to their `*_job` methods with `JobRequest::default()`,
  as the contract says, so every import is one unkeyed journaled job whatever the file
  type (see Deviations for what that changes).
- `lib.rs`: `add_column`, `set_column` and `drop_column` are split into
  `pub(crate) prepare_add_column`, `prepare_set_column(…, backup)` and
  `prepare_drop_column(…, backup)`, all with the #44 `Option<Box<dyn Command>>` signature.
  The public calls are prepare followed by `execute_data`. `fresh_undo_table` names a
  backup table for a preparer that only holds `&self`.
- `joins.rs`: `join_table` is now `join_command` (the checks) plus the snapshot import
  plus execute. `prepare_join_table(&self, …) -> Result<Option<Box<dyn Command>>, _>`
  (review fix 2: the #44 signature) returns the same command boxed, holding
  `JoinColumns.source` and a snapshot name that no other join uses, after checking the
  file's keys in place (`carto_data::Database::check_join_file_keys`, the duplicate and
  after-conversion check of `join_summary` over the file's reader, creating no table).
  `join_targets` gives the `(file column, layer column)` names out of band. The command
  imports the file the first time it runs and drops the snapshot if the join fails
  (`data_commands.rs`).
- `database_files.rs` (new, review fix 2): `import_into_database`, `query_database` and
  `default_table_name`, which `data.database.import`/`query` and `carto import`/`sql` both
  call. A query of a missing database file is refused and makes no file.
- `changeset.rs`: `data.column.add` and `data.join.apply` are appended to `STEP_ROWS` and
  `STEP_PREPARERS`. The new `REVERT_PREPARERS` holds `data.column.remove`. `begin` refuses
  any row outside `STEP_ROWS`, checked explicitly. `inverse` now returns a list, with one
  `data.column.remove` per column a step added, and a revert removes each column once.
  `current_value` reads `/columns/<name>`, which is `null` or
  `{"name", "data_type", "digest"}`. The digest is `bit_xor(hash(rowid, value))` over the
  column (a fixed-size aggregate, not the column's values as one string), read through the
  guarded `query_json`. A join step's path is `/columns`, and the session ledger privately
  pins its resolved destination column names. Its value is the list of those columns:
  `[]` before, so an edit of another column of the layer never blocks the join's revert.
  Review fix 2: the join step pins the file columns it resolved at `begin` into its `columns` argument, so
  the commit joins exactly those; a re-prepared step whose path or destination column
  names differ from its record ends the change-set as a `value_changed` conflict; and
  a commit rolled back after a join imported its snapshot drops the snapshot (`join_snapshots`,
  `drop_join_snapshots_since`). The `agent.changeset.begin` summary lists both rows. The pin test also checks
  that every `REVERT_PREPARERS` id is an undoable row that `begin` refuses.
- `capabilities/registry.rs`: `Arguments::local_path`. A `path` argument that is a URL, a
  GDAL network path (`/vsicurl/…`, also wrapped in `/vsizip/`) or a GDAL/OGR connection
  string (any value opening with `<identifier>:` of two or more characters: `PG:…`,
  `MySQL:…`, `OCI:…`, `WFS:…`) is refused with `validation_error format` at that argument.
  This keeps every network read behind the rows that carry the `network` prerequisite
  (`policy.download`). `tile.pmtiles.describe` reads `path_or_url` through it too.
- `carto-data`: `ColumnInfo`, `TablePage`, `TableRow`, `JoinSummary`, `RasterInfo`,
  `VectorInfo` and `VectorLayerInfo` derive `Serialize`, and so does
  `carto_session::LayerSchema`. A CRS is written as its authority string. `CellValue`
  serializes as a plain JSON scalar.

### Behaviour by row (invoke results)

| Row | Result | Policy |
|-----|--------|--------|
| `data.file.import`, `data.vector.import`, `data.raster.import` | the new `LayerSummary` (`layer.tree.list` row), or the retry object | runs as asked |
| `data.raster_url.import`, `tile.pmtiles.import` | the same | `needs_approval policy.download` |
| `tile.xyz.add`, `tile.mvt.add` | the new `LayerSummary`, or the retry object (an inline import job; no tile fetched) | `needs_approval policy.download` |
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
| `asset.file.list`, `tile.pmtiles.describe` | `[AssetInfo]`, `PmtilesInfo` (a local archive; a remote one is `validation_error format` at `/path_or_url`, pointing at `tile.pmtiles.import`) | inspect |

"Derived SQL layers" in the issue title is served by computed columns
(`data.column.add`/`set`) and joins. The manifest has no derived-layer row, so none was
added. The M4 catalog (`data.catalog.query`) stayed `unavailable`; #51 later retired that
row for the implemented `catalog.dataset.query`, `catalog.dataset.describe` and
`catalog.acquisition.preview` inspections (ADR 0014).

## Verification

The takeover fix is rebased on `8cc37c1`. Current-source checks are recorded below; the
older receipts describe their original source commits, not the current merge gate.

### Integrated checks on main `3dfa909e` plus #598 `e48a718d`

PR #597 is temporarily stacked on the verified style adapter head `e48a718d` for the
598 → 597 → 624 merge train. Integration retains the terrain/style/data handler lists,
step rows and preparers; scoped join values; style/raster/bulk-label inverses; terrain's
special restore preparer and invalidation; and join rollback cleanup. ADR 0012 retains
all three adapter amendments.

Strict workspace Clippy, formatting and both schema `--check` commands pass.
`CARTO_REQUIRE_GPU=1 cargo test --workspace --no-fail-fast`: **70 suites, 1,690 passed,
zero failed, eight ignored**. The existing mixed terrain/style/bulk-label regression now
also includes a computed column and a two-column join, and checks exact table-page
restoration in the same compensation transaction. Join repeated-revert and private
pinning regressions pass on this combined source.

Logs: `/tmp/codex-505-integrated-clippy.log`, `/tmp/codex-505-integrated-schema-check.log`,
`/tmp/codex-505-integrated-tests.log`. Exact-current-main local CI and the native handoff
remain pending; this receipt does not claim them.

### Historical takeover checks on `8cc37c1`

- `cargo fmt --all --check`: passed.
- `cargo clippy --workspace --all-targets -- -D warnings`: passed.
- Both `carto-session` capability and `carto-core` schema generators with `--check`:
  passed. The change-set schema changes only the description of the existing path field.
- `CARTO_REQUIRE_GPU=1 cargo test --workspace --no-fail-fast`: 69 suites, **1,594 passed,
  zero failed, eight ignored**. The session suite has 495 passed and three ignored.
- The first takeover workspace run exposed the new multi-column repeated-revert
  regression after Undo. Ordering the digest list by the pinned destination names fixed
  it; the final full run above includes that regression and both new contract tests.
- Logs: `/tmp/codex-505-clippy-final.log`, `/tmp/codex-505-schema-final.log`,
  `/tmp/codex-505-tests-final.log`. No new app build or GUI check is claimed for this delta.
  Exact-current-main merge CI and the PR's native join handoff remain pending.

### Historical checks on `d9a1b6f`

After review fix 2, from `engine/`, on `88129e1`: `cargo fmt --all --check` and
`cargo clippy --workspace --all-targets -- -D warnings` clean; `cargo test --workspace
--no-fail-fast` 69 suites, **1592 passed, 0 failed, 8 ignored**; `cargo run -p
carto-session --example capabilities -- --check` and `cargo run -p carto-core --example
schemas -- --check` up to date (only the two `data.database.*` session bindings changed in
`schemas/capabilities.json`). `make bindings`, `make app` (`BUILD SUCCEEDED`) and `make
app-test` ran because tests under `carto-ffi` and `app/Tests` changed: `BUILD SUCCEEDED`, and
`TEST SUCCEEDED` with 138 tests in 22 suites plus 282 tests in 44 suites passing.
`app/Tests/JobObserverTests.swift` now reads only the export jobs, because the fixture's
import is a job too.
The fix 2 CLI smoke is in the CLI section below.

After review fix 1, from `engine/`: `cargo fmt --all --check` and `cargo clippy --workspace
--all-targets -- -D warnings` clean; `cargo test --workspace --no-fail-fast` 69 suites,
1587 passed, 0 failed, 8 ignored; both schema `--check`s up to date. CLI (package
`/tmp/f505r1.bcarto`): `tile.xyz.add` with `--idempotency-key x1` and its approval is
`success` revision 3; the same call in a second process is `success` revision 3 with
`{"layer_id": <same>, "job_id", "existing": true}` (found through the job journal), and
`layer.tree.list` shows one `Base`. `tile.pmtiles.describe` of an `https://` archive and
`data.vector.import` of `PG:host=…` are `validation_error format`. Render and SVG export
of the 110m countries in EPSG:8857 are unchanged (1600×1000, inspected).

The first round, from `engine/`:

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
  `archive(dir)` builder. Review fix 1 changed the XYZ and MVT tests to assert one layer
  and `existing: true` on a retried key, and added
  `tile_pmtiles_describe_refuses_remote_archives_without_fetching` (a loopback URL and a
  `/vsicurl/` path are `validation_error format` at `/path_or_url`; the server counts zero
  requests) and `tile_pmtiles_import_retry_reads_nothing_again` (the retry succeeds after
  the local archive is deleted, while a new key fails; a remote retry makes no request).
  `data_raster_import_matches_session_and_retries_by_key` now retries after the file was
  moved, and the raster URL test retries after its server was dropped. With the
  `existing_job` check disabled, the PMTiles and raster tests fail.
- `changeset::data_step_tests`:
  - `column_add_and_join_steps_commit_revert_and_undo`: `begin` imports nothing, commit is
    one undo step and one event, undo and redo work, revert removes each column once, and
    undoing the revert restores the values.
  - `an_edited_added_column_is_a_revert_conflict`: a user edit since commit gives
    `value_changed`, and after the user undoes the edit the revert goes through.
  - `data_steps_refuse_what_their_direct_calls_refuse`: `data.column.remove` and
    `data.column.set` are refused at `/steps/0/operation` (`enum`), a smuggled statement is
    refused at `/steps/0/arguments/expression` (`format`), and a locked layer is refused
    (`Locked`, also when its expression is bad: the lock is checked first, as invoke does).
  - `a_join_revert_ignores_edits_of_other_columns`: the join step's path is
    `/columns`; an edit of a joined value is `value_changed`, while an
    added column and an edit of another column do not block the revert, which removes only
    the joined columns. The takeover extends it with an unrelated precommit column,
    a `/columns` precondition assertion, and Undo of the revert followed by another
    revert. `two_join_steps_on_one_layer_are_duplicate_columns_targets` verifies one
    join per `/columns` value without importing anything.
  - Review fix 2: `a_join_step_commits_the_columns_it_was_begun_with` (stats.csv gains
    `rank` between begin and commit: the step's arguments hold `columns: ["score"]`, the
    commit adds only `score`, and the revert leaves the layer as it was; a pinned column
    the file lost fails the commit with nothing applied),
    `a_step_whose_column_targets_moved_since_begin_is_a_conflict`,
    `a_join_step_refuses_changed_target_names_with_the_same_public_path` (the source
    changes a joined column's spelling without changing the `/columns` path or its
    empty before value; the separately pinned destination list catches it),
    `a_join_step_with_duplicate_file_keys_is_refused_at_begin` (duplicate keys and keys
    that collide after conversion: `begin` refuses with `join_table`'s own message and
    imports nothing) and `a_rolled_back_join_step_leaves_no_snapshot` (a three-step set
    whose third step fails after the join applied leaves no `__carto_join_*` table; a
    committed one keeps its snapshot through undo and redo). With the pinning or the
    snapshot drop disabled, the first and last fail.
- `database_files::tests::a_query_makes_no_file_and_the_table_is_the_stem`.
- `import_job_tests::import_jobs_return_the_recorded_job_for_a_retried_key` (`lib.rs`):
  the record's kind, operation id, label, stage and result; a failed import is recorded
  failed and is not rerun under its key; the plain calls record one unkeyed completed job
  each under the row id (review fix 2).
- Tests that assert export-only job lists now leave out the fixture's own import by
  `operation_id` (review fix 2): `jobs/tests.rs`, `job_journal/tests.rs`,
  `capabilities::adapters::agent::tests::context_reports_running_jobs` (the card says
  "1 finished"), `carto-ffi/src/jobs/tests.rs` (the admission hook is asked twice, import
  and export) and `carto-cli` `jobs.rs` / `tests/jobs.rs` (the fixture's import is made in
  a fresh session or journals under another root).

**What the cancel coverage is.** These rows are not cancellable (`cancellable: false`;
inline import jobs run to the end under the engine lock). The only cancel evidence is
that `cancel_job` on a finished inline import job is `false` and changes nothing. That
is the correct answer for these rows, not a state-equivalence check of a cancelled
import: no test cancels an import mid-run, because none can be.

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

Review fix 2 (package `/tmp/f505r2.bcarto`, EPSG:8857, `CARTO_JOB_JOURNAL_DIR` a scratch
directory), from `engine/` with `target/debug/carto`:

- `new`, `add` of the 110m countries, `render` (1600×1000, inspected: the Equal Earth world
  map) and `export -o …svg` (1600×1000) as before. `job list` then shows
  `import completed Import ne_110m_admin_0_countries.geojson commit 0/?` and the SVG
  export: the plain `add` is a journaled import job now.
- `changeset apply --dry-run` of a `data.join.apply` step on a CSV `code,score` with
  `columns` omitted historically recorded path `/columns/{score}` and arguments
  `columns: ["score"]`. The takeover fix now records `/columns`.
  Without `--dry-run` it is `committed`.
- The same step on a CSV with the key `France` twice is refused at once (`failed`, "the
  file key “code” has duplicate values after conversion to the layer key type; make the
  file key unique before joining", the direct call's message). Nothing was prepared.
- `carto sql --db <missing>.duckdb "SELECT 1"` fails with "no database file at …" and
  makes no file. `carto import <countries> --db x.duckdb` imports 177 rows into
  `ne_110m_admin_0_countries`. `carto sql` and `data.database.query` on it both return
  `{"n":177}`.
- `data.vector.import --idempotency-key r2k1`, run twice in two processes, gives one
  layer. The second call returns `success` revision 3 with
  `{"layer_id": <same>, "job_id", "existing": true}`.

The change-set ledger lives in session memory. A revert in a second CLI process therefore
finds no record, which is the #44 design. Revert is covered in-process by the change-set
tests above.

## Deviations from the shared contract

Everything below is in the ADR 0012 #505 block too.

- **Plain imports are jobs (conformed in review fix 2).** `import_vector`, `import_file`
  and `add_prepared_pmtiles` delegate with `JobRequest::default()`. This is no longer a
  deviation, but it changes what users see: `carto job list` and `Engine.job_list` list
  finished imports; a #325 admission hook is asked for every import and an inline hold is
  refused (the app installs no hook today); the agent card counts finished imports
  ("N finished") and lists them only under `agent.context.list section=jobs`; and
  unkeyed import records share the 64-record terminal ring with keyed exports, so enough
  imports evict a keyed record (#604).
- **`prepare_join_table` has the #44 signature (conformed in review fix 2).** It returns
  `Result<Option<Box<dyn Command>>, SessionError>`; the joined names come out of band from
  `Session::join_targets`.
- **Join step path conformed in takeover.** `data.join.apply` records `/columns`.
  The ledger privately holds the resolved destination names, so its before/after values
  and conflict checks still cover only the joined columns. A re-prepared join that would
  write other destination names is refused even though the public path stays `/columns`.
  Two joins on one layer in one change-set are refused as `duplicate_target`: one step
  per `/columns` value.
- **`tile.pmtiles.describe` is local-only.** This changes the behaviour of the row #321
  declared (`path_or_url` → `PmtilesInfo`, an inspection with no network prerequisite). An
  `http(s)` URL or a GDAL network path is refused with `validation_error format` at
  `/path_or_url`, and the row's argument doc says so. Remote PMTiles inspection is now only
  reachable through `tile.pmtiles.import`, which asks first. The user's own
  `carto tiles info` and `Engine.tiles_info` still read URLs.
- **`tile.xyz.add` and `tile.mvt.add` are inline import jobs** (`add_tile_layer_job`,
  `add_vector_tile_layer_job`; the contract lists only the three import `*_job` methods),
  so that a retried key adds no second layer, as Task 1 requires. They contact no server.
- **`data.column.set` and `data.column.remove` are not change-set steps.** The remove is
  a staged destructive edit. The set's prior value is a whole column, which the
  value-based revert cannot carry (its History undo restores it). See #595.
- **`Arguments::local_path` is a new argument check.** A remote `path` gets
  `validation_error format` (an existing code).
- **`table.page.query` sort errors:** an unknown sort column or the geometry is `enum` at
  `/sort`, and a malformed sort is `format`.
- **Task 3 warnings and estimates:** imports return no warnings or estimates, because the
  engine has none today (an assumed source CRS is silent). Object ids are returned, and
  join diagnostics are preserved in `JoinSummary`. The diagnostics channel is #605.
- **`carto sql` on a missing database file** is now refused instead of making an empty
  file, because the CLI and the row share `query_database`.
- `#555`: the open CTE-visibility questions in `check_reads` are unchanged. Every SQL
  argument here goes through that guard as it is.

## Native check

None needed. `FieldCalculatorSheet`, `JoinTableSheet`, `TileLayerSheet` and the import
paths are unchanged. Native, CLI and agent state equivalence is shown by the Rust tests
that compare direct `Session` calls with `invoke`, and by the CLI smoke above. Nothing in
this issue needs the GUI, a model, Metal or the network.

## Deferred

- A snapshot-based change-set revert for `data.column.set` (#595, owner decision).
- Keyed job records evicted by unkeyed import jobs (#604).
- A row cap for `data.database.query` and import warnings for the agent (#605).
