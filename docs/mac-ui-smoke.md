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

- Browse Natural Earth in a fresh Catalog. Compare scales, reject the UK
  viewpoint at 1:110M and choose de facto. Add Rivers from an isolated,
  preverified cache and use Prepare Offline. Check the edition, credit and
  retained digest. Compare the regional recommendation without changing
  the chosen edition and verify river strokes in the fitted Metal canvas.
  See `natural-earth-scales.png`, `natural-earth-inset.png`,
  `natural-earth-offline.png` and `natural-earth-rivers.png`.
  The test uses no public endpoints.

- Search the Tetons map for **1 m DEM** with local interpretation disabled.
  Wait for the coverage map in `catalog-search.png`. Compare USGS 3DEP,
  Copernicus and AWS Terrain Tiles in `catalog-compare.png`. Check the three
  sources against the same area without starting a job or changing the map.
  The bundled Natural Earth collection fits on one normal page. A separate
  two-row model exercises Show More on the same engine, verifying cursor
  progress, row order and the selected plan. This step does not click Show More.
- Import three trailheads into a fresh map. In **View → Geoprocessing → Extract Vector**,
  cancel a run, preview two selected keys and add the result. Exercise Undo and Redo.
  Edit the source, preview the changed rows and verify replacement and Undo retain the
  layer identity. The two previews are saved in `extract.png` and `extract-rerun.png`.
- Review **OpenStreetMap → Liechtenstein · Trails** and verify that Add requires
  confirmation of the entire file in `catalog-osm.png`. No regional download starts.
  Decline and then confirm ODbL for the synthetic border fixture. Run **Add to Map**
  through the mounted Catalog and capture its completed job in `catalog-osm-add.png`.
  Check the resulting editable vector layer, both rows, the incomplete relation,
  the reviewed digest and the OpenStreetMap credit.
- Select the synthetic Berlin district, choose Buildings and keep height with split
  batches. Review the plan in `overture-district.png`, reject an unlisted field, then
  run Add against two local GeoParquet parts. Expect three clipped features, 17,419
  downloaded bytes and a matching local subset checksum. Capture the resulting
  map in `overture-subset.png`.
- Open **Suggested for This Map → Hiking → Customize sources**. Remove
  relief and water, review the group in `catalog-hiking-review.png` and run
  Add with only the loopback paths and places fixtures. Prepare Offline
  verifies the saved paths subset. Capture `catalog-hiking-offline.png` after
  checking the job, group and child IDs.
- Start a transfer from the local Catalog fixture. Stop after the first verified range,
  close and reopen the saved package, and record the paused plan in `catalog-transfer.png`.
  Resume the exact job, verify range reuse and measured storage, then prepare the layer
  offline and reopen the saved copy.
- Open **Window → Welcome** through the responder chain and press the native **Open Sample**
  button. Require an untitled Tetons document with its four layers, a current Final terrain
  image, placed vector labels and a nonblank Metal drawable.
- Read the bundled projection skill through a scripted provider. Reopen its conversation
  in Assistant, compare the observed ID, version, hash and operation key, and capture
  `projection-skill.png`. Check that the revision and Undo availability stay unchanged.
  Reopen the projection advice for Iceland and capture `iceland-advice.png`.
  Verify that the CRS and Undo state remain unchanged.
  The script exercises delivery and history. Local-model quality requires separate testing.
- Open **View → Geoprocessing** and use the mounted **Build Terrain Surface** model to run
  100 m contours. Check for a preview without document changes before adding the group.
  Set Lakes opacity to 50% with the same document edit the inspector uses.
- Save a new package through NSDocument, close it, reopen it through NSDocumentController
  and verify identity, persisted contour group, interval, opacity and rendering.
- In the reopened map's Assistant, request an A4 visitor map, change its orientation
  and pin a placed label in the brief. Capture `map-brief.png` and verify that the
  document stays clean with the same revision and Undo availability.
- Plan an A4 visitor PDF in that window and in a fresh sample copy with the
  terrain layer removed. Capture `visitor-plan.png` and
  `visitor-plan-needs-elevation.png`. Verify that only the copy needs
  elevation and that neither plan edits the document.
- Request places in a separate disposable map. Open the suggestion in Catalog
  and use Add to Map against the committed GeoJSON on a temporary loopback
  server. Compare the proposed design, Apply, and explicitly review the map.
  Capture `workflow-catalog.png`, `workflow-review.png` and `workflow-continued.png`.
  Check that the assistant made no export request.
- Open **File → Export…** and use the sheet's runner for an 800 × 1,000 px PNG and a
  physical SVG at the default canvas size and 144 dpi. Log the SVG sample dimensions.
  Verify the PNG signature and dimensions and the presence of raster and vector
  content in the SVG. Both relief surfaces remain visible. The SVG writer reserves
  memory as the XML grows. Exports still have to fit the shared terrain budget.

The test uses controllers for recipe buttons, selection, opacity and export choices.
It supplies private temporary paths in place of Save and Open dialogs. It does not
test mouse hit targets, keyboard shortcuts, sandbox file grants or perceived display
quality. It requires a graphical session and Metal. Missing prerequisites, failed
exports, missing captures, skipped tests and zero tests fail the run.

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

To also exercise **Add to Map** with a local copy of the
[verified Liechtenstein edition](osm-pbf.md), supply its path after reviewing
the ODbL terms. The smoke test checks the file against the selected region’s
size and SHA-256 before Add. It uses the local importer and captures the
completed job in `catalog-osm-pinned-add.png`. The Geofabrik transport is
outside this offline test.

```sh
CARTO_SMOKE_OSM_PBF=/path/to/liechtenstein-260101.osm.pbf scripts/mac-ui-smoke.sh
```

The script prints the private evidence directory under `/private/tmp`. Its parent
also contains the test package, exports, isolated QA stores and local Xcode result
bundle. Delete that temporary run directory after review. Each invocation uses a
new bundle identifier and starts with no open documents. No Accessibility, Apple
Events or screen-recording grants are needed.
