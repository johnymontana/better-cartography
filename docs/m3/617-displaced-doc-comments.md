# Displaced adapter documentation — #617

Source-only correction based on accepted main
`309747ffff55a3fb44821b1ade03ee5d45ea2989`, 2026-10-15.

The #505 adapter insertion left existing Rust doc comments attached to newly
inserted helpers. This change restores the DuckDB error-summary documentation to
`first_line`, the unique undo-table-name documentation to `next_undo_table`, and
the decoding-problem documentation to `Arguments::take_decode_problem`.
`import_label`, `backup_table_name` and `Arguments::pin` retain their own comments.

`JobRegistry::existing_key` now describes its actual call order: it consults
`journaled_key` before looking in the registry. The comment also records that
`journaled_key` skips the journal when the registry already owns the key, avoiding
an incorrect claim that the journal has preference over a known local record.

## Static validation

The source diff changes only `///` documentation lines. A comparison with the base
commit after removing those lines confirms all remaining Rust source bytes are
identical. Static adjacency checks confirm each corrected comment directly
precedes its intended item. `cargo fmt --all --check` and `git diff --check` pass.

## Pending acceptance

No build cache was seeded. No builds, generators, tests, model runs or GUI checks
were run while another implementation owns the runtime window. Source adjacency
does not establish successful rustdoc output. Before #617 closes, run
`cargo doc -p carto-session --no-deps --document-private-items` from `engine/` and
inspect the six helper items and `JobRegistry::existing_key` in its generated
documentation. The private-item flag is required to expose these helpers.

Independent root review, the remaining required pre-PR checks and
exact-current-main local CI remain pending. No app behavior or M3.1 qualification
gate is completed by this documentation correction.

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
[617-prepr09.json](617-prepr09.json). This is a combined pre-PR receipt,
not the mandatory exact-current-main full local CI: benchmark budgets, interleaved
scene regression, CLI and actual-process gates remain required before merge.
The evidence-only commit following this run changes no executable source.
Full native Chat activation, actual model/corpus/16 GB and human gates remain
separate; no such qualification is claimed here.
