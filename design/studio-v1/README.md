# Cartography Studio · design kit v1

[Milestone 20](https://github.com/johnymontana/better-cartography/milestone/20) · [Execution index](https://github.com/johnymontana/better-cartography/issues/1218) · [Production contract](../../docs/design/studio.md) · [Task order](../../docs/design/studio-roadmap.md)

**Active full replacement target.** The three views belong to the same Better Cartography document. Start here for the new interface. The production application remains in `app/`. This independent study uses a separate bundle ID and synthetic interactions.

| Workbench · ⌘1 | Drawing Board · ⌘2 | Proof Room · ⌘3 |
| --- | --- | --- |
| [![Workbench](boards/01-workbench.png)](boards/01-workbench.png) | [![Drawing Board](boards/10-drawing-board.png)](boards/10-drawing-board.png) | [![Proof Room](boards/15-proof-room.png)](boards/15-proof-room.png) |
| Understand the data and its appearance. | Refine a single object by hand. | Judge alternatives and deliver a page. |

## Open the study

On Apple silicon with macOS 27 and Xcode 27 selected, run this from the checkout root.

```sh
./design/studio-v1/run.sh
```

The script builds and signs a local app in `Studio/.build/`. For a build without launch use `./design/studio-v1/Studio/build.sh`. Open [Package.swift](Studio/Package.swift) in Xcode to edit the standalone executable. No external package, engine build, model, credential or network access is required. Quit another copy of this study before launching it from the checkout.

- [Hands-on tour](TOUR.md) covers the two Snake River reaches, manual lettering, a parked suggestion, relief light and a [sample PNG export](sample-export.png). The question mark opens the in-app tour.
- Open [studies.html](studies.html) **locally** for interactive versions of boards 01 to 19. Screens opens the index, Hints shows active targets, 1/2/3 switches studies and the arrow keys step through the sequence. Reload to reset. GitHub's file preview does not run the study.
- The [35-page review](review.pdf) records the source and running application at `dc60d109`. Its earlier pilot recommendation is historical. The owner requested full replacement. Use the production contract for scope, current acceptance and differences from the study.

## Verify the handoff

From the repository root, `python3 design/studio-v1/verify.py` checks the dependency order, final cutover coverage, route owners, board sequence and local references. It is offline and does not test the production app or query GitHub.

## Board index

Boards 01 to 19 are full-resolution **design mockups** from the interactive studies. Boards 20 and 21 are SwiftUI references for the Mac side of the [Reader](../../docs/design/ios.md) workflow. The combined SwiftUI study adds the shared mode control and native controls. Its reachable states overlap with the boards. A numbered reference in a Studio issue means this table unless marked v0.2. For unpictured specialist workflows, compare both the nearest Studio composition and the specific existing domain reference.

| State | What to evaluate |
| --- | --- |
| [01 · workbench](boards/01-workbench.png) | The table, selected scope and stroke editor tell one story. |
| [02 · ask about stroke](boards/02-ask-about-stroke.png) | Ask appears beside the affected property. |
| [03 · review the rule](boards/03-review-the-rule.png) | Inspect the rule and count before applying. |
| [04 · map changed](boards/04-map-changed.png) | A manual edit invalidates the old candidate. |
| [05 · applied rule](boards/05-applied-rule.png) | The applied width has an Undo path. |
| [06 · compact result](boards/06-compact-result.png) | The compact view names the staged result. |
| [07 · compact added](boards/07-compact-added.png) | After Add, show the actual layer and next action. |
| [08 · target mismatch](boards/08-target-mismatch.png) | A contradictory target stops dependent work. |
| [09 · manual recovery](boards/09-manual-recovery.png) | Manual recovery keeps the original request. |
| [10 · drawing board](boards/10-drawing-board.png) | The lettering handles and palette belong to the selection. |
| [11 · ask about label](boards/11-ask-about-label.png) | Scope the request to a single name. |
| [12 · placement preview](boards/12-placement-preview.png) | Keep the surrounding terrain visible while comparing. |
| [13 · hand finishing](boards/13-hand-finishing.png) | Return to precise hand editing after Apply. |
| [14 · relief](boards/14-relief.png) | Use a directional control and a numeric equivalent. |
| [15 · proof room](boards/15-proof-room.png) | Review one page with two independent title treatments. |
| [16 · linked detail](boards/16-linked-detail.png) | Keep detail scale and crop synchronized. |
| [17 · title applied](boards/17-title-applied.png) | Show the committed choice without a leftover draft. |
| [18 · print review](boards/18-print-review.png) | Identify simulation, ink visibility and actionable findings. |
| [19 · credit updated](boards/19-credit-updated.png) | Return to the same review after repairing the credit. |
| [20 · publish](boards/20-publish.png) | Compare the document and a partial recipient preview, try the two group switches and review the findings for the selected profile. |
| [21 · field import](boards/21-field-import.png) | Check the target, edition difference, map notes, track and page-only note before one undoable import. |

### Reader studies on the Mac

From the checkout root, run either SwiftUI study with Swift Package Manager.

```sh
./design/studio-v1/run.sh --demo 20-publish
./design/studio-v1/run.sh --demo 21-field-import
```

In **Publish**, click a preview eye to change only the recipient side. Clear the acceptance checkbox to see the publish action dim. In **Import field data**, try the optional points layer and photo folder checkboxes. These are scripted references for the [published-map contract](../../docs/design/published-map.md), including PM-10, PM-18, PM-20 to PM-22, PM-24, PM-25, PM-27 and PM-28. The edition, size range and return records illustrate the review. The study reads the bundled map fixture. Publish and Import are visual targets only. No Reader file is created, opened or imported.

Edit [ReaderStudy.swift](Studio/Sources/Studio/ReaderStudy.swift) and run `./design/studio-v1/run.sh --capture-reader` to render both 1440 × 900 pt boards at 2× without opening a window. The historical browser study and review PDF cover the earlier Studio work.

## Edit the right source

- [Shell](Studio/Sources/Studio/Shell.swift) and [Study](Studio/Sources/Studio/Study.swift) own the demonstration commands and in-memory state. [Terrain](Studio/Sources/Studio/Terrain.swift) draws a fixture. [Workbench](Studio/Sources/Studio/Workbench.swift), [Drawing](Studio/Sources/Studio/Drawing.swift) and [Proof](Studio/Sources/Studio/Proof.swift) implement the three views.
- The browser study contains editable inline SVG, CSS and JavaScript. Changes there do not automatically regenerate the static boards or native study. Update affected states together, note any intentional difference and keep their numbers stable.
- The sample adapts the local USGS 3DEP, NHD and GNIS Tetons fixture. See the [sample preparation](../../scripts/prepare-beta-sample.py). The map combines precomputed relief, simplified geometry, editorial lettering and a fictional route. It is for visual evaluation only. [Lucide license](LICENSE-Lucide.txt) covers the browser study’s icon artwork. System controls and symbols are used by the native study.
- The four-layer production sample and eight-layer design fixture differ. The study simulates local assistance, timing and color proofing. Its exported PNG is real. It does not open projects, execute GIS operations, run a model, validate PDFs or establish production accessibility or performance.
