#!/usr/bin/env python3
"""Create GitHub labels, milestones and issues for the roadmap in PLAN.md.

Idempotent: existing labels are updated, milestones and issues are matched by
title and skipped. Dependencies are written as `{{dep:key}}` placeholders and
resolved to issue numbers in a second pass.

    python3 scripts/roadmap/generate_issues.py [--repo owner/name] [--dry-run]
"""
import argparse
import datetime as dt
import json
import subprocess
import sys
import time

REPO = "johnymontana/better-cartography"
START = dt.date(2026, 10, 8)  # week 1 of the roadmap


def gh(args, data=None):
    cmd = ["gh", "api"] + args
    res = subprocess.run(cmd, input=json.dumps(data) if data is not None else None,
                         capture_output=True, text=True)
    if res.returncode != 0:
        raise RuntimeError(f"gh {' '.join(args)} failed: {res.stderr.strip()}")
    return json.loads(res.stdout) if res.stdout.strip() else None


def due(week):
    return (START + dt.timedelta(days=7 * week)).strftime("%Y-%m-%dT07:00:00Z")


# ----------------------------------------------------------------------------- labels
LABELS = {
    "area:engine": ("1d76db", "Rust engine, cross-cutting"),
    "area:app": ("0e8a16", "macOS app (AppKit/SwiftUI)"),
    "area:data": ("5319e7", "DuckDB, GDAL, imports, project database"),
    "area:render": ("fbca04", "Scene building, Skia backends, display list"),
    "area:labels": ("f9d0c4", "Label placement and typography"),
    "area:terrain": ("8b4513", "DEM processing and relief shading"),
    "area:ml": ("c2e0c6", "Neural relief model and training data"),
    "area:agent": ("d93f0b", "On-device LLM agent, tools, evals"),
    "area:export": ("bfd4f2", "SVG, PDF, raster and data export"),
    "area:layout": ("fef2c0", "Layouts, map furniture, direct editing"),
    "area:catalog": ("006b75", "Data acquisition providers"),
    "area:infra": ("cccccc", "Build, CI, packaging, distribution"),
    "area:docs": ("ededed", "Documentation, ADRs, skills"),
    "type:feature": ("a2eeef", "New capability"),
    "type:spike": ("d4c5f9", "Time-boxed investigation or prototype"),
    "type:chore": ("e6e6e6", "Maintenance, tooling, housekeeping"),
    "type:epic": ("b60205", "Milestone acceptance; closes when the exit criterion is met"),
    "agent-ready": ("0e8a16", "Self-contained spec; a coding agent can start now"),
    "needs-human": ("e99695", "Needs a decision, hardware, review or account only a person has"),
}

# ----------------------------------------------------------------------------- milestones
MILESTONES = [
    ("M0 Foundations", 6,
     "Weeks 1–6. Exit: open Natural Earth countries, pick a projection, style a fill and stroke, "
     "pan/zoom at 60 fps, save, quit, reopen.\n\nDone before issues were created: monorepo layout and "
     "licenses, Rust workspace (core/data/render/labels/terrain/session/ffi/cli), DuckDB + spatial imports, "
     "GDAL access, Skia CPU raster backend, `carto` CLI, NSDocument package with database working copy, "
     "layer sidebar, trackpad pan/zoom over a CPU-rendered preview, vcpkg static GDAL/PROJ/GEOS, ADRs 0001–0008, CI."),
    ("M1 Styling, labels, export v1", 16,
     "Weeks 7–16. Exit: reproduce a reference Natural Earth world map with labels; the SVG opens in "
     "Illustrator with one group per layer and editable text."),
    ("M2 Terrain", 24,
     "Weeks 12–24. Exit: side-by-side with Eduard on an Alps sample judged comparable by two cartographers; "
     "a relief composited under vector layers exports at 300 dpi."),
    ("M3 Agent v1", 26,
     "Weeks 14–26. Exit: ≥ 80 % pass on the 30-task eval set with the bundled 8B-class model; "
     "\"make a Swiss-style relief map of the Tetons with towns and rivers labeled\" works from a blank project."),
    ("M4 Data acquisition", 30,
     "Weeks 20–30. Exit: from an empty project the catalog alone supplies a complete basemap "
     "(admin, water, roads, places, DEM) for any bbox in under five minutes."),
    ("M5 Illustration and layout", 40,
     "Weeks 24–40. Exit: a print-ready A2 poster is produced without leaving the app, and the PDF opens "
     "in Illustrator with layers intact."),
    ("M6 Beta", 48,
     "Weeks 40–48. Exit: 50 external testers, top-20 bugs closed, performance targets in PLAN.md §4.7 met "
     "on an M2 MacBook Air 16 GB."),
    ("M7 1.0", 56,
     "Weeks 48–56. Exit: notarized DMG with Sparkle shipped; paid-app licensing live; engine tagged 1.0."),
    ("Post-1.0", None,
     "Candidates after 1.0, in no order: Mac App Store build, CMYK/spot workflow, geospatial PDF, iPad, "
     "plugin SDK, 3D terrain preview, web export, collaboration."),
]


# ----------------------------------------------------------------------------- issues
def body(tasks, acceptance, context="", pointers=(), deps=(), plan=""):
    out = []
    if plan:
        out.append(f"**Plan:** {plan}\n")
    if context.strip():
        out.append("## Context\n" + context.strip() + "\n")
    out.append("## Tasks\n" + "\n".join(f"- [ ] {t}" for t in tasks) + "\n")
    out.append("## Acceptance\n" + "\n".join(f"- {a}" for a in acceptance) + "\n")
    if pointers:
        out.append("## Pointers\n" + "\n".join(f"- {p}" for p in pointers) + "\n")
    if deps:
        out.append("## Depends on\n" + "\n".join("- {{dep:%s}}" % d for d in deps) + "\n")
    return "\n".join(out)


ISSUES = []


def I(key, milestone, title, labels, **kw):
    ISSUES.append(dict(key=key, milestone=milestone, title=title, labels=labels, body=body(**kw)))


M0, M1, M2, M3, M4, M5, M6, M7, POST = [m[0] for m in MILESTONES]

# ---------------------------------------------------------------- M0
I("m0-metal-canvas", M0, "Metal canvas: render the scene straight into the MTKView drawable",
  ["area:render", "area:app", "type:feature", "agent-ready"],
  plan="PLAN.md §4.7, §10 item 3; ADR 0002",
  context="""The canvas currently shows a PNG the engine renders on the CPU (`Engine.render_png`) and
re-renders per gesture. The M0 target is the engine drawing with Skia's Metal (Ganesh) backend into
the view's drawable every frame, which is also the foundation for the 60 fps pan/zoom target.""",
  tasks=[
      "Add `carto-render::metal`: create a `skia_safe::gpu::DirectContext` from raw `MTLDevice`/`MTLCommandQueue` pointers and a `BackendRenderTarget` from a drawable `MTLTexture`; draw the display list onto it (reuse `raster.rs` drawing code via a shared `draw_group`).",
      "Expose `Engine.render_into_texture(device: u64, queue: u64, texture: u64, width, height, scale)` in `carto-ffi`; the scene is built once per viewport change and cached (see the picture-cache issue in M1 for the full design).",
      "Replace `MapCanvasView` with an `MTKView` subclass; drive it from a renderer delegate that calls the engine on the main thread; keep gestures and `ViewExtent` logic in `MapCanvasViewController`.",
      "Keep `render_png` for previews, Quick Look and the agent.",
      "Measure frame time on Natural Earth 110m (4 layers) and record it in `docs/m0-kickoff.md`.",
  ],
  acceptance=[
      "Pan and pinch on the Natural Earth demo run at 60 fps on an M-series Mac, no visible bitmap scaling.",
      "`cargo test` and the app build stay green; `render_png` output is pixel-identical to before.",
  ],
  pointers=["`engine/crates/carto-render/src/raster.rs`, `scene.rs`", "`engine/crates/carto-ffi/src/lib.rs`",
            "`app/Sources/Canvas/MapCanvasView.swift`, `MapCanvasViewController.swift`",
            "skia-safe 0.153 `gpu::mtl` module (features `metal`, `ganesh` already enabled)"])

I("m0-projection-menu", M0, "Projection menu: switch the map CRS from the app",
  ["area:app", "area:engine", "type:feature", "agent-ready"],
  plan="PLAN.md §3.2, §10 M0 exit criterion",
  context="""The M0 exit criterion includes picking a projection. `Session::set_crs` exists and the CLI exposes
`--crs`; the app has no way to change it yet.""",
  tasks=[
      "Expose `set_crs(auth_string)` and `crs()` through `carto-ffi` (as a `SetCrs` command so it is undoable; add the command to `carto-core::command`).",
      "Add a **Map › Projection** submenu with Web Mercator (EPSG:3857), Equal Earth (EPSG:8857), WGS 84 (EPSG:4326), Robinson (ESRI:54030) and a “Custom…” sheet accepting an EPSG code or PROJ string.",
      "After a CRS change call `zoom_to_all` so the view stays meaningful; refresh `DocumentState`.",
  ],
  acceptance=["Switching between Mercator and Equal Earth re-renders correctly and is undoable with ⌘Z.",
              "Invalid CRS strings show an error sheet instead of leaving the project in a bad state."],
  pointers=["`engine/crates/carto-session/src/lib.rs` (`set_crs`)", "`app/Sources/App/MainMenu.swift`"])

I("m0-minimal-style-ui", M0, "Minimal style controls: fill and stroke of the selected layer",
  ["area:app", "area:engine", "type:feature", "agent-ready"],
  plan="PLAN.md §3.2, §10 M0 exit criterion",
  context="""The M0 exit criterion includes styling a fill and stroke from the app. Styles are editable JSON in the
engine but the sidebar only lists layers.""",
  tasks=[
      "Add `get_style(layer_id) -> String` and `set_style(layer_id, json)` to `carto-ffi`, backed by a `SetStyle` command (undoable).",
      "Add a selection to `DocumentState` and a small SwiftUI inspector under the layer list: fill colour, stroke colour, stroke width, visible when the selected layer's first rule has constant values.",
      "Debounce colour-picker changes so the engine is not hit on every drag tick.",
  ],
  acceptance=["Changing the fill colour of Countries re-renders within a frame and survives save/reopen.",
              "Undo restores the previous style."],
  pointers=["`engine/crates/carto-core/src/style.rs`", "`app/Sources/Inspectors/LayerListView.swift`"])

I("m0-fm-spike", M0, "Spike: Foundation Models session with one engine tool (MLXLanguageModel)",
  ["area:agent", "type:spike", "needs-human"],
  plan="PLAN.md §4.9, §10 item 5; ADR 0004",
  context="""Prove the agent architecture end to end on a macOS 27 machine: a `LanguageModelSession` over
`MLXLanguageModel` that can call a `ListLayersTool` wrapping `Engine.listLayers()`. Blocked on hardware:
the current development Mac runs macOS 26.7.""",
  tasks=[
      "Raise `MACOSX_DEPLOYMENT_TARGET` to 27.0 in `app/project.yml` and `engine/.cargo/config.toml`.",
      "Add `mlx-swift-lm` as a package dependency; download a small instruct model (4B class, 4-bit) into Application Support on first run.",
      "Implement `ListLayersTool: Tool` with a `@Generable` output and run the prompt “What layers are in this map?”.",
      "Record model size, download time, first-token latency and whether the tool call parsed, in `docs/adr/0004-…` as an addendum.",
  ],
  acceptance=["Transcript shows the tool invocation and a correct answer against a project with three layers.",
              "Same session works with `SystemLanguageModel` by swapping the model argument."],
  pointers=["Apple Foundation Models updates (June 2026): `LanguageModel` protocol, `MLXLanguageModel` in ml-explore/mlx-swift-lm"])

I("m0-org-prefix", M0, "Confirm the organisation identifier prefix and apply it",
  ["area:app", "type:chore", "needs-human"],
  plan="PLAN.md §9 follow-ups",
  context="""`com.bettercartography` is a placeholder in the bundle id, UTI and document type. It must be final before
the first external build because changing a UTI later breaks document associations.""",
  tasks=["Decide the prefix (reverse-DNS of a domain you control).",
         "Replace it in `app/project.yml` (bundleIdPrefix, PRODUCT_BUNDLE_IDENTIFIER, UTTypeIdentifier, LSItemContentTypes), `app/Sources/Document/MapDocument.swift` and `PLAN.md` §7.",
         "Regenerate the project and verify double-clicking a `.bcarto` opens the app."],
  acceptance=["No occurrence of `com.bettercartography` remains outside the changelog."])

I("m0-ci-green", M0, "Make the GitHub Actions workflow green on the hosted runners",
  ["area:infra", "type:chore", "agent-ready"],
  plan="PLAN.md §6",
  context="""`.github/workflows/ci.yml` has never run. It needs Xcode 27 on the runner image, Homebrew GDAL, and the
Rust cache to make the DuckDB build tolerable.""",
  tasks=["Push and watch the first run; fix the Xcode selection step (`macos-latest` image may name Xcode differently).",
         "Cache `engine/target` with `Swatinem/rust-cache`; confirm the second run of the engine job is under 10 minutes.",
         "Upload the rendered `demo.png` from a CLI smoke step as a workflow artifact for visual diffing."],
  acceptance=["Both jobs green on `main`; the engine job completes in under 10 minutes from cache."])

I("m0-accept", M0, "M0 acceptance: open Natural Earth, pick a projection, style, pan/zoom at 60 fps, save and reopen",
  ["type:epic", "area:engine", "area:app"],
  plan="PLAN.md §5 M0",
  context="Tracks the M0 exit criterion. Close when every step below works in the app on a clean clone.",
  tasks=["Open `ne_110m_admin_0_countries.geojson` via File › Import Data",
         "Switch the projection to Equal Earth", "Change fill and stroke of the layer",
         "Pan and pinch at 60 fps", "Save as `.bcarto`, quit, reopen: layers, style and view are intact"],
  acceptance=["All five steps verified by a second person on a different Mac."],
  deps=["m0-metal-canvas", "m0-projection-menu", "m0-minimal-style-ui"])

# ---------------------------------------------------------------- M1
I("m1-style-sql", M1, "Compile styles to SQL: data-driven properties evaluated by DuckDB",
  ["area:render", "area:data", "type:feature", "agent-ready"],
  plan="PLAN.md §4.6; ADR 0003",
  context="""`Expr::Sql` values are parsed but ignored (`scene.rs` falls back to defaults). The design is one vectorized
query per layer: `SELECT rowid, geom, <expr> AS fill_color, <expr> AS stroke_width … WHERE <filter>`.""",
  tasks=[
      "Add a style compiler in `carto-render` (or a new `carto-style` module in `carto-core`) that turns a `Rule` into a SELECT with one column per symbol-layer property; constants become literals.",
      "Define the SQL surface for colours (hex strings) and numbers; add SQL macros `interpolate_linear`, `step`, `color_ramp(name, t)`, `size_by_scale` registered on connection open.",
      "Bind `scale_denominator` and viewport bbox as parameters so expressions can depend on scale.",
      "Evaluate per feature in `scene.rs`; invalid expressions produce a layer warning, not a render failure.",
      "Tests: a graduated fill by `POP_EST` on Natural Earth produces distinct colours; golden image.",
  ],
  acceptance=["`{\"sql\": \"color_ramp('viridis', POP_EST / 1.4e9)\"}` as a fill colour renders a ramp.",
              "One query per layer per render (check with DuckDB's profiler in a test)."],
  pointers=["`engine/crates/carto-core/src/style.rs`", "`engine/crates/carto-render/src/scene.rs`", "`engine/crates/carto-data/src/db.rs`"])

I("m1-rules-scale", M1, "Rule filters, scale ranges and multiple rules per layer",
  ["area:render", "type:feature"],
  plan="PLAN.md §3.2, §4.6",
  context="Only the first rule of a style is used today; filters and min/max scale are ignored.",
  tasks=["Evaluate every rule whose scale range contains the current scale denominator; apply `filter` as a WHERE fragment.",
         "Symbol levels: draw all rules' strokes under all fills when `symbol_levels` is set on the layer (casing).",
         "Tests for rule selection at three scales and for filter + scale combined."],
  acceptance=["A roads style with casing + fill + a `highway='motorway'` rule renders in the right order at three zoom levels."],
  deps=["m1-style-sql"])

I("m1-render-cache", M1, "Render thread, per-layer picture cache and progressive rendering",
  ["area:render", "type:feature"],
  plan="PLAN.md §4.7 performance targets",
  context="""Every viewport change rebuilds every layer synchronously. Target: 60 fps pan/zoom with ~2 M vertices
visible and first paint of a 1 GB GeoParquet layer under 2 s after import.""",
  tasks=["Move scene building to a dedicated render thread with a rayon pool per layer; the FFI returns immediately and signals completion via callback.",
         "Record each layer's display list as a Skia picture keyed by (extent, scale bucket, style hash, data version); reuse scaled pictures while a fresh one computes.",
         "Viewport bbox pushdown in the layer query (`ST_Intersects` with the R-tree index) and a vertex budget per layer.",
         "Benchmarks with `criterion` and a perf gate in CI (regression > 20 % fails)."],
  acceptance=["Natural Earth 10m countries + rivers + places pans at 60 fps; a cold render of a 1 M-feature GeoParquet shows a first frame within 2 s."],
  pointers=["`engine/crates/carto-render/src/scene.rs`"], deps=["m0-metal-canvas"])

I("m1-generalization", M1, "Scale-dependent generalization of vector geometry",
  ["area:render", "area:data", "type:feature"],
  plan="PLAN.md §3.2",
  context="Full-resolution geometry is sent to the renderer at every scale.",
  tasks=["Simplify per scale bucket in SQL (`ST_SimplifyPreserveTopology` with tolerance = k × map units per pixel) and cache the result per bucket.",
         "Optionally smooth lines (Chaikin) as a style option for small-scale maps.",
         "Tests: vertex count drops ≥ 80 % at world scale with no visible artifacts in the golden image."],
  acceptance=["World-scale render of 10m countries is under 50 ms on the render thread."], deps=["m1-render-cache"])

I("m1-proj-clipping", M1, "General projection-domain clipping and antimeridian handling",
  ["area:data", "area:render", "type:feature"],
  plan="PLAN.md §3.2 and §8 (projection edge cases)",
  context="""Only geographic→Mercator sources are clipped (to ±85.05°), by a hard-coded envelope in `db.rs`. Other
projections (azimuthal, conic, interrupted) need clipping to their valid domain, and polygons crossing the
antimeridian need splitting.""",
  tasks=["Derive each target CRS's area of use and valid latitude range from PROJ (`proj_get_area_of_use`) via the `proj` crate or GDAL's OSR.",
         "Clip in geographic space before `ST_Transform`; split at the antimeridian; drop degenerate pieces.",
         "Test corpus: Mercator, Equal Earth, LAEA centred on Europe, polar stereographic, Robinson; golden images and no non-finite coordinates."],
  acceptance=["Natural Earth renders correctly in all five projections of the corpus with no artifacts at the edges."],
  pointers=["`engine/crates/carto-data/src/db.rs` (`clip_envelope`, `transform_expr`)"])

I("m1-symbol-layers", M1, "Complete the symbol layer set: hatch/pattern fills, SVG markers, offsets, arrows, gradients",
  ["area:render", "type:feature"],
  plan="PLAN.md §3.2",
  context="Symbols support fill, stroke (with dash) and circle/square/triangle markers only.",
  tasks=["Add `Hatch`, `Pattern` (raster/SVG tile), `SvgMarker`, line `offset`, `arrow` heads, linear/radial `Gradient` fills to `SymbolLayer`, the display list (`Paint` variants) and the raster backend.",
         "Marker rotation by expression; marker placement along lines (interval) and at polygon centroids.",
         "Knockouts: a `knockout` symbol layer that erases underlying layers (needed for label halos over lines).",
         "Golden-image tests per symbol layer."],
  acceptance=["A railway style (casing + dashed inner + perpendicular ticks) and a gradient-filled lake render correctly."],
  deps=["m1-style-sql"])

I("m1-style-inspector", M1, "Style inspector: symbol layer stack, rule editor, SQL expression field",
  ["area:app", "type:feature"],
  plan="PLAN.md §4.4 Inspectors",
  context="Replaces the minimal M0 fill/stroke controls with the real editor.",
  tasks=["SwiftUI inspector bound to the layer's style JSON through `get_style`/`set_style`: reorderable symbol-layer stack, per-layer controls, rule list with filter/scale fields.",
         "Expression field with completion from the layer schema (`describe_layer`) and inline validation (run `EXPLAIN` through the engine).",
         "Every change is one undo step; drags coalesce."],
  acceptance=["A categorized style (one rule per continent) can be built entirely in the UI in under two minutes."],
  deps=["m1-style-sql", "m1-rules-scale", "m0-minimal-style-ui"])

I("m1-layer-tree", M1, "Layer tree: drag reorder, groups, opacity, blend modes, scale ranges, lock",
  ["area:app", "area:engine", "type:feature"],
  plan="PLAN.md §3.2",
  tasks=["Engine commands: `MoveLayer`, `GroupLayers`, `UngroupLayers`, `SetLayerOpacity`, `SetLayerBlend`, `SetLayerScaleRange`, `SetLayerLocked`; expose via FFI/CLI.",
         "Outline-style SwiftUI tree with drag and drop (including into/out of groups), context menu, inline rename.",
         "Blend mode and opacity apply at the group level in the display list (already supported by `Group`)."],
  acceptance=["Reordering 20 layers with nested groups stays in sync between the tree, the canvas and `carto layers`."],
  context="The sidebar is a flat list with visibility toggles.")

I("m1-attribute-table", M1, "Attribute table and SQL field calculator",
  ["area:app", "area:data", "type:feature"],
  plan="PLAN.md §3.1",
  context="Users need to see and derive attributes; the agent's `run_sql` tool shares the same engine.",
  tasks=["Paged attribute view over `query_json` with sorting and filtering; selection syncs with the canvas (feature ids).",
         "Field calculator: `ALTER TABLE … ADD COLUMN` + `UPDATE … SET` from a SQL expression, as an undoable command (store the inverse as a column drop).",
         "Join UI: join a CSV/Parquet table by key into a view the style can reference."],
  acceptance=["Add a `density` column from `POP_EST / ST_Area(geom)` and style by it without leaving the app."],
  deps=["m1-style-sql"])

I("m1-raster-layers", M1, "Raster layers: GeoTIFF/COG through GDAL with colorizer v1",
  ["area:data", "area:render", "type:feature"],
  plan="PLAN.md §3.2 raster styling",
  context="`LayerKind::Raster` exists in the model but is not read or drawn.",
  tasks=["`carto-data::raster`: read a window of a GDAL dataset (incl. `/vsicurl/` COGs) resampled to the viewport, using overviews; cache by extent/resolution.",
         "Warp to the map CRS with GDAL's warper when CRSs differ.",
         "Single-band colorizer (ramp, min/max, nodata transparency) and RGB display with levels; emit `ImageItem`s.",
         "`carto add` accepts rasters; tests on a small GeoTIFF fixture."],
  acceptance=["A 1 GB COG over HTTP pans at interactive speed using overviews; a DEM shows a hypsometric ramp."],
  deps=["m1-render-cache"])

I("m1-tiles", M1, "Tile sources: XYZ raster, PMTiles and MVT vector tiles",
  ["area:data", "area:render", "type:feature"],
  plan="PLAN.md §3.1 services",
  tasks=["`TileSource` layer kind: URL template or PMTiles file/URL; disk cache under the package `cache/`.",
         "Raster tiles → `ImageItem`s per tile; MVT decode (`mvt`/`geozero`) → features rendered with the normal style path (source-layer selection in the style).",
         "Attribution text carried into the layout attribution block (M4/M5)."],
  acceptance=["OpenFreeMap PMTiles basemap renders under Natural Earth overlays with correct alignment at three zooms."],
  context="Basemaps and vector tiles are the quickest way to a complete map.",
  deps=["m1-render-cache"])

I("m1-text-rendering", M1, "Text in the display list: fonts, halos, text on path",
  ["area:labels", "area:render", "type:feature", "agent-ready"],
  plan="PLAN.md §3.3",
  context="`TextItem` draws a string with the default typeface only.",
  tasks=["`TextItem` gains font family/weight/style/size, tracking, halo (colour, width), alignment and an optional path for text-on-path.",
         "Shape with Skia `textlayout` (SkParagraph) using the system font manager so any installed font (incl. variable fonts) works; OpenType features via `FontFeature`s.",
         "Halo as a stroked glyph pass under the fill; text on path via glyph placement along the display-list path.",
         "Golden tests for halo, curved text and a variable font axis."],
  acceptance=["“Mediterranean Sea” renders curved along a line with a white halo, in a user-chosen font."],
  pointers=["`engine/crates/carto-render/src/raster.rs` (`draw_text`)", "`engine/crates/carto-core/src/display_list.rs`"])

I("m1-label-engine", M1, "Label engine v1: candidates, obstacles, collision, priorities",
  ["area:labels", "type:feature"],
  plan="PLAN.md §3.3, §4.3 carto-labels",
  context="`carto-labels` has a greedy placer with R-tree collision; candidate generation does not exist.",
  tasks=["Candidate generation: point labels (8 offsets + leader line option), line labels (curved along the path, repeat spacing, upright), polygon labels (pole of inaccessibility via `polylabel`, follow-shape option).",
         "Obstacles from symbol geometry (markers, line casings) and from other layers flagged as obstacles.",
         "Priority and bounded-time refinement (annealing) after the greedy pass; deterministic output.",
         "Label symbol layer in the style model (field/expression, font, halo, placement options); integrate as a global pass in `build_scene`.",
         "Benchmark: 5 000 candidates placed in under 100 ms."],
  acceptance=["Natural Earth countries + places + rivers labelled without overlaps at world and continent scales."],
  deps=["m1-text-rendering", "m1-style-sql"])

I("m1-label-overrides", M1, "Manual label overrides per feature (move, rotate, hide, edit text)",
  ["area:labels", "area:app", "type:feature"],
  plan="PLAN.md §3.3",
  context="Overrides keep data live while allowing hand placement; they are also what the agent's label tool edits.",
  tasks=["`LabelOverride { feature, position, rotation, hidden, text }` stored on the layer, keyed by feature id, as undoable commands.",
         "Canvas interaction: select a label, drag to move, rotate handle, context menu to hide/reset.",
         "Overrides win over automatic placement and become obstacles for other labels."],
  acceptance=["Move “France” into the sea with a leader line; it stays there after a re-render and after save/reopen."],
  deps=["m1-label-engine"])

I("m1-svg-export", M1, "SVG writer: structured, layer-grouped, Illustrator-friendly",
  ["area:export", "type:feature", "agent-ready"],
  plan="PLAN.md §3.6, §4.11; ADR 0002",
  context="The display list is the only input. Skia's SVG canvas is not used because the output must carry layer groups, ids and real text.",
  tasks=["`carto-render::svg`: walk the display list; `<g id=… data-layer=…>` per group, `data-id` per feature, paths with fill/stroke/dash, blend modes via `mix-blend-mode`, opacity, clip paths.",
         "Text as `<text>`/`<textPath>` with font-family, or outlined (option); images embedded as base64 PNG or linked.",
         "Precision and unit options (px, pt, mm); viewBox from the page size; an “Illustrator profile” that avoids features AI ignores.",
         "`carto export --format svg`; snapshot tests comparing normalized SVG."],
  acceptance=["The Natural Earth demo exported to SVG opens in Illustrator with one group per layer and editable text."],
  pointers=["`engine/crates/carto-core/src/display_list.rs`"])

I("m1-raster-export", M1, "PNG/TIFF export at any DPI with tiled rendering and georeferencing",
  ["area:export", "type:feature"],
  plan="PLAN.md §3.6",
  tasks=["Export job: target size/DPI, tiled CPU render with the label pass computed once at the export scale, stitch to PNG/JPEG/TIFF (8/16-bit, LZW/ZIP).",
         "World file and GeoTIFF tags for georeferenced output; transparent background option.",
         "Progress and cancellation through the FFI; `carto render` grows `--dpi`/`--format`.",
         "Test: a 30 000 × 20 000 export completes with bounded memory."],
  acceptance=["300-dpi A1 export of the demo finishes in under 60 s and matches the screen rendering."],
  context="Large exports must not allocate a single giant surface.", deps=["m1-label-engine"])

I("m1-export-ui", M1, "Export sheet in the app",
  ["area:app", "type:feature"],
  plan="PLAN.md §3.6", context="Front end for the SVG and raster export jobs.",
  tasks=["Export sheet: format, size/DPI or scale, extent (view/layers/custom), background, SVG options; progress with cancel.",
         "Copy as SVG/PDF to the clipboard; Share sheet for the result."],
  acceptance=["Export the demo to SVG and to a 300-dpi PNG from the UI with progress shown."],
  deps=["m1-svg-export", "m1-raster-export"])

I("m1-golden-tests", M1, "Golden-image and SVG snapshot test harness",
  ["area:infra", "area:render", "type:chore", "agent-ready"],
  plan="PLAN.md §6 Testing",
  context="Rendering regressions must be caught automatically; the raster backend is the regression net for every backend (ADR 0002).",
  tasks=["`engine/tests/golden/`: scenes built from small fixtures rendered to PNG and compared with a perceptual metric (e.g. DSSIM) under a threshold; `UPDATE_GOLDEN=1` regenerates.",
         "Normalized-SVG snapshots for the SVG writer.",
         "CI uploads diffs as artifacts on failure."],
  acceptance=["A one-pixel stroke-width change fails the suite; antialiasing noise does not."])

I("m1-projection-picker", M1, "Projection picker with live preview and suggestions",
  ["area:app", "type:feature"],
  plan="PLAN.md §3.2", context="Replaces the fixed M0 projection menu.",
  tasks=["Searchable list of EPSG/ESRI CRSs (from PROJ's database), favourites, custom parameters (centre, standard parallels).",
         "Live thumbnail preview of the current map in the candidate CRS.",
         "“Suggest” button: rules from `skills/projection-selection.md` applied to the layers' extent."],
  acceptance=["Pick LAEA centred on the data in three clicks; the suggestion for a Switzerland extent is LV95."],
  deps=["m0-projection-menu", "m1-proj-clipping"])

I("m1-style-library", M1, "Style library: presets, swatches, colour ramps",
  ["area:app", "area:engine", "type:feature"],
  plan="PLAN.md §3.2", context="Opinionated defaults are a product principle; presets are also what the agent's `apply_style_preset` uses.",
  tasks=["Bundled colour ramps (ColorBrewer, Viridis family, cartographic hypsometric sets) and swatches as JSON in `assets/`; `color_ramp()` SQL macro reads them.",
         "Style presets per geometry type (water, roads, admin, places) and a preset picker in the inspector; export/import `.json`.",
         "Default styles on import pick a preset from the layer name/schema (rivers, lakes, places…)."],
  acceptance=["Importing `ne_110m_rivers_lake_centerlines` yields a blue river style without manual work."],
  deps=["m1-style-sql"])

I("m1-accept", M1, "M1 acceptance: reference Natural Earth world map with labels; SVG opens in Illustrator",
  ["type:epic", "area:render", "area:labels", "area:export"],
  plan="PLAN.md §5 M1", context="Tracks the M1 exit criterion.",
  tasks=["Rebuild the reference map (countries by region, rivers, lakes, places with labels, graticule optional) from a style preset.",
         "Export SVG; open in Illustrator: one group per layer, editable text, correct colours.",
         "Golden image of the reference map committed."],
  acceptance=["Verified by a cartographer on Illustrator 2026."],
  deps=["m1-label-engine", "m1-svg-export", "m1-style-inspector", "m1-layer-tree", "m1-export-ui"])

# ---------------------------------------------------------------- M2
I("m2-dem-import", M2, "DEM import: GDAL rasters, terrain tiles, mosaic, warp, void fill",
  ["area:terrain", "area:data", "type:feature", "agent-ready"],
  plan="PLAN.md §3.4, §4.8",
  context="`carto-terrain::Grid` exists; nothing loads real DEMs into it.",
  tasks=["Read any GDAL raster band into `Grid` with nodata → NaN; mosaic multiple files; warp to the map CRS at a chosen resolution (GDAL warper, cubic).",
         "Decode Terrarium and Mapbox Terrain-RGB PNG tiles into elevation.",
         "Void filling (IDW over small holes) and unit conversion (feet → metres).",
         "Tile the grid with overlap for processing; `carto terrain info` prints stats."],
  acceptance=["A Copernicus GLO-30 COG window and an AWS Terrain Tiles mosaic both load into a `Grid` with correct values at known points."],
  pointers=["`engine/crates/carto-terrain/src/lib.rs`", "`engine/crates/carto-data/src/raster.rs`"])

I("m2-compute-framework", M2, "Terrain node graph executor with Metal kernels and CPU parity",
  ["area:terrain", "type:feature"],
  plan="PLAN.md §4.8",
  context="Each node needs a Metal compute kernel and a CPU implementation that agree within tolerance.",
  tasks=["Executor over `TerrainPipeline` nodes: tiled with overlap sized to the largest kernel radius; float textures; CPU fallback when GPU memory is tight.",
         "MSL kernels compiled into a `.metallib` shipped with the engine; invoked via the `metal` crate from Rust.",
         "Parity tests: every node's GPU output matches CPU within 1e-4 on synthetic DEMs."],
  acceptance=["A 10 000 × 10 000 DEM runs the classic pipeline on GPU in under 1 s and matches CPU."],
  deps=["m2-dem-import"])

I("m2-shading-nodes", M2, "Shading nodes: multidirectional (Mark 1992), local light adjustment, sky/AO, slope",
  ["area:terrain", "type:feature", "agent-ready"],
  plan="PLAN.md §3.4",
  context="CPU Lambertian hillshade and an equal-weight multidirectional blend exist; the rest of the algorithmic set is missing.",
  tasks=["Replace the equal-weight blend with Mark's aspect-dependent weighting.",
         "Local light-direction adjustment (Brassel 1974 style) driven by ridge/valley orientation.",
         "Sky-view factor / horizon-based ambient occlusion with configurable ray count.",
         "Slope shading and a `Combine` node with weights; CPU first, GPU kernels via the framework issue.",
         "Tests against reference images from GDAL `gdaldem` where applicable."],
  acceptance=["Alps sample shaded with multidirectional + AO looks comparable to GDAL's `-multidirectional` plus Eduard's classic mode."],
  pointers=["`engine/crates/carto-terrain/src/hillshade.rs`"])

I("m2-generalization-nodes", M2, "Generalization nodes: Gaussian, bilateral, curvature-aware, multi-scale",
  ["area:terrain", "type:feature"],
  plan="PLAN.md §3.4", context="Detail removal before shading is what makes small-scale relief readable (Eduard's “Generalization”).",
  tasks=["Gaussian and bilateral filters with radius in cells; curvature-aware smoothing that keeps ridgelines.",
         "Multi-scale blend: shading computed at two generalization levels and mixed by map scale.",
         "Parity tests and a visual test at 1:25k vs 1:500k."],
  acceptance=["At 1:500k the Alps show major ranges without micro-noise; ridgelines remain crisp."],
  deps=["m2-compute-framework"])

I("m2-tone-compose", M2, "Tone and composition: aerial perspective, curves, blend stack, masks, hypsometric tints",
  ["area:terrain", "area:render", "type:feature"],
  plan="PLAN.md §3.4", context="Eduard's layers/masks/curves stack and aerial perspective, in our node model.",
  tasks=["Aerial perspective (elevation-weighted contrast/brightness), curves/levels, clamp, blur/sharpen nodes.",
         "Blend stack with opacity and blend modes; masks from elevation/slope/aspect ranges and from vector layers.",
         "Hypsometric tint node with editable ramps and bathymetry below zero.",
         "Terrain layer output as a float RGBA texture for the compositor and as `ImageItem` for exports."],
  acceptance=["Reproduce a Swiss-style tinted relief: shading × tints, lakes masked flat."],
  deps=["m2-shading-nodes", "m2-generalization-nodes"])

I("m2-contours", M2, "Contours and derived vectors from DEMs",
  ["area:terrain", "area:data", "type:feature"],
  plan="PLAN.md §3.4",
  tasks=["Marching-squares contours at an interval with index contours; smoothing option; output as a table in the project database.",
         "Slope/aspect class polygons; ridgeline extraction (optional).",
         "`carto terrain contours`."],
  acceptance=["100 m contours of the Alps sample as a styled vector layer with labels along lines."],
  context="Contours are a vector layer like any other so labels and styles apply.", deps=["m2-dem-import", "m1-label-engine"])

I("m2-terrain-render", M2, "Terrain layer in the scene builder and compositor; GeoTIFF export",
  ["area:terrain", "area:render", "area:export", "type:feature"],
  plan="PLAN.md §3.4, §4.7",
  tasks=["`LayerKind::Terrain` → run the pipeline for the viewport (cached by extent/resolution/pipeline hash) → composite under/over vector layers with blend modes.",
         "Export shaded relief as GeoTIFF (georeferenced) and include it in SVG/PDF/raster exports as an embedded image."],
  acceptance=["Relief composited under Natural Earth exports at 300 dpi and as a GeoTIFF that opens in QGIS aligned."],
  context="Connects the terrain pipeline to the map.", deps=["m2-tone-compose", "m1-raster-export"])

I("m2-terrain-ui", M2, "Terrain inspector: node editor with live preview",
  ["area:app", "area:terrain", "type:feature"],
  plan="PLAN.md §4.4",
  tasks=["SwiftUI node list editor (add/remove/reorder nodes, per-node controls, presets: Classic, Swiss, Multidirectional + AO).",
         "Light direction widget with map-rotation awareness; curves editor.",
         "Live preview region re-rendered on parameter change with debouncing."],
  acceptance=["Dial in a relief on the Alps sample in under five minutes without touching JSON."],
  context="Front end for the terrain pipeline.", deps=["m2-terrain-render"])

I("m2-ml-dataset", M2, "Relief training dataset: generation tooling and in-app curation export",
  ["area:ml", "area:terrain", "type:feature"],
  plan="ml/docs/data-generation-design.md; ADR 0005",
  context="Tier 1 (curated algorithmic ground truth), tier 2 (cartographer edits exported from the app), tier 3 (licensed hand-made reliefs).",
  tasks=["`ml/data_gen/`: tile open DEMs (swissALTI3D, GLO-30, 3DEP) at three scale classes; render tier-1 targets with per-region presets; write (elevation, target, metadata) triples.",
         "App: “Export curated tile” from the terrain inspector writes tier-2 triples; brush retouch tool for shading (minimal).",
         "`ml/data/LICENSES.md` workflow for tier 3; ingestion script with georeference alignment."],
  acceptance=["≥ 5 000 tier-1 tiles and ≥ 50 edited tier-2 tiles exist with metadata; license check recorded."],
  deps=["m2-tone-compose"])

I("m2-ml-train", M2, "Train the relief U-Net and convert to Core ML",
  ["area:ml", "type:feature"],
  plan="ml/docs/data-generation-design.md",
  tasks=["PyTorch U-Net (5 levels, 32 base channels), L1 + MS-SSIM, augmentation rules from the design doc, tier weights 1/3/3.",
         "Validation on held-out regions; report metrics and sample grids.",
         "`coremltools` conversion, fp16, ANE throughput test; model card in `ml/`."],
  acceptance=["Validation SSIM beats the best algorithmic baseline on tier-2 targets; Core ML model under 50 MB."],
  context="Needs the dataset issue and a GPU box or an M-series Mac with enough memory.", deps=["m2-ml-dataset"])

I("m2-nn-node", M2, "Neural shading node via Core ML and the blind-review gate",
  ["area:ml", "area:terrain", "area:app", "type:feature", "needs-human"],
  plan="PLAN.md §4.8; ADR 0005",
  tasks=["`TerrainNode::Neural` executed through a UniFFI host callback that runs the Core ML model on tiles with overlap.",
         "Blind review: twelve unseen tiles, two cartographers, NN vs best algorithmic; record results in an ADR addendum.",
         "Ship behind a feature flag unless the review is a win or tie."],
  acceptance=["Review completed and documented; flag state decided."],
  context="Gate for including NN shading in 1.0.", deps=["m2-ml-train", "m2-compute-framework"])

I("m2-accept", M2, "M2 acceptance: Eduard-comparable relief on an Alps sample; 300-dpi export",
  ["type:epic", "area:terrain"],
  plan="PLAN.md §5 M2", context="Tracks the M2 exit criterion.",
  tasks=["Alps sample project with swissALTI3D-derived DEM, Swiss-style preset, lakes masked.",
         "Side-by-side with Eduard output judged by two cartographers.", "300-dpi export with vector overlays."],
  acceptance=["Judged comparable; export verified."], deps=["m2-terrain-ui", "m2-terrain-render", "m2-nn-node"])

# ---------------------------------------------------------------- M3
I("m3-providers", M3, "Agent providers: SystemLanguageModel, MLXLanguageModel, opt-in cloud",
  ["area:agent", "type:feature"],
  plan="PLAN.md §4.9; ADR 0004",
  context="Build on the Foundation Models `LanguageModel` protocol so one session API covers every provider.",
  tasks=["`AgentProvider` enum and factory producing a `LanguageModelSession` for Apple's model, an MLX model, or (opt-in, clearly labelled) Private Cloud Compute / Anthropic's Swift package.",
         "Settings UI for provider choice and the privacy notice for cloud providers.",
         "Capability flags per provider (context size, vision, tool-calling quality) used by the tool registry."],
  acceptance=["Switching providers mid-session works via `DynamicProfile` without losing the transcript."],
  deps=["m0-fm-spike"])

I("m3-model-manager", M3, "Model manager: RAM-tiered download, checksums, storage, offline installer",
  ["area:agent", "area:infra", "type:feature"],
  plan="PLAN.md §4.2 decision 8, §4.9 Models",
  tasks=["Model catalog (JSON, signed) with tiers by physical RAM; download with resume into Application Support; SHA-256 verification; disk-space checks.",
         "First-run sheet offering the recommended model; background download with progress; delete/update models.",
         "Offline installer: a DMG variant that bundles the recommended weights.",
         "Benchmark candidate models on the eval set before fixing the defaults (Apache-2.0 weights preferred)."],
  acceptance=["Fresh install on a 16 GB Mac proposes the 4B-class model, downloads it, and the agent answers within 60 s of first launch."],
  context="The bundled open-weights model is downloaded, not shipped in the .app.", deps=["m3-providers"])

I("m3-tools", M3, "Tool registry: engine commands as Foundation Models tools with DynamicProfile phases",
  ["area:agent", "area:engine", "type:feature"],
  plan="PLAN.md §4.9 Tools",
  context="Each tool wraps one `carto-session` command; small models see 6–10 tools per phase.",
  tasks=["Implement the v1 tool list (project, data, style, terrain, view/layout, output, control) as `Tool` conformances with `@Generable` arguments and compact results.",
         "Phase profiles (data / style / terrain / layout / export) switched with `DynamicProfile`; a router picks the phase from the request.",
         "Compact project card generator (layers, schema summaries, extents, CRS, warnings) within a 1 500-token budget.",
         "Engine: add any missing session methods the tools need (`describe_layer`, `patch_style` with JSON Patch validation, `get_warnings`)."],
  acceptance=["“Colour countries by population with a blue ramp” executes `patch_style` with a valid SQL expression on the first try with the bundled model."],
  deps=["m3-providers", "m1-style-sql"])

I("m3-transactions", M3, "Agent transactions, permission tiers and diff cards",
  ["area:agent", "area:app", "type:feature"],
  plan="PLAN.md §4.9 Permissions",
  tasks=["Every agent turn runs inside `History.begin/end` so it is one undo step; the document's NSUndoManager mirrors it.",
         "Tiers: read tools free; mutating tools auto-apply; destructive tools (delete layer with data, overwrite file, large downloads, SQL with DROP/DELETE/UPDATE) require confirmation.",
         "SQL sandbox: DuckDB external access disabled except through the import tool.",
         "Diff cards in the chat: one per changed property with per-change revert."],
  acceptance=["An agent turn that changes three styles reverts with one ⌘Z; a `DROP TABLE` request prompts first."],
  context="Trust comes from reversibility.", deps=["m3-tools"])

I("m3-chat-ui", M3, "Chat panel and ⌘K command bar",
  ["area:agent", "area:app", "type:feature"],
  plan="PLAN.md §3.7",
  tasks=["Chat side panel with streaming responses, tool activity rows, inline preview images and diff cards; history per document.",
         "⌘K bar for one-shot commands that route to the same session.",
         "Keyboard-first: ⌘L focuses the chat, Esc cancels a running turn (cancellation plumbed to the session)."],
  acceptance=["A ten-turn session on the demo project stays responsive; cancel works mid-tool."],
  context="The visible surface of the agent.", deps=["m3-transactions"])

I("m3-skills", M3, "Skills: loader, `read_skill` tool and the initial playbooks",
  ["area:agent", "area:docs", "type:feature", "agent-ready"],
  plan="PLAN.md §4.9 Skills; skills/README.md",
  tasks=["Loader for `skills/*.md` front matter; keyword router pre-injects the obviously relevant skill; `read_skill` tool returns the body.",
         "Write skills: relief-shading recipes, Swiss-style map, label conventions, colour and type guidance, data-source cookbook (Overture/OSM/DEMs), export checklist, projection selection (exists)."],
  acceptance=["Each skill under 150 lines, references real tool names, reviewed by a cartographer."],
  context="Playbooks the model reads on demand.")

I("m3-vision", M3, "render_preview tool and the vision critique loop",
  ["area:agent", "type:feature"],
  plan="PLAN.md §4.9 Vision loop",
  tasks=["`render_preview(extent?, size)` returns a downscaled PNG; attach as an image prompt for multimodal providers.",
         "Critique prompt template (“find overlaps, unreadable labels, bad contrast”) and a loop budget (max 3 iterations).",
         "Eval tasks that require seeing the map (e.g. move a label off the coast)."],
  acceptance=["With a multimodal model the agent notices and fixes an overlapping label in one iteration."],
  context="What makes the agent useful for cartography rather than data plumbing.", deps=["m3-tools"])

I("m3-evals", M3, "Eval harness: `carto eval`, 30 tasks, CI gate",
  ["area:agent", "area:infra", "type:feature"],
  plan="PLAN.md §4.9 Evals; evals/README.md",
  tasks=["`carto eval --provider <name>`: runs `evals/tasks/*.yaml` headless (fixture project, prompt, assertions on layers/styles/SQL/render diff).",
         "Write 30 tasks across import, style, terrain, labels, layout, export; golden images where needed.",
         "CI job on the bundled model (or a mock provider when hardware is unavailable) with a pass-rate threshold; weekly run across providers."],
  acceptance=["≥ 80 % pass with the bundled 8B-class model; results table published as a workflow artifact."],
  context="The quality gate for the agent.", deps=["m3-tools"])

I("m3-app-intents", M3, "App Intents: expose the tool set to Shortcuts and Siri",
  ["area:agent", "area:app", "type:feature"],
  plan="PLAN.md §3.7, §3.8",
  tasks=["Generate an `AppIntent` per tool from the same definitions (shared schema), with `AppEntity` for layers.",
         "Shortcuts gallery examples: “Export current map to PDF”, “Import files into a new map”."],
  acceptance=["A Shortcut that imports a file and exports a PNG runs with the app in the background."],
  context="One surface for humans, agents and automation.", deps=["m3-tools"])

I("m3-accept", M3, "M3 acceptance: ≥ 80 % evals; Tetons relief map from a blank project",
  ["type:epic", "area:agent"],
  plan="PLAN.md §5 M3", context="Tracks the M3 exit criterion.",
  tasks=["Run the eval set with the bundled model; record the pass rate.",
         "“Make a Swiss-style relief map of the Tetons with towns and rivers labeled” from a blank project, end to end, recorded as a screen capture."],
  acceptance=["Both verified on a 16 GB Mac."], deps=["m3-evals", "m3-chat-ui", "m3-vision", "m3-model-manager"])

# ---------------------------------------------------------------- M4
I("m4-catalog-core", M4, "Catalog core: provider trait, download manager, license metadata",
  ["area:catalog", "area:data", "type:feature", "agent-ready"],
  plan="PLAN.md §4.10",
  context="All providers share search/describe/fetch and a resumable, checksummed download manager.",
  tasks=["`CatalogProvider { search(query, bbox), describe(id), fetch(id, bbox, options) -> ImportJob }` in `carto-data::catalog`; job progress/cancel through the FFI.",
         "Download manager: resume, retries, checksums, disk cache under Application Support; license and attribution recorded per dataset in the project.",
         "`carto catalog search|fetch` CLI."],
  acceptance=["A provider can be added in one file; fetch jobs survive a network blip."])

I("m4-catalog-ui", M4, "Catalog browser in the app",
  ["area:catalog", "area:app", "type:feature"],
  plan="PLAN.md §4.4",
  tasks=["Searchable provider list, dataset cards with preview thumbnail/extent, bbox from the current view, fetch with progress; results become layers with preset styles.",
         "Downloads panel with retry/cancel."],
  acceptance=["From an empty project, build a basemap for Switzerland using only the catalog in under five minutes."],
  context="Front end for the catalog.", deps=["m4-catalog-core", "m1-style-library"])

I("m4-providers-vector", M4, "Providers: Natural Earth, Overture, OpenStreetMap, boundaries, census, hydrography",
  ["area:catalog", "type:feature"],
  plan="PLAN.md §3.1, §4.10",
  tasks=["Natural Earth (zip download, all scales).",
         "Overture Maps: DuckDB `read_parquet` on the public S3 release with bbox pushdown (`httpfs`), per theme.",
         "OSM: Overpass QL builder (tags, bbox) and raw query; `.osm.pbf` extracts via `osmpbf` with tag filters.",
         "geoBoundaries/GADM, US Census TIGER, HydroSHEDS/HydroRIVERS, GBIF occurrences."],
  acceptance=["Each provider has a fixture-backed test and a license entry; Overture buildings for a city load in under a minute."],
  context="The vector sources that make a basemap.", deps=["m4-catalog-core"])

I("m4-providers-dem", M4, "Providers: DEMs (AWS Terrain Tiles, Copernicus, USGS 3DEP, swisstopo STAC, OpenTopography, GEBCO)",
  ["area:catalog", "area:terrain", "type:feature"],
  plan="PLAN.md §3.1, §4.10",
  tasks=["AWS Terrain Tiles (Terrarium), Copernicus GLO-30/90 COGs on AWS, USGS 3DEP via The National Map API, swisstopo swissALTI3D via STAC, OpenTopography (API key in Keychain), GEBCO bathymetry.",
         "Fetch by bbox at a chosen resolution directly into a terrain layer."],
  acceptance=["Tetons DEM from 3DEP and an Alps DEM from swisstopo load into terrain layers with correct vertical units."],
  context="Elevation sources for the terrain pipeline.", deps=["m4-catalog-core", "m2-dem-import"])

I("m4-providers-services", M4, "Providers: STAC, OGC services, ArcGIS REST, PostGIS, imagery",
  ["area:catalog", "type:feature"],
  plan="PLAN.md §3.1",
  tasks=["Generic STAC client (search by bbox/time; Sentinel-2 and Landsat COGs via Earth Search).",
         "WMS/WMTS, WFS and OGC API Features; ArcGIS FeatureServer; PostGIS (read) connection sheet with Keychain credentials."],
  acceptance=["A WFS layer and a Sentinel-2 true-colour COG both appear as layers with attribution."],
  context="Standards-based sources.", deps=["m4-catalog-core", "m1-raster-layers"])

I("m4-geocoding", M4, "Geocoding: MapKit with Nominatim/Photon fallback",
  ["area:catalog", "area:app", "type:feature"],
  plan="PLAN.md §3.1",
  tasks=["`geocode(query) -> [candidates]` using `MKLocalSearch` on macOS with a Nominatim/Photon fallback (configurable, attribution).",
         "Search field in the toolbar: zoom to result; `geocode` agent tool."],
  acceptance=["“Jackson, Wyoming” zooms the map there from the toolbar and from the agent."],
  context="Needed for the agent and the catalog bbox UX.")

I("m4-attribution", M4, "Automatic attribution from dataset licenses",
  ["area:catalog", "area:layout", "type:feature"],
  plan="PLAN.md §3.5, §4.10",
  tasks=["Project collects license/attribution strings per source; a generated attribution text is available to layouts and exports (SVG metadata, PDF info).",
         "Warn on export when an ODbL source has no attribution placed."],
  acceptance=["A map with OSM + Natural Earth + swisstopo produces a correct attribution line automatically."],
  context="Licensing compliance should be effortless.", deps=["m4-catalog-core"])

I("m4-accept", M4, "M4 acceptance: complete basemap for any bbox from the catalog in under five minutes",
  ["type:epic", "area:catalog"],
  plan="PLAN.md §5 M4", context="Tracks the M4 exit criterion.",
  tasks=["Three bboxes (Swiss Alps, Wyoming, Kenya coast): admin, water, roads, places, DEM from the catalog only; timed."],
  acceptance=["Under five minutes each on a normal connection."],
  deps=["m4-catalog-ui", "m4-providers-vector", "m4-providers-dem", "m4-providers-services", "m4-geocoding"])

# ---------------------------------------------------------------- M5
I("m5-layout-model", M5, "Layout model: pages, map frames, insets, extent indicators",
  ["area:layout", "area:engine", "type:feature"],
  plan="PLAN.md §3.5",
  context="Layouts are display-list producers: each map frame renders the project at its own extent/scale/CRS.",
  tasks=["`Layout { page, items }` with `MapFrame` (extent, scale, CRS, rotation, clip), `Inset` referencing another frame with an extent indicator, `Text`, `Image`, `Shape`; serialized in `project.json`.",
         "Scene builder renders a layout to a display list; `carto render --layout`.",
         "Units (mm/pt/px), bleed and margins; page presets."],
  acceptance=["An A2 page with a main frame and a locator inset renders headlessly to PNG."],
  deps=["m1-render-cache"])

I("m5-furniture", M5, "Map furniture: legend, scale bar, north arrow, graticule, attribution block",
  ["area:layout", "type:feature"],
  plan="PLAN.md §3.5",
  tasks=["Legend generated from styles (rules, ramps, symbols) with editable overrides; scale bar styles; north arrow set; graticule/grid with labelled edges; attribution block from the license data.",
         "All as display-list items so they export like everything else."],
  acceptance=["Legend updates when a style changes; graticule labels are correct in Equal Earth and LAEA."],
  context="The standard print-map elements.", deps=["m5-layout-model", "m4-attribution"])

I("m5-layout-ui", M5, "Layout editor",
  ["area:layout", "area:app", "type:feature"],
  plan="PLAN.md §4.4",
  tasks=["Layout tab per document: page canvas, item selection/move/resize, guides and smart guides, align/distribute, inspector per item type, frame extent editing by dragging the map inside the frame."],
  acceptance=["Compose the A2 poster from the plan's M5 exit criterion without JSON editing."],
  context="Front end for layouts.", deps=["m5-layout-model", "m5-furniture"])

I("m5-overrides", M5, "Selection, direct editing and per-feature style overrides on live layers",
  ["area:layout", "area:render", "area:app", "type:feature"],
  plan="PLAN.md §1 thesis 2, §3.5",
  context="Illustrator-style edits that survive data and projection changes: overrides keyed by feature id.",
  tasks=["Hit testing from the display list (`FeatureRef`); selection and direct-selection tools on the canvas.",
         "`FeatureOverride { feature, symbol overrides }` stored on the layer; applied after style evaluation; undoable.",
         "Inspector shows the effective style and which properties are overridden; clear override."],
  acceptance=["Recolour one country and nudge its label; reimport the data and the override still applies."],
  deps=["m1-style-sql", "m1-label-overrides"])

I("m5-freeze-pen", M5, "Freeze to art, pen/path editing, boolean operations",
  ["area:layout", "area:render", "area:app", "type:feature"],
  plan="PLAN.md §3.5",
  tasks=["“Freeze layer to art”: copy the layer's display list into an `Art` layer kind (plain vector objects).",
         "Pen tool, anchor editing, boolean ops (union/subtract/intersect via GEOS on the paths), transform/group/isolate.",
         "Art layers export like any other."],
  acceptance=["Freeze the lakes layer, edit a shoreline by hand, export to SVG."],
  context="The fully manual escape hatch.", deps=["m5-overrides"])

I("m5-effects", M5, "Effects: drop shadow, glows, blur, opacity masks, gradient and pattern fills, stroke profiles",
  ["area:render", "area:export", "type:feature"],
  plan="PLAN.md §3.5",
  tasks=["Display-list `Effect` items implemented in the raster backend (Skia image filters) and approximated/rasterized in SVG and PDF with a documented fallback table.",
         "Inspector controls per layer and per art object."],
  acceptance=["An inner glow on coastlines exports identically to PNG and as a rasterized effect in SVG."],
  context="Illustration-grade finishing.", deps=["m1-symbol-layers", "m1-svg-export"])

I("m5-typography", M5, "Free text: text on path and area text for art layers",
  ["area:layout", "area:labels", "type:feature"],
  plan="PLAN.md §3.5",
  tasks=["Text objects with the label engine's typography; text on path (user path) and area text with wrapping; editing on canvas."],
  acceptance=["A curved title along a hand-drawn path and a wrapped paragraph in a text box."],
  context="Typography parity between labels and free text.", deps=["m1-text-rendering", "m5-freeze-pen"])

I("m5-pdf-writer", M5, "Layered PDF writer with embedded fonts and ICC profiles",
  ["area:export", "type:feature"],
  plan="PLAN.md §3.6, §4.11",
  context="Illustrator opens PDF optional content groups as layers; Skia's PDF backend cannot emit them, so the writer is ours (`pdf-writer`).",
  tasks=["`carto-render::pdf`: display list → PDF with an OCG per layer, subset-embedded fonts, embedded ICC (sRGB/Display P3), vector paths, images, blend modes/opacity via ExtGState.",
         "Skia PDF as a quick path behind an option; `carto export --format pdf`; PDF snapshot tests (text extraction + page count + OCG names).",
         "Layout export to multi-page PDF."],
  acceptance=["The A2 poster PDF opens in Illustrator with one layer per map layer and selectable text."],
  deps=["m5-layout-model"])

I("m5-color-model", M5, "Colour model groundwork: CMYK/spot definitions and soft proofing",
  ["area:render", "area:export", "type:feature"],
  plan="PLAN.md §3.5, §3.9",
  tasks=["`Color` carries an optional CMYK or spot definition; style JSON schema updated; swatch library supports both.",
         "ICC-based soft proofing on the canvas (ColorSync); PDF writer emits DeviceCMYK/Separation when defined (full production workflow is post-1.0)."],
  acceptance=["A swatch defined as CMYK proofs on screen and lands as DeviceCMYK in the PDF."],
  context="Designed in from day one so print support does not require a migration.", deps=["m5-pdf-writer"])

I("m5-accept", M5, "M5 acceptance: print-ready A2 poster; PDF layers intact in Illustrator",
  ["type:epic", "area:layout", "area:export"],
  plan="PLAN.md §5 M5", context="Tracks the M5 exit criterion.",
  tasks=["Produce the A2 poster (relief + vectors + labels + legend + scale bar + inset) in the app; export PDF; verify in Illustrator."],
  acceptance=["Verified by a cartographer; printed proof looks right."],
  deps=["m5-layout-ui", "m5-pdf-writer", "m5-overrides", "m5-effects"])

# ---------------------------------------------------------------- M6
I("m6-perf", M6, "Performance pass against the §4.7 targets on large datasets",
  ["area:engine", "area:render", "type:chore"],
  plan="PLAN.md §4.7, §8",
  tasks=["Benchmark corpus: country-scale OSM buildings, Overture places, 1 m DEM for a mountain range, 300-dpi A1 export.",
         "Profile and fix the top regressions; nightly perf run in CI with trend charts."],
  acceptance=["All §4.7 targets met on an M2 MacBook Air 16 GB."],
  context="Big data is normal.", deps=["m1-render-cache", "m2-terrain-render"])

I("m6-memory", M6, "Memory tiering: LLM, GPU textures and DuckDB on 16 GB Macs",
  ["area:engine", "area:agent", "type:chore"],
  plan="PLAN.md §8",
  tasks=["DuckDB memory limit per project; picture-cache budget; terrain tiling by available GPU memory; unload the LLM after idle; memory pressure notifications handled."],
  acceptance=["No jetsam/crash in a 30-minute session with the agent and a 1 m DEM on a 16 GB Mac."],
  context="The three big consumers must share.", deps=["m3-model-manager"])

I("m6-packaging-duckdb", M6, "Ship DuckDB and its extensions inside the app bundle",
  ["area:infra", "area:data", "type:chore", "agent-ready"],
  plan="PLAN.md §4.2 decision 4; deps/README.md",
  context="Development relies on `INSTALL spatial` downloading into ~/.duckdb. The app must work offline on first launch.",
  tasks=["`deps/fetch-duckdb.sh` output copied into `Contents/Resources/duckdb/` by the Xcode build; sign the extension files.",
         "Engine sets `extension_directory` to the bundle path before `LOAD` when running inside the app (FFI init parameter).",
         "Decide static vs dylib linking of DuckDB for the release engine build; document."],
  acceptance=["Fresh install with networking disabled imports a GeoPackage."])

I("m6-packaging-static", M6, "Release engine build against the vcpkg static GDAL/PROJ/GEOS; GEOS as a dylib",
  ["area:infra", "type:chore", "agent-ready"],
  plan="deps/README.md; ADR 0007",
  context="Development links Homebrew GDAL; the shipped app must be self-contained. `deps/build-static.sh` already produces the static libraries.",
  tasks=["`scripts/build-engine.sh release` sets `GDAL_HOME`/`GDAL_STATIC` to `deps/vcpkg_installed/arm64-osx-release`; link transitive libs; verify no `/opt/homebrew` references with `otool -L`.",
         "Build GEOS as a dylib for the bundle (LGPL relinking) and link against it; copy into `Contents/Frameworks`.",
         "CI job that builds the release engine from a cached vcpkg install."],
  acceptance=["The release app runs on a clean Mac without Homebrew."])

I("m6-notarize-sparkle", M6, "Hardened runtime, notarization, Sparkle updates and a beta channel",
  ["area:infra", "type:chore", "needs-human"],
  plan="PLAN.md §7; ADR 0008",
  tasks=["Developer ID signing and notarization in CI (secrets in GitHub); DMG creation.",
         "Sparkle integration with EdDSA keys, appcast hosting, beta channel toggle in settings."],
  acceptance=["A notarized DMG installs and updates itself from the appcast."],
  context="Needs the Apple Developer account and signing keys.")

I("m6-crash-reporting", M6, "Opt-in crash reporting and diagnostics",
  ["area:app", "area:infra", "type:chore"],
  plan="PLAN.md §4.4",
  tasks=["Opt-in crash reports (symbolicated, including Rust panics via a panic hook that writes a report); “Collect diagnostics” menu item bundling logs and project metadata."],
  acceptance=["A deliberate Rust panic in a debug build produces a readable report."],
  context="Beta needs signal.")

I("m6-system-integration", M6, "Quick Look preview, Spotlight importer, Share extension",
  ["area:app", "type:feature"],
  plan="PLAN.md §3.8",
  tasks=["Quick Look thumbnail/preview from `preview.png` in the package (written on save); Spotlight importer indexing layer names, extent, CRS; Share sheet for exports."],
  acceptance=["Finder shows map thumbnails; Spotlight finds a map by layer name."],
  context="Mac-native polish.")

I("m6-onboarding-docs", M6, "Onboarding, sample projects and user documentation",
  ["area:docs", "area:app", "type:chore"],
  plan="PLAN.md §5 M6",
  tasks=["Welcome window with sample projects (world, Alps relief, city), guided first map; docs site from `docs/user/`."],
  acceptance=["A new user makes a labelled relief map in 15 minutes following the guide."],
  context="Beta readiness.")

I("m6-beta-program", M6, "Beta program: 50 testers, triage, top-20 bugs",
  ["type:chore", "needs-human"],
  plan="PLAN.md §5 M6",
  tasks=["Recruit testers; feedback form; weekly triage; track the top-20 list here."],
  acceptance=["Top-20 closed; crash-free rate ≥ 99 %."],
  context="Human-run.", deps=["m6-notarize-sparkle"])

I("m6-accept", M6, "M6 acceptance: beta shipped, targets met on an M2 Air 16 GB",
  ["type:epic", "area:infra"],
  plan="PLAN.md §5 M6", context="Tracks the M6 exit criterion.",
  tasks=["Perf targets verified", "Packaging verified on a clean Mac", "Beta feedback loop running"],
  acceptance=["All three verified."],
  deps=["m6-perf", "m6-memory", "m6-packaging-duckdb", "m6-packaging-static", "m6-notarize-sparkle", "m6-beta-program"])

# ---------------------------------------------------------------- M7
I("m7-payments", M7, "Paid-app licensing and payments",
  ["area:infra", "type:feature", "needs-human"],
  plan="PLAN.md §7; ADR 0008",
  tasks=["Choose the provider (Paddle, Lemon Squeezy or similar); license-key activation flow; trial policy; offline grace period."],
  acceptance=["Purchase → key → activation works end to end in a staging environment."],
  context="Business decision plus integration.")

I("m7-website", M7, "Website and release notes",
  ["area:docs", "type:chore"],
  plan="PLAN.md §5 M7",
  tasks=["Marketing site with download, docs link, pricing; release notes from CHANGELOG."],
  acceptance=["Site live with the 1.0 DMG."], context="Launch surface.")

I("m7-release", M7, "1.0 release checklist",
  ["area:infra", "type:chore"],
  plan="PLAN.md §5 M7",
  tasks=["Engine tagged `v1.0.0` (Apache-2.0); CHANGELOG finalized; notarized DMG published; appcast updated; third-party license list in About."],
  acceptance=["Checklist complete."], context="Ship.", deps=["m7-payments", "m7-website"])

I("m7-accept", M7, "M7 acceptance: 1.0 shipped", ["type:epic"],
  plan="PLAN.md §5 M7", context="Tracks the M7 exit criterion.",
  tasks=["Release checklist done", "First-week crash/feedback review"], acceptance=["1.0 is public."], deps=["m7-release"])

# ---------------------------------------------------------------- Post-1.0
for key, title, ctx in [
    ("post-mas", "Sandboxed Mac App Store build", "Security-scoped bookmarks, signed extension files, no Sparkle (ADR 0008)."),
    ("post-cmyk", "CMYK and spot-colour production workflow", "Builds on the M5 colour-model groundwork: full print pipeline, separations, proof profiles."),
    ("post-geopdf", "Geospatial PDF export", "Georeferencing dictionary so GIS tools and Avenza Maps locate the map."),
    ("post-ipad", "iPad app", "The engine split keeps this possible; needs a touch-first UI."),
    ("post-sdk", "Plugin SDK", "Public extension points beyond the tool registry and CLI."),
    ("post-3d", "3D terrain preview", "Interactive 2.5D/3D view of relief for parameter tuning."),
    ("post-web", "Web export (MapLibre style + PMTiles)", "Publish a project as an interactive web map."),
    ("post-collab", "Collaboration", "Shared projects and comments."),
]:
    I(key, POST, title, ["type:feature"], plan="PLAN.md §5 post-1.0 candidates", context=ctx,
      tasks=["Scope and design when prioritized."], acceptance=["Decided and scheduled."])


# ----------------------------------------------------------------------------- main
def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--repo", default=REPO)
    ap.add_argument("--dry-run", action="store_true")
    args = ap.parse_args()
    repo = args.repo

    keys = [i["key"] for i in ISSUES]
    assert len(keys) == len(set(keys)), "duplicate issue keys"
    for i in ISSUES:
        for d in [d for d in i["body"].split("{{dep:")[1:]]:
            dep = d.split("}}")[0]
            assert dep in keys, f"{i['key']} depends on unknown {dep}"
    print(f"{len(LABELS)} labels, {len(MILESTONES)} milestones, {len(ISSUES)} issues → {repo}")
    if args.dry_run:
        return

    # labels
    for name, (color, desc) in LABELS.items():
        subprocess.run(["gh", "label", "create", name, "-R", repo, "--color", color, "--description", desc, "--force"],
                       check=True, capture_output=True)
    print("labels ok")

    # milestones
    existing = {m["title"]: m["number"] for m in gh([f"repos/{repo}/milestones?state=all&per_page=100"])}
    ms_numbers = {}
    for title, week, desc in MILESTONES:
        if title in existing:
            ms_numbers[title] = existing[title]
            continue
        data = {"title": title, "description": desc}
        if week:
            data["due_on"] = due(week)
        m = gh(["-X", "POST", f"repos/{repo}/milestones", "--input", "-"], data)
        ms_numbers[title] = m["number"]
        time.sleep(0.5)
    print("milestones ok:", ms_numbers)

    # issues (first pass)
    page, existing_titles = 1, {}
    while True:
        batch = gh([f"repos/{repo}/issues?state=all&per_page=100&page={page}"])
        if not batch:
            break
        for it in batch:
            if "pull_request" not in it:
                existing_titles[it["title"]] = it["number"]
        page += 1
    numbers = {}
    for i in ISSUES:
        if i["title"] in existing_titles:
            numbers[i["key"]] = existing_titles[i["title"]]
            continue
        data = {"title": i["title"], "body": i["body"], "labels": i["labels"], "milestone": ms_numbers[i["milestone"]]}
        it = gh(["-X", "POST", f"repos/{repo}/issues", "--input", "-"], data)
        numbers[i["key"]] = it["number"]
        print(f"  #{it['number']:>3} {i['title']}")
        time.sleep(0.8)

    # second pass: resolve dependency placeholders
    for i in ISSUES:
        if "{{dep:" not in i["body"]:
            continue
        resolved = i["body"]
        for k, n in numbers.items():
            resolved = resolved.replace("{{dep:%s}}" % k, f"#{n}")
        gh(["-X", "PATCH", f"repos/{repo}/issues/{numbers[i['key']]}", "--input", "-"], {"body": resolved})
        time.sleep(0.4)
    print(f"done: {len(numbers)} issues")


if __name__ == "__main__":
    sys.exit(main())
