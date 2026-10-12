# #312 native authoring and CLI results

Recorded 2026-10-11 for [PR #461](https://github.com/johnymontana/better-cartography/pull/461). Native authoring, persistence, pending-draft cancellation, locking and CLI checks **passed** on exact local-CI merge `94b01e81495f8a5c08c5ad919cc29ef2e0bafe48`, base `76f65864e3ee0f0c3819c9cfada6fb988ccc8a76`, PR head `07d0073b13fe36bd586fdab105513314a2b6fd89`. This is foundation acceptance evidence; it does not close the downstream canvas, editor, export or visual-quality gates for #312.

## Build and fixture provenance

The coordinator staged the exact CI Debug product at the existing fixed QA identity, `/tmp/m2-311-native/Better Cartography M2 Authoring QA 3.app`, bundle ID `com.bettercartography.m2-authoring-qa-3`. [qa-app-provenance.json](/tmp/m2-312-native/qa-app-provenance.json) records the tested commits, clean source checkout, source-file hashes and original/staged binary hashes. Only the fixed QA bundle identifier/display name and ad-hoc signature changed; the Debug dylib and preview dylib hashes match the CI product. No engine or app source change was made for this run. The linked terrain Metal payload was verified: 121,752 bytes, SHA256 `5ad30d16598af268e1e9e66e28a36a4f7023d5004818e132c621a8ca32435e78` (`metal-payload.json`).

The disposable input was `/tmp/m2-312-native/local-sky-mattertal.bcarto`, prepared from the prior tint/lake fixture. The recipe changed only `project.json`; original source-package files were preserved. [fixture-provenance.json](/tmp/m2-312-native/fixture-provenance.json) retains the preparation-time hashes and pending wording as historical evidence. This results document supersedes that pending execution status without altering the record.

The terrain layer was **Mattertal — Local + Sky 3:1**, ID `c90d7e7e-d31e-4f25-8cab-db4eda18f056`. Its fixed EPSG:2056 grid is 129 × 131 cells at 30 m, origin `[2608296.6749807, 1114587.39397941]`, map scale 1:25,000. The managed DEM SHA256 is `0ee8f04da39053d213332b5f4762e4ac319069af7690c790e768f7d03c94a27e`; its companion manifest asset is `fea8307c00752b6fd4c7f129832a003c7f6367673be55280f2d114de5f755489`. Every capture checked saved source metadata, grid, preprocessing, managed-file sizes and hashes against the original record.

The recipes tested were:

- **QA 312 · Local:** radius 90 m, curvature scale 0.001/m, azimuth 315°, altitude 45°, z-factor 1, signed turn +30°, strength 1; Local → ShadeToColor.
- **QA 312 · Sky:** radius 300 m; Preview 8 directions / 60 m spacing; Final 32 directions / 30 m spacing; Sky → ShadeToColor.
- **QA 312 · Combined:** independent Local and Sky nodes, weighted shade combination 3:1 → ShadeToColor.

## Native checks

The coordinator performed the following through the native application. Evidence pairs below are saved `*-project.json` and `*-verification.json` under `/tmp/m2-312-native`. The capture script normalizes only preset-remapped node UUIDs when comparing named recipes. Comparisons against another named capture require equality of the **entire parsed project**, without UUID normalization.

| Native action | Observed result and evidence |
|---|---|
| Open the fixture, select the terrain layer, open Terrain Settings | Expected source/grid/scale shown; initial Combined state captured as `native-before`. |
| Select Local → Apply → Done → Save | Complete Local typed graph persisted: `native-local`. |
| One Edit → Undo → Save; then Redo → Save | `native-local-undo` equals the complete `native-before` project; `native-local-redo` equals the complete `native-local` project. |
| Apply Sky → Done → Save | Complete Sky graph and both sampling schedules persisted: `native-sky`. |
| Save Current As “QA 312 native roundtrip” → Done → Save | New project-scoped preset contains the exact current pipeline and scale 25,000, including radius 300 m, Preview 8/60 and Final 32/30: `native-sky-preset` plus [native-user-preset-verification.json](/tmp/m2-312-native/native-user-preset-verification.json). |
| Apply Combined, save, then reapply the newly saved native preset and save | `native-combined` matches the four-node Combined recipe; `native-sky-restored` matches the complete Sky recipe. |
| Type scale 50,000 without submitting, then Cancel and Save | Pending draft discarded; `native-cancel` equals the complete `native-sky-restored` project. This does not imply Cancel undoes an earlier committed Apply. |
| Actual File → Save As to `local-sky-saveas.bcarto`; close and reopen that copy, then Save | `native-saveas` equals `native-sky-restored`; `native-reopen` equals `native-saveas`, with all managed hashes preserved. |
| Verify Sources after reopen | Native status reported healthy saved source revisions. Verification did not refresh or replace sources. |
| Lock the layer and reopen Settings | Native accessibility state and screenshot confirmed mutation controls disabled. After Cancel, unlock and Save, `native-unlocked` equals the complete `native-reopen` project. |

The QA app was quit after the run. The three pre-existing M1 application processes were preserved. No customer source fixture was edited.

## CLI and exact local CI

The coordinator ran [cli-authoring.sh](/tmp/m2-312-native/cli-authoring.sh) with the current #312 binary. [cli-authoring.log](/tmp/m2-312-native/cli-authoring.log) and six `cli-*-verification.json` records show all three direct typed graphs and all three named presets passed saved-graph/source/asset checks. Read-only `validate`, `show` and `presets` left every package-file hash unchanged; the script compared them with `cli-before-read-hashes.json` before any mutation.

The exact merge passed the full local CI stand-in, including formatting, strict Clippy, schema equality, required GPU/terrain-fixture checks, CLI smoke checks, benchmark budgets, app build and tests. The [CI log](/tmp/m2-312-exact-local-ci.log) records **1,071 Rust tests passed, 0 failed, 8 intentionally ignored; 67 app tests passed; 21 Python tests passed**. Interleaved scene comparison passed, with worst reported regression **+0.8%** against the exact base and a +10% gate. These scene numbers are not #312 radius/ray runtime measurements.

## Limits retained

“Relief preview unavailable” remained expected in this build: #35 must integrate terrain into the native canvas. The minimal Settings sheet exposes scale and presets, not individual Local/Sky parameters; the complete typed graphs were verified through saved JSON and the shared CLI. No native per-parameter editor acceptance is claimed (#36).

This run did not establish Preview/Final canvas appearance, final map export/DPI behavior (#315), the matched cartographer visual rubric, or a human timed walkthrough. Separately recorded pinned CPU/actual-Metal comparisons remain engineering evidence, not those signoffs. The native fixture's 129 × 131 grid must not be conflated with the separate 97 × 91 numerical comparison window. Quiet Local/Sky radius/ray runtime evidence, if recorded separately, is outside this authoring report. Keep the remaining #312/M2 acceptance gates explicit.
