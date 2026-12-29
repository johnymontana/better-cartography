# Mac app smoke test

Use **Actions → Mac app smoke → Run workflow** and choose a branch containing the smoke test.
Before the workflow reaches the default branch, a maintainer can also opt in by pushing the
exact revision to a branch under `codex/mac-ui-smoke/`. Each such push starts one run.
Ordinary pull requests, approvals and pushes to main do not trigger it. It is separate
from the required merge checks and never installs a model.

The standard `xcode-27` runner builds the shipping app sources in Debug with the release
Rust engine, the verified Tetons sample and one test-only Metal readback hook.
`app/project-smoke.yml` includes the normal XcodeGen project. The MacSmoke scheme loads
XCTest inside the running AppKit application. The normal `make app-test` stays hostless.

## What it checks

- Import three trailheads into a fresh map. In **View → Geoprocessing → Extract Vector**,
  cancel a run, preview two selected keys and add the result. Exercise Undo and Redo.
  Edit the source, preview the changed rows and verify replacement and Undo retain the
  layer identity. The two previews are saved in `extract.png` and `extract-rerun.png`.
- Open **Window → Welcome** through the responder chain and press the native **Open Sample**
  button. Require an untitled Tetons document with its four layers, a current Final terrain
  image, placed vector labels and a nonblank Metal drawable.
- In a separate sample, compare the lighting before and after softening, then Undo.
  Read the bundled projection skill through a scripted provider. Reopen its conversation
  in Assistant, compare the observed ID, version, hash and operation key, and capture
  `projection-skill.png`. Check that the revision and Undo availability stay unchanged.
  The script exercises delivery and history. Local-model quality requires separate testing.
- Inspect the bundled Overture Buildings source in Catalog. Confirm that
  **Check for Updates…** is visible and enabled in Source Health, capture
  `catalog-health.png` and leave the map revision unchanged.
- Compare the map typography before and after the proposed changes in color
  and grayscale. Inspect the printed symbols and linked key together in
  `symbols-key-grayscale.png`. Check individual labels and symbols at print size.
- Open **View → Geoprocessing** and use the mounted **Build Terrain Surface** model to run
  100 m contours. Check for a preview without document changes before adding the group.
  Set Lakes opacity to 50% with the same document edit the inspector uses.
- Save a new package through NSDocument, close it, reopen it through NSDocumentController
  and verify identity, persisted contour group, interval, opacity and rendering.
- Ask Assistant for [the documented walk](route-profile.md#native-verification)
  from an A4 Layout page. Inspect `route-profile.png` and `route-profile.pdf`.
  The script checks the first height, distance, preview invalidation, editable
  paths and text, Undo/Redo, PDFKit title and page width and the reopened recipe.
  Inspect the plotted trace and typography at final size separately.
- In the reopened map's Assistant, request an A4 visitor map, change its orientation
  and pin a placed label in the brief. Capture `map-brief.png` and verify that the
  document stays clean with the same revision and Undo availability.
- Plan an A4 visitor PDF in that window and in a fresh sample copy with the
  terrain layer removed. Capture `visitor-plan.png` and
  `visitor-plan-needs-elevation.png`. Verify that only the copy needs
  elevation and that neither plan edits the document.
- Prepare the synthetic 1-arc-second DEM and ask for 20 m contours. Inspect
  `contours-ready.png` and `contours-hierarchy.png`. Check the 1,600 m index
  contour, the source lineage and the two stroke weights after Add.
- Ask for an overview at 0.3 mm and 1∶10,000 on the projected shared seam.
  Compare `coverage-detail.png` and `coverage-overview.png`, verify 18 and 10
  vertices, protect west, reject an overlap and export the original coordinates.
- Zoom a disposable sample and ask to save the visible view as an 800 × 1000
  PNG. Capture `visible-map-export.png`. Cancel and deny replacement first,
  then approve the visible and all-data jobs. Compare both images, relief
  tones and the unchanged map, revision and Undo history.
- Open the Iceland study polygon. Ask which projection fits Iceland and choose
  **Compare areas**. Capture `iceland-area-comparison.png`. Apply the equal-area
  display, check the feature measurement and source CRS, then Undo.
- Ask to import a local GeoPackage. Review the fixture in the native sheet,
  select only `sites` and verify its two rows against the resulting layer ID.
  Capture `local-intake.png` and `local-intake-result.png`.
- Request a local elevation GeoTIFF and inspect the 8 × 8 feet fixture.
  Prepare a 250 m grid in EPSG:32632, then add and verify its managed source.
  Capture `terrain-intake.png` and `terrain-intake-result.png`.
- Ask for trails and elevation in a fresh sample. Verify that an unknown
  place prompts for clarification before generation. Ask for “this valley”,
  check that the existing terrain is reused, then open Transportation in
  Catalog without starting a public download. Capture `workflow-sources.png`
  and `workflow-source-catalog.png`.
- Request places in a separate disposable map. Open the suggestion in Catalog
  and use Add to Map against the committed GeoJSON on a temporary loopback
  server. Compare the proposed design, Apply, and explicitly review the map.
  Capture `workflow-catalog.png`, `workflow-review.png` and `workflow-continued.png`.
  Check that the assistant made no export request.
- Revise a working title and Continue without downloading the source again.
  Capture `workflow-title.png`. Start an Add for a different area, Stop,
  wait for its actual terminal result, save and reopen the test map.
  Capture `workflow-reopened.png` with the paused checkpoint in Assistant.
- Export from the settled reopened canvas before resizing it for the brief.
  Open **File → Export…** and use the sheet's runner for an 800 × 1,000 px PNG and a
  physical SVG at the default canvas size and 144 dpi. Log the SVG sample dimensions.
  Verify the PNG signature and dimensions and the presence of raster and vector
  content in the SVG. Both relief surfaces remain visible. The SVG writer reserves
  memory as the XML grows. Exports still have to fit the shared terrain budget.

The test uses controllers for recipe buttons, selection, opacity and export choices.
It supplies private temporary paths in place of Save and Open dialogs. It does not
test mouse hit targets, keyboard shortcuts, sandbox file grants or perceived display
quality. It requires a graphical session and Metal. Missing prerequisites, failed
exports, missing captures, skipped tests and zero tests fail the run.

The application runs 24 XCTest cases serially. Color, typography, layout and
spatial analysis use separate cases so a failed comparison cannot hide the
results of the remaining workflows. District classification,
proportional circles, the vacancy PNG, the visitor PDF and the hiking PDF each
use a separate test and document. A stopped or failed case cannot count as
a pass. The complete test step has two hours, including Xcode compilation.
Each XCTest retains its 1,500-second limit.

Reopening rebuilds both relief surfaces. Both the original and the new shaded
relief must have reached Final quality. Each checked render and export has a
five-minute deadline. While waiting for a frame, the test logs the terrain state,
label count and number of settled draws every 15 seconds. A preview, a stale
frame or a timeout fails the check.

Download `mac-ui-smoke-<run>-<attempt>` from the run for up to three days.
AppKit content captures can omit Metal surfaces. The separate `*-metal.png` files are
read directly from this app's settled drawables before presentation. The artifact also
includes the test's progress log and Xcode result summary when available. Inspect
the job log for build or launch failures. No desktop, document package, conversation
store, model or full result bundle is uploaded.

## A hiking map from a new document

Use **File → New → View → Assistant** in Full Agent. Ask “Make a hiking map for this valley with trails, landmarks, contour lines and a key. I want a printable page.” In the brief, choose PDF and specify the audience and area. Choose **Guide me through the hiking map**. Reopen **Hiking map** after each review. Closing the guide drops the transient choices. The edited layers and page stay in the document.

- Frame the intended area before choosing **Compare sources for this view**. Catalog uses the actual view. An area name alone does not locate a valley. Inspect coverage, licence, release, estimated size and exact attribution before Add. A transportation product can include roads without any usable paths. The user confirms trail identity and access separately.
- The reproducible offline exercise uses **Fictional Valley** for cartography students. Its [two trails](../evals/skills/data/hiking-trails.geojson) and [three landmarks](../evals/skills/data/hiking-landmarks.geojson) are original synthetic CC0-1.0 fixtures. The [CC0 DEM](../testdata/catalog-fixtures/raster/dem-4269-1as.tif) is a 16×16 artificial ramp in NAD83, with elevations from 1,500 to 1,665 metres. The test area is about 380 × 495 m, bounded by −100°, 40.495556° and −99.995556°, 40.5°. All three markers coincide with stored trail vertices. None of these files describes actual geography or access.
- Decline the Catalog download. Inspect and add each local vector separately. Check the projection, then use EPSG 26914 for this exercise. Inspect the DEM, prepare a 30 m grid and add it. Confirm the elevation layer and review **20 m** contours, with every fifth line heavier. Place paths and points above contours. Select and confirm each input. Check the trail stroke and the three names against the source before accepting the proposal. A change to the trail requires checking that layer again. Replacing elevation also invalidates the contour choice.
- Fit the view on an A4 page. In Layout, leave space for the title and a linked legend. The example uses a 470 × 565 pt frame at 1∶2,800. Add the local credits and a clear navigation disclaimer. Check the proof before authorizing the exact PDF destination.
- MacSmoke scripts the SDK calls. It declines acquisition, rejects a malformed local file, checks the 1,600 m index contour, edits a trail name, stops before publication, then approves one export. It opens the PDF with PDFKit and reopens the editable document. Inspect the hiking brief, sources, design, map, Layout, proof and PDF readback images in the artifact.
### West shore of Jenny Lake

Repeat in a new document on a supported local model. Use the [public-domain inputs](../testdata/hiking/sources.json) for a map of Cascade Canyon at the west shore of Jenny Lake, Wyoming, for cartography students. The source list records the exact USGS query, original archives, derivations, coordinate systems and checksums. The Wyoming names file is updated monthly. This exercise pins its November 2026 extract separately from the Tetons sample.

1. Center the view near 110.75° W, 43.76667° N. Compare the Catalog coverage with the view. Try declining a download and separately test a failed acquisition. Verify that neither creates a layer or leads to publication. Use the local files for the repeatable run.
2. Inspect `testdata/hiking/trails.geojson` and `landmarks.geojson` separately. Expect 11 original NPS segments (1,716 vertices) and three GNIS points. Check the `sourcefeatureid` and `gnis_id` fields. Label from `name`. Keep the Hidden Falls point distinct from the Hidden Falls Overlook trail. The nine connected segments on the west shore cover only part of the Jenny Lake trail network. All 11 segments have unknown opening seasons.
3. Set the project and terrain processing CRS to EPSG 26912. Inspect `elevation.tif`, band 1. The source is NAD83, 96 × 72 cells at one arc-second. Select **Metres** using the 3DEP metadata and reinspect. Prepare a 30 m grid. Review 20 m contours, including the heavier 2,200 m index. Keep a clear separation between terrain, linework and names at trim size.
4. Try A4 landscape with a 200 × 150 mm frame centered at easting 520122 m, northing 4845988 m, at 1∶10,000. Add a linked key, a scale and the credit “Trails — National Park Service via USGS The National Map, March 2026. Names and elevation — USGS GNIS and 3DEP.” Mark the page **Cartography exercise only. Access and conditions unverified.** Edit a trail in the document and recheck the affected choices before proofing and approving the PDF.
5. Reopen the document. Have a cartographer compare geometry, names, vertical units, symbols, key and credits with the sources and inspect the independently opened PDF at trim size. Record the model, revisions, warnings, corrections and permitted captures in the PR. The tests exercise input handling and checks on the synthetic journey. They cannot certify this real map for navigation.

## Replay on a development Mac

Use an idle graphical session, an Apple silicon Mac with macOS 27 and Xcode 27, and
the [build dependencies](../README.md#building), including the Metal toolchain.
The hosted workflow checks [the audited PROJ version](../.github/actions/native-dependencies/action.yml).
From the repository root run

```sh
scripts/build-engine.sh release
python3 scripts/prepare-beta-sample.py --fetch-inputs
python3 scripts/prepare-beta-sample.py --profile release
scripts/mac-ui-smoke.sh
```

The script prints the private evidence directory under `/private/tmp`. Its parent
also contains the test package, exports, isolated QA stores and local Xcode result
bundle. Delete that temporary run directory after review. Each invocation uses a
new bundle identifier and starts with no open documents. No Accessibility, Apple
Events or screen-recording grants are needed.
