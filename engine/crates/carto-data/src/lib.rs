//! Data layer: the per-project DuckDB database (with the spatial extension),
//! the style-to-SQL compiler and GDAL access for rasters and for vector
//! metadata.

pub mod census;
mod class_spool;
mod contour_spool;
pub mod crs_catalog;
pub mod db;
pub mod delivery;
pub mod derived_vector;
mod domain;
mod feature_keys;
pub mod generalization;
// GML pages of a WFS GetFeature, read through DuckDB spatial's GDAL (#349).
pub mod gml;
// Bounded, cancellable HTTP GET for data acquisition (#336).
pub mod http;
pub mod hydrosheds;
pub mod join;
pub mod local;
// OGC service CRS identifiers, axis order and units (#348).
pub mod ogc_crs;
pub use join::JoinSummary;
pub use ogc_crs::{METRES_PER_DEGREE, OgcAxisOrder, OgcCrs, ogc_crs};
// PNG/JPEG map images decoded through /vsimem (#348).
mod import_diagnostics;
mod interrupt_guard;
pub mod map_image;
pub mod natural_earth;
pub mod osm;
pub mod s1m;
// PNG, JPEG and TIFF images placed on pages, through /vsimem (#874).
pub mod placed_image;
pub use import_diagnostics::{ImportDiagnostics, ImportWarning, ImportedGeometryFacts};
pub mod pmtiles;
// The isolated httpfs connection catalog providers read through (#340).
pub mod naip;
pub mod numeric_window;
pub mod provider_connection;
pub mod raster;
pub mod raster_crop;
mod raster_pmtiles;
pub mod raster_preparation;
pub mod runtime;
mod sql_functions;
mod strict_feature_bounds;
pub mod style_query;
pub mod table;
pub mod terrain;
pub mod tiles;
// Read-only, snapshot-scoped attribute reads of a tile cache (#273).
pub mod measurement;
pub mod thematic;
pub mod tile_table;
pub mod vector;
pub mod window;
pub mod xyz;

pub use crs_catalog::{CrsEntry, CrsKind};
pub use db::{
    BoundedQueryResult, CancellableDatabaseRead, DATABASE_QUERY_LIMITS, QueryResultLimits,
    QueryTruncation,
};
pub use db::{
    ColumnInfo, Database, DatabaseReadCapture, DatabaseReadSnapshot, GEN_GEOM, ImportSummary,
    QueryJsonError, STORAGE_VERSION, TableInfo, check_type_name, geographic_degrees_per_unit,
    is_geographic,
};
pub use raster::{
    GeoTiffLayout, GeoTiffWriter, RasterInfo, RasterReader, RasterWindow, TiffCompression,
    crs_esri_wkt, crs_wkt, gdal_path, raster_info, write_float32_geotiff, write_png_georeference,
};
pub use style_query::{
    ClipRepair, CompiledQuery, Property, RenderParams, Slot, SlotValue, StyledRow, TableSource,
};
pub use table::{
    CellValue, FeatureProbe, MAX_PAGE_ROWS, SortSpec, TablePage, TableQuery, TableRow,
};
pub use vector::{
    VectorInfo, VectorLayerInfo, validate_crs, vector_crs, vector_info, vector_info_calls,
    vector_layer_count,
};
pub use window::{layer_window, transform_points};

#[derive(Debug, thiserror::Error)]
pub enum DataError {
    #[error("database error: {0}")]
    Db(#[from] duckdb::Error),
    #[error("GDAL error: {0}")]
    Gdal(#[from] gdal::errors::GdalError),
    #[error("“{definition}” is not a usable map projection: {reason}")]
    InvalidCrs { definition: String, reason: String },
    /// A raster GDAL could not open or read, with GDAL's message.
    #[error("could not read {path}: {message}")]
    Raster { path: String, message: String },
    #[error("{0}")]
    Other(String),
}

impl DataError {
    /// [`DataError::InvalidCrs`], with long definitions (WKT) shortened so
    /// the message fits an alert.
    pub(crate) fn invalid_crs(definition: &str, reason: &str) -> Self {
        const MAX: usize = 60;
        let definition = if definition.chars().count() > MAX {
            format!("{}…", definition.chars().take(MAX - 1).collect::<String>())
        } else {
            definition.to_string()
        };
        DataError::InvalidCrs {
            definition,
            reason: reason.to_string(),
        }
    }
}

/// `s` as a DuckDB identifier, quoted: any name is safe in SQL this way.
pub fn quote_ident(s: &str) -> String {
    format!("\"{}\"", s.replace('"', "\"\""))
}

/// Quote a SQL string literal as data in a trusted engine-generated query.
pub fn quote_literal(s: &str) -> String {
    format!("'{}'", s.replace('\'', "''"))
}

/// Refuse engine-owned names for user-created columns and tables. Internal
/// geometry columns, query aliases and undo tables use this namespace.
/// Call before executing any statement that would create the user object.
pub fn check_user_identifier(name: &str) -> Result<(), DataError> {
    const RESERVED_PREFIX: &str = "__carto_";
    if name
        .get(..RESERVED_PREFIX.len())
        .is_some_and(|prefix| prefix.eq_ignore_ascii_case(RESERVED_PREFIX))
    {
        return Err(DataError::Other(format!(
            "“{name}” uses the reserved prefix “{RESERVED_PREFIX}”"
        )));
    }
    Ok(())
}

/// Turn an arbitrary name (file stem, layer name) into a safe table name.
pub fn sanitize_table_name(name: &str) -> String {
    let mut out = String::with_capacity(name.len());
    for ch in name.chars() {
        if ch.is_ascii_alphanumeric() {
            out.push(ch.to_ascii_lowercase());
        } else if !out.ends_with('_') {
            out.push('_');
        }
    }
    let out = out.trim_matches('_').to_string();
    if out.is_empty() {
        "layer".to_string()
    } else if out.chars().next().is_some_and(|c| c.is_ascii_digit()) {
        format!("t_{out}")
    } else {
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn table_names() {
        assert_eq!(
            sanitize_table_name("ne_110m_admin_0_countries"),
            "ne_110m_admin_0_countries"
        );
        assert_eq!(
            sanitize_table_name("My Layer (2024).geojson"),
            "my_layer_2024_geojson"
        );
        assert_eq!(sanitize_table_name("2024 rivers"), "t_2024_rivers");
        assert_eq!(sanitize_table_name("***"), "layer");
    }

    #[test]
    fn engine_identifier_namespace_is_reserved_case_insensitively() {
        for name in ["__carto_geom", "__CARTO_undo_1", "__CaRtO_", "__carto_é"] {
            let err = check_user_identifier(name).unwrap_err().to_string();
            assert!(err.contains("reserved prefix “__carto_”"), "{err}");
            check_user_identifier(&sanitize_table_name(name)).unwrap();
        }
        for name in ["name", "carto_geom", "__cartography", "ééééé", ""] {
            check_user_identifier(name).unwrap();
        }
    }

    #[test]
    fn quoting() {
        assert_eq!(quote_ident(r#"we"ird"#), r#""we""ird""#);
        assert_eq!(quote_literal("it's"), "'it''s'");
    }
}
