# Local-input integrity evidence

This compact derived record separates historical `d2e8237` results from the
corrected projection-resource candidate `235b0e8`. The corrected managed
restore/restart and three exports passed. Corrected linked cold reopen also
passed. Final review, publication approval and exact-current-base CI remain
pending; this record does not close #476.

- [Artifact/build boundaries](artifacts.json), including source equivalence.
- [Exact fixture settings](fixture.json) and [executed commands](commands.json).
- [Actual same-PID network denial](confinement.json).
- [Decoded export comparisons](export-comparisons.json).
- [Refusal, preservation and recovery](negative-and-recovery.json), with
  [native text excerpts](native-text-excerpts.json).
- [Current completed/pending summary](native-summary.json).

The [source receipt index](source-receipts.json) preserves original local paths,
bytes and SHA-256 identities. These are labelled normalized views, not rewritten
original receipts. No DEM, database, app, build product, generated bindings or
rendered output is committed. Native screenshots/full accessibility captures and
original outputs remain in the retained local evidence directories. The manifest
hashes every committed payload in this folder.

See [the repeatable native procedure](../terrain-local-input-integrity.md).

The latest downstream status is recorded separately in
[#320 qualification](https://github.com/johnymontana/better-cartography/issues/320#issuecomment-6135191015)
and [#40 acceptance](https://github.com/johnymontana/better-cartography/issues/40#issuecomment-6135191657).
This integrity evidence does not complete either downstream gate.
