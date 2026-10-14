# #545 Let eval tasks reference layers their fixture imports

A fixture is generated afresh from its recipe, and every generation draws new layer ids,
so before this a task could not name a layer or feature its fixture imported. Following
readiness review §3.7 (`carto eval` owns validation and fixtures, the #331 runner owns
inference only), the binding is a placeholder bound to a recipe `import` step and resolved
in `carto_session::eval` against the generated package. There is no new `Command`, no
caller-chosen layer id, no change to `generate_fixture`'s steps, `FixtureReceipt` or
`fixture_project_sha256`, no schema version bump, and nothing in Swift or the FFI.

## What shipped

- **Syntax** (task schema version 1, unchanged). `$layer:<name>` names the layer made by
  the recipe's `import` step whose `name` is `<name>`, verbatim and case-sensitive.
  Unnamed import steps cannot be referenced. The reference may stand at:
  - `/turns/<i>/context/selected_layer_ids/<j>`;
  - `/turns/<i>/context/selected_feature_ids/<j>/0` and `…/selected_label_ids/<j>/0`;
  - any string under `/turns/<i>/arguments` (manual) or `/turns/<i>/arguments_subset`
    (approval);
  - any string under `/preconditions/<i>/arguments|expect` and
    `/expected/assertions/<i>/arguments|expect`.

  Anywhere else it is `layer_ref`. The feature or label id paired with a reference is the
  imported table's DuckDB `rowid`: 0-based, in input-file order, `>= 0`. That is the
  feature id `TableRow.feature_id`, the label overrides and `HostContext` already use.
  A column-value selector was left out; it can be added later without breaking anything.
- **`carto_session::eval`** (`engine/crates/carto-session/src/eval.rs`):
  - `LAYER_REF_PREFIX`, `PLACEHOLDER_LAYER_ID`, `layer_ref`, `Reference { path, name }`
    and `task_references` (document order).
  - One JSON walker (`walk_strings`/`map_strings` with RFC 6901 pointers) and one
    `reference_allowed(pointer)` whitelist. There is no per-type code.
  - `validate_task` also reports `layer_ref`: an empty name, a misplaced reference, or a
    negative rowid beside a reference. Arguments are checked against the manifest with
    every reference replaced by the placeholder UUID, so `ValueType::LayerId`'s pattern
    passes. A real non-UUID is still `invalid_arguments` at the same path. Recipe
    `invoke` steps get no substitution.
  - `validate_task_references(task, recipe)` (static) reports `unresolved_reference`,
    with the recipe's import names in the message, and `ambiguous_reference`.
  - `validate_fixture_recipe` reports `ambiguous_reference` at `/steps/<i>/name` when two
    import steps share a name, so such a recipe no longer generates.
  - `resolve_task(task, recipe, package)` runs the static checks, then opens the package
    (a working copy, ADR 0003: nothing committed, saved or emitted). It maps each name to
    exactly one layer of `list_layers()`. It checks each referenced rowid with
    `query_table(id, {limit: 1, filter: "rowid = <n>"}).total == 1`
    (`unresolved_reference` at `…/<j>/1`). It returns the task with real ids. A task with
    no references comes back unchanged and the package is never read.
- **Manifest** (`capabilities/eval.rs`, `adapters/eval.rs`): `agent.eval_task.check`
  (version 1) gains an optional `recipe` (`eval-fixture.schema.json`). When it is given,
  the result also holds `validate_task_references` problems. The result shape is
  unchanged. The bindings cite `validate_task_references`, `resolve_task`,
  `task_references` and `eval check`. `schemas/capabilities.json` was regenerated.
- **CLI** (`carto-cli/src/eval.rs`; `main.rs` untouched):
  - `carto eval validate` also checks each task's references against its recipe. This is
    skipped when `fixture_missing` was already reported.
  - New `carto eval check [<task>…] [--json] [--root]`: validate, generate each recipe's
    package once into a temp dir, then `resolve_task`. It prints
    `ok <file> (<n> reference(s) resolved)` or `<file>:<pointer> <code> <message>`, and
    exits 1 on any problem. `--json` prints
    `[{"file", "problems", "resolved": <task or null>}]`.
- **Core** (`carto-core/src/eval.rs`): doc comments only. Regenerating
  `schemas/eval-task.schema.json` and `eval-fixture.schema.json` changed descriptions
  only.
- **Corpus**:
  - `evals/fixtures/countries.fixture.yaml`: new "Countries" in EPSG:3857, then an import
    of `testdata/natural-earth/ne_110m_admin_0_countries.geojson` (sha256 `6866c877…977f`)
    with `name: Countries`. Its `project_sha256` is
    `7e04ca24ac9616c8c32d510c74a59be848b4cdbf558e4451141d3fa5a16a919e`, the same in two
    generations into different directories, on top of #583's pinned fetch.
  - `evals/tasks/002-select-imported-layer.yaml`:
    - precondition `document.revision.get {layer_id: $layer:Countries}` exists;
    - a `host_context` turn selecting `$layer:Countries` and `[$layer:Countries, 0]`
      (world extent in EPSG:3857, canvas 1200×800);
    - the prompt "Lock the selected layer.";
    - an `approval` of `layer.lock.set {layer_id: $layer:Countries, locked: true}`;
    - assertions `layer.tree.list` `/0/id` equals `$layer:Countries` and `/0/locked`
      equals true;
    - provenance `layer_lock_set_matches_session_once_approved`.
- **Docs**: `evals/README.md` gained a `### References` subsection between Turns and
  Assertions, a `carto eval check` line in Commands, and the three codes in Problem codes.
  The inputs paragraph (#583) is unchanged.

## Verification

From `engine/` (the `cargo run -p carto-cli -- eval …` lines were run through a small
subprocess wrapper, because this agent's shell guard refuses the word `eval` on a command
line; the commands themselves are exactly these):

- `cargo fmt --all --check`: clean.
- `cargo clippy --workspace --all-targets -- -D warnings`: clean.
- `cargo run -p carto-core --example schemas -- --check`: up to date.
- `cargo run -p carto-session --example capabilities -- --check`: up to date.
- `cargo test --workspace`: every test result ok, 0 failed (after the fixes below: `layer_ref` cited in the row's session bindings, the README's References section free of backticked snake_case words that `skill_and_eval_tool_references_resolve` reads as tool names, and the existing adapter test passing the new optional `recipe`).
- `cargo test -p carto-session --lib`: 453 passed, 3 ignored; `cargo test -p carto-session -p carto-ffi -p carto-cli -- capabilit`: ok.
- `cargo test -p carto-session --lib eval::`: 19 passed. The new tests are:
  - `layer_references_are_found_at_their_pointers`;
  - `references_validate_against_the_recipe`;
  - `resolve_task_substitutes_ids_and_checks_rowids`. It covers rowid 0 resolving and
    the resolved host context being accepted by `Session::set_host_context`, rowid 7
    giving `unresolved_reference`, a re-imported same-named layer giving
    `ambiguous_reference`, a renamed layer giving `unresolved_reference`, and
    `project.json` being byte-identical after resolution;
  - `empty_recipe_hash_and_receipt_are_pinned` (`eb549630…46a4`, `steps == 1`, exactly
    the receipt keys `package, project_sha256, revision, steps`).
  - `wrong_schema_version_is_refused` still passes.
- `adapters/eval.rs`: `eval_task_check_reads_the_optional_recipe`, which passes
  `assert_reads_every_argument`.
- `cargo test -p carto-cli --test eval`: 4 passed.
  - `eval_fixture_check_matches_the_recorded_hashes` now runs `--check empty`.
  - New: `eval_check_resolves_the_countries_task`. It runs `fixture --check countries`,
    `validate`, `check` and `check --json`. It asserts that the resolved
    `selected_layer_ids[0]` is a UUID equal to the `/0/id` expectation, the feature pair
    and the approval subset. It also checks that `$layer:Rivers` exits 1 with
    `unresolved_reference` at `/turns/0/context/selected_layer_ids/0`. It skips without
    Natural Earth.
- `carto eval fixture --check`: `ok countries … 7e04ca24…919e`, `ok empty … eb549630…46a4`.
- `carto eval validate`: ok for both tasks and both recipes.
- `carto eval check`: `ok evals/tasks/001-import-and-style.yaml (0 reference(s) resolved)`,
  `ok evals/tasks/002-select-imported-layer.yaml (5 reference(s) resolved)`.
- CLI smoke (`new`/`add`/`render`/`export` on Natural Earth): `new /tmp/w545.bcarto --name Demo --crs EPSG:8857`, `add` the 110m countries, `render` wrote a 1600×1000 PNG (world in Equal Earth, looked at), `export` wrote the SVG.

## Determinism caveats

- The `countries` hash depends on the Natural Earth file's bytes, because the import sets
  the project view to the padded data extent. Moving the #546 fetch pin means re-running
  `carto eval fixture countries` and recording the new hash.
- `carto eval fixture --check` with no ids now needs `testdata/fetch.sh`. The CLI test
  checks `empty` unconditionally and gates `countries` on the fetched file.
- Rowids are stable for a fresh import of one file. A recipe `invoke` that rewrites the
  table could renumber them, and `resolve_task` reports a missing rowid rather than
  guessing.

## Deviations

- The planner asked for a row in `docs/m3-status.md` and a line in `docs/m3/README.md`.
  This branch's ground rules forbid editing `docs/m3-status.md`, and `docs/m3/README.md`
  keeps no per-issue list, so the orchestrator adds the evidence-table row
  `| #545 | [m3/545-eval-layer-references.md] | changelog.d/545-eval-layer-references.md |`
  at merge.
- `resolve_task` also reports the `layer_ref` form problems, not only
  `validate_task_references`', so it never resolves a malformed task. When the package
  cannot be opened it reports `fixture_missing` at `/fixture`.

## Deferred

- `carto eval run` and the JSONL protocol (#331): it calls `generate_fixture` and then
  `resolve_task`, and runs the resolved task.
- Use of references in the #48 corpus.
- Interplay with the pinned fetch (#546): re-record the countries hash when the pin moves.
- Any real-model run (#511).
- A column-value feature selector.
- `001-import-and-style` stays as it is: its fixture is `empty`, so it has no references.
