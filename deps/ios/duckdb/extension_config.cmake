# Extensions linked into the static DuckDB library for iOS, read by DuckDB's
# CMake build through DUCKDB_EXTENSION_CONFIGS (deps/ios/build-duckdb.sh).
#
# DuckDB's own base configuration adds core_functions and parquet. Everything
# listed here is linked into the library and loaded by DuckDB itself whenever
# a database instance is created (the generated extension loader), which is
# what the engine's linked-extension mode requires
# (engine/crates/carto-data/src/runtime.rs).

duckdb_extension_load(json)

# CARTO_SPATIAL_SOURCE_DIR is the patched duckdb-spatial tree and
# CARTO_SPATIAL_VERSION its short revision; the tree is an export without a
# .git directory, so DuckDB cannot derive the version itself.
if(NOT CARTO_SPATIAL_SOURCE_DIR OR NOT CARTO_SPATIAL_VERSION)
  message(FATAL_ERROR "CARTO_SPATIAL_SOURCE_DIR and CARTO_SPATIAL_VERSION must be set")
endif()
duckdb_extension_load(spatial
    SOURCE_DIR ${CARTO_SPATIAL_SOURCE_DIR}
    INCLUDE_DIR ${CARTO_SPATIAL_SOURCE_DIR}/src/spatial
    EXTENSION_VERSION ${CARTO_SPATIAL_VERSION}
)
