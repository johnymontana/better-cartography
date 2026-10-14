# #644 Scripted terrain export extent

With the actual pinned DEM present, the older test exported the initial world-like projected view at 320 × 200 pixels. Color sampling correctly refused the resulting unsupported footprint. The scripted export now explicitly requests `--extent all`, as the reference Tetons recipe does. The sampling bound is unchanged. Both create/refine/save/reopen/export sequences and full required gates are recorded after execution.

GPU-required full workspace: **1721 passed, zero failed, 8 retained ignored**. Format and strict workspace Clippy passed. Both actual CLI sequences and both retained Tetons goldens ran with the real DEM present and passed. Independent peer reading found no must-fix. The pre-fix run failed at the footprint bound, so the observed failing/working sequence is retained as the regression evidence. Exact merge local CI remains required before merge.
