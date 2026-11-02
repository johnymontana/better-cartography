//! Restrict GeoPackage intake to its vector/attribute profile before enumerating records.
use super::problem;
use crate::DataError;
use gdal::{
    Dataset,
    vector::{LayerAccess, sql::Dialect},
};

fn first_text(dataset: &Dataset, sql: &str) -> Result<Option<String>, DataError> {
    let mut result = dataset
        .execute_sql(sql, None, Dialect::DEFAULT)?
        .ok_or_else(|| problem("GeoPackage metadata query returned no schema"))?;
    result
        .features()
        .next()
        .map(|row| row.field_as_string(0))
        .transpose()
        .map(Option::flatten)
        .map_err(Into::into)
}

pub(super) fn qualify(dataset: &Dataset) -> Result<(), DataError> {
    if first_text(
        dataset,
        "SELECT name FROM sqlite_master WHERE type='table' AND name='gpkg_extensions' LIMIT 1",
    )?
    .is_some()
        && let Some(extension) = first_text(
            dataset,
            "SELECT COALESCE(extension_name,'(missing)') AS name FROM gpkg_extensions WHERE extension_name IS NULL OR extension_name NOT IN ('gpkg_rtree_index','gpkg_crs_wkt','gpkg_crs_wkt_1_1','gpkg_metadata','gpkg_schema') LIMIT 1",
        )?
    {
        return Err(problem(format!(
            "GeoPackage extension {extension:?} is outside the qualified vector/attribute profile"
        )));
    }
    if let Some(name) = first_text(
        dataset,
        "SELECT c.table_name FROM gpkg_contents c LEFT JOIN sqlite_master s ON s.name=c.table_name WHERE c.data_type NOT IN ('features','attributes') OR s.type IS NULL OR s.type!='table' OR upper(ltrim(s.sql)) LIKE 'CREATE VIRTUAL TABLE%' LIMIT 1",
    )? {
        return Err(problem(format!(
            "GeoPackage entry {name:?} is not a regular vector or attribute table"
        )));
    }
    Ok(())
}

/// GeoPackage reserves -1 and 0 for undefined Cartesian and geographic SRS.
/// A GDAL release may still return a non-null placeholder OSR handle for these.
pub(super) fn unknown_srs_tables(
    dataset: &Dataset,
) -> Result<std::collections::BTreeSet<String>, DataError> {
    let mut names = std::collections::BTreeSet::new();
    if first_text(dataset,"SELECT name FROM sqlite_master WHERE type='table' AND name='gpkg_geometry_columns' LIMIT 1")?.is_none() {
        return Ok(names)
    }
    let mut result = dataset
        .execute_sql(
            "SELECT table_name FROM gpkg_geometry_columns WHERE srs_id IN (-1,0) LIMIT 513",
            None,
            Dialect::DEFAULT,
        )?
        .ok_or_else(|| problem("Missing GeoPackage geometry metadata"))?;
    for row in result.features() {
        if let Some(name) = row.field_as_string(0)? {
            names.insert(name);
        }
    }
    if names.len() > 512 {
        return Err(problem("GeoPackage exceeds its sublayer budget"));
    }
    Ok(names)
}
