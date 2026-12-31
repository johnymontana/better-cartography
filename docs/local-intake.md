# Inspect and import local data

Use **File → Inspect and Import Local Data**, the folder button in Layers or **Add Data → Project Folder → Choose Local Data**. You can also drop one file on the Workbench map. Project Folder starts beside a saved map. It does not save a folder grant. Native readers can look for matching companion files. Choose one local file or a file geodatabase. Review the detected driver, names, counts, geometry, CRS, units, fields and warnings. Select one or more tables. Select **Text** for codes, particularly values like `001`. Omit columns you do not need. Choosing a different type requests a strict conversion. A fractional value cannot be converted to an integer by rounding. Real numbers have double precision. A number already stored as a number cannot recover leading zeros.

On an attribute table you can leave both coordinate fields blank, or choose two different included columns and enter their actual CRS. X is longitude or easting and Y is latitude or northing. No transform or source CRS is inferred from the location of a file, a project or a bounding box. Unlocated tables are displayed as layers with an empty geometry column so the table inspector can read their attributes.

Acknowledge each selected layer's warnings, then choose **Import**. All the new vector tables share a single private database and one Undo step. A multi-table result appears as a group. Invalid geometry, missing fields, source changes between inspection and preparation, a document edit during staging or a conversion failure discard the entire candidate. **Cancel** can stop publication while a native reader finishes its current call. Undo removes the layer or group. Redo restores it. The document records the original file name, sublayer, driver, input digest and field choices. A linked TIFF still needs its original path and sidecars.

**File → Import Data** (⌘I) also offers direct import for simple vector files and direct linking for raster files. Each directly imported file is a separate operation. Packages and workbooks open for review. When there are several layers, select the ones to include. For workbooks choose a worksheet from **Sheets**, or explicitly check the first preview. Change **Header** and **Range** and choose **Inspect Again** to use a different row or cell rectangle. The sample values for each field omit empty cells and need not come from the same row.

A raster-only GeoPackage uses a separate link path. If vector inspection fails, choose **Inspect as Linked Raster**, verify the raster dimensions, bands and coordinate system, then choose **Link Raster**. The map will still need the original file. This path requires a readable GeoPackage raster with no vector layers.

In Assistant, ask “Import a local GeoPackage” and choose **Choose local file**.
The assistant checks the current layers. Your native file panel and the review
sheet handle the file. When several tables are available, select the tables
you want. The assistant checks the published layer IDs and row counts after
Import. A filename or field value never acts as a command.

## Compatibility matrix 4

The actual driver must open the isolated snapshot. A filename extension alone is insufficient. The fixture paths below are relative to [the CC0 intake set](../testdata/intake/README.md), except for the linked terrain fixture. These are development checks for #72 and #405. A release package must repeat the checks using its own bundled build.

| File and reader | Supported subset and review points | Example |
| --- | --- | --- |
| GeoPackage, GDAL GPKG | Features and attributes. Closed, checkpointed files. The standard spatial index, CRS WKT, schema and metadata extensions are permitted. No tiles, raster tables, arbitrary extensions or external references. | [layers.gpkg](../testdata/intake/layers.gpkg) |
| GeoJSON, GDAL GeoJSON | FeatureCollection or Feature, up to 64 MiB. Nested objects stay JSON text. Unsupported lists must be omitted. Text IDs and nullable fields are retained. Review driver type promotion on mixed properties. | [places.geojson](../testdata/intake/places.geojson) |
| Shapefile, GDAL ESRI Shapefile | SHP, SHX and DBF are required. Include PRJ and CPG when available. Review DBF decoding and decimal precision. A missing projection needs explicit input. Already shortened DBF field names cannot be recovered. | [sites.shp](../testdata/intake/sites.shp) with peers, [sites.zip](../testdata/intake/sites.zip) |
| KML and KMZ, offline XML reader | Select placemarks by folder and geometry family. Review the altitude, style and resource losses below. | [trails.kml](../testdata/intake/trails.kml), [trails.kmz](../testdata/intake/trails.kmz), [trails-update.kml](../testdata/intake/trails-update.kml) |
| Delimited text | CSV or TSV, explicit encoding, separator, header and range. Empty cells are null. Fields start as text. Select X and Y to create points. | [names.csv](../testdata/intake/names.csv), [sites.tsv](../testdata/intake/sites.tsv) |
| XLSX | Plain worksheet cells, cached results and explicit type choices. No file links, recalculation or legacy XLS support. | [counts.xlsx](../testdata/intake/counts.xlsx) |
| FileGDB, GDAL OpenFileGDB | A closed .gdb directory or .gdb.zip with a single top-level .gdb. Choose individual vector classes and attribute tables. Review domain codes, aliases and IDs. Curves are blocked. | [survey.gdb.zip](../testdata/intake/survey.gdb.zip) |
| Parquet, DuckDB | One file, attribute tables or up to eight GeoParquet 1.0.0 or 1.1.0 planar WKB columns. Select geometry, fields, CRS policy, stable key and optional filter. Omit unsupported nested values. | [sites.parquet](../testdata/intake/sites.parquet), [two geometries](../testdata/intake/two-geometries.parquet), [ordinary](../testdata/intake/ordinary.parquet) |
| GPX 1.0 or 1.1, bounded XML | Choose waypoints, routes, segmented tracks and optional point layers. The project archives the original file including unselected locations. [Review output mappings and limits](gpx.md). | [walk.gpx](../testdata/intake/walk.gpx) |
| TIFF or COG, GDAL GTiff | Link a georeferenced local dataset with all original bands. A world file supplies a transform only. Missing CRS or transform is inspectable and blocks linking. Place ungeoreferenced artwork on a page. | [Elevation in feet](../testdata/catalog-fixtures/raster/dem-3857-ft.tif) |

The general workflow accepts 512 MiB of input after expansion, 64 layers, 256 fields or bands and five million rows per table. ZIP accepts 128 MiB compressed and up to 128 flat, regular shapefile components. Directory paths, links, overlapping members and unrecognized members are rejected. GDAL vector materialization uses the original ISO WKB coordinates including supported Z/M dimensions. An input field called `geom` would collide with the generated column and must be omitted. The legacy single-file and network importers remain separate. This matrix grants no additional network access. It does not qualify every installed GDAL driver.

This workflow loads the bundled or previously installed spatial extension. It never installs an extension at inspection time. For a development checkout, complete the project's DuckDB setup before working offline.

## KML and KMZ placemarks

Open one file through **File → Import Data** or **File → Inspect and Import Local Data**. Each layer name shows the path through Document and Folder containers and the geometry family. Choose the families you want, review their fields, symbol settings and warnings, then acknowledge the warnings on every included layer. Warnings about discarded content apply to the whole file. The app stores the selected data in the project. Reopening the map needs no original KML, icons or network access.

- A point, line or polygon is one horizontal WGS 84 feature. Polygon holes are preserved. MultiGeometry parts of one family stay together. Mixed families get a separate row per family with the same placemark identity. Text `kml_id` and `kml_key` are required. For a missing ID, the key identifies a position in this file version only. Names, plain-text descriptions, folder path, style reference, Data and SimpleData (`data_*`) columns are optional. Duplicate XML IDs and ambiguous fields fail inspection.
- Longitude and latitude must be finite and in range. `kml_z` stores raw numbers or nulls as JSON nested by part, ring and vertex. A line or point has one ring. `kml_altitude_modes` stores a string per part, defaulting to clampToGround. Neither absolute heights nor ground, sea-floor, relative or other modes place features in a 3D scene. There is no terrain sampling or vertical conversion.
- Fixed ABGR colors from inline Style or a same-document Style ID apply to lines, polygon fills and circle markers. Inline Style takes precedence. Line widths use 0.75 points per pixel and circles use 6 points times the icon scale. Sizes outside 0.01–144 points and layers with mixed styles use defaults. Style maps, balloons, tours, tracks, animations, models, overlays, labels and visibility settings do not carry over.
- The reader treats descriptions and references as inert data. NetworkLinks, remote styles and icons never load. XML input must be UTF-8 with no DTD. Limits are 8 MiB of XML, 150,000 nodes, 20,000 placemarks, 200,000 vertices, 12 nested containers or MultiGeometry levels each and 32 MiB of feature payload.
- KMZ accepts up to 16 MiB compressed, 32 MiB expanded and 128 members. Provide one KML file. Optional PNG, JPEG, GIF, WebP, BMP or SVG members are limited to 4 MiB each. Images are counted and discarded without decoding, extracting or installing them. Links, traversal paths, overlapping files and nested archives are rejected.

### Refresh and verify

1. With the network disabled, inspect `trails.kmz`. Compare all four layers with `trails.kml`. Expect one ignored embedded icon in KMZ and warnings for network links, styles, altitude, balloons and animation. Select all four, keep the suggested text fields, acknowledge and import.
2. In **Layers**, expand the imported group and its version, then **Alpine → 森林 → Nord**. Look for a 9 pt brown circle at (5, 45), a red 3 pt multipart line and a translucent green polygon with a hole. In the point table check **Crête du lac**, ID **001**, code **0007**, label **北** and raw altitude **1200**. **Sud** has one default point named **南**. Save, close and reopen. Compare the same values.
3. Inspect `trails-update.kml` and choose **Refresh** for the original group under **Destination**. Expand **Current folders and fields**. Compare the prior mappings to the new **Updated stations** folder and the **data_access** field. Review and confirm **Refresh KML**. Check **Crête** at (5.1, 45.1) with **day use**. The prior version remains a hidden subgroup. Undo restores the prior version and redo restores the refresh.
4. A refresh creates new layer and feature identities. Earlier edits and references stay with the prior version. Unlock the current group before refreshing. Keep its latest version first and separate unrelated layers. If the source grouping changes and the target is unavailable, import a separate copy.

For typed access use `data.local.describe` on the new path, then `data.local.import`. The `kml` array follows layer order. For a refresh, get `data.kml.list` with empty arguments and copy the chosen entry's `target` unchanged into `selection.refresh`. The selection digest belongs to the new file and the target digest belongs to the current version. Omit `refresh` for a new import. A stale target is rejected. This example refreshes only the updated stations, after review.

```sh
carto capability invoke "$package" data.kml.list --args '{}'
carto capability invoke "$package" data.local.import --args - <<JSON
{"path":"$path","selection":{"version":1,"digest":"$digest",
 "refresh":{"group":"$group","batch":"$batch","digest":"$previous_digest"},
 "layers":[{"index":0,"accept_warnings":true,"fields":[
  {"name":"kml_id","policy":"text"},{"name":"kml_key","policy":"text"},
  {"name":"name","policy":"text"},{"name":"data_access","policy":"text"}]}]}}
JSON
```

## Verification

1. Open `layers.gpkg`. Select **sites** and **names**. Review both layers, keep **code** as text and set **names.name** to integer. Import must fail without a new layer. Change it back to text and retry. The group should have two rows in each table, two located sites and no invented locations in **names**. Undo and redo once. Reopen the saved document.
2. Open the shapefile ZIP, the raw shapefile with all sidecars, GeoJSON and GeoParquet separately. Compare the text codes, the null in **value** and both point coordinates. In a copy remove SHX and check the diagnostic. Remove PRJ with SHX restored and verify the missing CRS prompt.
3. Open `sites.tsv`. Choose **lon** and **lat**, then explicitly set EPSG:4326. Cancel while preparing. Reopen and import. Verify that code **002** is at (−111, 44). Inspect the elevation TIFF and check the bands before linking.
4. With the same absolute path and a saved package, compare the two typed operations below. Change the source bytes before a second import and verify the old digest is declined.

```sh
carto capability invoke "$package" data.local.describe --args - <<JSON
{"path":"$path"}
JSON

carto capability invoke "$package" data.local.import --args - <<JSON
{"path":"$path","selection":{"version":1,"digest":"$digest","layers":[
  {"index":0,"fields":[{"name":"code","policy":"text"}],
   "missing_crs":null,"x":null,"y":null,"accept_warnings":true}
]}}
JSON
```

The example selects one code column from the GeoJSON fixture. Set `digest` to the inspection result after reviewing the report. A repeated action with the same job key reuses its recorded outcome. [Typed inputs and results](../schemas/intake.schema.json)

To deliver the imported features or tables, see [Export geographic data](geographic-data-export.md).

## Spreadsheets and key joins

Open **File → Inspect and Import Local Data**. Choose an XLSX worksheet or enter its name. For delimited files choose UTF-8, Latin-1 or a UTF-16 byte order, with comma, tab, semicolon or pipe. The default separator is tab for TSV and comma for CSV. Select an optional inclusive rectangle such as B2:F90 and an absolute, one-based header row. Choose **Inspect Again** after changing a setting. A failed inspection leaves the controls available for corrections.

The preview shows up to three sample values per column, shortened to 100 characters, and counts empty cells, dates, cell errors and cached or missing formula results. The first row of the range supplies headings by default. Duplicate headings, malformed records and excess bounds stop the read. The preview never automatically drops a rejected record. Empty values become null. A displayed zero-padded ID with a simple 000 format retains its padding. Long text identifiers remain exact. Review inferred types and choose conversions explicitly.

Use the coordinate selectors for a point import or leave both blank to import an unlocated table or join values. X means longitude or easting and Y means latitude or northing. Check the two columns' samples and declare the actual source CRS. The sheet has no implied CRS.

### Workbook limits

- Input is limited to 32 MiB, 100,000 rows, 256 columns, 500,000 cells, 32 KiB per cell and 32 MiB decoded text. A workbook may have at most 1,024 ZIP members, 128 sheet names and 32 MiB of selected XML. This reader only opens known workbook parts and a selected internal worksheet. No extraction, external access, XML document types, macros, formula execution, protected file access or legacy XLS reading.
- Formula caches may be stale. Columns containing an error or a formula without a usable result must be omitted. Imported text, sheet names and headings are untrusted values, including text that looks like instructions. Review settings before asking an assistant to make a change.
- Serial dates stay in their stored form. The preview identifies the 1900 or 1904 epoch. ISO date strings retain offsets. There is no automatic calendar or time zone conversion. Complex custom displays and visual formatting are outside this reader.

### Verify the join

1. Import places.geojson and select its layer. Open counts.xlsx. Check the Counts worksheet. The first column shows 001, 002, 003 and one blank. Check Unicode text, four dates, four cached doubling results, four missing tripling results and the 19-digit text identifiers. The missing-result field is unavailable. Keep code as text and count as integer, omit the other fields, leave X and Y blank and acknowledge the warnings.
2. Enter code for each key and use the prefix sheet_. **Review Join** should show two matches, two unmatched file rows including a null key and no duplicate file keys. Select **Apply Join**. Inspect sheet_count, then Undo and Redo. Save, reopen and use **Refresh Saved Join** with the same workbook. The stored worksheet, range and conversions are reused. Choose a modified copy to compare added and removed keys and inferred types. Source columns required by the mapping must still exist. A manual edit to a previously joined value stops refresh before publication.
3. In a separate copy of the original layer, choose Duplicate keys, B2:C5, header 2. Review the duplicate group. No arbitrary first match is allowed. Two headings with the same range fails before import. Try a conflicting prefix, cancel a review and change the source bytes between review and application. No edit should be published.

**Apply Join** rechecks the workbook and prepares the joined values on a private copy in the background. **Cancel** before publication leaves the map and Undo history unchanged. A database operation already in progress may finish on the worker. If the map changes during preparation, choose **Back to Fields** and review again.

One saved spreadsheet mapping is supported per destination layer. The underlying key join uses the layer key type. It reports conversion failures, duplicates after conversion, null keys and unmatched counts. Repeated destination keys match independently. NULL never matches NULL. Unmatched destination rows remain with null joined values. The immutable snapshot and mapping are stored in the project database. Undo and Redo do not reopen the source. Standard CSV, Parquet and GeoPackage joins from the table inspector remain available.

### Typed workbook review

Invoke data.local.describe with the absolute path and an optional sheet object. Use the returned digest and the exact sheet.options in the choice. A worksheet selection is part of the digest. This example uses the first worksheet.

```json
{
  "layer_id": "<destination UUID>",
  "path": "/absolute/path/counts.xlsx",
  "mapping": {
    "key": "code", "other_key": "code", "prefix": "sheet_",
    "selection": {
      "version": 1, "digest": "<inspected digest>",
      "layers": [{
        "index": 0, "sheet": {"worksheet": "Counts"},
        "fields": [{"name": "code", "policy": "text"}, {"name": "count", "policy": "integer"}],
        "accept_warnings": true
      }]
    }
  }
}
```

Pass this request to data.sheet.preview. Omit mapping to review a saved refresh. Pass the unmodified preview as report with layer_id and path to data.sheet.apply in the same open document. Review the returned warnings, changed types, match counts, key differences and edited rows before accepting.

## Read-only FileGDB

In **File → Inspect and Import Local Data**, select a closed .gdb folder or a file ending in .gdb.zip. A ZIP must contain a single .gdb folder at its root. Choose the classes and tables you need. The picker prefixes grouped classes with their feature dataset. Review individual warnings and field policies before importing. The original directory is never opened by a driver. Only the isolated snapshot is passed to OpenFileGDB, in vector read-only mode. The map stores materialized rows, not a connection or a write-back target.

| Input | Local table behavior |
| --- | --- |
| Object IDs | The original ID is offered as gdb_objectid, initially an integer. Retain it for later comparison. A conflicting attribute name blocks the class. IDs are local to a class and may change when its supplier recreates the file. |
| Attributes | Preserve field names, nulls, signed integral values, real numbers and text under the selected policies. Dates and timestamps are ISO text. Raw domain codes stay as values. The picker reports domain names and aliases. No constraints, display substitutions or relationship joins are applied. |
| Geometry | The reader uses the driver-declared CRS and ISO WKB for supported linear points, lines and polygons including multipart, Z and M. Missing CRS requires a user choice. A curve blocks that entire class. There is no implicit linearization or tolerance. |
| Other content | Relationship definitions, raster datasets, opaque binary fields, attachments, styles, layouts, topology rules, enterprise versioning and provider editing are outside the adapter. Seeing a related table does not activate relationship semantics. |

Use at most 128 regular components, 512 MiB expanded and 128 MiB compressed. The adapter accepts standard .gdbtable and .gdbtablx pairs, common index files and the gdb and timestamps files. Supply a clean, closed copy without symlinks, locks, extra directories or unrelated contents. Missing catalog files or indexes fail inspection. Class and row limits from the general matrix still apply. New component layouts require separate compatibility checks.

### Verify FileGDB on a packaged build

1. Use [the original fixture](../testdata/intake/survey.gdb.zip). Import Survey / Sites, Survey / Paths and Notes. Verify two EPSG:3857 XYZM points, one two-part path and two unlocated rows. Expect object IDs 1 and 2, codes 001 and 002, one null status, alias Site code and domain Quality. Check the curve refusal on Arcs.
2. Cancel once. Repeat the selection and compare with data.local.describe and data.local.import using the same options. Undo and redo the group, save, close and reopen. Unpack the fixture and repeat on its folder. Compare regular file hashes before and after. Remove a .gdbtablx from a disposable copy and verify the missing component diagnostic.
3. For #72, the bundled GDAL 3.13.1 build enables OGR_ENABLE_DRIVER_OPENFILEGDB. The relocated native probe requires the registered driver. Test on a clean Mac with no developer libraries. Compare Sites and Paths with another GIS reader, including the M ordinates and number of line parts. Driver registration alone does not qualify a deployment or every geodatabase variant.

## Parquet tables and GeoParquet

Use **File → Import Data…** or **File → Inspect and Import Local Data…** for a single local Parquet file. The DuckDB 1.5.6 Parquet and spatial extensions read the footer and decode the selected WKB column. GDAL/PROJ must recognize the supplied CRS. The packaged check for #72 must repeat these cases offline with those extensions and the bundled CRS database. No Overture credentials are needed.

- Without a geo entry, choose coordinates or import an attribute table. For GeoParquet 1.0.0 or 1.1.0 select the geometry column explicitly when more than one is declared. Each becomes a separate layer. We accept up to eight planar WKB columns. Review the primary column, declared type and extent, units and CRS. Supply a CRS for an absent or null definition. Unknown versions, missing encodings, spherical edges and dynamic coordinate epochs are refused.
- The maximum file size and total uncompressed column chunks are each 512 MiB. The limit of 5,000,000 rows applies before filtering. The estimate excludes staging, indexes and project storage. The geo entry may be at most 1 MiB. Select one physical file. Directory datasets and globs are unsupported. No siblings or Hive partitions are combined.
- Select scalar fields. Unsigned 64-bit keys default to text, preserving all digits. Signed integers, shorter unsigned integers, booleans, strings and floats have scalar policies. Omit unsupported values such as nested arrays or records. No flattening or extrapolation from the first row occurs. Null attributes and WKB Z and M values survive storage. Map display is horizontal.
- Choose a unique, non-null text or integer stable key to compare revisions. An optional filter compares the DuckDB text representation of one supported field with a literal value, up to 4,096 bytes. Nulls do not match. The stored selection includes the column metadata, key and filter. The existing table inspector still handles Parquet key joins.

### Check geometry and revisions

1. Open [ordinary.parquet](../testdata/intake/ordinary.parquet). Confirm code 007 stays text. Open [two-geometries.parquet](../testdata/intake/two-geometries.parquet) and check that neither column is preselected. The anchor_pt column requires an explicit CRS. Use EPSG:4326 for this fixture.
2. Choose survey with code as key, omit details, acknowledge warnings and filter code to 18446744073709551615. Expect one row with a null note and POINT ZM (1 2 3 400). Cancel before adding, then import the two unfiltered rows. Save and reopen.
3. Select that layer and open [revised.parquet](../testdata/intake/revised.parquet). Choose **Review Revision of Selected Layer…**. Expect one retained key, one addition and one removal. **Add Revision** preserves the old layer, styling and references. Undo and redo. A missing column or changed declared CRS requires a separate import.
4. For typed tools, inspect with data.local.describe. On the selected entry of selection.layers for data.local.import, set parquet to {"stable_key":"code","filter_field":"code","filter_equals":"18446744073709551615"} or supply the key alone. Use data.parquet.preview on a later file with layer_id and path and review its counts before passing the returned selection and new path to data.local.import.
