# Data and terrain guide

[Back to Better Cartography](../README.md) · [Build the app and CLI](../README.md#building)

Use these recipes with a source build. Run commands from the repository root with
`engine/target/debug` on your `PATH`. Each `.bcarto` document is a package. Save and
close a map in the app before you change the same package with the CLI.

[Vector data](#imported-data) · [Terrain](#terrain-authoring) · [Contours](#contours) ·
[Slope and aspect](#slope-and-aspect-classes) · [Raster tiles](#tile-layers) ·
[Remote imagery](#raster-layers-and-remote-cogs) · [Vector tiles](#vector-tiles) ·
[PMTiles](#pmtiles-archives) · [Land cover and water](#land-cover-and-water)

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

## Terrain authoring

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

Use **File → Add Tile Layer… → PMTiles** to open a local archive or an HTTP(S) URL.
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
into the package. Use a local archive for complete offline coverage, or the persistent
vector cache for previously visited views.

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
