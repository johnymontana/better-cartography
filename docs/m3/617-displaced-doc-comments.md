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
