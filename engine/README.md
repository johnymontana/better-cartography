# Engine

Rust workspace for the Better Cartography engine. Apache-2.0.

| Crate | Role |
|-------|------|
| `carto-core` | Project, layer and style model; display-list IR; command/undo; `.bcarto` package I/O. No native deps. |
| `carto-data` | DuckDB (+spatial) project database, the style-to-SQL compiler, GDAL raster/vector access, imports. |
| `carto-render` | Scene building (DB → display list), the canvas scene cache and its render thread, Skia backends (raster/PNG and Metal, with picture caching) and the structured SVG writer; PDF later. |
| `carto-labels` | Label placement: point, line and polygon candidates, obstacles, R-tree collision, priorities and a bounded refinement. |
| `carto-terrain` | DEM grids and CPU reference relief shading; Metal kernels arrive in M2. |
| `carto-session` | One open project: project + history + database + render. Shared by the FFI and the CLI. |
| `carto-ffi` | UniFFI bindings exposing `Engine` to Swift. |
| `carto-cli` | `carto` command line: new/add/layers/layer/style/crs/import/sql/info/render/export. |
| `uniffi-bindgen` | Binary used by `scripts/build-engine.sh` to generate Swift bindings. |
| `carto-testkit` | Test support (dev-dependency only, unpublished): golden-image and normalized-SVG snapshot assertions. |

```sh
cargo build && cargo test
cargo run -p carto-cli -- --help
```

`../vendor/skia-bindings` is skia-bindings 0.153.3 with one change to its build script,
substituted for the crates.io crate through `[patch.crates-io]` (#95). The prebuilt
`libskia-bindings.a` defines hidden copies of the typeinfo for `std::exception` and a few
subclasses, which the linker took over libc++abi's in every binary that links Skia, so
DuckDB's `catch (std::exception &)` missed its own exceptions: errors arrived as "Unhandled
exception in ExecuteTaskInternal", bound parameters failed inside spatial functions and a
syntax error aborted the process. The build script now relinks each object of that archive
with `ld -r`, which makes those symbols local. Upgrading `skia-safe` means re-vendoring the
matching skia-bindings and re-applying the change (`../vendor/skia-bindings/PATCH.md`); the
`carto-session` tests `duckdb_errors_keep_their_message` and its neighbours fail if it is
lost.

`carto export demo.bcarto -o demo.svg` writes the current view as SVG with one `<g>` per
layer (`id="layer-<uuid>"`, `data-layer="<name>"`), a `data-id` on every feature path and
real `<text>`; groups that are not layers (symbol levels, the labels) carry `data-name`.
`--illustrator` names groups and paths after layers and features, as Illustrator's Layers
panel shows them: the layer name encoded as Illustrator writes it (`1 Seen & Flüsse` →
`_x31__Seen__x26__Fl_xFC_sse`), a symbol level after its layer (`streets-symbol_level_1`)
and features `<layer>.<feature id>`, whatever group they are in. `--unit px|pt|mm` and
`--precision 0..6` set the page unit and coordinate decimals (the writer refuses more
decimals, and a page without area, for every caller), `--link-images` writes images as PNG
files next to the SVG (`<stem>-image-<n>.png`). Placed labels are `<text>` in a `labels`
group above the layers, one group per layer carrying its opacity and blend mode.
`--outline-text` writes text as the outlines of the glyphs the PNG draws instead, for a
file that must look the same without the fonts (a print shop, another machine): one
`<path>` per font run with its halo as a stroked twin, each label a `<g data-text="…">`
carrying its string (and, with `--illustrator`, an id made from it), so the text stays
searchable but is no longer editable as text. Like
`carto render`, the export prints the scene's warnings on stderr
(`Session::last_render_warnings` after `render_svg` or `export_svg`). The CLI only maps
flags: `Session::export_svg` does the work, and the app reaches it through
`Engine.exportSvg`.

`carto render --gpu` draws the same PNG through the Metal backend into an offscreen
texture; it needs the `offscreen` feature of `carto-render` and `carto-session`, which
only the CLI enables (the app draws into its own `MTKView` textures).

Tests that need a Metal device (`carto-render::metal`, the canvas tests in
`carto-session`) print `skipped <test>: no Metal device` and pass on machines
without one. `CARTO_REQUIRE_GPU=1` turns that skip into a failure; `make test`
sets it, since development Macs have a GPU.

Text in the display list (`TextItem`) is shaped with Skia's SkParagraph against the
system font manager, so any installed font works, variable axes and OpenType features
included; the glyphs are placed on a straight baseline or along a path and drawn halo
first, then fill. The SVG writer sets the same text as editable `<text>` from the same
layout: the family the raster backend draws with, a `<tspan>` per line, `<textPath>` on
a path, and the halo as a stroked twin underneath. Placed labels (below) are such text
items, so they export as editable text too. `cargo run -p carto-render --example
text_sample -- out.png` renders a sheet of samples. Tests that name a font (Georgia,
Skia, a font with an fi ligature) print `skipped: …` and pass where it is not
installed; every Mac has them.

## Layer tree

Layers draw in order, first at the bottom; a group draws its children into one layer
that the group's opacity and blend mode (`normal`, `multiply`, `screen`, `overlay`,
`darken`, `lighten`, `soft_light`, `hard_light`) then apply to. A scale range is a pair
of scale denominators: the layer draws only between 1 : `min_scale` (zoomed in) and
1 : `max_scale` (zoomed out). A locked layer, and anything in a locked group, can be
shown, hidden and unlocked but not edited, moved or removed. Every change is one undo
step.

```sh
carto layers map.bcarto                                   # the tree, in drawing order
carto layer group map.bcarto <id> <id> --name Water       # prints the group's id
carto layer move map.bcarto <id> --parent <group> --index 0
carto layer map.bcarto <group> --opacity 0.6 --blend multiply --max-scale 1:5000000
carto layer ungroup map.bcarto <group>
carto layer map.bcarto <id> --lock                        # --unlock to edit it again
```

`--index` is where the layer ends up among its new siblings (0 is drawn first; past
the end is the end), and `--min-scale`/`--max-scale` take `N`, `1:N` or `none`.

## Style SQL

A style property is a constant or `{"sql": "…"}`, and a rule's `filter` is a SQL
`WHERE` fragment. `carto_data::style_query::compile` turns a layer's rule into one
DuckDB query per render, with one column per SQL property. A layer draws every rule
whose `min_scale`…`max_scale` (scale denominators, both inclusive, either optional)
holds the view's `scale_denominator`, in rule order with later rules on top, one
query each; rules out of range run no query. Within a rule each feature is drawn with
its symbol layers bottom to top; with `"symbol_levels": true` on the style the layer
is drawn one symbol-layer index at a time instead, so the first layers (casings) of
every rule and feature lie under all the second layers (fills). Expressions can use the
layer's columns (`geom` is the geometry as stored, in the layer's CRS), any DuckDB
function, the render parameters `scale_denominator` (1 : N at the output size, one
point per pixel) and `view_bbox`, and these macros, which every `Database`
connection registers.

`view_bbox` is a rectangle in the layer's CRS, like `geom`, so
`ST_Intersects(geom, view_bbox)` keeps the features in view whatever the map CRS.
When the map CRS differs it is the view mapped into the layer's CRS (a bounding box,
padded slightly), and when the view reaches beyond the map projection's valid area it
covers everything. A layer column named `scale_denominator` or `view_bbox` makes the
bare name ambiguous; write `"<table>".view_bbox` for the column and
`__carto_params.view_bbox` for the parameter.

| Macro | Result |
|-------|--------|
| `color_ramp(name, t)` | Hex colour from a [library ramp](#style-library) (`viridis`, `RdBu`, `Set3`, `hypsometric`, …; any case) at `t` in 0..1 (clamped); `NULL` for an unknown name |
| `interpolate_linear(t, t0, v0, t1, v1)` | `v0`…`v1` as `t` goes `t0`…`t1`, clamped |
| `step(t, v0, t1, v1)` | `v0` below `t1`, else `v1` (numbers or strings) |
| `size_by_scale(base, scale, reference_scale)` | `base * reference_scale / scale` |

```sh
carto style set map.bcarto <layer> --json - <<'EOF'
{"rules": [{"name": "population", "symbol": {"layers": [
  {"type": "fill", "color": {"sql": "color_ramp('viridis', POP_EST / 1.4e9)"}}]}}]}
EOF

# Cased roads: minor roads only zoomed in to 1 : 5 M, motorways on top at every scale.
carto style set map.bcarto <layer> --json - <<'EOF'
{"symbol_levels": true, "rules": [
  {"name": "roads", "filter": "highway <> 'motorway'", "max_scale": 5e6,
   "symbol": {"layers": [{"type": "stroke", "color": "#78909c", "width": 7},
                         {"type": "stroke", "color": "#ffffff", "width": 5}]}},
  {"name": "motorway", "filter": "highway = 'motorway'",
   "symbol": {"layers": [{"type": "stroke", "color": "#bf360c", "width": 9},
                         {"type": "stroke", "color": "#ffb74d", "width": 6}]}}]}
EOF
carto render map.bcarto --out city.png --extent=1.9e6,1.0e6,2.6e6,1.5e6   # not saved
```

A `marker` symbol layer draws a shape at points, and on lines and polygons where its
placement puts it. Each marker is a path in the display list with its feature's id (a
`data-id` in SVG), drawn in its symbol level like any other symbol layer.

| Property | Default | Meaning |
|----------|---------|---------|
| `shape` | required | `circle`, `square`, `triangle`, `diamond`, `cross` (a plus), `x`, `star` (five points) or `bar` (a rectangle `size` long and `size / 4` wide, upright) |
| `size` | required | Diameter in points of the circle the shape is inscribed in (a bar's length); constant or SQL |
| `fill`, `stroke` | required, none | Fill colour; outline `{"color", "width", "dash"}`; constants or SQL |
| `rotation` | `0` | Degrees clockwise about the centre, e.g. `{"sql": "BEARING"}`; a triangle points up unturned |
| `placement` | `{"type": "point"}` | `point`: at points, a line's midpoint (of its longest part), a polygon's pole of inaccessibility (of its largest part); `{"type": "vertices"}`: every vertex of lines and rings; `{"type": "interval", "spacing": 12, "align": true, "offset": 0}`: along lines and polygon rings every `spacing` points from `offset`, at least one per part, turned to the line's direction (added to `rotation`) when `align` |

The outer `offset` (constant or SQL, default `0`) moves the marker's line sideways in
points, positive to its left; `smooth` (`0`–`4`, default `0`) applies Chaikin iterations
before that offset. Set both to the same values as a stroke to place markers on its
drawn line. They apply to line midpoints, vertices and intervals, and polygon ring
vertices and intervals; point features and polygon poles keep their original location.
The interval placement's inner `offset` is the distance along the line to the first marker.
Both shape and SVG markers support these properties.

Points take one marker whatever the placement. Markers along lines are made only within
the area a scene reads around the view, and closer than half a point apart are drawn
half a point apart. The canvas draws runs of identical circles as one sprite atlas; other
shapes are drawn path by path. Markers on lines and polygons block labels as their layer's
`obstacle` says; markers of points always do.

```sh
# A railway: a dark line, white dashes over it, and ticks across it every 12 pt.
carto style set map.bcarto <layer> --json - <<'EOF'
{"symbol_levels": true, "rules": [{"name": "rail", "symbol": {"layers": [
  {"type": "stroke", "color": "#37474f", "width": 3, "offset": 3, "smooth": 2},
  {"type": "stroke", "color": "#ffffff", "width": 1.6, "dash": [6, 6], "offset": 3, "smooth": 2},
  {"type": "marker", "shape": "bar", "size": 5, "fill": "#37474f", "offset": 3, "smooth": 2,
   "placement": {"type": "interval", "spacing": 12, "align": true}}]}}]}
EOF
```

### Assets and SVG markers

A package keeps files styles use in `assets/`: SVG markers and PNG/SVG patterns.
Styles name an asset by its file name only (`"asset": "pin.svg"`), never by a path, so a
package moves as a whole. `carto asset add` copies a file in under its name, or `pin-2.svg`
when one has that name, and prints the name to use; `carto asset list` lists them. The app
imports one with File › Import Symbol…; a document keeps its assets in the engine and
writes them into the package when it saves.

An `svg_marker` symbol layer draws an asset as a marker, where its `placement` puts it, as
a `marker` does:

| Property | Default | Meaning |
|----------|---------|---------|
| `asset` | required | The asset's name, a plain file name |
| `size` | required | The longer side of the SVG's canvas (its `viewBox`) in points; constant or SQL |
| `rotation` | `0` | Degrees clockwise about the canvas's centre; constant or SQL |
| `placement` | `{"type": "point"}` | As for `marker` |
| `fill`, `stroke` | none | Recolour every filled path, or every outline, keeping each path's opacity; none keeps the file's colours; constant or SQL |

The SVG is read with `usvg`, which resolves its transforms, `<use>`s and CSS and turns
`<text>` into glyph outlines (with the system's fonts). A marker has no gradients, patterns
or images: they are drawn in their average colour (an image as a rectangle), filters,
clip paths and masks are left out, and a render warning says which. Each marker is a group
of the SVG's paths, each carrying the feature, so an SVG export writes them as paths
(named `<layer>.<fid>` in the Illustrator profile) and labels keep off them as off any
marker. A file is parsed once per name and content in the process. An asset the package
lacks, or that is no SVG, draws nothing and gives one warning for the layer:
`layer “places”: asset “pin.svg” is not in the package`. Cost: a marker is as many items
as its SVG has paths, so hundreds of multi-path markers are thousands of items; the canvas
records them once into its picture cache, but keep symbols simple.

```sh
carto asset add map.bcarto pin.svg
carto style set map.bcarto <layer> --json '{"rules": [{"name": "p", "symbol": {"layers": [
  {"type": "svg_marker", "asset": "pin.svg", "size": 14, "fill": "#e53935"}]}}]}'
```

If DuckDB rejects the SQL, whether while preparing it (a syntax error, an unknown
column) or while running it (a failed cast), the render still completes: the layer is
drawn with default values (a failing filter draws nothing) and the problem is
reported as a one-line warning that ends with the first line of DuckDB's own message,
e.g. `Binder Error: Referenced column "POP" not found in FROM clause!` (`carto render`
prints it on stderr; `Session::last_render_warnings` and `Engine.lastRenderWarnings()`
return it). The same happens when a value can't be used, such as a `NULL` or a malformed
colour; that warning quotes the property's SQL on one line, however many lines it was
written over. `scale_denominator` and `view_bbox` are bound parameters of the query, and the
query runs only if DuckDB's parser finds it to be exactly one `SELECT`; otherwise nothing
of it runs, and the warning names the cause. SQL that ends the statement and starts
another (`true) ; DROP TABLE t; SELECT (1`) gives `Multiple statements provided`, and
nothing else does; statements are counted as DuckDB would run them, so a `PIVOT` that
reads its `IN` list from the data, which DuckDB runs as two, is refused the same way. A
syntax error gives DuckDB's `Parser Error: …`, and a query that is one statement but not
a `SELECT` (compiled style SQL, which starts with its own `SELECT`, never is) gives
`style SQL must stay one SELECT statement: the query is not a SELECT`. The check asks
DuckDB's `json_serialize_sql`, which also refuses a few `SELECT`s it cannot write out,
such as a `PIVOT` whose `IN` list holds an expression (`IN (CAST(1 + 1 AS INTEGER))`).
Those are let through: one `SELECT` runs nothing when it is prepared, and DuckDB's binder
reports anything wrong with it like any other style SQL. Only that answer (DuckDB's
`serialization` error) is let through: any other error the serializer gives for a single
statement is refused in DuckDB's words (`<Class> Error: …`, first line only). Style SQL
can't hold query parameters of its own: a `?`, `$1` or `$name` outside a string literal
(`POP_EST > ?`) gives `style SQL can't use query parameters (?, $1, $name)`, counted from
the parameter nodes of DuckDB's own parse, so `name <> '?'` is fine. Such a parameter
would take one of the render's values or none, and DuckDB can't bind it without a value,
so the check below refuses it just as the render does.

SQL can be checked before it is in a style. `carto describe` lists the columns an
expression can use, and `carto style check` compiles a filter or one expression (`--color`,
`--number` or `--text`) into the query a render of the package's view would run, then
only prepares it: DuckDB's parser and binder answer with the message the render warning
would end with, and nothing runs. Errors that only running finds (a cast that fails for
some feature) are not reported. The app's inspector does the same through
`Engine.describeLayer`, `Engine.checkStyleSql` and `Engine.styleSqlHelpers()` (the macros
above and the render parameters), and edits styles as typed records
(`Engine.styleRules`/`setStyleRules`), converted from and to the style in Rust.

```sh
$ carto describe map.bcarto <layer>
NAME        VARCHAR
POP_EST     DOUBLE
…
geom        GEOMETRY  (geometry, MULTIPOLYGON)
177 rows in ne_110m_admin_0_countries, CRS EPSG:4326
$ carto style check map.bcarto <layer> --color "color_ramp('viridis', POP / 1e9)"
Binder Error: Referenced column "POP" not found in FROM clause!     # exit status 1
$ carto style check map.bcarto <layer> --color "color_ramp('viridis', POP_EST / 1e9)"
ok
```

### Hatch and pattern fills

Polygon symbol layers accept hatching and repeating assets, in page points:

| Layer | Properties | Meaning |
|-------|------------|---------|
| `hatch` | `color`, `width`, `spacing`, `angle_deg` | Parallel lines clipped to each feature, including holes. Colour and width take constants or SQL; spacing is positive, width non-negative, angle finite (45 is diagonal). |
| `hatch` | `cross: false`, optional `background` | Add perpendicular lines; optionally fill the polygon behind them with a constant or SQL colour. |
| `pattern` | `asset`, `scale: 1`, `opacity: 1` | Tile a PNG or SVG package asset from the page origin. Scale is positive; opacity is 0–1. Adjacent polygons use the same tile origin. |

For example, add `{"type":"hatch","color":"#555","width":0.5,"spacing":4,"angle_deg":45}`
to a countries symbol. A pattern is `{"type":"pattern","asset":"sand.png","scale":1}`;
import its asset with `carto asset add map.bcarto sand.png`. PNG scale 1 is one pixel per
point; SVG scale 1 uses its viewBox size (canvas size when absent), rasterised once per scale using the same
parser as SVG markers. Pattern tiles are limited to 4096 pixels per side. Missing or
unreadable assets skip that symbol layer and report one warning per layer and problem.
SVG export preserves one clipping group per hatched feature and one `<pattern>` per
distinct tile and scale, using embedded or linked PNGs according to the export options.

### Gradients

A `fill` or `stroke` symbol layer can take a `gradient`, painted across each
feature's bounding box instead of its `color`:

| Property | Default | Meaning |
|----------|---------|---------|
| `gradient` | none | `{"kind": …, "stops": […]}` on a `fill` or a `stroke` (not on a marker's outline) |
| `kind` | required | `{"type": "linear", "angle_deg": 90}` (0 left to right, 90 bottom to top, 180 right to left; `angle_deg` 0 when left out) or `{"type": "radial"}` (the centre out to the box's sides) |
| `stops` | required | 2 to 8 `{"offset": 0.5, "color": "#1e88e5"}`, offsets ascending in 0..1 (two at one offset make a hard edge); a `color` is a constant or SQL |
| `color` (of the layer) | required | Where a stop's SQL gives no usable colour for a feature, the stop takes the layer's colour for it, with one warning per stop (`… got no usable fill gradient stop 2 color …`). A path without area (a horizontal or vertical line) is drawn in it too, as SVG ignores a bounding-box gradient there |

The box is treated as a unit square, as SVG's `objectBoundingBox` does: a radial
gradient is an ellipse in a box that is not square, and a linear one's angle follows
the box's diagonal. The SVG writer puts one `<linearGradient>` or `<radialGradient>` in
`<defs>` per distinct gradient (`gradientUnits="objectBoundingBox"`, `stop-opacity` for
translucent stops) and every path painted with it refers to it (`fill="url(#gradient-1)"`),
so a constant gradient on a thousand lakes is one definition; SQL stops make one per
distinct colour combination.

```sh
carto style set map.bcarto <lakes> --json - <<'EOF'
{"rules": [{"name": "lakes", "symbol": {"layers": [
  {"type": "fill", "color": "#90caf9", "gradient": {"kind": {"type": "linear", "angle_deg": 90},
   "stops": [{"offset": 0, "color": "#bbdefb"},
             {"offset": 1, "color": {"sql": "CASE WHEN scalerank < 2 THEN '#0d47a1' ELSE '#1e88e5' END"}}]}}]}}]}
EOF
```

### Strokes

A `stroke` symbol layer draws lines and polygon outlines (a marker's `stroke` is its
outline, which takes the first five rows only):

| Property | Default | Meaning |
|----------|---------|---------|
| `color`, `width` | required | Colour; width in points (constant or SQL) |
| `dash` | solid | Dash and gap lengths in points, e.g. `[4, 2]` |
| `gradient` | none | Paint the line with a gradient (see [Gradients](#gradients)); not on a marker's outline |
| `cap` | `"round"` | Line ends and dash ends: `"butt"`, `"round"` or `"square"` |
| `join` | `"round"` | Corners: `"miter"`, `"round"` or `"bevel"` |
| `offset` | `0` | Points beside the line, positive to the left of its direction (for a polygon, of each ring as stored), negative to the right; constant or SQL. Two strokes at `1.5` and `-1.5` draw a parallel pair |
| `smooth` | `0` | Chaikin corner-cutting iterations, 0–4; the line's ends stay put |
| `arrows` | none | `{"start": false, "end": true, "size": 4, "closed": true}`: heads at either end, `size × width` long and as wide at the base; `closed` fills the head with the stroke's colour and takes its length off the line, `false` draws its two sides as lines |

The line is smoothed, then offset, then shortened for its heads, in points on the
already projected polyline (`carto_render::geometry`), so the canvas, PNG and SVG draw
the same curve; labels and a polygon's fill keep the feature's own geometry. An offset
joins its segments at mitres, bevelling outside corners whose mitre would reach more than
4 × the offset and dropping segments shorter than the offset inside a hairpin; loops on
sharper inner bends are not removed. Arrow heads are one path each, carrying the feature,
and only lines get them. Defaults are left out of the style's JSON.

A stroke's `gradient` spans the reshaped line's bounding box; a head, which has a box of
its own, is painted the solid colour the gradient has at the head instead. Markers placed
along a line or ring use their own `offset` and `smooth`; matching the stroke's values
keeps them aligned with its drawn line. Each symbol layer reshapes only what it draws.

```sh
carto style set map.bcarto <rivers> --json - <<'EOF'
{"rules": [{"name": "rivers", "symbol": {"layers": [
  {"type": "stroke", "color": "#1565c0", "width": 1.2, "smooth": 2, "arrows": {"end": true}}]}}]}
EOF
```

## Attribute table

A vector layer's rows are read a page at a time (`Database::query_table`, the session's
and `Engine.queryTable`): every column but the geometry, each cell typed by its DuckDB
column (boolean, integer, real, text, or DuckDB's own text for dates, lists and the rest),
with the row's `rowid` as its feature id and the number of rows the filter keeps. A page
holds 1 to 1000 rows from an offset; a sort column must be one of the table's, sorts
`NULL`s last either way and keeps ties in table order, so pages never overlap. The filter is
user SQL and is guarded as style SQL is: each statement built from it must parse as exactly
one `SELECT` before anything runs, and is prepared, then run, with no parameters, so a
smuggled `DROP TABLE` is `Multiple statements provided` and the table is untouched. A
filter is checked against the table alone (`check_table_filter`), so the render's
`view_bbox` means nothing there. `features_extent` and `zoom_to_features` (one undo step)
frame the chosen feature ids in the map CRS. Reads need no unlocked layer.

```sh
$ carto table map.bcarto <layer> --filter "CONTINENT = 'Africa'" --sort POP_EST:desc --limit 3
feature_id  featurecla       …  NAME      …
…           Admin-0 country  …  Nigeria   …
rows 1–3 of 51
$ carto table map.bcarto <layer> --limit 3 --json     # one object per row, as `carto sql`
```

The text form pads each column to its widest cell, cuts text at 40 characters and prints
`NULL` as `∅`.

## Field calculator

A layer's table gets new columns computed with SQL, which style SQL then reads like any
other column. `Session::add_column` adds one from an expression evaluated for every
feature, `set_column` recomputes an existing one, and `drop_column` drops one (never the
geometry). The expression can use the table's columns, any DuckDB function and the macros
above (`color_ramp`), but not the render parameters (`scale_denominator`, `view_bbox`):
it runs once, not per render. Without `--type` the column takes the expression's type
(a bare `NULL` makes a `VARCHAR`); with one (`DOUBLE`, `BIGINT`, `VARCHAR`, `DECIMAL(10,
2)`, …) the values are cast to it.

Each change is one undo step, so `Engine.undo` (or an agent's transaction) takes it back:
undoing an added column drops it, and undoing a recomputed or dropped column restores
every old value exactly, from a backup table (`__carto_undo_<n>`) kept while the step is
done and dropped when it is undone or leaves the history; a package opens without any
left behind. A change runs as one database transaction, so a value that fails part way
(a cast that fails for one feature; `TRY_CAST` is yours to choose) leaves the table as it
was. Feature ids (`rowid`) are kept, so label overrides keep their features, and so is the
geometry's R-tree index. The canvas rebuilds after each change, its undo and its redo.

Everything is checked before anything runs: the layer and its lock, the name (new, of
letters, digits, `_` and spaces, and not `rowid` in any case, which would hide the feature
ids; an imported `rowid` column is neither recomputed nor dropped), the expression (as
style SQL is: exactly one `SELECT` giving one value, so `1); DROP TABLE t; SELECT (1` is
`Multiple statements provided` and nothing of it runs), then the type. `Engine.checkColumnExpr` answers the expression check
alone, as `checkStyleSql` does; `Engine.addColumn`, `setColumn` and `dropColumn` make the
changes.

```sh
$ carto column add map.bcarto <layer> density --expr "POP_EST / ST_Area(geom)"
$ carto column set map.bcarto <layer> density --expr "POP_EST / ST_Area(ST_Transform(geom, 'EPSG:4326', 'EPSG:8857', true))"
$ carto column add map.bcarto <layer> millions --expr "round(POP_EST / 1e6)" --type BIGINT
$ carto column drop map.bcarto <layer> millions
```

Each `carto column` command saves the package.

## Style library

`carto_core::library` holds the style library (PLAN §3.2): JSON compiled in from
`crates/carto-core/assets/`, parsed once and checked by its tests.

- **Colour ramps** (`assets/ramps.json`): matplotlib's `viridis`, `magma`, `inferno`,
  `plasma` and `cividis` (9 stops); ColorBrewer's sequential (`Blues`, `Greens`, `Greys`,
  `Oranges`, `Purples`, `Reds`, `YlGnBu`, `YlOrRd`, `BuPu`, `GnBu`, `PuBu`, `PuRd`, `OrRd`,
  `YlGn`), diverging (`RdBu`, `RdYlGn`, `RdYlBu`, `BrBG`, `PiYG`, `PuOr`, `PRGn`,
  `Spectral`) and qualitative (`Set1`, `Set2`, `Set3`, `Dark2`, `Paired`, `Pastel1`,
  `Pastel2`, `Accent`) schemes at their largest class count; and `hypsometric`,
  `bathymetric` and `hypsometric-muted` for elevation. `color_ramp(name, t)` interpolates
  any of them, whatever its number of stops; names match ignoring case. `carto style ramps
  [--stops]` prints them.
- **Swatches** (`assets/swatches.json`): about 40 named colours that go together, grouped as
  Water, Land, Vegetation, Roads, Boundaries, Text and Neutrals (`carto style swatches`).
- **Presets** (`assets/presets/<id>.json`): complete styles for one kind of geometry, each
  with the words that pick it on import: `admin`, `water` (an obstacle to labels) and `land`
  for polygons; `rivers` (width by scale), `boundaries` (dashed), `roads` (cased, symbol
  levels) and `line` for lines; `places` (dot and `NAME` label by `POP_MAX`) and `point` for
  points. `land`, `line` and `point` are the defaults of their geometry.

The [thematic assistant](../docs/thematic-classification.md) uses the same library.
Tidewater, Ice and Rust, and Trail Signs are original sequential, diverging and
categorical ramps. The `watershed-area` and `population-circles` presets include
a thematic recipe for explicit field binding. The `trail-guide`, `road-guide`
and `boundary-guide` line styles also appear in the regular preset menu.
All five are opt-in and have no import match words.

An imported layer gets `library::default_style_for(name, geometry_type, columns)`: among the
presets for its geometry (polygon, line or point by the type's name; anything else polygon)
the first, in the order above, whose match word is a whole word of the layer's display and
file names (lower-cased, split on `_`, `-`, spaces and digits), else the geometry's default.
So `ne_110m_rivers_lake_centerlines` (lines) gets `rivers`, `ne_110m_lakes` gets `water` and
`ne_110m_admin_0_countries` gets `admin`. The `places` label reads the first column called
`name` or `name_en` (any case) and is left out when there is none; its priority is a
`pop_max` column when there is one, else 0.

```sh
carto style presets                                # id, geometry, name, description
carto style apply map.bcarto <layer> water         # one undo step; saves the package
```

`Session::list_style_presets`, `apply_style_preset`, `color_ramps` and `swatches` (and the
`Engine` methods of the same names) give the app and the agent the same library.

## Labels

[Label placement and publication review](../docs/label-placement.md) covers the
native inspector, first-nonblank names, map-frame preflight and `carto label inspect`.

A `label` symbol layer gives each feature a text. Its `text`, `size` (points),
`color`, `priority` and its halo's `color` and `width` are constants or SQL like any
other property (the text is read as text, so `NAME`, `upper(NAME)` or `NAME || ' ' ||
POP_MAX` all work; a `NULL` or blank text means no label for that feature; where SQL
gives a halo colour or width that cannot be used, the halo is white or 1 point wide,
with a warning):

| Property | Default | Meaning |
|----------|---------|---------|
| `text` | required | The label's text. A manual text override takes precedence even when the expression is blank. |
| `shield` | none | `road`, `trail` or `callout` with 4 pt padding, one fitted straight label per feature |
| `suppress_duplicates` | `false` | One automatic request per exact name and class. Hand edits have precedence. |
| `size`, `color` | `10`, `#000000` | Font size in points, fill colour |
| `font` | system font | `{"family": "Helvetica", "weight": 600, "italic": false}` |
| `halo` | none | `{"color": "#ffffff", "width": 1.5}`: outline colour and width in points (width `1` when left out, none when `0`) |
| `placement` | by geometry | `{"type": "point", "offset": 2, "leader": 12, "leader_color": "#90a4ae", "leader_width": 0.75}`, `{"type": "line", "repeat": 200, "upright": true}` or `{"type": "polygon", "follow_shape": false}` |
| `priority` | `0` | Higher places first, across all layers, e.g. `{"sql": "POP_MAX"}` |

Labels are not drawn with their layer. `build_scene` collects every layer's labels,
measures their text, generates candidates (`carto-labels`: eight positions around a
point, with leader lines farther out when `leader` is set, drawn `leader_width` points
wide in `leader_color`, the text's colour by default; positions curved along a line,
repeated every `repeat` points (at most once per label width), avoiding sharp bends
and kept reading left to right; the pole of inaccessibility of a polygon's largest
part), and places them in one pass, by priority, so that none overlaps another, a
marker, or the symbols of a layer whose style is an obstacle. Placement is greedy
with an R-tree, then refined within a fixed budget (moving placed labels to make room,
annealing moves from a fixed seed), and deterministic. The placed labels form a
`labels` group drawn above all layers, with one group per layer inside it that carries
the layer's opacity times its group layers' and its blend mode (a group's, when its own
is normal); labels that do not fit, or would leave the view, are dropped with one
warning per layer.

**Obstacles.** A vector style's `"obstacle"` says which of its layer's symbols keep
other layers' labels off: `true` its strokes and the interiors of its filled polygons
(no city label inside a lake), `"outline"` its strokes only (lines and polygon
outlines: labels may sit inside the polygons, clear of their edges), `false` (the
default) none. A layer's symbols never block its own labels, and markers block every
label whatever the flag says. Only the parts of obstacles in view count, so their
number does not grow as the map zooms in: strokes are cut into boxes along them, and
fills are clipped to the view and covered by one box per stretch of each 8-point band
the polygon reaches (`carto_labels::fill_obstacles`; holes stay free, a box reaches
past the polygon by less than a band).

**Follow shape.** `{"type": "polygon", "follow_shape": true}` runs the text along a
polygon at least twice as long as it is wide (by the spread of its area along and
across its principal axis: Chile, Italy, Malawi, a crescent lake; not Brazil or
Tanzania, which are labelled at their pole as without the flag). The text curves along
the centreline of the polygon's largest part, the smoothed middle of cuts across its
axis wherever the polygon is at least 1.25 text heights across (measured across the
line, not along a cut that crosses it at a slant: the cut scaled by the line's angle,
or a disc that wide fitting on it, so a bay or a bulge on one side does not stop the
line), as a line label does (upright, within the bend limit, the text's width measured
along the curve), at the positions where the whole text, its height around the
baseline, stays inside the polygon, not only its baseline: no edge or vertex of the
polygon, a hole's included, may pass through that band. Where it does not fit there,
it runs straight along the longest chord through the pole within 60° of horizontal,
when the text along it stays inside the polygon too, and then sits at the pole.

**Overrides.** A label can be placed, turned, hidden or reworded by hand per feature
(PLAN §3.3) while its text stays live. Overrides are stored on the layer (not its
style, so `carto style set` and presets leave them alone) keyed by feature id, the
row's `rowid`; a feature labelled by two label symbol layers gets the same override
for both. `position` is where the label's anchor (the centre of its first baseline)
goes, in the layer's CRS (longitude and latitude for Natural Earth), so it stays put
across zooms and changes of projection: the label is drawn there whatever is in the
way, other labels keep clear of it, and when the anchor is farther from the feature
than the text is high (outside its polygon, off its line or point) a leader in the
placement's leader style joins the feature's nearest point to the label's edge.
`rotation_deg` (clockwise) turns the label about its anchor, fixed or automatic (text
along a line keeps to the line); `hidden` drops it with no warning; `text` replaces the
style's. Each edit is one undo step (`Session::set_label_override`,
`clear_label_override`, `clear_label_overrides`; `Engine.setLabelOverride` and friends
in the app). Every label in the SVG export carries its feature's `data-id` and is
named `<layer>.<fid>` after its layer's labels group (Illustrator profile: the name
encoded as Illustrator does). After a canvas frame, `Session::placed_labels` lists the
labels drawn with their boxes in canvas points, and `label_anchor_from_canvas` turns a
canvas point into a position in a layer's CRS, so the app does no CRS math.

```sh
fid=$(carto sql --db map.bcarto/data.duckdb \
  "SELECT rowid FROM ne_110m_admin_0_countries WHERE NAME = 'France'")  # {"rowid":43}
carto label set map.bcarto <countries-layer> 43 --position=-5,45.5   # into the Bay of Biscay
carto label set map.bcarto <countries-layer> 43 --rotation 15 --text "République française"
carto label set map.bcarto <countries-layer> 12 --hide               # --show brings it back
carto label list map.bcarto <countries-layer>   # 43  position=-5,45.5  rotation=15  text="…"
carto label clear map.bcarto <countries-layer> 43   # or without a feature id: every label
```

The plan budgets the label pass at 100 ms for 5 000 candidates. `cargo bench -p
carto-labels` times and asserts the placement step alone (5 000 point candidates in
4–6 ms on an M3 Max); CI runs it with `-- --test`. It is also a regression gate against
a stored baseline (PLAN §7) on one machine: `make bench-labels-baseline` saves
criterion's timings as the baseline `main` (`BASELINE=name` for another), and `make
bench-labels` after a change compares with it and fails when a benchmark's median is
more than 20 % slower (`TOLERANCE` in `benches/place.rs`). CI keeps to the absolute
budget: hosted runners vary from run to run by more than that. `cargo run -p
carto-session --example label_pass_time` times the whole pass, text shaping and
candidate generation included, on Natural Earth countries, rivers and places (2 565
candidates at the world view, 1280×800 pt): about 15 ms in the debug engine `make app`
builds (`carto-labels` is optimized in dev builds; unoptimized it took 136 ms), 3–4 ms
over Europe.

```sh
carto style set map.bcarto <places-layer> --json - <<'EOF'
{"rules": [{"name": "places", "symbol": {"layers": [
  {"type": "marker", "shape": "circle", "size": 4, "fill": "#e53935"},
  {"type": "label", "text": {"sql": "NAME"}, "size": 11, "color": "#222222",
   "halo": {"color": {"sql": "CASE WHEN ADM0CAP = 1 THEN '#fff59d' ELSE '#ffffff' END"},
            "width": 1.5},
   "placement": {"type": "point", "leader": 14, "leader_color": "#e53935"},
   "priority": {"sql": "POP_MAX"}}]}}]}
EOF
carto style set map.bcarto <lakes-layer> --json - <<'EOF'
{"obstacle": true, "rules": [{"name": "lakes", "symbol": {"layers": [
  {"type": "fill", "color": "#90caf9"}]}}]}
EOF
```

## Raster layers

`carto add` adds a GDAL raster (a GeoTIFF, or an `http(s)://` URL of a cloud-optimized
GeoTIFF, read through `/vsicurl/`) as a raster layer that reads the file in place, by its
absolute path; a file with vector layers is imported as before (`is_raster_file` tells them
apart without reading features; `Session::import_file`, `Engine.import_file` in the app's
File › Import Data…, routes by it).
One or two bands draw the first through viridis, three or more as RGB (with the band GDAL calls
alpha as the alpha).

```sh
carto add map.bcarto dem.tif
carto style get map.bcarto <dem-layer>
carto style set map.bcarto <dem-layer> --json \
  '{"bands":{"type":"single_band","band":1,"ramp":"hypsometric","min":0,"max":4000}}'
carto style set map.bcarto <image-layer> --json '{"bands":{"type":"rgb","levels":{"gamma":2.2}}}'
```

The raster style, every field optional (the defaults shown):

```json
{"bands": {"type": "single_band", "band": 1, "ramp": "viridis",
           "min": null, "max": null, "interpolate": true},
 "resampling": "bilinear",
 "nodata_transparent": true}
```

- `ramp` is a library ramp (`carto style ramps`) stretched from `min` to `max` (unset: the
  band's approximate minimum and maximum, computed once from an overview), or stops at data
  values, `[[0, "#2166ac"], [1000, "#f7f7f7"], [3000, "#b2182b"]]`. `interpolate: false` steps:
  a named ramp becomes as many equal classes as it has colours, stops hold their colour up to
  the next.
- `{"type": "rgb", "red": 1, "green": 2, "blue": 3, "alpha": 4, "levels": {"black": 0,
  "white": 255, "gamma": 1}}`: each channel is `((v - black) / (white - black)) ^ (1 / gamma)`,
  clamped; a gamma above 1 brightens.
- `resampling` is `nearest`, `bilinear` or `cubic`; `nodata_transparent: false` draws the
  nodata value as a value. Outside the raster is always transparent.

**Reading.** A raster layer is read for the view at two samples per point
(`RASTER_SAMPLES_PER_POINT`): sharp on a Retina canvas and in a 144-dpi export; a 300-dpi
export draws those samples scaled up (a resolution-aware read is a follow-up, with #164), and
a page over 16 M samples reads fewer. A north-up raster in the map CRS is read straight from
the file with a fractional window, so it stays aligned zoomed in; any other is warped into the
view with `GDALWarp`, which marks what lies outside the raster in an alpha band and, with
`CHECK_WITH_INVERT_PROJ`, leaves out what lies beyond the projection's domain. Both let GDAL
read the overview that fits the samples, so a COG with overviews is not read at full resolution
at the world view (`RUST_LOG=carto_data=debug` logs each read's window and buffer). The dedicated
raster worker retains readers, reopening a local file when it changes. A raster that cannot
be read produces a render warning: `layer “dem”: could not read dem.tif: <GDAL's message>`.

When an extremely wide projected view falls between GDAL's automatic overview samples,
forward samples of the visible source footprint supply a conservative resolution estimate.
Ordinary views retain GDAL's automatic selection, and close views retain source-pixel detail.
Initial fits of axis-aligned geographic rasters use the map projection's shared latitude
limits, so a global raster's poles do not expand a Mercator view to near-infinite coordinates.

### Remote COGs and background loading

Use **File › Add from URL…** to add an HTTP(S) raster in the app, or
`carto add map.bcarto 'https://example.com/imagery.tif'` in the CLI. The project retains the
URL; it does not download a complete copy into the package. GDAL uses `/vsicurl/` range reads
and available overviews for the requested window. Signed and extensionless URLs are accepted;
the engine does not set `CPL_VSIL_CURL_ALLOWED_EXTENSIONS`.

`RasterLoader` runs canvas raster reads on one process-wide `carto-raster` worker, independently
of vector scene assembly. Completed windows trigger progressive redraws. Superseded requests
are skipped before they start; an in-flight GDAL read finishes normally. Exports wait for the
complete raster window on the same worker. During pan or zoom, an overlapping cached raster
with the same source, style, CRS, data and cache directory remains in its map position while
the new window loads; vectors advance independently. Without a compatible image, the pending
raster stays empty. Current opacity and visibility still apply to the cached image.
Each scene cache retains at most 64 decoded windows
per layer and 256 MiB across layers, with least-recently-used eviction. Window keys include
source/style, projection, sample-grid-snapped extent, output size, data version and effective
cache directory.

Raster import metadata is prepared outside the engine lock before adding the layer. Inspector
metadata reads likewise copy the source and effective cache directory under the lock, then open
the source after releasing it. Style edits use `prepare_raster_style` off the main actor and
engine lock, followed by `apply_prepared_raster_style` on the main actor together with document
Undo registration. A changed source, style or cache directory rejects the prepared edit; the
layer must also be unlocked when it is applied.

The following process defaults are installed once, only when the corresponding GDAL option or
environment variable is unset. Existing values, including an explicitly empty value, take
precedence; set overrides before launching the app or CLI.

| Option | Default |
|---|---|
| `GDAL_HTTP_MULTIRANGE` | `YES` |
| `GDAL_HTTP_MERGE_CONSECUTIVE_RANGES` | `YES` |
| `CPL_VSIL_CURL_CACHE_SIZE` | `256000000` bytes |
| `VSI_CACHE` / `VSI_CACHE_SIZE` | `TRUE` / `25000000` bytes |
| `GDAL_CACHEMAX` | `512` MiB |
| `GDAL_HTTP_CONNECTTIMEOUT` / `GDAL_HTTP_TIMEOUT` | `10` / `30` seconds |
| `GDAL_HTTP_USERAGENT` | `BetterCartography/<crate version>` |

Remote opens also default `GDAL_DISABLE_READDIR_ON_OPEN=EMPTY_DIR` on their thread to avoid
directory and sidecar requests; the setting is restored afterwards, so local world files and
external overviews remain available. These GDAL range/block caches and decoded COG windows
are in memory. Remote COG reads have no persistent disk cache or offline guarantee; the separate
XYZ/PMTiles tile caches do not turn a COG URL into an offline source.

## Export

`carto export` writes SVG (`carto-render::svg`), PNG, GeoTIFF (8 or 16 bits) or JPEG; the
format comes from `--format` or the extension of `--out` (`.svg`, `.png`, `.tif`/`.tiff`,
`.jpg`/`.jpeg`).

**Geometry.** A map is laid out in points (1/72 in), the unit of every style length. A raster
export has a page in points and a resolution: `--width/--height` in pixels give a page of
`pixels × 72 / dpi` points, `--page WxH` in millimetres one of `mm / 25.4 × 72` points and
`round(mm / 25.4 × dpi)` pixels. The display list is built once for the page, so the scale
denominator that styles and scale ranges see is the paper scale, and labels are placed once
for the whole page; it is drawn at `dpi / 72` pixels per point, so a 1-point stroke is 4.2
pixels at 300 dpi. At 72 dpi one pixel is one point, as `carto render` draws. The extent (the
view, or `--extent`) is grown to the image's aspect ratio and spans the image edge to edge.

PNG and GeoTIFF embed the selected print resolution, as JPEG does. PNG stores square-pixel
`pHYs` in integer pixels per metre, rounded to the nearest representable value (300 dpi is
11811 pixels/metre, or 299.9994 dpi); extreme values are clamped to 1–4294967295 pixels/metre.
GeoTIFF stores X/YResolution with ResolutionUnit in inches, independently of its map CRS,
geotransform and world file. TIFF rational tags preserve fractional DPI to format precision.

**Extent.** Every format exports the package's view unless `--extent` names another one:
`minx,miny,maxx,maxy` in map CRS units, as `carto render --extent` takes it, or `all`, the
extent of every layer padded 5 % (`Session::data_extent`, what Zoom to All shows). It is
widened to the page's aspect ratio around its centre, never cropped, and the package is not
changed, so the app exports another extent without an undo step or moving the canvas.

```sh
carto export map.bcarto -o world.svg --extent all
carto export map.bcarto -o alps.png --extent=650000,5700000,1800000,6100000
carto export map.bcarto -o a1.png --page 594x841 --dpi 300 --progress   # 7016 × 9933 px
carto export map.bcarto -o map.tif --dpi 150 --world-file --compress deflate
carto export map.bcarto -o map16.tif --bits 16 --compress deflate        # UInt16 bands
carto export map.bcarto -o map.jpg --quality 85                          # and map.jgw, map.prj
carto export map.bcarto -o clear.png --transparent
```

**Tiles.** `render_tiled` draws tiles of at most 2048 px a side on one small surface, under
whole-pixel offsets, and hands each row of tiles to the writer as a strip: memory is one strip
(width × 2048 × 4 bytes) plus a tile, whatever the height. An image of one tile is byte for
byte a single-surface render. With more tiles, anti-aliased edge pixels differ by up to about
60 of 255 levels, invisibly (`tiled_rendering_matches_one_surface`): Skia chops path edges at
each tile's bounds before scan conversion, which re-quantizes their slopes. The PNG writer is the
`png` crate's streaming encoder (RGB on paper, RGBA with `--transparent`); `render_png` goes
through it too, so `carto render` and `carto export` of the same size write the same bytes.
`StripRenderer` hands out the same strips one at a time, for writers that pull rows (JPEG) and
for 16-bit strips.

**GeoTIFF.** Every TIFF is a GeoTIFF: GDAL's GTiff driver, tiled, LZW by default (`--compress
deflate|none`), BigTIFF when it could pass 4 GB, 3 bands or 4 with unassociated alpha, the
geotransform `[min_x, px, 0, max_y, 0, -px]` (square pixels) and the map CRS as WKT. LZW and
DEFLATE use `PREDICTOR=2` (horizontal differencing), which shrinks flat fills further.
`BIGTIFF=IF_SAFER` takes BigTIFF for a compressed image past 2 GB uncompressed, so a 30 000 ×
20 000 export is a BigTIFF at 8 bits (2.4 GB uncompressed) as at 16 (4.8 GB).
`--world-file` (or `--tfw`) also writes `<stem>.tfw` (`.pgw` for a PNG), whose last two lines
are the centre of the top-left pixel, and `<stem>.prj`, for software that ignores GeoTIFF tags.
The view's rotation is not drawn, so the world file describes the image exactly.

**16 bits.** `--bits 16` (TIFF only) draws the tiles into a 16-bit Skia surface
(`R16G16B16A16UNorm`), so blends and anti-aliasing keep 16 bits, and writes `UInt16` bands;
rounded to 8 bits the image is the 8-bit export within the golden threshold
(`polygons_3857_16_bit_tiff`). Should Skia's CPU raster ever refuse that colour type, the
strips are drawn at 8 bits and widened on read (`StripRenderer::widened`), still a valid
16-bit file but without the extra precision. Tiles are 1024 px a side at 16 bits, so a strip is
the same 245 MB at 30 000 px wide as an 8-bit one.

**JPEG.** `--format jpeg` or a `.jpg` extension, `--quality 1–100` (default 85), always with
`<stem>.jgw` and `<stem>.prj`, since a JPEG holds no georeferencing. A JPEG has no alpha, so
`--transparent` is refused, and it is at most 65 535 px a side. The encoder is the
`jpeg-encoder` crate (pure Rust, MIT/Apache-2.0 with the IJG notice: this software is based in
part on the work of the Independent JPEG Group), writing a baseline, interleaved JPEG with
standard Huffman tables, chroma 4:2:0 below quality 90; it asks for rows top to bottom and each
strip is drawn when it reaches it, so memory is one strip, a tile and one row of MCUs.

**Memory, 30 000 × 20 000 px** (M3 Max, `huge_*_is_bounded` in `carto-session`, peak RSS):
PNG 353 MB, 8-bit LZW TIFF 930–1010 MB, 16-bit DEFLATE TIFF 1000 MB, JPEG (quality 85)
356 MB. A TIFF adds GDAL's blocks for one strip to the strip itself.

**Jobs and cancellation.** `Session::prepare_raster_export` builds the scene (this part is not
cancellable) and returns a `RasterExportJob` holding the display list and nothing of the
session; `RasterExportJob::run` renders and writes it, calling back after each strip. Returning
`false` cancels: the partial file is deleted and the error is `SessionError::Cancelled`. In the
app, `Engine.prepare_raster_export` takes the engine lock only for the scene, and
`RasterExportJob.run` runs on a background thread with an `ExportListener`, so the canvas keeps
drawing during an export.

## Golden images and SVG snapshots

`carto-render/tests/golden.rs` renders small inline fixtures (polygons with a hole,
solid and dashed lines, point markers, districts styled by a SQL colour ramp and
filter, a road network styled by scale-ranged rules with symbol levels at three
zooms, point, line and polygon labels in Helvetica, town labels kept off polygons flagged
as obstacles with halos from SQL, a crescent lake's name curved along it with
`follow_shape`; Web Mercator and Equal Earth) and the
projection corpus (Natural Earth's countries and rivers in six projections, below; skipped
without `make fixtures`) at 320×200 and compares them with the PNGs in
`carto-render/tests/golden/` through `carto_testkit::golden::assert_png`. The score is a
perceptual DSSIM (multi-scale SSIM per 64×64 tile, worst tile wins) and fails above
`golden::THRESHOLD` (0.02): a stroke one pixel wider or a missing marker fails,
anti-aliasing noise passes, and calibration tests in the same file hold the threshold
to that. Each inline scene's display list is also written as SVG (Illustrator profile,
so ids come from layer names rather than random layer UUIDs) and compared with
`<scene>.svg` after `carto_testkit::svg::normalize`, by `svg::assert_snapshot`; the
labels scene's snapshot holds the placed labels as `<text>` and `<textPath>` with their
halos. The projection corpus is compared as PNG only.

```sh
cargo test -p carto-render --test golden                   # compare
UPDATE_GOLDEN=1 cargo test -p carto-render --test golden   # rewrite the references
```

Look at rewritten references before committing them. A failure writes
`<name>.actual.png` and `<name>.diff.png` (the reference dimmed, differing pixels in
red) to `engine/target/golden-diffs/`, which CI uploads as the `golden-diffs` artifact.

## Projection domains

A geographic layer (one whose CRS GDAL reads as geographic, in degrees or grads,
`carto_data::is_geographic`, however it is spelled: WGS 84, NAD83, ETRS89, OGC:CRS84,
`EPSG:4283`, a WKT definition; #115) is clipped to the map projection's domain before
DuckDB projects it, and split where the projection cuts the globe open
(`carto_data::domain`, #12), so nothing streaks across the map or runs off to infinity.
A feature wholly outside the domain is left out of the render and of the extent the map
zooms to. A geographic layer on another prime meridian (Batavia (Jakarta), Madrid 1870,
NTF (Paris) in degrees) stores longitudes east of it, so its domain is shifted by the
meridian's offset, which GDAL gives (the `+pm` of the PROJ string it exports), and it is
cut where the map is, as the same data in WGS 84 is (#121). Which edge of the cut is
closed follows PROJ, which wraps longitudes at Greenwich's ±180° after applying the
meridian, so vertices on the layer's copy of Greenwich's antimeridian (−182.34° for
Paris) need no clip on a Greenwich-centred map, as WGS 84's ±180° vertices do not
(#136). A layer in grads (EPSG:4807, NTF (Paris), 400 grads to the circle from the
Paris meridian) gets the domain drawn in degrees and scaled into grads, every coordinate
divided by 0.9, so it too is clipped and split where the same data in WGS 84 is (#132).
The cut is judged in the layer's own datum: where PROJ shifts the datum on the way to
the map (EPSG:4807 by some hundred metres), a line across the cut meets it that far
from where WGS 84 data would.

| Projection method (PROJ) | Domain |
|--------------------------|--------|
| Mercator (`merc`, `webmerc`) | ±85.0511°, cut at `lon_0 ± 180°` |
| Other cylindrical, pseudo-cylindrical and pseudo-conic (Equal Earth, Robinson, Mollweide, …) | the globe, cut at `lon_0 ± 180°` |
| Albers, equidistant conic | the same, stopping 1e-6° short of the poles, which they draw as arcs |
| Lambert conformal conic | the same, stopping 30° short of the pole at infinity |
| Interrupted Goode and Mollweide (`igh`, `igh_o`, `imoll`, `imoll_o`) | the same, also cut along their interruptions |
| Lambert azimuthal equal-area, azimuthal equidistant | all but 10° around the antipode |
| Stereographic (polar, oblique, UPS) | 142° around the centre |
| Orthographic; gnomonic | 89°; 60° around the centre |
| Near-sided perspective, geostationary | the visible cap, less 0.5° |
| Transverse Mercator, UTM, Swiss oblique Mercator | 80° around the centre |

The method and its centre come from the PROJ string GDAL exports for the CRS. The
CRS's area of use only stands in for a centre the string leaves out; it never limits
the domain, so Europe's LAEA (EPSG:3035) shows the whole globe but the antipode.
Clipped edges are densified, so on the map they follow its curved edge.

Known limitations:

- Other methods (Cassini, oblique Mercator, rotated pole, …) are not clipped; a
  feature PROJ cannot project there is skipped with an "unprojectable feature"
  warning.
- Layers stored in a projected CRS are not clipped.
- Longitudes beyond ±360° are not supported.
- Only the edges clipping adds are densified: a long edge in the data, such as a
  border along a parallel with a vertex at each end, is still drawn straight where
  the projection curves it.
- Polygons the data itself splits at ±180° (Natural Earth's Fiji, Russia,
  Antarctica) keep that seam, and it is stroked where the map is not cut there
  (azimuthal projections, maps centred away from Greenwich).

## Projections

`set_crs` (`carto crs <package> <crs>`) takes an authority code (`EPSG:8857`, a bare
`8857`, `ESRI:54030`), a PROJ string or WKT. Three helpers back the projection picker
(#26); each is in `carto-session`, `Engine` and the CLI:

- **The catalog** (`carto_data::crs_catalog`, `search_crs`, `carto crs search <query>
  [--limit 20]`): every geographic 2D and projected CRS of the Earth in the PROJ database
  GDAL links (EPSG, ESRI, IGNF and OGC, about 9 400; the IAU's planetary register is left
  out), with name, kind, deprecated flag, area of use, its lon/lat bounds and the projection
  method, read once (`OSRGetCRSInfoListFromDatabase`, under 100 ms). A search is
  case-insensitive: an exact `AUTH:CODE` or bare EPSG code first, then names starting with
  the query, then names, areas and methods containing every word of it (a country adjective
  such as `swiss` also finds `Switzerland`), deprecated entries after current ones.
  `carto crs search lv95` prints `EPSG:2056  CH1903+ / LV95  projected  Liechtenstein;
  Switzerland.`
- **Suggestions** (`suggest_crs`, `carto crs suggest <package>`): from the data's extent
  in longitude and latitude, after `skills/projection-selection.md`, each rule adding to
  the list in turn: 150° of longitude or 100° of latitude or more, Equal Earth, Robinson
  and Winkel Tripel; centred beyond ±70°, the polar stereographic (`EPSG:3995`,
  `EPSG:3031`); 20° to 150° of longitude, a Lambert azimuthal equal-area PROJ string centred
  on the data and, when it is wider than tall, an Albers conic with standard parallels at
  1/6 and 5/6 of its latitudes; under 20°, the five smallest current projected EPSG or ESRI
  CRSs whose area of use holds the extent (within 5 % of its larger side, at least 0.1°),
  equal areas going to EPSG and then the lower code, so LV95 (`EPSG:2056`) comes before
  LV03 (`EPSG:21781`) for Switzerland. An empty project gets the world's list. Areas of use
  are boxes, so a neighbour whose box holds the data (France's Lambert-93 for Switzerland)
  can be suggested after the grids made for it.
- **Previews** (`preview_in_crs`, `carto crs preview <package> <crs> -o out.png [--width
  480 --height 300]`): the map in another CRS as PNG, zoomed to the data (the whole
  projected globe without data), on white, without labels and with at most 300 000 vertices
  a layer (`carto_render::build_scene_with` and `SceneOptions`). The CRS is validated as
  `set_crs` validates it, and nothing changes: not the project, its history, the canvas's
  scene cache or the render warnings. It holds the engine lock while it renders, so the app
  asks for small images (about 240 × 150) off the main thread, one at a time.

## Canvas rendering

The canvas never waits for the database (#10). `Session::render_into_texture` takes
its scene from the scene cache (`carto_render::cache`), which builds scenes on a render
thread with connections of its own (`Database::try_clone`):

- A frame whose scene is built draws it. A live frame (a gesture, a resize) draws the
  cached scene moved and scaled into place while the project is unchanged, the zoom has
  drifted at most 2× and the view stays within what the scene read.
- Any other frame (the settled frame of a new view, an edited layer, new data) asks the
  render thread for its scene and draws the cached one moved into place meanwhile, or
  paper before the first; `last_frame_was_stale` says so. The scene observer
  (`Session::set_scene_observer`, `Engine.set_scene_observer` with a Swift
  `SceneObserver`) hears, on the render thread, when the scene is ready; the app's canvas
  then redraws. Only the newest request is built.
- A build that finishes after a newer request, or after a frame stopped wanting it (a
  frame that draws the scene it has without asking for another withdraws a pending
  request), is late. It reaches the screen only when it shows the map the newest request
  asks for at another view, as during a pinch past 2×, which asks for a scene on every
  frame: it is then a closer stale picture than the one it replaces. Any other late build
  (an edit superseded by the next, an undone edit) is dropped and never shows.
- On the render thread each table-backed vector layer is built on its own, those missing
  in parallel (rayon), then assembled with the label pass. Layers are kept per layer
  source, style and name, map CRS, viewport and data version (bumped by imports): a style
  edit rebuilds that layer, opacity, blend mode and visibility none, and an undo is
  assembled from the cache. The data version is unique in the process, so two documents
  showing the same layer never share its cached picture. The result is the display list
  `build_scene` gives, which `render_png`, the SVG export and the CLI keep building
  synchronously, except for the canvas's vertex budget below.
- After a change of map CRS the old scene is in other units, so the stale frame is paper.

A layer's query reads the view grown by its own width and height on every side
(`scene::query_rect`), mapped into the layer's CRS with GDAL (`carto_data::layer_window`,
the same sampling as `view_bbox`) and written as `ST_Intersects(geom,
ST_MakeEnvelope(…))` with literals, which DuckDB answers from the R-tree index every
import builds; at a projection's edge the whole table is read. For a geographic layer
the rectangle is clamped to the world and reaches a pole in view at every longitude, in
the layer's own units (east of its prime meridian, which GDAL applies; for a layer in
grads, ±100 grads at the poles and the world below in grads, #132). On another
prime meridian than Greenwich the world is widened by the meridian's offset on both
sides (−182.34..182.34 for Paris, `world_lon_reach`), so data stored past that
meridian's ±180°, as PROJ writes Greenwich's −180..180 for a Paris layer, is read as in
WGS 84 (#136); `view_bbox` follows the same rule. A Greenwich-based layer stored 0..360°
still lies partly outside a window clamped at ±180°.
Geographic is what GDAL reads in the layer's CRS (`carto_data::is_geographic`), however
it is spelled (`EPSG:4283`, WKT), with a list of common names only for a definition GDAL
cannot parse. Rows come back in table order whichever way DuckDB reads them (an R-tree
scan yields the tree's order), so overlapping features stack alike with and without a
window. On the canvas a layer draws at most `VERTEX_BUDGET` (2 M) coordinates: the
features in view first, then those around it, each in drawing order, with a warning that
counts what it left out: each feature once, however many of the layer's rules leave it out,
and even when another rule draws it, as the canvas then lacks that rule's symbol for it.
The first feature in view that alone holds more than the budget is drawn even so, by every
rule that draws it, and the warning names it, so that no layer is blank at every zoom
because of one feature; zoomed out, generalization (below) has simplified it long before
it gets there, and zoomed in, the window leaves only the part near the view to draw.
Exports draw every feature.

### Generalization

Zoomed out, a layer's lines and polygons are read from a copy of its geometry simplified
for the scale (#11), so the world view of the 1:10 m countries draws about 78 000
coordinates rather than 550 000, and `build_scene` takes about 30 ms rather than 170 ms
(M3 Max, dev profile, `cargo bench --bench scene`), with no visible difference (DSSIM
0.003 at 1600 × 1000). The tolerance is 0.3 pt on paper
(`carto_data::generalization::TOLERANCE_PT`, under a pixel on a Retina canvas), which is
`scale_denominator × 25.4 / 72 / 1000 × 0.3` metres on the ground, rounded down to a
power of two: the bucket, `floor(log2(metres))`, from 1 (2 m, about 1 : 19 000) to 24
(16 777 km). A small zoom keeps the same bucket; at larger scales than bucket 1 the
table itself is read. The bucket's tolerance is converted to the layer's own units:
degrees at the equator (or grads) for a geographic layer, the CRS's linear unit for a
projected one; a layer whose unit GDAL does not know, and a layer of points, is never
simplified.

Each bucket is a table of its own beside the layer's, `<table>__gen<bucket>`, made by
the first render that needs it (`Database::generalized_source`): the table's `rowid` as
a column `rowid` and `ST_SimplifyPreserveTopology` of its geometry as `__carto_geom`,
with an R-tree index; nothing else is copied. The style query joins it to the table
`USING (rowid)` and reads, clips and projects its geometry, while feature ids, filters
and every style expression (`geom` and `rowid` included) still see the table, so labels,
the picture cache and feature ids are as before.

The join has a cost, which the query keeps small. Zoomed in to a town, a window is a
sliver of a large table: joined by feature id alone, DuckDB read the copy through its
index but the whole table to probe with it, every column the rule reads, which made a
windowed query on ten million short lines 15 to 30 times slower (about 1 ms raw, 15 to
30 ms joined). The window is therefore tested against both geometries, each through its
own table's R-tree index, and DuckDB joins two small sets of rows. On a million short
lines at 1 : 25 000 (M3 Max, dev profile, under load) `build_scene` then takes about as
long as from the table as stored (the `build_scene 1M lines 1:25k` bench, which fails at
1.5 times; joined by id alone it was 2.3 times); at 1 : 200 000 and 1 : 1 000 000, with
thousands of lines in view, it is 10 to 35 % faster than as stored, and 10 to 20 % slower
than the join by id alone, which pays for the second test there. A feature that only one of the two geometries meets the
window with lies within the tolerance of its edge. A filter of the rule that tests
`geom` is pushed into the table's scan beside the window, and DuckDB then reads the
table whole, as it does without a copy.

Render threads make a copy once, under a process-wide lock, and remember which exist;
a render whose copies are known takes the lock only to look them up. The copies live in
`data.duckdb` and are saved with the package; they are disposable (dropping one costs
one rebuild), and an import drops the copies of the table it replaces once it has
replaced it: it reads the file without the lock, so renders of every open document go
on meanwhile. A table changed by hand with SQL keeps its old copies until they are
dropped (`DROP TABLE "<table>__gen<n>"`). `"generalize": false` in a layer's style
(`carto style set --json`, the style inspector's *Simplify when zoomed out*) draws its
geometry as stored at every scale. Exports take the same path: an SVG of the world
carries the simplified coordinates.

The Metal backend draws with 4× MSAA, so Ganesh tessellates large paths on the GPU,
from Skia pictures (`carto_render::picture`): each scene, and each layer the render thread
built, is recorded once and replayed by every later frame; runs of identical markers are
one sprite atlas in those pictures (exports draw every marker as its path). Pictures are
a cache of the display list, which stays what every backend consumes.

```sh
cargo run -p carto-session --example canvas_frame_time -- ../testdata/natural-earth/*.geojson
../testdata/fetch.sh --10m      # Natural Earth 1:10 m countries, rivers and places
cargo run -p carto-session --example canvas_frame_time -- ../testdata/natural-earth/ne_10m_*.geojson
cargo run -p carto-session --example canvas_frame_time -- --points 1000000   # GeoParquet
```

Earlier M3 Max measurements in the dev profile (`carto-render` and `carto-data` are optimized in dev
builds, like `carto-labels`), at 2560 × 1600 px, recorded frame times until the GPU was done
(the engine call alone in brackets): Natural Earth 1:10 m (about 850 000 path
coordinates at the world view) pans at 10.5 ms p50 and 10.7 ms p95 (7.2 ms) and pinches
at 11.2 ms p50 and 11.7 ms p95 (7.2 ms); the settled frame after a gesture redraws the
old scene in about 12.5 ms (8.3 ms), the render thread rebuilds in about 175 ms, and the
first frame of the new scene, which records its pictures, takes about 41 ms (33 ms). A
pinch on past 2× (`canvas_frame_time`'s third gesture) asks for a scene on every frame
beyond the drift bound and draws the cached one stale meanwhile; the first scene built
lands mid-gesture about 200 ms (14 to 15 frames) after the first stale frame, and the
frame it lands on, which records its pictures, takes about 42 ms (37 ms), the rest of the
pinch 11.5 ms p50 and 15 ms p95 (7.2 ms). A
million points imported from GeoParquet are on screen about a second after the first
frame; their pans take about 24 ms a frame (12 ms). A live resize allocates the
multisampled target for each new size: on 1:10 m its frames take 13 ms p50 and 42 ms p95.

### Release measurements — 2026-10-10 (#114)

Measured engine revision `74af8d8` on an Apple M3 Max (16 CPU / 40 GPU cores, 64 GiB),
macOS 27.0.1 (26A434), Xcode 27.0 (27A266a), Rust 1.97.1. The Rust Release profile uses
optimization level 3, thin LTO and one codegen unit. Each process imported a fresh session;
three Natural Earth 10m runs alternated with three million-point GeoParquet runs while
other builds and app interaction were paused. All six exited successfully. The texture
was 2560 × 1600 px at 2×, with 120 frames per gesture and EPSG:3857. Natural Earth used
countries, rivers, then populated places, with their default import styles **including
place-name labels**. The earlier dev figures above are historical, not an A/B comparison
of the same revision and configuration.

The table reports the median of the three runs' p50 and p95 statistics, and the largest
single frame across all three runs. Values are milliseconds **until GPU completion**;
they measure an offscreen texture, not frames presented by a display.

| Dataset | Phase | p50 | p95 | Maximum |
|---|---|---:|---:|---:|
| Natural Earth 10m | Cached pan | 3.25 | 4.02 | 10.48 |
| Natural Earth 10m | Cached pinch | 19.82 | 22.89 | 45.51 |
| Natural Earth 10m | Pinch past 2×, with rebuild | 18.40 | 23.09 | 68.39 |
| Natural Earth 10m | Live resize | 5.09 | 6.98 | 10.12 |
| 1M points | Cached pan | 27.40 | 28.94 | 40.66 |
| 1M points | Cached pinch | 34.40 | 39.61 | 40.71 |
| 1M points | Pinch past 2×, with rebuild | 33.91 | 39.83 | 133.40 |
| 1M points | Live resize | 25.68 | 27.87 | 190.04 |

The 10m map first appeared after 563–798 ms (median 566 ms); the million-point map after
1,008–1,016 ms (median 1,015 ms). During the deeper pinch, the new 10m scene arrived
586–605 ms after the first stale frame and its arrival frame took 38.87–68.39 ms.
For 1M points the corresponding figures were 882–897 ms and 121.58–123.64 ms. Settled
rebuilds on the render thread had median p50 costs of 108.95 ms and 823.39 ms;
the first fresh-scene redraw had median p95 GPU costs of 25.68 ms and 113.93 ms.
The 190.04 ms resize outlier in the point stress test remains in the maximum above.

These results do **not** establish the 60 fps target: the labeled 10m pinch exceeds the
16.67 ms budget, scene arrivals have distinct peaks, and the million-point stress test
exceeds the budget throughout. The on-screen trackpad, display-presentation and Instruments
review remains required; no M2 Air was available for this sample. The
[acceptance checklist](../docs/canvas-performance-acceptance.md) explains how to build an
optimized app with opt-in `CANVAS_METRICS`, replay gestures and inspect these phases.
[Raw samples and fixture hashes](../docs/performance/2026-10-10-release.txt) preserve every
phase, including engine-call durations and the expected label-collision warnings.

To repeat from `engine/`, build once with the workspace's unified dependency features,
then run the executable directly three times per dataset, alternating datasets:

```sh
cargo build --release --workspace --example canvas_frame_time
"${CARGO_TARGET_DIR:-target}/release/examples/canvas_frame_time" \
  ../testdata/natural-earth/ne_10m_admin_0_countries.geojson \
  ../testdata/natural-earth/ne_10m_rivers_lake_centerlines.geojson \
  ../testdata/natural-earth/ne_10m_populated_places.geojson
"${CARGO_TARGET_DIR:-target}/release/examples/canvas_frame_time" --points 1000000
```

### Scene performance gates

`carto add` and `Session::import_vector` read GeoParquet (`.parquet`, `.geoparquet`)
with DuckDB, which types the geometry column with the file's CRS.

`cargo bench --workspace --bench scene --profile dev` (in `carto-render`) asserts
budgets before criterion runs: `build_scene` and `render_rgba` of the Natural Earth
1:110 m world view within 100 ms each, and a cold canvas frame of a million-point
GeoParquet layer (render thread, then Metal when there is a GPU) within PLAN §4.7's two
seconds, every run cold; CI runs it with `-- --test`. The frame counts as the best of
three, and a miss is measured again before it counts. The two seconds are for an M2
MacBook Air, though, and a hosted runner takes 1.2 to 1.7 s, once 2.03 s in a slow
stretch (#134), so CI sets `SCENE_BUDGET_FACTOR=1.5`: a frame that misses two seconds
twice only warns up to 3 s and fails beyond. Without the variable, as `make
bench-scene*` runs it, two seconds hold. It is also a regression gate. On
one machine, `make bench-scene-baseline` saves criterion's timings as the baseline `main`
(`BASELINE=name` for another) and `make bench-scene` compares with it, as the label
bench does, failing a median more than 20 % slower (`BASELINE_TOLERANCE` in
`benches/scene.rs`). `scripts/bench-scene-ab.sh BASE` (`make bench-scene-ab BASE=…`, a
clean tree) builds the bench of BASE, checked out in place, and of the commit you were
on, then interleaves the two turn by turn: both executables run as servers that set up
the benchmarks' work, and the commit's asks them for one turn of a benchmark at a time,
base then head, head then base, 100 rounds of `build_scene` and `render_rgba` and 12 of
the first frame. A benchmark fails when the median of the rounds' head/base ratios is
more than 10 % above 1 (`TOLERANCE`). CI runs it on every pull request that changes the
engine, against the commit it merges into, in about a minute. Until #120 the script
benchmarked BASE and then the commit, one run after the other, and on a hosted runner
the second of two runs of the same code came out from 9 % faster to 31 % slower than
the first: the runner's speed drifts over seconds. Interleaved, two sides of the same
code differed by at most 2.6 % there, while a `build_scene` 30 % slower (a 6 ms spin)
failed.

Render threads are not joined. An `atexit` hook stops new builds and waits up to 5 s for
running ones when the process exits, since a query still running while `exit` tears
down DuckDB's and libarrow's state can crash the process on its way out.

### Joins

`carto join map.bcarto <layer> hdi.csv --on ISO_A3=code --columns hdi --prefix stats_`
adds file attributes to a vector layer. `--on KEY` uses the same key name on both sides;
omit `--columns` for every non-key field. Without `--prefix`, only conflicting names get
`<file_stem>_` prefixed. CSV/TSV/TXT and Parquet are read by DuckDB, GeoPackage attribute
tables/DBF by GDAL; XLSX requires the optional DuckDB `excel` extension to be installed.
The app exposes the same operation through **Join Table…** in the attribute pane.

The file key must be unique after conversion to the layer key’s type. Ambiguous keys are
refused rather than choosing an arbitrary match; NULL keys never match. The summary counts
matched layer rows, unmatched rows on both sides, and non-NULL file keys that could not be
converted. Unmatched layer values are NULL. All added columns are one undo step; the file’s
imported snapshot stays in the reserved `__carto_join_` namespace, so redo remains stable
if the file later changes or another file is imported. Ordinary imports cannot replace
these snapshots, and each subsequent join creates a new one.
Choose scalar attributes: list, array, map, struct, union, variant and geometry columns are
refused because updating nested values can change DuckDB rowids and detach feature labels.

### M1 reference world map

The `world-regions` preset colours Natural Earth countries by `REGION_UN` and labels
`NAME`, prioritised by `POP_EST`. Apply it to the countries layer from the app’s Preset
menu or with `carto style apply <project> <layer> world-regions`. Rivers, lakes and places
use their corresponding library presets.

To reproduce the M1 acceptance package and its 1600 × 1000 PNG and Illustrator SVG,
run `make fixtures` at the repository root, then from `engine/`:

```sh
cargo build --workspace --examples
target/debug/examples/reference_map /tmp/m1-reference-review
cargo test --workspace --test reference_map
```

Choose a new output directory; the example refuses to overwrite an existing package.
The example and test share one recipe. The test compares the image with
`carto-render/tests/golden/reference-world.png`, checks all region colours, one geometry
group per layer and editable label/halo text. Missing downloaded fixtures skip the test.

Open `reference-world.svg` in Illustrator 2026. Its Layers panel should show `Countries`,
`1 Seen & Flüsse`, `Rivers`, `Populated places`, and `labels` (with per-layer subgroups).
The unusual lake name deliberately checks Illustrator’s ID decoding. Text should remain
editable; replacing `Canada` should change its fill and halo text objects, then undo should
restore both. Compare the colours with `reference-world.png`. The cartographer’s visual
signoff remains the acceptance check in #28; the automated test does not replace it.


## Physical elevation sources

`carto terrain info` inspects a DEM without adding a layer or changing a project.
It reports the native source grid and pixel-corner affine, horizontal CRS,
selected band, raw nodata, scale/offset, physical height units, vertical reference,
assumptions and warnings. Statistics sample at most 1024 native positions by
default; they are not a whole-source min/max guarantee. Unknown units remain
unknown, and cannot produce metre statistics or an executable elevation source
until explicitly resolved.

```sh
carto terrain info /path/to/dem.tif --json
carto terrain info /path/to/feet-dem.tif --vertical-unit us-survey-feet --assume-crs EPSG:26910
carto terrain info https://example.org/elevation.tif --stats none
carto terrain info /path/to/mosaic.vrt --stats full
carto terrain info 'https://example.org/terrarium/{z}/{x}/{y}.png' \
  --encoding terrarium --zoom 12 --tiles 2133,1454,2134,1454
```

`--stats full` explicitly scans native source positions and can incur substantial
I/O. `--sample-count` changes only sampled statistics (1–65536 positions).
Terrain PNG inspection requires an explicit inclusive XYZ rectangle and zoom;
the engine never infers a global download from a template. Both `terrarium` and
`mapbox-terrain-rgb` decode RGB into metres before any elevation resampling. They
are separate from ordinary visual raster/tile import. HTTPS source identities
must omit credentials, queries and fragments; application callers can supply an
ephemeral URL resolver for authenticated requests.

The same read-only interfaces are available through `carto_session::terrain`:
`inspect_elevation_source`, `prepare_elevation_sources`, and a worker-owned
`NativeElevationProvider`. Inspection can retain unresolved metadata; successful
preparation establishes the source identity, processing grid and explicit
resampling policy. Preparation and native I/O run outside the document lock.
`TerrainReadControl` shares cancellation and a memory ledger across a job and
its retained output tiles. CLI inspection uses a 128-MiB job budget, including
reserved native raster scratch; total process memory is a separate measurement.
The document-command integration and native authoring workflow are subsequent M2
issues.

Preparation accepts numeric GeoTIFF/COG and ordinary 1:1 VRT mosaics with explicitly
resolved children. Resized/filtered VRT sources, dynamic pixel functions, warped
VRT control paths and untracked auxiliary files are rejected; acquire a
self-contained numeric GeoTIFF for those inputs. Independent source lists can
have mixed resolutions, with the shared provider doing the resampling. Linked
files and VRT children are fingerprinted during explicit
preparation, and subsequent changes invalidate the prepared snapshot. Remote COGs
must supply a strong ETag, length and exact conditional byte ranges. Remote bytes
use revision-scoped caches independent of M1 imagery. Empty successful tile
responses are errors; a confirmed HTTP 404 is recorded as missing terrain.

The processing grid must use projected metre coordinates with north-up square
cells. The provider resolves and pins one static horizontal PROJ operation and
its local resources; it performs no vertical datum correction. WGS84 ensembles
are usable for static maps, but named dynamic reference frames and explicit
coordinate epochs require support beyond this provider. Off-grid halo cells stay
invalid. Ordered sources use last-valid-source-wins composition.

Operations that need local projection grids currently require the audited PROJ
9.8.1 cache behavior and bounded numeric GeoTIFF grids with NONE/LZW/DEFLATE
compression. Their inspected decoded-cache bound is reserved before execution;
unsupported formats, layouts or oversized blocks are rejected. Grid-free
transformations do not have that exact-version restriction. The job ledger is
not a whole-process RSS limit; SQLite/native runtime baselines and allocator
overhead are measured separately during integrated qualification.

`FootprintCubicV1` samples decoded physical elevations with signed Catmull–Rom
weights widened for the mapped output footprint. It requires a valid containing
cell and every nonzero contributor, preserving overshoot instead of clamping or
renormalizing partial support. Large reductions can therefore expand missing
edges. Support, distortion or memory limits return an error rather than silently
changing the filter. The optional bounded IDW policy fills only closed small
holes from original valid donors and retains a separate filled-cell mask. See
`carto-terrain/tests/README.md` for the independent quality experiment and limits.

Terrain domain contracts for M2 live in `carto_core::terrain`; see
[ADR 0009](../docs/adr/0009-versioned-terrain-contracts.md). Project schema 2 migrates
v1 terrain without inferring missing units/CRS/grid settings; unresolved legacy
settings remain readable but cannot compute. Typed DAG validation, explicit validity,
managed-file references and checked metric grid addressing are shared by the later
source, execution and editor issues. This foundation does not yet render terrain.

## Tiled terrain execution

The shared executor supports physical Horn classic, Mark multidirectional,
physical slope/aspect fields, weighted scalar-shade combination, Gaussian/bilateral/
Perona–Malik elevation generalization, local-curvature light, finite-radius sky view,
and the preserved legacy classic/equal-four algorithms. Tone and linear-premultiplied color composition operate on typed graph
outputs. It does not yet add terrain to the canvas. `auto` uses Metal where admitted
and records equivalent CPU fallback reasons; `metal` requires actual GPU execution.

```sh
carto terrain run /path/to/dem.tif --vertical-unit metres \
  --processing-crs EPSG:2056 --origin-x 2600000 --origin-y 1200000 \
  --resolution 30 --width 2048 --height 2048 --tile-size 512 --backend auto
carto terrain benchmark --width 10000 --height 10000 --backend metal --budget-mib 256
carto terrain kernel-info
# Explicit typed graph; omission preserves the legacy classic default.
carto terrain run /path/to/dem.tif \
  --pipeline ../testdata/terrain/shading-reference/mark-pipeline.json \
  --vertical-unit metres --processing-crs EPSG:2056 \
  --origin-x 2600000 --origin-y 1200000 --resolution 30 \
  --width 2048 --height 2048 --backend metal
```

`run` prepares the source and streams tiles to a checksum and timing report; it
does not change a map or write an image. Grid origin is the upper-left pixel
corner in projected metres. `benchmark` streams an analytic 100M-cell source by
default and reports source generation, CPU/GPU stages, sink time and peak leased
terrain bytes. Source generation is not a native read/warp measurement, and leased
bytes are not whole-process RSS. The budget is capped at 2 GiB and one quarter of
physical RAM. Later integrated qualification measures process footprint and
interactive performance separately.

A supplied pipeline is the shared `TerrainPipeline` JSON (version 1), with typed
input IDs and a final Color output. Small [classic, Mark and combined example
graphs](../testdata/terrain/shading-reference/) are committed beside the pinned
reference recipe. `classic`/`multidirectional` choose explicit
algorithm versions; `combine_shade_v1` preserves ordered weights. Physical V1
requires complete 3×3 valid support; its one-cell outer rim is invalid. Legacy
algorithms retain their earlier edge/nodata behavior. The public runtime
`slope_degrees_v1` and `aspect_degrees_v1` fields use grid north, with flat aspect
undefined; degrees cannot enter shade Combine. These physical fields ignore
lighting exaggeration. The CPU/Metal numeric range, masks and equations are
specified in ADR 0009; see also
[shading reference methods](crates/carto-terrain/tests/shading-reference.md).

Generalization lengths are ground metres resolved against the selected processing
grid. `scale_blend_shade_v1` uses the explicit stored map-scale denominator, with a
clamped log interpolation between its two anchors. For standalone `terrain run`,
`--map-scale` is explicit (default25,000) and included in the timing report; it is
not derived from output DPI, viewport zoom or cell size. Runtime procedural graphs
containing a scale node require `CompiledTerrainPlan::procedural_with_scale`.

`carto terrain presets` emits six versioned Classic/Swiss-inspired starter records.
`carto terrain project <package> preset-builtin <layer> <preset-id>` applies one
through the existing undoable session command without changing source metadata,
managed assets or the project preset library. The exact defaults, support limits,
analytical/pinned comparison recipe and unresolved legacy policy are documented in
[generalization references](../testdata/terrain/generalization/README.md). Coastal
zeroes can smooth to heights below Horn's existing Metal precision admission;
Auto reports CPU fallback for that shade stage, while Metal mode explicitly fails.

`local_curvature_light_v1` estimates quadratic terrain structure over a complete
metric-radius box, then applies a bounded signed azimuth turn to physical Horn
lighting. It is a named approximation, not a reproduction of Brassel's method.
`horizon_sky_view_v1` produces visible-sky brightness from a finite stored radius
and explicit nested Preview/Final direction/spacing schedules. Vertical solid
angle is integrated analytically; four declared bilinear donors per sample are
strict dependencies, including zero-weight donors. Neither operation changes the
original elevation. The [illumination recipe](../testdata/terrain/illumination-reference/README.md)
stores scalar comparison graphs; append `shade_to_color_v1` when supplying one to
`terrain run`, whose stream always requests Final. Numerical admission can require
CPU at extreme height/spacing/conditioning settings: Auto reports the reason and
Metal mode fails explicitly. This is separate from the native preview/export gates.

The same implementation is exposed by `carto_session::terrain_execution`.
`TerrainScheduler` supplies bounded preview coalescing, independent export
cancellation and a generation check at result publication. It has one worker and
one in-flight command buffer. Output validity and filled masks remain explicit;
cached or caller-held results keep their memory reservations. Compilation refuses
unsupported active algorithms before source reads. Compiled Metal kernels are
embedded, so `kernel-info` works outside the repository without a GPU or shader
file lookup. `scripts/build-engine.sh` verifies those bytes before packaging the
XCFramework.

See [executor qualification](crates/carto-terrain/benches/README.md) for the
optimized benchmark command, recorded stages and explicit measurement limits.

## Editable terrain masks

Terrain pipelines support closed elevation/metre and slope/degree ranges,
wrapped aspect sectors with an explicit flat policy, project polygon coverage,
invert, union/intersection/subtraction, Gaussian feathering in metres, and relief
flattening. They remain typed stable-ID nodes through shared terrain commands,
presets and package reopen. A vector mask stores its layer ID and its own SQL
filter; a hidden layer still supplies geometry. Missing references are repairable
errors, never an unmasked result. Read their definitions without changing a map:

```sh
carto terrain project /path/to/map.bcarto masks TERRAIN_LAYER_UUID
carto terrain project /path/to/map.bcarto masks TERRAIN_LAYER_UUID --verify
```

Verification prepares pinned selected geometry on a worker and reports dependency
hashes; it does not refresh sources or edit the document. Coverage uses fixed 4×4
subcell sampling on the stored processing grid, not export DPI. An edit to selected
geometry invalidates its mask and downstream nodes; unrelated branches retain
their content identity, and Undo can reuse prior coverage.

Masks represent coverage independently of nodata and color alpha. Flattening
moves scalar relief toward neutral white inside a lake; later color composition
preserves the intended lake color/alpha. Feathering requires complete valid
support and never fills nodata. Auto uses canonical CPU fields before hard
physical thresholds and reports that preparation; RequireMetal refuses graphs
requiring it. The mask kernels themselves have Metal implementations with exact
hard membership and validity parity. See ADR 0009 for boundary, projection,
budget and numerical contracts. Canvas/export shoreline acceptance remains an
integration gate for the later terrain presentation and export work.
