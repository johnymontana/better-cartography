# Inspect and import local data

Use **File → Inspect and Import Local Data**. Choose one local file. Review the detected driver, names, counts, geometry, CRS, units, fields and warnings. Select one or more tables. Select **Text** for codes, particularly values like `001`. Omit columns you do not need. Choosing a different type requests a strict conversion. A fractional value cannot be converted to an integer by rounding. Real numbers have double precision. A number already stored as a number cannot recover leading zeros.

On an attribute table you can leave both coordinate fields blank, or choose two different included columns and enter their actual CRS. X is longitude or easting and Y is latitude or northing. No transform or source CRS is inferred from the location of a file, a project or a bounding box. Unlocated tables are displayed as layers with an empty geometry column so the table inspector can read their attributes.

Acknowledge each selected layer's warnings, then choose **Import**. All the new vector tables share a single private database and one Undo step. A multi-table result appears as a group. Invalid geometry, missing fields, source changes between inspection and preparation, a document edit during staging or a conversion failure discard the entire candidate. **Cancel** can stop publication while a native reader finishes its current call. Undo removes the layer or group. Redo restores it. The document records the original file name, sublayer, driver, input digest and field choices. A linked TIFF still needs its original path and sidecars.

## Compatibility matrix 1

The actual driver must open the isolated snapshot. A filename extension alone is insufficient. The fixture paths below are relative to [the CC0 intake set](../testdata/intake/README.md), except for the linked terrain fixture. These are development checks for #72 and #405. A release package must repeat the checks using its own bundled build.

| File and reader | Supported subset and review points | Example |
| --- | --- | --- |
| GeoPackage, GDAL GPKG | Features and attributes. Closed, checkpointed files. The standard spatial index, CRS WKT, schema and metadata extensions are permitted. No tiles, raster tables, arbitrary extensions or external references. | [layers.gpkg](../testdata/intake/layers.gpkg) |
| GeoJSON, GDAL GeoJSON | FeatureCollection or Feature, up to 64 MiB. Nested objects stay JSON text. Unsupported lists must be omitted. Text IDs and nullable fields are retained. Review driver type promotion on mixed properties. | [places.geojson](../testdata/intake/places.geojson) |
| Shapefile, GDAL ESRI Shapefile | SHP, SHX and DBF are required. Include PRJ and CPG when available. Review DBF decoding and decimal precision. A missing projection needs explicit input. Already shortened DBF field names cannot be recovered. | [sites.shp](../testdata/intake/sites.shp) with peers, [sites.zip](../testdata/intake/sites.zip) |
| KML and KMZ, offline XML reader | Select placemarks by folder and geometry family. Review the altitude, style and resource losses below. | [trails.kml](../testdata/intake/trails.kml), [trails.kmz](../testdata/intake/trails.kmz), [trails-update.kml](../testdata/intake/trails-update.kml) |
| Delimited text, GDAL CSV | First row headings, comma or tab by extension. Empty cells are null. Fields start as text. Select X and Y to create points. | [names.csv](../testdata/intake/names.csv), [sites.tsv](../testdata/intake/sites.tsv) |
| Parquet, DuckDB | One local file. Attributes, or one GeoParquet 1.0.0 or 1.1.0 WKB geometry. Review the declared CRS. Omit unsupported nested fields. Multiple geometry selection, filtering and refresh belong to #438. | [sites.parquet](../testdata/intake/sites.parquet) |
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
