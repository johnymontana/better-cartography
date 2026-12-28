# 3D cartographic scenes and publishing — Better Cartography

Product and engineering proposal v2 · Supersedes Terrain Frames v1 · 28 December 2026 · Baseline c1c326a5 · For decision, unscheduled.

The companion PDF includes original concept illustrations. The requirements and acceptance criteria are included here.

## 01  3D cartographic scenes and publishing

Create a geographic scene once, then publish a printed map, a portable model, an interactive website and a physical relief. A drone flight can supply the detailed foreground of that same scene.

_TETON RANGE    /    USGS elevation and hydrography   ·   25° viewing elevation   ·   2× height   ·   Illustrated study_

### The architectural decision

Make **3D Scene** a named, editable project object with its own identity, geographic reference, layer bindings, materials, annotations and saved views. Users can build and deliver a scene without creating a page. A Terrain Frame now places a view of that scene into Layout.

> **First investment**   Prove the separation with the same Tetons scene in two outputs. Export an unexaggerated GLB into Blender and a labeled 2× print proof. Change a shoreline once. Both deliverables should update on regeneration, with the print camera and manual label edits preserved.

**Roadmap.** Maintain the current launch plan. After admission, qualify the scene foundation and the model and print workflows first. Add reconstructed drone surfaces, interactive web bundles, local photo processing and fabrication through separately tested releases.

***Version 2** replaces the frame-only proposal. The section order matches the PDF pages. The plan uses [checkout c1c326a5](https://github.com/johnymontana/better-cartography/blob/c1c326a520aaf3775ee22701dd8d80a7c94882be/AGENTS.md), project contracts and the earlier [USGS sample](https://github.com/johnymontana/better-cartography/blob/c1c326a520aaf3775ee22701dd8d80a7c94882be/testdata/tetons/sources.json). The drone case is a proposed acceptance fixture. No application feature, survey result, release date or budget has been approved.*

## 02  What the cartographer delivers

The customer owns a changing geographic project. Each recipient needs a different representation of it, with a clear record of what was preserved, simplified or left out.

**Data flow**  Map data, drone flights or reconstruction products → project scene with source bindings, objects, style, anchors and named views → independent layout frames, models, web experiences and fabrication exports.

| Customer | Revision to support | Evidence of success |
| --- | --- | --- |
| Park publisher | Update a trail in the GIS layers. Reopen two named viewpoints and revise the visitor guide. | A plan map and oblique illustration update together. Required anchors and manual type survive. |
| 3D artist | Open the new terrain in Blender, inspect scale and orientation, then replace the baked color with a relightable material. | Geometry, UVs, north, elevations and material slots round-trip within stated limits. |
| Drone mapper | Reconstruct a bluff from 480 photos. Add the detailed site inside a regional terrain scene. Repeat the flight next season. | Two versions remain comparable. The author can inspect registration and choose when the new survey replaces the old one. |
| Web publisher | Embed an interactive route with named views and selected stops on the park’s own site. | A visitor finds each stop on phone or desktop. No raw photos or private attributes ship. |
| Museum fabricator | Make a relief with a raised trail and tactile key based on the same area. | Physical dimensions, seams and minimum relief pass a slicer test and a printed sample. |

*Existing [QGIS](https://docs.qgis.org/4.4/en/docs/user_manual/print_layout/layout_items/layout_map3d.html) and [ArcGIS Pro](https://pro.arcgis.com/en/pro-app/latest/help/layouts/add-and-modify-map-frames.htm) layouts establish a baseline. Test differentiation by the cost and fidelity of the next revision across multiple deliverables. Each destination needs its own evidence of repeat use.*

## 03  What changes from the first plan

The original proposal centered on a print frame. Version 2 moves geographic authorship into the scene, retains the detailed page workflow and adds three publishing paths plus a drone input pipeline.

| Area | Decision in this revision | Where to inspect it |
| --- | --- | --- |
| Product and roadmap | Select one product decision at a time after 1.0. Keep the initial vertical slice small enough to expose architectural mistakes early. | 04–05   Roadmap and discovery |
| Scene workspace | New, duplicate, save, reopen and publish independently. Share views deliberately. Use layout for final page editing. | 06–07   Scene authoring and destination profiles |
| Flight workflow | Start with registered products. Then accept hundreds of originals through a controlled local reconstruction adapter. | 08–11   Flight UX, processing, accuracy, merging and reflight |
| Print and images | Bind a Terrain Frame to a scene ID and a saved view. Keep local camera overrides and type decisions in the layout. | 12–15   Frame UX, occlusion, local editing and proof |
| Engine | Represent source products, scene state and view-specific projections separately. Reuse Rust, Metal, labels, managed inputs and output jobs. | 16–22   Architecture, persistence, projection, visibility, memory and jobs |
| Publishing | Use a scene snapshot and a destination compiler. Define what can survive transfer and what triggers a warning or refusal. | 23–26   Model, interactive web, fabrication and transfer matrix |
| Delivery | Phase by working outcome. Set explicit gates for operator safety, geometry, print, web, model and manufacturing. | 27–31   Effort, proposed backlog, qualification and release |

### A concrete design constraint

A flight-derived surface and a terrain mesh are different data products. A site may include a vertical cliff, an overhang or a bridge. Preserve the textured mesh for visual work, a surface grid for mapping and a reviewed ground grid for fabrication where available. Declare which one each output uses.

*The illustrated designs are concept studies. All costs and targets are preliminary. The companion Markdown contains the product contracts, proposed acceptance tests and source links.*

## 04  Preserve the launch sequence

Use the existing milestones as foundations. The team should finish required print, terrain and reliability work regardless of any later investment in terrain frames.

| Milestone | Existing responsibility | Implication for this proposal |
| --- | --- | --- |
| M2 → M3.1 → M4 | [Terrain v1](https://github.com/johnymontana/better-cartography/blob/c1c326a520aaf3775ee22701dd8d80a7c94882be/docs/m2-status.md), typed local tools and [managed acquisition](https://github.com/johnymontana/better-cartography/blob/c1c326a520aaf3775ee22701dd8d80a7c94882be/docs/m4-status.md) supply elevation, masks and source integrity. [#50](https://github.com/johnymontana/better-cartography/issues/50) and [#58](https://github.com/johnymontana/better-cartography/issues/58) have their own acceptance. | Consume the authoritative grid and source lifecycle. Reuse local tool admission. Support manual operation without a model. |
| M5 · active in checkout | [Illustration and layout](https://github.com/johnymontana/better-cartography/issues/68) owns frames, artwork, label editing, print, preflight and export. [#900](https://github.com/johnymontana/better-cartography/issues/900) covers PDF masks and effect recovery. | Keep current blockers in M5. Record limits in the shared page compiler and writer. A new frame must pass the same production checks. |
| M5.1 | [Templates](https://github.com/johnymontana/better-cartography/issues/385), [atlas](https://github.com/johnymontana/better-cartography/issues/386) and [batch revisions](https://github.com/johnymontana/better-cartography/issues/387) own Studio workflows. | Design stable bindings. Reject unsupported terrain template or atlas operations explicitly until separately qualified. |
| M3.5 | [Terrain v2](https://github.com/johnymontana/better-cartography/issues/479) covers retouch, agent coverage and [full qualification](https://github.com/johnymontana/better-cartography/issues/478). Source lifecycle work moved into M4. | Use the accepted display pipeline, including masks and retouch. Preserve raw heights and distinguish shader edits from geometry. |
| M5.5 | [Spatial production](https://github.com/johnymontana/better-cartography/blob/c1c326a520aaf3775ee22701dd8d80a7c94882be/docs/m5.5-status.md) includes units, identity, editing, and [one selected geographic PDF frame per page](https://github.com/johnymontana/better-cartography/issues/455). | Reuse measurement and reconciliation contracts. Allow only eligible plan frames to receive geographic registration. |
| M6 → M7 | [Native qualification](https://github.com/johnymontana/better-cartography/issues/393), [migration](https://github.com/johnymontana/better-cartography/issues/396), [agent evaluation](https://github.com/johnymontana/better-cartography/issues/404), [final artifact](https://github.com/johnymontana/better-cartography/issues/405) and [commerce](https://github.com/johnymontana/better-cartography/issues/407). | Extend the same test regimes when selected. Keep single-document creation and professional export in Pro and Studio. |
| After 1.0 | [Admission](https://github.com/johnymontana/better-cartography/issues/420) weighs reliability, customer pain and capacity. [Inspection](https://github.com/johnymontana/better-cartography/issues/88) excludes production output. | Admit scene creation and publishing separately. Reuse [#89](https://github.com/johnymontana/better-cartography/issues/89) for portable web packaging. Schedule one major discovery at a time. |

### What would change the order?

Reliability or access incidents take precedence. Coordinate [web delivery](https://github.com/johnymontana/better-cartography/issues/89) with the scene work. Existing plans do not cover a full mesh viewer. Move publication forward only on recorded repeat demand and a founder capacity decision. Keep the inspection study independent in either order.

*Baseline   /   [Execution order](https://github.com/johnymontana/better-cartography/blob/c1c326a520aaf3775ee22701dd8d80a7c94882be/AGENTS.md)   ·   [Product plan](https://github.com/johnymontana/better-cartography/blob/c1c326a520aaf3775ee22701dd8d80a7c94882be/PLAN.md)   ·   [M5 checkpoint](https://github.com/johnymontana/better-cartography/blob/c1c326a520aaf3775ee22701dd8d80a7c94882be/docs/m5-status.md). The checkout includes changes after that checkpoint. Historical issue titles and older sequence text do not override the revised owner order.*

## 05  A five-day discovery study

The first decision is whether to fund a vertical slice. A carefully observed edit to an existing client proof provides more information than a polished flyover.

| Timebox | Activity | Decision evidence |
| --- | --- | --- |
| Before day 1 | Founder records one candidate, cash limits, consent, rights to reproduce files and what will be learned. Proposed extra agent and infrastructure budget is $0 within existing allowances. | Seek at least three independent relevant users and two permissioned workflows/files per [#420](https://github.com/johnymontana/better-cartography/issues/420). Record gaps as unknown. |
| Day 1 | Observe each author’s existing QGIS, Blender, Natural Scene Designer or other workflow. Collect the first proof, concrete revision requests and the next similar paid job. | Baseline elapsed time, hands-on minutes, app switches, recovery steps, output types and uncorrected errors. |
| Days 2–3 | Stage a guide revision and a GLB handoff. Compare changing a camera, a hidden anchor and a shoreline against the current route to Blender. Observe one operator’s existing drone products if permitted. | Use a storyboard or assisted mockup. Mark simulated steps. Do not claim time saved from tasks performed by a facilitator. |
| Day 4 | Ask authors to resolve a revised proof and inspect the model in its recipient app. Observe whether they keep manual work, want an external renderer or prefer to deliver an ordinary plan. | Record conflicting needs, risky mistakes and retouch requirements. Identify which deliverables recur and who pays. |
| Day 5 | Compare value, founder effort, cash, licensing, support load and displaced roadmap work. Decide to select a bounded slice, investigate later, narrow to handoff or stop. | Write one decision record with owner, missing evidence, release exclusions, next budget and a specific revisit trigger. |

### Do not conflate two experiments

**Inspection, #88.** In its own timebox, compare the current 2D tools, temporary shear and a linked camera. Seed relief errors alongside clean controls. Measure completion, true detections, false alarms, manual fixes and blinded final quality. Record negative results, motion discomfort and named-hardware costs.

**Publication, this proposal.** A successful inspection study cannot establish print demand. A weak inspection result still allows a publication case if editors repeatedly need revised deliverables. Prior [shearing research](https://inria.hal.science/hal-01105179v2) concerns elevation perception. Collect separate web, drone and fabrication evidence before each investment.

*A five-day study cannot qualify a renderer. If recruitment, a representative comparison or hardware evidence is incomplete, document the shortfall and return a bounded next decision.*

## 06  Start without a page

Choose New 3D Scene from the project sidebar. Start from selected map layers, an elevation file, a reconstruction folder or a flight. Name the scene, define its extent and open it alongside the map.

_PROPOSED UI    /    Three saved views of the Tetons. The scene exists independently of its two page references._

### Every scene has a home

List Scenes alongside Maps and Layouts in the document navigator. Selecting one opens a map-dominant 3D workspace with a scene layer list at left and Inspector or Assistant at right. A source picker shows coverage, units, surface kind and any missing resources. Offer a split map for cross-checks.

Orbit and pan freely in the workspace. “Save View” captures a named composition. Editing a saved view lists affected frames and publishing presets. “Save As New View” creates a separate ID. Protect locked items and provide numeric controls for all camera operations.

### A clear answer to “what else will change?”

Scene edits list affected destinations before a broad change. Duplicate Scene copies the recipe and assigns fresh scene and view IDs while sharing immutable source assets. Editing a shared source style is distinct from overriding it in just one scene. Use a frame override for a single page.

Deleting a layout leaves the scene intact. Deleting a referenced scene offers rebind, detach a clearly labeled static proof or cancel. Show dependent outputs before removal. Undo restores bindings together. No external file or published site is changed by an edit.

*Concept uses the Tetons study. Keep the [native shell](https://github.com/johnymontana/better-cartography/blob/c1c326a520aaf3775ee22701dd8d80a7c94882be/docs/design/baseline.md), compact sidebar and inspector behavior. Allow full scene editing without an installed language model.*

## 07  One scene, four destinations

Choose Publish Scene, select a destination and review a preview generated with that destination’s rules. The left side shows the scene. The right side shows what the recipient will actually get.

| Destination | Choices in the inspector | Proof before delivery |
| --- | --- | --- |
| Page or image | Place saved view in a new or existing layout. Set page dimensions, crop, type and physical output resolution. Use an image preset for a standalone proof. | Physical size, visible features, warnings, rasterized areas, fonts and the print profile. A page may reference several scenes. |
| 3D model | Choose GLB or an interchange kit. Set geometry error, texture budget, 1× or illustrated height, baked or relightable surface, origin disclosure and included objects. | Orbit the compiled file after reimport. Compare dimensions, triangle count, textures and a list of excluded annotations. |
| Interactive web | Choose terrain tiles or a bounded model viewer. Set start view, navigation limits, feature and field allowlist, label density, attribution and accessible alternative. | Inspect desktop and phone previews served over HTTP. Review bundle contents, size, rights and external requests before writing. |
| Physical relief | Set dimensions in millimetres, base thickness, height factor, minimum raised detail, splitting and print process. Preview the individual parts. | Cutaway, wall and slope checks, watertight result, material legend, dimensions and build volume. Surface a test coupon first. |

### Profiles, versions and re-export

A named profile references one scene plus an optional saved view and destination-specific settings. A print frame owns its own placement. Create each artifact from a verified revision. Report the resolved inputs and settings in a manifest. Mark previous builds “Outdated” after relevant changes. Rebuild only on request.

Show differences as retained, transformed, omitted or blocked. Require explicit acceptance of lossy fallbacks. If an omitted element is marked required, block delivery until its treatment changes. A model can omit the editorial lake labels when the client asks for plain geometry, while the print brief still requires them.

> **Export is local.**   Save the artifact to a chosen destination. Uploading, printing on a device or sending a scene to a service is a separate action. The launch proposal includes no managed hosting or unattended uploads.

## 08  From 480 photos to a coastal scene

A park commissions an interpretive map of a coastal bluff. A licensed operator supplies 320 downward-looking photographs and 160 oblique photographs of the cliff. The author needs a local 3D model, a trail guide, a web view and a tactile exhibit.

_PROPOSED UI    /    Flight inventory with fictional counts and QA flags. No flight data was supplied._

### 01    Import the flight

Choose New 3D Scene → Drone Flight → Add Folder. Index files without changing the originals. Group by camera, lens, timestamp and flight. Show thumbnails, a flight path where coordinates are available, EXIF orientation, focal length, dimensions, location, altitude source and missing metadata. Offer a flight log, camera priors, masks and control or check points as sidecars.

Flag unreadable files, exact duplicates, soft frames, exposure shifts, unreliable timestamps, GPS outliers and weak coverage. Let the author inspect flagged images and record exclusions. Do not infer coverage or overlap solely from the number of photos or the drone path.

### 02    Set expectations before processing

Assume 20 MP JPEGs averaging 8 MB for this exercise. The 480 originals total about 3.84 GB. A single decoded RGB copy of the entire set would consume 28.8 GB before feature matching or depth maps. Stream thumbnails and batches. Estimate scratch space using the chosen engine, settings and a measured pilot. Offer a lower-resolution draft.

**Target result.** Place a cliff mesh in the regional DEM, add a trail, two lookouts and a closure boundary. Export a textured site GLB, publish a web tour of the lookouts, print an annotated guide, and build a relief using the reviewed ground grid. Withhold all camera positions and source photos from public artifacts.

*Scenario and UI flags are hypothetical. The Tetons illustrations come from elevation data. No drone photos were supplied or processed. The intended site is a local example, independent of the Tetons fixture.*

## 09  Turn photos into measured products

The author chooses “Build from photos” or “Import existing reconstruction.” Both routes create a versioned reconstruction record. Raw photographs stay private source material.

| Stage | Work and feedback | Failure or recovery |
| --- | --- | --- |
| Inventory | Pin a manifest of image IDs, content hashes, camera metadata, accepted masks, acquisition dates, calibration, log, license and local source references. | Detect moved or altered files. Relink by verified identity. Support linked originals or an explicit portable copy. |
| Align cameras | Use structure from motion to find matching features, estimate poses, calibrate lenses and optimize the sparse reconstruction. Display connected groups, aligned images and reprojection residuals. | Separate disconnected groups. Inspect blur, weak texture, duplicate exposures and missing cross-strips. Retry selected photos or request more imagery. |
| Reference | Set horizontal CRS, height datum, units and camera-position uncertainty. Mark ground control in multiple photos. Reserve independently surveyed checkpoints. Re-optimize the solution. | If reference is absent, allow an unregistered local draft. Keep it separate from GIS layers. Require a valid scale for metric deliverables. |
| Reconstruct | Use multiview stereo depth to reconstruct dense surfaces. Generate the requested point cloud, textured mesh and elevation products. Orthorectify and mosaic the photographs. | Show stage, resource use and cancel state. On low disk pause at a supported checkpoint or stop safely. Retain successful stages only if valid. |
| Review and adopt | Inspect a draft with holes, confidence, textures, camera poses and ground control. Accept products individually. Record parameters, solver version, transforms, hashes and the processing report. | Reject failed outputs without losing the prior scene. Reprocess with edited masks or settings. Never imply that all products have identical quality. |

### Implementation sequence

First support an existing [OpenDroneMap](https://docs.opendronemap.org/outputs/) or [Metashape](https://www.agisoft.com/features/professional-edition/) project through documented export files. Then add an in-app flight job targeting one separately installed, tested local processor. Keep external file interchange available. Treat any future embedded solver as a different investment.

A missing geotag does not necessarily eliminate a useful photo. Retain it for matching and explain what additional reference is needed. If a sea surface provides no reliable tie points, preserve the gap and show a separate, labeled water treatment in the illustration.

*References   /   [COLMAP reconstruction tutorial](https://colmap.github.io/tutorial.html)   ·   [Metashape Professional 2.2 manual](https://www.agisoft.com/pdf/metashape-pro_2_2_en.pdf)   ·   [OpenDroneMap ground control](https://docs.opendronemap.org/gcp/). Product support depends on the exact release, inputs and settings.*

## 10  Place the flight in a larger world

Use the detailed reconstruction where confidence is high and the regional terrain outside it. Preserve an inspectable boundary. A seamless visual blend cannot establish geographic accuracy.

### Check alignment before combining sources

Display horizontal and vertical residuals separately with checkpoint locations, count, distribution, mean bias, RMSE and maximum error. Compare against tolerances set for the intended use before processing. Do not include control points used for fitting in the independent accuracy figure. Report pixel reprojection error separately from ground accuracy.

Read ellipsoidal, orthometric and relative takeoff heights distinctly. Verify the geoid, transform grids, capture time and coordinate axes. RTK or PPK metadata can improve priors but cannot replace independent checks. If accuracy is unknown, label the product illustrative. Block alignment to other geography if the reference transform is unresolved.

| Product | Use in North Bluff | Critical distinction |
| --- | --- | --- |
| Orthomosaic | Drape a clipped, reviewed GeoTIFF over the site. Blend toward a generalized color ramp outside the flight. | Contains baked shadows and sensitive detail. Inspect ghosted trees and water. Redact before generating any exported texture levels. |
| DSM and DTM | Use the surface model for canopy and structures. Use a separately qualified terrain grid for ground routes and a relief print. | A DSM includes objects. A DTM needs sufficient observed ground and defensible classification. Keep the regional DEM under dense canopy if necessary. |
| Textured mesh | Retain vertical faces and overhangs in a bounded site mesh. Clip or mask the lower-detail terrain beneath the replacement footprint. | Avoid overlapping coincident faces. Anchor a marker to the correct surface. Use a reviewed heightfield for simple relief fabrication. |
| Point cloud | Retain optional LAZ, LAS or PLY as evidence or an upstream processing input. | Do not require a general point-cloud editor. Record missing CRS and color semantics where applicable. |

### A second flight six months later

Create a sibling reconstruction and compare identical viewpoints before switching. Check co-registration on independent stable ground. Preview affected labels, route and mesh boundaries. Accept as one reversible update. Keep date, uncertainty and rejected surfaces available. Do not report erosion from visual differencing alone.

*See [mapping accuracy](https://docs.opendronemap.org/map-accuracy/) and [independent check points](https://www.agisoft.com/pdf/metashape-pro_2_2_en.pdf). The flight brief is interpretive and makes no survey-grade claim.*

## 11  Isolate the reconstruction worker

The app coordinates the flight, validates the results and builds the scene. Delegate photogrammetry to a version-pinned local tool. Keep raw data on the user’s machine unless they deliberately choose an external workflow.

| Path | Evaluation | Proposed boundary |
| --- | --- | --- |
| File interchange first | Read GeoTIFF orthomosaic, DSM or DTM, plus a textured OBJ with MTL and images or a supported GLB. Read an explicit coordinate manifest, masks and optional quality report. | Validate each asset independently. An OBJ filename cannot establish georeferencing. Reject ambiguous axis, origin and scale assumptions. |
| Local job candidate | Evaluate [NodeODM](https://www.opendronemap.org/nodeodm/) with a user-managed [OpenDroneMap](https://docs.opendronemap.org/arguments/) installation. Pin API and engine versions. Probe supported products, local runtime prerequisites, privacy and performance. | Staging images to a local service makes another copy. Preview bytes and retention. Restrict connections to an approved loopback worker. Disallow remote dispatch in this release. |
| Commercial option | Keep [Metashape Professional](https://www.agisoft.com/features/professional-edition/) interchange available. Evaluate automation only with permitted APIs, appropriate customer licenses and measured demand. | No bundled proprietary engine, license bypass or automatic purchase. Review all redistributable components under [#403](https://github.com/johnymontana/better-cartography/issues/403). |

### Job contract and storage

Plan → inventory → alignment → reference → dense reconstruction → products → verification → adoption. Model this as a dependency graph. A mask change invalidates matching and its descendants. Changing a texture size need only rerun texture generation if the worker can reuse the mesh. When a backend exposes only a single task, display its actual state and restart boundary.

Keep large transient files outside the editable package. Verify returned paths, product counts, CRS, bounds, file budgets and hashes before atomic adoption. Only import requested products. Preserve enough provenance to relink and reproduce. Purge private staging after verified completion or according to an explicit retention choice. A canceled request awaits worker confirmation.

> **Capacity gate**   [ODM guidance](https://docs.opendronemap.org/installation/) estimates 32 GB RAM or RAM plus swap for 500 images. Benchmark actual 480-photo settings separately from 16 GB scene editing. [Split–merge guidance](https://docs.opendronemap.org/large/) excludes merging textured meshes. Keep submeshes or request a separate build. Do not promise full-flight reconstruction on every supported Mac.

*The renderer remains usable when the solver is absent. Already adopted assets must open offline. Keep the processing dependency outside agent inference and qualify the Mac runtime, container footprint, licensing and update policy before recommending installation.*

## 12  From a plan to a terrain view

Choose Insert Terrain Frame in Layout. Pick a scene and saved view, draw a rectangle and edit its contents. A shortcut from a map can create the scene and its first frame in one transaction.

_CONCEPT    /    Adjusting the camera inside a fixed page frame    •    Proposed UI_

### A predictable first view

For a new scene, select the surface. Show units, coverage and preparation needs. For a plan frame, copy its geographic area and eligible layer visibility once. Neither camera follows subsequent plan pans. A local plan inset remains an ordinary independent map frame.

For a new camera, start at 1× height, looking north with the camera 35° above the target horizon. Fit the full surface with a margin. Present a compass, 1× comparison and Reset. An unchanged top-down map stays available. Warn on missing elevation, explain CRS preparation and offer the existing repair flow.

### Frame mode and contents mode

Drag the frame to move artwork. Return or double-click edits its contents. In this proposed mode drag orbits the target, Space-drag pans, pinch changes orthographic width. Numeric fields and arrow steppers cover every action. Lock the target during orbit. Preserve the recorded grid-light direction.

Only commit a complete gesture or field edit, once, through Undo. Escape drops an active gesture, then leaves contents mode on the next press. It never cancels an export. Navigation in an optional inspection window is transient. A local camera override leaves the saved scene view intact.

*Adapt [FrameContentsMode](https://github.com/johnymontana/better-cartography/blob/c1c326a520aaf3775ee22701dd8d80a7c94882be/app/Sources/Layout/FrameContentsMode.swift) and [boards 18–19](https://github.com/johnymontana/better-cartography/blob/c1c326a520aaf3775ee22701dd8d80a7c94882be/design/native-v0.2/README.md). The orbit gesture is specific to terrain. The concept simplifies the shell to show the interaction. Ordinary map frames retain their current drag-to-pan behavior.*

## 13  Show the author what disappeared

A client asks for the opposite view. Two label anchors now lie behind a ridge. Hold those labels for review so readers never mistake the foreground slope for a lake.

_CONCEPT    /    Reviewing hidden lake anchors after reversing the view    •    Proposed UI_

### Make the brief explicit

Select a feature in the plan map or layer list and choose “Require in Terrain View.” A point uses its own anchor. For an area, suggest an interior point and let the author set a better anchor inside it. A route reports visible, hidden, clipped and unknown lengths separately.

The review list names every affected item. Select a row to focus the anchor in the plan and the area of concern in the illustration. Keep formerly placed text in the document. Suppress misleading ordinary labels and retain their offsets. Draw hidden markers only in a labeled review overlay.

### Compare, then choose

Show the current view, a higher angle and the reverse bearing as drafts with the same crop, light and height factor. Compare required anchors first, route visibility second. Offer “Use view” as one transaction. A user can instead move an area anchor, add a locator or explicitly remove the requirement.

In the Tetons test at 25° and 2×, the west-side view hid 23.05% of mapped lake cells, including the Leigh and Phelps anchors. The east-side view hid 0.60%. Camera-side reversal changed the story. These area statistics and point visibility answer different questions.

*Concept counts refer to four selected lake anchors. The original experiment used a 25 m working grid and parallel projection. These are illustrative tests of projection geometry, independent of observer viewshed analysis.*

## 14  Keep edits local and reversible

Distinguish source changes, scene appearance, saved views and frame overrides. A frame-specific label adjustment must never change a web label or move a 3D marker.

| Inspector area | Controls | Revision behavior |
| --- | --- | --- |
| Surface and light | Show the source resolution, relief recipe and reference scale. Reuse terrain tint, generalization, shadows where supported, masks and retouch. Provide an unshaded geometry check. | Open the existing shared editor with a list of affected views. Never silently change the source when dragging the camera. |
| Camera and crop | Target, heading, angle, height factor, width and geographic extent. Fit sets a width once. Resizing retains target and width, adjusting visible height with aspect. | Pan and orbit leave the page box fixed. Page rotation turns the whole illustration. Recheck clipping, labels and output size. |
| Layers | Offer surface fill, ground line, point marker, label and hidden. Follow scene order within each role. Show a concise reason for every unsupported style. | Visibility overrides are local. Show a difference list on shared style updates. New project layers require explicit inclusion in the scene. |
| Type and leaders | Move text in points. Change wording, leader, anchor or priority. Pin manual placement. Offer reset for one override with a preview. | Preserve compatible IDs and edits. Keep a missing target in a review queue with the old text and position. Offer relink, suppress or retain as independent page artwork. |
| Review and history | Identify approximate preview, changed source, missing data, lock owner or stale comparison. Jump to the exact item in context. | Save a draft even with review findings. On reopen, rerun invalidated checks. Undo and Redo restore frame content and bindings together. |

### Small windows and accessibility

Keep the [800 × 500 minimum](https://github.com/johnymontana/better-cartography/blob/c1c326a520aaf3775ee22701dd8d80a7c94882be/docs/design/baseline.md) with one shared Inspector or Assistant utility. Collapse thumbnails to a one-at-a-time comparison. Retain pending fields on panel changes. Provide a keyboard path from insertion through export, visible focus, VoiceOver values with units, noncolor status text and static alternatives to animated transitions.

For simultaneous edits, show what changed and let the author refresh or discard a stale draft. A background result cannot change the selected frame, replace a newer label adjustment or publish behind a dismissed proposal.

*Follow [native adoption guidance](https://github.com/johnymontana/better-cartography/blob/c1c326a520aaf3775ee22701dd8d80a7c94882be/docs/design/reviews/698-native-adoption-plan.md) and boards 11–13, 16 and 18–23. Test at 800, 900 and 1,100 points wide and with enlarged text.*

## 15  Make the proof explain the file

Review the complete page at output size. Preflight should answer what will print, what has changed since the last proof and which features need a decision.

_CONCEPT    /    Checking the 1× illustration and its PDF/X-4 settings    •    Proposed UI_

### Run the same checks from Layout and Export

**Fix before Final.** Block missing or changed sources, unsupported required overlays, unresolved required anchors, unreliable height units, insufficient render budget at the requested quality and existing print errors. A blocker names its frame, layer or label and offers a route to repair.

**Review explicitly.** Show nonessential hidden labels, approved gaps in route symbols, partial coverage outside the subject, low source detail, effects that rasterize and changed attributions. Mark unresolved proofs “Draft” outside the crop or visibly on draft output. Never mark a draft PDF/X-ready.

**Proof and publish.** Offer page fit, physical size and a full-resolution detail crop. Show effective terrain ppi, vector status, font handling, profile and clipping. Use the existing proof settings and output-intent controls. Recheck after a camera or label edit. Preserve previous files after failure or cancellation.

> **Example recovery**   “Leigh Lake is behind the ridge in Range overview. Compare cameras or select another point inside the lake.” A hidden point of interest has no automatic replacement.

*A final qualified page may contain an eligible registered plan map under [#455](https://github.com/johnymontana/better-cartography/issues/455). Treat the oblique frame as visual artwork. Do not attach its own metric scale bar, geographic grid, ordinary north arrow, world file or geographic PDF transform.*

## 16  A scene compiles into many outputs

Keep the geographic scene independent of camera projection, print resolution and device. A destination compiler requests the appropriate representation from a verified scene revision.

**Data flow**  Map data, drone flights or reconstruction products → project scene with source bindings, objects, style, anchors and named views → independent layout frames, models, web experiences and fabrication exports.

| Boundary | Existing foundation | Proposed responsibility |
| --- | --- | --- |
| carto-core | [Project reader](https://github.com/johnymontana/better-cartography/blob/c1c326a520aaf3775ee22701dd8d80a7c94882be/engine/crates/carto-core/src/project.rs), layer identities, [ArtKind](https://github.com/johnymontana/better-cartography/blob/c1c326a520aaf3775ee22701dd8d80a7c94882be/engine/crates/carto-core/src/art/mod.rs), [FrameView](https://github.com/johnymontana/better-cartography/blob/c1c326a520aaf3775ee22701dd8d80a7c94882be/engine/crates/carto-core/src/art/frame.rs) and [coordinate contract](https://github.com/johnymontana/better-cartography/blob/c1c326a520aaf3775ee22701dd8d80a7c94882be/docs/adr/0015-page-and-artwork-coordinates.md). | Define scene, view, export profile and reconstruction types. Add a separate TerrainFrame reference node. Preserve affine map semantics. |
| carto-session | [Immutable capture](https://github.com/johnymontana/better-cartography/blob/c1c326a520aaf3775ee22701dd8d80a7c94882be/engine/crates/carto-session/src/terrain_render/snapshot.rs), commands, [staged exports](https://github.com/johnymontana/better-cartography/blob/c1c326a520aaf3775ee22701dd8d80a7c94882be/engine/crates/carto-session/src/page_export.rs) and shared jobs. | Own edits, revision graph, asset lifetimes, solver adapter, preflight and destination-specific exports. Register tasks before heavy reads. |
| carto-data and carto-terrain | Managed input assets, [prepared operations](https://github.com/johnymontana/better-cartography/blob/c1c326a520aaf3775ee22701dd8d80a7c94882be/engine/crates/carto-session/src/terrain_execution.rs), CRS and raster processing. | Read flight products and masks. Expose elevation, validity, color, mesh tiles and explicit transforms. Never reconstruct elevation from color. |
| Scene compiler | Add Rust modules for shared cartographic geometry. Keep [plan terrain](https://github.com/johnymontana/better-cartography/blob/c1c326a520aaf3775ee22701dd8d80a7c94882be/engine/crates/carto-render/src/terrain_scene.rs) and existing [frame path](https://github.com/johnymontana/better-cartography/blob/c1c326a520aaf3775ee22701dd8d80a7c94882be/engine/crates/carto-render/src/page/frame.rs) intact. | Build local surfaces, indexed triangles, UVs, material recipes, feature keys and spatial queries. Share validated content between render and file writers. |
| carto-render and carto-labels | Metal/Skia, [page canvas](https://github.com/johnymontana/better-cartography/blob/c1c326a520aaf3775ee22701dd8d80a7c94882be/engine/crates/carto-session/src/page_canvas.rs), [label solver](https://github.com/johnymontana/better-cartography/blob/c1c326a520aaf3775ee22701dd8d80a7c94882be/engine/crates/carto-labels/src/lib.rs) and display list. | Resolve view-dependent depth, text and vector runs. Only the page target requires a page display list. Other targets consume geographic scene data. |
| Swift, FFI, CLI and agent | [Layout controls](https://github.com/johnymontana/better-cartography/blob/c1c326a520aaf3775ee22701dd8d80a7c94882be/app/Sources/Layout/LayoutWorkspaceModel+Frame.swift) and typed [capability registry](https://github.com/johnymontana/better-cartography/blob/c1c326a520aaf3775ee22701dd8d80a7c94882be/docs/adr/0012-capability-registry-and-operation-contract.md). | Provide thin clients over session operations. Keep heavy jobs outside UI and model inference. Keep private source data out of published schemas. |

*Prefer modules in existing crates until dependency, licensing or test isolation justifies another crate. Keep external photogrammetry processes isolated from the app and any untrusted file parsing bounded.*

## 17  Give scenes their own identity

Extend the project reader with a scene registry independent of pages. Save a scene even if the document has no layout. Persist authored settings and verified assets. Regenerate derived caches.

| Proposed type | Persisted data | Identity and behavior |
| --- | --- | --- |
| SceneV1 | Stable scene ID, revision, title, extent, display CRS, origin, units, vertical reference, style scale, surface stack, objects, lighting, annotations and named views. | Own the composition. Bind layers by stable ID and version. Permit one authoritative base grid initially. Later site patches own explicit footprints. |
| SurfaceBinding | Source ID, product role, registration transform, validity mask, coverage polygon, priority, seam treatment, time and provenance. | Differentiate bare earth, DSM, photo mesh and visual-only imagery. An imported original mesh is an asset. Its simplified preview is disposable. |
| ReconstructionV1 | Flight manifest, calibration and masks, reference and uncertainty, processing recipe and engine version, asset IDs, hashes and quality report. | Many scenes can reference one immutable solution. Reprocessing creates a new version. No dependency on an installed solver for reopening. |
| SceneViewV1 | View ID, target in E/N/H, heading from grid north, viewing angle, width, vertical multiplier, height pivot, optional visibility overrides and crop. | Own a named composition. Orthographic initially. Perspective requires a distinct lens contract later. Navigation remains temporary until saved. |
| TerrainFrameV1 | Artwork ID, page box and transform, scene ID, view ID, optional camera override, page-specific visibility, label offsets, leaders and checks. | Default follows the saved camera. First local edit explicitly forks only the camera. Reset returns to the saved view. |
| PublishProfileV1 | Profile ID, scene ID, optional view ID, target, allowed content, representation rules, tolerances and validation policy. | Version the profile. Keep paths, security bookmarks and credentials outside portable settings. Track builds separately from scene edits. |

### Compatibility and recovery

Extend Rust types, reader and writer, [generated schemas](https://github.com/johnymontana/better-cartography/blob/c1c326a520aaf3775ee22701dd8d80a7c94882be/schemas/README.md) and validation together. Allocate the next legal schema only on first durable use. Test unmodified legacy projects, unknown field refusal, backups, duplicate IDs and interrupted migration. An older reader must refuse an unsupported file without discarding scenes. Offer an explicit static copy for legacy consumers.

*Reference direction is one-way. Profiles and page frames depend on scenes. Scenes reference versioned source assets. A scene never needs a page or export artifact to reconstruct its contents.*

## 18  Share geography, adapt representation

A layer can express the same feature as a printed line, a mesh ribbon, an interactive route or raised relief. Keep one feature identity and store each presentation rule at its proper level.

| Component | Scene semantics | Destination rule |
| --- | --- | --- |
| Ground and water | Ground follows the selected surface. Lakes use a reviewed elevation or a color mask. Store coastlines, holes, uncertainty, ground selection and relative offsets independently. | Honor height semantics. Avoid adding duplicate roofs to a DSM, or extruded trees to canopy heights. Refuse unsupported geometry explicitly. |
| Geometry roles | Draped, terrain-relative offset or absolute height. Add optional extruded polygons and placed landmarks in a later scope. A vertical face requires a mesh hit and named surface. | Use triangles for portable paths if line widths matter. Web styling may instead use screen units. Printable geometry requires a tested positive width and height. |
| Materials | Named material binds linked layer styles to base color, normals, roughness, opacity, masks and optional baked relief. Assign texture color space and resolution explicitly. | Generate independent material textures. Preserve real shadows in photos as baked information. Flag the risk of shading them twice. |
| Annotation | Source ID, feature key and geometry signature, selected anchor, text, semantic priority and optional required subjects per view. | Page offsets live in points. Dynamic web labels require a runtime. Static labels in a model need geometry or a sidecar. Never promise a universal label layout. |
| Reconciliation | For a changed dataset, compare identity, geometry and dependencies. A row number alone cannot link across imports. Retain unmatched text, locks and original anchors. | Review split or merged features. Hold an ambiguous change for explicit relink. A publication decision is valid only for the reviewed dependencies. |

### Keep renderable assets separate from recorded intent

Use a local metric origin with reversible transforms and double-precision source coordinates. Select world-space mesh errors for model exports, screen-space errors for the viewport, page tolerances for print and physical tolerances for fabrication. A mesh simplified for a distant view must never become the source of a relief print.

When an imported mesh changes topology, keep the source version and original world anchor. Re-evaluate the intended surface, feature and uncertainty before rebinding. Triangle indices and UV coordinates alone cannot identify a landmark after remeshing.

## 19  Specify the geometry before the shader

For a page camera, start with parallel projection over a local heightfield. It produces a controllable illustration, avoids distance-dependent type scaling and supplies a small mathematical reference for test images.

### A coordinate contract that can be tested

Convert horizontal coordinates to a single local projected grid in metres. Verify vertical units and datum compatibility. Keep source coordinates in f64. Subtract a local origin before GPU conversion. For display use z′ = pivot + factor × (z − pivot). Apply that same mapping to the target and anchored geometry.

Let x and y be east and north displacement from the target, h the displayed height difference, θ the looking heading and α the angle below horizontal from the camera. At θ = 0 the camera looks north. East is right. For a westward view grid north is right. Use radians inside trigonometric functions.

> **Reference projection**   Right r = x cos θ − y sin θ. Forward f = x sin θ + y cos θ. Projected up u = f sin α + h cos α. Depth d = f cos α − h sin α, with smaller values nearer. With k = frame width in points / view width in metres, frame coordinates are (w/2 + kr, hBox/2 − ku). Apply page placement last.

At 90° the projection becomes a rotated plan. At 25° a horizontal metre along the viewing direction occupies about 0.423 of a cross-view metre. Picking reads winning depth and primitive ID, reconstructs the triangle point, then reports original heights. A void returns unknown. Limit initial controls to 10°–90° and 0.5×–4× height.

### Surface and appearance

Sample one validity-aware grid. Use consistent cell diagonals, shared boundary samples and matching seams. Skip triangles across invalid data. Keep edge halos for filtering. Plan final refinement by projected error, including silhouettes and route intersections. Do not bridge voids with skirts. Query beyond the visible crop where occluders or lighting require it.

For the initial print view, map the shared relief color once onto the surface. Honor tint, masks and retouch in geographic space. Keep display exaggeration separate from shadow and contour calculations. Do not light baked shading again. Height-based [aerial perspective](https://github.com/johnymontana/better-cartography/blob/c1c326a520aaf3775ee22701dd8d80a7c94882be/docs/adr/0009-versioned-terrain-contracts.md) remains a stylistic operation. Camera fog and physically recast shadows require later controls.

### Renderer decision

Implement a small deterministic CPU reference for fixtures and triangle tests. Evaluate Metal for interactive mesh drawing and a tiled CPU or Metal Final path using the same projection and depth conventions. Choose the production backend only after repeating the same visual and timing cases. On device loss retain the document and offer a qualified fallback or a clear retry.

## 20  Protect labels and linework

A finished page needs an answer for each feature. Which part is on the visible surface, which part is hidden and what should the reader see at the chosen print size?

### 01    Resolve and classify

For page output, read eligible features through the existing data and style layer using the crop plus a symbol buffer. Resolve filters and generalization at an explicit reference scale. Map layer order into the surface, vector overlay and annotation groups. Show reordering in the layer list. Refuse unsupported interleaving and effects until qualified.

For point and area anchors, sample the exact displayed triangle using the surface interpolation policy. Check crop and clip, surface validity and nearest depth. Return clear, occluded, outside, unknown or borderline. Derive depth tolerance from local precision and projected sampling. Use an exact local ray check near ambiguous boundaries. Send unresolved cases to review.

### 02    Keep a route on its own slope

Densify lines at terrain cell boundaries and refine until projected deviations stay inside a declared output tolerance. Interpolate against the rendered surface. Intersect projected segments with foreground depth, bracket visibility changes and split at the boundary. Check the full stroke footprint at silhouettes. Preserve joins, casing and dash phase across tile boundaries.

Measure visible, hidden, unknown and clipped shares by original ground length with the project measurement policy. Preserve their sum. Show hidden gaps by default. An author may add an explained diagrammatic overpass or separate inset. Require a decision if a critical section disappears. Bridges, tunnels and altitude-bearing data need explicit semantics or an unsupported diagnostic.

### 03    Place text once

Send only eligible anchors to the layout solver. Keep point sizes and leader geometry in frame points. Reserve manual labels and protected artwork first, then resolve remaining candidates by priority and stable ID. Check each leader endpoint and obstacle. Store frame-local overrides. A committed edit never moves a label in another frame.

> **Precision targets to test**   On known geometry, aim for ≤0.25 output pixel projection error and ≤1 pixel at resolved visibility transitions, with a separate ambiguous class. Require zero silently visible hidden anchors. Test equal camera views at different tile sizes and rerun against a dense reference.

*Bound the first style set to solid area drapes, simple paths with optional casing, basic point symbols, text, halo and leader. Mark unsupported curved labels, complex patterns and custom compositing before approval.*

## 21  Fit a large plate into a small Mac

A 24 × 36 inch frame at 300 ppi contains 77.76 million pixels. Color, depth and ID at four bytes each require about 890 MiB before multisampling, source data or labels. A full-buffer design is a poor default.

### Fix the bottleneck before adding more pixels

Today [page terrain](https://github.com/johnymontana/better-cartography/blob/c1c326a520aaf3775ee22701dd8d80a7c94882be/engine/crates/carto-session/src/page_export/terrain.rs) targets [300 dpi](https://github.com/johnymontana/better-cartography/blob/c1c326a520aaf3775ee22701dd8d80a7c94882be/engine/crates/carto-core/src/print_preset.rs), limits one terrain image to 16,777,216 pixels and holds a 1 GiB terrain budget. [Page preparation](https://github.com/johnymontana/better-cartography/blob/c1c326a520aaf3775ee22701dd8d80a7c94882be/engine/crates/carto-session/src/page_export.rs) builds scenes before job registration under the session lock. [Page canvas](https://github.com/johnymontana/better-cartography/blob/c1c326a520aaf3775ee22701dd8d80a7c94882be/engine/crates/carto-session/src/page_canvas.rs) likewise compiles on the caller. Move expensive work off that path for the new frame and measure the whole mixed page.

Capture a revision-bound request under lock, reserve memory and register a job. Prepare immutable tiles and source checks outside the lock. Run global projection and label layout once. Render guarded tiles or strips in a fixed global sample lattice. Crop exactly, then emit nonoverlapping tiles at common page coordinates. Do not raise the cap without bounding peak memory.

A 1,024² tile with three four-byte buffers is 12 MiB before overhead. Start with two in flight. Charge staging, readback, tile caches, destination encoding, Skia copies and [retained image owners](https://github.com/johnymontana/better-cartography/blob/c1c326a520aaf3775ee22701dd8d80a7c94882be/engine/crates/carto-core/src/display_list/image_pixels.rs). A list holding every tile still consumes a full plate. Prototype a bounded tile provider with a private spool and lazy writer reads, then verify memory after each page.

### Preserve the production file

Serve raster terrain and depth-clipped drapes below vector strokes, leaders and shaped text. PNG uses strips where supported. SVG embeds self-contained raster content with named groups. PDF uses the existing pdf-writer path, image objects and supported transparency groups. Test stitched strips or a streamed image object if viewers show hairlines. Validate rotated, fractional-point and bleed edges at multiple zooms.

Apply [ADR 0016](https://github.com/johnymontana/better-cartography/blob/c1c326a520aaf3775ee22701dd8d80a7c94882be/docs/adr/0016-pdf-x-4-production-profile.md) to PDF/X-4, including embedded press output intent, tagged RGB imagery, existing CMYK and spot policies, page boxes, compatible transparency and font checks. Detect conflicts before writing. Show localized fallback bounds and effective ppi for effects. Never flatten an entire page to work around an unsupported frame.

> **Final means fixed quality.**   Render the selected physical size even after a low-detail preview. If a writer cannot meet its budget, offer a smaller frame or explicit new quality setting and a fresh proof. Keep the last valid destination untouched. Test the PNG, SVG and PDF backends separately.

## 22  Make stale and canceled work harmless

Scene changes, source refresh, reconstruction and export finish at different times. Every result needs an immutable input identity and a rule for what it may replace.

| Event | Recompute or retain | Publication rule |
| --- | --- | --- |
| Gesture or resize | Coalesce by document, scene, view and frame. Reuse prepared heights and color. Invalidate projection, depth, overlays and placements. | Only the latest generation may repaint. Show the last valid image with an updating indicator. |
| Appearance change | Tint changes invalidate color and proof. Geometry-changing edits invalidate surfaces, visibility and placements. A label-only edit invalidates layout and proof. | Key each stage by its real dependencies, algorithm revision and quality. Never promote an approximate image to Final. |
| Refresh or relink | Revalidate source fingerprints, masks, transform resources, feature bindings and new coverage. Rerun affected checks and preserve incompatible edits for review. | Block stale publication. No network reads during an offline export. Repair missing prerequisites through existing preparation jobs. |
| Stop, failure, close | Cancel reads, queued tiles and encoding at safe boundaries. Retire in-flight resources after their GPU fence. Clean private spools on failure and next launch. | Recheck admission before atomic destination rename. Report committed versus canceled truthfully. Undo applies to document edits only. |

### Shared operations for humans and the local assistant

Suggested operations include scene.create, scene.inspect, scene.view.save, scene.compare, flight.plan, flight.run, reconstruction.adopt, art.terrain_frame.set, scene.preflight and scene.export. Require document, scene, expected revision and inputs plus typed target IDs as appropriate. Return changed IDs, findings, affected consumers, job state and committed effects.

Register each shipped action with [ADR 0012](https://github.com/johnymontana/better-cartography/blob/c1c326a520aaf3775ee22701dd8d80a7c94882be/docs/adr/0012-capability-registry-and-operation-contract.md) and [commit admission](https://github.com/johnymontana/better-cartography/blob/c1c326a520aaf3775ee22701dd8d80a7c94882be/docs/adr/0013-revocable-agent-commit-admission.md). Add inspect and action schemas, capability availability, UniFFI, Swift, CLI, deterministic fixtures and local-agent tests in the same slice. Enforce locks, protected labels and selection stability. Precise permitted edits commit normally. Subjective comparisons return bounded proposals.

Key builds by source, scene, profile and algorithm dependencies. Camera changes invalidate bound views, while geometry-only exports stay current. Verify revision at publish. Stage multi-file bundles privately and swap atomically or use a new versioned folder.

> **Example**   “Find a view that keeps all four lakes visible and leave my type alone.” Show alternatives and their hidden features. If no candidate works, explain the conflict. Recheck the chosen draft against intervening edits. Never send geography or screenshots to a cloud model.

## 23  Deliver a model another artist can edit

Make GLB the first portable target. The primary test is whether a recipient can locate, rotate, relight and revise the scene in Blender without rebuilding the geography.

| Profile | Delivery contract | Acceptance |
| --- | --- | --- |
| Portable GLB | [glTF 2.0](https://registry.khronos.org/glTF/specs/2.0/glTF-2.0.html) binary, embedded textures and materials, indexed triangles, UVs, normals and named groups. Prefer a self-contained core file. Offer unlit baked color with supported extension handling. | Run [Khronos validation](https://github.khronos.org/glTF-Validator/) locally. Reopen in Blender and a second viewer. Check axes, scale, seams, texture color, missing files and top-down alignment. |
| Artist kit | GLB with independent objects, unshaded tint, height GeoTIFF, masks, optional normal and occlusion maps, eligible vector overlays, camera descriptions, labels and manifest. | Change light and replace one texture. Preserve registration. Verify real light versus painted relief. Strip private feature metadata by default. |
| USD / USDZ follow-up | Use [USDZ](https://openusd.org/release/spec_usdz.html) for packaged Apple delivery after a receiving-app test. Document units, up axis, texture paths, supported materials and anchor behavior. | Inspect actual target Apple devices. At tabletop scale package a deliberate physical size. Keep the geographic transform and reduction factor in a companion record. |
| OBJ exchange | Optional OBJ, MTL, textures and explicit units/axes for a named legacy recipient. Use OBJ import for selected drone output. | Check relative filenames and references. Cameras, semantic layers and georeferencing need separate records. |

### Build from the surface, independently of camera visibility

Clip to an explicit geographic extent. Preserve ridges, shorelines, surface boundaries, UV seams and feature breaklines during simplification. Export all authorized sides of the mesh. Strip excluded geometry and repack texture atlases. Report triangle count, maximum sampled surface deviation, texture footprint and expected decoded memory.

Use local glTF axes +X east, +Y up and +Z south in metres. In a permitted private manifest include the E/N/H origin, horizontal and vertical references, transform, crop and height factor. Default to 1×. A styled 2× export must declare its pivot and exaggeration. Test inverse conversion at independent control points.

> **Existing feasibility evidence**   The separate Tetons exercise imported 393,216 vertices and 783,874 triangles in Blender 4.3.2 with a packed texture. It used an open surface and flattened color. It verifies a possible transfer path. Application export and general interoperability remain to be tested.

## 24  Give readers a map they can explore

Export a versioned static folder for the publisher’s own host. Start with the visitor task “Find the trailhead, inspect the pass and see the route in context.” Keep an accessible list and a plan alternative.

### Select a runtime by the shape of the data

**Terrain mode.** Extend [#89](https://github.com/johnymontana/better-cartography/issues/89) through a separate 3D decision. Use a pinned [MapLibre GL JS](https://maplibre.org/maplibre-gl-js/docs/examples/3d-terrain/) viewer and [PMTiles protocol](https://docs.protomaps.com/pmtiles/maplibre) for qualified layers. Encode heights as supported [raster DEM](https://maplibre.org/maplibre-style-spec/sources/) data and package separate color and vector tiles. Validate the chosen DEM archive path. Offer documented local tile files if an archive cannot meet the viewer contract.

**Mesh mode.** For an overhanging bluff use a bounded GLB with a pinned [Three.js](https://threejs.org/docs/#GLTFLoader) viewer, geographic transform, authored views and an allowlisted feature index. Use the viewer’s depth tests. A single-valued terrain grid cannot represent an overhang. Evaluate [3D Tiles](https://www.ogc.org/standards/3dtiles/) for a later large survey only when streaming is justified.

### Build a portable experience

Write index.html, versioned viewer assets, scene manifest, styles, tiles or model, local glyphs and sprites, thumbnail, text alternative, license notices, checksums and deployment guide. No secret tokens, raw photos, private endpoints or remote dependency by default. Reject unlicensed fonts or data and show the affected layers.

Fit supported zoom, bounds, bearing, pitch and detail transitions. Reproject only supported extents, preserve IDs across tile edges and disclose limitations around poles and the antimeridian. Buffer linework at seams. Use feature priority, depth rejection, hysteresis and collision checks to reduce label flicker. Point selection reveals sanitized content with a keyboard equivalent.

### Test what actually leaves the machine

Show the exact layer and attribute allowlist. Rebuild archives from permitted subsets, including lower zooms. Remove restricted textures, location metadata, paths and rejected flight content. Escape all field values, use validated links and prohibit injected code. Inspect the result outside the project with network requests recorded.

> **Handoff gate**   Serve locally and on an authorized representative static host. Test [Range requests, CORS](https://docs.protomaps.com/pmtiles/cloud-storage), content types, cache upgrades and absent assets. Verify a 206 response where required. Ship a deployable package with a clear host contract. Double-clicking a local HTML file is outside the promise.

*Provide a static fallback when 3D graphics are unavailable. Do not promise a fully offline browser without an explicit cache policy. A map export does not upload or host a website.*

## 25  Make a physical object that can print

Choose Fabricate Relief and specify the horizontal size, material and process. Derive the physical geometry from a reviewed surface. A terrain mesh made for viewing usually has open edges.

### Work in millimetres

Pick a geographic crop and horizontal scale. Derive one dimension from the other to avoid stretching the footprint. Display true and exaggerated relief side by side. Add a base and an optional rim. Require known source units and print orientation. Show how simplification and exaggeration change the smallest contours.

> **Worked example**   At 1:50,000 a 12 × 8 km crop becomes 240 × 160 mm. A 900 m height range becomes 18 mm, or 36 mm at 2×. A 4 mm base makes the total height 40 mm before trails or raised type. Check the actual print volume, rim and clearances. A 220 mm bed is too narrow for this orientation.

### Build and validate the solid

Select the base DTM, reviewed DSM or a separate approved surface. Show all holes and islands. Require an explicit fill, crop or exclusion policy. Preserve real water elevations where verified. For a general cliff mesh, first qualify a solid conversion or select a heightfield with a disclosed loss of overhangs.

Project authorized routes and boundaries as raised ribbons or grooves with physical widths. Simplify at fabrication tolerance, merge coincident vertices, create perimeter walls and a planar bottom. Orient faces consistently. Validate closed edges, positive volume, self-intersections, wall thickness, tiny islands and unsupported slopes. Flag features below process limits.

Split large parts on a shared seam grid. Match heights, add optional connectors with measured clearance, number parts and include assembly orientation. Do not cut through a critical waypoint without review. Preview the tactile hierarchy separately from the color artwork.

### Deliver and prove

Prefer [3MF](https://3mf.io/spec/) with explicit millimetres, named parts and supported materials. Offer binary STL with a units note and assembly manifest. Preview color losses on single-material devices. Verify dimensions in two independent slicers. Print a representative coupon with the steepest slope, narrowest route and a join. Test tactile maps with intended readers and an accessible key.

*See [TouchTerrain](https://www.mdpi.com/2220-9964/10/3/108) for a terrain-to-solid precedent. Manufacturing tolerances, printer settings and material compatibility require a tested profile. This scope exports files and does not drive a machine.*

## 26  Tell the author what survives

Every profile must declare how a geographic element becomes an output element. The review screen highlights differences from the source scene and blocks silent loss of a required element.

| Scene element | Page | Model | Web | Fabrication |
| --- | --- | --- | --- | --- |
| Ground grid | Raster plate at specified ppi | Simplified mesh with UVs | Raster DEM tiles or local mesh | Closed solid with a base |
| Cliff or bridge | Depth-tested image and visible edges | Separate mesh if permitted | Local mesh mode or a disclosed approximation | Require qualified solid or explicitly flatten |
| River and trail | Drape or split vector paths at depth breaks | Ribbon mesh, texture or sidecar | Interactive line or mesh with permitted ID | Raised strip, groove or omit by choice |
| Annotation | Upright text with leaders in points | Separate data or fixed geometry | Runtime labels, accessible feature list | Raised labels or an external tactile key |
| Color and light | Profiled image plus supported vector paints | Unlit bake or relightable materials | Supported shaders or reviewed bake | Material assignment, or monochrome loss |
| View | Saved camera plus local frame edits | Optional camera or manifest | Initial view and navigation limits | Only orientation and part layout |
| Geography | Plan frame only for registration | Local metres plus optional protected manifest | Public geography must be authorized | Millimetres, scale, orientation and height factor |
| Survey inputs | Approved imagery or derived layers | Clipped texture and permitted sites | Sanitized derivative tiles or mesh only | Reviewed geometry only |

### Shared export receipt

Record build ID, dependency fingerprint, engine and writer versions, target, declared bounds and units, selected products, error budgets, allowed features and fields, transformations, omissions, approvals, warning codes and artifact hashes. Keep the full audit trail private. Build a smaller, safe distribution manifest with attribution.

For restricted sites, test the exported bytes and visible geography. Check original texture atlases, low-detail tiles, thumbnails, material names, GPS, flight paths and EXIF. A local origin alone cannot anonymize a recognizable site. Reject publication when rights or required redactions are unresolved.

*Model, web and solid authors may select different geographic extents. Store them as independent profile settings. Each destination must support inspect, validate, cancel, retry, disclose and verify.*

## 27  Sequence the work by usable outcome

Use one major discovery at a time. The ranges are preliminary engineering person-weeks, including targeted tests and release checks in each phase. They assume an existing app, print system and external solver.

| Phase · effort | Deliverable and owner role | Condition for further investment |
| --- | --- | --- |
| 0   Discovery / ≤5 founder days | Product owner. Admit the first problem under [#420](https://github.com/johnymontana/better-cartography/issues/420). Confirm demand for two outputs from one scene and a credible paid revision task. | Prioritize a delivery brief and freeze success criteria. Select one bounded phase or defer. |
| 1   Scene core / 6–10 weeks | Engine and native UI. Durable scenes, named views, local surface rendering, dependencies. Prototype one GLB and one large print crop before committing. | A scene opens without a page. One edit regenerates both derivatives. Prove memory and geometric accuracy or revise the design. |
| 2   Model / 4–7 weeks | 3D rendering and interchange. Deliver portable GLB and the bounded artist kit with manifest and independent import tests. | Recipient can revise materials, recover scale and inspect missing content. No print layout required. |
| 3   Publication / 13–21 weeks | Layout, labels and prepress. Linked frames, visibility, editorial revision, tiled PNG, SVG, PDF and PDF/X-4. | Blind review and measured second proof pass. Independent writer checks and actual reference Macs pass. |
| 4   Drone products / 4–8 weeks | Geospatial and mesh import. Registered orthomosaic, grid, textured patch, seam review and reflight comparison. | Trusted reconstruction imports and reopens offline. Failed alignment cannot replace a reviewed product. |
| 5   Web / 7–12 weeks | Web engineer. Coordinate with [#89](https://github.com/johnymontana/better-cartography/issues/89). Terrain viewer, then bounded mesh mode, portable assets, security and mobile qualification. | Publishers can self-host and update a working example. Excluded data absent. Test both runtime profiles separately. |
| 6   Flight jobs / 6–12 weeks | Geospatial and desktop integration. Photo intake, local adapter, progress, diagnostics, staging and reversible results. | 480-photo trial on qualified hardware. Credible compute, licensing and support costs. |
| 7   Fabrication / 5–9 weeks | Geometry and fabrication specialist. Single-surface 3MF and STL, seams, raised routes and print tests. | Known slicers and physical samples validate scale, geometry and fit. |

***Revised scope.** Phases 1–3 total 23–38 person-weeks. All seven total 45–79. The old 19–31 estimate covered a narrower frame project. These ranges exclude discovery, external specialist wait time, manufacturing, major writer redesigns, a new solver, USDZ, streaming and hosted services. Re-estimate after Phase 1. Independent later phases can move with evidence.*

## 28  What a tester can do

Each line is a planning unit. Split by writer or operation as needed. Each implementation PR includes native controls, Rust behavior, bindings, typed capabilities, fixture, failure path and a recorded click path.

| ID · needs | A tester can … | Evidence at the boundary |
| --- | --- | --- |
| S1 · selection | Open Tetons and choose New 3D Scene. Save and reopen without adding a page. | Stable ID and layer references survive. Original plan export and source elevations remain unchanged. |
| S2 · S1 | Orbit, inspect a ground point, save two views and duplicate a scene. | Keyboard controls, deterministic reset and visible 1× reference. Independent IDs with shared source storage. |
| S3 · S2 | Build an internal GLB and a large-frame proof. Cancel either during preparation. | Bounded memory, no stale commit, correct scale, occlusion and placement. Record backend choice. |
| G1 · S3 | Export GLB and open it in Blender. Repeat with unshaded materials. | Measured round-trip and independent viewer. Geometry and colors survive the selected transfer policy. |
| P1 · S3 | Place a saved view, edit its camera locally and reset to the shared camera. | One Undo per gesture. Changing the page never changes an unrelated view. Test legacy files. |
| P2 · P1 | Require lake names, compare bearings, pin a label and change a masked route. | Depth split and cased route proof. Reconcile changed IDs. No silent retarget of labels. |
| P3 · P2 | Resolve blockers, inspect proof and export PNG, SVG, PDF and PDF/X-4. | One slice per writer. Include mixed pages, pressure tests, font review and staged recovery. |
| D1 · S3 | Add a surveyed site from exported files and compare a second flight date. | Reject a datum mismatch. Resolve a cutline, preserve reviewed labels and undo adoption. |
| W1 · S3, #89 scope | Package a terrain web viewer with two stops and an allowlist. | Serve over HTTP. Check keyboard lookup, ranges, metadata stripping and offline fallback text. |
| W2 · G1, D1, W1 | Package a local cliff mesh and switch saved viewpoints. | An overhang survives. Hidden points cannot appear through the cliff. Slow client can open a static alternative. |
| D2 · D1 | Add a flight folder, run the local worker and adopt selected products. | Separate import, solve and review slices. Cover low disk, partial alignment, cancel and source relink. |
| B1 · S3 | Set scale, add a trail, split the model and inspect 3MF or STL in a slicer. | Test one solid, then multipart. Verify volume, thickness and assembly with a printed coupon. |

*IDs are internal to this plan. G1 is the GLB handoff. Observe the [repo process](https://github.com/johnymontana/better-cartography/blob/c1c326a520aaf3775ee22701dd8d80a7c94882be/AGENTS.md). Every public increment must also pass the common release gates on page 31.*

## 29  Scene and print qualification

Treat accuracy, usability and print fitness as separate gates. The numeric targets below are proposed acceptance thresholds unless identified as existing obligations. Freeze them before gathering results.

| Test | Fixture and measurement | Pass condition |
| --- | --- | --- |
| Geometry | Flat plane, known ramp, twin peaks, coastline, void, mixed feet/metres, large coordinates, rotated and fractional page. Compare to an independent CPU reference. | Registration within 0.25 output pixel at controls. Zero invented void heights. Invalid units refused. Verify heading sign, depth order, picking and stable 90° behavior. |
| Cartographic fidelity | Tetons, route corridor and an independent low-relief region. Include a saddle, partial shoreline, masked feature and point behind a crest. | No false visible critical anchors. No seams, doubled labels, clipped halos or lines crossing intervening ground. Check generalization at final print size. |
| Revision benefit | Target 8–12 working authors for the later pilot. Alternate task order with matched guide and route briefs. Include the second proof, correction, waiting and preflight against each author’s normal workflow. | Seek ≥25% lower median paired revision time on each brief. Two independent reviewers grade hierarchy, legibility, accuracy and finish blind. No lower median grade in any category. |
| Interaction | Release build on M2 Air 16 GB and named 24 GB Mac with inference idle and active. Use local 1,024 × 1,536 Tetons, 1,920 × 1,080 viewport, four anchors, ten warm runs plus cold. | Proposed warm p95 first usable view ≤2 s. During 30 s orbit, p95 frame time ≤33 ms. Stop acknowledged ≤250 ms. Record time to full cleanup separately. |
| Print and scale | A1 at 300 ppi and 24 × 36 inches. Compare rendered strips with reference crops. Inspect PDF/X-4, tagged RGB, spot plates, text, overprint, bleed, effects and output intent. | Retain existing A1 <60 s qualification case. Propose the same target for the single-frame A1 test. Check independent PDF renders, callas preflight and a physical proof. |
| Failure and parity | Missing fonts, invalid profiles, GPU loss, low disk, memory pressure, stale selection, source swap, lock, interrupted migration and cancellation. | Preserve the previous file and manual work. No leaked allocations or late commit. Equal supported results across native, CLI and local agent. |

*Retain [#393](https://github.com/johnymontana/better-cartography/issues/393), [#69](https://github.com/johnymontana/better-cartography/issues/69) and [#478](https://github.com/johnymontana/better-cartography/issues/478) baselines, including 2D performance and the separate terrain kernel target. Freeze GPU, OS, display, power, source hashes, algorithm, quality, profile, memory limits and workload. Report p50/p95, cold times, RSS, GPU and disk peak, artifacts and failures. Report cohort limits.*

## 30  Prove each output independently

Build a permissioned corpus with hashes, release rights and independent references. The following are proposed checks and illustrative budgets, not measurements of Better Cartography.

| Case | Test and failure injection | Proposed release check |
| --- | --- | --- |
| One shared scene | Export a 1× model, a 2× page, a mobile web package and a physical relief. Change a shoreline. Change only the print camera next. | All dependent destinations show stale on the shoreline change. The second change affects only the print view. Rebuild preserves art and scale choices. |
| Model round-trip | Test a flat ramp, asymmetric cardinal markers and the sample range. Open in Blender and an independent glTF viewer. Try a missing texture and mirrored axes. | Zero validator errors. Known unmodified control vertices within 1 cm in local coordinates on a 40 km fixture. Report simplification separately. This checks transfer precision, not survey accuracy. |
| Drone flight | Test small known geometry, the permissioned 480-photo case and a broken variant with blurred images, disjoint groups and wrong altitude reference. Retest with the processor absent. | All inputs accounted for. Independently surveyed check errors pass the brief, or status remains unverified. No default filling of holes. Timings, peak RAM, disk and recovery measured on named hosts. |
| Terrain and mesh web | Test current pinned desktop Safari, Chromium and Firefox, iOS Safari and Android Chrome. Throttle to 10 Mbps, 100 ms RTT. Disable graphics and interrupt a tile request. | Initial terrain view target ≤5 s with ≤4 MB transferred before usability on the named phone. Deliver a fast poster while a mesh loads. Verify no unexpected requests, inaccessible required stops or leaked fields. |
| Physical output | Use the 240 × 160 mm example. Test negative elevations, small islands, inverted triangles, a split seam and a raised route. Read in two slicers. | Zero nonmanifold edges or self-intersections. File bounds within 0.1 mm of requested size. Check physical shrinkage and fit against predeclared process tolerance. |
| Privacy and recovery | Seed GPS, private names, cropped imagery, restricted polygons, path metadata and unauthorized fonts. Cancel during every writer and re-open offline. | No restricted content in the distributed artifacts, including archives and low-detail versions. Prior deliverable remains intact. No solver required to view adopted data. |

*Keep interpreter, processor, browser, slicer, model and test data versions in the evidence record. Capture actual devices, failure counts, pixel or mesh comparisons and reviewer decisions. A simulation cannot establish native or physical qualification.*

## 31  What earns a release

The founder owns scope and disposition. The engineering lead owns the measured envelope. A cartographer and an independent prepress reviewer own the printed proof. Record unresolved findings alongside successful results.

### Admission and safeguards

**Before feature work.** Record discovery results and effort against reliability, support, conversion and refund signals. Freeze the two primary briefs, rights, camera convention and minimum style set. Draft architecture decisions on the scene registry, projection, coordinate frames, disclosure and bounded writer contracts. Confirm the owner has selected this work separately from [#88](https://github.com/johnymontana/better-cartography/issues/88).

**Before private rollout.** Keep creation behind a development flag. Distribute only to opted-in testers with compatible builds and copied fixtures. Exercise backup, offline reopen, editable handoff and a real revision. Do not persist experimental schemas into the only copy of a customer file.

**Before general availability.** Reuse [migration](https://github.com/johnymontana/better-cartography/issues/396), [security](https://github.com/johnymontana/better-cartography/issues/403), [local-agent](https://github.com/johnymontana/better-cartography/issues/404) and [clean-Mac](https://github.com/johnymontana/better-cartography/issues/405) evidence. Extend the ≥100-task suite and retain ≥95% supported correctness. Report unsupported refusals separately. Include keyboard, VoiceOver, reduced motion and compact layouts. Verify read and export after entitlement expiry. Require exact signed artifact and owner signoff.

### Failure policy

Pause rollout for corruption, wrong geographic placement, silent critical occlusion, invalid production PDF, data disclosure or sustained memory failures. Preserve opening and export in a compatible build when safe. Disable new creation separately. Keep backups and a forward repair path. Older readers must refuse unknown documents without discarding scenes. Rehearse support and stop-sale procedures under [#397](https://github.com/johnymontana/better-cartography/issues/397), [#398](https://github.com/johnymontana/better-cartography/issues/398) and [#81](https://github.com/johnymontana/better-cartography/issues/81).

### Decisions to keep separate

| Evidence observed | Next product decision |
| --- | --- |
| Only inspection helps | Keep the winning bounded inspection control under #88. Defer the saved frame. |
| Editors finish in Blender | Prioritize the GLB and artist kit. Defer elements of the print workflow that lack repeat demand. |
| The page wins on revision | Select the qualified frame in both tiers. Consider template, atlas and batch support later through Studio. |
| No repeat job or weak output | Defer. Revisit on multiple independent paid revision requests, new hardware evidence or resolution of the named delivery defect. |

*Evidence boundary   /   This plan draws on project contracts, primary documentation and a standalone USGS study. No drone flight, web deployment, fabrication trial or native implementation was performed. Effort and demand remain unvalidated.*
