# Interactive preview foundation train — 2026-10-14 (#678)

Full local CI passed on tested integration `975fa0e455d0c78cf2320d44ac36543e6b5a7e6b`,
base `25c0d7e8a14665f10e7f7b4fd5aa21913c6d556a`. The seven heads remained unchanged,
main remained at the tested base, and the PRs merged in the exact tested order.
Final main `eed961083f95144b16607f38c59731b09abed8d1` has tree
`349b7b978980ccf896f6526b0150aa2a411eb3a5`, identical to the local CI receipt.
The clean primary checkout fast-forwarded to that main commit and independently
reported the same tree.

| PR (merge order) | Qualified head | GitHub merge |
|---|---|---|
| #669 | `c1c1472d26d8b9b7b1c8ddbf106c89320cfd3adb` | `9f04a4596c002656a73e28b74b0231a50e673ead` |
| #676 | `c80015e3bdc776aa0ab656b5e5445c64c034b811` | `64b38774b8dddb6044167be803f774ea044d676c` |
| #675 | `62e7aec304c0166d125f6e19e949a87a84098349` | `727a86255bb6ec5e7cf808b6c4a4aea51b3bda45` |
| #677 | `9bea7843317f5f3e59eeb9c54bbf88eda019f57a` | `25b932387b7b4e1aada84dcc381ef3841e42b331` |
| #637 | `8d4a57eac7078e1437a9ef52d70d72f4d2391642` | `eea74865cb5387bbd7b4d2696b4e100cd4eee169` |
| #668 | `968ea11a5e9b9561aff675ebc3c366dcd7987f4a` | `63d2ab0a1a59a34b70f92394c7c4345dd0c4161d` |
| #674 | `f710f7b6d2816d66a3c9f2cacd8d4b7a11fd7306` | `eed961083f95144b16607f38c59731b09abed8d1` |

CI ran both jobs concurrently: 114 Python infrastructure tests, strict all-target
Clippy, formatting, schemas, deployment/local-only/manifest/fixture checks, 1,869
GPU-required engine nextest tests (six skipped), doc tests, bindings/app build and
165 native plus 415 CartoAgent Swift tests under xcodebuild all passed. CLI smoke
renders, SQL style and export passed. No failed-test or benchmark retry was needed.
The CartoAgent run explicitly skipped its opt-in live Hub interrupted-download
qualification; its reported 415-test run is not a new network qualification.
The label benchmark waited 60 seconds for the quiet-load gate (observed load 19.75)
and placed 558 of 625 labels from 5,000 candidates in 5.384917 ms against 100 ms.

Scene budgets passed: Natural Earth 110m build 15.840875 ms/render 2.965458 ms;
10m build 30.381 ms against 50 ms; one million point cold Metal frame 1.070398542 s
against 2 s. Interleaved current-main comparisons were +0.6% scene build, −0.6%
raster render, +1.7% million-line scene build and +0.2% cold point frame, all within
+10%. This is engineering CI on the actual 64 GiB M3 Max; it is not formal model,
latency, 16 GB or full-agent qualification. Successful jobs published immutable caches.

The integrated foundations now include revocable engine commit admission (#669),
authoritative preview capability scope (#676), external-effect staging and physical
settlement/lifecycle handling (#675), finite shared extents (#677), the production
Runner (#637), prior closeout (#668), and the owner-approved scope split (#674).
#675's head includes ancestry/documentation alignment with #676; its app/engine
bytes equal the independently tested `9d55adbf` source. Exact CI tests the combined
resolved tree, not just those earlier branch results.

The preview scope is 36 inspection capabilities and nine reversible mutations.
Generic wrappers cannot widen it; retained active constraints select inspection-only
admission. The actual native Chat consumer must still verify that behavior. #672 was
reopened after its foundation PR auto-closed it, preserving that running-app gate.
#44, #329, #579 and #633 remain open for their consuming native tests. #504 native
chronological Undo/Redo/dirty/Save, #45 Chat and #596 selectable System profile remain
in implementation. #325/#639 actual model/resource coexistence and #670's ten-turn
local-model GUI acceptance are pending. This foundation receipt does not establish
a working final Chat build.

The owner-approved M3/M3.1 split is now in GitHub and repository documentation:
56 deferred open requirements retain their original tasks/acceptance under M3.1
milestone14, with full-agent #50. Actual 16 GB Apple Silicon qualification is **UNMET**;
there is no available machine, waiver or extrapolation. The active goal is the
interactive preview with real local-model app checks and a built app for the owner.
App identity remains **Better Cartography / com.bettercartography.app**.

Original local log: `/tmp/bcarto-m3-train-14.log`; merge receipt:
`/private/tmp/bcarto-m3-train-14-merges.json`. Durable structured facts:
[`678-round-14-receipts.json`](678-round-14-receipts.json).
