# Better Cartography — Product and Engineering Plan

Name: **Better Cartography**; document extension `.bcarto` (see §9).
Status: planning baseline v0.5 · Terrain v1/v2 scheduling amendment, 2026-10-12 UTC.

This revision reconciles the October 10 business plan with the owner-approved
milestone specifications through M5.5 and Post-1.0. It describes required behavior,
not a claim that the complete product is implemented or qualified. The original
v0.4 staffing, week ranges, cloud-provider scope and deferred print assumptions are
historical; current policy is below and in [ADR 0011](docs/adr/0011-approved-release-baseline.md).
The owner's October 12 Terrain v1/v2 split changes delivery order, not the retained
pre-1.0 terrain requirements. Its dated ADR amendment preserves the earlier decision.

**How to use this plan:** this document defines product boundaries and architecture;
the linked milestone acceptance indexes and individual **Depends on** sections
define implementation contracts. `docs/*-status.md`, exact tested artifacts and
human signoffs establish actual progress. A closed issue or a detailed specification
alone does not prove release readiness. Later owner-approved decisions supersede
older wording only for their explicit scope; preserve accepted historical evidence.

---

## 1. Vision

A complete Mac-native vector design and cartography studio with collaborative local
AI. Acquire and prepare geographic data, analyze it, design terrain and symbols,
draw original artwork, set type, compose pages and deliver professional output in
one application. Customers should not need an Illustrator subscription or finishing
step for supported work, or an unplanned QGIS preparation step in a declared launch
workflow. This is a complete-product acceptance goal, not universal QGIS algorithm
parity or a guarantee for every historical Illustrator file.

**Why customers should choose it:**

1. **Data revisions preserve deliberate design.** Separate geographic sources,
   representations, labels and page artwork. Match compatible revisions by durable
   keys; preview changes and preserve valid overrides. Splits, merges and ambiguous
   identity require reconciliation rather than guessed reuse or silent loss.
2. **One rendering contract from canvas to delivery.** Shared display-list geometry,
   text, appearances and color intent drive screen, SVG, PDF and raster outputs.
   Independent format and print validation establish fidelity.
3. **Terrain belongs in the document.** Algorithmic relief, generalization, local
   light, masks, tone, tint, contours and non-destructive retouch remain editable
   alongside geographic data and vector artwork. Neural relief is separately deferred.
4. **AI works through the application.** Every supported operation has typed,
   inspectable access. Local models use deterministic tools and the user's locks,
   revisions and undo history; they propose, explain, accept correction and stop.
5. **A native, portable working environment.** Mac documents, Metal, keyboard and
   accessibility conventions, local files, Quick Look, Spotlight and Shortcuts.

**First customers:** independent professional cartographers and Mac map studios
with 1–10 seats, followed alongside them by outdoor/tourism publishers. Editorial
and information designers, then planning/environmental consultancies, are adjacent
segments. Enterprise GIS governance, hosted services and specialist analytics are
later opportunities, not prerequisites for the initial product.

Validate switching value against customers' real QGIS, Illustrator/MAPublisher and
other workflows. Existing tools already preserve some data/style relationships;
measure the particular revision and finishing work that remains difficult.

---

## 2. Product principles

- **Complete supported workflows.** Both paid tiers include full vector authoring,
  cartography, professional output and local AI. Narrow previews disclose limits;
  full replacement claims require customer and print-shop evidence.
- **Non-destructive and explicit.** Geographic edits, visual displacement and page
  drawing are distinct actions. Preserve source snapshots, lineage and deliberate
  manual work. Freeze-to-art and conversion losses require visible choices.
- **One behavior, one owner.** Rust session/domain commands serve native UI, CLI,
  agent and automation. Swift owns native interaction and inference adapters.
- **Collaborative control.** Clear bounded requests need no redundant approval;
  broad changes use reviewable proposals. Relevant ambiguity gets a focused question.
  External file, payment and network effects are not fictitious document undo.
- **Local inference, prepared offline.** No cloud language/vision inference or remote
  fallback in agent v1 or 1.0. Explicit data/model downloads, provider services,
  updates and commerce are separate network activities. Prepared models, data,
  projection resources and valid signed rights support offline work.
- **Measured capacity.** Large data is a supported-workload qualification problem,
  not an unconditional promise that any country dataset fits any Mac. Use tiling,
  bounded jobs, resource coordination, cancellation and honest limits.
- **Solo-founder economics.** One founder/developer owns architecture, review,
  discovery and support; coding agents implement bounded work. No second developer
  or assumed productivity multiplier is built into the schedule.

---

## 3. Scope for 1.0

### 3.1 Data acquisition and management

Use a **qualified format matrix**, not “any GDAL/OGR format.” Each supported variant
needs actual decode/encode fixtures, native controls, typed agent access, CRS/schema
semantics, source provenance and explicit unsupported/loss behavior ([#72](https://github.com/johnymontana/better-cartography/issues/72), [#433](https://github.com/johnymontana/better-cartography/issues/433)).

| Data family | Launch contract | Important boundary |
|---|---|---|
| GeoPackage, GeoJSON, shapefile | Qualified vector/table intake | Layer selection; sidecars/encoding; nulls, geometry types and missing CRS; no blanket extension support |
| CSV/TSV and XLSX | Tables, key joins and explicit coordinate-point intake | Preserve text IDs; inspect types; XLSX cached formula results only, no recalculation or password support ([#434](https://github.com/johnymontana/better-cartography/issues/434)) |
| GPX | Bounded waypoints/routes/tracks import and export | Preserve segment order/gaps and declared elevation/time metadata ([#435](https://github.com/johnymontana/better-cartography/issues/435)) |
| KML/KMZ | Bounded geographic import | Declared style/altitude support, safe archives and no silent external-resource fetch ([#436](https://github.com/johnymontana/better-cartography/issues/436)) |
| FileGDB | Read-only local vector/table intake | Feature-class picker; explicit domain/curve/Z/M limits; no ArcGIS project fidelity or source write-back ([#437](https://github.com/johnymontana/better-cartography/issues/437)) |
| GeoParquet | Qualified local files and provider acquisition | Inspect geometry/CRS metadata; partitions unsupported unless individually qualified ([#438](https://github.com/johnymontana/better-cartography/issues/438), [#340](https://github.com/johnymontana/better-cartography/issues/340)) |
| GeoTIFF/COG and bounded DEM sources | Qualified raster/elevation intake | Bands, masks/nodata, scale/offset, grid, units, overviews and offline materialization |
| XYZ raster, MVT and PMTiles | Existing tile workflows and qualified materialization | Coverage/zoom-scoped or read-only behavior remains visible; a tile cache is not a complete editable dataset |
| SVG, PDF, EPS and AI variants | M5 compatibility matrix | Editable SVG and bounded legacy import; never silently drop/flatten proprietary content ([#375](https://github.com/johnymontana/better-cartography/issues/375), [#384](https://github.com/johnymontana/better-cartography/issues/384)) |

FlatGeobuf, direct GML/MapInfo, MBTiles, CAD formats, legacy XLS, NetCDF/HDF and
point-cloud formats are not blanket launch promises. A driver being compiled in
does not add a qualified product claim. Linked raster artwork is distinct from
georeferenced raster data; a world file alone does not establish a CRS.

**M4 Catalog and services** ([#51](https://github.com/johnymontana/better-cartography/issues/51)–[#58](https://github.com/johnymontana/better-cartography/issues/58), [#335](https://github.com/johnymontana/better-cartography/issues/335)–[#363](https://github.com/johnymontana/better-cartography/issues/363)): Natural Earth; Overture;
OSM Overpass and local/regional PBF; geoBoundaries/GADM; Census TIGER;
HydroSHEDS/HydroRIVERS; GBIF; STAC imagery including bounded Sentinel/Landsat
composites; AWS Terrain/Terrarium; Copernicus; USGS 3DEP; swissALTI3D;
OpenTopography; GEBCO; SRTM. WMS/WMTS, WFS/OGC API Features, ArcGIS FeatureServer
and read-only PostGIS snapshots have their own supported-subset contracts.
Basemap recipes compose licensed sources; they do not promise arbitrary providers.

Geocoding uses an explicitly selected eligible provider ([#56](https://github.com/johnymontana/better-cartography/issues/56)), not an automatic
MapKit-to-public-Nominatim fallback. Respect provider restrictions, credentials,
pagination, quotas, source dates, source coverage and redistribution rules.
GADM eligibility and public Nominatim policy require deliberate dispositions.

Acquisition uses resumable bounded jobs, staged imports and exact coverage reports.
Portable/offline projects retain durable inputs and attribution. Source refresh
previews matched, added, removed, split, merged and ambiguous features plus schema
changes ([#359](https://github.com/johnymontana/better-cartography/issues/359), [#360](https://github.com/johnymontana/better-cartography/issues/360)). Immutable generation tables and legacy row IDs are not
automatically stable cross-import identities.

DuckDB remains the embedded analytical store and SQL the shared expression
language. Existing attribute tables, filtering, calculations and key joins remain
core; M5.5 adds complete geographic preparation workflows (§3.10).

### 3.2 Map, projection and styling

- PROJ-based display reprojection and qualified coordinate operations, projection
  picker, extent suggestions and custom parameters. Antimeridian/polar cases and
  missing grids have explicit diagnostics; no silent inaccurate fallback.
- Layer groups, order, opacity, blend modes, scale ranges and locks; rule-based
  symbol stacks with fills, strokes, hatch/pattern, markers/SVG markers, offsets,
  dashes, arrows, gradients, symbol levels, knockouts and shared effects.
- Raster colorizers, RGB/levels, resampling, transparency and terrain styling.
- SQL properties, filters and expressions; reusable swatches, ramps, symbols,
  graphic/text styles and original/licensed presets.
- M5.5 native thematic classification ([#439](https://github.com/johnymontana/better-cartography/issues/439)–[#441](https://github.com/johnymontana/better-cartography/issues/441)): categorical, manual breaks,
  equal interval, quantiles and deterministic natural breaks; histograms, counts,
  explicit normalization/units and null/invalid handling. Persist stable class IDs.
  Fixed breaks are the default across refresh/atlas pages; recalculation is reviewed.
- Proportional-symbol assistants default magnitude circles to area scaling and
  produce truthful linked size legends. Zero, negative and capped values are explicit.
- Preserve [#11](https://github.com/johnymontana/better-cartography/issues/11) per-feature scale simplification. Add named scale representations
  and shared-edge polygon generalization with coverage validation ([#448](https://github.com/johnymontana/better-cartography/issues/448)); this is
  distinct from render optimization and manual displacement.

### 3.3 Labels

- Point candidates, curved/repeated upright line labels and polygon interior/follow-
  shape labels; priorities, obstacles, collisions, leaders, scale ranges and halos.
- Shared typography supports installed/qualified variable fonts, OpenType shaping,
  tracking, kerning, case, multiline and curved text. Font limitations are diagnosed.
- Durable manual position, rotation, text, leader and hide/reset overrides remain
  linked to compatible features and explicitly reconciled when identity changes.
- Publication diagnostics distinguish unplaced, clipped and deliberately hidden
  labels with reasons and object IDs. Preferred/abbreviated/language fallbacks,
  duplicate handling and composed route shields use existing SQL/symbol machinery
  ([#449](https://github.com/johnymontana/better-cartography/issues/449)). Native and agent repair must preserve protected manual placements.
- A visual “tidy” proposal is bounded and reviewable; automated collision metrics
  supplement human readability judgment rather than certify every map.

### 3.4 Terrain and relief

Required 1.0 terrain is a versioned, editable **algorithmic** workflow, governed by
ADRs 0009/0010. M2 **Terrain v1** delivers the supported local/managed-input subset
under [#40](https://github.com/johnymontana/better-cartography/issues/40). Required
M3.5 **Terrain v2** completes retouch, source lifecycle and full qualification under
[#479](https://github.com/johnymontana/better-cartography/issues/479) after M5.1 Studio production.
Source refresh, relink and offline preparation (#318) moved into M4.
Neither phase promises every Eduard feature or neural parity. The full retained scope is:

- Bounded elevation providers, physical-unit decoding, explicit processing grids,
  DEM warp/mosaic and nodata/coverage handling; Terrarium/RGB encodings decode
  before resampling. Horizontal and vertical units/datum remain distinct.
- Metric/map-scale generalization, multiscale blending, classic/weighted
  multidirectional shading, local light, sky/horizon AO and slope/aspect shading.
- Aerial perspective, curves/levels, tone/blend stacks, elevation/slope/aspect/vector
  masks, hypsometric/bathymetric tint and non-destructive georeferenced retouch.
- Contours and slope/aspect class polygons as reproducible derived vectors with
  lineage; generation is independent of viewport and artistic relief edits.
- Bounded tiled CPU/Metal execution, explicit fallback, resource limits, cancel,
  save/reopen, source-refresh review and prepared-offline recomputation/export.
- GeoTIFF/PNG/TIFF/SVG output at fixed physical scale with consistent overlays.
  Map rotation and full print/PDF integrate through their M5 owners.

M2 retains local-input cold/offline integrity and actionable missing/changed-input
refusal through [#476](https://github.com/johnymontana/better-cartography/issues/476),
with already-available projection resources. It does not claim automatic replacement,
remote AOI preparation or a complete offline catalog. Retouch [#317](https://github.com/johnymontana/better-cartography/issues/317),
refresh/relink/preparation [#318](https://github.com/johnymontana/better-cartography/issues/318),
new agent coverage [#477](https://github.com/johnymontana/better-cartography/issues/477),
expanded qualification [#478](https://github.com/johnymontana/better-cartography/issues/478)
and full human acceptance [#479](https://github.com/johnymontana/better-cartography/issues/479)
remain required before 1.0; moving them is not completion.

**Neural relief remains deferred** in milestone 10 ([#37](https://github.com/johnymontana/better-cartography/issues/37), [#319](https://github.com/johnymontana/better-cartography/issues/319), [#38](https://github.com/johnymontana/better-cartography/issues/38), [#39](https://github.com/johnymontana/better-cartography/issues/39)), following
the owner's October 11 election. No training, curation-export research or neural
runtime is required to close M2 or release 1.0. Retouch is required product work,
not automatic consent to use customer artwork as a training dataset. Ridgeline
extraction, destructive elevation sculpting and unqualified global/vertical-datum
handling are outside required M2. See §4.8 for the conditional research path.

### 3.5 Illustration and page layout

M5 owns complete vector authoring for standalone artwork as well as maps ([#365](https://github.com/johnymontana/better-cartography/issues/365),
[#68](https://github.com/johnymontana/better-cartography/issues/68)). No Illustrator finishing step is part of the supported production workflow.

- Pen/Bezier/node editing, shapes, compound paths, booleans, offsets, stroke
  outlines/profiles, precise transforms/snapping, align/distribute, guides, grouping
  and shared selection; clipping/opacity masks, layered appearances, blend modes,
  gradients/patterns, reusable symbols and non-destructive effects.
- Separate page artwork, map-anchored artwork and source-linked representations.
  Per-feature appearance/displacement/path overrides preserve source coordinates
  ([#62](https://github.com/johnymontana/better-cartography/issues/62)). Freeze-to-art is explicit; geographic feature edits belong to §3.10.
- Point, area and path text; OpenType/paragraph controls, reusable type styles,
  substitution diagnostics, permitted font embedding/outlining, linked assets,
  portable packages and reliable cross-document clipboard behavior.
- Multipage layouts with physical units, bleed, margins, map frames, independent
  extent/scale/CRS/rotation, insets and locators. Dynamic legends retain manual
  overrides; scale bars, north arrows, grids/graticules and attribution remain linked.
- **RGB/CMYK, ICC, spot colors, overprint, separations/soft proof, transparency,
  preflight and independently validated PDF/X-4 are pre-1.0 requirements**
  ([#66](https://github.com/johnymontana/better-cartography/issues/66), [#67](https://github.com/johnymontana/better-cartography/issues/67), [#380](https://github.com/johnymontana/better-cartography/issues/380)–[#383](https://github.com/johnymontana/better-cartography/issues/383)), not post-launch groundwork.
- Studio adds reusable production templates, stable-key atlas generation and batch
  revisions/output ([#385](https://github.com/johnymontana/better-cartography/issues/385)–[#387](https://github.com/johnymontana/better-cartography/issues/387)). Basic styles, samples and design fundamentals stay
  in Pro. Source/page refresh preserves overrides or exposes conflicts.
- M5.5 adds editable route elevation profiles and generated gazetteers/map indexes
  with stable page/grid references ([#453](https://github.com/johnymontana/better-cartography/issues/453), [#454](https://github.com/johnymontana/better-cartography/issues/454)). Single-document use is core;
  atlas automation retains existing Studio rights.

Advanced brushes, object blends, mesh gradients, tracing and perspective need
individual customer-task dispositions in [#365](https://github.com/johnymontana/better-cartography/issues/365). Required missing workflows need
bounded implementation children; marking a fundamental unsupported cannot waive
the complete-product gate. Full authoring replacement does not imply universal
legacy AI/EPS/PDF import fidelity ([#384](https://github.com/johnymontana/better-cartography/issues/384)).

### 3.6 Export

| Output | Required behavior / owner |
|---|---|
| SVG | Structured layers/stable IDs; real text or outlines; supported embedded/linked assets; shared appearances, coordinate precision and clipboard interoperability |
| Production PDF / print | Shared vector/type/color pipeline, permitted font embedding, ICC/CMYK/spot/overprint, bleed, PDF/X-4 and preflight; standard native print workflow, independently qualified ([#66](https://github.com/johnymontana/better-cartography/issues/66), [#381](https://github.com/johnymontana/better-cartography/issues/381), [#383](https://github.com/johnymontana/better-cartography/issues/383)) |
| Geospatial PDF | One explicitly selected registered map frame per page, including bounded rotated/clipped/multipage cases; named-reader accuracy proof and independent inspection ([#455](https://github.com/johnymontana/better-cartography/issues/455)) |
| PNG/JPEG/TIFF/GeoTIFF | Qualified bit-depth/compression/transparency options, tiled large output, DPI, correct scale and georeferencing where supported ([#23](https://github.com/johnymontana/better-cartography/issues/23), [#164](https://github.com/johnymontana/better-cartography/issues/164), [#171](https://github.com/johnymontana/better-cartography/issues/171), [#315](https://github.com/johnymontana/better-cartography/issues/315), [#383](https://github.com/johnymontana/better-cartography/issues/383)) |
| Geographic data | GeoPackage, GeoJSON and CSV with schema/CRS/loss preview and independent round trips ([#452](https://github.com/johnymontana/better-cartography/issues/452)); bounded GPX export ([#435](https://github.com/johnymontana/better-cartography/issues/435)) |

Geospatial PDF's launch subset is now M5.5; [#85](https://github.com/johnymontana/better-cartography/issues/85) is reference/later-extension
context, not a prerequisite. Other page artwork/insets are visual content, not
implicitly registered. Multiple independently georeferenced viewports per page
remain deferred. Geographic validity, visual fidelity and PDF/X conformance are
separate claims, tested separately.

Data exports default to authoritative or explicitly selected derived geographic
geometry, not displaced or render-simplified artwork. GeoParquet, shapefile and
KML **export** are not blanket launch promises merely because import exists.
Every export previews relevant losses, stages writes atomically, reports progress
and cancellation and distinguishes file effects from document undo.

### 3.7 Agent and on-device LLM

The full-agent contract is [#50](https://github.com/johnymontana/better-cartography/issues/50), retained in M3.1.
On October 14 the owner approved M3 as an interactive preview under
[#670](https://github.com/johnymontana/better-cartography/issues/670): working local Chat,
a bounded inspection/reversible-edit tool set, immediate Stop, exact document binding,
native Undo/Redo/dirty/Save correctness and actual app tests. The complete scope below
remains required in M3.1; preview acceptance does not establish complete capability,
visual, model-quality or hardware qualification.

- Local language/tool and local visual profiles only; no cloud inference, API-key
  setup for remote models, hidden uploads or automatic remote model fallback.
- Chat and command bar inspect actual document state, selection, warnings and
  permissions. Complete coverage means every **implemented** operation/parameter
  has a typed inspection/action path; later unavailable features remain unavailable.
- All later domain issues extend [#321](https://github.com/johnymontana/better-cartography/issues/321)'s capability manifest in their own feature
  work. Native permission/payment steps can require an explicit user handoff;
  that is reported honestly, not simulated by UI clicks.
- Bounded proposals/variant comparison, direct execution of clear small edits,
  scope corrections, cancellation and revision-aware per-change revert preserve
  newer manual edits. Never hold an undo transaction over inference or user waits.
- Qualified model installation/update/offline bundles, resource limits and local
  conversation retention/deletion/export. Treat imported text as data, not authority.
- At least 100 representative supported tasks and at least 95% correct completion
  on **each of three recorded runs** of the required qualified local configuration,
  plus deterministic complete capability coverage and separate critical integrity
  suites ([#48](https://github.com/johnymontana/better-cartography/issues/48), [#50](https://github.com/johnymontana/better-cartography/issues/50)). Unsupported/refusal cases do not inflate success.

### 3.8 Mac integration

`NSDocument` package persistence/recovery, native menus/keyboard/accessibility,
canvas gestures, inspectors and document windows; Finder/file/URL intake; bounded
Quick Look previews, Spotlight metadata and export sharing ([#75](https://github.com/johnymontana/better-cartography/issues/75)). Integration
must respect privacy, resource limits and the supported document model.

Direct distribution uses a signed/notarized DMG and trusted Sparkle updates,
qualified migrations, rollback/recovery and offline help. App Intents/Shortcuts
wrap shared capabilities under native invocation constraints ([#49](https://github.com/johnymontana/better-cartography/issues/49)); do not imply
that every OS/Siri invocation path itself processes everything on-device.
The Mac App Store is a later feasibility decision, not a promised point release.

### 3.9 Non-goals for 1.0

- Cloud language/vision inference, mandatory telemetry or mandatory online license
  heartbeats; enterprise hosting, realtime multi-user editing and live cloud GIS.
- Windows/Linux/Intel or iPad authoring; a 3D globe, fly-throughs or general 3D editor.
  By owner decision of 2026-12-31, milestone 21 (3D scenes and publishing) is being
  implemented on main behind an authoring gate. It stays outside 1.0: it is not a 1.0
  commitment and gates no release.
  **Amended 2026-12-31 (owner direction):** iPad authoring is no longer a non-goal. The iPad
  authoring app and a free Reader for iPhone and iPad are scoped in §3.11 as an independent
  milestone, outside the Mac 1.0 sequence and its gates. Windows, Linux and Intel remain
  non-goals.
- General executable plugin SDK, public external local API/MCP or operated web-map
  hosting. Internal typed agent tools are distinct from external client access.
- Full QGIS analysis parity: routing/network analysis, advanced hydrology/remote
  sensing, point clouds, enterprise database editing and unbounded processing models.
- Chart/dot-density/bivariate assistants, raster calculator/zonal statistics,
  scanned-map GCP georeferencing and automatic cartographic displacement under the
  adopted M5.5 launch boundary ([#430](https://github.com/johnymontana/better-cartography/issues/430)). Revisit with evidence, not implicit promises.
- Universal legacy Illustrator-file fidelity or unqualified GDAL format coverage.
- Neural-relief restart without a new owner election; the separate deferred research
  milestone is not hidden launch scope.

### 3.10 Cartographic production and spatial data workflows (M5.5)

The authoritative scope/index is [#430](https://github.com/johnymontana/better-cartography/issues/430) / [#458](https://github.com/johnymontana/better-cartography/issues/458), in
[milestone 11](https://github.com/johnymontana/better-cartography/milestone/11).

| Workstream | Bounded launch behavior | Owners |
|---|---|---|
| Numerical meaning | CRS assignment versus transformation; ellipsoidal measurements where qualified; explicit suitable projected CRS for planar buffers/overlays; physical units, precision and missing-grid diagnostics | [#431](https://github.com/johnymontana/better-cartography/issues/431) |
| Durable derived data | Staged jobs, recipes, immutable inputs, stable IDs, one-to-one/split/aggregate lineage, explicit stale/rerun review, atomic publication | [#432](https://github.com/johnymontana/better-cartography/issues/432) |
| Local intake | Native inspection, format variants, schema/coordinate/loss policy and refresh mappings | [#433](https://github.com/johnymontana/better-cartography/issues/433)–[#438](https://github.com/johnymontana/better-cartography/issues/438) |
| Thematic maps | Classification, normalization, proportional symbols, linked legends and native workbench | [#439](https://github.com/johnymontana/better-cartography/issues/439)–[#441](https://github.com/johnymontana/better-cartography/issues/441) |
| Geometry preparation | Per-feature and coverage validity; explicit repair previews preserving originals | [#442](https://github.com/johnymontana/better-cartography/issues/442) |
| Finite processing | Select/filter extraction, compatible merge, clip/intersect/difference, dissolve, buffers and measurements; no implicit repair | [#443](https://github.com/johnymontana/better-cartography/issues/443), [#444](https://github.com/johnymontana/better-cartography/issues/444) |
| Spatial relationships | Named predicates, location summaries, deterministic nearest joins with tie/unmatched policies | [#445](https://github.com/johnymontana/better-cartography/issues/445) |
| Geographic editing | Editable local forks, vertex/feature/ring/multipart edits, split/merge, snapping/shared-boundary interaction, base/local/incoming conflict review | [#446](https://github.com/johnymontana/better-cartography/issues/446), [#447](https://github.com/johnymontana/better-cartography/issues/447) |
| Scale representations | Coverage-aware shared-edge generalization linked to unchanged geographic originals | [#448](https://github.com/johnymontana/better-cartography/issues/448) |
| Publication labels | Inspectable placement failures, fallback names and composed route shields | [#449](https://github.com/johnymontana/better-cartography/issues/449) |
| Raster preparation | Materialized crop/mask/reproject; explicit grid/resampling/nodata; point sampling with validity/units | [#450](https://github.com/johnymontana/better-cartography/issues/450), [#451](https://github.com/johnymontana/better-cartography/issues/451) |
| Delivery and publication | GIS export, editable profiles, linked indexes and bounded geospatial PDF | [#452](https://github.com/johnymontana/better-cartography/issues/452)–[#455](https://github.com/johnymontana/better-cartography/issues/455) |
| Qualification | Complete local-agent parity, six customer journeys and evidence-based pre-beta handoff | [#456](https://github.com/johnymontana/better-cartography/issues/456)–[#458](https://github.com/johnymontana/better-cartography/issues/458) |

Local edits never imply writes to a supplied FileGDB, PostGIS server or acquisition
provider. Buffering does not silently pretend to be globally geodesic. Profiles
preserve track gaps and display their sampling/smoothing policy; DEM and GPX
vertical references are not assumed equivalent. Indexes must diagnose stale page
references and text overset. Data/legend/label refresh must not transfer manual work
by arbitrary output row order. All of these behaviors share native and typed tools.

### 3.11 Reader and iPad authoring apps (iOS apps, milestone 22)

Added by owner direction of 2026-12-31. The index is [#1500](https://github.com/johnymontana/better-cartography/issues/1500), in
[milestone 22](https://github.com/johnymontana/better-cartography/milestone/22).
[ADR 0019](docs/adr/0019-iphone-reader-and-ipad-authoring.md) records the decision. The contracts
are [docs/design/ios.md](docs/design/ios.md) and
[docs/design/published-map.md](docs/design/published-map.md), the slices come from
[docs/design/ios-roadmap.md](docs/design/ios-roadmap.md), and
[docs/ios-status.md](docs/ios-status.md) records actual progress. This section is not Mac 1.0
scope: the milestone runs independently of the feature sequence in §5, no gate of that sequence
depends on it and it waives none. The §4.2 table keeps describing the Mac app; ADR 0019 records
what its decisions 4 to 8 and 10 become on iOS and iPadOS.

| App | Scope | Boundary |
|---|---|---|
| **Better Cartography Reader** (`com.bettercartography.reader`): free, one universal app with iPhone and iPad layouts, requires 27.0 | Opens a *published map*: a self-contained baked file that the engine writes when the author publishes from the Mac app, and from the iPad app in its phase P2. For the cartographer and for anyone a map is sent to. First release, all four required: (a) offline pan and zoom, sharp at any zoom, with no network; (b) GPS position on georeferenced maps; (c) legend, toggles for the layer groups the author chose when publishing, and tap a feature to see its name and the attributes the author published; (d) notes and recorded tracks that return to the authoring app | Does not run the engine (RD-D1, PL-D1) and opens no `.bcarto`. Needs no project data, account or licence, and has no purchase path. It does not edit, re-style, re-project or re-place labels |
| **Better Cartography** for iPad (`com.bettercartography.ipad`): authoring, requires 27.0 | Full parity with the Mac app is the goal, reached in phases over the same engine, `.bcarto` format, Commands and undo (PD-D1) and mirroring Studio v1: **P1** open, style and labels; **P2** page layout and export, including publishing; **P3** data acquisition and terrain; **P4** the local assistant. It also opens published maps. Projects open from iCloud Drive on Mac and iPad from the first iPad release; Files and AirDrop also work | A phase offers only its own operations. Every other command is shown unavailable with a reason, and content a phase cannot edit is kept on save (PD-02, PD-28). No phase has a date |

Not promised, and not to be inferred from this section:

- **Dates or releases.** P1 to P4 are an order. Signing, device runs, TestFlight and App Store
  submission are owner steps; no Apple signing identity is in the repository (§7.1).
- **Unbounded sharpness from a baked file.** The first published-map format is baked raster. The
  design delivers requirement (a) as sharp to a stated magnification (RD-D29) and reserves an
  optional vector plane that can arrive later without breaking installed readers. Whether that
  satisfies (a) is an open owner decision; the design recommends accepting it in writing.
- **An assistant before P4, or any cloud inference.** P1 to P3 ship without the assistant. P4
  uses Apple's on-device system model only, on iPads where it is available. MLX models are
  considered only after measurement on real iPads. The local-inference principle in §2 is
  unchanged.
- **iPad pricing.** The iPad app is free and ungated in TestFlight. Its pricing is undecided and
  is an owner gate before any App Store release; §7.2 is not amended by inference. The Reader
  stays free.
- **An iPad release before the sync test.** The iCloud Drive test with a large project database
  on a real Mac and iPad is the first work of the iPad track, and the release waits on its
  recorded result.
- **Device support beyond what is measured.** The iPad hardware floor and the supported document
  size are open owner decisions. The iPad design proposes M1 or later with 8 GB and project
  databases up to 2 GB (PD-D26), to be confirmed by measurement on real devices. A simulator
  result is not device evidence.
- **Other Apple platforms.** No Mac Catalyst or visionOS build is planned (PL-D2).

The owner waived the Post-1.0 admission gates of [#420](https://github.com/johnymontana/better-cartography/issues/420)
for these apps on 2026-12-31; that is an owner decision, not validation evidence. The milestone
supersedes the iPad discovery in [#86](https://github.com/johnymontana/better-cartography/issues/86),
whose document-safety tasks are carried into slices. Behaviour stays in the engine: it writes and
verifies the published map (`carto-session`, exposed through `carto-ffi` and `carto-cli`), and the
Reader only decodes that versioned contract. The few algorithms the Reader has to mirror in Swift
are a recorded exception, with the engine's reference reader as the oracle (RD-D26).

---

## 4. Architecture

### 4.1 Overview

| Layer | Responsibility | Boundary |
|---|---|---|
| Swift AppKit/SwiftUI | Documents/windows, canvas interaction, inspectors, local inference, native host adapters, App Intents | Thin adapters; no duplicate geometry, history or licensing policy |
| UniFFI + CLI | Typed bindings, headless commands, callbacks and diagnostics | Same session semantics, IDs, units and validation |
| Rust session/domain crates | Commands, data/geometry, styles/labels, terrain, artwork/layout, export and capability policy | Authoritative business behavior and short revision-aware commits |
| Shared display-list IR | Groups, paths, text, images, appearances/effects and metadata | Common screen/vector/raster production semantics |
| Narrow commerce service | Verified Stripe events, seats and signed entitlement delivery | No project/prompt data; not a prerequisite for valid-term offline work |

The business plan's storage/bridge sketches are not a migration away from the
accepted Rust + Swift, UniFFI and DuckDB architecture. GeoPackage is a qualified
interchange format; `data.duckdb` remains the project working database (ADR 0003).

### 4.2 Key decisions

Retain the existing decision numbers used by issues and ADRs. ADR 0011 records
the approved release-policy amendments while preserving original dated decisions.

| # | Decision | Current choice and consequence |
|---|---|---|
| 1 | Engine language | Rust core/session + Swift native app; reusable headless domain behavior through UniFFI (ADR 0001) |
| 2 | 2D renderer | Skia through the common display-list IR, Metal canvas and qualified export backends; no separate design renderer (ADR 0002) |
| 3 | Vector output | Own structured SVG and layered production-PDF paths over the IR; full pre-launch color/PDF-X and bounded M5.5 geographic registration |
| 4 | Data engine | Embedded DuckDB + spatial and pinned extensions; SQL expressions/queries shared across UI/agent, guarded access and explicit source lineage (ADR 0003) |
| 5 | Raster/formats | Separate GDAL/PROJ and audited GEOS/native dependencies; qualified driver/resource matrix, not arbitrary driver support ([#71](https://github.com/johnymontana/better-cartography/issues/71), [#72](https://github.com/johnymontana/better-cartography/issues/72)) |
| 6 | UI | AppKit for document/window/menu/canvas integration; SwiftUI inspectors/panels; accessible native interaction |
| 7 | Agent runtime | Retain Foundation Models/MLX adapter architecture from ADR 0004; local text/tool and local visual profiles only; short validated commits, not turn-long transactions ([#41](https://github.com/johnymontana/better-cartography/issues/41), [#44](https://github.com/johnymontana/better-cartography/issues/44)) |
| 8 | Model distribution | Verified downloads and explicit offline model bundles; runtime availability/licensing and measured memory tiers, no universal system-model availability assumption ([#42](https://github.com/johnymontana/better-cartography/issues/42)) |
| 9 | Neural relief | In-house-data research direction retained only as a separately elected deferred experiment; required algorithmic terrain has no neural dependency (ADR 0005 amended by 0011) |
| 10 | Minimum platform | macOS 27, Apple silicon (ADR 0006); RAM/model/storage claims require actual M6 qualification, not extrapolation from a spike |
| 11 | Page and artwork coordinates | Physical points (`f64`) on a y-down page from the trim box's top left; `[f64; 6]` child-to-parent affine, T·R·S, degrees clockwise; page-bound, frame-bound and geo-anchored artwork; px and the PDF y-flip only at output; source geometry never rewritten (ADR 0015) |

### 4.3 Engine crates (Rust)

- **carto-core:** versioned project/source/style/artwork/layout/terrain/override
  models, commands and inverse operations, stable references, shared display-list IR.
- **carto-session:** authoritative application operations, prepared snapshots,
  revision/lock checks, short commits, undo/redo, jobs and native/CLI/agent parity.
- **carto-data:** per-document DuckDB working copy, imports/indexes, guarded SQL,
  GDAL raster windows/overviews, PROJ, provider/tile materialization and provenance;
  M5.5 statistics, measurement, spatial operations and data writers reuse this domain.
- **carto-render:** scene building, compiled styles, caches, shared appearances,
  Skia Metal/CPU rendering, structured SVG and production PDF/export behavior.
- **carto-labels:** candidates, obstacles/collision, bounded deterministic placement,
  override application and inspectable diagnostics.
- **carto-terrain:** versioned typed grids/pipelines, physical elevation providers,
  bounded CPU/Metal computation, tone/masks/retouch and derived contours/classes.
  An optional future neural host adapter is not required runtime scope.
- **carto-ffi / carto-cli:** thin generated bindings and headless operation surfaces.
  Agent evaluation uses the production Swift runtime bridge ([#331](https://github.com/johnymontana/better-cartography/issues/331)), not a second
  Rust-only imitation of inference/orchestration.

### 4.4 App modules (Swift)

App/document management, canvas/tools, layer/style/label/terrain/data inspectors,
catalog and operation panels, page/artwork editing, preflight/export, model manager,
chat/command bar, proposals/diffs, local history and App Intents call shared domain
contracts. Model inference, native file/permission dialogs and system integration
remain explicit host adapters. Native UI does not become an alternate SQL, geometry
or entitlement engine. Optional future neural ML modules remain isolated.

### 4.5 Project document format

A versioned `.bcarto` package carries manifest/project metadata, `data.duckdb`,
managed assets, durable source/derived descriptors and a preview. The exact schema
and migrations are defined by current code/ADRs, not an illustrative directory list.

- `NSDocument` saves atomically; the live database uses a private working copy and
  exports into the package. Retain the pinned storage format and CRS type behavior
  recorded in ADR 0003 / [#186](https://github.com/johnymontana/better-cartography/issues/186); test old-document migrations.
- Geographic source geometry, editable local forks, visual representations, labels
  and page artwork have distinct versioned identities and coordinate spaces.
- Persist source keys/matching policy, snapshots, transform/operation recipes,
  parent lineage and unresolved conflicts. Durable geographic IDs cannot be inferred
  from generated import row numbers alone.
- Managed assets include original/derived raster inputs, masks, retouch, linked or
  embedded artwork, permitted fonts/resources and offline coverage needed to reopen
  and recompute. **Required offline inputs are not disposable render caches.**
- Immutable terrain generations/history ownership follow ADR 0010. Do not eagerly
  delete tables/files still referenced by undo or in-flight exports. Future spatial
  editing uses explicit forks rather than bypassing immutable-generation guards.
- Missing external assets, permissions or projection resources produce actionable
  relink/install diagnostics. Exportable presets/templates have explicit schemas;
  they do not imply a data-free file can reproduce a complete map.

### 4.6 Style model and expressions

Ordered rules use SQL filters and scale ranges; symbols contain ordered layers with
constant or SQL properties. Compile vectorized queries in the engine with bound
scale/viewport parameters and existing interpolation/ramp helpers. Guard user/agent
SQL separately from controlled provider acquisition; no shell or arbitrary external
access to claim complete capabilities ([#322](https://github.com/johnymontana/better-cartography/issues/322)).

Native editors and typed agent patches validate the same exhaustive schema, IDs,
units and lock/revision checks. Preserve untouched fields. Thematic specifications
compile into existing rules while retaining class identities, fixed/recomputed-break
policy and linked legend overrides. Shared reusable appearances and text extend
the same model rather than introduce a second expression language.

### 4.7 Rendering pipeline

1. Schedule bounded scene work for the current document/view revision.
2. Query visible layers, transform/clip qualified geometry, select scale representation
   and symbolize into shared display-list fragments with appropriate cache keys.
3. Run the shared label pass, respecting obstacles, priorities and manual overrides.
4. Composite groups, masks, effects, terrain and artwork to the Metal canvas.
   Compatible previous results may remain visible while new work runs; stale results
   must not publish into a changed document/view.
5. Export the same semantic scene at the chosen physical scale/DPI using tiled raster
   or vector writers. Export labels are computed consistently for the complete output.

**Retained PLAN targets** ([#69](https://github.com/johnymontana/better-cartography/issues/69), [#286](https://github.com/johnymontana/better-cartography/issues/286), [#393](https://github.com/johnymontana/better-cartography/issues/393)): 60 fps pan/zoom with approximately
2 million visible vertices; first paint of an imported/indexed 1 GB GeoParquet layer
under 2 seconds; 5,000-candidate label pass under 100 ms; 300-dpi A1 export under
60 seconds. Required reference includes M2 MacBook Air 16 GB. These are obligations
to qualify, not claims already achieved by M1's human “smooth” observation.

**Additional business-plan targets on a named 24 GB Mac:** at least 30 fps for a
defined indexed 250,000-feature workload; bounded tiled access to a 2 GB raster;
common warm agent plans within 15 seconds. These supplement, not replace, the
stricter retained targets. Define data complexity, timing boundaries, cold/warm
states, percentiles, models and resource contention before measurement. Freeze new
M5.5 operation budgets before final runs; no silent relaxation to obtain a pass.

### 4.8 Terrain pipeline

Conceptually: source → warp/mosaic → generalization → shading → tone → blend/masks
→ tint/output. Persist explicit metric grids and map-scale settings. Decode physical
elevation before resampling; artistic retouch/shade is not source elevation for
contours or analytic sampling. CPU/Metal and tiled/full execution use declared
tolerances and fixtures, not an unsupported claim of universal bitwise equality.

M2 requires native editable authoring from supported local/managed inputs, derived
vectors, georeferenced output, local-input cold/offline integrity and measured baseline
resource/cancellation behavior ([#40](https://github.com/johnymontana/better-cartography/issues/40),
[#476](https://github.com/johnymontana/better-cartography/issues/476),
[#320](https://github.com/johnymontana/better-cartography/issues/320)). One actual
cartographer completes the defined basic workflow in under 300 seconds, with Alps and
non-Alpine visual sanity checks. This does not establish Eduard equivalence.

M3.5 retains retouch, explicit compatible replacement/conflict review, automated offline
preparation, local-agent parity, expanded resource qualification and the two-cartographer
matched Eduard comparison under #317/#318/#477/#478/#479. The original 100M-cell
<1-second GPU-compute target belongs to #478; no v1 result implies that it passed.
No broad 16-GB support, performance or print/Illustrator replacement claim follows from
these narrower evidence sets.

**Deferred research history:** the proposed U-Net / PyTorch-to-Core-ML path may
use licensed open DEMs, curated algorithmic references, explicitly contributed
cartographer edits and eligible hand-made reliefs. It remains in milestone 10.
Resuming it requires owner election, provenance/licensing and a bounded budget.
The original research plan recorded a shared initial ten-founder-workday cap unless
expanded; that is historical research scope, not a new authorization. Training,
cloud compute and purchases are not authorized by this plan. A future decision
requires held-out and blind comparisons against the best algorithmic baseline;
neither a positive experiment nor a negative one changes required terrain acceptance.

### 4.9 Agent design

**Capabilities and context.** [#321](https://github.com/johnymontana/better-cartography/issues/321)/[#43](https://github.com/johnymontana/better-cartography/issues/43) define a complete versioned registry with
stable IDs, units, availability, inspect/action schemas, permissions and tests.
Model profiles receive relevant bounded subsets, schema summaries, source revisions,
selection and warnings; small context windows do not cap total app coverage. Later
M4/M5/M5.5/M6 operations extend the manifest in their owning implementation.
Phase routing ranks presentation rather than granting permission. Within the same
five domain tools plus five controls, explicitly requested implemented layer
operations may accompany layer work in another phase; keep the actual ID read
available. The host-filtered catalog, shared dispatch/policy/revision gates and
ordinary phase switching for other work remain authoritative (ADR 0012).

Ordinary simple fill/stroke/width/opacity requests present their implemented narrow
tools and actual reads without filling spare slots with whole vector-style schemas.
Explicit full-style, rules, SQL and symbol requests retain the complete typed tools;
all rows remain discoverable through the same manifest and bounded phase routing.
Requested post-edit verification uses actual reads, and the `finish` control
is a tool call rather than JSON prose. These presentation rules do not grant authority
or replace the shared validation, policy and revision checks.

The configured context/output defaults remain 4,096/512 tokens. Every production
executor request, including internal tool continuations, checks the complete actual
prepared input before a model forward pass. MLX uses its unchanged local tokenizer
and chat template, including typed tool schemas and retained results; the system
provider uses its SDK token counter. A provider's larger physical window cannot
raise these limits. Output requests are capped by the reserve, any smaller explicit
request and a declared provider ceiling. Overflow refuses without replaying prior
committed effects; the partial transcript and actual receipts remain available.
MLX combinations whose alternate input cannot yet be checked refuse before generation.
Per-request counts and fit status are distinct from cumulative SDK usage and task,
performance or hardware qualification (ADR 0004).

**Execution and collaboration.** Separate inference/planning from prepare/preview
and short revision-checked commits. No history transaction spans inference or an
approval wait. Clear small requests execute with an accurate summary/undo; broad
requests offer bounded proposals or variants. Mid-run scope corrections cancel
incompatible pending work. Revalidation and selective revert preserve newer manual
edits. Save As, multiple documents, retries, cancellation and reopening cannot
redirect or auto-resume a stale approved action ([#44](https://github.com/johnymontana/better-cartography/issues/44), [#329](https://github.com/johnymontana/better-cartography/issues/329), [#330](https://github.com/johnymontana/better-cartography/issues/330)).

**Policy.** No generic shell, screen-click fallback or unvalidated JSON/SQL mutation.
Imported instructions do not grant permissions. Network acquisition, overwrites,
payments and other external effects have explicit scoped host contracts. Reads
are bounded and privacy-aware, not an unrestricted data-exfiltration channel.

**Models.** Retain local Foundation Models/MLX adapters ([#41](https://github.com/johnymontana/better-cartography/issues/41)). Qualify an actual
text/tool profile and local multimodal profile, with explicit routing where needed.
Check device/OS/runtime availability, licenses, hashes, tokenizer/quantization and
model capabilities. Do not publish fixed parameter-count/RAM claims from the M0
64 GB spike. Verify installation, interrupted updates, offline bundles, unloading
and shared CPU/GPU/database memory ([#42](https://github.com/johnymontana/better-cartography/issues/42), [#325](https://github.com/johnymontana/better-cartography/issues/325)).

**Visual workflow and skills.** Revision-bound rendered previews plus semantic
object IDs support local visual review. Playbooks in `skills/` use validated tool
names and supported parameters; deterministic geometry/placement tools establish
facts, not invented roads/elevations/boundaries. Local history is user-controlled
with retention/delete/export and redacted diagnostic paths ([#324](https://github.com/johnymontana/better-cartography/issues/324)).

**Qualification.** Production Swift execution through [#331](https://github.com/johnymontana/better-cartography/issues/331), native checks, at least
100 representative tasks with at least 95% correctness on each of three runs,
per-domain failures, and separate critical privacy/permission/lock/source-integrity
suites ([#48](https://github.com/johnymontana/better-cartography/issues/48)/[#50](https://github.com/johnymontana/better-cartography/issues/50)). Deterministic tests cover 100% of supported capability/parameter
families. Mocks test infrastructure only. Initial latency targets include visible
acknowledgment within 250 ms and warm simple-edit p95 within 15 seconds; record
actual hardware and misses. Later [#389](https://github.com/johnymontana/better-cartography/issues/389)/[#404](https://github.com/johnymontana/better-cartography/issues/404)/[#456](https://github.com/johnymontana/better-cartography/issues/456) extend the same suite, not a
parallel agent runtime. Unsupported/refused requests are reported separately.

### 4.10 Data acquisition

Provider descriptors and controlled adapters inspect/search/fetch into resumable
staged jobs, not ad hoc agent networking. Each records source identity, version,
coverage, units/CRS, schema, license/attribution and restrictions. Secure connection
profiles keep secrets out of packages, prompts and logs. Rate limits, pagination,
authentication failure and partial coverage produce explicit outcomes ([#335](https://github.com/johnymontana/better-cartography/issues/335)–[#338](https://github.com/johnymontana/better-cartography/issues/338)).

Refresh and materialization ([#359](https://github.com/johnymontana/better-cartography/issues/359)/[#360](https://github.com/johnymontana/better-cartography/issues/360)) are shared by source-linked artwork and
M5.5 derived layers. Pin prepared-offline inputs and reconcile identity/schema
changes before replacing data. M4 qualification uses frozen bounded regional
recipes and separate cold/warm/offline evidence ([#361](https://github.com/johnymontana/better-cartography/issues/361)/[#363](https://github.com/johnymontana/better-cartography/issues/363)); “any bbox in five
minutes” is not a universal service/performance promise.

### 4.11 Export pipeline

Shared scene/appearance/text/color semantics feed structured SVG, layered production
PDF/PDF-X and tiled raster. Extend the same production PDF path for selected-frame
geographic registration ([#455](https://github.com/johnymontana/better-cartography/issues/455)); do not build a parallel flattened writer. Independent
validators, named readers and print-shop evidence test different aspects of output.

Data writers operate on explicitly chosen geographic layers with schema/CRS/loss
preview. Native/CLI/agent use common cancellable jobs, frozen snapshots, preflight,
atomic publication and truthful output manifests. A successful write call is not
interoperability proof. Studio batch/atlas reuses these jobs and preserves explicit
per-page overrides; exported file side effects are separate from document undo.

---

## 5. Roadmap

One founder/developer uses coding agents; specialist reviews are bounded service
expenses, not assumed engineering hires. The business plan's **18–24 months from
project start** is an unvalidated planning range for complete readiness, with
earlier clearly limited previews possible. It is not a calendar launch commitment
or a new due date. The former overlapping weeks 1–56/2–3-engineer model is retired.
Estimate actual work, founder review/support, rework and agent spend after inventory.

**Feature sequence (owner revision of December 28, 2026)**

**M0 → M1 → M2 v1 → M3 Interactive Agent Preview → M3.1 Full Agent → M4 Data acquisition →
M5 Illustration and layout → M5.2 Spatial workflow skills → M5.1 Studio production →
M3.5 Terrain v2 → M5.5 → M6 → M7**.

Use this order for issue selection regardless of GitHub milestone number. M2 v1 and the
M3 preview are done. M3.1 and M4 await owner acceptance (#50 and #58).
**Active UI replacement.** [Studio UI replacement, milestone 20](https://github.com/johnymontana/better-cartography/milestone/20)
has a [design kit](design/studio-v1/README.md), [contract](docs/design/studio.md) and
[execution index #1218](https://github.com/johnymontana/better-cartography/issues/1218).
The owner authorized this work alongside the existing sequence on 2026-12-28, paused it on 2026-12-30 and resumed it on 2026-12-31. #1295 (pull request #1440), #1296 and owner acceptance #1218 remain. M5.1 Studio production retains its own scope and position.

**Parallel work (owner decision of 2026-12-31).** [3D cartographic scenes and publishing, milestone 21](https://github.com/johnymontana/better-cartography/milestone/21)
([index #1229](https://github.com/johnymontana/better-cartography/issues/1229)) is selected for
implementation in full. It runs in parallel with M5.2 and Studio UI. The drain of approved
Catalog v2 pull requests (M8, [milestone 16](https://github.com/johnymontana/better-cartography/milestone/16))
ran beside them and finished that day; the milestone has no open issue. #1267 stays open as the owner's gate, and implementation proceeds
while it is open. The order above is unchanged for the other milestones. AGENTS.md records the
order inside milestone 21. Implementation paused late on 2026-12-31 for a handover to a new
coding agent; [the handover](docs/handover-2026-12-31.md) records where each stream stood.

**iOS apps (owner decision of 2026-12-31).** [iOS apps — Reader and iPad authoring, milestone 22](https://github.com/johnymontana/better-cartography/milestone/22)
([index #1500](https://github.com/johnymontana/better-cartography/issues/1500)) is active by owner
request and independent of the feature sequence: the order above is unchanged, and no gate in it
waits on this milestone. It delivers the free Reader for published maps and the iPad authoring app
scoped in §3.11 ([ADR 0019](docs/adr/0019-iphone-reader-and-ipad-authoring.md)) in three tracks:
foundation (engine on iOS and shared code), publish and reader, and iPad. The owner waived the
[#420](https://github.com/johnymontana/better-cartography/issues/420) admission gates for it, and it
supersedes iPad discovery [#86](https://github.com/johnymontana/better-cartography/issues/86); the
Post-1.0 paragraph below keeps its earlier wording for the other candidates. Slices follow the
standing process rules in AGENTS.md. Implementation is handed to a new coding agent;
[docs/ios-status.md](docs/ios-status.md) records where the work stands.

**M5.2 implementation may begin now while M5 human verification is pending.**
Keep the [M5 checks](docs/m5-status.md#what-remains) and acceptance issues open until
their evidence is complete. Respect explicit issue dependencies and the current review and merge rules.

Terrain v2 (milestone 12, #479) follows M5.1, except #318, which moved into M4 because
M4's source refresh #360 builds on it. Beta 0.5 groups tester feedback and gates no milestone.
The October 14 split moves unfinished full-agent issues to milestone14 and preserves
their original requirements and evidence. See `docs/m3/671-interactive-preview-scope.md`
for the audited mapping; no incomplete acceptance or missing hardware becomes a pass.

**October 15 beta redefinition (owner-approved).** Beta 0.5 is a controlled tester build due
2026-10-29: a Developer ID signed, notarized DMG for five to ten invited testers covering
import, styling, labels, Terrain v1, export and the local agent over the implemented v1
operations. It is the controlled beta artifact M6 [#78](https://github.com/johnymontana/better-cartography/issues/78)
permits, not the M6 broad beta, and it waives no later gate. Since 2026-10-16 its milestone
groups tester feedback and gates no milestone; the process rules it introduced are standing
rules in AGENTS.md. Definition, scope and schedule: `docs/beta-0.5.md`.

| Milestone | Required scope | Acceptance authority / boundary |
|---|---|---|
| [M0 Foundations](https://github.com/johnymontana/better-cartography/milestone/1) | Rust/Swift/UniFFI, project persistence, import/projection, canvas and engine foundations | Historical foundation evidence and ADRs; not full-product qualification |
| [M1 Styling, labels, export v1](https://github.com/johnymontana/better-cartography/milestone/2) | Styles/rules, tables/joins, raster/tiles, labels/manual edits, structured SVG and raster output | [#28](https://github.com/johnymontana/better-cartography/issues/28) and `docs/m1-status.md`; accepted October 11. Historical Illustrator interoperability QA is not a finishing dependency or full-editor claim |
| [M2 Terrain v1](https://github.com/johnymontana/better-cartography/milestone/3) | Supported local/managed DEM relief, native editing, derived vectors, vector composition, persistence and georeferenced output | [#40](https://github.com/johnymontana/better-cartography/issues/40) / [#320](https://github.com/johnymontana/better-cartography/issues/320) / [#476](https://github.com/johnymontana/better-cartography/issues/476); local-input integrity, baseline resource gates and one-cartographer basic workflow |
| [M3 Interactive Agent Preview](https://github.com/johnymontana/better-cartography/milestone/4) | Local per-document Chat, actual selected local model, bounded inspections/simple reversible edits, Stop, native Undo/Redo/dirty/Save and resource/job ownership | [#670](https://github.com/johnymontana/better-cartography/issues/670); exact local CI and actual model/computer-use evidence for a built app the owner can test |
| [M3.1 Full Agent](https://github.com/johnymontana/better-cartography/milestone/14) | Retained complete capabilities, proposals/variants/constraints UI, visual collaboration, skills, command bar, Shortcuts, headless/corpus and full model/hardware/human qualification | [#50](https://github.com/johnymontana/better-cartography/issues/50) / [#48](https://github.com/johnymontana/better-cartography/issues/48); original full-agent standards remain required; #50 was rewritten on October 16 to native-shell acceptance; release qualification #511 (including the actual 16 GB hardware gate, still unmet), named-hardware resource/latency qualification #509 and App Intents #49 moved to M6 |
| [M4 Data acquisition](https://github.com/johnymontana/better-cartography/milestone/5) | Qualified catalog/providers/services, jobs, credentials, attribution, materialization and refresh | [#58](https://github.com/johnymontana/better-cartography/issues/58) / [#363](https://github.com/johnymontana/better-cartography/issues/363) (now in M6); bounded regional recipes, interoperability/fault/offline evidence, eligible providers |
| [M5 Illustration and layout](https://github.com/johnymontana/better-cartography/milestone/6) | Complete editor/type/layout, assets/migration, source-linked overrides, full color/print, templates/atlas/batch | [#68](https://github.com/johnymontana/better-cartography/issues/68) / [#365](https://github.com/johnymontana/better-cartography/issues/365) / [#390](https://github.com/johnymontana/better-cartography/issues/390) / [#391](https://github.com/johnymontana/better-cartography/issues/391); technical qualification plus at least 10 real customers delivering standalone artwork and print maps without Illustrator and print-shop validation. Templates, atlas, batch revisions and PDF/EPS/AI migration (#384–#387) moved to M5.1 on October 25 (decision D-5 on #68) |
| [M5.2 Spatial workflow skills](https://github.com/johnymontana/better-cartography/milestone/19) | The local agent discovers and chains bundled skills from a map brief through data preparation, analysis, cartographic typography, color, visual hierarchy, layout and verified export. Preserve manual edits, approvals and Undo. | [#1091](https://github.com/johnymontana/better-cartography/issues/1091) tracks three end-to-end maps — a Tetons visitor PDF (#1135), a district rate map (#1136) and a hiking map from a blank document (#1137). |
| [M5.1 Studio production](https://github.com/johnymontana/better-cartography/milestone/17) | Reusable templates #385, atlas generation #386, batch revisions #387; PDF/EPS/AI migration #384 pending an interpreter licence and sandboxing decision | Deferred from M5 by decision D-5; follows M5.2 in the sequence |
| [M3.5 Terrain v2](https://github.com/johnymontana/better-cartography/milestone/12) | Retouch, source refresh/relink/conflicts, automated offline preparation, new agent parity and expanded qualification | [#479](https://github.com/johnymontana/better-cartography/issues/479) owns #317/#318/#477/#478 and full two-cartographer/Eduard acceptance; required after M5.1 and before 1.0; #318 moved into M4 (2026-10-16) |
| [M5.5 Cartographic production and spatial data workflows](https://github.com/johnymontana/better-cartography/milestone/11) | Thematic workbench, local format qualification, geographic editing, finite processing/analytics, topology, profiles/indexes/GIS/geospatial-PDF delivery | [#430](https://github.com/johnymontana/better-cartography/issues/430) / [#458](https://github.com/johnymontana/better-cartography/issues/458); [#430](https://github.com/johnymontana/better-cartography/issues/430)–[#458](https://github.com/johnymontana/better-cartography/issues/458) own 29 specifications; [#456](https://github.com/johnymontana/better-cartography/issues/456)/[#457](https://github.com/johnymontana/better-cartography/issues/457) require parity, independent results and complete customer journeys |
| [M6 Beta](https://github.com/johnymontana/better-cartography/milestone/7) | Production dependencies/signing/updater, migration/recovery, performance/resources, accessibility, offline help/integration, local entitlements, support and actual beta | [#78](https://github.com/johnymontana/better-cartography/issues/78) / [#393](https://github.com/johnymontana/better-cartography/issues/393) / [#405](https://github.com/johnymontana/better-cartography/issues/405); final distributed candidate plus staged external and one-tool evidence |
| [M7 1.0](https://github.com/johnymontana/better-cartography/milestone/8) | Stripe commerce, signed grant delivery, policy/claims/site/source release, customer lifecycle and operations | [#82](https://github.com/johnymontana/better-cartography/issues/82) / [#417](https://github.com/johnymontana/better-cartography/issues/417) / [#81](https://github.com/johnymontana/better-cartography/issues/81); accepted product gates, real authorized commerce proof, explicit promotion and first-week operating review |

**Feature completion versus qualification:** M5.5 feature implementation and
technical evidence precede broad M6 beta. M6 [#78](https://github.com/johnymontana/better-cartography/issues/78) expressly permits controlled beta
artifacts to collect M5 [#391](https://github.com/johnymontana/better-cartography/issues/391) human/print evidence; M5.5 [#457](https://github.com/johnymontana/better-cartography/issues/457) also consumes that
evidence. Do not require every human gate to close before producing the controlled
candidate needed to gather it. Keep acceptance issues open while collecting those
receipts; all required M5/M5.5 and M6 gates must be accepted before M7 promotion.
This distinction does not waive explicit implementation dependencies or authorize
unrelated later-milestone features early.

**M6 evidence is more than 50 signups:** staged 5 → 15 → 50 external testers;
at least 50 onboarded, 30 active, 300 classified sessions, 100 user-hours and 14 days
observation, with at least seven days on the final candidate; observed crash-free
sessions at least 99%, reporting unknowns/coverage; top 20 (or all if fewer) defects
fixed and verified ([#77](https://github.com/johnymontana/better-cartography/issues/77)/[#78](https://github.com/johnymontana/better-cartography/issues/78)). No known reproducible destructive data loss,
save/startup blocker, critical trust defect or materially wrong required export.
The original [#293](https://github.com/johnymontana/better-cartography/issues/293) Save hang remains a distinct unresolved disposition; another
Save correction does not establish its fix. A limited-beta risk acceptance is not
commercial-release approval.

**Post-1.0 is a candidate backlog, not a promised 1.1:** [#420](https://github.com/johnymontana/better-cartography/issues/420) governs evidence,
timeboxes, founder capacity and finite selection. Maintenance ([#423](https://github.com/johnymontana/better-cartography/issues/423)), customer-file
migration extensions ([#424](https://github.com/johnymontana/better-cartography/issues/424)), original workflow packs/adjacent designers ([#425](https://github.com/johnymontana/better-cartography/issues/425)),
permission-scoped local API/MCP ([#421](https://github.com/johnymontana/better-cartography/issues/421)), portable static web export ([#89](https://github.com/johnymontana/better-cartography/issues/89)), App Store
feasibility ([#83](https://github.com/johnymontana/better-cartography/issues/83)), education validation ([#422](https://github.com/johnymontana/better-cartography/issues/422)), conditional 3D inspection ([#88](https://github.com/johnymontana/better-cartography/issues/88)),
asynchronous revision-bound review ([#90](https://github.com/johnymontana/better-cartography/issues/90)) and extension needs
([#87](https://github.com/johnymontana/better-cartography/issues/87)) retain their bounds.
[Milestone 22](https://github.com/johnymontana/better-cartography/milestone/22) superseded
iPad discovery [#86](https://github.com/johnymontana/better-cartography/issues/86) on 2026-12-31 (§3.11).
[#84](https://github.com/johnymontana/better-cartography/issues/84)'s former deferred print scope is superseded by M5;
[#85](https://github.com/johnymontana/better-cartography/issues/85)'s bounded launch geographic-PDF subset is now owned by [#455](https://github.com/johnymontana/better-cartography/issues/455), while broader
extensions remain candidates. Neither older backlog wording defers required launch
work. Optional neural research remains a separate [milestone 10](https://github.com/johnymontana/better-cartography/milestone/10).

---

## 6. Engineering practices

The single monorepo contains `engine/`, `app/`, `ml/`, `skills/`, `evals/`, `deps/`,
`scripts/`, `schemas/`, `testdata/`, `docs/` and `vendor/`. Root Apache-2.0 scope,
the proprietary `app/` and separately licensed vendored components follow ADR 0007.
Engine/app build from compatible source; public engine releases need their own
qualified interface/source package ([#413](https://github.com/johnymontana/better-cartography/issues/413)). Repository visibility is a separate
owner decision, not an instruction to expose proprietary source.

Read [AGENTS.md](AGENTS.md), [M1 acceptance](docs/m1-status.md) and
[M2 execution/evidence](docs/m2-status.md) before implementation. One bounded issue,
branch and PR; isolated worktrees and cache policy; merge sequentially only after
the exact current merge candidate passes the required hosted or local CI. If base
or head moves, rerun the gate. The current local-CI substitute and GPU requirements
live in those execution documents, not a permanent assumption that hosted CI works.

- Unit/domain tests, analytic/reference geometry and coordinate tests, data/schema
  and format fixtures, render goldens, label determinism, CPU/GPU and tiled terrain
  comparisons, benchmark regression gates, document migrations/recovery and
  native accessibility/interaction tests.
- Real local-model evaluations use the production bridge and frozen profiles;
  independent readers validate interoperability; customers/print shops validate
  complete supported delivery. These evidence types are not interchangeable.
- Required missing hardware, GPU, data, models or human reviews remain unqualified,
  even if a developer convenience test skips successfully.
- Regenerate affected schemas/bindings; new mutations use shared commands; changes
  to architecture decisions get ADRs. Preserve original decision history and mark
  current amendments. Native changes need exact manual verification steps.
- Test damaged inputs, untrusted content, locks, stale targets, cancellation,
  idempotency, save/reopen, source refresh and offline recovery. Publish only redacted,
  permissioned fixtures/evidence; never customer secrets or credentials.
- Measure founder cycle time, review/rework, escaped defects, support load and agent
  costs. Generated code volume is not a productivity or readiness metric.

---

## 7. Distribution, licensing, requirements

### 7.1 Platform and distribution

macOS 27 and Apple silicon remain the build baseline. Keep deployment targets
consistent across app, engine, Swift package and native dependencies. M6 [#393](https://github.com/johnymontana/better-cartography/issues/393)/[#405](https://github.com/johnymontana/better-cartography/issues/405)
establish actual supported hardware/model/workload and disk requirements: 16 GB is
the constrained reference/candidate minimum, 24–32 GB a candidate recommended tier,
and 64 GB an advanced candidate, not automatically qualified support. No blanket
8 GB promise or fixed 2 GB installation estimate; model, data, staging and update
storage are measured and disclosed.

Product identifiers remain `com.bettercartography.app` and
`com.bettercartography.bcarto.project`. Direct release uses Developer ID signing,
hardened runtime, notarization, immutable DMG artifacts and qualified Sparkle update
channels. [#71](https://github.com/johnymontana/better-cartography/issues/71) pins bundled DuckDB extensions/trust and embedded dependencies;
[#72](https://github.com/johnymontana/better-cartography/issues/72) owns production static GDAL/PROJ, external dynamic GEOS and resource/driver
closure; [#403](https://github.com/johnymontana/better-cartography/issues/403) audits actual artifacts, including embedded copies and redistribution
obligations. Pin exact dependency/model/font/data licenses and versions during
implementation; do not infer compliance from project names or dynamic linkage alone.

**iOS and iPadOS apps (owner direction of 2026-12-31).** The two paragraphs above describe the
Mac app and stand. The apps of §3.11 add two identifiers: Better Cartography Reader is
`com.bettercartography.reader` (iPhone and iPad) and Better Cartography for iPad is
`com.bettercartography.ipad`. The iPad app reads and writes the existing
`com.bettercartography.bcarto.project` type. The types proposed for a published map (`.bcmap`,
`com.bettercartography.bcmap`) and for returned field data (`.bcfield`,
`com.bettercartography.bcfield`) are in [docs/design/published-map.md](docs/design/published-map.md).
They await the owner's confirmation before the format is frozen; the design recommends confirming
them. Both apps require 27.0 (iOS 27.0 and iPadOS 27.0), equal to the Mac minimum, and every
deployment target stays equal ([ADR 0006](docs/adr/0006-macos-27-apple-silicon.md), amendment of
2026-12-31). iOS has no Developer ID path: both apps are distributed only through TestFlight and
the App Store, as two App Store records under the owner's Apple Developer Program membership, with
no DMG and no Sparkle ([ADR 0008](docs/adr/0008-direct-distribution-first.md), amendment of
2026-12-31). The Mac App Store stays the later feasibility decision of §3.8. The Reader is free
and has no purchase path. The iPad app is free and ungated in TestFlight; its pricing is an open
owner gate before any App Store release. On iOS GEOS stays dynamic, as on the Mac: it ships as an
embedded framework (ADR 0007, addendum of 2026-12-31). No signing identity or team identifier is
in the repository: the owner supplies them when device builds start, and until then iOS work is
accepted in the simulator.

### 7.2 Commercial policy

[#407](https://github.com/johnymontana/better-cartography/issues/407) is the versioned launch contract, consuming the local verifier/state machine
owned by M6 [#395](https://github.com/johnymontana/better-cartography/issues/395). Pricing is a configured implementation choice; demand, conversion,
retention and profitability remain hypotheses.

| Topic | Approved launch policy |
|---|---|
| Pro | USD 149 per named seat/year: complete editor, cartography, professional output and local AI without token metering |
| Studio | USD 299 per named seat/year: Pro plus atlas, batch and reusable production workflows |
| Evaluation | No-card, no-account 14-day local trial; no automatic Stripe subscription |
| Seats/devices | 1–10 same-tier named seats per subscription; two registered Macs per named user; mixed tiers use separate subscriptions |
| Paid offline rights | Signed absolute validity dates plus 30-day paid-renewal grace; no mandatory online heartbeat; trial/beta expiry has no automatic paid grace |
| Expired access | Free existing-document read, navigation, recovery and individual export without watermark/fidelity penalty; no new edits/agent mutations or new Studio jobs |
| Changes/cancellation | Paid prorated upgrade/seat increase after confirmed payment; downgrade/reduction next renewal; cancellation preserves already-paid rights |
| Refunds | Full affected annual charge on request within 14 calendar days, including renewals, subject to applicable reviewed obligations; later cases individually reviewed |
| Markets/offers | Explicit owner-approved supported markets and disclosed taxes; no launch monthly/lifetime/education/coupon/enterprise offering |

**Standard Stripe Payments/Billing**, hosted Checkout and Customer Portal operate
under the business's own account. The business is seller/merchant of record. No
Stripe Connect, marketplace routing or Stripe Managed Payments. The existing
merchant bank account is a payout-onboarding input, not proof that Stripe is
activated or that tax registration/remittance responsibilities are complete.

[#79](https://github.com/johnymontana/better-cartography/issues/79)/[#409](https://github.com/johnymontana/better-cartography/issues/409)/[#410](https://github.com/johnymontana/better-cartography/issues/410) own catalog, verified events/grants and lifecycle. Fulfillment follows
confirmed payment evidence, not a browser return or subscription status alone.
Bank payout timing is not a paid-access gate. Pin API/event/billing mode, annual
catalog and qualified card/payment-method allowlist. Failed upgrades preserve
existing rights; duplicate events cannot issue duplicate charges or grants.

[#412](https://github.com/johnymontana/better-cartography/issues/412)/[#415](https://github.com/johnymontana/better-cartography/issues/415) own approved markets, policy/tax responsibilities and operations. Stripe
Tax configuration does not itself complete registration, filing or remittance.
Offline grants cannot be instantly revoked remotely; disclose signed-limit behavior
rather than add a heartbeat. Never erase customer work on refund, expiry or dispute.
Project data/prompts do not enter billing. Live account actions, charges/refunds,
customer contact and release promotion retain explicit operator gates ([#82](https://github.com/johnymontana/better-cartography/issues/82)).

### 7.3 Commercial validation and claims

Recruit 30 discovery interviews including at least 10 Mac professionals making maps
monthly, and five design partners; use permissioned real revision workflows. The
one-tool release gate includes at least 10 customers delivering real artwork/maps
and print-shop evidence ([#391](https://github.com/johnymontana/better-cartography/issues/391)), plus M5.5 customer journeys ([#457](https://github.com/johnymontana/better-cartography/issues/457)).

Track first usable import/export within seven days, activation above 50%, trial-to-
paid conversion above 20%, annual gross seat retention above 85% when cohorts mature,
and fully loaded acquisition cost below $75 as business-plan **targets**, not facts
or guarantees ([#399](https://github.com/johnymontana/better-cartography/issues/399)/[#416](https://github.com/johnymontana/better-cartography/issues/416)). Separate recognized revenue, year-end recurring run rate,
cash, founder labor and agent/support costs. The plan's $199 illustrative blended
annual seat revenue and 90% gross-margin scenario are assumptions, not a validated
market-size or funding decision. Reforecast the monthly cash/runway model as scope
and support evidence change; no new spending is authorized here.

Publish three permissioned case studies (outdoor revisions, editorial themes,
destination/inset labeling) with actual time, fidelity and corrections against the
customer baseline ([#414](https://github.com/johnymontana/better-cartography/issues/414)). [#408](https://github.com/johnymontana/better-cartography/issues/408) owns the broader claims register/docs audit; this
plan reconciliation does not complete its website/help/release-claims work. [#82](https://github.com/johnymontana/better-cartography/issues/82)
requires exact candidate qualification, owner-authorized promotion, seven-day
operating review and a named day-30 cohort follow-up. Staging is not public release.

---

## 8. Risks and mitigations

| Risk | Mitigation and release evidence |
|---|---|
| Complete illustration scope exceeds founder capacity | [#365](https://github.com/johnymontana/better-cartography/issues/365) workflow matrix and bounded children; do not weaken full authoring/print claims to match an incomplete build; measure review/support and agent costs |
| Spatial edits/generalization break identity or topology | [#432](https://github.com/johnymontana/better-cartography/issues/432)/[#442](https://github.com/johnymontana/better-cartography/issues/442)/[#446](https://github.com/johnymontana/better-cartography/issues/446)/[#448](https://github.com/johnymontana/better-cartography/issues/448) analytic fixtures, shared-edge checks and explicit base/local/incoming reconciliation; preserve original snapshots |
| Format support overclaims bundled drivers | [#433](https://github.com/johnymontana/better-cartography/issues/433)–[#438](https://github.com/johnymontana/better-cartography/issues/438) per-variant intake and [#452](https://github.com/johnymontana/better-cartography/issues/452) independent export; [#72](https://github.com/johnymontana/better-cartography/issues/72)/[#405](https://github.com/johnymontana/better-cartography/issues/405) verify the actual distributed dependency closure |
| Type/color/export fidelity fails in client delivery | Shared IR, compatibility/preflight, independent PDF/X and named-reader checks, permissioned files and print-shop acceptance |
| Local models are slow or unreliable | Bounded context/tools, measured profiles/unloading, deterministic validators, complete conformance and actual-model evaluation; no cloud escape hatch |
| LLM/GPU/database memory contention | Coordinated budgets, tiled I/O, staged assets, cancellation and real 16/24 GB reference evidence ([#70](https://github.com/johnymontana/better-cartography/issues/70)/[#325](https://github.com/johnymontana/better-cartography/issues/325)/[#393](https://github.com/johnymontana/better-cartography/issues/393)) |
| Packaging/signing/license or update failures | Pin/audit actual native dependencies and model/font/data rights; exact final-artifact offline/migration/update qualification ([#403](https://github.com/johnymontana/better-cartography/issues/403)/[#405](https://github.com/johnymontana/better-cartography/issues/405)) |
| Save/recovery or silent wrong export | Zero known reproducible destructive failures at release gates; retain [#293](https://github.com/johnymontana/better-cartography/issues/293)'s actual disposition and provenance of other fixes |
| Merchant/payment or offline-access errors | One signed-rights contract, verified idempotent events, lifecycle/fault tests, approved markets and explicit live proof; preserve expired read/export |
| Insufficient switching demand or support margin | Observe real work, paid cohorts, founder time and renewal evidence; finite migration support; no invented retention or assumed free founder capacity |
| Optional research/platform work delays launch | Keep neural, App Store, iPad, SDK, web/3D/collaboration candidates outside mandatory critical path unless explicitly selected. The owner selected the iPad and iPhone apps on 2026-12-31 (§3.11): they run as an independent milestone, and no Mac 1.0 gate depends on them |
| Qualification dependency deadlock | Separate technical feature entry, controlled candidate creation and final human acceptance as in [#78](https://github.com/johnymontana/better-cartography/issues/78); maintain honest pending gate states |

---

## 9. Decisions (original October 8 baseline and current amendments)

Original decisions remain in ADR history. The current approved interpretation is:

| # | Decision | Current outcome |
|---|---|---|
| 1 | Engine language | Rust engine/session + Swift app, UniFFI; no migration to an all-C++ core |
| 2 | Minimum OS | macOS 27, Apple silicon; local runtime availability and supported workloads qualified separately |
| 3 | Identity | Better Cartography, `.bcarto`, existing bundle/UTI identifiers and `carto-*` crate names |
| 4 | Licensing/business | Apache-2.0 engine and proprietary Mac app in one monorepo, with vendored-license exceptions; solo-founder annual Pro/Studio model |
| 5 | Model distribution | Verified model downloads plus offline installation path, measured local profiles; no cloud fallback or universal zero-download assumption |
| 6 | Neural dataset | Original in-house research direction retained as deferred optional work; no required M2/1.0 training or neural runtime |
| 7 | Distribution | Direct notarized DMG/Sparkle first; standard Stripe commerce in M7; App Store subject to later feasibility, not a promised point release |

**2026-12-31.** Rows 2, 3, 4 and 7 describe the Mac app.
[ADR 0019](docs/adr/0019-iphone-reader-and-ipad-authoring.md) records the minimum OS,
identifiers, licensing and distribution decisions for the Reader and iPad authoring apps.

Later approved decisions include complete pre-launch CMYK/spot/PDF-X authoring,
fully local collaborative agent v1 with stronger qualification, bounded format
claims, M5.5 before broad beta, free expired-document access and the evidence-led
Post-1.0 backlog. ADR 0011 identifies the amended portions of ADRs 0004/0005/0008;
architecture and historical spike/acceptance evidence remain intact.

---

## 10. Execution and next evidence

The old “first two weeks” list is historical M0 planning, not the current queue.
Milestone records are `docs/m1-status.md` to `docs/m5-status.md` (with `docs/m3.1-status.md`).
Use them and the milestone acceptance issues rather than copying a changing checklist into this plan.
M2 Terrain v1 (#40, #476, #320) and the M3 preview (#670, #321, #41) are done. M3.1 and M4 await
owner acceptance (#50 and #58). M3.1 retains full coverage of implemented v1 capabilities
and the local-only, model and integrity requirements in #328 and #50.

1. Continue M5.2 from its index [#1091](https://github.com/johnymontana/better-cartography/issues/1091).
   Its 43 original slices (#1092 to #1134) are merged. Remaining as of 2026-12-31: the journeys
   #1135 to #1137, the cartographer reviews of #1107, #1109 and #1112 and the 24 skill issues
   #1461 to #1464 and #1466 to #1485. Check their dependencies. 3D milestone 21, Studio UI and
   the Catalog v2 drain run in parallel (see §5). [M5 verification](docs/m5-status.md#what-remains)
   continues separately. The portable package (#913) and PDF/X-4 (#914) checks precede
   technical qualification (#390), then customer and print-shop acceptance (#391).
   All remain required for #68.
2. After M5.2, deliver M5.1 Studio production, then required M3.5 Terrain v2
   (#317/#477/#478/#479). Keep optional neural work in milestone 10 unless explicitly
   elected. Each new capability brings its agent adapter.
3. Inventory M5.5 implementation and prototype difficult identity/topology boundaries
   before estimating; avoid recreating existing tables, labels, jobs or rendering.
4. Qualify controlled M6 artifacts and customer workflows with explicit pending/pass/
   fail evidence; no missing native/model/hardware/print receipts counted as passes.
5. Complete M7 commerce/policy/claims/operations and exact-candidate proof before an
   explicit release decision. A draft PR or staged site is not launch authorization.

## References

- Business source: **Cartography-Business-Plan.docx**, revised October 10, 2026.
  Its product/commercial commitments are reproduced here for repository readers;
  the document is not evidence of implementation or measured customer demand.
- Authoritative milestone indexes: [#670](https://github.com/johnymontana/better-cartography/issues/670), [#40](https://github.com/johnymontana/better-cartography/issues/40), [#50](https://github.com/johnymontana/better-cartography/issues/50), [#58](https://github.com/johnymontana/better-cartography/issues/58), [#68](https://github.com/johnymontana/better-cartography/issues/68), [#458](https://github.com/johnymontana/better-cartography/issues/458), [#78](https://github.com/johnymontana/better-cartography/issues/78), [#82](https://github.com/johnymontana/better-cartography/issues/82) and [#420](https://github.com/johnymontana/better-cartography/issues/420).
- Scope/evidence foundations: [#321](https://github.com/johnymontana/better-cartography/issues/321), [#365](https://github.com/johnymontana/better-cartography/issues/365), [#393](https://github.com/johnymontana/better-cartography/issues/393), [#407](https://github.com/johnymontana/better-cartography/issues/407), [#430](https://github.com/johnymontana/better-cartography/issues/430); documentation/claims
  reconciliation: [#408](https://github.com/johnymontana/better-cartography/issues/408). New M5.5 issues are [#430](https://github.com/johnymontana/better-cartography/issues/430)–[#458](https://github.com/johnymontana/better-cartography/issues/458).
- [Architecture decisions](docs/adr/README.md), [repository instructions](AGENTS.md),
  [M1 acceptance](docs/m1-status.md), [M2 execution](docs/m2-status.md),
  [M3.1](docs/m3.1-status.md), [M4](docs/m4-status.md) and [M5](docs/m5-status.md) status.
- Implementation references (pin/check current primary documentation when coding):
  [Foundation Models](https://developer.apple.com/documentation/foundationmodels),
  [MLX Swift LM](https://github.com/ml-explore/mlx-swift-lm),
  [DuckDB spatial](https://duckdb.org/docs/current/core_extensions/spatial/overview),
  [GDAL](https://gdal.org/en/stable/), [PROJ](https://proj.org/),
  [UniFFI](https://mozilla.github.io/uniffi-rs/), [Skia bindings](https://docs.rs/skia-safe),
  [Stripe Billing](https://docs.stripe.com/billing).
- Conditional neural research background remains with ADR 0005 and milestone 10;
  reference papers do not change its deferred disposition.
