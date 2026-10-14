# #498 Eval task schema v1, validation and fixture generation: evidence

Branch `issue-498-eval-task-schema`, from `origin/main` 1c928cb, rebased onto 5c69da2. Rust, schemas and
`evals/` only; no Swift, no FFI export (so no `make bindings`/`make app`), no `ci.yml`
step (the carto-cli integration test runs in CI and local CI as it is).

## What shipped

- `carto-core/src/eval.rs`: the documents as serde + `JsonSchema` types, all
  `deny_unknown_fields`: `EVAL_TASK_SCHEMA_VERSION = 1`, `EvalTask`, `Input`, `Turn`
  (`prompt | host_context | manual | approval`), `HostContextRecord`, `ApprovalAnswer`,
  `Assertion` (`engine | file | image`), `Expectation` (`equals | count | exists |
  contains`), `ImageMetric` (`dssim`), `Expected`, `ExpectedOutcome` (`completed |
  clarification | proposal | refused | unavailable`), `Budgets`, `Provenance`
  (`conformance | cli_recipe`), `FixtureRecipe`, `RecipeStep` (`new | import | invoke`).
  `schema::eval_task()` / `schema::eval_fixture()` and two more `schema::FILES` rows:
  `schemas/eval-task.schema.json`, `schemas/eval-fixture.schema.json` (listed in
  `schemas/README.md`).
- `carto-session/src/eval.rs` (`pub mod eval;` appended at the end of `lib.rs`):
  `validate_task`, `validate_fixture_recipe`, `parse_task`, `parse_fixture_recipe`
  (version first, then the generated JSON Schema with pointer-located `schema` problems,
  then serde), `generate_fixture`, `fixture_project_sha256`; `ValidationReport`,
  `EvalProblem {path, code, message}`, `FixtureReceipt {package, project_sha256,
  revision, steps}`. Codes: `schema_version`, `schema`, `unknown_operation`,
  `not_inspection`, `operation_unavailable` (owner or milestone in the message, plus
  `carto capability list --state implemented`), `invalid_arguments`, `pointer`,
  `fixture_missing`, `fixture_hash`, `input_missing`, `input_checksum`,
  `reference_missing`, `threshold`, `approval_scope`, `budget`. No YAML in the session
  crate.
- Manifest (`capabilities/eval.rs`, handlers in `capabilities/adapters/eval.rs`, schema
  arms in `registry::schema_file`): `agent.eval_task.check` (inspect, implemented, `task`
  json `eval-task.schema.json`, optional `root` path → ValidationReport) and
  `agent.eval_fixture.run` (action, `file_overwrite`, prerequisite `file_write`, not
  undoable, `recipe` json `eval-fixture.schema.json`, `out` path, optional `root` →
  FixtureReceipt; returns an explicit `success` since the open document's revision does
  not move). Matrix (on main 5c69da2): 187 operations, implemented 11, pending-adapter 147, host-only 22,
  unavailable 7. `capabilities/tests.rs` is unchanged.
- `carto-cli/src/eval.rs` (+ `serde_yaml_ng = "0.10"`, `tempfile` as a normal
  dependency): `carto eval validate [<file>…] [--json] [--root]` and `carto eval fixture
  [<id>…] [--out <dir>] [--check] [--root]`. `mod eval;`, the `Eval` variant and its
  match arm sit before `capability`/`Capability` in `main.rs`. No `eval run`.
- `evals/fixtures/empty.fixture.yaml` with `project_sha256
  eb549630c4dbd92b186c03573ae934999fb2ddde7bae44733c1eb6ee7b0b46a4`; `.gitignore` ignores
  `evals/fixtures/*.bcarto/`.
- `evals/tasks/001-import-and-style.yaml` rewritten: fixture `empty`, input checksum of
  the fetched countries file, precondition `layer.tree.list` count 0, expected
  `completed` with `layer.tree.list` count 1 and `/0/kind` equals `vector`, budgets
  120 s / 20 calls, provenance `conformance` / `layer_tree_list_matches_session`.
- `evals/README.md`: every field, the three assertion kinds, dssim and the 0.02 golden
  convention, `HostContextRecord` as #323's shape, approvals by operation id, problem
  codes, fixture recipes and the hash definition, where expected values come from
  (conformance tests and recorded CLI recipes; a #511/#48 real-model run is evidence,
  never a source), and the `carto eval run` JSONL protocol version 1 reserved for #331.
  The fixture-pack section is kept.

## Verification (headless, this Mac)

From `engine/`:

| Command | Result |
|---|---|
| `cargo fmt --all --check` | clean |
| `cargo clippy --workspace --all-targets -- -D warnings` | clean |
| `cargo run -p carto-core --example schemas -- --check` | 7 files up to date |
| `cargo run -p carto-session --example capabilities -- --check` | up to date |
| `cargo test -p carto-core eval` | 3 passed |
| `cargo test -p carto-session eval` | 14 passed |
| `cargo test -p carto-session -p carto-ffi -p carto-cli -- capabilit` | all passed (coverage, `cited_tests_and_schemas_exist`, `skill_and_eval_tool_references_resolve`, `pending_rows_are_reported_by_owner`, `cli_subcommands_have_capability_rows`) |
| `cargo test -p carto-cli --test eval` | 3 passed |
| `cargo run -p carto-cli -- eval fixture --check` | `ok empty project_sha256 eb5496…46a4`, exit 0 |
| `cargo run -p carto-cli -- eval validate` | `ok evals/tasks/001-import-and-style.yaml`, `ok evals/fixtures/empty.fixture.yaml`, exit 0 |
| `cargo run -p carto-cli -- capability describe agent.eval_task.check --json` | the row and its argument schema (`task` → embedded `eval-task` schema) |
| `cargo test --workspace --no-fail-fast` | 68 test targets, 1422 passed, 0 failed |

The recorded hash was also computed independently in Python from the generated
`project.json` (drop `document_id`, compact separators, document order): the same
`eb549630…46a4`.

The 001 expectations, as a CLI recipe: copy `evals/fixtures/empty.bcarto`, `carto
capability invoke <pkg> layer.tree.list` → `[]` (the precondition); `carto add <pkg>
../testdata/natural-earth/ne_110m_admin_0_countries.geojson`; `carto capability invoke
<pkg> layer.tree.list` → one layer, kind `vector`.

`carto capability invoke /tmp/x.bcarto agent.eval_task.check --args -` with a task
asserting over `style.simple.get` → `success` with one `operation_unavailable` problem
naming #327.

CLI smoke (new EPSG:8857, add countries, render, export SVG): PNG and SVG written; the PNG
shows the countries in Equal Earth.

## Deferred

- The style assertion of 001 (rule 0's fill colour is SQL): needs `style.simple.get`,
  pending on #327.
- The image assertion of 001 and `golden/001.png` with its render recipe: #174; the
  inspection it renders through, `render.png.render`, is pending on #506.
- `carto eval run` and the JSONL protocol: #331 (documented here, not implemented).
- Corpus authoring ahead of adapters (an `--allow-pending` mode, if wanted): #48.
- Referencing layers a fixture imports (ids are new per generation): filed as #545.
- Pinning the Natural Earth fetch, whose drift fails `input_checksum` on purpose: #546.

## Contract deviations

- `HostContextRecord` follows #323's `HostContext` wire shape instead of the #498 sketch:
  `selected_feature_ids` and `selected_label_ids` are `[layer_id, feature_id]` pairs (not
  `{layer_id, feature_id}` objects and plain strings), `canvas_size` a two-element array,
  `document_id` and `revision` optional (the runner fills them; fixture document ids are
  new per generation), list fields default to empty. A record with both filled in is a
  `HostContext` JSON as #323 defines it.
- The recorded fixture hash also renumbers every remaining UUID (`uuid-1`, …, in order of
  appearance) after dropping `document_id`/`parent_document_id`: without it, any recipe
  with an `import` step would hash differently on each generation (layer ids are fresh).
  For `empty` it changes nothing. Identity fields are removed with order-preserving
  `shift_remove`, so the rest stays in document order.
- `main.rs`: rustfmt sorts `mod` declarations, so `mod eval;` lands after `mod
  capability;`; the `Eval` variant and its match arm are before `Capability` as planned.
- Additive: `parse_task`/`parse_fixture_recipe` free functions (cited in the rows'
  `bindings.session`), `--root` on both CLI subcommands, `#[serde(default)]` on
  `EvalTask.inputs`/`preconditions`.
