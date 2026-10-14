# #623 Compare the whole local-CI train

The 2026-10-14 train #594/#600/#601/#622/#621 exposed a regression-gate gap:
the final merge's first parent precedes only documentation PR #621. The gate
therefore skipped the earlier #601 engine changes. All other stages passed.

Before merging, an exclusive supplemental `bench-scene-ab.sh` comparison ran
tested head `56b9a1d173a03439b2fd954f729d22885d9363ed` against original main
`8cc37c12fd375c3cad6018155f12b084abcf8121`. All four interleaved comparisons
passed (+0.3%, −0.2%, +1.5%, +0.2%; limit +10%). HEAD was restored and final
main `3dfa909e` matched tested tree `46ba925f5d27765d3d0435be83c165144cdf9842`.
Receipts, with this supplemental comparison, are posted on all five PRs.

The runner now exports its original base as `CARTO_LOCAL_CI_BASE_SHA`; the
workflow's regression step uses it for both the conditional diff and the A/B
comparison. Hosted single-PR CI still defaults to its immediate merge parent.
The local receipt explicitly prints the scene base.

Verification on `3dfa909e`: all 113 Python infrastructure tests pass;
`bash -n scripts/local-ci.sh` and `git diff --check` pass. The new test executes
the actual generated gate against a real two-PR Git train, whose last PR changes
only documentation. Its stub benchmark receives the original main base. A
negative control using the old base lookup fails this test. Without the local
override, the test confirms the ordinary merge-parent fallback is retained.

Engine/vendor source matches the already-tested main exactly; that baseline
passed formatting, strict Clippy, 1,621 GPU-required engine tests and doctests.
The changed workflow must be reviewed before the next local-CI run relies on it.
