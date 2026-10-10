# 0003. DuckDB + spatial as the project database

Status: accepted
Date: 2026-10-08

## Context

Imported data must be queryable, indexable and large (country-scale OSM,
Overture themes). Style expressions, the field calculator and the agent all
need an expression language. GeoParquet is the modern interchange format and
Overture is published as Parquet on object storage.

## Decision

Every project embeds a DuckDB database (`data.duckdb` in the package) with the
spatial, httpfs, parquet and json extensions. Imports go through `ST_Read`
(GDAL inside DuckDB) into tables with `GEOMETRY` columns and R-tree indexes.
Style filters and data-driven properties are SQL compiled into one vectorized
query per layer per render. The agent's `run_sql` tool is the same engine.
Rasters, warping and vector metadata use the full GDAL library directly,
because DuckDB spatial's bundled GDAL is vector-only.

## Alternatives considered

- SQLite/GeoPackage + GEOS — ubiquitous but row-oriented and slow for
  analytics; no Parquet or remote-object reads.
- In-memory georust only — fast for geometry, but no SQL, no persistence and
  the agent would need a bespoke query language.

## Consequences

- Development uses `INSTALL spatial` at first run; packaged builds ship the
  extension files inside the bundle and set `extension_directory`.
- The app keeps a working copy of the database outside the document package
  because `NSDocument` saves packages atomically (the in-package file would
  be swapped out from under an open connection); the working copy is exported
  into the package on every save.
- Database files are written in DuckDB's `v1.5.0` storage format, the first
  that keeps a geometry column's CRS in its type (`GEOMETRY('EPSG:4326')`);
  the default format stores plain `GEOMETRY` (#186). Older DuckDB builds
  cannot open them.
- An imported table holds the source's attribute columns and its geometry;
  the feature id is DuckDB's `rowid`. `ST_Read`'s made-up `OGC_FID` is dropped
  when it only numbers the rows (#186).
- DuckDB is compiled from source by the `duckdb` crate (`bundled`), which is
  slow on first build but hermetic.
