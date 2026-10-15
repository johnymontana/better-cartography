# Overlapping label writes — #614

Source draft based on accepted main
`309747ffff55a3fb44821b1ade03ee5d45ea2989`, October 15, 2026.

Previously, change-set preparation compared exact `(target, path)` pairs.
`label.layer_overrides.remove` writes a layer's `/labels` collection, while
`label.override.set` and `label.override.remove` write feature targets beneath
it. Both could be admitted against the same pre-commit state, allowing a later
bulk removal to silently discard the individual edit.

Preparation now treats a layer's `/labels` value as overlapping every label
target on that same layer, in either order. Existing exact-target/path conflicts
retain the `duplicate_target` code. The error points to the later step and names
both step indexes, operation IDs and value paths. Different layers and unrelated
values on the same layer retain their existing behavior. No commands, project
mutations, transactions or ledger entries are issued for a refused preparation.

## Coverage and pending validation

Two actual-session regressions were added beside the change-set implementation:

- Public `agent.changeset.begin` refuses set/bulk and remove/bulk pairs in both
  orders, with existing overrides and with empty/no-op removals. It checks the
  actual validation outcome, diagnostic identities, label state, revision,
  history, ledger and change events.
- Different-layer set/bulk and remove/bulk pairs in both orders prepare, commit
  as one revision and revert to their original override state. An opacity edit
  on the bulk-removal layer also remains allowed.

Only `cargo fmt --all --check` and `git diff --check` have run. Compilation,
the new regressions, strict workspace Clippy/tests and exact-current-main local
CI remain pending. The runtime window is reserved by another implementation;
these source assertions are not reported as passing tests. This narrow engine
integrity fix does not establish native full-agent or model qualification.
