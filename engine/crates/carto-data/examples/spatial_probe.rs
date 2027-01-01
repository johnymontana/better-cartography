//! Opens databases the way the engine does and prints what DuckDB's spatial
//! extension answers, one `name = value` line per fact, so two builds can be
//! compared with `diff`. Written for the build whose extensions are linked
//! into DuckDB (iOS, `src/runtime.rs`), where it is the proof that spatial is
//! there without `INSTALL` and without `LOAD` of a file; it runs the same on
//! a Mac, where spatial is installed or loaded from a file.
//!
//! ```sh
//! cargo run -p carto-data --example spatial_probe              # this Mac
//! # iOS simulator: build with scripts/build-engine-ios.sh's environment, then
//! SIMCTL_CHILD_PROJ_DATA=<prefix>/share/proj SIMCTL_CHILD_GDAL_DATA=<prefix>/share/gdal \
//!   xcrun simctl spawn booted engine/target/aarch64-apple-ios-sim/release/examples/spatial_probe
//! ```
//!
//! With `CARTO_PROBE_RESOURCES=<directory holding gdal/ and proj/>` the probe
//! first calls `initialize_bundled_runtime`, as a packaged app does, instead
//! of relying on `PROJ_DATA` and `GDAL_DATA`.
//!
//! Floating-point results are printed with their shortest exact decimal form
//! and their bit pattern, so a difference in the last place shows.
//!
//! The process exits 1 when a line that every build must produce is missing.

use std::path::Path;

use carto_data::Database;
use duckdb::Connection;

/// The point every transform starts from: longitude, latitude in degrees
/// (Grand Teton, inside UTM zone 12).
const LON: f64 = -110.802_4;
const LAT: f64 = 43.741_2;

struct Probe {
    failed: bool,
}

impl Probe {
    fn line(&self, name: &str, value: impl std::fmt::Display) {
        println!("{name} = {value}");
    }

    /// A fact every build must be able to produce.
    fn required(&mut self, name: &str, result: Result<String, String>) {
        match result {
            Ok(value) => self.line(name, value),
            Err(error) => {
                self.failed = true;
                self.line(name, format!("FAILED: {error}"));
            }
        }
    }

    /// A fact that depends on the build (a function only some spatial
    /// versions have, for example).
    fn optional(&self, name: &str, result: Result<String, String>) {
        match result {
            Ok(value) => self.line(name, value),
            Err(error) => self.line(name, format!("unavailable: {error}")),
        }
    }
}

fn text(conn: &Connection, sql: &str) -> Result<String, String> {
    conn.query_row(sql, [], |row| row.get::<_, String>(0))
        .map_err(|e| e.to_string())
}

fn number(value: f64) -> String {
    format!("{value:?} [{:016x}]", value.to_bits())
}

/// `ST_Transform` of the probe point, as `x y` with bit patterns.
fn transform(conn: &Connection, from: &str, to: &str) -> Result<String, String> {
    let sql = format!(
        "SELECT ST_X(g), ST_Y(g) FROM (SELECT ST_Transform(ST_Point({LON}, {LAT}), '{from}', \
         '{to}', always_xy := true) AS g)"
    );
    conn.query_row(&sql, [], |row| {
        Ok((row.get::<_, f64>(0)?, row.get::<_, f64>(1)?))
    })
    .map(|(x, y)| format!("{} {}", number(x), number(y)))
    .map_err(|e| e.to_string())
}

/// The same transform through the engine's own GDAL and PROJ, which is how
/// the engine reprojects rasters and extents. Where the extension is linked
/// in this is the PROJ the extension uses too; on a Mac the extension file
/// has a private, older one.
fn engine_transform(from: u32, to: u32) -> Result<String, String> {
    use gdal::spatial_ref::{AxisMappingStrategy, CoordTransform, SpatialRef};
    let reference = |code| {
        SpatialRef::from_epsg(code).map(|mut reference| {
            reference.set_axis_mapping_strategy(AxisMappingStrategy::TraditionalGisOrder);
            reference
        })
    };
    let (source, target) = (
        reference(from).map_err(|e| e.to_string())?,
        reference(to).map_err(|e| e.to_string())?,
    );
    let transform = CoordTransform::new(&source, &target).map_err(|e| e.to_string())?;
    let (mut x, mut y, mut z) = ([LON], [LAT], [0.0]);
    transform
        .transform_coords(&mut x, &mut y, &mut z)
        .map_err(|e| e.to_string())?;
    Ok(format!("{} {}", number(x[0]), number(y[0])))
}

fn main() {
    let mut probe = Probe { failed: false };
    probe.line(
        "build.extensions_linked",
        carto_data::runtime::extensions_linked(),
    );
    probe.line("build.target", std::env::consts::OS);
    for name in ["PROJ_DATA", "GDAL_DATA"] {
        probe.line(
            &format!("env.{name}"),
            std::env::var(name).unwrap_or_else(|_| "(unset)".into()),
        );
    }
    if let Some(resources) = std::env::var_os("CARTO_PROBE_RESOURCES") {
        match carto_data::runtime::initialize_bundled_runtime(Path::new(&resources)) {
            Ok(()) => probe.line("runtime.bundled", "initialized"),
            Err(error) => {
                probe.failed = true;
                probe.line("runtime.bundled", format!("FAILED: {error}"));
            }
        }
    } else {
        probe.line("runtime.bundled", "(not requested)");
    }

    // The engine's own way to open a database: it installs or loads nothing
    // when the extensions are linked, and refuses if spatial is not loaded.
    let db = match Database::open_in_memory() {
        Ok(db) => db,
        Err(error) => {
            println!("database.open_in_memory = FAILED: {error}");
            std::process::exit(1);
        }
    };
    let conn = db.conn();
    probe.line("database.open_in_memory", "ok");

    probe.required("duckdb.version", text(conn, "SELECT version()"));
    probe.required("duckdb.platform", text(conn, "PRAGMA platform"));
    probe.required(
        "duckdb.loaded_extensions",
        text(
            conn,
            "SELECT string_agg(extension_name || '@' || coalesce(nullif(extension_version, ''), '?') \
             || '/' || coalesce(nullif(install_mode, ''), '?'), ', ' ORDER BY extension_name) \
             FROM duckdb_extensions() WHERE loaded",
        ),
    );
    probe.required(
        "duckdb.settings",
        text(
            conn,
            "SELECT 'autoinstall=' || current_setting('autoinstall_known_extensions') || \
             ' autoload=' || current_setting('autoload_known_extensions')",
        ),
    );

    probe.required(
        "spatial.point",
        text(conn, "SELECT ST_AsText(ST_Point(1, 2))"),
    );
    probe.optional(
        "spatial.proj_version",
        text(conn, "SELECT DuckDB_PROJ_Version()"),
    );
    probe.optional(
        "spatial.proj_compiled_version",
        text(conn, "SELECT DuckDB_PROJ_Compiled_Version()"),
    );
    probe.required(
        "spatial.gdal_drivers",
        text(
            conn,
            "SELECT count(*)::VARCHAR || ' drivers; GeoJSON=' || \
             bool_or(short_name = 'GeoJSON')::VARCHAR || ' GPKG=' || \
             bool_or(short_name = 'GPKG')::VARCHAR || ' ESRI Shapefile=' || \
             bool_or(short_name = 'ESRI Shapefile')::VARCHAR FROM ST_Drivers()",
        ),
    );

    // PROJ. The first two are pure projections (same datum): any difference
    // between two builds is arithmetic. The others change datum, where the
    // operation PROJ picks depends on its database version and on the grids
    // that are present; the last three add other projection methods (Albers,
    // Lambert conformal conic, polar stereographic).
    probe.line("transform.source", format!("{LON} {LAT} (lon lat)"));
    let cases: [(&str, u32, u32); 8] = [
        ("wgs84_to_utm12n", 4326, 32612),
        ("wgs84_to_web_mercator", 4326, 3857),
        ("wgs84_to_nad83_utm12n", 4326, 26912),
        ("nad27_to_wgs84", 4267, 4326),
        ("wgs84_to_nad83_2011", 4326, 6318),
        ("wgs84_to_conus_albers", 4326, 5070),
        ("wgs84_to_montana_lcc", 4326, 32100),
        ("wgs84_to_polar_stereographic", 4326, 3413),
    ];
    for (name, from, to) in cases {
        probe.required(
            &format!("transform.{name}"),
            transform(conn, &format!("EPSG:{from}"), &format!("EPSG:{to}")),
        );
    }
    // The engine's own PROJ, for the same cases.
    for (name, from, to) in cases {
        probe.required(
            &format!("engine_transform.{name}"),
            engine_transform(from, to),
        );
    }

    // GEOS.
    probe.required(
        "geos.buffer_area",
        conn.query_row(
            "SELECT ST_Area(ST_Buffer(ST_Point(0, 0), 1.0, 8))",
            [],
            |row| row.get::<_, f64>(0),
        )
        .map(number)
        .map_err(|e| e.to_string()),
    );
    probe.required(
        "geos.union",
        text(
            conn,
            "SELECT ST_AsText(ST_Union(ST_GeomFromText('POLYGON((0 0,2 0,2 2,0 2,0 0))'), \
             ST_GeomFromText('POLYGON((1 1,3 1,3 3,1 3,1 1))')))",
        ),
    );

    // GDAL through the extension (ST_Read), then through the engine's own
    // import, which drives the same GDAL directly.
    let directory = match tempfile::tempdir() {
        Ok(directory) => directory,
        Err(error) => {
            println!("tempdir = FAILED: {error}");
            std::process::exit(1);
        }
    };
    let geojson = directory.path().join("points.geojson");
    let written = std::fs::write(
        &geojson,
        r#"{"type":"FeatureCollection","features":[
{"type":"Feature","properties":{"name":"Grand Teton","elevation":4199},"geometry":{"type":"Point","coordinates":[-110.8024,43.7412]}},
{"type":"Feature","properties":{"name":"Mount Moran","elevation":3842},"geometry":{"type":"Point","coordinates":[-110.7763,43.8352]}}]}"#,
    );
    if let Err(error) = written {
        println!("tempdir.write = FAILED: {error}");
        std::process::exit(1);
    }
    let literal = geojson.to_string_lossy().replace('\'', "''");
    probe.required(
        "st_read.geojson",
        text(
            conn,
            &format!(
                "SELECT count(*)::VARCHAR || ' rows: ' || string_agg(name || ' ' || \
                 elevation::VARCHAR || ' ' || ST_AsText(geom), '; ' ORDER BY name) \
                 FROM ST_Read('{literal}')"
            ),
        ),
    );
    probe.required(
        "st_read.layer_crs",
        text(
            conn,
            &format!(
                "SELECT layers[1].geometry_fields[1].crs.auth_name || ':' || \
                 layers[1].geometry_fields[1].crs.auth_code FROM ST_Read_Meta('{literal}')"
            ),
        ),
    );
    // What the reader makes of geometries that are absent or empty depends on
    // the GDAL the extension was built with: the Mac's extension file carries
    // its own, the iOS build reads through the engine's.
    let odd = directory.path().join("odd.geojson");
    let written = std::fs::write(
        &odd,
        r#"{"type":"FeatureCollection","features":[
{"type":"Feature","properties":{"n":1},"geometry":null},
{"type":"Feature","properties":{"n":2},"geometry":{"type":"Polygon","coordinates":[]}},
{"type":"Feature","properties":{"n":3},"geometry":{"type":"Point","coordinates":[1,1]}}]}"#,
    );
    if let Err(error) = written {
        println!("tempdir.write = FAILED: {error}");
        std::process::exit(1);
    }
    probe.required(
        "st_read.null_and_empty",
        text(
            conn,
            &format!(
                "SELECT string_agg(n::VARCHAR || ' ' || CASE WHEN geom IS NULL THEN 'NULL' \
                 WHEN ST_IsEmpty(geom) THEN 'EMPTY ' || ST_GeometryType(geom)::VARCHAR \
                 ELSE ST_AsText(geom) END, '; ' ORDER BY n) FROM ST_Read('{}')",
                odd.to_string_lossy().replace('\'', "''")
            ),
        ),
    );
    probe.required(
        "engine.import_vector",
        db.import_vector(&geojson, "points")
            .map(|summary| {
                format!(
                    "{} rows, {}, {}",
                    summary.rows,
                    summary.geometry_type.as_deref().unwrap_or("?"),
                    summary.resolved_source_crs.as_deref().unwrap_or("?")
                )
            })
            .map_err(|e| e.to_string()),
    );

    // The other linked extensions, with automatic loading off.
    probe.required(
        "json.to_json",
        text(conn, "SELECT to_json(struct_pack(n := 1))::VARCHAR"),
    );
    let parquet = directory
        .path()
        .join("points.parquet")
        .to_string_lossy()
        .replace('\'', "''");
    probe.required(
        "parquet.round_trip",
        conn.execute_batch(&format!(
            "LOAD parquet; COPY (SELECT name, ST_AsWKB(geom) AS geom FROM ST_Read('{literal}')) \
             TO '{parquet}' (FORMAT parquet);"
        ))
        .map_err(|e| e.to_string())
        .and_then(|()| {
            text(
                conn,
                &format!("SELECT count(*)::VARCHAR || ' rows' FROM read_parquet('{parquet}')"),
            )
        }),
    );

    // A file database, a second connection to it, and an error that DuckDB
    // raises as a C++ exception and the Rust side must receive as a message.
    let file = directory.path().join("probe.duckdb");
    match Database::open(&file) {
        Ok(persistent) => {
            probe.required(
                "database.open_file",
                text(persistent.conn(), "SELECT ST_AsText(ST_Point(3, 4))"),
            );
            probe.required(
                "database.try_clone",
                persistent
                    .try_clone()
                    .map_err(|e| e.to_string())
                    .and_then(|clone| text(clone.conn(), "SELECT ST_AsText(ST_Point(5, 6))")),
            );
        }
        Err(error) => {
            probe.failed = true;
            probe.line("database.open_file", format!("FAILED: {error}"));
        }
    }
    probe.required(
        "error.catalog",
        match text(conn, "SELECT * FROM no_such_table") {
            Ok(value) => Err(format!("expected an error, got {value}")),
            Err(message) => Ok(message.lines().next().unwrap_or_default().to_string()),
        },
    );
    probe.required(
        "error.unknown_crs",
        match transform(conn, "EPSG:4326", "EPSG:999999") {
            Ok(value) => Err(format!("expected an error, got {value}")),
            Err(message) => Ok(message.lines().next().unwrap_or_default().to_string()),
        },
    );

    if probe.failed {
        println!("probe = FAILED");
        std::process::exit(1);
    }
    println!("probe = ok");
}
