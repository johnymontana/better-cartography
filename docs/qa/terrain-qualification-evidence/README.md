# Terrain v1 qualification evidence

This compact derived record supports [the Release qualification report](../terrain-qualification.md) at measured source `501f43962bac9fad6746940e0a83cd4078d4608c`. It does **not** accept #320/#40: the original three 2-second p95 misses are retained and accepted under the dated <3-second owner disposition; native unexercised routes remain explicit; #488 and #490 are accepted dependencies with separate exact CI/native/merge records; final combined Release measurements, #487 exact CI and owner acceptance remain pending.

- [Artifact/build/source identities](provenance.json) and [frozen workloads](workloads.json).
- [All88 preview attempts](preview.json), [all 44 exports](exports.json), and [three memory jobs](memory.json).
- [All 18 original cancellation trials plus one supplemental import observation](cancellation.json).
- [Owner preview-latency decision, 2026-10-13](owner-latency-disposition.json), with the exact quote and dated issue snapshots; no raw measurement is rewritten.
- [Current gaps](status.json), [bounded native audit](native-analysis.md) and [terminal checkpoint](native-checkpoint.json) and [literal closure mapping](closure-checklist.md).
- [Native semantic database audit](native-db-comparison/result.json), retaining changed serialization and exact row/schema/geometry equality.
- [Engineering reuse](evidence-reuse.md), [integrated source inventory](source-equivalence.json) and [compiler-only addendum](compiler-addendum.json).
- [Additive #488 source/output reconciliation](contour-export-followup.json) and [immutable candidate report](https://github.com/johnymontana/better-cartography/blob/fa805fe2aa02bf15b88b1be2c0b41120537b7378/docs/qa/terrain-contour-export.md), preserving every original501f measurement and all three UNMET latency cohorts. The historical candidate receipt stays exact; its later accepted closeout is recorded separately below.
- [Accepted #488 / #489 closeout](contour-export-closeout.json): final exact CI/native/merge, separately incomplete CI02 and the source integration checkpoint. All original501f measurements remain unchanged.
- [Accepted #490 / #491 integration](projection-lookup-followup.json): exact CI, the separately incomplete disk-guard attempt, bounded native smoke and both background/raised-window observations. No original timing or source identity is reassigned.
- [Original receipt hashes](raw-references.json), [local raw archive](raw-archive.json), and [retention boundaries](retention-plan.md).

Original memory reporting failures and import NOT_EXERCISED rows are preserved beside additive validation. Normalized JSON is labelled derived; it is not a rewritten raw receipt. No product, generated SDK, fetched DEM, user database or new image golden is committed. Local raw evidence is held under the repository's ignored `.claude/evidence/m2-320/501f439`, with original `/tmp` files retained. That local archive is not a claim of permanent public or backed-up storage.

The manifest hashes every payload here except itself. Independent analysis files retain their checkpoint wording; `status.json` and the main report state the current closeout boundary.
