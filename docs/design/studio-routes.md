# Studio route inventory

[Contract](studio.md) · [Issue order](studio-roadmap.md) · [Owner acceptance](https://github.com/johnymontana/better-cartography/issues/1218)

This is the parity baseline at [43ad539b](https://github.com/johnymontana/better-cartography/blob/43ad539b8f7cde3782e29ffa69e5d6fc607b237d/app/Sources/App/MainMenu.swift). Each of the 85 original menu declarations has a destination and owner. S01 adds three View commands for the current document. These commands are available from the Studio selector as well. A mode choice in Catalog or Geoprocessing returns to the previous editor. The preset declaration expands to Web Mercator, Equal Earth, WGS 84 and Robinson. Current keys are recorded for migration. Retain native system actions and scope shortcuts to the correct responder, especially ⇧⌘P on Map versus Layout and ⇧⌘G on Map versus grouped page items.

**Verification rule.** Exercise the menu, its keyboard equivalent and its toolbar or context counterpart wherever available. Check no selection, valid selection, locked selection, pending text and another document. Record any rename or new route with its owner and native verification in the PR. Preserve capability and disablement reasons. Update this inventory for additions after the baseline. Q05 must also enumerate dynamic, contextual and non-menu paths on the candidate. A static count alone cannot establish parity.

## Current menus

| Current entry | Key | Action | Studio destination | Owner |
| --- | --- | --- | --- | --- |
| Library → Symbols… | — | `showSymbols` | Symbol library | [L08](https://github.com/johnymontana/better-cartography/issues/1261) |
| Library → Graphic & Text Styles… | — | `showTextStyles` | Graphic and text libraries | [L06](https://github.com/johnymontana/better-cartography/issues/1259) [L07](https://github.com/johnymontana/better-cartography/issues/1260) |
| App → About Better Cartography | — | `showStudioAbout` | Native About | [S04](https://github.com/johnymontana/better-cartography/issues/1224) |
| App → Settings… | ⌘, | `showSettings` | Settings and availability | [S03](https://github.com/johnymontana/better-cartography/issues/1222) [A02](https://github.com/johnymontana/better-cartography/issues/1265) [L01](https://github.com/johnymontana/better-cartography/issues/1254) |
| App → Models… | — | `showModels` | Local model manager | [A02](https://github.com/johnymontana/better-cartography/issues/1265) |
| App → Hide Better Cartography | ⌘H | `hide` | Standard Mac app lifecycle | [S05](https://github.com/johnymontana/better-cartography/issues/1225) [S06](https://github.com/johnymontana/better-cartography/issues/1226) |
| App → Hide Others | ⌥⌘H | `hideOtherApplications` | Standard Mac app lifecycle | [S05](https://github.com/johnymontana/better-cartography/issues/1225) [S06](https://github.com/johnymontana/better-cartography/issues/1226) |
| App → Show All | — | `unhideAllApplications` | Standard Mac app lifecycle | [S05](https://github.com/johnymontana/better-cartography/issues/1225) [S06](https://github.com/johnymontana/better-cartography/issues/1226) |
| App → Quit Better Cartography | ⌘Q | `terminate` | Standard Mac app lifecycle | [S05](https://github.com/johnymontana/better-cartography/issues/1225) [S06](https://github.com/johnymontana/better-cartography/issues/1226) |
| File → New Map | ⌘N | `newDocument` | Welcome and File | [S04](https://github.com/johnymontana/better-cartography/issues/1224) |
| File → Open… | ⌘O | `openDocument` | Welcome and File | [S04](https://github.com/johnymontana/better-cartography/issues/1224) |
| File → Close | ⌘W | `performClose` | Native document commands and recovery | [S05](https://github.com/johnymontana/better-cartography/issues/1225) |
| File → Save… | ⌘S | `save` | Native document commands and recovery | [S05](https://github.com/johnymontana/better-cartography/issues/1225) |
| File → Save As… | ⇧⌘S | `saveAs` | Native document commands and recovery | [S05](https://github.com/johnymontana/better-cartography/issues/1225) |
| File → Save As Portable… | — | `saveAsPortable` | Native document commands and recovery | [S05](https://github.com/johnymontana/better-cartography/issues/1225) |
| File → Duplicate | ⌘D | `duplicate` | Native document commands and recovery | [S05](https://github.com/johnymontana/better-cartography/issues/1225) |
| File → Revert to Saved… | — | `revertToSaved` | Native document commands and recovery | [S05](https://github.com/johnymontana/better-cartography/issues/1225) |
| File → Import Data… | ⌘I | `importData` | Local intake | [C01](https://github.com/johnymontana/better-cartography/issues/1239) |
| File → Inspect and Import Local Data… | — | `inspectLocalData` | Local intake | [C01](https://github.com/johnymontana/better-cartography/issues/1239) |
| File → Import Terrain… | — | `importTerrain` | Terrain inputs and derived output | [C09](https://github.com/johnymontana/better-cartography/issues/1247) |
| File → Generate Contours… | — | `generateContours` | Terrain inputs and derived output | [C09](https://github.com/johnymontana/better-cartography/issues/1247) |
| File → Generate Class Polygons… | — | `generateTerrainClasses` | Terrain inputs and derived output | [C09](https://github.com/johnymontana/better-cartography/issues/1247) |
| File → Add Tile Layer… | — | `addTileLayer` | Provider and URL intake | [C03](https://github.com/johnymontana/better-cartography/issues/1241) |
| File → Add from URL… | — | `addRasterURL` | Provider and URL intake | [C03](https://github.com/johnymontana/better-cartography/issues/1241) |
| File → Import Symbol… | — | `importSymbol` | Editable exchange | [L08](https://github.com/johnymontana/better-cartography/issues/1261) |
| File → Import Editable SVG… | — | `importEditableSVG` | Editable exchange | [L08](https://github.com/johnymontana/better-cartography/issues/1261) |
| File → Linked Images… | — | `manageLinkedImages` | Image placement and link management | [L09](https://github.com/johnymontana/better-cartography/issues/1262) |
| File → Place Linked Image… | — | `placeLinkedImage` | Image placement and link management | [L09](https://github.com/johnymontana/better-cartography/issues/1262) |
| File → Place… | ⇧⌘P | `placeImage` | Image placement and link management | [L09](https://github.com/johnymontana/better-cartography/issues/1262) |
| File → Export… | ⇧⌘E | `exportMap` | Explicit map, geographic and trail destinations | [P07](https://github.com/johnymontana/better-cartography/issues/1290) |
| File → Export Geographic Data… | — | `exportGeographicData` | Explicit map, geographic and trail destinations | [P07](https://github.com/johnymontana/better-cartography/issues/1290) |
| File → Export GPX… | — | `exportGPX` | Explicit map, geographic and trail destinations | [P07](https://github.com/johnymontana/better-cartography/issues/1290) |
| Edit → Undo | ⌘Z | `undo` | Responder-aware Edit | [S06](https://github.com/johnymontana/better-cartography/issues/1226) |
| Edit → Redo | ⇧⌘Z | `redo` | Responder-aware Edit | [S06](https://github.com/johnymontana/better-cartography/issues/1226) |
| Edit → Cut | ⌘X | `cut` | Responder-aware Edit | [S06](https://github.com/johnymontana/better-cartography/issues/1226) |
| Edit → Copy | ⌘C | `copy` | Responder-aware Edit | [S06](https://github.com/johnymontana/better-cartography/issues/1226) |
| Edit → Copy as SVG | ⌥⌘C | `copyAsSVG` | Editable exchange | [L08](https://github.com/johnymontana/better-cartography/issues/1261) |
| Edit → Paste | ⌘V | `paste` | Focused text or artwork | [S06](https://github.com/johnymontana/better-cartography/issues/1226) [L08](https://github.com/johnymontana/better-cartography/issues/1261) |
| Edit → Paste in Place | ⌘V | `pasteArtworkInPlace` | Page artwork clipboard | [L08](https://github.com/johnymontana/better-cartography/issues/1261) |
| Edit → Delete | — | `delete` | Active editor or selected items | [S06](https://github.com/johnymontana/better-cartography/issues/1226) |
| Edit → Select All | ⌘A | `selectAll` | Active editor or selected items | [S06](https://github.com/johnymontana/better-cartography/issues/1226) |
| View → Workbench | ⌘1 | `chooseStudioMode` | Active map or page with remembered docks | [S01](https://github.com/johnymontana/better-cartography/issues/1220) |
| View → Drawing Board | ⌘2 | `chooseStudioMode` | Same editor with docks parked | [S01](https://github.com/johnymontana/better-cartography/issues/1220) |
| View → Proof Room | ⌘3 | `chooseStudioMode` | Review current map or active page | [S01](https://github.com/johnymontana/better-cartography/issues/1220) |
| View → Zoom to Fit | ⌘0 | `zoomToFit` | Active view navigation | [W02](https://github.com/johnymontana/better-cartography/issues/1230) [P01](https://github.com/johnymontana/better-cartography/issues/1282) |
| View → Zoom In | ⌘+ | `zoomIn` | Active view navigation | [W02](https://github.com/johnymontana/better-cartography/issues/1230) [P01](https://github.com/johnymontana/better-cartography/issues/1282) |
| View → Zoom Out | ⌘- | `zoomOut` | Active view navigation | [W02](https://github.com/johnymontana/better-cartography/issues/1230) [P01](https://github.com/johnymontana/better-cartography/issues/1282) |
| View → Go to Place… | ⇧⌘G | `goToPlace` | Place search | [C02](https://github.com/johnymontana/better-cartography/issues/1240) |
| View → Pan Tool | H on canvas | `choosePan` | Active map | [S06](https://github.com/johnymontana/better-cartography/issues/1226) |
| View → Labels Tool | L on canvas | `toggleLabels` | Labels on current map | [D02](https://github.com/johnymontana/better-cartography/issues/1249) |
| View → Edit Anchors Tool | A on canvas | `chooseAnchors` | Active map | [S06](https://github.com/johnymontana/better-cartography/issues/1226) |
| View → Toggle Layers Sidebar | ⌃⌘L | `toggleLayersSidebar` | Layers dock or overlay | [W01](https://github.com/johnymontana/better-cartography/issues/1228) |
| View → 3D Scenes | — | `toggleScenes` | Scene list and summary in Workbench | [S01](https://github.com/johnymontana/better-cartography/issues/1220) [#1269](https://github.com/johnymontana/better-cartography/issues/1269) |
| View → Geoprocessing | — | `toggleProcessing` | Processing task | [C07](https://github.com/johnymontana/better-cartography/issues/1245) [C09](https://github.com/johnymontana/better-cartography/issues/1247) |
| View → Catalog | ⇧⌘D | `toggleCatalog` | Catalog task | [C02](https://github.com/johnymontana/better-cartography/issues/1240) |
| View → Layout | ⇧⌘L | `toggleLayout` | Map and page editor switching | [L01](https://github.com/johnymontana/better-cartography/issues/1254) |
| View → Attribute Table | ⌥⌘T | `toggleAttributeTable` | Workbench table | [W03](https://github.com/johnymontana/better-cartography/issues/1231) |
| View → Inspector | — | `toggleInspector` | Active inspector | [S02](https://github.com/johnymontana/better-cartography/issues/1221) |
| View → Style | — | `showStyle` | Appearance inspector | [W04](https://github.com/johnymontana/better-cartography/issues/1232) |
| View → Data | — | `showData` | Data and receipts | [W10](https://github.com/johnymontana/better-cartography/issues/1238) |
| View → History | — | `showHistory` | Data and receipts | [W10](https://github.com/johnymontana/better-cartography/issues/1238) |
| View → Show Activity | — | `showActivity` | Document jobs, outcomes and Stop | [S07](https://github.com/johnymontana/better-cartography/issues/1227) |
| View → Show Assistant | — | `showAssistant` | In-context transcript | [A01](https://github.com/johnymontana/better-cartography/issues/1264) [A08](https://github.com/johnymontana/better-cartography/issues/1276) |
| Map → Projection presets (4) | — | `setProjection` | Projection, visibility and measurement | [W08](https://github.com/johnymontana/better-cartography/issues/1236) |
| Map → Custom… | — | `setProjection` | Projection, visibility and measurement | [W08](https://github.com/johnymontana/better-cartography/issues/1236) |
| Map → Projection… | ⇧⌘P | `chooseProjection` | Projection, visibility and measurement | [W08](https://github.com/johnymontana/better-cartography/issues/1236) |
| Map → Visibility Analysis Settings… | — | `showVisibilitySettings` | Projection, visibility and measurement | [W08](https://github.com/johnymontana/better-cartography/issues/1236) |
| Map → Measurement Inspector… | — | `showMeasurementInspector` | Projection, visibility and measurement | [W08](https://github.com/johnymontana/better-cartography/issues/1236) |
| Map → Thematic Classification… | — | `showThematicInspector` | Thematic inspector | [W07](https://github.com/johnymontana/better-cartography/issues/1235) |
| Map → Scale Representations… | — | `showScaleRepresentations` | Drawing representation | [D05](https://github.com/johnymontana/better-cartography/issues/1252) |
| Map → Geographic Features… | — | `showGeographicFeatures` | Editable source geometry | [D06](https://github.com/johnymontana/better-cartography/issues/1253) |
| Map → Ask Assistant | ⌘K | `askAssistant` | Focused request | [A01](https://github.com/johnymontana/better-cartography/issues/1264) |
| Map → Apply Assistant Proposal | ⌘Return | `applyAssistantProposal` | Visible verified comparison only | [A05](https://github.com/johnymontana/better-cartography/issues/1270) [A06](https://github.com/johnymontana/better-cartography/issues/1272) |
| Map → Compare Before/After | ⌘' | `toggleAssistantComparison` | Visible verified comparison only | [A05](https://github.com/johnymontana/better-cartography/issues/1270) [A06](https://github.com/johnymontana/better-cartography/issues/1272) |
| Map → Stop Assistant | ⌘. | `stopAssistant` | Explicit stop | [A04](https://github.com/johnymontana/better-cartography/issues/1268) |
| Map → Conversation History… | — | `manageConversationHistory` | Conversation manager | [A08](https://github.com/johnymontana/better-cartography/issues/1276) |
| Map → Layer Effects… | — | `editLayerEffects` | Layer compositing | [W09](https://github.com/johnymontana/better-cartography/issues/1237) |
| Layout → Add Map Frame | — | `addMapFrame` | Frame placement | [L02](https://github.com/johnymontana/better-cartography/issues/1255) |
| Layout → Add Locator Frame | — | `addLocatorFrame` | Frame placement | [L02](https://github.com/johnymontana/better-cartography/issues/1255) |
| Layout → Insert Terrain Frame… | — | `insertTerrainFrame` | Place a saved scene view on the page | [L02](https://github.com/johnymontana/better-cartography/issues/1255) [#1311](https://github.com/johnymontana/better-cartography/issues/1311) |
| Layout → Add Legend | — | `addLegend` | Dynamic legend | [L03](https://github.com/johnymontana/better-cartography/issues/1256) |
| Layout → Edit Map Contents | — | `editMapContents` | Frame contents | [L02](https://github.com/johnymontana/better-cartography/issues/1255) |
| Layout → Require Features… | — | `requireTerrainFeatures` | Compare views for required landmarks | [L02](https://github.com/johnymontana/better-cartography/issues/1255) [#1312](https://github.com/johnymontana/better-cartography/issues/1312) |
| Layout → Review Routes… | — | `reviewTerrainRoutes` | Check route visibility in the selected Terrain Frame | [L02](https://github.com/johnymontana/better-cartography/issues/1255) [#1313](https://github.com/johnymontana/better-cartography/issues/1313) |
| Layout → Label Review… | — | `reviewTerrainLabels` | Review and pin Terrain Frame labels | [L02](https://github.com/johnymontana/better-cartography/issues/1255) [#1314](https://github.com/johnymontana/better-cartography/issues/1314) |
| Layout → Insert Osborne Fire Finder… | — | `insertFireFinder` | Specialist artwork | [L10](https://github.com/johnymontana/better-cartography/issues/1263) |
| Layout → Group | ⌘G | `groupLayoutItems` | Arrangement and precision | [L04](https://github.com/johnymontana/better-cartography/issues/1257) |
| Layout → Ungroup | ⇧⌘G | `ungroupLayoutItems` | Arrangement and precision | [L04](https://github.com/johnymontana/better-cartography/issues/1257) |
| Layout → Transform and Align Selection… | — | `transformAndAlignArtwork` | Arrangement and precision | [L04](https://github.com/johnymontana/better-cartography/issues/1257) |
| Layout → Export… | ⌘E | `exportPages` | Reviewed page delivery | [P06](https://github.com/johnymontana/better-cartography/issues/1289) |
| Layout → Artwork Effects… | — | `editArtworkEffects` | Artwork appearance | [L07](https://github.com/johnymontana/better-cartography/issues/1260) |
| Layout → Snap to Guides and Artwork | ⌘; | `toggleLayoutSnapping` | Alignment and snap | [L04](https://github.com/johnymontana/better-cartography/issues/1257) |
| Window → Welcome | — | `showWelcome` | Welcome | [S04](https://github.com/johnymontana/better-cartography/issues/1224) |
| Window → Minimize | ⌘M | `miniaturize` | Standard window management | [S06](https://github.com/johnymontana/better-cartography/issues/1226) |
| Window → Zoom | — | `zoom` | Standard window management | [S06](https://github.com/johnymontana/better-cartography/issues/1226) |
| Window → Bring All to Front | — | `arrangeInFront` | Standard window management | [S06](https://github.com/johnymontana/better-cartography/issues/1226) |
| Help → Better Cartography Help | ⌘/ | `showStudioHelp` | Offline contextual Help | [S04](https://github.com/johnymontana/better-cartography/issues/1224) [Q06](https://github.com/johnymontana/better-cartography/issues/1296) |

## Beyond the menu bar

| Interaction family | Required coverage | Owner IDs |
| --- | --- | --- |
| App and document | Dock reopen, Finder, recent files, new sample copies, failed reads, duplicate IDs, unsaved dialogs, autosave, access grants, linked assets, portable checks, restoration, saved window sizes | S04–06, C06, L09 |
| Window | Toolbar overflow, dock resizing and overlay dismissal, full screen, window title, accessibility order, system appearance, two windows and backing-scale changes | S01–03, S06, Q01–02 |
| Sidebar | Layer tree, disclosure, rename, reorder and drop, show/hide, lock, shield, grouping, sources, source refresh, relink, local copy, metadata, rights and offline preparation | W01, W10, C01, C06 |
| Inspector | Style stack, expressions, SQL completion and validation, data lineage, brief, history, raster options, diagnostics, classification, visibility and projection errors | W04–10, A03 |
| Table | Header sorting, filters, paging, tile snapshots, multiple selection, zoom, calculations, joins, keyboard traversal and retained target | W03, W05–06 |
| Data tasks | Query chips, area and coverage, local files, services, Keychain, comparison, scenes, elevation, jobs, licenses, reconnect and acquisition plans | C01–06 |
| Processing | Recipes, units, spatial and raster tools, verification, stage, add, rerun, lineage and terrain import | C07–09, D04 |
| Map gestures | Trackpad, zoom, selection, label handles, numeric fields, pin and reset scope, relief manipulation, representation anchors, geographic vertices | W02, D01–06 |
| Inspect local files | Finder file drop on the Workbench map, Layers › Inspect Local Data, Catalog › Project Folder › Choose Local Data | [C01](https://github.com/johnymontana/better-cartography/issues/1239) |
| Page surfaces | Pages, art hierarchy and selection, text composition, styles, handles, tool palette, guide/snap, masks, frames, grids, furniture, libraries, placed media and generated art | L01–10 |
| Local assistant | Transcript, request and target, model install, permissions, approval, clocks and job states, proposal variants, stop, retry, compensation, draft and conversation retention | S07, A01–08 |
| Proof and delivery | No-page state, page range, A/B, detail, profile, plates, overprint, preflight repair and approval, output errors, atomic replacement and cancellation | P01–07 |
| Production closeout | Actual keyboard and assistive-tech run, memory and responsiveness, three journeys, current-main delta, removal of old routes and owner review | Q01–06, #1218 |

## How to reconcile

1. Compare the candidate’s `app/Sources/App/MainMenu.swift`, AppDelegate settings, every context menu, toolbar, sheet, popover, canvas tool and NSPanel with this baseline. Include runtime contributions from plugins or dynamically generated presets if present.
2. For each difference, name the previous action, new path, prerequisites, shortcut, evidence and owning PR in the Q05 review. Include actions that are intentionally unavailable because of missing prerequisites. Missing parity is a defect, not an implicit scope reduction.
3. Exercise the full matrix again on the sole-interface build at Q06. No action may depend on a Debug flag, a legacy window, a prototype asset or an installed model unless that action genuinely requires inference.
