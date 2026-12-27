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

[walk.gpx](walk.gpx) extends this synthetic set with two waypoints, one two-point route and one track with two two-point segments. It includes Unicode, an escaped ampersand, an explicit zero elevation, missing values, a timestamp offset and an inert extension link to an invalid domain. [GPX checks](../../docs/gpx.md)
