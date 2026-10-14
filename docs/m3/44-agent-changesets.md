# #44 Revision-aware agent commits (engine): prepared change-sets, preconditions and compensating commands

Engine lane of #44 (Amendments 2026-10-13). The contract is recorded in ADR 0012,
**Amended 2026-10-14 (#44)**. The app side (mirroring agent commits and reverts into
`NSUndoManager` through `registerEngineUndo`, and the native blue → red → green check) is
#504.

## What shipped

- `engine/crates/carto-core/src/command.rs`: `Transaction` and `Committed` carry
  `operation_id: Option<String>`. `History::transaction_for(project, label, operation_id, f)`
  is `transaction` tagged with an operation id, and `transaction` calls it with `None`.
  Undo and redo of a tagged transaction carry the id. The module doc says an agent
  change-set is one `transaction_for`. Test: `transaction_records_its_operation_id`.
- `engine/crates/carto-session/src/revision.rs`: `ChangeEvent.operation_id` (omitted from
  JSON when null; `schemas/context.schema.json` regenerated). `continue_revision` marks
  prepared change-sets as made against a replaced document. The FFI `ChangeEvent` record
  is unchanged (#504).
- `engine/crates/carto-session/src/lib.rs`: each step row's `Session` method is split into
  `pub(crate) prepare_<name>(&self, …)`, which holds its validation, lock check and
  unchanged check, and the public call, which is prepare → execute. The split methods are
  `prepare_rename_layer`, `prepare_layer_opacity`, `prepare_layer_blend`,
  `prepare_layer_visibility`, `prepare_layer_scale_range`, `prepare_style`,
  `prepare_style_json`, `prepare_label_override`, `prepare_clear_label_override` and
  `prepare_view_extent`, plus `prepare_layer_edit` beside `edit_layer`. Behaviour of the
  direct calls is unchanged: `set_layer_visibility` and `set_view_extent` still record a
  step even when nothing changes, because the app registers one undo action per call. A
  change-set step treats those as no-ops itself. There is one new `Session` field,
  `changesets`.
- `engine/crates/carto-session/src/changeset.rs` (new): `ChangeSetSpec`, `ChangeStep`,
  `ReadScope`, `Precondition`, `ConflictKind`, `Conflict`, `ChangeSetState`,
  `ReadRecord`, `StepRecord`, `ChangeSetRecord`, `ChangeSetOutcome::into_outcome`,
  `ChangeSetError`, `STEP_ROWS`, `STEP_PREPARERS`/`preparer`, `current_value` (the one
  value comparison), and `Session::{begin,commit,revert,cancel}_change_set`,
  `change_set`, `change_sets`. The ledger holds 64 records and evicts settled ones first.
  The test-only `inject_change_set_failure(op, step, FailWhen::{Apply, Revert})` wraps a
  command so that it fails.
- Manifest: `capabilities/changeset.rs` holds 6 rows (`agent.changeset.begin|commit|revert|cancel|get|list`,
  owner #44, implemented). The handlers are in `capabilities/adapters/changeset.rs`.
  `schemas/changeset.schema.json` is a new generated file; `files()` now writes 5.
  `policy::rule_for` runs `settings_change` rows on the `changeset` object as asked.
- `engine/crates/carto-ffi/src/changeset.rs` (new): `Engine.begin_change_set(spec_json)`,
  `commit_change_set`, `revert_change_set` and `cancel_change_set` each go through
  `Session::invoke` and return the outcome JSON. `change_set_json` and `change_sets_json`
  read the records.
- `engine/crates/carto-cli/src/changeset.rs` (new): `carto changeset apply <package> --spec
  <json|-> [--dry-run] [--expected-revision N]`.
- `app/Packages/CartoAgent/Tests/CartoAgentTests/ManifestFixtureTests.swift`: this is a
  test-only edit. `agent.changeset.begin steps` is added to the pinned bridge fallbacks,
  because a step's `arguments` are another row's arguments, which the Foundation Models
  schema cannot type. No `app/Sources` change.

## Acceptance (engine half)

| Bullet | Evidence |
|---|---|
| Three style changes commit as one undoable operation; an intervening manual edit stays separate and survives agent revert | `three_style_steps_commit_as_one_undo_step_and_revert_keeps_manual_edits` (revision +1, `undo_label` = label, one change event with `operation_id`, revert keeps the manual rename, undo walks revert / rename / commit one step each); `changeset_commit_through_invoke_is_one_undo_step`; FFI `change_set_round_trip_through_the_engine` |
| Stale revision, changed lock, failed command, cancel and duplicate request have no late, duplicate or half-applied commit | `begin_refuses_rows_outside_the_step_vocabulary` (stale `expected_revision`), `unrelated_manual_edit_after_prepare_still_commits` (value conflict), `read_scopes_conflict_when_what_was_read_changed`, `lock_taken_after_prepare_refuses_the_commit`, `injected_apply_failure_leaves_nothing_applied`, `cancel_before_and_after_commit`, `duplicate_operation_id_returns_the_record_or_is_refused`, `replaced_document_is_a_conflict`, FFI `change_set_refusals_are_outcomes` |
| Blue → agent red → user green → revert preserves green or reports a conflict | `revert_after_a_user_edit_of_the_same_value_is_a_conflict` (green kept, `value_changed` at `/style`, `stale_revision` outcome, no commit) |
| No live History transaction across model/user waits; NSUndoManager and session history agree | engine half: `no_history_transaction_stays_open_across_a_model_wait` (`history_is_open()` false after begin, across a manual edit standing for the wait, and after commit). The NSUndoManager half is #504 |
| Injected rollback failure is a recoverable integrity error with preserved evidence | `injected_revert_failure_is_an_integrity_error_with_evidence` (commit and revert paths; revision recorded, `after` values and diagnostic kept; a cleanly rolled-back revert stays committed) |

## Verification (2026-10-14, M3 Max, macOS 27.0.1, Xcode 27.0)

From `engine/`:

- `cargo fmt --all --check`: clean.
- `cargo clippy --workspace --all-targets -- -D warnings`: clean.
- `cargo test --workspace`: exit 0 (69 test binaries ok; carto-session lib 435 tests including the 18 new `changeset::tests`).
- `cargo run -p carto-core --example schemas -- --check`: up to date.
- `cargo run -p carto-session --example capabilities -- --check`: `207 operations: implemented 30, pending-adapter 148, host-only 22, unavailable 7`. Every schema file is up to date.
- `jq '[.operations[].availability.state]|group_by(.)|map({state:.[0],n:length})' schemas/capabilities.json`:
  `[{"state":"host-only","n":22},{"state":"implemented","n":30},{"state":"pending-adapter","n":148},{"state":"unavailable","n":7}]`.

From the repo root: `make bindings`, then `make app` (`** BUILD SUCCEEDED **`), then `make app-test` (`137 tests in 21 suites passed`,
`193 tests in 33 suites passed`, `** TEST SUCCEEDED **`).

CLI smoke:

```
carto new /tmp/i44cs.bcarto --name Demo --crs EPSG:8857
carto add /tmp/i44cs.bcarto ../testdata/natural-earth/ne_110m_admin_0_countries.geojson
carto changeset apply /tmp/i44cs.bcarto --dry-run --spec - < spec.json
  → {"operation_id":"smoke-1",…,"prepared_revision":2,"state":"prepared",…}   (exit 0, nothing saved)
carto --events changeset apply /tmp/i44cs.bcarto --spec - < spec.json
  → {"revision":3,"origin":"cli","kind":"apply","label":"Soften countries",…,"operation_id":"smoke-1"}
  → {"operation_id":"smoke-1",…,"state":"committed","committed_revision":3,…}   (exit 0)
carto changeset apply /tmp/i44cs.bcarto --expected-revision 2 --spec - < spec.json
  → {"outcome":"stale_revision","expected":2,"actual":3}   (exit 1)
carto changeset apply … --spec '{"operation_id":"x","label":"y","steps":[{"operation":"projection.crs.set","arguments":{}}]}'
  → {"outcome":"validation_error","errors":[{"path":"/steps/0/operation","code":"enum",…}]}
carto describe /tmp/i44cs.bcarto   → revision 3, layer … revision 3 Countries
carto layers /tmp/i44cs.bcarto     → ● Countries [vector] … opacity=0.6 blend=multiply
carto render … --out /tmp/i44cs.png; carto export … -o /tmp/i44cs.svg   (both written; the PNG shows the faded countries)
```

The `spec.json` used: steps `layer.opacity.set` 0.6, `layer.blend.set` multiply,
`layer.name.set` "Countries", and read scope `layer`. The three steps were one commit.

## Decisions and contract notes

- **Commit prepares every step again.** After the preconditions pass, each step is
  prepared again against the current state. Begin-time commands are not kept. This makes
  a lock taken since `begin` refused exactly as the direct call refuses it. A raster style
  step therefore reads raster metadata again under the lock at commit.
- **`ChangeSetRecord.observed_revision` is an additive field.** It is not in the round
  contract. `into_outcome(self)` needs the current revision for the `actual` of
  `stale_revision` and for `unchanged`, and the record is where it gets it.
- **One step per value.** Two steps writing the same value of the same target are refused
  at `begin` with `duplicate_target`.
- **Conflicts are final.** A conflict record never commits; to re-prepare, use a new
  operation id. Revert conflicts leave the record `committed`, with `conflicts` filled in.
- **Replacement detection.** A revert to the saved file (`continue_revision`) or a
  different `document_id` (Save As identity fork included) is `document_replaced`. This is
  the conservative choice.
- **Approval reuse after a payload change.** Step rows are `reversible_edit` rows, which
  the policy allows, so change-sets bind no approvals. A future staged step would use
  `ApprovalBinding::of` unchanged.

## Deferred

- #504: NSUndoManager mirroring of agent commits and reverts (`registerEngineUndo`), the
  in-app agreement of `NSUndoManager` with session history, and the native blue → red →
  green check. The FFI `ChangeEvent` record gains `operation_id` there.
- #326/#327: invoke handlers of the `STEP_ROWS` rows. These must call the same
  `prepare_<name>` methods. Those issues also extend `STEP_ROWS` with further
  `reversible_edit` rows (data, tree moves and grouping, CRS, terrain).
- #330: selective or partial revert, and how change-sets are grouped and presented. #501:
  proposal replay through `begin_change_set` + `commit_change_set`.
- #329/#511: real-model use of begin and commit. No model run is claimed here.
- Hosted CI is down: the PR is gated on `scripts/local-ci.sh <pr>`, which the orchestrator
  runs.
