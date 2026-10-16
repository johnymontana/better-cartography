# Native concept v0.2 — Better Cartography

**Status: current design basis** (owner direction, 2026-10-16). This runnable **SwiftUI** concept
supersedes the v0.1 HTML fixtures as the visual and interaction reference for the shell, the
assistant surfaces, the catalog, geoprocessing and vector editing. The v0.1 specifications keep
their requirement IDs (SH, COLLAB, CAT, GEO, VEC) as behavioural contracts; this concept shows
how they look and feel on the Mac. See [the consolidated baseline](../../docs/design/baseline.md) and
[the adoption plan](../../docs/design/reviews/698-native-adoption-plan.md).

It is a standalone package, separate from the app build, with scripted, fictional data. It has
no engine, no model, no network and no file I/O. It is not production code: implementation
happens in `app/` on the existing engine, command and Undo contracts.

## Design boards

Annotated boards in `boards/`; each callout cites the requirement or issue it illustrates.

| Board | Shows |
|---|---|
| [01 Shell and proposal](boards/01-shell-and-proposal.jpg) | Window anatomy, workspace switcher, activity, composer, proposal card, inspector |
| [02 Dark appearance](boards/02-shell-dark.jpg) | Materials and semantic colors; map colors unchanged |
| [03 Assistant preparing](boards/03-assistant-preparing.jpg) | Streaming plan, Stop everywhere, toolbar progress |
| [04 Catalog](boards/04-catalog.jpg) | Natural-language search, explained results, coverage preview, acquisition plan |
| [05 Acquisition job](boards/05-catalog-fetch.jpg) | Network job stages, cancel, plan visibility |
| [06 Imported layers](boards/06-imported-layers.jpg) | Overture layers, symbols, provenance |
| [07 Vector editing](boards/07-vector-editing.jpg) | Anchor types, handles, path bar, numeric editing, source overlay |
| [08 Geometry proposal](boards/08-geometry-proposal.jpg) | Ghost path, geometry diff, deviation from source |
| [09 Geoprocessing](boards/09-geoprocessing.jpg) | Goal → recipe → run → review |
| [10 Derived layer](boards/10-derived-layer.jpg) | Classified route, legend, lineage, reopen recipe |
| [11 Compact 800](boards/11-compact-800.jpg) | Minimum 800×500 outer frame; both panels collapsed, proposal anchored above composer |
| [12 Compact 900](boards/12-compact-900.jpg) | Sidebar docked; inspector opened as an overlay |
| [13 Threshold 1100](boards/13-compact-1100.jpg) | Both panels docked; pending-edit resize exercise |
| [14 Catalog: elevation](boards/14-catalog-elevation.jpg) | Surface vs bare earth, vertical datum, native vs delivered resolution, pinned release |
| [15 Catalog: connect](boards/15-catalog-connect.jpg) | "Requires API key" state, Keychain connection, what the plan shows |
| [16 Source refresh](boards/16-source-refresh.jpg) | Release-to-release preview, schema changes, your edits, one Undo step |
| [17 Catalog: Project Folder](boards/17-catalog-project-folder.jpg) | Local files in the catalog; nothing sent over the network |

Boards 11–13 are reserved for the compact window states (#764).

`screenshots/` holds the raw window captures (light, plus three dark). To regenerate both after
changing the concept, run `tools/capture.sh` while the Mac is idle. It launches each `--demo`
state, captures the window and re-renders the boards from `tools/boards.json`.

## Run

```sh
design/native-v0.2/run.sh                     # build (release) and open as an .app
.build/release/CartographyConcept --demo X    # X: thinking | question | proposal | before | stale | history
                                              #    nodes | bend | catalog | fetch | imported
                                              #    processing | terrain | viewshed | facilities | derived
                                              #    elevation | connect | refresh | local
                                              # add --dark for dark appearance
.build/release/CartographyConcept --demo compact-800 --size 800x500
.build/release/CartographyConcept --demo compact-900 --size 900x500
.build/release/CartographyConcept --demo compact-1100 --size 1100x500
.build/release/CartographyConcept --demo compact-edit --size 800x500
swift test --package-path design/native-v0.2  # parser, threshold and retained-draft checks
```

`--size WxH` sets the **outer native window frame** in logical points, including the toolbar.
Positive finite sizes clamp to the 800×500 minimum; malformed sizes fail with exit 64.
Explicit `--size` overrides a compact demo's default size; other demos retain the existing
1440×900 content default. Below 1100 pt the inspector opens as a trailing overlay; below
900 pt Layers opens as a leading overlay. Equality keeps the requested panel docked.
`compact-edit` holds simulated unfinished inspector text. Resizing preserves its exact text
and keeps the inspector docked; the unedited sidebar yields first. Commit Draft and Discard
Draft are explicit simulation controls, and Escape never invokes them.

Run `tools/capture.sh --compact-only` to regenerate boards 11–13 without rewriting the
other boards. The capture script checks at least 120 seconds of HID idle time before each
launch/capture and stops if user input resumes; it owns only the exact launched PID.
Captures show the scripted concept, not production app or model qualification. The real-app
measurements and provisional-versus-measured thresholds are recorded under D3 in the
[adoption plan](../../docs/design/reviews/698-native-adoption-plan.md). #764 does not gate #726.

Requires macOS 26+ (Liquid Glass APIs) and Xcode 26+.

## Direction

**A design tool, not a web map.** The map is a print page on a pasteboard, like Pages,
Pixelmator or Illustrator. It uses system chrome only: a source-list sidebar with
SF Symbols, a unified toolbar with a segmented tool picker, a native trailing
`.inspector` with grouped forms, menu commands and standard shortcuts. Glass is reserved
for things that float over the canvas.

**AI woven into the workspace, not a chat panel.**

| Moment | Native expression |
|---|---|
| Ask | Floating glass composer (⌘K) over the canvas. Your selection is attached as a removable chip. Suggestion chips appear on focus. |
| Prepare | Plan steps stream in a glass card; the toolbar shows `Preparing · n of m` with Stop (⌘.) even when the card is out of view. The map is untouched. |
| Ask permission | Protected (locked) layers make the assistant ask a single focused question, with Allow Once or Keep Protected. |
| Review | The proposal previews **live on the map** with a soft glow on affected artwork and sparkles on affected sidebar rows. A change table lists before → after, with a Before/After toggle (⌘'). |
| Decide | Apply (⌘↩) commits all changes as **one undo step** labelled in Edit ▸ Undo; Discard is an explicit button. Escape only hides the card; the proposal or question stays pending and the toolbar pill shows it again (D2). |
| Conflict | If you edit after preparation, the proposal is marked out of date, your edit wins and Apply becomes Re-prepare. |
| Trust | History interleaves your edits and assistant steps; the sidebar footer states the model runs on-device. |

### Data catalog (CAT-01…CAT-06)

The sidebar switches between **Layers** and **Catalog** (⇧⌘D, or *Add Data* in the toolbar) without
losing the map selection. The catalog is a native browser, not a web page:

- **Ask in plain language.** “huts, viewpoints and water sources along the route” is interpreted
  on-device into editable chips (data, categories, area, release). Searching reads cached descriptors only;
  nothing goes to the network until you add data.
- **Results explain themselves.** Each result shows provider, geometry, licence status, an estimate for your
  area and why it matches. Unknown metadata is labelled unknown. Overture Land Cover's licence is
  deliberately missing from the cached descriptor, so *Add to Map* stays unavailable until it is confirmed.
- **Detail:** a coverage preview over your terrain with the requested area outlined (map extent, a 500 m
  corridor around the route, or a snapshot of the current view), plus schema, sample rows, attribution with
  *Copy Attribution*, and the exact `s3://overturemaps-us-west-2/release/…` location.
- **The inspector becomes the acquisition plan.** It shows destination, what is sent (HTTPS byte ranges;
  the files requested can reveal the area), credentials (none), estimates and usage terms.
- **Fetch is a network job, separate from the assistant.** It goes through stages: resolve release → read
  GeoParquet footers → download row groups (KB progress) → verify schema/CRS/counts → clip and write a
  working copy → add layer. Cancel reports exactly what was discarded. Completion adds one undoable
  *Add Points of Interest* step. Undo removes the layer and says the download stays in the project.
- **Imported layers keep provenance.** The layer appears in Layers with a download badge, and its pinned
  source (release, requested vs delivered area, licence, attribution) appears in Sources and the inspector.

**Catalog decisions recorded 2026-10-16 (M4 review):**
- M4's core providers are Overture (Places, Buildings, Transportation), Natural Earth, Copernicus GLO-30 and AWS Terrain Tiles.
- Sample rows ship inside the cached descriptors, so nothing is fetched before Add.
- Project Folder is local file import in the catalog, with no network.
- Credentialed sources show "Requires API key" and use Connect… with a Keychain profile.
- Refresh is previewed before anything is replaced.

Three Overture themes are fetchable in the concept: **Places** (11 categorised POIs drawn as badge,
glyph or dot symbols), **Buildings** (footprints) and **Transportation** (cased roads, dashed tracks).
Base, Divisions, Addresses, Copernicus DEM and Natural Earth are browse-only.

### Geoprocessing (GEO-01…GEO-05)

The third sidebar tab (⇧⌘G) works like the catalog: the sidebar lists recipes, the main area becomes
the processing workspace and the inspector holds the recipe's parameters and run environment.

- **Goal → recipe.** Describe the analysis (“How steep is each km of the High Route?”). The assistant
  drafts an ordered recipe of native step cards, revealed step by step. Clicking a card explains it.
  Every parameter is editable in the inspector. Requests like this typed in the map composer open here.
- **Inline decisions instead of guesses.** Route recipes ask whether to analyse the surveyed **source
  line** or the **edited artwork**, showing the measured deviation. Terrain asks about void fill: local
  interpolation or Copernicus GLO-30, which needs a download and is not run here. A missing input
  (Overture Places) blocks the run and links to the catalog.
- **Explicit CRS and units.** Each recipe has a *Processing CRS* step (UTM 32N, metres) with its reasoning.
  Buffers state relationship (covers, boundary included), dissolve (none) and that zero counts are kept.
- **Run locally.** Steps tick off in place; the toolbar shows `Recipe · n of m` with Stop. Stopping adds
  nothing and says so. Changing a parameter after a run marks results out of date.
- **Results are computed, not scripted.** Recipes run on the concept's terrain grid (31 m cells): slope, zonal
  statistics in 30 m corridors, line-of-sight viewshed, buffer counts and elevation profiles. Results include
  stat tiles, a map preview, Swift Charts (profile, bars with threshold rules), a table with *Copy as CSV*,
  and an assistant summary marked as written from the computed table.
- **Staged, then added.** *Add to Map* adds the derived layer as one undoable step and stores its recipe. On the
  map, the layer's inspector shows the full lineage, and *Open Recipe* returns to it with the same parameters.

Recipes: **Build Terrain Surface** (fill → CRS → multidirectional relief → contours, with a live preview
while adjusting), **Slope Classes**, **Viewshed**, **Steepness by Section** (zonal statistics), **Facilities
near Route** (buffer and count, needs Overture Places) and **Route Elevation Profile** (chart only).
Watershed, point density and cost distance are listed as not in this concept.

### Vector editing (VEC-01…VEC-06)

Select the High Route and press the **Edit Anchors** tool (or Path ▸ Edit Anchors, ⌥⌘A):

- Anchor shapes encode type: **corner** = square, **smooth** = circle, **symmetric** = diamond. Selecting an
  anchor shows its Bézier handles.
- **Drag** anchors and handles. Smooth anchors keep handles collinear; symmetric anchors also keep equal
  lengths. Each drag commits once on release (*Undo Move Anchor*).
- **Snap to source:** while dragging, anchors snap to the surveyed `trails.gpkg` vertices (magenta), with a
  live “source vertex” indicator. *Show source geometry* overlays the source line so artwork and data
  stay visibly distinct.
- **Floating path bar:** convert anchor type, add anchor (click the path), delete anchor, reverse direction,
  snap toggle, source toggle, and **Assist ✦** for scripted geometry proposals.
- **Numeric inspector:** easting and northing in metres (editable), handle length and bearing, distance to
  source, Snap to Source and Delete Anchor. Path length, anchor count and **max deviation from source**
  update live.
- **Appearance stack:** ordered stroke and casing with total-width semantics.
- **Geometry proposals** preview as a dashed ghost of the current path under the proposed one. The diff
  lists anchor type changes, moved anchors, whether endpoints stay fixed and the change in deviation
  from source: *Ease the bend at the pass*, *Generalize for 1:50 000*, *Fit route to source*.

Product invariants kept from the v0.2 baseline: local-only inference (DB-01/DB-08), persistent
activity and Stop (DB-04), bounded proposals vs direct edits (DB-05), newer manual edits win
(DB-07), Undo language (DB-12), Escape hides or dismisses the transient and never stops the agent, discards a proposal or denies a permission (D2).

## Click path — catalog and vector

1. Click **Find huts & springs** in the composer suggestions; the catalog opens with the query interpreted.
2. Change **Area** to Route Corridor and watch the preview; open Overture ▸ Base ▸ Land Cover to see an unresolved licence.
3. Back on Places, click **Add to Map** (⌘↩). Try **Cancel** once, then add again and let it finish.
4. On the map, select **Points of Interest** and switch Symbols between Badge, Glyph and Dot. ⌘Z removes the import.
5. Add Buildings and Transportation the same way.
6. Select the High Route, choose the **Edit Anchors** tool, click the anchor at Corvid Hut and drag its handles.
   Convert it Corner → Smooth → Symmetric from the path bar.
7. Turn on **Show source geometry**, then drag an interior anchor near the magenta line to see it snap.
8. Use **Assist ✦ ▸ Fit Route to Source** and compare Before/After; the deviation row shows the effect.

## Click path — geoprocessing

1. Choose the **Geoprocessing** tab and click the suggestion “How steep is each km of the High Route?”.
2. Click step cards to read what each does; switch **Source line / Edited artwork** and see the recipe change.
3. **Run**, try **Stop** once, then run again. Read the tiles, charts and table; change *Steep from* in the
   inspector and see the results go out of date.
4. **Add to Map**. The route is drawn by steepness class with a legend; the inspector shows its lineage. ⌘Z removes it.
5. Pick **Build Terrain Surface** and move *Exaggeration* and *Azimuth* to see the live relief preview.
6. Pick **Facilities near Route** without Overture Places in the map: the run is blocked and *Find in Catalog* opens the catalog.

## Click path — assistant

1. Launch. The High Route is selected; the composer has focus with suggestion chips.
2. Click **Make it pop**. Watch the card steps and the toolbar progress; try **Stop** once.
3. Ask again. When the proposal appears, toggle **Before/After**, then **Apply** (⌘↩).
4. Edit ▸ Undo shows `Undo Assistant: Bring the High Route forward`. Undo restores the original.
5. Ask "make the route quieter", then drag the Width slider before applying: the proposal goes out of date.
6. Select **Peak Labels** and choose **Legible labels**: the assistant asks permission first.
7. Click map artwork (route, lake, peaks, title block) to select; use the sidebar eye/lock and context menu.
8. Inspector ▸ History shows person and assistant entries.

## Not covered by this concept

Map rendering is a SwiftUI `Canvas` stand-in for the engine display list; terrain and features are
procedural and fictional. The planner is keyword-scripted. Tools other than selection are visual
only. Compact-width behaviour, VoiceOver and keyboard focus order still need native review.
At narrow widths with the inspector open, the assistant card overlaps the page.

Overture release IDs, feature counts, sizes and category names are illustrative; no network request
is made. Arrow-key nudging, marquee selection, split/join and text editing are not in the concept.


