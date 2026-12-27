# Export geographic data

Select a local vector or attribute layer in **Layers**. Optionally select features in its attribute table. Choose **File → Export Geographic Data…**. Select several layers before opening the sheet to deliver them in one GeoPackage. For a rendered map or page, use **File → Export…**.

1. Review the selected tables and row IDs. A blank row list includes all features even when a style or table filter hides some rows. Edit the comma-separated IDs to change the selection. Use IDs from the current table snapshot.
2. Choose the format and coordinate policy. Leave the output CRS blank to keep each source's horizontal CRS, or enter a two-dimensional EPSG code. GeoJSON always uses WGS 84 longitude and latitude. Z and M require explicit consent to remove them.
3. Expand **Fields and output names**. Uncheck any attributes to omit. Edit the destination column names as needed. Include a stable field such as a text identifier for later matching. A database feature ID can change in a new file.
4. Choose **Review**. Check the source or derived designation, feature count, geometry families, transform, coordinate dimensions, null counts, output names, storage types and omissions. The operation disclosure shows the actual local PROJ pipeline and published accuracy when known. Resolve any errors. Changing an option clears the review.
5. Acknowledge the review and choose **Export…**. Select an output path outside the document package. **Replace Entire File** removes all previous contents, including any other tables. Close existing GeoPackages and checkpoint edits first. There is no append. A different destination is safer when sharing an existing database.

Export uses the current table's geographic geometry. A derived layer delivers its stored result without recomputing its recipe. Display displacement, symbol overrides, clipping and simplification have no effect. The export uses one database read transaction. Changing the document or data after review requires another review.

**Cancel** discards work before publication. After the atomic write is issued, the sheet waits for its actual result. An error reporting a possible external effect requires inspection of the destination and retained recovery before another attempt. Ordinary preparation failure or cancellation leaves the existing file alone. File writes are separate from document Undo and do not change the project revision.

## Format contract

| Format | Geometry | Attributes |
| --- | --- | --- |
| GeoPackage | Up to 16 tables. One type per spatial table or GEOMETRY for mixed families. A selection with entirely null geometry becomes an attribute table. Coordinates use double precision. | UTF-8 text, signed 64-bit integer, real, Boolean as 1/0, SQL nulls. The driver generates a new fid. |
| GeoJSON | One FeatureCollection. Horizontal EPSG:4326, longitude first. Null geometry stays null. No antimeridian splitting or ring reordering. | Text, number, Boolean or null. Integers beyond ±9,007,199,254,740,991 are refused for reader interoperability. |
| CSV | One table. Attributes only, generated x and y columns for single points, or a wkt column for all supported geometries. WKT formatting can round coordinates. The CRS is in the review manifest. | UTF-8 with comma separators and CRLF records. Nulls use the reserved marker \N. Import codes as text and disable spreadsheet formula evaluation. |

Point, LineString, Polygon and multipart equivalents are supported. Invalid, empty, curved or collection geometries must be repaired or converted first. Choose a horizontal target for a 3D source CRS. Transforms use the same fixed, offline operation resolver as measurements. No vertical transformation occurs. A missing required grid stops export.

Each source needs a physical project table with at most 256 attributes. Views, tile sources and generated or defaulted expressions are refused. Choose up to 128 scalar attributes per table. Supported source types are VARCHAR, Boolean, signed integers through BIGINT, unsigned integers through UINTEGER, FLOAT and DOUBLE. Convert other types, including lists, structs, binary, decimals and dates, to reviewed scalar fields first or explicitly omit them. Non-finite numbers and NUL in text fail validation. Names must be unique, at most 128 UTF-8 bytes, and free of control characters or leading and trailing whitespace. Avoid driver-reserved and generated names.

The working limits are 100,000 rows and one million cells including geometry across the file, 20,000 explicit IDs per layer, 32 MiB of text and geometry, 4 MiB per geometry and 256 MiB of final output.

## Typed workflow

The [schema](../schemas/delivery.schema.json) defines the request and structured manifest. Use **data.vector.preview** and **data.vector.export** through the same registry in the CLI or local assistant. The following example uses one table and CSV. Replace the layer ID and path with values for the open package.

```sh
request='{"format":"csv","csv":"xy","target_crs":"EPSG:4326","discard_zm":true,
  "layers":[{"layer_id":"LAYER_UUID","name":"sites","row_ids":[0,1],
    "fields":[{"source":"code","name":"identifier"},{"source":"name","name":"name"},
              {"source":"value","name":"value"}]}]}'
carto capability invoke "$package" data.vector.preview --args "{\"request\":$request}"
```

Inspect the manifest, including omissions and warnings. Put the returned review digest in `review`. Use the **same request**. The digest binds the source revisions, choices, selection, transformation and reviewed values. The path is subject to separate file-write approval.

```sh
carto capability invoke "$package" data.vector.export --args - <<JSON
{"request":$request,"review":"$review","path":"/absolute/path/sites.csv","replace":false}
JSON
```

If the operation requests approval, review the exact path and overwrite policy and repeat the same call with `--approval "$approval_id"`. Set `replace` to true only to authorize full replacement. A new write returns the structured manifest. Retrying a recorded job key returns the previous outcome without writing a second time.

## Independent readback

1. Use **File → Inspect and Import Local Data** separately for [places.geojson](../testdata/intake/places.geojson) and [names.csv](../testdata/intake/names.csv). Keep all suggested types and leave the CSV unlocated. Keep all rows.
2. Select both layers, then **File → Export Geographic Data…**. Name the output tables **sites** and **notes**, respectively. Rename the **code** column to **identifier** in each. Choose **EPSG:4326** and allow Z/M removal. Verify two sites with Z, two unlocated notes and one null value per table. Export **delivery.gpkg**.
3. Select only the point layer. Repeat the field mapping and dimension choices, writing **sites.geojson** and **sites.csv** with **Point X and Y** and **EPSG:4326**. Use the same directory for all three.
4. Run `python3 testdata/intake/check_delivery.py OUTPUT_DIRECTORY`. It uses Python's SQLite, binary WKB, JSON and CSV readers. Confirm IDs 001 and 002, North and São João, the nulls, expected types and positions (−110, 43) and (−111, 44). Compare with `ogrinfo -ro -al OUTPUT_DIRECTORY/delivery.gpkg`.
5. Move a point's display symbol, export again and repeat the check. Select one row and export separately to verify the reduced count. Cancel a replacement and verify the prior bytes remain. Try a missing row ID, duplicate output name or an unavailable target CRS. Each must stop before publication.
