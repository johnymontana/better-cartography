# Local intake fixtures

All observations and names are original synthetic test data dedicated to the public domain under CC0 1.0. No location is a surveyed control. All coordinate pairs are WGS 84 longitude and latitude.

| Code | Name | Value | Longitude | Latitude | Z when present |
| --- | --- | --- | --- | --- | --- |
| 001 | North | 3 | −110 | 43 | 2100 |
| 002 | São João | null | −111 | 44 | 2500 |

`places.geojson`, `names.csv` and `sites.tsv` supply the source records. GDAL 3.10.3 on Linux wrote the GeoPackage and shapefile fixtures using the following commands in an empty output directory containing the source records. The ZIP contains the five shapefile components at its root. The second GeoPackage layer is an unlocated table.

```sh
ogr2ogr -f GPKG layers.gpkg places.geojson -nln sites
ogr2ogr -update -f GPKG layers.gpkg names.csv -nln names -nlt NONE
ogr2ogr -f 'ESRI Shapefile' sites.shp places.geojson -lco ENCODING=UTF-8
python3 -m zipfile -c sites.zip sites.shp sites.shx sites.dbf sites.cpg sites.prj
```

DuckDB 1.5.6 with its matching spatial extension wrote the 2D WKB GeoParquet sample.

```sql
COPY (
    SELECT code, name, value, ST_Point(lon,lat)::GEOMETRY('EPSG:4326') AS geometry
    FROM (VALUES ('001','North',3,-110,43),('002','São João',NULL,-111,44)) AS pts(code,name,value,lon,lat)
) TO 'sites.parquet' (FORMAT PARQUET);
```

The synthetic CC0 workbook counts.xlsx was made with openpyxl. Sheet Counts contains three padded identifiers, a null key, Unicode, dates, 19-digit text identifiers and two sets of formulas. The cached doubling results were inserted directly into the worksheet XML. The tripling cells have no cached results. The other sheets exercise non-default headers, duplicate keys, a changed key set and conflicting headings. No recalculation is required.

Check expected data and diagnostics with [the version 4 intake matrix](../../docs/local-intake.md).

The original CC0 survey.gdb.zip was generated with GDAL 3.10.3 OpenFileGDB and [create-filegdb.py](create-filegdb.py). It includes the Survey dataset, Sites (two EPSG:3857 points ZM at 10 20 8 200 and 30 40 9 300), Paths (one two-part line), Notes (two attribute rows) and Arcs (one unsupported circular string). The code field has an alias. The status field uses the Quality coded domain with 1 for Verified and 2 for Draft. The second site has null status. Use ogrinfo -ro -al on the unpacked folder to inspect the baseline. Database-generated UUIDs and timestamps can differ on regeneration.

DuckDB 1.5.6 generated four original CC0 Parquet cases for [the local file checks](../../docs/local-intake.md#parquet-tables-and-geoparquet). The ordinary table has text code 007. The two GeoParquet 1.1.0 files contain WKB columns survey (WGS 84 XYZM), anchor_pt (undeclared CRS) and nested details. The first survey point in two-geometries.parquet is 1 2 3 400 and has a null note. Its key is the largest unsigned 64-bit integer. revised.parquet keeps the second key and replaces the first. row-limit.parquet holds the constant true repeated 5,000,001 times with Zstandard compression. The reader should refuse it based on the footer before scanning the data.

[walk.gpx](walk.gpx) extends this synthetic set with two waypoints, one two-point route and one track with two two-point segments. It includes Unicode, an escaped ampersand, an explicit zero elevation, missing values, a timestamp offset and an inert extension link to an invalid domain. [GPX checks](../../docs/gpx.md)

## Alpine KML and KMZ

The separately authored synthetic Alpine examples use the same CC0 dedication. `trails.kml` includes an ID shared across point and line families, a multipart line, a polygon with a hole, a second point without an ID, Unicode text and inert references to the reserved domain example.invalid. `trails.kmz` stores that same file as `doc.kml` alongside a synthetic one-pixel image at `icons/symbol.png`. No downloaded assets are required. `trails-update.kml` retains a placemark ID but changes the folder hierarchy, position and field names. See the [offline verification steps](../../docs/local-intake.md#refresh-and-verify).
