# Better Cartography — Product and Engineering Plan

Name: **Better Cartography**; document extension `.bcarto` (see §9).
Status: draft v0.4 · 2026-10-08 · the seven open decisions in §9 were resolved with the project owner; single monorepo; renamed to Better Cartography

---

## 1. Vision

A Mac-native application for producing high-end maps end to end: acquire data, analyze and style it, shade terrain, finish it like an illustration, and export print- or web-ready output. One tool for a workflow that today chains QGIS → Eduard / Blender → Illustrator (+ MAPublisher), with the live data link lost at every hand-off.

**Thesis — why this wins where QGIS + Illustrator don't:**

1. **One renderer from screen to print.** The interactive canvas, the 600-dpi TIFF and the SVG all come from the same display list. What you see is what you export, to the glyph.
2. **Live data all the way to the final artwork.** Illustrator-style editing (per-feature style overrides, moved labels, hand-drawn additions, effects) sits on top of live layers as non-destructive overrides. Change the data or the projection and the artwork follows. "Freeze to art" is available when you want to go fully manual.
3. **Terrain is a first-class layer type**, not a plugin. A GPU relief pipeline with Eduard-class controls (generalization, aerial perspective, light rotation, layer/mask/curve stacks) plus a neural-network shading model, inside the same document as the vector work.
4. **Agent-native.** Every operation is a tool with a schema. The built-in agent runs on an on-device model, works on the same undo stack as the user, and can *look* at the rendered map and iterate.
5. **Actually native.** Document-based app, Metal, Quick Look, Spotlight, Shortcuts, drag-and-drop from Finder, the keyboard conventions people already know. Apple silicon only.

**Target users:** professional cartographers and map studios, newsroom / data-journalism graphics desks, GIS analysts who need presentation-grade output, designers who need real geodata, and serious hobbyists.

**Reference points:** QGIS (data + symbology), Adobe Illustrator + Avenza MAPublisher (illustration on live data), Eduard (relief), Mapbox Studio / Felt (style ergonomics), Blender-for-relief tutorials (what people do today to get good shading).

---

## 2. Product principles

- **WYSIWYG.** No "export looks different." One display-list IR, multiple backends.
- **Non-destructive by default.** Styles, overrides, terrain pipelines and layouts are all parameters over source data. Freezing is explicit.
- **Opinionated defaults that look good.** Typography, color ramps, relief presets, projection suggestions. A new project should look like a map within a minute.
- **One surface for humans, agents and automation.** UI actions, agent tools, the CLI and App Intents (Shortcuts) all call the same command layer.
- **Headless engine.** The engine renders without a window. That is how tests, CI, batch export and agent evals run.
- **Offline-first and private.** Everything, including the LLM, runs on the machine. Network is only for data acquisition and optional cloud models that are off by default.
- **Big data is normal.** A country of OSM buildings or a 1 m DEM for a mountain range must work on a 16 GB laptop.

---

## 3. Scope for 1.0

### 3.1 Data acquisition and management
- Import any GDAL/OGR vector or raster format; GeoParquet, GeoPackage, Shapefile, GeoJSON, FlatGeobuf, KML, GPX, CSV/XLSX with coordinates, GeoTIFF/COG, NetCDF, DTED, MBTiles, PMTiles.
- Services: XYZ/TMS raster tiles, vector tiles (MVT) from URLs and PMTiles, WMS/WMTS, WFS and OGC API Features, ArcGIS FeatureServer, STAC catalogs, PostGIS (read).
- Built-in **Catalog** with first-party connectors (search, preview, bbox-clipped fetch): Natural Earth; Overture Maps (GeoParquet read directly with bbox pushdown); OpenStreetMap (Overpass queries, Geofabrik/`.osm.pbf` extracts); DEMs (AWS Terrain Tiles / Terrarium, Copernicus GLO-30 and GLO-90, USGS 3DEP, SRTM, swisstopo swissALTI3D via STAC, OpenTopography with API key, GEBCO bathymetry); hydrography (HydroSHEDS/HydroRIVERS); admin boundaries (geoBoundaries, GADM); US Census TIGER; imagery via STAC (Sentinel-2, Landsat COGs); open basemaps (OpenFreeMap, Protomaps).
- Geocoding via MapKit (`MKLocalSearch`) with Nominatim/Photon fallback.
- Embedded analytical database (DuckDB + spatial) holds imported tables, with spatial indexes. SQL is a first-class user and agent interface: buffers, joins, dissolves, clips, aggregations, reprojection, simplification.
- Attribute table with filtering, field calculator (SQL), join UI.

### 3.2 Map, projection and styling
- Any CRS via PROJ with on-the-fly reprojection of every layer; projection picker with live preview and "suggest a projection for this extent"; custom projection parameters (center, standard parallels); correct antimeridian and polar handling.
- Layer tree with groups, visibility, opacity, blend modes, scale ranges, lock.
- Vector styling: rule-based symbology (filters, scale ranges), categorized/graduated/data-driven helpers, symbols as stacks of symbol layers (fill, stroke, hatch, pattern, marker, SVG marker, shadow/glow effects), symbol levels (draw all casings under all fills), line offsets, dashes, arrows, gradients, knockouts (e.g. roads knock out of water labels).
- Raster styling: single-band colorizer with editable ramps, hillshade/terrain layers (see 3.4), RGB, contrast/levels, resampling choice, transparency.
- Expressions: SQL (evaluated by DuckDB) for filters and data-driven properties, so one language serves the style editor, the field calculator and the agent.
- Style library: swatches, color ramps (ColorBrewer, Viridis, custom), graphic styles, symbol sets, text styles, shareable style presets (`.json`).

### 3.3 Labels
- Placement engine for point, line (curved along path, repeat spacing) and polygon (pole of inaccessibility, follow shape) labels with priorities, collision detection, candidate positions, obstacles, leader lines, scale ranges.
- Typography: any installed font, variable fonts, OpenType features, tracking/kerning/case, halos, backgrounds, multi-line and curved text.
- Manual overrides per feature (position, rotation, hide, text) stored with the project and kept live.
- Label "tidy" pass the agent can run (nudge, reduce collisions, prioritize).

### 3.4 Terrain and relief
A node-based GPU pipeline per terrain layer, saved as parameters in the project. Eduard's public feature set is the floor; the specific controls Eduard exposes are **ML ("Swiss-style") shading, light rotation with local adjustment, map rotation, generalization, aerial perspective, and a layers/masks/curves stack** — all of these are in scope.

- Sources: any GDAL raster DEM, terrain tiles (Terrarium / Mapbox RGB), mosaicking, void filling, warping to the map CRS at the map's resolution, units.
- Generalization: Gaussian, bilateral, and curvature-aware detail removal; multi-scale blends keyed to map scale.
- Shading nodes: Lambertian with azimuth/elevation; multidirectional (Mark 1992); local light-direction adjustment (Brassel 1974 style); sky-model / ambient occlusion (sky-view factor, horizon-based); slope shading; **neural-network shading** (own U-Net following the Jenny et al. 2020 architecture, trained on our own curated dataset, run via Core ML; ships in 1.0 only if it passes the M2 blind-review gate in §4.8).
- Tone: aerial perspective (elevation-weighted contrast and brightness), curves, levels, clamp, blur/sharpen.
- Composition: blend stack with opacity and blend modes, masks by elevation/slope/aspect/vector layers, hypsometric tints with editable ramps, bathymetry.
- Derived vectors: contours, ridgelines, slope/aspect classes as vector layers.
- Export: shaded relief as GeoTIFF (georeferenced), or composited into any map export.

### 3.5 Illustration and page layout
- **Layouts** (artboards): page size, bleed, margins, units, multiple map frames (each with own extent, scale, projection, rotation), inset and locator maps, extent indicators.
- **Map furniture:** legend (auto-generated from styles, editable), scale bar, north arrow, graticule/grid with labels, text, images, shapes, attribution block (auto-populated from data licenses).
- **Direct editing tools:** selection and direct-selection, pen/path editing, boolean operations, align/distribute, guides and smart guides, transform, group, isolate. Edits on live layers are stored as per-feature overrides; "Freeze layer to art" converts to plain vector objects.
- **Effects:** drop shadow, inner/outer glow, blur, opacity masks, blend modes, gradient and pattern fills, stroke profiles.
- **Typography** controls equal to the label engine, plus text on path and area text for free text.
- **Color:** sRGB/Display P3 working space, swatch libraries, ICC-based soft proofing. CMYK and spot colors land in a post-1.0 release but the color model is designed for them from day one (every color carries an optional CMYK/spot definition).

### 3.6 Export
- **SVG:** one `<g>` per layer with stable ids and names, features keep ids, text as real text (with font family) or outlined, raster layers embedded (PNG) or linked, coordinate precision control, optional "Illustrator-friendly" profile. Also copy-as-SVG to clipboard.
- **PDF:** vector, embedded fonts, embedded ICC, PDF layers (optional content groups) so Illustrator opens layers as layers. Geospatial PDF (georeferencing) post-1.0.
- **Raster:** PNG, JPEG, TIFF (8/16-bit, LZW/ZIP), any DPI and pixel size (tiled rendering for huge outputs, e.g. 30 000 × 20 000), world file / GeoTIFF tags for georeferenced exports, transparent background.
- **Data:** any layer to GeoPackage/GeoParquet/GeoJSON/Shapefile/CSV via GDAL; style to JSON; relief to GeoTIFF.
- Print via the standard macOS print dialog.

### 3.7 Agent and on-device LLM
- A chat panel and a command bar (⌘K) that drive the same tools.
- On-device models: Apple's system model (no download) and a bundled open-weights model via MLX. Optional cloud models (Claude, Private Cloud Compute) are opt-in.
- The agent can import and fetch data, run SQL, create and edit styles, configure relief, place labels, build layouts, export, and **render previews it can see** (multimodal models) to check its own work.
- Every agent turn is one undoable transaction. Destructive actions require confirmation.
- Cartographic "skills": playbooks the model can read (relief recipes, projection choice, type and color guidance, label conventions, data-source cookbooks).
- Agent tools are also exposed as App Intents, so Shortcuts and Siri get the same capabilities.

### 3.8 Mac integration
- `NSDocument`-based package document with autosave and Versions, iCloud Drive friendly.
- Quick Look preview and thumbnail, Spotlight metadata (layer names, extent, CRS).
- Drag and drop files/URLs from Finder and browsers; Services; Share sheet for exports.
- Multiple windows and tabs per document, full-screen, trackpad pinch/rotate, Magic Mouse, keyboard navigation, menus with real shortcuts, dark mode, system accent colors, native inspectors.
- Sparkle updates for direct distribution; a sandboxed Mac App Store build follows 1.0.

### 3.9 Non-goals for 1.0
- 3D globe, 3D scene rendering or fly-throughs (2.5D hillshade only).
- Windows/Linux, web, iPad (the engine split keeps iPad possible later).
- Real-time multi-user collaboration.
- A third-party plugin SDK (the tool registry and CLI are the extension points; a public SDK is a 2.0 topic).
- Intel Macs.
- Full CMYK/spot-color production workflow (groundwork only).

---

## 4. Architecture

### 4.1 Overview

```
┌──────────────────────────────── macOS app (Swift) ─────────────────────────────────┐
│  AppKit/SwiftUI shell: NSDocument, windows, menus, inspectors, layer tree, layouts  │
│  Canvas: MTKView hosting the engine's Metal surface; gestures; selection; tools     │
│  Agent: Foundation Models `LanguageModel` sessions (System / MLX / cloud), tools,  │
│         chat UI, transactions, skills, evals runner; App Intents mirror             │
│  Catalog UI, Core ML runner (NN relief), MapKit geocoding, Quick Look/Spotlight ext │
└───────────────────────────────▲──────────────────────────────▲──────────────────────┘
                     UniFFI Swift package                 callbacks (progress, NN node)
┌───────────────────────────────▼──────────────────────────────▼──────────────────────┐
│                               Engine (Rust workspace)                               │
│  carto-core     project model · style model · command/undo · display-list IR        │
│  carto-data     DuckDB(+spatial,httpfs,parquet) · GDAL/OGR · PROJ · catalogs · tiles│
│  carto-render   Skia (Metal GPU, CPU raster, PDF) · SVG writer · layered PDF writer │
│  carto-labels   candidate generation · collision (R-tree) · priorities · overrides  │
│  carto-terrain  DEM warp/mosaic · Metal compute nodes · tone/blend · contours       │
│  carto-ffi      UniFFI bindings            carto-cli  headless render/import/export │
└─────────────────────────────────────────────────────────────────────────────────────┘
```

### 4.2 Key decisions

Decisions 1, 7, 8, 9 and 10 were confirmed with the project owner on 2026-10-08 (§9); the others follow from them.

| # | Decision | Choice | Alternatives considered | Why |
|---|----------|--------|------------------------|-----|
| 1 | Engine language | **Rust** core + **Swift** app | All-Swift with C++ interop; C++ core | Mature crates for exactly this job (`gdal`, `proj`, `geo`, `geozero`, `geoarrow`, `duckdb`, `skia-safe`, `pdf-writer`, `pmtiles`, `osmpbf`, `uniffi`); memory safety on untrusted data; headless engine + CLI for tests and evals; the engine is reusable for iPad or a server later. Cost: two toolchains and an FFI boundary. |
| 2 | 2D renderer | **Skia** via `skia-safe` (Metal on screen; CPU raster and PDF for export) | Vello (no SVG/PDF backends, younger); Core Graphics (CPU-bound for interaction); custom Metal vector renderer (a multi-year project on its own) | Production-grade AA paths, strokes, dashes, gradients, blend modes, text shaping (HarfBuzz) and CoreText font access, with GPU and CPU backends from one API. |
| 3 | Vector output | Our own **display-list IR** → own SVG writer and own layered-PDF writer (`pdf-writer`); Skia PDF as the quick path | Skia's SVG canvas | Skia's SVG output is flat. We need layer groups, ids, real text, optional content groups and later CMYK, which means owning the writers. The IR is also the editable "art" representation. |
| 4 | Data engine | **DuckDB + spatial** (+ `httpfs`, `parquet`, `json`) embedded per project | SQLite/GeoPackage + GEOS; in-memory `geo` only | Vectorized SQL over GeoParquet/Parquet/CSV/remote files, GEOS operations, R-tree spatial indexes, bbox pushdown into Overture on S3, and an interface LLMs already speak fluently. |
| 5 | Raster + formats | Full **GDAL/PROJ/GEOS** vendored as libraries in the engine | Rely on DuckDB spatial's bundled GDAL | DuckDB spatial's GDAL build is vector-only; we need raster drivers, warping, COG, contours. |
| 6 | UI framework | **AppKit** for document/windows/menus/canvas, **SwiftUI** for inspectors and panels | Pure SwiftUI | Mac document apps, precise canvas input and custom tool behaviour still need AppKit; SwiftUI is fine for the hundreds of inspector controls. |
| 7 | Agent runtime | Apple **Foundation Models framework** as the API surface (`LanguageModel` protocol, `Tool`, `@Generable`, `DynamicProfile`, `ToolCallingMode`) | Own abstraction over llama.cpp / MLX / HTTP | Native, typed guided generation, and since June 2026 the protocol is public with an official `MLXLanguageModel` bridge, so one session API covers Apple's model, bundled MLX weights and cloud providers. Requires macOS 27. |
| 8 | Bundled model | Apple system model as zero-download default; **MLX open-weights model** downloaded on first run, sized by RAM; optional offline installer with weights | Weights inside the `.app` | Multi-GB weights inside the app bundle bloat every update and hit store limits. Download once, verify checksums, keep in Application Support. |
| 9 | NN relief | Own **U-Net** (PyTorch → Core ML) on tiled DEM input, Jenny et al. 2020 architecture, trained on **our own curated dataset** (algorithmic ground truth + cartographer edits + openly licensed cantonal reliefs) | Request swisstopo's manual shadings; license Eduard's model (not offered); algorithmic shading only | No dependency on data we cannot license. The algorithmic pipeline ships regardless; the NN node is gated on beating it in blind review (§4.8). |
| 10 | Minimum OS / hardware | **macOS 27**, Apple silicon only | macOS 26 with own LLM abstraction; Intel support | On-device LLMs and GPU terrain want Apple silicon anyway; macOS 27 unlocks the `LanguageModel` protocol and image prompts. Revisit if the 1.0 date slips far past macOS 27 adoption. |

### 4.3 Engine crates (Rust)

- **carto-core** — project model (layers, groups, sources, styles, layouts, terrain graphs, overrides), JSON (de)serialization with schema version + migrations, command/undo system (every mutation is a `Command` with inverse; transactions group commands), display-list IR (`Group{opacity, blend, clip, mask, id, meta}`, `Path{fill, stroke, paint}`, `Text{runs | on-path}`, `Image{raster, transform, interpolation}`, `Effect{shadow, blur}`), event bus.
- **carto-data** — DuckDB connection per project (`data.duckdb`), import via GDAL/OGR → DuckDB tables with `GEOMETRY` columns and R-tree indexes, raster access via GDAL (block cache, overviews, COG over HTTP), PROJ transforms, tile sources (XYZ, MVT, PMTiles, WMTS), catalog providers (trait `CatalogProvider { search, describe, fetch(bbox) }`), download manager with resume and checksums, license metadata per dataset.
- **carto-render** — scene builder: for each visible layer at the current viewport, run the compiled style query (SQL) in DuckDB → feature stream → symbolizers → display-list; per-layer picture cache keyed by (extent, scale, style hash, data version); Skia backends (GPU Metal surface, CPU raster with tiling, PDF); SVG writer; layered PDF writer; export jobs with progress and cancellation.
- **carto-labels** — candidate generation (point offsets, curved line placement, polygon interior), obstacle layers, R-tree collision, priority/greedy placement with a bounded-time annealing refinement, deterministic output for a given input, override application.
- **carto-terrain** — DEM mosaic/warp (GDAL), tiling with overlap, node graph executed as Metal compute kernels (`metal` crate, MSL compiled to a `.metallib`), CPU fallback for export determinism, NN node delegated to the host (Core ML) through a UniFFI callback, contour tracing, output as float textures/images for the compositor and as GeoTIFF.
- **carto-ffi** — UniFFI interface: `Engine`, `Project`, `Document` commands, render target binding (`MTLDevice`/`MTLCommandQueue`/drawable texture pointers passed from Swift), event callbacks (render done, progress, warnings, NN requests).
- **carto-cli** — `carto render project.bcarto --layout print --dpi 300 out.pdf`, `carto import`, `carto sql`, `carto eval` (agent evals). Used by CI, docs, and the agent eval harness.

### 4.4 App modules (Swift)

- **App** — `NSDocument` subclass over the engine `Project`; window/tab management; menus; toolbar; preferences; Sparkle; crash reporting (opt-in).
- **Canvas** — `MTKView` subclass; passes drawable to engine each frame; gesture recognizers → viewport commands; hit testing via engine (feature ids in the display list); tool modes (select, direct select, pen, text, measure, pan); selection overlay drawn by the engine.
- **Inspectors** — layer tree (drag reorder, groups), style editor (symbol layer stack, rule editor, SQL expression field with completion from the layer schema), label editor, raster/terrain node editor, projection picker, layout editor, attribute table, catalog browser, export sheet.
- **Agent** — providers (`SystemLanguageModel`, `MLXLanguageModel` with model manager, optional cloud), tool registry (Swift `Tool` conformances that call engine commands), transaction wrapper, chat UI with inline previews and diff cards ("agent changed fill of *Lakes*: #4a90d9 → #2f6fb0" with per-change revert), skills loader, eval runner, App Intents mirror.
- **ML** — Core ML runner for the relief U-Net (tiled, ANE/GPU), model asset management.
- **Extensions** — Quick Look preview, thumbnail, Spotlight importer, Share extension for exports.

### 4.5 Project document format

A package (directory) document with the `.bcarto` extension (§9).

```
MyMap.bcarto/
  manifest.json      schema version, app build, created/modified, thumbnail ref
  project.json       layers, sources, styles, overrides, layouts, terrain graphs, view state
                     (stable key order and formatting, so it diffs well in git)
  data.duckdb        imported tables + indexes; derived tables from SQL
  assets/            symbols, images, imported SVG markers, style presets
  cache/             derived rasters, tile cache, pictures — safe to delete, excluded from backups
  preview.png        Quick Look / Finder thumbnail
```

External sources are referenced by security-scoped bookmark plus path, with "embed a copy" as an option. Style presets and layouts can be exported as standalone JSON. A `.json`-only "lightweight project" (no data) is supported for sharing styles.

### 4.6 Style model and expressions

- A layer has an ordered list of **rules**; a rule has a filter (SQL `WHERE` fragment), scale range, and a **symbol**; a symbol is an ordered stack of **symbol layers** (fill, stroke, hatch, pattern, marker, svg-marker, shadow, glow, label) with properties that are either constants or SQL expressions.
- Compilation: the engine turns a layer's rules into one DuckDB query per render: `SELECT id, geom, <expr> AS fill_color, <expr> AS stroke_width, ... FROM table WHERE <filters> AND ST_Intersects(geom, ?)`. One vectorized evaluation per layer, results cached per viewport. Scale and viewport are bound parameters, so expressions can depend on scale.
- Helper functions provided as SQL macros: `interpolate_linear`, `step`, `color_ramp`, `size_by_scale`, `lighten`, etc.
- Style JSON is the agent's editing surface. The `patch_style` tool takes targeted property sets or JSON Patch, validated against the schema before applying.

### 4.7 Rendering pipeline

1. Viewport change → engine schedules render on the render thread; per-layer scene jobs run on a rayon pool.
2. Each layer: style query → geometry (already in map CRS via a cached projected column, or transformed on the fly) → generalization for the scale → symbolizer → display-list fragment (recorded as a Skia picture for caching).
3. Label pass over all layers' candidates, producing a label fragment.
4. Composite: groups, blend modes, terrain textures, overrides, selection overlay → Skia GPU surface on the drawable. Progressive: stale pictures are shown scaled while new ones compute.
5. Export: same scene build at target scale/DPI → CPU raster tiles stitched to the output, or display list → SVG/PDF writers.

Targets: 60 fps pan/zoom with ~2 M vertices visible; first paint of a 1 GB GeoParquet layer under 2 s after import; label pass under 100 ms for 5 000 candidates; 300-dpi A1 export under 60 s.

### 4.8 Terrain pipeline

Node graph per terrain layer: `Source → Warp/Mosaic → Generalize → {Shade nodes} → Tone → Blend/Mask stack → Tint → Output`. Each node has a Metal compute kernel and a CPU implementation (same math, tested for equality) so exports are deterministic and large tiles can fall back when GPU memory is tight. Processing is tiled with overlap sized to the largest kernel radius. The NN node sends float tiles to the host, which runs the Core ML model and returns shading tiles.

NN model plan: U-Net (Jenny et al. 2020 architecture), input = normalized elevation tile plus scale and light conditioning, output = grey shading. **Training data is built in-house, in three tiers:**

1. *Algorithmic ground truth* — the M2 pipeline (generalization, multidirectional and local-light shading, sky/AO, aerial perspective) rendered over open DEMs (swissALTI3D, Copernicus GLO-30, USGS 3DEP) with per-region parameter curation, so the target is the best the pipeline can do with a human choosing settings, not a single default.
2. *Cartographer edits* — reviewers correct tiles inside the app itself using the layer/mask/curve stack and brush retouching, and the corrected tile becomes the target. The app is its own labeling tool, so every reviewed tile after M2 adds to the dataset.
3. *Openly licensed hand-made reliefs* — several Swiss cantons publish relief rasters as open data; each candidate is license-checked and recorded before use.

Trained in PyTorch, converted with `coremltools`, quantized for the ANE, validated on held-out regions. **Gate:** at the end of M2, a blind review by two cartographers compares NN output with the best algorithmic result on unseen terrain; the NN node ships in 1.0 only if it wins or ties, otherwise it stays behind an experimental flag. To be honest about the expected outcome: this model learns a consistent, distilled version of our own pipeline plus human corrections. The hand-drawn Swiss character that Eduard's model has depends on how many edited tiles accumulate over time.

### 4.9 Agent design

**Session shape.** A `LanguageModelSession` with instructions, a compact *project card* (layers, schema summaries, extents, CRS, active layout, recent warnings) and a tool set. `DynamicProfile` swaps tool subsets per phase (data / style / terrain / layout / export) so small models see 6–10 tools at a time instead of 30.

**Tools (v1, each also an App Intent):**
- Project: `list_layers`, `describe_layer`, `add_layer`, `remove_layer`, `reorder_layers`, `set_layer_visibility`, `group_layers`.
- Data: `import_file`, `search_catalog`, `fetch_dataset(bbox)`, `run_sql` (read-only by default), `create_layer_from_sql`, `geocode`, `set_projection`.
- Style: `get_style`, `set_style`, `patch_style`, `list_style_presets`, `apply_style_preset`, `configure_labels`.
- Terrain: `add_terrain_layer`, `configure_relief`.
- View/Layout: `set_view`, `zoom_to_layer`, `create_layout`, `add_layout_item`, `set_page`.
- Output: `export`, `render_preview` (returns an image the model can inspect), `get_warnings`.
- Control: `ask_user`, `read_skill`, `undo_last`.

**Permissions.** Read tools run freely. Mutating tools apply immediately but are grouped into one undoable transaction per turn and shown as diff cards. Destructive tools (delete a layer with embedded data, overwrite a file, downloads over a size threshold, SQL containing `DROP`/`DELETE`/`UPDATE`) require confirmation. The agent never gets a shell; SQL runs with DuckDB external access disabled except through the import tool.

**Models.**
- Apple `SystemLanguageModel`: default, instant, good for small edits and command-bar requests; small context (the February 2026 tooling estimates 4 096 tokens), so the project card must stay compact.
- `MLXLanguageModel` with downloaded weights, chosen by RAM tier (≤16 GB: ~4B class; 24–32 GB: ~8B class; ≥48 GB: ~27–32B class) and a multimodal model for the preview loop. Candidates must be benchmarked on our evals rather than picked from leaderboards; prefer Apache-2.0 weights.
- Optional, opt-in: Claude via Anthropic's Swift `LanguageModel` package, or `PrivateCloudComputeLanguageModel`. Clearly labeled as sending data off-device.

**Skills.** Markdown playbooks in `skills/` (relief recipes, "Swiss style" map, projection selection by extent, label conventions, color and type guidance, data source cookbooks, export checklists). The model reads them on demand via `read_skill`; a keyword router pre-injects the obviously relevant one.

**Vision loop.** `render_preview` returns a downscaled PNG of the canvas or layout; multimodal models critique and iterate ("label overlaps the coast; move it inland"). This is the feature that makes the agent useful for *cartography* rather than just data plumbing.

**Evals.** `evals/tasks/*.yaml`: prompt, fixture project, assertions (style properties, layer counts, SQL results, exported file exists and passes a perceptual check). `carto eval --provider mlx:<model>` runs them headless; CI gates on the bundled model's pass rate.

### 4.10 Data acquisition

`CatalogProvider` trait with `search(query, bbox)`, `describe(id)`, `fetch(id, bbox, options) -> ImportJob`. Providers in 1.0: Natural Earth, Overture (DuckDB `read_parquet` on the public S3 release with bbox pushdown), OSM (Overpass QL builder and raw query; `.osm.pbf` via `osmpbf` with tag filters), terrain (AWS Terrain Tiles, Copernicus DEM on AWS, USGS 3DEP via The National Map API, OpenTopography with key, swisstopo STAC), STAC generic, OGC services, ArcGIS REST, GBIF, geoBoundaries/GADM, Census TIGER, HydroSHEDS, GEBCO. Every provider records license and attribution; the layout attribution block is generated from them.

### 4.11 Export pipeline

- SVG writer: walks the display list; groups per layer with `id`/`data-layer`; features carry `data-id`; text as `<text>` with `font-family` and `textPath` where used, or as paths; images embedded or linked; numeric precision and unit (px/pt/mm) options; profile switch for Illustrator quirks.
- PDF writer: `pdf-writer` crate; vector content, embedded subset fonts, ICC profile, optional content groups per layer, document metadata; later CMYK/spot and geospatial dictionary.
- Raster: Skia CPU raster in tiles with shared label placement computed once at the export scale; 8/16-bit; DPI metadata; world file and GeoTIFF tags.
- All exports run as cancellable jobs with progress, from the UI, the CLI and the `export` tool.

---

## 5. Roadmap

Assumes 2–3 engineers with heavy AI-assisted development; durations are rough and milestones overlap. Each milestone has an exit criterion that is a demo, not a feature list.

| Milestone | Window | Deliverables | Exit criterion |
|-----------|--------|--------------|----------------|
| **M0 Foundations** | Weeks 1–6 | Repo layout; Rust workspace; UniFFI Swift package; dependency build (GDAL/PROJ/GEOS via vcpkg static; DuckDB + spatial/httpfs/parquet shipped as dylib + extension files in the bundle); Skia Metal surface in an `MTKView`; `NSDocument` package format; import GeoPackage/Shapefile/GeoJSON/GeoParquet into DuckDB; reprojection; pan/zoom; basic fill/stroke. | Open Natural Earth countries, pick a projection, style a fill and stroke, pan/zoom at 60 fps, save, quit, reopen. |
| **M1 Styling, labels, export v1** | Weeks 7–16 | Style model + inspector; rule-based symbology; SQL expressions; symbol layer stack; raster layers (GeoTIFF/COG); XYZ/PMTiles basemaps; label engine v1; SVG + PNG export; `carto-cli render`; golden-image tests. | Reproduce a reference Natural Earth world map with labels; the SVG opens in Illustrator with one group per layer and editable text. |
| **M2 Terrain** | Weeks 12–24 | DEM import/warp/mosaic; Metal node pipeline; generalization; multidirectional, local-light, sky/AO, slope shading; aerial perspective; tone; layer/mask/curve stack; hypsometric tints; contours; GeoTIFF export. Parallel R&D track: training-data generation and in-app curation tooling, U-Net training, Core ML conversion, NN node, blind-review gate. | Side-by-side with Eduard on an Alps sample judged "comparable" by two cartographers; a relief composited under vector layers exports at 300 dpi. |
| **M3 Agent v1** | Weeks 14–26 | Provider layer (System + MLX + opt-in cloud); model manager; tool registry (~25 tools); transactions and diff cards; chat panel and ⌘K bar; skills v1; `render_preview`; eval harness with 30 tasks; App Intents mirror. | ≥ 80 % pass on the eval set with the bundled 8B-class model; "make a Swiss-style relief map of the Tetons with towns and rivers labeled" works end to end from a blank project. |
| **M4 Data acquisition** | Weeks 20–30 | Catalog UI; providers listed in §4.10; download manager; license/attribution tracking; geocoding; OGC/ArcGIS/STAC clients; PostGIS read. | From an empty project, the catalog alone supplies a complete basemap (admin, water, roads, places, DEM) for any bbox in under five minutes. |
| **M5 Illustration and layout** | Weeks 24–40 | Layouts with map frames and insets; legend/scale bar/north arrow/graticule/attribution; selection and direct editing with per-feature overrides; freeze-to-art; pen and boolean tools; effects; text on path; layered PDF export; color model groundwork (CMYK/spot definitions, soft proof). | A print-ready A2 poster is produced without leaving the app, and the PDF opens in Illustrator with layers intact. |
| **M6 Beta** | Weeks 40–48 | Performance pass on large datasets; memory tiering (LLM + GPU + DuckDB on 16 GB); crash-free sessions; onboarding, sample projects, docs; Quick Look/Spotlight; Sparkle beta channel. | 50 external testers; top-20 bugs closed; perf targets in §4.7 met on an M2 MacBook Air 16 GB. |
| **M7 1.0** | Weeks 48–56 | Notarized DMG with Sparkle; website; paid-app licensing and payments live; engine tagged 1.0 under Apache-2.0. | Ship. |

Post-1.0 candidates: sandboxed Mac App Store build, CMYK/spot production workflow and geospatial PDF, iPad, plugin SDK, 3D terrain preview, web export (MapLibre style + PMTiles), collaboration.

---

## 6. Engineering practices

**Repo layout** (single monorepo, following decision 4 in §9)

```
better-cartography/
  LICENSE                 Apache-2.0; covers every directory except app/
  engine/                 Rust workspace (crates listed in §4.3); carto-ffi publishes the Swift package
  app/                    Xcode project, Swift packages, app extensions; proprietary, own LICENSE
  ml/                     relief model: data generation, curation export, training, Core ML conversion
  skills/                 agent playbooks (markdown)
  evals/                  agent eval tasks and fixtures
  deps/                   dependency build scripts (vcpkg manifest, DuckDB extension fetch, Skia binaries)
  schemas/                project and style JSON schemas
  testdata/               small fixtures; large fixtures fetched by script
  docs/                   ADRs, user docs
  PLAN.md
```

The repository directory is currently `better-gis`; renaming it to match the product is optional. Licensing inside the monorepo: the root `LICENSE` (Apache-2.0) applies to everything except `app/`, which carries its own proprietary license and per-file headers; the README states the split. The app builds the engine from the same commit, so there is no version skew day to day; engine releases are still git-tagged so external users of the engine and the CLI get stable versions. If the repo is public, the app source is visible but not open-source licensed (source-available). If that is unwanted, the alternative is a private monorepo with the engine directories mirrored to a public repo by CI on each tag.

**Testing**
- Engine: unit tests; golden-image rendering tests with a perceptual diff threshold; SVG and PDF snapshot tests; SQL tests; projection tests against PROJ reference values; label placement determinism tests; terrain GPU-vs-CPU equality tests; `criterion` benchmarks with regression gates.
- App: XCTest for document round-trips and commands; XCUITest smoke flows; snapshot tests for inspectors.
- Agent: eval suite in CI on the bundled model; weekly run across all supported models.
- Fixtures: Natural Earth, a 10 m DEM tile, an Overture bbox, a swisstopo tile, all with known licenses.

**CI**: GitHub Actions on macOS arm64 runners; cached prebuilt dependencies published as release assets from `deps/`; `cargo clippy -D warnings`, `cargo test`, `xcodebuild test`, eval gate; nightly perf run.

**Conventions**: ADRs in `docs/adr/` for every §4.2-level decision; schema versions with migration tests; `CHANGELOG.md`; conventional commits.

---

## 7. Distribution, licensing, requirements

- **Requirements:** macOS 27, Apple silicon, 16 GB RAM minimum (8 GB runs without the local MLX model), ~2 GB disk plus downloaded models and data.
- **Identifiers:** product name Better Cartography, document extension `.bcarto`, UTI `com.bettercartography.bcarto.project`, bundle id `com.bettercartography.app`; the organisation prefix `com.bettercartography` was confirmed at M0 (#5).
- **Distribution (decided):** direct download only at 1.0 (notarized DMG, Sparkle updates, Sparkle beta channel during M6). A sandboxed Mac App Store build (security-scoped bookmarks, signed extension files, no Sparkle) is a post-1.0 point release. Payments: a license-key storefront (Paddle, Lemon Squeezy or similar) chosen in M6.
- **Third-party licenses:** Skia BSD-3; DuckDB MIT; GDAL MIT; PROJ MIT; GEOS LGPL-2.1 (shipped as a dynamic library inside the bundle to keep obligations simple); MLX and `mlx-swift-lm` MIT; UniFFI MPL-2.0; model weights by model (prefer Apache-2.0); data licenses recorded per dataset and surfaced in attribution (OSM/Overture ODbL and CDLA-Permissive-2.0, Natural Earth public domain, swisstopo OGD terms).
- **Our license and business model (decided):** engine, CLI, schemas, skills, evals and `ml/` are Apache-2.0 under the root license of the monorepo; the Mac app under `app/` is a paid, proprietary product with its own license. The app's About window lists the engine and all third-party licenses.

---

## 8. Risks and mitigations

| Risk | Impact | Mitigation |
|------|--------|------------|
| GDAL/PROJ/GEOS/DuckDB build and packaging on macOS, signing, sandbox | Weeks lost in M0 | Dedicated `deps/` build with vcpkg manifest pinned; ship dylibs + extension files rather than static-link DuckDB extensions at first; spike in week 1. |
| Rust↔Swift FFI friction (Metal handles, callbacks, threading) | Slows every feature | Thin, stable UniFFI surface; engine owns threads; Swift only sends commands and receives events; prototype the drawable hand-off in M0. |
| NN relief trained on an in-house dataset may add little over the algorithmic pipeline | NN node is not a differentiator at 1.0 | Curation tooling inside the app so every reviewed tile becomes training data; include openly licensed cantonal reliefs; hard go/no-go gate at the end of M2; the algorithmic pipeline is the shipping baseline either way. |
| Local model quality on multi-step cartography tasks | Agent feels unreliable | Small tool subsets via `DynamicProfile`; structured outputs; skills; vision loop; evals as a gate; cloud models as opt-in escape hatch. |
| Memory pressure: LLM + GPU textures + DuckDB on 16 GB | Crashes, swapping | RAM-tiered model choice; terrain tiling; DuckDB memory limit per project; picture cache budgets; unload model when idle. |
| Label placement quality | Maps look amateur | Treat as its own crate with a benchmark corpus; deterministic greedy + bounded refinement; manual overrides as first-class. |
| Scope creep on "Illustrator features" | 1.0 never ships | §3.5 is the v1 list; everything else is a backlog item with a user request attached. |
| Projection edge cases (antimeridian, poles, interrupted) | Visible artifacts | Dedicated test corpus; clip in geographic space before projecting; PROJ error handling surfaced as warnings. |
| macOS 27 minimum limits early adopters | Smaller beta pool | Acceptable for a 2027 release; keep the LLM provider layer thin so a macOS 26 build could drop to a private abstraction if needed. |
| Skia Metal backend choice (Ganesh vs Graphite in `skia-safe`) | Performance ceiling | Verify in M0 which backend the crate exposes; Ganesh is sufficient for 1.0 targets. |

---

## 9. Decisions (resolved 2026-10-08)

Confirmed with the project owner. Each gets an ADR in `docs/adr/` during M0.

| # | Decision | Outcome | Consequences |
|---|----------|---------|--------------|
| 1 | Engine language | **Rust engine + Swift app** | §4.2 decision 1 stands; the UniFFI Swift package is the contract between `engine/` and `app/`. |
| 2 | Minimum macOS | **macOS 27**, Apple silicon only | The agent is built directly on the Foundation Models `LanguageModel` protocol; no legacy provider path. |
| 3 | Name and extension | **Better Cartography** (replaces the working name Better GIS), **`.bcarto`** package | Bundle id `com.bettercartography.app`, UTI `com.bettercartography.bcarto.project`; organisation prefix `com.bettercartography`, confirmed at M0 (#5). The `carto` CLI and `carto-*` crate names stay. |
| 4 | License and business model | **Open engine (Apache-2.0) + paid app**, in one monorepo | Root Apache-2.0 license covers engine, CLI, schemas, skills, evals and `ml/`; `app/` carries its own proprietary license (§6). |
| 5 | Model bundling | **Download on first run + offline installer** | Model manager with RAM tiers and checksums; Apple's system model covers the zero-download case; a DMG with weights for air-gapped installs. |
| 6 | NN relief training data | **Build our own dataset from the start** | No request to swisstopo. In-app curation tooling, openly licensed cantonal reliefs where terms allow, go/no-go gate at the end of M2 (§4.8). |
| 7 | Distribution | **Direct download first, App Store later** | 1.0 is a notarized DMG with Sparkle; a sandboxed App Store build is a post-1.0 point release; payments provider chosen in M6. |

Small follow-ups for the owner, none blocking: the organisation prefix for identifiers; the monorepo is private for now at github.com/johnymontana/better-cartography; opening the engine publicly (CI mirror or flipping visibility) is a later call; the payments provider.

---

## 10. First two weeks (M0 kickoff)

1. Register the bundle id and the `.bcarto` UTI; lay out the monorepo (engine, app, ml, skills, evals, deps, schemas) with the root and `app/` licenses; one CI pipeline that builds the engine and the app from the same commit.
2. `deps/`: build GDAL/PROJ/GEOS (vcpkg, arm64-osx static), fetch DuckDB + spatial/httpfs/parquet; link from Rust; smoke test importing a GeoPackage into DuckDB and reading a GeoTIFF.
3. Skia Metal surface rendering into an `MTKView` through UniFFI; draw projected Natural Earth polygons; pan/zoom.
4. Project package save/load with `NSDocument`.
5. Spike `MLXLanguageModel` with one tool (`list_layers`) in a `LanguageModelSession`.
6. Write ADRs for decisions 1, 2, 4, 7, 9 and 10; draft the `ml/` data-generation design (open DEM sources, tile size, conditioning inputs, in-app curation workflow).

---

## References

- Eduard — relief shading app: https://eduard.earth/
- Jenny, Heitzler, Singh, Ferreira, Boldt, Hurni. *Cartographic Relief Shading with Neural Networks*, IEEE TVCG 2020: https://arxiv.org/abs/2010.01256
- Farmakis-Serebryakova, Heitzler, Hurni. *Neural network models for adaptive multi-scale relief shading*, IJGI 2024: https://www.mdpi.com/2220-9964/13/9/326
- Apple Foundation Models updates (LanguageModel protocol, DynamicProfile, ToolCallingMode, MLXLanguageModel): https://developer.apple.com/documentation/updates/foundationmodels
- Foundation Models utilities (Apple, open source): https://github.com/apple/foundation-models-utilities
- MLX Swift LM (`MLXLanguageModel`): https://github.com/ml-explore/mlx-swift-lm
- skia-safe: https://docs.rs/crate/skia-safe/latest
- DuckDB spatial extension: https://duckdb.org/docs/current/core_extensions/spatial/overview
- DuckDB spatial GDAL notes (vector-only bundled GDAL): https://duckdb.org/docs/current/core_extensions/spatial/gdal
- UniFFI: https://mozilla.github.io/uniffi-rs/
- Overture Maps data access: https://docs.overturemaps.org/
- AWS Terrain Tiles: https://registry.opendata.aws/terrain-tiles/
