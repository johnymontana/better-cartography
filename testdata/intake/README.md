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

Check expected data and diagnostics with [the version 1 intake matrix](../../docs/local-intake.md).

## Alpine KML and KMZ

The separately authored synthetic Alpine examples use the same CC0 dedication. `trails.kml` includes an ID shared across point and line families, a multipart line, a polygon with a hole, a second point without an ID, Unicode text and inert references to the reserved domain example.invalid. `trails.kmz` stores that same file as `doc.kml` alongside a synthetic one-pixel image at `icons/symbol.png`. No downloaded assets are required. `trails-update.kml` retains a placemark ID but changes the folder hierarchy, position and field names. See the [offline verification steps](../../docs/local-intake.md#refresh-and-verify).
