# Mac app smoke test

Use **Actions → Mac app smoke → Run workflow** and choose a branch containing the smoke test.
Before the workflow reaches the default branch, a maintainer can also opt in by pushing the
exact revision to a branch under `codex/mac-ui-smoke/`. Each such push starts one run.
Ordinary pull requests, approvals and pushes to main do not trigger it. It is separate
from the required merge checks and never installs a model.

The standard `xcode-27` runner builds the shipping app sources in Debug with a release-profile
Rust engine, the verified Tetons sample and one test-only Metal readback hook.
The smoke build enables a loopback replay of the synthetic HydroRIVERS archive.
It exercises Add without contacting the publisher or accepting data terms.
Rebuild with `scripts/build-engine.sh release` for normal app use.
`app/project-smoke.yml` includes the normal XcodeGen project. The MacSmoke scheme loads
XCTest inside the running AppKit application. The normal `make app-test` stays hostless.

## Focused Studio checks

With the same bindings and bundled sample, run `scripts/studio-ui-smoke.sh` locally.
The separate StudioSmoke scheme opens disposable sample copies with isolated defaults.
It opens Welcome at the default and minimum sizes and checks offline Help, missing-file
recovery and reopening a copied sample package through the isolated recent-document list.
It saves a fresh Tetons map in Workbench, forks it in Drawing Board, reverts the child
and saves again in Proof Room. Duplicate and both reopened files must preserve distinct
identities and layer names. The original project bytes must stay unchanged.
The calculation and join check filters Rivers down to two features, reviews
all 24 before cancelling a calculation, refuses duplicate CSV keys, applies
a corrected file and verifies two exact text identifiers. Detach must
preserve the values. Undo restores the mapping and then removes the join.
The width check opens the scope sheet on filtered Rivers, counts all 24,
applies By Name to both Snake River reaches and undoes it. It refuses a stale
selection and saves one selected reach. Reopening must show one width of
1.2 pt and 23 of 0.8 pt, with the other style properties unchanged.
The symbol check applies Roads to the disposable Rivers geometry. It edits
the casing dash and offset, refuses invalid SQL, corrects the filter and undoes
just that edit. It checks the saved style, engine preview and SVG paint order.
The table check filters Rivers to the two Snake River reaches, selects the second,
sorts by HUC8 in both directions, locates the same feature, refreshes and clears
the filter. It compares NSTableView, map, host payload and inspector selection.
The canvas check locates one real Rivers feature through the attribute table. It
compares its selection outline to the engine extent at the settled scale. A cancelled
pinch, a resize and switching to Drawing Board must preserve the project revision.
The command check uses the View menu, types into the label sheet and checks its own
Undo. It cancels one placement before committing another and traverses Move Label
with the document’s Undo manager.
It tests the Rivers SQL draft and insertion range at outer widths of 1100, 1099, 900,
899 and 800 points, including a 500-point window height and expansion to 1280.
It also edits the Rivers stroke width, checks the complete engine rule before and after
Undo and verifies focus, units and selection in light, dark and high-contrast appearances.
For the contrast capture, the test adds the same Increase Contrast and Reduce Transparency
inputs used by the native component previews. Only the sample panels receive those inputs.
The test leaves system accessibility preferences alone.
The script prints the local output directory for the Xcode result and window captures.
ScreenCaptureKit targets only the test process’s sample, Welcome or Help window.
Run this separately from other Xcode builds in the same worktree.

## What MacSmoke checks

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
  cancel a run, then run again with two selected keys. Switch to Drawing Board while
  it runs, return to Geoprocessing and check the same preview after a second round trip.
  Add the result and exercise Undo and Redo.
  Edit the source, preview the changed rows and verify replacement and Undo retain the
  layer identity. The two previews are saved in `extract.png` and `extract-rerun.png`.
- In **Catalog → Elevation**, add GEBCO 2026 with source types for the bundled Solent coast.
  Check the 1,152 category assignments and credit, capture `catalog-gebco.png`, then require
  identical native GeoTIFF exports and source evidence before and after reopening offline.
- Select the synthetic Berlin district, choose Buildings and keep height with split
  batches. Review the plan in `overture-district.png`, reject an unlisted field, then
  run Add against two local GeoParquet parts. Expect three clipped features, 17,419
  downloaded bytes and a matching local subset checksum. Capture the resulting
  map in `overture-subset.png`.
- Browse the loopback WMS in **Catalog → My Sources → Add Source**. Refuse
  an unknown layer, inspect route 200 of 205 and save `catalog-layer-200.png`.
  Check the preview in `catalog-display-plan.png`. The server returns an image
  only for the reviewed style, date, size and latitude-first extent. Add the
  image and use **Prepare Offline** to verify its local checksum.
- Save the loopback station collection in **My Sources** and capture
  `catalog-saved-service.png`. Choose **Review Plan** on that saved row.
  Verify the collection and edition in `catalog-saved-feature-plan.png`.
  Leave the licence unconfirmed and check that no import starts.
- Open **Public Catalogs** and capture the cached results in `catalog-directory.png`.
  Send a search to the isolated loopback service with the area option off, then
  repeat it with the Tetons view included. Check the bounds in the second request
  and capture the result in `catalog-directory-online.png`. Neither request
  contacts a public portal.
- Review **OpenStreetMap → Liechtenstein · Trails** and verify that Add requires
  confirmation of the entire file in `catalog-osm.png`. No regional download starts.
  Decline and then confirm ODbL for the synthetic border fixture. Run **Add to Map**
  through the mounted Catalog and capture its completed job in `catalog-osm-add.png`.
  Check the resulting editable vector layer, both rows, the incomplete relation,
  the reviewed digest and the OpenStreetMap credit.
- Inspect both FIRMS windows and check the missing-account refusal in
  `catalog-firms.png`. On a separate map, review the three-day NOAA-20 window
  for the recorded area and run **Add to Map**. The smoke engine can only replay
  the [public CSV excerpt](../testdata/firms/README.md) from memory. It needs no
  NASA key and cannot send a FIRMS request. Capture the completed job in
  `catalog-firms-add.png`. Reopen without the fixture profile and check all 15
  detections. At the simulated three-hour cutoff, capture the stale inspector
  in `catalog-firms-reopened.png` and verify that even a credited page cannot print.
- Compare all three unchecked outdoor listings in `catalog-outdoors.png`.
  The app verifies the synthetic USFS MapServer layer on loopback. A test-only
  comparison row shows this local service in `catalog-outdoors-review.png`.
  Exercise **Review Layers**, refuse Add before licence review, then add the
  editable trail and verify the winter closure and motor-use field. Rust tests
  separately cover the portal identity checks and the three publishers.
- Open **Suggested for This Map → Hiking → Customize sources**. Remove
  relief and water, review the group in `catalog-hiking-review.png` and run
  Add with only the loopback paths and places fixtures. Prepare Offline
  verifies the saved paths subset. Capture `catalog-hiking-offline.png` after
  checking the job, group and child IDs.
- The script launches the app twice with the same private fixture server and journal.
  In the first launch, one hosted test starts a local Catalog transfer, stops after a
  verified range and closes the saved package. The full suite runs in a new app
  process. It opens the original document, rebuilds the plan and checks the paused job,
  budget, byte counts and request count before recording `catalog-transfer.png`.
  Only then does it resume and verify range reuse, measured storage, Prepare Offline
  and reopening the saved copy. The private comparison file stays outside the evidence
  directory. Edit Dunmore’s name locally, then compare
  with a second pinned delivery that changes both the name and population.
  Capture the competing names in `catalog-refresh.png` and verify that an
  unresolved choice prevents Apply. Keep the local name and check that the
  population changes from 80 to 92. Undo and redo the refresh, checking the
  resulting values and the saved decision.
- Open **Catalog → Administrative Boundaries → United States → ADM1 → Compare**.
  `catalog-boundaries.png` shows the bundled full and simplified gbOpen editions
  alongside the GADM restriction. `catalog-gbopen.png` shows the simplified plan.
  A separate disposable map compares GADM with a synthetic full gbOpen file.
  Confirm GADM cannot start a job, choose **Review gbOpen Instead → Clip → Add to Map**,
  and capture the completed transfer in `catalog-gbopen-add.png`. The smoke-only
  loopback server supplies `testdata/boundary-examples/multipart.geojson`,
  one fictional unit named Example Islands (`demo-01`). Check the clipped extent
  of both parts, hierarchy, disputed claim, digest and credit. This exercises
  the native Add path without downloading either publisher’s boundary data.
- Compare Census county boundary editions in `catalog-census.png` and add the selected
  counties. Preview a simulated population join against the 2024 boundaries in
  `catalog-acs-join.png`. Check the joined estimate, margin, annotations and source,
  then capture the applied choropleth from the map canvas in `catalog-acs-applied.png`.
- In **Add Source**, inspect the connected `s2-fixture` collection on loopback and record
  its synthetic licence. **Find Scenes** reads four scenes across two pages. Choose
  `s2-32632`, set the fixed 0–0.3 stretch, then **Add to Map**. Save and close the map,
  stop the fixture server and reopen the package. Verify the scene date, three band
  reads and the 8 × 10 grid. Check that the saved snapshot cannot grant print rights.
  Reapply the same inspection and terms offline, verify that an uncredited export fails,
  then export a credited 400 × 500 page and check the blue pixels. The artifact includes
  the page Export sheet in
  `catalog-connected-stac.png` and the PNG in `catalog-connected-stac-export.png`.
- The separate `catalog-sentinel-c1.png` capture shows the bundled **Sentinel-2 Collection 1**
  plan before any provider contact. The connected fixture exercises the shared imagery
  workflow. Collection 1 mask reads and band previews have separate engine tests.
- Open **Window → Welcome** through the responder chain and press Return for the default
  **Open Sample** action. Require an untitled Tetons document with its four layers, a current Final terrain
  image, placed vector labels and a nonblank Metal drawable.
- Use View to switch the same document through Workbench, Drawing Board and Proof Room.
  Require a rendered map preview, then restore the map, selection, revision and Undo name.
  Verify a nonblank Metal frame with Final terrain and placed labels both before leaving
  Workbench and after returning. The three mode comparisons use ScreenCaptureKit
  restricted to this test host’s own sample window, including its native toolbar.
- In a separate sample, compare the lighting before and after softening, then Undo.
  Read the bundled projection skill through a scripted provider. Reopen its conversation
  in Assistant, compare the observed ID, version, hash and operation key, and capture
  `projection-skill.png`. Check that the revision and Undo availability stay unchanged.
  Reopen the projection advice for Iceland and capture `iceland-advice.png`.
  Verify that the CRS and Undo state remain unchanged.
  The script exercises delivery and history. Local-model quality requires separate testing.
- Select the A4 frame in Layout and ask Assistant which required names appear.
  Compare the pin, lake names and Moran’s right margin in `required-names.png`
  with `compose-proof.png`. Have a cartographer inspect the latter at 210 × 297 mm.
  Zero clipped labels cannot establish legibility over the relief edge.
- Inspect the bundled Overture Buildings source in Catalog. Confirm that
  **Check for Updates…** is visible and enabled in Source Health, capture
  `catalog-health.png` and leave the map revision unchanged.
- Select the district layer and ask which map form would help renters.
  Confirm vacant units as a share of all housing units and review the
  thematic fill recommendation in `map-form.png`. Close the brief and
  verify that the selection, styles and Undo action remain unchanged.
- Compare the map typography before and after the proposed changes in color
  and grayscale. Inspect the printed symbols and linked key together in
  `symbols-key-grayscale.png`. Check individual labels and symbols at print size.
- Compare `quiet-proof-before.png` and `quiet-proof-after.png` at A4 size.
  Trace the unchanged route across Mill Crossing and North Bridge. In
  `quiet-basemap.png`, check that only streets and land are proposed.
  Discard preserves the map. After Apply, one Undo restores both layers
  while retaining both pinned names.
- Open **View → Geoprocessing** and use the mounted **Build Terrain Surface** model to run
  100 m contours. Check for a preview without document changes before adding the group.
  Set Lakes opacity to 50% with the same document edit the inspector uses.
- Save a new package through NSDocument, close it, reopen it through Welcome’s Recent maps and NSDocumentController
  and verify identity, persisted contour group, interval, opacity and rendering.
  Verify the two saved Overture references in the project folder and capture
  `catalog-library.png` before returning to the map.
- Export from the settled reopened canvas before resizing it for the brief.
  Open **File → Export Map…** and use the sheet's runner for an 800 × 1,000 px PNG and a
  physical SVG at the default canvas size and 144 dpi. Log the SVG sample dimensions.
  Verify the PNG signature and dimensions and the presence of raster and vector
  content in the SVG. Both relief surfaces remain visible. The SVG writer reserves
  memory as the XML grows. Exports still have to fit the shared terrain budget.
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
- Follow the [visitor PDF review](qa/visitor-map-assistant.md) on a fresh sample.
  Compare `visitor-first-proof.png` with `visitor-delivery-proof.png` after
  the title edit. Check `smoke.log` for each proof's `LABEL-01` counts and
  `visitor-delivery.png` for the receipt. The test checks Colter Bay Village
  in the PDF and the saved pin coordinates in the map. Inspect names and
  credits at A4 size separately.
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

The Catalog coverage test opens its own Tetons sample in Catalog. It waits
for each area preview before changing the area, keeping those reads separate
from the Studio mode checks and the two-surface export.

The test uses controllers for recipe buttons, selection, opacity and export choices.
It supplies private temporary paths in place of Save and Open dialogs. It does not
test mouse hit targets, keyboard shortcuts, sandbox file grants or perceived display
quality. It requires a graphical session and Metal. Missing prerequisites, failed
exports, missing captures, skipped tests and zero tests fail the run.

The app runs the XCTest cases serially on one display. The script checks the exact count. Color,
typography, layout and spatial analysis use separate cases so a failed
comparison cannot hide the results of the other workflows. District
classification, proportional circles, the vacancy PNG, the visitor PDF
and each hiking PDF have their own test and document. A stopped or failed
case cannot count as a pass. The complete test step has two hours, including
Xcode compilation. Each XCTest retains its 1,500-second limit.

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

Choose **File → New**, then **View → Show Assistant** in Full Agent and ask
“Make a hiking map for this valley with trails, landmarks, contour lines and
a key. I want a printable page.” Select PDF and enter the area and audience.
Use **Review Plan** to open the brief. Choose **Guide me through the hiking
map**. Return to **Conversation → Hiking map** after each review. Closing
the guide clears its choices and leaves your edits in place.

Frame the area before choosing **Compare sources for this view**. Catalog uses
the visible extent. Check coverage, licence, release, size and credits before
Add. A transportation dataset may contain roads without usable paths. Decline
the download for the two local exercises below. Inspect each vector separately.
Place paths and points above contours. Confirm each layer. Check the line,
markers and names before accepting the proposed styles. Editing a trail should
invalidate only that choice. Replacing elevation also invalidates the contours.

Each scripted Mac test refuses a malformed file, checks the index contours,
makes a manual edit and rechecks it, stops before publication and approves
one PDF. Each uses a 470 × 565 pt frame on A4 portrait with a linked key and
a navigation warning. Inspect the proof at trim size. Verify the names, credits
and key in the PDF and check the pin after reopening the editable package.

### Fictional Valley

Use [two trails](../evals/skills/data/hiking-trails.geojson) and
[three landmarks](../evals/skills/data/hiking-landmarks.geojson) for cartography
students. All markers coincide with stored trail vertices. These synthetic
CC0 inputs cover approximately 380 × 495 m near 100° W, 40.5° N. The
[CC0 DEM](../testdata/catalog-fixtures/raster/dem-4269-1as.tif) is a 16 × 16
artificial ramp in NAD83 with heights from 1,500 to 1,665 m. Use EPSG 26914,
a 30 m grid and 20 m contours with every fifth line emphasized. Check the
1,600 m index and the Trailhead label below the trail. Review the page at
1∶2,800 in the `hiking-*` captures. This exercise contains no real geography.

### West shore of Jenny Lake

Use the [pinned public-domain inputs](../testdata/hiking/sources.json) for
cartography students in Grand Teton National Park, Wyoming. The manifest
records the query, archives, derivations, coordinate systems and checksums.
The November 2026 GNIS extract is independent of the Tetons sample.

1. Center the view near 110.75° W, 43.76667° N. Compare the Catalog coverage
   with the view. For live acceptance, also test failed acquisition and confirm
   that neither refusal nor failure creates a layer or publishes a file.
2. Inspect the trail and landmark files under `testdata/hiking/`. Expect 11
   original National Park Service segments (1,716 vertices) and three GNIS
   points. Check `sourcefeatureid` and `gnis_id`. Use the name field. Keep
   Hidden Falls separate from the overlook trail. Nine segments form a circuit.
   The sample covers only part of the network. All opening seasons are unknown.
3. Choose EPSG 26912 for the map and terrain processing. Inspect band 1 of
   `elevation.tif`. Expect 96 × 72 cells at one arc-second in NAD83. Choose
   **Metres** from the 3DEP metadata and reinspect. Prepare a 30 m grid and
   review 20 m contours including the heavier 2,200 m index.
4. Check the `jenny-*` captures at 1∶9,000. Verify the credit lines for the
   National Park Service via USGS The National Map (March 2026), USGS GNIS
   and USGS 3DEP. Confirm the page warns that access and conditions are
   unverified. This exercise does not establish trail safety or access.
5. Repeat with a supported local model and have a cartographer inspect the
   actual file at trim size against the source geometry. Record the model,
   revisions, warnings, corrections and permitted captures in the PR.
   A scripted local replay cannot establish those results.

## Replay on a development Mac

Use an idle graphical session, an Apple silicon Mac with macOS 27 and Xcode 27, and
the [build dependencies](../README.md#building), including the Metal toolchain.
The hosted workflow checks [the audited PROJ version](../.github/actions/native-dependencies/action.yml).
From the repository root run

```sh
scripts/build-engine.sh smoke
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

The Studio Activity checks use the sample terrain surface and a second
disposable map. The acquisition test starts the committed Catalog fixture
server on a dynamically assigned IPv4 loopback port. It stops the first
request, retries the exact plan, and checks one layer after completion.
No provider credentials or public network are used. The app and activity
popover are captured as separate current-process windows.

The Layers check moves Rivers in drawing order, protects it from the
assistant, verifies a manual rename, captures both sizes, and undoes all
three edits. Also try filtering to Rivers and using Option–Up and
Option–Down with the list focused in the regular app.
