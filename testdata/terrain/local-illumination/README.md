# Local light and Sky acceptance evidence (#312)

This report joins the accepted illumination algorithm evidence, actual Final exports, and the native Preview correction merged in [PR #467](https://github.com/johnymontana/better-cartography/pull/467). Measured results belong to the exact builds recorded below; this evidence branch's merge gate is recorded separately in its pull request. No later-head binary result is asserted. [Issue #312](https://github.com/johnymontana/better-cartography/issues/312) records the final acceptance disposition.

## Executed portable-helper closeout — 2026-10-12

The full [portable recipe run](portable-smoke-2026-10-12/README.md) now completed on
the retained, hash-verified #315 CLI: **six preparation commands and 18 export
commands, all exit 0**, producing five actual Final exports. The helper scripts,
recipe, source and package inventories stayed unchanged. This closes the previous
unexecuted-helper evidence gap; it is not execution of a later-head binary.

Within this run, the Preview-only change produces exactly the baseline Sky PNG and
pixels. The Final-schedule change alters **1,498,102 of 2,007,889 pixels**, with a
maximum difference of 11 RGB codes and exact alpha/georeferencing. Four unique new
PNGs are retained; Preview aliases the new Sky image. Compared with the historical
PNGs, the five outputs differ in **18 / 1 / 10 / 1 / 3 pixels**, each by one RGB code,
with unchanged alpha. They are not byte-identical historical outputs. No tolerance
or cause is inferred from those differences. All five new stderr files are empty,
so **this run establishes neither CPU nor Metal backend**. The historical backend
and actual-device algorithm evidence below remain separate.

## Acceptance mapping

| Clause | Evidence |
|---|---|
| Alps and non-Alpine examples include stored settings and before/after images | Ten checksum-verified Mattertal/Somme Classic, Local Preview/Final and Sky Preview/Final PNGs are retained with complete grid/pipeline/quality/transfer records in `historical/pinned/`. The pictures are CPU comparisons; the eight Local/Sky metadata records separately report **18 actual Metal windows each, zero fallback**, exact masks and fixed 1e-4 parity. The original integrated fixture run was `89320a3`; accepted #312 exact CI and numerical evidence are linked below. |
| Preview quality is visibly identified | Native candidate `a0d4a51d6682fbebfaeeb4e2d217bebc0e34e585` showed focused Sky radius **300→310 m** as labeled Preview without a pan, resize or commit; Escape restored **300 m / Final**. A second **320 m** draft displayed Preview; Done/Save persisted it, and one Undo/Save restored the original project/terrain bytes. See `historical/native465/native-result.json` and source/binary provenance. The unchanged app source was accepted through #467's exact CI/merge; provenance is below. |
| Final export uses Final parameters | In the historical run, all **18 typed CLI calls succeeded**, producing five immutable exports. With Final fixed at **32 directions / 30 m**, changing only Preview **8→16 directions** left the complete PNG and decoded pixels identical. Changing only Final to **8 directions / 60 m** changed **1,498,103 / 2,007,889 pixels (74.6108%)**, with exact alpha and georeferencing. These actual CLI processes reported no Metal device and used CPU fallback. |

The schedule discriminator establishes the export consumer's quality selection, not an independent numerical solution of every ray/sample. Independent plane/ridge/annulus equations and actual-Metal/full/tiled tests remain the numerical evidence at the unchanged normalized **1e-4** gate. No additional same-grid third-party export-reference gate is introduced. The historical #466 invalid-field cancellation failure is a separate editor follow-up; this evidence does not count that path as passed.

## Stored inputs and results

The small numerical comparison grids are **97×91 at 30 m**, centred at `(2610231.6749807,1112622.39397941)` EPSG:2056 for Mattertal and `(400516.64057758,5559449.833407)` EPSG:32631 for Somme. Pinned raw-window hashes:

- Mattertal: `0ee8f04da39053d213332b5f4762e4ac319069af7690c790e768f7d03c94a27e`.
- Somme: `543227ec9bfdd0706d1162f3c7c6b462399cc57434be57f14d2b14c10e8c5e24`.

Local uses radius 90 m, curvature confidence 0.001/m, azimuth 315°, altitude 45°, z-factor 1, +30° maximum turn and strength 1. Sky uses radius 300 m, Preview 8/60 and Final 32/30. Local has no quality-specific schedule, so its Preview and Final image hashes being identical is expected; the Sky hashes differ. The [existing numerical recipes](../illumination-reference/README.md) define these settings and the independent algorithm gates.

| Fixed 97×91 CPU comparison | Classic baseline | Local Final | Sky Preview | Sky Final |
|---|---|---|---|---|
| Mattertal | [PNG](historical/pinned/alps-mattertal-classic-final.png) | [PNG](historical/pinned/alps-mattertal-local-final.png) | [PNG](historical/pinned/alps-mattertal-sky-preview.png) | [PNG](historical/pinned/alps-mattertal-sky-final.png) |
| Somme | [PNG](historical/pinned/coast-somme-classic-final.png) | [PNG](historical/pinned/coast-somme-local-final.png) | [PNG](historical/pinned/coast-somme-sky-preview.png) | [PNG](historical/pinned/coast-somme-sky-final.png) |

The **native/export fixture is a different grid**: 129×131, 30 m EPSG:2056, origin `[2608296.6749807,1114587.39397941]`, FootprintCubicV1 (axis 256, contributors 65536, residual .01 px), no void fill. Local/Sky each feed ShadeToColor. Combined uses Local:Sky shade weights **3:1**, then ShadeToColor. Its stored scale is 25,000. Final exports cover `[2608731.6749807,1111122.39397941,2611731.6749807,1114122.39397941]`, a 3000 m square on a **120×120 mm page at 300 DPI**, physically 1:25000. Rounded dimensions are **1417×1417**; spacing is `3000/1417` m. All pixels are opaque gray, PNG density is 11811 px/m, and literal PGW coefficients match exactly. The 97×91 images are not hash references for this different export lattice.

Original package inventories, source/grid/preprocessing/managed hashes and each export's input package were unchanged by the export calls. Stored graphs prove only the declared Preview or Final fields differ after normalizing node UUIDs. The Final control's maximum difference is 11 encoded gray levels; this is a descriptive difference, not an error bound fitted to the result. [The exact historical export report](historical/final-export/results.md) retains all limitations and detailed metrics.

## Exact provenance and limits

Actual exports used Debug workspace CLI source `cd6496ac254fdb0a2ed7108165407174ee045351`, SHA-256 `40735306a2ea099767dc2d659bae7d9b610b635e34547287e86aea3c86bce394`, from accepted #315 main `a98be4e6d5aef806aeba04ad9a9265a6b1023048`. Its [exact PR #464 CI](https://github.com/johnymontana/better-cartography/pull/464#issuecomment-6126190964) passed merge `71b7d016d55b17701f558224fcedee4b39b7e6d4`, base `0a5162de10f5f40185b874b14a890af39a9d6949`, with **1267 Rust / 8 existing ignores, 106 app and 21 Python** checks. These are the accepted export implementation's gates; the historical functional discriminator itself used CPU fallback.

The accepted [#312 foundation evidence](https://github.com/johnymontana/better-cartography/issues/312#issuecomment-6117969726) records exact merge `94b01e81495f8a5c08c5ad919cc29ef2e0bafe48`, base `76f65864e3ee0f0c3819c9cfada6fb988ccc8a76`, head `07d0073b13fe36bd586fdab105513314a2b6fd89`: **1071 required-GPU/fixture Rust / 8 ignores, 67 app, 21 Python** tests. The eight retained pinned records report Mattertal errors ≤2.3841858e-7 and Somme ≤1.7881394e-7. Strict validity/filled masks and full/reversed partition semantics remain distinct from these viewable CPU PNGs. Prior small-fixture radius/ray timing is linked foundation evidence, not new performance or RSS qualification.

The #465 candidate used Debug Swift / exact #464 Release Rust bindings, fixed QA identity `com.bettercartography.m2-authoring-qa-3`, with **106 hostless app tests** reported passed. `historical/native465/provenance.json` retains all 524 source-file hashes, source/QA binary hashes and bindings reuse proof; machine-home paths are redacted with original/published hashes in `provenance/privacy-transform.json`. “8 Metal nodes” in its status is an executed-node count, **not eight ray directions**. Ray schedules are established by the captured typed graph. The main/package/view paths in historical receipts are provenance, not portable runtime dependencies.

The [#465 closing record](https://github.com/johnymontana/better-cartography/issues/465#issuecomment-6128217784) confirms PR #467 merged as `990006e30c0c2efadf69087c64c92d4db2acabf8`, exactly matching tested merge `0b1501514d24886bc4d1208eb8063b8358fa183b` (base `ed4bf3e474469cffcf4d3d350e578eea6d5073bd`, head `5097ec70882d53995f7887d28548c0dd6cf053ab`, tree `02bfde40f40db7222e07749794760b410d188d62`). All 19 workflow steps passed: **1268 Rust / 8 existing ignored, 106 app, 21 Python**, required GPU/fixtures, lint/schema, absolute budgets and CLI/app builds. The conditional engine A/B gate had no changed engine to compare. The final head's `app/` source is byte-identical to native candidate `a0d4a51d…`; `provenance/pr-467-ci.json` records that comparison and log SHA. This accepts the observed redraw behavior without claiming a rerun on this documentation branch. Separate #466/#471 editor behavior and #40 human review are not inferred from the redraw pass.

No generated DEM, database, `.bcarto`, build product or app binary is included.
Historical PNGs and result/settings files are unchanged; the new helper outputs
are separate in `portable-smoke-2026-10-12/`. The current `bundle-manifest.json`
verifies all published files. The original manifest with SHA-256
`9111a790354dab29b2b0d8dd35f255eab2dbb6c78e91cda7206be5e57b54cae9` is retained
byte-for-byte in `provenance/bundle-manifest-before-helper-run.json`.
`provenance/portable-smoke-integration.json` records this additive publication;
`publication-transform.json` remains the earlier preparation record.

[REPRODUCING.md](REPRODUCING.md) supplies the typed fixture/export path. Its
preparation-time unexecuted statements are preserved as history and superseded
by the [executed closeout](portable-smoke-2026-10-12/README.md), with separate
commands, output identities and unchanged-source proofs. No helper algorithm or
numerical criterion changed. Current-base CI/merge remains a separate PR gate.
#479's two-cartographer/Eduard review, #40's v1 workflow/visual-sanity gates and
#320 performance/RSS qualification are not claimed.

Derived from Copernicus GLO-30: produced using Copernicus WorldDEM-30 © DLR e.V. 2010–2014 and © Airbus Defence and Space GmbH 2014–2018, provided under COPERNICUS by the European Union and ESA; all rights reserved. This is a DSM, not a bare-earth DTM. Source URLs, extraction recipes, checksums and license attribution remain in `testdata/terrain/sources.json`.
