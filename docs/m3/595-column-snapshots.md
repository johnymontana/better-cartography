# #595 — snapshot reverts for column-set change-sets

The owner approved making `data.column.set` a change-set step on 2026-10-14,
recorded on #595. The implementation extends the existing prepared-change-set contract;
`data.column.remove` remains outside the step vocabulary and keeps its destructive-edit
policy.

`prepare_column_set` uses the field calculator's shared checks and command. It checks
locks before SQL, returns SQL problems at `/steps/<i>/arguments/expression`, and resolves
the column's canonical name for `/columns/<name>`. Case or whitespace aliases cannot
write the same column twice in one change-set. Begin computes the existing column digest,
creates no table and commits nothing. Commit revalidates every step before retaining any
old values.

The ledger owns a separate `ColumnSnapshot` table with `(feature id, old value)`, named
in the optional `StepRecord.column_snapshot` field after commit. This ownership is
independent of History's `SetColumn` backup, which ordinary Undo consumes. A failed
transaction that rolls back drops the ledger snapshots. Eviction or session close drops
them through RAII. They use the existing `__carto_undo_` prefix, so opening a saved or
crashed package removes stale snapshots along with the other history backups. The ledger
itself remains session memory.

Revert keeps the existing value-based conflict gate: it restores a column only when its
current name/type/digest still match the committed value. A manual edit to that column
conflicts and preserves all values. Edits to another column are retained. The compensating
`RestoreColumnSnapshot` command holds its own Undo backup and copies the original snapshot
into a separate retained source when first applied. Its Undo/Redo therefore remain valid
after ledger eviction drops the original snapshot. Compensation stays one tagged History
transaction and uses the ordinary data-change events and invalidation.

Save As carries applied records to the new document identity and keeps their snapshots
on the commands' shared `DataLink`. Saving and reopening retains the actual column values;
opening starts with an empty ledger and cleans up the saved snapshots.

## Verification

Validated on the combined terrain/style/data adapter head `77c263e4` plus this patch:

- `cargo fmt --all --check`: passed.
- `cargo clippy --workspace --all-targets -- -D warnings`: passed.
- `CARTO_REQUIRE_GPU=1 cargo test --workspace --no-fail-fast`: 70 suites,
  **1,698 passed, 0 failed, 8 ignored**.
- Capabilities and core schemas regenerated; both example `--check` commands passed.
- The eight focused snapshot regressions also passed together before the workspace run.

Logs: `/tmp/codex-595-focused.log`, `/tmp/codex-595-clippy.log`,
`/tmp/codex-595-workspace.log`, and `/tmp/codex-595-schema-check.log`.
No native GUI check or merge-commit local-CI result is claimed here.

Regressions cover:

- Column-set begin/commit/compensation, original values, a computed null, one Undo step,
  Undo/Redo, independent snapshot lifetime and repeated compensation.
- Three original rows with distinct strings, Unicode and null: exact ordered row IDs and
  values restored through compensation, Undo/Redo and another compensation.
- A manual edit to the changed column conflicts; an unrelated column survives compensation.
- Ledger eviction drops snapshots while original edits and compensations remain undoable
  and redoable.
- Session close and stale package-open cleanup; actual Save As, compensation and saved
  reopen values.
- Rolled-back multi-step edits preserve values/revision and drop snapshots.
- Shared SQL guards, lock precedence, locks taken after begin and canonical duplicate targets.

The patch adds no app code, FFI export or CLI subcommand. The shared invoke and CLI
change-set paths expose the new step; exact-current-main local CI remains the merge gate.
