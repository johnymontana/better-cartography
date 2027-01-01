# Cartography Studio

**A standalone SwiftUI design prototype for Apple silicon and macOS 27.** Run `./run.sh` from the studio-v1 folder. Choose the question mark in the lower-right corner for an in-app tour. The sample starts with two matching reaches of the Snake River. The accompanying PNG shows one possible finish.

## Try a 3D scene

Choose **3D Scene**. Select **Valley approach**, then **Insert Terrain Frame…**. Double-click the terrain on the page, choose **Reverse**, and switch to **Proof Room**. Two lakes are behind the ridge. Choose **Edit this frame** and **Reset**. Return to Proof Room and compare the corrected page with the saved view.

The [scene tour](SCENES.md) also covers creating a scene, reviewing a model before making a page, and simulating a delivery. Choose **Map** to resume the original tour.

## What to try in three minutes

1. **Workbench · ⌘1**
   Select a single Snake River row. Compare **Selected reaches** with **By name** in the inspector. By name targets both reaches even when only one row is selected. Width belongs to the chosen scope. Color, dashes and opacity belong to the whole Rivers layer. Clear the table filter to see all 24 lines. Click a line on the map or use Locate to go back from the table.
2. **Try a collaborator · ⌘K**
   With Rivers selected, preview the prefilled request or type “1.4 pt”. Switch between Before and After. Change the ink while the preview is on screen. Choose Re-prepare to keep the ink and inspect the new weight. Apply with ⌘Return, then press ⌘Z. The width reverts while your ink stays. Redo with ⇧⌘Z. A layer’s shield blocks assistant proposals and leaves manual editing available.
3. **Drawing Board · ⌘2**
   Drag Jenny Lake and pull the round handle to rotate it. Click the size and angle for exact placement or try another typeface. Pin the name and try Ask. Unpin, preview “level”, then switch rooms before applying. The suggestion is parked. ⌘K resumes it. Escape parks a preview, and ⌘. stops a running example. Try the sun tool and drag the light around the compass. The route tool extends the red study line one click at a time. Drag empty map space to pan, pinch to zoom and press ⌘0 to return home.
4. **Proof Room · ⌘3**
   Compare A and B. Pick Title or Map to inspect matching areas side by side. At narrower widths, Flip changes sides. Pick a size and ink, apply one heading and open Print review. Hide a plate in the simulation, locate the missing source credit and update it. ⌘E saves the committed page as a 1500 × 2100 PNG without temporary previews, guides or simulated print colors.

Use **Options → Reset Tetons sample** to start over. Quitting also clears this in-memory session. Only images you explicitly export persist as your work.

## The design question

Can a cartographer move from precise data selection to lettering by hand to checking a page while keeping the same map and a clear sense of authorship?

The walk-through demonstrated that a label suggestion can wait while a title changes. On return, Studio detects that the document changed and asks for a fresh preview. The author decides when to commit. A single Undo removes just the accepted change.

**For the design review** — Were you confident which features would change? When did you want the inspector back? Could you tell which title would export? Did you discover the parked suggestion without having to look for it?

**Owner direction** — Plan the full replacement in milestone 20. Production acceptance requires separate native evidence.

## Scope of the study

- The eight layers come from one embedded Tetons study. USGS 3DEP relief, NHD water and GNIS place information were adapted from the local sample. The light blends eight precomputed views. Lettering, summit placement and the route are illustrative. The scale, coordinates and nominal type sizes are for visual study. Use a validated map for navigation.
- Ask uses a small set of rules for river weight, label placement, relief contrast and title size. It runs without a model, downloads or network access. The brief is an editable note. No general language understanding is implied.
- Print review simulates a color change. It does not validate PDF/X, perform ICC conversion or generate real separations. Labels that would run off the edges of the fixed page are omitted from that page. Check the map detail before export.
- The prototype has its own bundle identifier and a local ad-hoc signature. It has no dependencies on installed Better Cartography builds, documents, settings, engine or model assets. It is intended for local design evaluation. The app has no project import or save feature.

## Source

The Studio folder contains a self-contained Swift package. Open Studio/Package.swift in Xcode 27 and run Studio, or run the following command from this folder to rebuild the app bundle with its icon and launch it. Quit the existing prototype first.

```sh
./run.sh
```

| File in Studio/Sources/Studio | Responsibility |
| --- | --- |
| Shell.swift | Native window, menus, commands, guide and preview controls |
| Study.swift | Shared in-memory state, target selection, edits, Undo and scripted requests |
| Terrain.swift | Sample geometry, relief, SwiftUI Canvas and Core Text lettering |
| Workbench.swift | Layers, inspector, data table and brief |
| Drawing.swift | Viewport, gestures, handles, light and route controls |
| Proof.swift | Page, linked views, simulation and native save panel |
| SceneStudy.swift | Retained WebKit view and the Mac command bridge for 3D Scene |
| Resources/scenes.html, scenes.css and scenes.js | Scene controls, local history, frames and simulated publishing shared with the browser |
| Resources/terrain3d.js and terrain-data.js | Orthographic illustration and the fixed, reduced Tetons sample |

Treat this code as disposable. For production, keep the production app’s document, command history, rendering and local inference architecture.
