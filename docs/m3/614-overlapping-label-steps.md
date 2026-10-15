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

## Actual combined pre-PR validation — 2026-10-15

The independently reviewed final source passed combined pre-PR validation at
merge `a842ba9e4b9cc7556259f5ac8aa2e12bfd2a5701`, tree
`ff0e862cb33184076ef1d6852e2cbe1ed71d1184`, based on main `309747ff`.
Formatting, strict workspace/all-target Clippy, both canonical schema checks and
the full Rust workspace passed with GPU and pinned terrain fixtures required.
Current paired Release engine bindings were generated; full Debug native tests
passed 221 app tests in 32 suites and 468 agent tests in 75 suites, with no SQLite
unlink warning found. The app and production headless runner both built.

Exact candidate heads, commands, exit codes, durations and log hashes are in
[614-prepr09.json](614-prepr09.json). This is a combined pre-PR receipt,
not the mandatory exact-current-main full local CI: benchmark budgets, interleaved
scene regression, CLI and actual-process gates remain required before merge.
The evidence-only commit following this run changes no executable source.
Full native Chat activation, actual model/corpus/16 GB and human gates remain
separate; no such qualification is claimed here.
