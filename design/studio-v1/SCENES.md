# One terrain model, two guide proofs

[3D backlog](../../docs/design/studio-scenes.md) · [Proposed SC-01–05](../../docs/design/studio.md#proposed-scene-contract) · [Scene routes](../../docs/design/studio-routes.md#proposed-scene-routes) · [Real revision study](REVISION-STUDY.md)

| Workbench · SC-02 | Drawing Board · SC-03 | Proof Room · SC-04 |
| --- | --- | --- |
| [![Teton Range and camera inspector](scenes/workbench.png)](scenes/workbench.png) | [![Reversed camera for this frame only](scenes/local-camera.png)](scenes/local-camera.png) | [![Proof finding for two hidden markers](scenes/preflight.png)](scenes/preflight.png) |
| Explore a saved view. | The dashed edge identifies content editing. | Compare the proof or [flip at 800 × 500](scenes/compact.png). |

These are captures of the browser prototype. Keep the original 19 Studio board numbers for the map study.

**Can an author change a guide illustration without changing the terrain sent to an artist?** Ask the author to predict which outputs will change before each edit. Record their first wrong turn, the words they relied on and whether they recovered without help.

## Set up

Open [studies.html](studies.html) locally and choose **3D Scene**, or [launch the Mac study](README.md#open-the-study) and choose **Studio → 3D Scene**. On the Mac, ⌘1, ⌘2 and ⌘3 switch rooms. Switching between **Map** and **3D Scene** should preserve each study’s place. Reloading the browser or quitting the app clears the study.

For a single offline file, run `python3 design/studio-v1/bundle-study.py /path/to/Studio-3D.html` from the repository root. The bundle opens directly in 3D.

## What carries between modes

This [milestone 21](https://github.com/johnymontana/better-cartography/milestone/21) study extends Studio v1 at `51a9587e`. **3D Scene** is the subject. All three modes share the selected scene, its views, pages, layers and undo history. Changing modes creates no page. The browser and the Mac host use the same interactive scene controls.

| Starting point | Action | What to check on return |
| --- | --- | --- |
| Workbench → New Scene | Try **No terrain linked**, then choose the local surface. Start with the Valley approach. | The name survives the unavailable source. The new scene has one view and zero pages. Its terrain remains in metres. |
| Scene → Camera | Orbit, Space-drag to pan, scroll to zoom or type an exact value. **Save View…** creates a new camera. **Update** lists affected pages before changing the selected view. | Reset restores the selected camera. The height multiplier affects the illustration. The model has its own height setting. |
| Drawing Board → Terrain Frame | Use **Insert Terrain Frame…** twice for one saved view. Move a box, then double-click it and orbit. | Page placement and the local camera have separate undo steps. A shared update moves the linked view on one page. The other keeps its local camera until Reset. |
| Proof Room → Compare | Inspect the saved view and recipient preview. Check **What carries over**. | At narrow widths **Show saved view** and **Show recipient** flip between the two. Reopen the inspector with **Review**. |
| Proof Room → Edit this frame | Correct an obstructed marker or reset the placement if the frame crosses the title or credit. | **Publish…** returns to that page and its settings. Preflight runs again. The previous receipt is still readable if the result is stale. |

The terrain has one fixed crop. Heading is clockwise from grid north. Tilt is measured down from horizontal. Height scales elevations above 1,900 m. A nominal 42 km view width fits the full sample and can leave margins to accommodate the canvas shape. The sample tests four required lake markers on each guide page. A guide represents one 36 × 24 inch page with one Terrain Frame. A receipt records the simulated destination and settings.

## Moderator guide

Give the author the prompts in order. Keep the checks for the observer.

| Prompt | Observe |
| --- | --- |
| “Make a scene from the Tetons elevation data. There’s no page yet.” | In Workbench, can the author find **New Scene**, name it and identify the USGS surface and units? Start with **Valley approach**. |
| “Save a view for the guide from the east. Explore the opposite side and find the first view again.” | At heading 270°, tilt 25° and height 2×, choose **Save View…** and name it *Guide*. Try **Reverse** and **Reset**. Can they distinguish exploring from saving? |
| “The artist needs a model at true scale. What will they get?” | In Proof Room, check **3D model** at 1× before adding a page. Ask what happens to editorial labels and origin data. Review the transfer, choose **Simulate publish** and inspect the receipt. |
| “Try the opposite side just for the printed guide.” | In **Print & image**, place *Guide* with **Insert Terrain Frame…**. In Drawing Board, choose **Edit Terrain Contents** and **Reverse**. Can the author explain **Local camera**? |
| “The editor needs all four lakes. Check the proof and fix it.” | At 90° heading the ridge hides Leigh and Phelps. In Proof Room, choose **Edit this frame**. Try **Compare bearings…**, dismiss it and **Reset** to restore the link. Return to the guide proof. Are all four visible? Is the GLB still current? |
| “What would you share online or send to a fabricator?” | Change the fields in **Interactive web**. Under **Physical relief**, reduce width from 240 to 140 mm. Does the author recognize why the 140 × 210 mm relief now fits a 220 mm bed? |

## Recovery and access

1. Return to **3D model**. Change the material. Can the author explain **Stale**? Review again, choose **Rebuild preview**, then **Stop**. Check **View last receipt** for the previous material. Retry and check the new receipt.
2. Repeat the frame repair using only the keyboard at 800 × 500. Check focus return, Inspector access, units and the named remedy with enlarged text, reduced motion and VoiceOver. Cross 899/900 and 1099/1100 while typing a name. Record lost input, color-only cues and any untested configurations.

## Mac handoff

On Apple silicon with macOS 27 and Xcode 27, run `./design/studio-v1/run.sh`. Record the OS, Xcode version, build, observed results and skips in the PR. This check covers the independent study.

1. In Map, select Drawing Board. Choose Studio › 3D Scene. Start New Scene, enter a name and choose Map while the sheet is open. The name should remain available. Cancel or create, then use ⌘1, ⌘2 and ⌘3. Verify the selected room and keyboard focus.
2. Review the model transfer, start Simulate publish and immediately try Map. Stop must remain reachable. Press ⌘. before completion. Verify there is no new receipt. Retry to completion, dismiss the receipt, switch to Map and confirm its original mode. Return to 3D Scene and check the receipt and scene state.
3. Run the two-frame repair above with keyboard and VoiceOver. Check that Undo follows the active study. After quitting and reopening, expect the original sample. The production [two-window and persistence checks](../../docs/design/studio.md#proposed-scene-contract) belong to the later implementation.

## What this study can show

The browser and Mac study share a local interactive scene. [USGS 3DEP tile n44w111 and NHD water](../../testdata/tetons/sources.json) are public domain. The [Tetons reference](https://github.com/johnymontana/better-cartography/blob/8f3384016852ce6cc0d5603afafa31930fee1d55/design/3d-scenes-v2/reference.py) uses a 25 m grid in EPSG:26912. The study samples it at 50 m and tests sightlines to individual lake anchors. These checks measure neither the hidden fraction of a lake nor survey accuracy.

The small [offline illustration](Studio/Sources/Studio/Resources/terrain-data.js) uses the crop from that reference. To reproduce it, follow the [reference preparation](https://github.com/johnymontana/better-cartography/blob/8f3384016852ce6cc0d5603afafa31930fee1d55/design/3d-scenes-v2/README.md) with the verified full tile. Reduce the three rasters in non-overlapping 2 × 2 blocks, row by row from the north. Round mean heights to whole metres. Sum each binary mask separately. The fixture header describes the encoding. Keep the source tile, intermediates and generated models outside Git.

Map and scene histories are separate in the prototype. The proposed product shares one document. Scene publishing simulates review and receipts. It writes no files, validates no formats, contacts no host and controls no printer.

Use [Studio ST-03, 05–06, 10 and 14–15](../../docs/design/studio.md) with [the v2 proposal §§06–07 and 12–15](https://github.com/johnymontana/better-cartography/blob/8f3384016852ce6cc0d5603afafa31930fee1d55/docs/design/3d-scenes/plan.md). [#1267](https://github.com/johnymontana/better-cartography/issues/1267) requires evidence from real revision briefs. [#1300](https://github.com/johnymontana/better-cartography/issues/1300) requires measured outputs before further investment.
