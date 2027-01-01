/* Link and run check for the static DuckDB that deps/ios/build-duckdb.sh
 * builds: the spatial extension must be there without INSTALL or LOAD, and
 * must work against the GDAL, PROJ and GEOS of the native prefix.
 *
 * Prints one `name = value` line per fact and exits 1 if any query fails.
 * A transform needs proj.db: run with PROJ_DATA set to <prefix>/share/proj.
 * The first argument, if given, is a directory to write a test file into
 * (default: TMPDIR).
 *
 * The engine's own probe is engine/crates/carto-data/examples/spatial_probe.rs;
 * this one needs no Rust build, so it also checks the device slice's link. */
#include <duckdb.h>

#include <stdio.h>
#include <stdlib.h>
#include <string.h>

static int failures;

static void query(duckdb_connection connection, const char *name, const char *sql) {
  duckdb_result result;
  if (duckdb_query(connection, sql, &result) != DuckDBSuccess) {
    printf("%s = FAILED: %s\n", name, duckdb_result_error(&result));
    failures++;
  } else {
    char *value = duckdb_value_varchar(&result, 0, 0);
    printf("%s = %s\n", name, value ? value : "(null)");
    duckdb_free(value);
  }
  duckdb_destroy_result(&result);
}

int main(int argc, char **argv) {
  duckdb_database database;
  duckdb_connection connection;
  char *error = NULL;
  if (duckdb_open_ext(NULL, &database, NULL, &error) != DuckDBSuccess) {
    printf("open = FAILED: %s\n", error ? error : "?");
    duckdb_free(error);
    return 1;
  }
  if (duckdb_connect(database, &connection) != DuckDBSuccess) {
    printf("connect = FAILED\n");
    return 1;
  }

  query(connection, "duckdb.version", "SELECT version()");
  query(connection, "duckdb.platform", "PRAGMA platform");
  query(connection, "duckdb.loaded_extensions",
        "SELECT string_agg(extension_name || '@' || extension_version || '/' || install_mode, "
        "', ' ORDER BY extension_name) FROM duckdb_extensions() WHERE loaded");
  query(connection, "duckdb.settings",
        "SELECT 'autoinstall=' || current_setting('autoinstall_known_extensions') || "
        "' autoload=' || current_setting('autoload_known_extensions')");
  query(connection, "spatial.point", "SELECT ST_AsText(ST_Point(1, 2))");
  query(connection, "spatial.proj_version", "SELECT DuckDB_PROJ_Version()");
  query(connection, "spatial.gdal_drivers", "SELECT count(*) FROM ST_Drivers()");
  query(connection, "geos.buffer_area",
        "SELECT ST_Area(ST_Buffer(ST_Point(0, 0), 1.0, 8))");
  query(connection, "transform.wgs84_to_utm12n",
        "SELECT ST_AsText(ST_Transform(ST_Point(-110.8024, 43.7412), 'EPSG:4326', "
        "'EPSG:32612', always_xy := true))");

  const char *directory = argc > 1 ? argv[1] : getenv("TMPDIR");
  char path[1024];
  if (!directory || strchr(directory, '\'') ||
      snprintf(path, sizeof path, "%s/carto-duckdb-smoke.geojson", directory) >=
          (int)sizeof path) {
    printf("st_read.geojson = FAILED: no usable directory for the test file\n");
    failures++;
  } else {
    FILE *file = fopen(path, "w");
    if (!file) {
      printf("st_read.geojson = FAILED: could not write %s\n", path);
      failures++;
    } else {
      fputs("{\"type\":\"FeatureCollection\",\"features\":[{\"type\":\"Feature\","
            "\"properties\":{\"name\":\"Grand Teton\"},\"geometry\":{\"type\":\"Point\","
            "\"coordinates\":[-110.8024,43.7412]}}]}",
            file);
      fclose(file);
      char sql[1280];
      snprintf(sql, sizeof sql,
               "SELECT count(*)::VARCHAR || ' row: ' || any_value(name) || ' ' || "
               "any_value(ST_AsText(geom)) FROM ST_Read('%s')",
               path);
      query(connection, "st_read.geojson", sql);
      remove(path);
    }
  }

  query(connection, "json.to_json", "SELECT to_json(struct_pack(n := 1))::VARCHAR");
  query(connection, "parquet.linked",
        "SELECT count(*) FROM duckdb_functions() WHERE function_name = 'read_parquet'");

  duckdb_disconnect(&connection);
  duckdb_close(&database);
  printf("smoke = %s\n", failures ? "FAILED" : "ok");
  return failures ? 1 : 0;
}
