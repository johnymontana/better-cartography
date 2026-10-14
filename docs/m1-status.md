# M1 — acceptance and handoff

**M1 acceptance is complete, 2026-10-11.** Main
`eb76801f8f91e93687c29b27208c6d2297823dcf` contains the final implementation. GitHub
milestone **M1 Styling, labels, export v1** has **103 closed issues and none open**.
The PLAN §5 exit demonstration — a labelled Natural Earth reference world map whose SVG
opens in Illustrator with a group per layer and editable text — passed its human review.
All native handoffs and exact-merge local CI runs passed. Administrative milestone closure
follows the merge of this final evidence record.

The owner moved the historical Save hang #293 to M6, explicitly keeping it open. That
approved scope disposition does not claim the hang is fixed. The separate reproducible
pending-inspector-edit Save correction is merged. Tile umbrella #18 is now closed after
the prepared-import and cancellation corrections joined the tile implementations.

## Human signoffs and their limits

- **Reference SVG, #28:** the cartographer compared the final SVG and PNG in Illustrator
  2026 and confirmed **“Verified — looks right.”** Named groups, editable text and colours
  passed. The reproducible World regions recipe and golden are merged.
  [Reference-map acceptance](https://github.com/johnymontana/better-cartography/issues/28#issuecomment-6105280887).
- **Release trackpad, #114:** the cartographer reviewed pan, momentum, pinch toward Europe
  and resizing on the M3 Max: **“Smooth overall; no obvious jumps.”** This closes #114
  using its permitted measured-shortfall/follow-up outcome. The recorded 25 gesture
  summaries include draw p95 up to 50.04 ms, first-gesture draw maximum 317.25 ms and
  presentation p95 up to 83.33 ms. Sustained 60 fps, a clean Instruments trace and M2 Air
  evidence are not established; M6 #286 retains them.
  [Measurements and limits](https://github.com/johnymontana/better-cartography/issues/114#issuecomment-6105705986).

## Acceptance matrix

| Area | Durable evidence | Status |
|---|---|---|
| Symbols, #13 | Railway casing/dashes/offset/smoothing/ticks and gradient lake passed canvas, PNG and SVG/Illustrator checks. Hatch/pattern controls, line caps/joins/arrows, SVG marker sizing and Undo/Redo passed. [Symbol checks](https://github.com/johnymontana/better-cartography/issues/13#issuecomment-6105919212), [additional controls](https://github.com/johnymontana/better-cartography/issues/13#issuecomment-6110097644). | Closed; knockout remains M5 #211. |
| Tables, calculator and joins, #16 | Native SQL density, ramp styling, CSV join/filter, Undo/Redo, locked controls and Save passed. Engine tests cover stable IDs, retained join snapshots and history. [Data acceptance](https://github.com/johnymontana/better-cartography/issues/16#issuecomment-6105892360). | Closed. |
| Labels, #200 | Move/leader, rotation, text, hide/reset, locks, Undo, pan/zoom/reprojection, save/reopen and final font/halo edits passed. [Label acceptance](https://github.com/johnymontana/better-cartography/issues/200#issuecomment-6105368147). | Closed. |
| XYZ/MVT/PMTiles, #18 | Native imports, aligned overlays, SQL completion, attribution, grouped history and archive save/reopen passed. Six XYZ and six public PMTiles renders covered world/Europe/Zurich in EPSG:3857/8857. [Tile acceptance](https://github.com/johnymontana/better-cartography/issues/18#issuecomment-6110228366), [PMTiles renders](https://github.com/johnymontana/better-cartography/issues/217#issuecomment-6105895378). | Umbrella closed; no repeated alignment check owed absent regression. |
| Raster/DEM, #17/#214 | GEBCO 4.49 GB and ArcticDEM 1.14 GB import, hypsometric styling, projected outline alignment, history and Save passed. Pan/zoom retained georeferenced imagery while fresh vectors responded; incompatible ramps rejected old imagery. [Raster checks](https://github.com/johnymontana/better-cartography/issues/214#issuecomment-6110097408), [continuity acceptance](https://github.com/johnymontana/better-cartography/issues/302#issuecomment-6110378854). | Closed after exact-merge CI and native acceptance. [Acceptance limits](https://github.com/johnymontana/better-cartography/issues/214#issuecomment-6110644204). |
| Import cancellation and projection accessibility | Delayed Cancel/Escape produced no late layer/error/history entry; successful Add dismissed and created one Undo step. Invalid CRS → Tab → repeated accessibility reads stayed safe; correction restored preview and Cancel preserved the document. [Cancellation](https://github.com/johnymontana/better-cartography/issues/296#issuecomment-6110097166), [accessibility regression](https://github.com/johnymontana/better-cartography/issues/299#issuecomment-6109964926). | Corrections merged. |
| Layer tree, #15 | Twenty data layers in four nested groups: nonadjacent reorder, nested group movement with canvas-order changes, rename, Save and Undo/Redo passed. Final saved tree exactly equalled the original. [Layer-tree handoff](https://github.com/johnymontana/better-cartography/issues/15#issuecomment-6110673264). | Native passed; initial short drag attempts did not establish a defect. |
| Projection picker, #251 | Swiss extent ranked EPSG:2056 first; Robinson favourite survived application Quit/relaunch. Custom LAEA Apply persisted centre 46.8/8.25; Undo restored EPSG:3857. [Projection handoff](https://github.com/johnymontana/better-cartography/pull/251#issuecomment-6110629791). | Older handoff check passed. |
| Export extent | Native All layers SVG/PNG/UInt16 TIFF covered the world from a zoomed view. Invalid Custom bounds disabled Export; valid Custom bounds preserved the requested interval through aspect fitting. Exports left project bytes and Undo history unchanged. [Extent acceptance](https://github.com/johnymontana/better-cartography/pull/233#issuecomment-6110563381). | Older handoff check passed. |
| Export/copy and DPI | Large 5.67 MB SVG copy, responsive/cancelable A1 PNG export, correct dimensions, JPEG density, TIFF georeferencing and generalization persistence passed. Native PNG and both TIFF depths now embed selected 300-dpi metadata. [Export/copy](https://github.com/johnymontana/better-cartography/issues/243#issuecomment-6110179172), [DPI inspection](https://github.com/johnymontana/better-cartography/issues/304#issuecomment-6110471345). | Closed; native format inspection and full local CI passed. |
| Save | Immediate swatch/SQL-draft Save, repeated Save, Undo/Redo, Save As and reopen passed. All observed continuations completed in the bounded traced matrix. [Pending edits](https://github.com/johnymontana/better-cartography/issues/293#issuecomment-6105996365), [trace limits](https://github.com/johnymontana/better-cartography/issues/293#issuecomment-6110158137). | Pending-edit fix merged; historical hang remains open in M6. |

## Evidence details that constrain the conclusions

Raster continuity is established independently of transfer speed. Debug GDAL logs recorded
GEBCO pan/zoom read-and-warp intervals of 10.142/31.700 s, dominated by HTTP ranges;
screenshots during those waits retained terrain. AWS initial read/warp took 2.115 s,
pan 0.938 s and first zoom 5.901 s. Its second zoom performed 4.037 s of work after
about 8.4 s queued behind an accidental GEBCO read; its closer pan took 0.609 s.
Those intervals exclude colourization/presentation, and an app build ran concurrently.
They establish responsive interaction and eventual raster catch-up, not controlled Release
benchmarks or a universal guarantee of the design's illustrative one-second settling target. An independent cold AWS CLI render completed in 3.905 s.
[Native timing record](https://github.com/johnymontana/better-cartography/issues/214#issuecomment-6110379055).

DPI inspection verified actual native 600×300 exports: PNG pHYs 11811×11811 pixels/metre
(the correct integer representation of 300 dpi), inline TIFF X/YResolution 300/1 with inch
units, and preserved Byte/UInt16 samples. Both TIFFs retain World Robinson CRS and affine
transform; PNG/TIFF world files agree with pixel-centre coordinates. No auxiliary TIFF
sidecar supplied the tags. Fractional DPI, file/in-memory PNG parity and unchanged
georeferencing have passing public-export regressions. The combined app passed 55 tests;
the identical engine source passed 708 GPU-required tests, with eight ignored.

Tile render timings are not frame-budget evidence. One Debug PMTiles Europe render took
143.283 s. Equal Earth XYZ world rendering warned about windows outside the transformable
region but produced the inspected correct image; the other five XYZ runs had empty stderr.
OpenFreeMap supplied MVT; Protomaps supplied PMTiles. Current tile tables use
`__carto_tiles_`; obsolete development fixtures do not establish a current completion bug.

## Integrated source and validation

Final native feature acceptance used app source `8bebb1f`. Its `app/` and `engine/`
source trees have no diff against final implementation main `eb76801`; no feature test
relies on an unmerged app variant. The separate Release trackpad review retains the source,
measurements and limitations in #114's record.

The final implementation PR #305 passed full local CI on merge `0a7d850`, base `8bb7c4d`,
head `d8de303`, then merged as `eb76801`. The gate included 708 GPU-required engine tests
(eight ignored), 55 app tests, CLI smoke, schema checks and performance budgets/comparison.
Overview #301 and raster-continuity #303 also passed their exact current-main gates before
merging. The older layer-tree, extent and projection handoffs are complete and linked above.

## Approved deferrals

- **M4 #272/#273:** asynchronous vector-tile fetching/progressive drawing and read-only
  tile attributes. Missing vector tiles can still delay the render worker; raster
  background-loading acceptance does not cover that work.
- **M5 #211:** knockout composition. PLAN also assigns the layout attribution block to
  M5; tile-source attribution is already preserved.
- **M6 #286/#155:** measured canvas-performance shortfalls, clean tracing/M2 Air validation,
  and existing inspector/group accessibility naming.
- **M6 #293:** the owner approved **“Move #293 to M6, keep it open.”** The original Save
  activity-semaphore hang remains confirmed but unreproduced. On recurrence, preserve the
  live process and capture the unfinished continuation and file-presenter events. Do not
  infer resolution from clean stress runs or add speculative serialization overrides.
  [Approved disposition](https://github.com/johnymontana/better-cartography/issues/293#issuecomment-6110356115).

## Local CI and merge policy

Hosted Actions is unavailable because its budget is exhausted. Run
`CARTO_REQUIRE_GPU=1 scripts/local-ci.sh <pr>` as the complete substitute: formatting,
strict all-target Clippy, schemas, GPU-required workspace tests, label/scene budgets,
conditional interleaved scene comparison, CLI smoke renders/export, bindings, app build
and app tests. Keep measurement windows free of other builds and renders.

Merge sequentially. Capture `LOCAL CI PASSED <merge> base <base> head <head>`, then fetch
and recheck current main, PR state/head and both tested merge parents immediately before
merging. A moved base or head requires a fresh full run. Since 2026-10-13 a train
(`scripts/local-ci.sh A B C`) may gate several approved pull requests with one run: its receipt
lists the heads in merge order and the resulting `LOCAL CI tree`; merge in that order and
confirm main's tree equals it, otherwise rerun. The receipt also records whether the app job
ran or was skipped for lack of app-affecting changes and which test runner ran. Review resolved integration seams,
including data invalidation, prepared-import Undo ordering, effective raster cache paths,
schemas and source lists. Keep the CI worktree/cache exclusive, coordinate app replacement,
and update root main only by clean fast-forward. Future changes must preserve the accepted
behavior or explicitly update the evidence and tracked scope.
