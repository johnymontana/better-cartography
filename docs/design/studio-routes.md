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
| File → Save… | ⌘S | `saveDocument` | Native document commands and recovery | [S05](https://github.com/johnymontana/better-cartography/issues/1225) |
| File → Save As… | ⇧⌘S | `saveDocumentAs` | Native document commands and recovery | [S05](https://github.com/johnymontana/better-cartography/issues/1225) |
| File → Save As Portable… | — | `saveAsPortable` | Native document commands and recovery | [S05](https://github.com/johnymontana/better-cartography/issues/1225) |
| File → Duplicate | ⌘D | `duplicateDocument` | Native document commands and recovery | [S05](https://github.com/johnymontana/better-cartography/issues/1225) |
| File → Revert to Saved… | — | `revertDocumentToSaved` | Native document commands and recovery | [S05](https://github.com/johnymontana/better-cartography/issues/1225) |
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
| File → Export… | ⇧⌘E | `exportMap` | Map image or reviewed pages according to subject | [P06](https://github.com/johnymontana/better-cartography/issues/1289) [P07](https://github.com/johnymontana/better-cartography/issues/1290) |
| File → Export Geographic Data… | — | `exportGeographicData` | Geographic data for selected vector layers | [P07](https://github.com/johnymontana/better-cartography/issues/1290) |
| File → Export GPX… | — | `exportGPX` | GPX for an eligible track, route or waypoint layer | [P07](https://github.com/johnymontana/better-cartography/issues/1290) |
| Edit → Undo | ⌘Z | `undo` | Responder-aware Edit | [S06](https://github.com/johnymontana/better-cartography/issues/1226) |
| Edit → Redo | ⇧⌘Z | `redo` | Responder-aware Edit | [S06](https://github.com/johnymontana/better-cartography/issues/1226) |
| Edit → Cut | ⌘X | `cut` | Responder-aware Edit | [S06](https://github.com/johnymontana/better-cartography/issues/1226) |
| Edit → Copy | ⌘C | `copy` | Responder-aware Edit | [S06](https://github.com/johnymontana/better-cartography/issues/1226) |
| Edit → Copy as SVG | ⌥⌘C | `copyAsSVG` | Editable exchange | [L08](https://github.com/johnymontana/better-cartography/issues/1261) |
| Edit → Paste | ⌘V | `paste` | Focused text or artwork | [S06](https://github.com/johnymontana/better-cartography/issues/1226) [L08](https://github.com/johnymontana/better-cartography/issues/1261) |
| Edit → Paste in Place | ⇧⌘V | `pasteArtworkInPlace` | Page artwork clipboard | [L08](https://github.com/johnymontana/better-cartography/issues/1261) |
| Edit → Delete | — | `delete` | Active editor or selected items | [S06](https://github.com/johnymontana/better-cartography/issues/1226) |
| Edit → Select All | ⌘A | `selectAll` | Active editor or selected items | [S06](https://github.com/johnymontana/better-cartography/issues/1226) |
| View → Workbench | ⌘1 | `chooseStudioMode` | Active map or page with remembered docks | [S01](https://github.com/johnymontana/better-cartography/issues/1220) |
| View → Drawing Board | ⌘2 | `chooseStudioMode` | Same editor with docks parked | [S01](https://github.com/johnymontana/better-cartography/issues/1220) |
| View → Proof Room | ⌘3 | `chooseStudioMode` | Review current map or active page | [S01](https://github.com/johnymontana/better-cartography/issues/1220) |
| View → Zoom to Fit | ⌘0 | `zoomToFit` | Active view navigation | [W02](https://github.com/johnymontana/better-cartography/issues/1230) [P01](https://github.com/johnymontana/better-cartography/issues/1282) |
| View → Zoom to Selection | — | `zoomToSelection` | Confirmed rows on the active map | [W03](https://github.com/johnymontana/better-cartography/issues/1231) |
| View → Zoom In | ⌘+ | `zoomIn` | Active view navigation | [W02](https://github.com/johnymontana/better-cartography/issues/1230) [P01](https://github.com/johnymontana/better-cartography/issues/1282) |
| View → Zoom Out | ⌘- | `zoomOut` | Active view navigation | [W02](https://github.com/johnymontana/better-cartography/issues/1230) [P01](https://github.com/johnymontana/better-cartography/issues/1282) |
| View → Go to Place… | ⇧⌘G | `goToPlace` | Place search | [C02](https://github.com/johnymontana/better-cartography/issues/1240) |
| View → Pan Tool | H on canvas | `choosePan` | Active map | [S06](https://github.com/johnymontana/better-cartography/issues/1226) |
| View → Labels Tool | L on canvas | `toggleLabels` | Labels on current map | [D02](https://github.com/johnymontana/better-cartography/issues/1249) |
| View → Edit Anchors Tool | A on canvas | `chooseAnchors` | Active map | [S06](https://github.com/johnymontana/better-cartography/issues/1226) |
| View → Toggle Layers Sidebar | ⌃⌘L | `toggleLayersSidebar` | Layers dock or overlay | [W01](https://github.com/johnymontana/better-cartography/issues/1228) |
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
| Layout → Add Legend | — | `addLegend` | Dynamic legend | [L03](https://github.com/johnymontana/better-cartography/issues/1256) |
| Layout → Add Scale Bar | — | `addScaleBar` | Scale linked to a map frame | [L03](https://github.com/johnymontana/better-cartography/issues/1256) |
| Layout → Add North Arrow | — | `addNorthArrow` | North linked to a map frame | [L03](https://github.com/johnymontana/better-cartography/issues/1256) |
| Layout → Edit Map Contents | — | `editMapContents` | Frame contents | [L02](https://github.com/johnymontana/better-cartography/issues/1255) |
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

## Command prerequisites and native checks

Use the route owner in the menu table to find the corresponding issue. The PR column below identifies the implementing change. The check column identifies an app-hosted test (omit the `testStudio` prefix) or an app test suite. A named check covers a path through a family. It does not certify every combination of selection and access rights.

| Destination and prerequisite | Context, direct action and recovery | Check | PR |
| --- | --- | --- | --- |
| App without a project | Dock, Finder, Welcome, recent file, sample or New. Cancel open, retry a failed read, duplicate, revert, or save a portable copy. Unsaved work stays owned by the source window. | FileIdentity, MapShellTests | #1352 #1356 |
| Settings without a map | Local models and Chat, resource profile and model manager. An unavailable local model leaves manual tools active. Help and About work offline. | Availability | #1351 #1422 |
| Window with a map | Toggle the sidebar, inspector and tools in the toolbar or overflow. The mode control collapses to a menu. A compact overlay yields to Escape before the underlying task. Dropping a file requests a review. | Access, Board, CommandRouting, Intake | #1349 #1350 #1358 #1396 #1436 |
| Workbench with a layer selection | Open the Layers context menu to rename, move, group, ungroup, lock, shield, change opacity or blend, reset labels, freeze, Ask or delete. Clear a narrowing filter to address a hidden member. Locked targets refuse edits. | Layers, Specialist, Permission | #1363 #1420 #1424 |
| Style with an editable vector | Right-click the rule to rename or delete. Right-click the symbol pass to move it. Use the expression field for SQL assistance. Review Scope Width against the feature count. Select a label class to inspect diagnostics and confirm reset. | Scope, Symbols, Label, Type | #1377 #1380 #1406 #1407 |
| Table with a vector | Sort by a column, filter and select stable rows. Right-click the header to recalculate or delete a derived column. Open Join, detach, field calculator or representation from the table. Cancel before applying. Zero confirmed rows disables Zoom to Selection. | TableScope, TableReview, Anchor | #1372 #1386 #1409 |
| Data, History and Activity | Check extent, metadata, links, refresh, relink and offline copies on Data. Review earlier entries and Brief without replacing the active selection. Stop a running job or return to Add for a completed result. | HistoryAndBrief, Sources, Activity | #1395 #1401 #1400 |
| Map with a valid target | Preview, favourite or apply from a projection row. Inspect current CRS, visibility and measurements. Select a vector for classification, scale representations and a geographic edit. A fork keeps imported features intact. | ProjectionAndMeasurement, Classification, Geography | #1390 #1393 #1409 #1410 |
| Catalog with a local file or service | Review file, connections, tiles, URL, saved references, area, coverage, comparison, registry restore, recipe and transfer. Confirm restart or removal separately. A denial or missing grant keeps data out of the map. | Intake, Discovery, Providers, Acquisition, Planning | #1396–1400 |
| Tools with compatible inputs | Review spatial and grid recipes, terrain source, contours, classes, re-run and lineage. The status area exposes the last operation. A changed input invalidates Add. | Recipes, RasterRecipes, Terrain | #1402–1404 |
| Drawing Board with a rendered map | Use status detail, Pan, anchor options, pin, label options and precision. A label context menu can pin or unpin, hide, reset, edit text, zero rotation or open numbers. Reset All requires confirmation. Use the terrain inspector for node and composition choices. | Canvas, Label, Anchor, Light, Raster | #1371 #1394 #1405–1409 |
| Layout with a page | From a page row rename, duplicate, move or remove. Use page setup for orientation and custom size. From Items rename, lock or unlock, show or hide, isolate, group, ungroup, transform or align. Contextual Ask uses the selected art. Guides and snapping apply in page space. | Pages, Precision, Paths, Ask | #1411 #1414 #1415 #1421 |
| Layout with a frame | Switch between box and contents, locator, grid labels and linked furniture. In the legend reassign or discard an orphan, rename, restore, reorder or hide an entry. Freeze requires an eligible source and the intended frame. | Frames, Furniture, Specialist | #1412 #1413 #1420 |
| Layout with editable art | Text and stroke controls, styles, swatches, effects, symbols, image grants, linked assets and editable SVG review. Field editing wins over the artwork clipboard. Cancel or relink a missing source. | Type, Inks, Exchange, Links, StudioCommandTests | #1416–1419 |
| Ask with a document | Inspect the bound subject, brief and transcript. Decide permission in the current question, reveal scope details, Stop, park, compare, refresh or discard. A stale proposal cannot apply. Confirm private history removal separately. | Ask, Planning, Permission, Comparison, Reprepare, AppliedHistory, PrivateHistory | #1421–1428 |
| Proof Room with or without a page | Create a page explicitly or review the map. Select a title for comparison. Match detail, plates and simulation, locate preflight findings and return. Output excludes previews. Cancel preserves the old destination. | ReviewNavigation, TitleDetail, PrintReview, Preflight, Delivery | #1429–1434 |
| File output with a valid scope | File Export follows the map or the selected pages. Layout Export is page-specific. Export Geographic Data needs one to sixteen vector layers. GPX needs an eligible vector. A failed review blocks publication. | MapDelivery, Delivery, DataExportTests | #1434 #1435 |

**AppKit selectors.** The action column uses the Objective-C selector before its trailing colon. For example, Swift’s NSDocument.save(_:) corresponds to saveDocument:. The map presets and Custom… are children of Map → Projection. The interactive picker is the separate Projection… command.

**Dynamic titles.** File → Export Map… becomes Export Pages… when the selected subject is a page. Stop Assistant becomes Stop Recipe during a running recipe. Toggle Layers Sidebar becomes Toggle Pages and Items in Layout. Undo and Redo describe the operation owned by the first responder. AppKit supplies the open window list and system actions. Check the title and enabled state again after changing windows or focus.

**Shared shortcuts.** Place and Projection share ⇧⌘P. Ungroup and Go to Place share ⇧⌘G. The active editor validates the two pairs. `StudioRouteTests` checks the full menu with projection presets expanded, empty targets and separate map and page windows. `StudioCommandTests` covers first-responder text, sheet and proof boundaries. A catalog or processing task can return to the last editor through any of the three mode commands.

**Delta through 51a9587e5.** Relative to the original 85 menu declarations, Studio adds Duplicate, Workbench, Drawing Board, Proof Room, Zoom to Selection, Pan Tool, Edit Anchors Tool, Show Activity, Add Scale Bar and Add North Arrow. About and Help now open Studio content. The registration of four projection presets is one inventory row and four separate commands. This gives 95 declarations and 98 commands. Q03 and Q04 add contextual actions without changing menu selectors.

| Context | Action and expected result | Verification |
| --- | --- | --- |
| Scope Width in Style, single stroke by name | Park Width keeps the reviewed width in this document. After changing ink, Refresh Width… on the original editable layer must recheck the targets and preserve the new ink. Discard remains available if the target disappears. | Publication · #1438 |
| Title comparison during preparation | Stop Preview leaves the page unchanged. Retry Preview requires an attached, current manual proposal with no available preview. A stale proposal cannot apply. | Publication · #1438 |
| Print Review with limited preview memory | Retry full resolution retries both reduced previews together. Check the sheet, plate detail and overprint sampler at the same scale. Try Again retries a failed preview. Export resolution stays unchanged. | PrintReview, DistrictAtlas, Trail · #1438 #1439 |

**Keys scoped to the current presentation.** The sheet or focused workspace owns these actions while it is visible. Check the enabled state before and after changing focus.

| Key | Owner and prerequisite | Verification and PR |
| --- | --- | --- |
| ⇧⌘P, ⌘Return | Thematic Classification previews a valid recipe, then applies only a current review. Cancel with Done. | Classification, DistrictAtlas · #1390 #1439 |
| ⌘Return | Measurement Inspector requires valid inputs. Catalog Review Add requires an eligible item and an available job slot. The assistant applies only a visible, current proposal. | ProjectionAndMeasurement, Acquisition, Comparison · #1393 #1400 #1425 |
| ⌥⌘[ and ⌥⌘] | Move to the previous or next Preflight finding. Disable at the respective end. | Preflight · #1433 |
| ⌥⌘J | Locate a supported finding. In the page editor return to the active finding. | Preflight · #1433 |

## Sheets, inspectors and recovery

Check each presentation from its owner. Closing a form must leave its parent alive and must not approve a pending change. These groups cover the SwiftUI presentations, AppKit alerts, panels and context menus that do not have a stable main-menu selector.

| Surface | Open and confirm | Cancel or recover | Verification and owner |
| --- | --- | --- | --- |
| Welcome, app menu and document | Choose a recent package, open a file, import data, add a sample or create a project. System file panels handle destinations, replacement and access. | A failed open stays at Welcome. A duplicate ID needs a separate copy. Cancel a close with unsaved work. Recheck missing grants at the target. | WelcomeAndOfflineHelp, FileIdentity · #1352 #1356 |
| Settings and Models | Check Again, Models, local profile and resource selection. Full beta and Interactive preview set the next Chat request. Show Layout workspace is fixed on in Debug and optional in Release under D-7. | Model management works without a project. Confirm install, removal and access separately. A disabled Layout workspace keeps the project's pages. | Availability, LayoutSelectionTests · #1422 #1411 |
| Style and Data | Inspect a selected layer. Review width or restore a label class. Prepare a raster, choose saved settings, adjust scale visibility or refresh a source. Confirm an offline copy separately. | A stale preview requires refresh. Decline replacement, close local intake, relink or reopen an earlier revision. | Scope, Sources, RasterRecipes, HistoryAndBrief · #1380 #1401 #1403 #1395 |
| Table and map | Confirm the selected vector and key for a join, detach, representation, derived column or deletion. Inspect measurements, projection, geographic edits and thematic classes. | A duplicate or stale key blocks Apply. Cancel a measurement or edit. Treat an unsupported drop separately from a valid file requiring inspection. | TableReview, Geography, DistrictAtlas, Intake · #1386 #1410 #1439 #1396 |
| Catalog | Review a transfer, licence, connection, saved reference, area, place, comparison or recipe. Edit credentials in the connection sheet. | Test and revoke require separate decisions. Confirm restart, removal or restoring a previous verified record. Retry failed transfers through Activity. | Providers, Discovery, Acquisition, Products · #1397–1400 |
| Drawing Board | Open status detail, label and anchor controls, precision, position, label search and numeric edits. Inspect terrain nodes, composition, grid text and preparation. | Cancel pinning or edits. Confirm a renderer change or Levels adjustment. A locked feature cannot be changed. | Canvas, Label, Light, Anchor, Terrain · #1405–1409 #1404 |
| Layout | Use page add, removal or custom size, guides, artwork dialogs, frame grid labels, legend entries, route profile, stroke, text library and swatches. Import SVG, Freeze or manage links explicitly. | Confirm spot replacement or removal, cancel a deletion, repair a broken link or return to the source frame. | Pages, Frames, Furniture, Precision, Type, Inks, Links, Specialist · #1411–1420 |
| Brief, Chat and History | Choose the inspector tab. Edit a brief and assign labels, inspect earlier work or open the conversation drawer. Review permission detail and individual changes. Native host actions may need another file panel. | Deny, Stop, close the proposal or return to the parked draft. Removing private history has a separate confirmation. | HistoryAndBrief, Ask, Permission, Reprepare, PrivateHistory · #1395 #1421 #1424 #1427 #1428 |
| Proof Room and files | Choose or create a page, position detail by point, inspect warning evidence and approve a scoped export. Choose GPX, geographic data or page artwork according to the active object. | Locate a finding, stop the preview or cancel save. A missing destination, unsupported content or invalidated review prevents publication. | ReviewNavigation, TitleDetail, Preflight, Delivery, MapDelivery · #1429 #1431 #1433–1435 |

## How to reconcile

1. Compare the candidate’s `app/Sources/App/MainMenu.swift`, AppDelegate settings, every context menu, toolbar, sheet, popover, canvas tool and NSPanel with this baseline. Include runtime contributions from plugins or dynamically generated presets if present.
2. For each difference, name the previous action, new path, prerequisites, shortcut, evidence and owning PR in the Q05 review. Include actions that are intentionally unavailable because of missing prerequisites. Missing parity is a defect, not an implicit scope reduction.
3. Exercise the full matrix again on the sole-interface build at Q06. No action may depend on a Debug flag, a legacy window, a prototype asset or an installed model unless that action genuinely requires inference.
