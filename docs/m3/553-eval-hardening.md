# #553 Harden eval fixture overwrite, host_context record and approval checks

These are follow-ups from the review of PR #548 (#498). Everything is engine-side, in
`carto_session::eval` (`engine/crates/carto-session/src/eval.rs`). Validation and fixture
preparation belong to `carto eval` (Rust), and the #331 runner owns inference only, so all
of these checks live in the engine and none in the runner. Nothing changed in the FFI,
Swift or CLI code, there is no new manifest row, and the task schema version is still 1.

## What shipped

- **Approval scopes follow the policy.** An `approval` turn validates only when its scope
  is a row that is `implemented` and that `policy::rule_for(row)` returns
  `Rule::Approve { .. }` for. `rule_for` is the only source of this rule: it already
  covers `PROTECTION_ROWS`, `Prerequisite::UserConsent`/`Network`, the free
  `settings_change` verbs and objects, and the `host_mediated` allowance, so `eval.rs`
  keeps no list of effects of its own. Every other scope is reported as `approval_scope`
  at `/turns/<i>/scope`, and the message names the row and the reason:
  - an unknown id (same text as before);
  - a pending-adapter row (names its owner), a host-only row, or an unavailable row (names
    its milestone): "cannot be invoked, so no needs_approval outcome can name it";
  - a row the policy allows: "`<id>` is `<effect>` and runs without approval; …
    `carto capability check <package> <id>` previews the decision";
  - `capability.registry.run`: its own row is `Allow`, and the policy stages the row it
    dispatches, so the message says "name the row it dispatches".
- **The host context record converts.** The new `check_host_context_record` runs from the
  `host_context` turn. It reports a `schema` problem when `view_extent` is missing, or is
  not finite with `min_x < max_x && min_y < max_y` (the predicate is written out, because
  `Bbox::is_valid` does not check all four values for finiteness). It also reports one
  when `canvas_size` is missing, or has zero width or height (that last case was already
  checked). The new public
  `host_context_from_record(record, document_id, revision) -> Result<HostContext,
  ValidationReport>` runs the same check at path `""` and then builds #323's
  `HostContext`. It uses the session's document id and revision only where the record
  leaves them out. The field types of `HostContextRecord` are unchanged. Its doc comment
  now says validation requires the extent and the canvas size, and
  `schemas/eval-task.schema.json` changes in description text only.

  The `host_context` turn also reports `schema` at `/turns/<i>/context/document_id`
  when the record names a `document_id` (review fix, attempt 1).
  `Session::set_host_context` refuses a context for another document, and a fixture's
  document id is new on every generation, so no id a task can name would ever be
  accepted. With this check, a record that `validate_task` accepts converts *and*
  `set_host_context` accepts it for the session it runs in. A record's own `revision` is
  still allowed and kept, because `set_host_context` does not check it. The pure
  conversion still prefers a record's `document_id` when one is present. The contract
  says so too, and no validated record carries one.
- **Fixture generation is atomic.** `generate_fixture` no longer runs
  `remove_dir_all(out)`. It now does this:
  1. It saves the package with `Session::save_package` into
     `<out's parent>/.carto-fixture-<random>/<out file name>`, a `tempfile` staging
     directory.
  2. If `out` already exists as a package, it swaps the new one in with
     `package_io::exchange` (`renameatx_np(RENAME_SWAP)`, now `pub(crate)`). If `out` does
     not exist, it renames the new package in.
  3. Dropping the staging directory removes the old package with it.

  An existing path at `out` that is not a package is still refused. If anything fails
  before the swap, `out` is left byte-for-byte unchanged and the staging directory cleans
  itself up. A missing parent directory of `out` is created first, as
  `Session::save_package` did before (review fix, attempt 1). Without it,
  `agent.eval_fixture.run` with an `out` in a new directory would have failed where it
  used to work. A private `fault` module adds a seam for tests: under `cfg(test)` it is a
  thread-local failpoint, and in other builds it is an inlined `Ok(())`. It can fail the
  generation after `save_package` has written the complete new package into staging
  (`Stage::Saved`), or just before the swap (`Stage::Swap`). The tests use it to reach
  failures after staging, which no input can trigger on demand over an existing package. `fixture_project_sha256` is unchanged, so `empty.fixture.yaml` keeps
  `eb549630c4dbd92b186c03573ae934999fb2ddde7bae44733c1eb6ee7b0b46a4`. `.gitignore`
  ignores `evals/fixtures/.carto-*/`.
- **Docs.** The module documentation of `eval.rs` and `evals/README.md` are updated:
  - the `approval` example scope is now `layer.lock.set` with `arguments_subset: {locked:
    true}`;
  - the scope rule is stated;
  - the extent and the canvas size are required;
  - feature and label ids are `[layer_id, feature_id]` pairs, never objects;
  - regeneration is atomic;
  - the problem codes paragraph is extended.

  The README now holds the #498 contract wording on FeatureRef objects and on approval
  scopes, which replaces the text in the #498 issue; the issue bodies are not edited.
- **Capability surface test.** `capabilities/tests.rs` `EXCLUDED` gains one entry:
  `host_context_from_record` is the runner's conversion, and the operation it feeds is
  `Session.set_host_context`, which the `host.context.set` row cites. Without this entry,
  `session_methods_have_rows` would require a row for it. No row or manifest JSON changed.

## Tests (carto-session, `eval::tests`)

- `arguments_pointers_images_approvals_and_budgets_are_checked`: the two existing
  `approval_scope` cases stay. The test gains `layer.lock.set` (valid) and
  `layer.opacity.set` (pending, `approval_scope`).
- `approval_scopes_follow_the_policy`:
  - `layer.lock.set` and `agent.eval_fixture.run` validate;
  - `layer.opacity.set`, `layer.tree.remove`, `host.document.open`,
    `capability.registry.run` and `layer.tree.list` are each `approval_scope`, and each
    message names the row;
  - over every `capabilities::manifest()` row, a one-turn task validates exactly when the
    row is `Implemented` and `rule_for` returns `Approve`. The test asserts "is Approve" and
    never a reason code, so #519's `UserConsent` change to the protection rows cannot break
    it.
- `a_validated_host_context_turn_converts`:
  - a complete record validates and converts;
  - the converted record serialises to the record's JSON with the two identity fields
    filled in, and `Session::new("x").set_host_context` accepts it;
  - a record that names its own `revision` (41) validates. It converts with that
    revision, and the session accepts it and keeps 41;
  - a record that also names a `document_id` fails `validate_task` with `schema` at
    `/turns/0/context/document_id`. The pure conversion keeps the record's id, and
    `set_host_context` then refuses it. That refusal is the reason validation rejects the
    record;
  - a missing extent, a degenerate one (`max_x == min_x`), an infinite one, a NaN one, a
    missing canvas or a zero-width canvas each fail `validate_task` at
    `/turns/0/context/<field>`, and fail `host_context_from_record` at `/<field>`, both with
    code `schema`.
- `a_failure_after_staging_keeps_the_existing_package` (review fix, attempt 1). These are
  the failed-save cases: each one fails after the `.carto-fixture-*` directory exists.
  - Over an existing package, the fault seam fails the generation at `Stage::Saved`
    (after `save_package` wrote the complete new package into staging) and then at
    `Stage::Swap` (just before `package_io::exchange`). After each, every file under `out`
    (including the database) is byte-identical to before. No `.carto-fixture-*` directory
    remains, and the package still opens with its one layer. Without a fault, the same
    recipe then replaces the package.
  - A real `Session::save_package` failure inside staging: the `out` file name is 257
    bytes long. The staging directory is created, and the save's final rename fails with
    `ENAMETOOLONG`. The error says `saving …`, no staging directory remains, and nothing
    else is created beside the existing package.
- `generate_fixture_creates_a_missing_parent` (review fix, attempt 1): `out` is
  `new/deeper/square.bcarto` under an empty temp directory. Generation succeeds, the
  receipt's hash matches the package, and no staging directory remains.
- `a_failed_generation_before_staging_keeps_the_existing_package` (renamed from
  `a_failed_save_keeps_the_existing_package`). None of these cases reaches
  `save_package`:
  - (a) a recipe whose third step fails, run over an existing package: the error is
    returned and `project.json` keeps its bytes;
  - (b) the parent directory set to `0o555` (this case is skipped under euid 0): the
    staging directory cannot be created. Generation fails, `project.json` keeps its
    bytes, the package still opens, and no `.carto-fixture-*` directory is left. The old
    `remove_dir_all` code would have emptied `out` here. Once the parent is writable
    again, the same recipe replaces the package;
  - (c) `out` under a regular file: generation fails and nothing is created.
- `generate_fixture_is_reproducible_and_opens` still passes, and its "again" branch now
  exercises the swap.

## Verification (2026-10-14, macOS 27.0.1, M3 Max)

All of these were run from `engine/`:

| Command | Result |
|---|---|
| `cargo fmt --all --check` | clean |
| `cargo clippy --workspace --all-targets -- -D warnings` | clean |
| `cargo test -p carto-session --lib eval::` | 13 passed |
| `cargo test -p carto-session policy` | 14 passed |
| `cargo test -p carto-session -p carto-cli -- capabilit` | 52 + 2 + 1 passed |
| `cargo test -p carto-cli --test eval` | 3 passed |
| `cargo run -p carto-cli -- eval fixture --check` | `ok empty project_sha256 eb549630c4dbd92b186c03573ae934999fb2ddde7bae44733c1eb6ee7b0b46a4` |
| `cargo run -p carto-cli -- eval validate` | `ok` for 001 and the empty recipe |
| `cargo run -p carto-core --example schemas -- --check` | up to date |
| `cargo run -p carto-session --example capabilities -- --check` | up to date |
| `cargo test --workspace` | after rebasing on a3f0d48, all 69 test binaries passed. One earlier run, before the rebase, timed out `terrain_render::tests::ordinary_model_commands_cancel_obsolete_work_at_the_command_boundary` ("controller operation deadlocked: Timeout") while a runaway scratch process was loading the disk. That test passed alone and in the full rerun, and it is unrelated to `eval.rs`. |

**CLI checks.**

- Validating a scratch task with a degenerate, canvas-less `host_context` and approval
  scopes `layer.opacity.set`, `capability.registry.run` and `layer.lock.set` (run as
  `carto eval validate --root .. <file>`) printed four problems and exited 1:
  - `/turns/1/context/view_extent schema`
  - `/turns/1/context/canvas_size schema`
  - `/turns/2/scope approval_scope` for `layer.opacity.set`, naming #326
  - `/turns/3/scope approval_scope` for `capability.registry.run`, saying to name the row
    it dispatches

  `layer.lock.set` raised no problem.
- Running `carto eval fixture empty --out <dir>` twice wrote the same hash both times and
  left no `.carto-fixture-*` directory.

**CLI smoke.** `new` (EPSG:8857), `add` of `ne_110m_admin_0_countries.geojson`, `render`
(1600×1000 PNG, inspected) and `export` (SVG) all succeeded.

**Review fix, attempt 1 (2026-10-14).** These results are from the same machine, run from
`engine/`, on `a3f0d48` plus this branch:

| Command | Result |
|---|---|
| `cargo fmt --all --check` | clean |
| `cargo clippy --workspace --all-targets -- -D warnings` | clean |
| `cargo test -p carto-session --lib eval::` | 15 passed: the 13 from before, with one renamed, plus `a_failure_after_staging_keeps_the_existing_package` and `generate_fixture_creates_a_missing_parent` |
| `cargo test --workspace` | all 69 test binaries passed, none failed |
| `make schemas` / `cargo run -p carto-core --example schemas -- --check` | `eval-task.schema.json`: description text only (`HostContextRecord` and its `document_id`); up to date after |
| `cargo run -p carto-session --example capabilities -- --check` | up to date (no manifest change) |
| `cargo test -p carto-cli --test eval` | 3 passed |
| `carto eval fixture --check` | `ok empty project_sha256 eb549630c4dbd92b186c03573ae934999fb2ddde7bae44733c1eb6ee7b0b46a4` |
| `carto eval validate` | `ok` for 001 and the empty recipe |
| CLI smoke (new/add/render/export) | succeeded; I looked at the 1600×1000 PNG |

## Deferred

- Placeholder layer ids that exist only after fixture generation are #545's.
  `check_host_context_record` and `host_context_from_record` are kept as separate functions
  so that #545 can resolve placeholders before them.
- `carto eval run` and the runner's use of `host_context_from_record` are #331's.
- The swap uses macOS `renameatx_np`. As in `package_io::exchange`, there is no non-macOS
  fallback: the engine targets macOS 27 only.
