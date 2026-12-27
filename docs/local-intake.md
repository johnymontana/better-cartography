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
| Delimited text, GDAL CSV | First row headings, comma or tab by extension. Empty cells are null. Fields start as text. Select X and Y to create points. | [names.csv](../testdata/intake/names.csv), [sites.tsv](../testdata/intake/sites.tsv) |
| Parquet, DuckDB | One local file. Attributes, or one GeoParquet 1.0.0 or 1.1.0 WKB geometry. Review the declared CRS. Omit unsupported nested fields. Multiple geometry selection, filtering and refresh belong to #438. | [sites.parquet](../testdata/intake/sites.parquet) |
| GPX 1.0 or 1.1, bounded XML | Choose waypoints, routes, segmented tracks and optional point layers. The project archives the original file including unselected locations. [Review output mappings and limits](gpx.md). | [walk.gpx](../testdata/intake/walk.gpx) |
| TIFF or COG, GDAL GTiff | Link a georeferenced local dataset with all original bands. A world file supplies a transform only. Missing CRS or transform is inspectable and blocks linking. Place ungeoreferenced artwork on a page. | [Elevation in feet](../testdata/catalog-fixtures/raster/dem-3857-ft.tif) |

The general workflow accepts 512 MiB of input after expansion, 64 layers, 256 fields or bands and five million rows per table. ZIP accepts 128 MiB compressed and up to 128 flat, regular shapefile components. Directory paths, links, overlapping members and unrecognized members are rejected. Materialization uses the original ISO WKB coordinates including supported Z/M dimensions. An input field called `geom` would collide with the generated column and must be omitted. The legacy single-file and network importers remain separate. This matrix grants no additional network access. It does not qualify every installed GDAL driver.

This workflow loads the bundled or previously installed spatial extension. It never installs an extension at inspection time. For a development checkout, complete the project's DuckDB setup before working offline.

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
