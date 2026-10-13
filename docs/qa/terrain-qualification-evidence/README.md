# Terrain v1 qualification evidence

This compact evidence bundle contains both the immutable historical `501f439` checkpoint and [the final combined Release run02](run02/RESULTS.md) at source `230f8b9`. The final 88/44/3/3 matrix is complete: four original two-second p95 misses remain but satisfy the owner’s strict <3 s disposition; output/hash/CRS checks and bounded working-set interpretation are recorded. The final native check passed. PR #487 records required exact-current-base CI/merge and #40 records owner handoff. No old row, failure or source identity is reassigned.

- [Final native receipt](run02/native/acceptance.json) and [reopened Final canvas](run02/native/reopened-final.png).
- [Current final Release results](run02/RESULTS.md), [all-attempt summary](run02/summary.json), and [build/source/product/quiet provenance](run02/provenance.json).
- [Historical artifact/build/source identities](provenance.json) and [frozen workloads](workloads.json).
- [All 88 historical preview attempts](preview.json), [all 44 exports](exports.json), and [three memory jobs](memory.json).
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
