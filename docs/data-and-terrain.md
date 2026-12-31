# Data and terrain guide

[Back to Better Cartography](../README.md) · [Build the app and CLI](../README.md#building)

Use these recipes with a source build. Run commands from the repository root with
`engine/target/debug` on your `PATH`. Each `.bcarto` document is a package. Save and
close a map in the app before you change the same package with the CLI.

[Vector data](#imported-data) · [Terrain](#terrain-authoring) · [Contours](#contours) ·
[Slope and aspect](#slope-and-aspect-classes) · [Raster tiles](#tile-layers) ·
[Remote imagery](#raster-layers-and-remote-cogs) · [Vector tiles](#vector-tiles) ·
[PMTiles](#pmtiles-archives) · [Land cover and water](#land-cover-and-water) · [Water data](#water-data)

## Imported data

`carto add` and **File → Import Data…** copy a vector file into a table in the package's
`data.duckdb`. Use `carto describe <package> <layer>` to see the columns available to style SQL.

- Attribute columns keep their source order and GDAL types. An integer field is
  `INTEGER` (or `BIGINT`). A GeoJSON property with a fractional value anywhere is `DOUBLE`
  (including Natural Earth's `POP_EST`). Text is `VARCHAR`.
- The geometry column last, typed with the source's CRS, e.g. `geom GEOMETRY('EPSG:4326')`.
- The engine identifies features by DuckDB's `rowid`.
  The `OGC_FID` that GDAL makes up for formats without feature ids (GeoJSON, Shapefile,
  FlatGeobuf, CSV) is dropped when it only numbers rows. It stays when it holds IDs from
  the source (GeoJSON features with integer `id`s). A format's own id column, such as a
  GeoPackage's `fid`, is kept.

### Trails and public lands

In **Catalog → Trails and Public Lands…**, compare the listed item dates,
layer IDs, fields and caveats offline. Choose a publisher and check the
destinations before using **Inspect Layer**. A temporary outage keeps the
reference available for **Retry Inspection**. A display-only result links
to the publisher’s map. It cannot supply editable features.

For a verified service choose **Review Layers**, select the area, record
the licence and choose **Add to Map**. Repeat for each source you want.
A portal item date describes the listing. Check the dates in the features
and the manager’s current rules before drawing conclusions.

- USFS trail geometry identifies a route. Read `hiker_pedestrian_restricted`
  separately from `terra_motorized` and the motor vehicle use map symbol.
- BLM `ADMIN_AGENCY_CODE` and `HOLD_AGENCY_CODE` describe the agency and
  holder. They do not establish ownership, public entry or a right of way.
- PAD-US retains each designation, its `Source_PAID`, `Pub_Access`, source
  and date. Missing or conflicting evidence leaves access unknown.
  Layer Source estimates coverage from the union of the retained polygons
  when there are at most 256 records and 50,000 vertices and the longitude
  span is under 180°. This counts overlaps once. With intersection filtering,
  the retained polygons may extend outside the requested area.

Printing requires permission for the same edition and a visible page
attribution block. Credits include the publisher, item ID, date, layer
number and caveat. After reopening, inspect the same item again and record
the same terms, permitted uses and credit. A later review date is fine if
the host, edition and evidence still match. Export uses the local snapshot.
Keep layers without permission out of the export. A local snapshot remains
viewable.

The CLI command `carto catalog outdoors` reads the offline comparison.
Appending `--inspect usfs`, `--inspect blm` or `--inspect pad_us` contacts
ArcGIS Online and that publisher’s service. It sends no map bounds.

### Public ArcGIS features

In **Catalog → Search Public Catalogs…**, choose **ArcGIS Online**, enter
a topic such as “USFS trails” and choose **Search Online**. Expand a service
result and choose **Inspect Layer…**. Verify the owner and both destinations.
If the item names an entire service, supply the layer number. To limit the
copy, enter comma-separated raw field names. The engine includes the object
ID and any global ID automatically.

**Inspect Layer** checks the public item, layer metadata, count and empty
query responses. It sends no map area. A Feature Service item can point to a
MapServer layer. Only a verified 2D point, line or polygon query with ID
batches and GeoJSON output qualifies. An image, an empty layer and a service
outage have separate messages. **Retry Inspection** keeps the selected item.
Use public, no-charge services only. Never paste tokens into addresses.

Choose **Review Licence and Area** to review the plan offline. Check the
publisher’s terms and cost, record the licence and confirm the area before
**Add to Map**. Add sends the bounding box and reads up to 50,000 features in
at most 1,024 requests. Reduce the area if a limit is reached. The copy keeps
raw codes and date values in Unix milliseconds. Rows with null geometry are
excluded by spatial clipping. Refresh requires matching global IDs, source
and fields. Changes to the ID list or metadata stop the transfer. Edits to
values can still occur between requests. Local edits stay in the document.

For CLI inspection, use `carto catalog service describe <layer-url> --json`
with a public FeatureServer or MapServer URL ending in the layer number.
`carto catalog service arcgis <item-json>` also checks a portal record using
`item_id`, `owner`, `modified` (a string), `host` and optional `layer_id` and
`fields`. Both operations contact the declared hosts.

### Inspect public directory feeds

In **Catalog → Add Source → Public directories**, select the Dutch OGC API
Records demo, Ireland’s DCAT feed or both. Type a topic or publisher and
choose **Search Cache** for an offline search. **Search Online** requests
one metadata page from each selected directory. Search words stay on this
Mac and each page is filtered separately. Empty results on one page can
still have a **Next Online Page**. Counts describe the complete feed.

The Records demo serves JSON features. Ireland serves expanded DCAT JSON-LD.
The app reads at most 4 MiB per page and stops at 32 pages. Each next page
requires a separate click. The app refuses redirects, unexpected page links,
unrecognized formats and external JSON-LD contexts. It never retrieves a
linked service, distribution or web page during discovery. Legacy CSW and
arbitrary directory addresses are unsupported.

Inspect a download and a data service separately. Read the publisher,
revision, languages, terms and proposed destination. A service can have
different terms from the file. **Save Selected Source** bookmarks the
metadata in **Saved References** on this Mac. A bookmark confers no
download or publication rights. Review the actual host and terms before
independently acquiring data. Refresh stale metadata before relying on it.

The CLI also defaults to offline lookup. For example, run

```sh
carto catalog directory '{"terms":"trails","portals":["ogc_records","dcat"]}'
```

Append `--online` to approve one page. To continue, repeat with just the
chosen portal and `--offset` set to its returned `next` value. Use
`carto catalog directory-save <distribution-id>` to keep a returned
reference, or append `--remove` to forget that bookmark.

### HydroSHEDS vectors

In **Catalog → HydroSHEDS**, select a region and basin level. Set the map area
to keep and choose **Compare HydroSHEDS Products**. Return to the list, select
one product and check its size, coverage, destination and licence. Planning is
offline. **Add to Map** downloads the complete archive for local selection.
The request reveals the archive name and region. Downloading HydroRIVERS or
HydroBASINS accepts the [HydroSHEDS v1 licence (Appendix A)](https://data.hydrosheds.org/file/technical-documentation/HydroSHEDS_TechDoc_v1_4.pdf).
Keep the WWF notice and product citation on derived maps. Do not redistribute
standalone data.

- [HydroRIVERS](https://www.hydrosheds.org/products/hydrorivers) v1.0 covers
  reaches with catchments of at least 10 km² or mean flow of at least 0.1 m³/s.
  Smaller streams may be absent. Keep `HYRIV_ID`, original orders and flow for
  analysis. The display column `river_style_role` groups `ORD_FLOW` ranks
  1–4 as large, 5–6 as medium and 7–10 as small.
- [HydroBASINS](https://www.hydrosheds.org/products/hydrobasins) v1c offers
  standard levels 06 and 12 without lake splits. Each polygon keeps its
  `HYBAS_ID`, basin level and text `PFAF_ID`. Both river and basin products use
  a 15 arc-second drainage grid with coarser source data north of 60°N.
- [HydroLAKES](https://www.hydrosheds.org/products/hydrolakes) v1.0 provides
  global pour points for lakes and reservoirs of at least 10 ha. A lake is
  selected by its outlet. Shoreline geometry is unavailable. Credit Messager
  et al. (2016) under [CC BY 4.0](https://creativecommons.org/licenses/by/4.0/)
  and indicate changes. Each `Hylak_id` retains its source attributes.
  `depth_basis` identifies reported or modelled volume. Average depth in metres
  is derived from volume and area. Never use it as a sounding or for navigation.

Coverage boxes are approximate. Add requires a pinned archive and checks the
publisher checksum before opening it. The receipt records the observed SHA-256.
All three products are EPSG:4326 vectors. The collection supplies no terrain or
other rasters. Clipping retains original measurements and `NEXT_DOWN`.
For rivers and basins, `downstream_link` identifies downstream IDs inside or
outside the retained set, or a terminal reach or basin. Networks are never
repaired. Cross-product compatibility is unknown. Keep different releases
separate and defer HydroATLAS joins.

To inspect the same offline plan for a saved map, run

```sh
carto catalog plan map.bcarto hydrosheds.rivers-na --area typed-bounds \
  --bounds=-110.85,43.65,-110.70,43.8 --area-rule clip --json > water.json
```

Review `water.json` and the licence. To authorize the download and add the
layer, run `carto catalog add map.bcarto --plan water.json`.

## Suggested basemaps

Open **Catalog → Suggested for This Map** and choose a preset. Scale
describes the intended printed output. It leaves canvas zoom unchanged.

| Preset | Output | Required inputs | Optional inputs |
| --- | ---: | --- | --- |
| World reference | 1:110,000,000 | Land, places | Lakes, rivers |
| Regional editorial | 1:10,000,000 | Land, cities | Rivers, major roads |
| Hiking | 1:25,000 | Roads and paths | Relief, water, places |
| Urban context | 1:15,000 | Buildings, streets | Water, places |
| Tetons | 1:100,000 | Relief, countries, roads and paths, buildings, places | None |

For a hiking map, choose **Customize sources**. Automatic prefers an
unlocked, visible, ungrouped offline layer with the same source, edition,
rights, area and detail. Review a proposed move before accepting it. You
can request a fresh download instead. Choices stay with this preset while
the Catalog window is open. Removing an optional input keeps the other
choices. Restore a missing required input or choose a compatible alternative
before Add. The OpenStreetMap trail and street alternatives cover only
Liechtenstein. A USGS one-metre survey needs project review under Elevation.

**Review group** lists the layers from bottom to top. Check each destination,
credit, licence, transfer estimate and coverage gap. An unknown amount can
only be measured during acquisition. Hiking coverage varies, so verify paths
before field use. **Add to Map** starts one job. By default a failure adds
nothing. **Keep completed layers** permits a partial group on failure.
Cancel leaves the map unchanged. Edit or reorder layers in the group or use
Undo once to restore the original map.

After Add, expand **Prepare Offline** to inspect each child. Verify a local
Overture subset or prepare source files where supported. Save the map.
The layer inspector retains each child’s source and credit after reopening.
Check publishing rights separately before sharing.

A Local Assistant request such as “Build a hiking basemap from saved data”
inspects the open map offline. Review the role and plan IDs, missing inputs,
and any additional downloads. Only you can start Add. For a status check,
use the reviewed plan and job IDs so the assistant can verify the actual
group and its current children.

The CLI lists and previews recipes offline. To compare a plan without relief
to one missing its required paths, run

```sh
carto catalog recipe list Trails.bcarto
carto catalog recipe preview Trails.bcarto hiking --choices '{"relief":{"kind":"omit"}}'
carto catalog recipe preview Trails.bcarto hiking --choices '{"paths":{"kind":"omit"}}' --json
```

After review, `carto catalog recipe add` accepts the same preset and
`--choices` JSON. For a saved source use `{"kind":"existing","layer_id":"…"}`
as the role value. For a new acquisition use
`{"kind":"download","dataset_id":"overture.transportation"}`.

A regional OpenStreetMap choice downloads the entire Liechtenstein file
before clipping. Confirm that download in **Review group**. In the CLI, save
the output of `catalog recipe preview --json` with the desired choices. Check
the PBF size, coverage and credits, then pass that file to
`carto catalog recipe add Trails.bcarto hiking --plan review.json`. Add uses
the saved choices and requires a new preview if the group changed.

## Natural Earth

Open **Catalog → Natural Earth → Compare scales**. Choose a theme and
enter the width on the ground and the width on paper. A 40,075 km world
sheet printed 350 mm wide calls for strongly generalized 1:110M geography.
A 1,500 km inset on 150 mm of paper suggests 1:10M for finer detail.
Zooming the canvas preserves the source you selected. In this collection
`10m` means 1:10 million.

Choose a **Boundary policy** for countries or pick a physical pack without
political boundaries. De facto is available at all three scales. The pinned
ISO and United Kingdom viewpoints are 1:10M only. The detail panel explains
any missing variants. Each layer has its own edition. The 1:50M rivers are
5.0.0 and the coastline is 4.1.0 according to the pinned layer version files.
Roads and rail are offered at 1:10M. Shaded relief is the verified 1:50M
2.0.0 grayscale image, useful as a backdrop. Its world file and GeoTIFF
must agree on pixel centres. For numeric elevation choose **Elevation**.

Choose a row and review **Add to Map**, or expand **Offline world pack**
to review land or countries, lakes, rivers, coast and places together.
**Add World Pack to Map** uses the whole world and adds one undoable
group. A repeated Add in a different document can use the same files
without contacting the provider. Prepare Offline in a layer's inspector
also copies that source into the saved package for another Mac.

The cache stores public files by SHA-256 under
`natural-earth-cache-v1` in the app configuration directory. A failed
digest check discards the damaged file and names the layer and expected
digest. Review the same request again online to repair only that file.
Other cached files remain usable. Deleting this cache while the app is
closed only affects future reuse. Saved working copies stay in the map.

The CLI can compare editions offline and preview a named pack before
authorizing any downloads. For example, from a closed world map use

```sh
carto catalog natural-earth rivers --ground-km 40075 --width-mm 350
carto catalog natural-earth boundaries --ground-km 1500 --width-mm 150 --scale 10m --boundary iso --json
carto catalog recipe preview World.bcarto natural-earth-50m-de-facto
carto catalog recipe add World.bcarto natural-earth-50m-de-facto
```

## Terrain authoring

Ask Assistant to “Import a local elevation GeoTIFF”. Choose an existing
visible terrain layer to check its sources, or choose the local file. Confirm
the band contains heights, check scale, offset, nodata and units, and supply a
projected metric processing CRS and cell size. The guided review uses a managed
copy at 1:25,000, up to 64 million output cells, and the native local file
inspector's limits. **Prepare** leaves the document unchanged. **Add to Map**
publishes the reviewed grid and rechecks the source. Check source bounds and
nodata gaps against the intended area before using it for measurements.
For other formats, larger datasets or custom map scales use Import Terrain.

Use **File → Import Terrain…** for a numeric GeoTIFF, a VRT or a Cloud Optimized
GeoTIFF (COG) over HTTPS. Select the band, choose **Inspect**, and supply height
units or a source coordinate reference system (CRS) override only when needed.
Choose a projected metric processing CRS appropriate to the area, a cell size in metres,
and a map-scale denominator. Choose **Run** to fit the grid to the source extent,
then **Add to Map** to create one undoable layer. The app prepares the relief in the
background. The inspector reports progress and any source or rendering errors.

**Copy elevation into map** preserves an ordinary local TIFF inside the `.bcarto` package.
Leave VRTs and remote sources linked. Materialize a VRT to GeoTIFF first if you need a
managed copy. Linked files must remain at their recorded locations, and remote sources
must still match their pinned revisions. Select the terrain layer and open **Terrain
Settings…** to adjust map scale, save/apply presets, or **Verify Sources**. Verification
reports missing or changed sources. It does not refresh them or replace recorded data.
Presets belong to the current project and travel with its package. Map scale is stored
independently of canvas zoom. A completed slider gesture is one undo step.

The CLI uses the same typed import and edit contracts. For a Swiss DEM whose height values
are known to be metres, save this as `terrain-import.json`, replacing the absolute source
path. Choose a suitable processing CRS and units for other datasets. `horizontal_crs: null`
keeps the detected source CRS. The explicit resampling policy below matches the app default.

```json
{
  "sources": [{
    "location": {"type": "linked_file", "path": "/absolute/path/swiss-dem.tif"},
    "band": 1,
    "horizontal_crs": null,
    "vertical_unit": "metres",
    "expected_revision": null,
    "tile_selection": null
  }],
  "ownership": "managed_copy",
  "processing": {
    "mode": "source_extent",
    "crs": {"kind": "epsg", "code": 2056},
    "resolution_m": 10.0
  },
  "preprocessing": {
    "resampling": {
      "algorithm": "footprint_cubic_v1",
      "parameters": {
        "max_axis_samples": 256,
        "max_contributors": 65536,
        "max_stencil_residual_px": 0.01
      }
    },
    "void_fill": null
  },
  "map_scale_denominator": 25000.0,
  "pipeline": null,
  "parent": null,
  "index": null
}
```

```sh
carto new /tmp/terrain.bcarto --name Terrain
layer=$(carto terrain project /tmp/terrain.bcarto add --spec terrain-import.json --name Relief)
carto terrain project /tmp/terrain.bcarto show "$layer"
carto terrain project /tmp/terrain.bcarto validate "$layer"
carto terrain project /tmp/terrain.bcarto scale "$layer" 50000
carto terrain project /tmp/terrain.bcarto preset-save "$layer" "Regional relief"
carto terrain project /tmp/terrain.bcarto presets
carto terrain project /tmp/terrain.bcarto preset-apply "$layer" "Regional relief"
```

For a remote source, use `"location": {"type": "https", "url": "https://…/dem.tif"}` and
`"ownership": "linked"`. Source URLs cannot contain credentials or query strings.
`pipeline: null` selects the initial Classic hillshade and shade-to-color graph. The CLI's
`pipeline`, `node`, `reorder` and `enable` commands edit typed graph descriptions.
`show`, `validate` and `presets` do not save the package. `validate` checks document
structure. Use **Verify Sources** to check current availability. Successful mutations save
the package once.

### Terrain on the canvas

Prepared terrain draws in the ordinary layer stack alongside vectors and rasters,
including layer/group opacity and selected vector masks. Terrain-only documents
need no vector database. **View → Zoom to Fit** fits their stored processing grids even
when an elevation source is unavailable. Rendering still reports a missing source
instead of substituting new data.

Pan, zoom and terrain-setting gestures request background previews. Compatible
relief remains visible while replacement work finishes. The inspector distinguishes
available output from the Preview or Final image last submitted to the canvas and
reports errors or CPU fallback. Display zoom does not alter stored ground-unit
filter settings or map scale. Nonzero canvas rotation reports the current terrain
limitation explicitly.

Use **File → Export…** in the map workspace or `carto export` in the CLI to include
visible terrain. This example fits all layers into an 800 × 600 PNG.

```sh
carto export /tmp/terrain.bcarto --extent all --width 800 --height 600 --out /tmp/terrain.png
```

`carto render` rejects visible terrain, including when you specify `--gpu`.

### Scale-aware relief settings

Terrain graphs support Gaussian, bilateral and Perona–Malik elevation filtering,
then shading and a two-level blend controlled by the stored map scale. Filter
lengths are ground metres. Viewport zoom and export DPI do not change them.
Six versioned Classic/Swiss-inspired starting presets cover 1:25k, 1:100k and
1:500k. Applying one uses the same undoable engine command as a project preset.

```sh
carto terrain presets
carto terrain project /tmp/terrain.bcarto preset-builtin "$layer" swiss-generalization-v1-25000
carto terrain project /tmp/terrain.bcarto scale "$layer" 500000
```

In **Terrain Settings…**, adjust the scale and filter parameters, then save a
preset with the project. The Swiss-inspired presets are unofficial.
The [preset definitions and comparison recipes](../testdata/terrain/generalization/README.md)
record the exact settings. Legacy pixel-radius terrain remains unresolved until
its processing resolution and replacement settings are explicitly supplied.

### Contours

Select a prepared terrain layer and choose **Generate Contours…** in its inspector
or the File menu. Choose an interval/base in metres or international feet, index
frequency/offset, an optional simplification tolerance in ground metres, and the
entire processing grid or an explicit sample rectangle. Generation reads original
physical elevation, retains nodata gaps, and commits as one undoable vector layer.
The default style distinguishes index contours. Use the ordinary line-label
inspector with `display_elevation` for labels in the chosen unit (`elevation_m`
always stores metres).

```sh
carto terrain contours /tmp/terrain.bcarto "$layer" --interval 100 --index-every 5 --name "100 m contours"
# Use a fixed sample rectangle independent of the current view.
carto terrain contours /tmp/terrain.bcarto "$layer" --interval 100 --units feet --aoi 0,0,512,512
```

Select a generated layer and choose **Generate Contours…** to regenerate from its
retained input. The current layer name and appearance are preserved when replacing
its data. A changed generation with manual label overrides requires the explicit
source-refresh review workflow. Review the edits before replacing the contour data.
Managed elevation remains available after deleting the original terrain layer and
through Save As. Generated data columns are immutable. Styles, filters and labels
remain editable. [The derived-vector contract](adr/0010-derived-terrain-vectors.md)
documents topology, displacement bounds, quotas and history ownership.

### Slope and aspect classes

Choose **Generate Class Polygons…** from the terrain inspector or File menu.
Slope boundaries cover 0–90 degrees. Aspect range starts use downhill bearings
clockwise from grid north, and the final range wraps to the first. Flat ground is
a separate aspect class. Both measurements use physical elevation, independent
of shading exaggeration. Missing 3×3 neighborhoods remain holes.

```sh
carto terrain classes /tmp/terrain.bcarto "$layer" --kind slope --boundaries 0,5,15,30,45,90
carto terrain classes /tmp/terrain.bcarto "$layer" --kind aspect --boundaries 22.5,67.5,112.5,157.5,202.5,247.5,292.5,337.5
```

Polygons dissolve four-connected cells and preserve their exact shared edges.
This version offers no smoothing. Use ordinary fill/label controls with `class_label` or the
numeric `class_id`, `lower_deg`, `upper_deg` and `area_m2` attributes. Full-grid or
explicit `--aoi column,row,width,height` generation, `--replace`, cancellation,
Undo, retained source inputs and Save As follow the contour publication contract.

## Connected map services

In **Catalog → My Sources → Add Source**, review the destination before
clicking **Inspect**. Filter the listing by title or identifier and inspect
a layer. Large listings show up to 512 names. Incomplete listings are
marked. You can browse an inspected reference without saving it.
Review the licence, choose an area and check the preview. Planning uses
the cached description. **Add to Map** starts the transfer.

- **OGC API Features and WFS** import editable features. Missing optional
  attributes stay null. Repeated pages, duplicate IDs, short counted
  responses and unsafe continuations stop publication. Inspect again and
  narrow the area if the provider limits the number of results. The
  Assistant can propose editable datasets offline with “Get editable trails”.
  Completeness is unknown until Add checks the traversal.
- **WMS and WMTS** draw display images. Choose an advertised style, time
  and CRS or matrix set. For WMTS, choose a matrix by identifier or let
  the engine match a resolution. The CLI equivalents are `--tile-matrix-set`
  and `--tile-matrix`. A service change requires another inspection.
  A live link needs the network. Its images are never stored in the
  package tile cache. Only store an image when the terms permit it.
- A stored image can have gaps only when you ask to keep a partial result.
  A completely missing image creates no layer. The Source section records
  the selections and the missing parts. **Prepare Offline** checks the
  stored GeoTIFF against its local SHA-256 without requesting any tiles.
  A successful check preserves any gaps. It cannot make an incomplete
  display image complete.

## Water data

1. In **Catalog → USGS Water Data → Monitoring locations**, choose a study
   area up to 2° wide and 2° high. A small watershed or typed rectangle
   works best. Review what the service will receive and select **Add to Map**.
   Distinct station IDs can occupy the same point.
2. Keep that area selected. Choose **Choose Measurement and Dates…**, select
   one to eight station IDs and set 1–31 inclusive UTC days. Discharge uses
   USGS code `00060` and gage height uses `00065`. **Review Observations**
   updates the plan locally. **Add to Map** checks the stations again and
   requests readings. A changed area requires another station review.
3. In the observations table, compare station ID, parameter, timestamp and
   time series. Check the source units and provisional status before combining
   readings. Missing values stay empty. A station with no readings gets a gap
   row for the requested dates, with no observation ID or timestamp. This
   cannot detect every missing interval.
4. Under **Watershed context**, review and add each clipped layer separately.
   WBD uses twelve-digit hydrologic unit codes. Current 3DHP projects can
   have gaps. Retired NHD is a separate choice under **Legacy hydrography**.
   Add the NWI **Image dates** layer alongside **NWI wetlands** to check
   the imagery year. Aerial interpretation requires field verification.

Refresh previews can compare stations, watershed boundaries, flowlines and
wetlands by source ID. For a new observation period, confirm the stations,
measurement and dates again. Add image dates separately because the service
may reassign image record IDs.

The Assistant can propose “Show streamflow in this watershed last month”
using the selected polygon or a confirmed map extent. Its plan lists the
confirmed IDs, dates and units. Only **Add to Map** starts a transfer.
The collection list is bundled. Monitoring locations and continuous
measurements are the two supported USGS Water Data collections.

From the CLI, start with an existing, closed package. These examples
plan a small Colorado study area. Inspect each JSON file before running
the corresponding Add command. Use an ID from the resulting station layer.

```sh
carto catalog plan Water.bcarto usgs-water.monitoring-locations \
  --area typed-bounds --bounds=-105.18,40.05,-105.17,40.06 --json > sites.json
carto catalog add Water.bcarto --plan sites.json

carto catalog plan Water.bcarto usgs-water.continuous \
  --area typed-bounds --bounds=-105.18,40.05,-105.17,40.06 \
  --water '{"station_ids":["USGS-06730200"],"parameter_code":"00060","start":"2024-05-01","end":"2024-05-03"}' \
  --json > readings.json
carto catalog add Water.bcarto --plan readings.json
```

Each Add is limited to 64 pages, 25,000 source features and 32 MiB.
Narrow the area or dates when a service returns more. The service can
change between requests, so restart an interrupted live query from the
reviewed plan.

## Tile layers

**File → Add Tile Layer…** adds an XYZ or TMS raster basemap below the data, without moving
the current view. The sheet includes OpenStreetMap, OpenTopoMap and Esri World Imagery
presets, plus a custom URL. Each addition is one undo step. This CLI example adds OpenStreetMap to an existing map.

```sh
carto add map.bcarto --xyz 'https://tile.openstreetmap.org/{z}/{x}/{y}.png' \
  --name OpenStreetMap --attribution '© OpenStreetMap contributors'
carto layers map.bcarto
carto render map.bcarto -o map.png
```

Templates use `{z}`, `{x}` and `{y}`. Use `{-y}` instead of `{y}` for TMS's bottom origin.
`{s}` requires `--subdomains a,b,c` (the first subdomain is used). `--min-zoom`, `--max-zoom`
and `--tile-size` default to 0, 19 and 256. Zooms may range from 0 to 22. Below the minimum
zoom, GDAL downsamples the lowest available level. Missing tiles are transparent. Tiles
warp with the map projection, and **Zoom to Fit** continues to frame the data layers.

Saved maps cache downloaded tiles in `cache/tiles/<SHA-1 of the URL template>/` inside the
`.bcarto` package. Unsaved maps have no disk tile cache. The cache is derived data and may
be removed to refetch tiles. Attribution is saved with the source and shown by `carto layers`.
Include the provider's required credit in published maps. Public tile services have their
own usage limits. Custom sources can use the same template with a hosted or local service.

## Raster layers and remote COGs

Add a Cloud Optimized GeoTIFF with `carto add map.bcarto 'https://…/image.tif'`,
or **File → Add from URL…** in the app. The package stores the URL. GDAL reads the
visible area and suitable overviews through HTTP range requests. A URL without a
file extension works too. Exports wait for complete raster windows. The canvas
builds vectors and labels while raster reads are pending, then redraws when the
images arrive. Actual read errors appear with the layer name.

Recent decoded windows are cached in memory (at most 64 per layer and 256 MiB per
open scene cache), alongside GDAL's HTTP and block caches. Superseded queued
viewports are skipped. Remote COGs do not create a disk cache in the package's
`cache/` directory. GDAL HTTP/cache environment settings override the engine's
defaults, including its 10-second connection and 30-second request timeouts. HTTP
directory probing is disabled only for remote opens, so local world files and
external overviews remain available.

## Vector tiles

Use **File → Add Tile Layer… → Vector tiles (MVT)**, or add a named source layer from an
HTTP(S) XYZ template with the CLI.

```sh
carto add /tmp/demo.bcarto \
  --mvt 'https://tiles.openfreemap.org/planet/20261004_113936_pt/{z}/{x}/{y}.pbf' \
  --source-layer water --name Water \
  --attribution '© OpenFreeMap © OpenMapTiles © OpenStreetMap contributors'
```

This OpenFreeMap template was verified on 2026-10-10. Retrieve the current template from
[its TileJSON](https://tiles.openfreemap.org/planet) when a snapshot expires. Tile layers
use the same style rules and SQL as imported data. Attributes are JSON. A filter can be
`properties->>'class' = 'ocean'`, and a fill expression can be
`CASE properties->>'class' WHEN 'ocean' THEN '#cfe3f3' ELSE '#9cc7e6' END`.
`carto describe` and the inspector's SQL completion list up to 100 observed property keys.
Completion inserts their JSON extraction expression. The attribute table shows a tile
layer's cached rows for the current view read-only (#273). Joins and the field calculator
apply to imported vectors only.

Decoded geometry is stored in Web Mercator in a `__carto_tiles_<source hash>` table inside
`data.duckdb`. Source layers from the same URL share that table. Stable feature IDs survive
re-fetches. Saved maps reopen offline in previously visited areas and zoom levels. Zooms
are selected for 512-point tiles and at most 64 tiles are requested per scene. Broad views
use a lower zoom, or display a warning if the source's minimum zoom cannot fit that limit.
The cache keeps at most two million feature rows, evicting the oldest tiles. Tile buffers
are retained, so adjacent features can overlap. Gzipped tiles and absent (404/204) tiles
are supported. **Zoom to Fit** ignores tile layers. The canvas keeps drawing cached tiles
while fetching missing ones in the background (#272). Failed requests are retried with
a backoff and never cached as empty.

The deterministic tests use a local tile server. You can also run an optional live decoder check.

```sh
cd engine
cargo test --workspace openfreemap_water_network_smoke -- --ignored
# Optional override: CARTO_MVT_URL='https://…/{z}/{x}/{y}.pbf'
```

## PMTiles archives

Use **File → Add Tile Layer… → PMTiles** or **Catalog → Add Source → PMTiles or XYZ…**
to open a local archive or an HTTP(S) URL. The same sheet offers XYZ presets.
Use only services whose terms allow your use. Standard OpenStreetMap tiles
are for interactive viewing. Prepare Offline never bulk-downloads them.
To work offline, choose an authorized local PMTiles subset. The Offline
section reports its archive bounds and flags missing or truncated files.
An archive can contain gaps within those bounds.
The sheet lists vector source layers from the archive metadata. Select one or add all
of them as an undoable group. Raster archives become a single RGBA raster layer. The
archive's zoom range and attribution are used by default.

```sh
carto tiles info /path/to/basemap.pmtiles
carto add /tmp/demo.bcarto --pmtiles /path/to/basemap.pmtiles --all-layers
carto add /tmp/demo.bcarto --pmtiles /path/to/basemap.pmtiles \
  --source-layer water --name Water
carto add /tmp/demo.bcarto --pmtiles /path/to/imagery.pmtiles --name Imagery
```

`--pmtiles` and `carto tiles info` also accept remote URLs. The engine reads only the
requested byte ranges, so adding a large archive does not download the whole file.
Local paths are saved as absolute paths. Keep the archive available at that location.
Vector layers use the same JSON attribute expressions and persistent visited-tile cache
as XYZ vector tiles. Raster tiles follow the background raster loader, are warped to the
map projection, and have the usual raster style controls. Missing tiles are transparent.

PMTiles version 3 supports uncompressed, gzip and zstd directories and tiles. Vector
payloads use MVT. PNG, JPEG, WebP and AVIF raster payloads use the installed GDAL decoders.
Each open reader retains its header, root directory and metadata, with at most 64 leaf
directories (64 MiB) and 256 decoded raster tiles (256 MiB). Raster windows request at
most 64 tiles and use a bounded mosaic before warping. Remote archives are not copied
into the package. A persistent vector cache can show previously visited views.
Remote XYZ and PMTiles still need the network for uncached tiles.

The deterministic tests generate small archives and serve them over loopback HTTP. An
optional live check reads the world tile of a public Protomaps daily build.

```sh
cd engine
cargo test --workspace pmtiles_remote_reads_a_public_archive_by_range -- --ignored
# Optional override: CARTO_PMTILES_URL='https://build.protomaps.com/YYYYMMDD.pmtiles'
```

The default build was verified on 2026-10-10. Find current archives on
[Protomaps Builds](https://maps.protomaps.com/builds/) if that snapshot expires.

## Land cover and water

In **Catalog → Open Data → Land Cover**, select WorldCover and choose **2020 · v100**
or **2021 · v200**. Review the legend and the area before **Add to Map**. Previewing
the legend reads bundled definitions offline. Add reads the required parts of the
[ESA WorldCover](https://esa-worldcover.org/en/data-access) GeoTIFFs. A 3° tile
has 36,000 cells on each side. The crop follows native cell edges at 1/12,000°
(about 10 m), with a limit of 4,194,304 cells and 8,192 along either side.
Zero is NoData. The package retains the single class band, release and source credit.

The editions use different methods. Differences can reflect those methods even
when both legends say “Tree cover” for code 10. Establish a documented crosswalk
and validate the result before interpreting differences as forest loss or gain.
Inspect the definitions without opening a map or contacting ESA with

```sh
carto catalog legend worldcover.map-2021-v200 --compare-with worldcover.map-2020-v100 --json
```

**Catalog → On This Mac → Land or Water Grid…** accepts a local, north-up,
single-band unsigned 8- or 16-bit GeoTIFF with an EPSG reference. Use a
self-contained chip of at most 96 MiB, 16,777,216 cells and 16,384 per side.
Choose the edition from the source metadata. The app validates the grid and
value range and records the digest. A matching range cannot confirm the
publisher, edition or permission to distribute. Check the credit and terms
against the original source before publishing.

| Local profile | What the raw band means |
| --- | --- |
| `worldcover.map-2020-v100` and `worldcover.map-2021-v200` | ESA WorldCover class codes for the selected edition |
| `annual-nlcd.conus-2023` | USGS Annual NLCD Collection 1.0 land cover for 2023 |
| `corine.clc-2018` | CORINE 2018 three-digit codes, such as 311 for broad-leaved forest |
| `jrc.history-2021` | JRC 1.4 yearly class. 0 is unobserved, 1 is dry, 2 is seasonal water and 3 is permanent water |
| `jrc.occurrence` | JRC 1.4 occurrence in percent. 0 is a measured zero. The blue ramp is illustrative |
| `jrc.observations` | JRC 1.4 valid observation count. 0 means no valid observations |

Annual NLCD uses the class labels and RGB values in Table 2-2 of the
[USGS Collection 1 Science Product User Guide](https://www.usgs.gov/centers/eros/science/annual-nlcd-science-product-user-guide).
Code 250 is NoData and must be marked as such if present. CORINE uses the
[CLC v20 100 m class table](https://developers.google.com/earth-engine/datasets/catalog/COPERNICUS_CORINE_V20_100m).
If the file uses sequential palette indices, convert them to the matching
three-digit codes before import.
Follow the [Copernicus data policy](https://land.copernicus.eu/en/data-policy)
when citing the raster and describe any modifications.

For JRC, use the validity information supplied with the source. A file that
uses a legitimate value as its NoData marker is ambiguous and will be refused.
Keep the count and percentage as separate layers. To import a local file with the
CLI, close the document in the app and run, for example,

```sh
carto catalog import-cover Map.bcarto corine.clc-2018 forest.tif
```

You can add a local grid without confirming print terms. To print a local
WorldCover, Annual NLCD 2023 or CORINE 2018 chip, choose the file and select **Review source terms**. Verify
the edition, credit and permission to print before checking the optional box
and adding the grid. Choosing a file again or changing the edition clears
the box. The CLI equivalent is to append `--confirm-print-terms` to the
import command after reviewing the [WorldCover licence](https://creativecommons.org/licenses/by/4.0/),
[USGS terms](https://www.usgs.gov/information-policies-and-instructions/copyrights-and-credits)
or [Copernicus terms](https://land.copernicus.eu/en/data-policy).
Confirmation applies only to that import. It grants no permission to embed
or redistribute the underlying data.

Use nearest sampling and preserve the raw values when reprojecting classes.
The prepared layer keeps the original source credit and print conditions,
even if you hide or remove the input layer. Describe modifications in the
publication and cite the edition and study for WorldCover.
Add a legend for class names and display colours. Printing requires the
source credit in a visible page attribution block. Export the prepared
GeoTIFF for raw cell values in another GIS. Use a type that holds every
code, such as Int16 for CORINE. The raw file does not include the page
legend or credit.

## Landsat 8 and 9 imagery

In **Catalog → Imagery → Landsat Collection 2 Level-2**, choose a small area
and a UTC date interval. **Find Scenes** sends the bounds and dates to
[Earth Search](https://earth-search.aws.element84.com/v1). It reads public
metadata. It does not sign requests or load previews. Select one or more
scenes, then check the dates, mosaic order, coverage and USGS credit.

**Add to Map** uses the [USGS AWS Open Data distribution](https://registry.opendata.aws/usgs-landsat/).
It requires an AWS account permitted to read the **usgs-landsat** bucket
with Requester Pays enabled. The Mac app stores the key in Keychain. Choose
a local payer profile name that is safe to include in the project.
Enter your access key ID and secret access key in the connection sheet.
For temporary keys, include the session token. **Test Keychain** checks
the local entry without sending it.

Before every Add, confirm the profile, scene selection, area and host
`usgs-landsat.s3.us-west-2.amazonaws.com`. AWS bills that account for
requests and transfer at its current rates, even if you stop an import.
An attempt reserves at most 4,096 signed S3 requests and 256 MiB of response
payload. AWS pricing determines the actual charge. The app checks the
selected product against Earth Search, reads just the required windows
and refuses changed or inaccessible assets. It never switches to
LandsatLook or another account. An expired key requires a fresh Add.

The composite uses each red, green and blue asset's own scale and offset.
QA_PIXEL bits 0–5 exclude fill, dilated clouds, cirrus, cloud, shadow and
snow. A missing RGB channel also makes a pixel transparent. The first
valid scene wins at overlaps. A scene outline cannot guarantee clear
pixels within it. The saved layer records its observation date, processing
edition, sensor, source footprint and count of pixels contributed by
each scene. The alpha band records the delivered footprint.

### CLI

The CLI uses its own private credentials file (mode 0600). Use
`carto catalog connect landsat-aws --profile survey --stdin` with one line
of input from your secret manager formatted as `ACCESS_KEY_ID:SECRET_ACCESS_KEY`
or `ACCESS_KEY_ID:SECRET_ACCESS_KEY:SESSION_TOKEN`. Keep credentials out of
command arguments, plans and chat. With a project framed around Boulder,
the following commands search metadata and inspect a plan.

```sh
id=stac.landsat-c2-l2-4f81f7d4
carto catalog stac search Map.bcarto "$id" --datetime 2026-12-27T00:00:00Z/2026-12-27T23:59:59Z
carto catalog plan Map.bcarto "$id" --scenes LC09_L2SP_033032_20261227_02_T1 --profile survey
```

Only if the listed scene and payer match your intent, run
`carto catalog add` with the same arguments and the extra option
`--approve-aws-payer survey`. That option authorizes paid reads for that
one Add. The Assistant can review the latest scene metadata offline.
It cannot authorize AWS charges.

## Compare NAIP aerial photography

In **Catalog → Aerial imagery**, choose the Boulder survey from September
2023 (30 cm) or July 2021 (60 cm). Zoom to a small area around 40° N,
105.29° W to inspect the seam. Each survey covers two reviewed tiles.
The plan shows the number of overlapping and uncovered cells. Reduce
the extent if it crosses a gap or exceeds 4,194,304 native cells.

The northern tile has priority. A valid pixel supplies all four channels
together. Near infrared is band 4, independent of display opacity. A
rendered RGB preview cannot supply infrared. No other year, NAIP Plus
or partner image fills gaps. The app keeps the survey date, item IDs,
source, processing credit and overlap rule with the saved layer.

Review the signed Planetary Computer alternative separately. Add uses
only the reviewed AWS distribution. Select an AWS profile for NAIP
and approve Requester Pays for each Add. AWS may bill requests and
data transfer. Inspecting metadata is local and does not sign a request.

Run `carto catalog aerial naip.co-2023-30cm --nir` to inspect the same
tile order and terms offline. Adding `--rendered` refuses that band request.

## Regional sources

Open **Catalog → Regional Sources**. Choose a region or search by a local
name such as `hydrographie Québec`. Search uses the installed inventory.
Review the publisher, edition, named distribution and credit. The file
and service links in a public directory can have different permissions.
A portal description does not authorize Add.

| Search | Reviewed sample or file | Coverage and limits |
| --- | --- | --- |
| hydrographie | [Ville de Québec](https://open.canada.ca/data/en/dataset/b4893e20-3a65-44fe-a428-68c79e303fb4), Hydrographie - Bassins Versants, CC BY 4.0 | The included Étang du Moulin polygon is one GeoJSON feature of 119. No service was verified for this release. |
| Höhenmodell | [swissALTI3D](https://www.swisstopo.admin.ch/en/height-model-swissalti3d) | Review production STAC tiles, survey year and posting. Demo files are excluded. |
| awa | [LINZ 50327](https://data.linz.govt.nz/layer/50327-nz-river-centrelines-topo-150k/), version 448226 | Export up to 2,000 river lines as RFC 7946 GeoJSON, under 8 MiB, retaining t50_fid. Use the adaptation credit in the review. |
| shorelines | [Digital Earth Australia Coastlines](https://doi.org/10.26186/116268), CC BY 4.0 | The included NT02 line from 1999 retains the original unstable-data warning and tidal datum. Never use it for navigation. |
| eau Afrique | [DE Africa WOfS](https://registry.opendata.aws/deafrica-wofs/), 2023 annual summary | Select the count_clear Int16 chip, EPSG:6933, 30 m. Missing -999 is stored as 65535. Zero clear observations is distinct from a dry observation. |
| cobertura | [MapBiomas Brasil](https://brasil.mapbiomas.org/en/downloads/codigos-de-legenda/), Coleção 11 | Choose a single-band 2024 class export in EPSG:4326 with the original values. The Portuguese labels and colors follow the Collection 11 CSV. |

For local files, verify the source edition yourself. Matching geometry
or class values cannot establish publisher identity. The raster limit
is 96 MiB and 16,777,216 cells. On a page, add visible source credits
before export. Keep the publisher, CC BY 4.0 link and a description of
changes with adapted extracts. Printing rights do not authorize a portable
data package. Inspect the same record with `carto catalog region "awa"`.

For an optional live metadata check, run
`python3 scripts/catalog/check_regional_source.py --live nz`. Replace
`nz` with `canada`, `switzerland`, `australia`, `africa` or `brasil`.
Each invocation contacts one publisher and stops on a redirect or drift.
