# #628 — shared engine document, layer, view and projection adapters

This is the engine stage of #326, implemented from verified main `0c50f64a8350d018b94da6f08d0e795d74b2b901`.
It implements thirty pending supported rows through the existing Session methods;
#629 retains three document replacement/package rows and the eighteen native-only host
rows. #326 remains open until both stages and combined acceptance complete.

History/project inspection, Undo/Redo, every pending layer edit/tree row, all pending
view/projection rows and both directory settings now use production invoke handlers.
The generic FFI/CLI/agent invocation path therefore gets the same domain behavior.
Mutations reuse commands; selection remains pushed/read through the existing #323 host
context. No domain behavior is added to Swift.

`layer.tree.query` adds a bounded inspection while the existing unpaginated list keeps its
contract. Results retain absolute depths/parent IDs and include offset, limit, total,
next offset and revision. Continued reads use expected_revision. Limit is 1–500, default
100. CRS queries are 1–100 results, default 20; previews are at most 1024 pixels per side,
returned as standard base64 PNG strings. Point dimensions are positive and at most 100000.
Invalid requests leave the project/history unchanged.

Optional scale ends, move parents and directory paths are omitted for their empty/default
values; misleading earlier null wording is corrected to match the existing schema. Cache
and journal settings require absolute local paths and normal policy approval. They do not
enter project JSON, redirect the working database or register Undo steps.

## Verification

Validated on the issue branch from `0c50f64a`:

- Nine focused adapter conformance regressions passed.
- `CARTO_REQUIRE_GPU=1 cargo test --workspace --no-fail-fast`: **1,700 passed,
  0 failed, 8 ignored across 70 suites**.
- Strict workspace Clippy and formatting passed.
- Capabilities/core schemas regenerated; both example `--check` commands passed.
- Real CLI regression proves duplicate-name ID targeting, durable rename/CRS equivalence
  and bounded layer inspection. The FFI regression now proves adapter commit/Undo events.

Old availability fixtures in CLI/FFI/eval and Swift now use rows that remain pending,
or assert the new supported behavior. The linked Swift manifest fixture now requires
projection.crs.set to be implemented. Swift tests require freshly regenerated bindings
and are left to the exact merge CI gate; no Swift test, native GUI result or merge-commit
local-CI receipt is claimed by this branch's engine receipt.

Logs: `/tmp/codex-628-focused.log`, `/tmp/codex-628-clippy.log`,
`/tmp/codex-628-workspace.log`, `/tmp/codex-628-schema-check.log`.
The final checks ran with `CARGO_INCREMENTAL=0` after cleaning idle incremental artifacts
and obsolete private test binaries to keep disk above the repository floor.

The manifest has 212 operations: implemented 157, pending 26, host-only 22, unavailable 7.
For #326, 31 rows are now implemented; only the three package/replacement rows remain
pending and 18 remain native-only for #629. Shared global Bbox validation weaknesses found
while adding finite-dimension guards are separately tracked in #633.

Regressions compare invocation with direct session state, inspect every declared argument,
and exercise Undo/Redo, stable generated IDs, ancestor locks and the visibility exception,
missing IDs, no-ops, invalid numerical/enumerated values, bounded/paged output, stale
revision requests, omitted optional values and directory policy/local-only validation.

## Native handoff

Native equivalence handoff for #628 (record actual build/hardware and results):
1. File > New Map; File > Import Data; select a small GeoJSON.
2. Select the imported layer. Rename it, adjust opacity/blend and scale range, toggle visibility; each Undo/Redo restores the same inspector/sidebar state.
3. Group a selection, reorder/move within/outside the group, ungroup, remove the selection; Undo/Redo each step restores the tree. Lock a group and confirm its children refuse edits while visibility still works.
4. Change map projection in the Projection picker, inspect the preview and suggestions, then Undo/Redo the accepted CRS/view together.
5. View > Zoom to Fit, change view extent and frame selected attribute-table features. Undo/Redo restores the view. Compare invoke projection/view/layer inspection to the visible state by IDs.
6. Save/reopen and compare durable layer tree/styles/view/CRS. Engine setting paths must not appear as project edits or redirect the working database.
