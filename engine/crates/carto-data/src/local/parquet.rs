//! Single-file GeoParquet. Probe the bundled DuckDB extension and metadata
//! before binding the SELECT. Ordinary Parquet remains an attribute table.
use super::*;
use crate::{quote_ident, quote_literal};
use serde_json::Value;

fn relation(path: &Path) -> Result<String> {
    let file = path
        .to_str()
        .ok_or_else(|| invalid("Invalid Parquet filename"))?;
    if file.contains(['*', '?', '[', ']', '{', '}']) {
        return Err(invalid(
            "Choose a single Parquet file without glob characters",
        ));
    }
    Ok(quote_literal(file))
}

pub(super) fn inspect(path: &Path) -> Result<Vec<(LocalLayer, Source)>> {
    let db = Database::open_local_candidate(None)?;
    let p = relation(path)?;
    let metadata:Vec<String>=db.run(|c|{
        let mut st=c.prepare(&format!("SELECT system.main.decode(value) FROM system.main.parquet_kv_metadata({p}) WHERE key='geo'"))?;
        st.query_map([],|r|r.get(0))?.collect()
    })?;
    let rows: u64 = db.run(|c| {
        c.query_row(
            &format!("SELECT num_rows FROM system.main.parquet_file_metadata({p})"),
            [],
            |r| r.get(0),
        )
    })?;
    let mut geometry = None;
    let mut crs = None;
    let mut warnings = vec![];
    let mut key = None;
    if let [raw] = metadata.as_slice() {
        if raw.len() > 1 << 20 {
            return Err(invalid("GeoParquet metadata exceeds 1 MiB"));
        }
        let geo: Value =
            serde_json::from_str(raw).map_err(|_| invalid("Malformed GeoParquet metadata"))?;
        let version = geo["version"]
            .as_str()
            .ok_or_else(|| invalid("Missing GeoParquet version"))?;
        if !matches!(version, "1.0.0" | "1.1.0") {
            return Err(invalid(format!("Unsupported GeoParquet version {version}")));
        }
        let name = geo["primary_column"]
            .as_str()
            .ok_or_else(|| invalid("Missing primary geometry column"))?;
        let cols = geo["columns"]
            .as_object()
            .ok_or_else(|| invalid("Missing GeoParquet columns"))?;
        if cols.len() != 1 {
            return Err(invalid("Choose a source with one geometry column"));
        }
        let desc = &geo["columns"][name];
        if desc["encoding"] != "WKB" {
            return Err(invalid("Only WKB GeoParquet is supported"));
        }
        geometry = Some(format!(
            "{name} · GeoParquet {version} WKB · {}",
            desc["geometry_types"]
        ));
        key = Some(name.to_string());
        if !desc["crs"].is_null() {
            let s = crate::vector::quiet_spatial_ref(&desc["crs"].to_string())
                .ok_or_else(|| invalid("Unsupported GeoParquet CRS"))?;
            crs = crate::vector::crs_from_srs(&s).map(|c| c.to_auth_string());
        }
        if crs.is_none() {
            warnings.push("Declare a CRS explicitly. This column has no CRS object.".into())
        }
    } else if metadata.is_empty() {
        warnings
            .push("Ordinary Parquet. Select coordinate fields or import attributes only.".into())
    } else {
        return Err(invalid("Ambiguous GeoParquet metadata"));
    }
    let columns: Vec<(String, String)> = db.run(|c| {
        let mut st = c.prepare(&format!(
            "DESCRIBE SELECT * FROM system.main.read_parquet({p}, hive_partitioning=false)"
        ))?;
        st.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?.collect()
    })?;
    let mut fields = vec![];
    let mut found = false;
    for (name, source_type) in columns {
        if Some(&name) == key.as_ref() {
            if !source_type.starts_with("GEOMETRY") {
                return Err(invalid("The bundled reader cannot decode this geometry"));
            }
            found = true;
            continue;
        }
        let suggested = match source_type.as_str() {
            "VARCHAR" | "UBIGINT" => Some(FieldPolicy::Text),
            "INTEGER" | "SMALLINT" | "TINYINT" | "BIGINT" | "UINTEGER" | "USMALLINT"
            | "UTINYINT" => Some(FieldPolicy::Integer),
            "FLOAT" | "DOUBLE" => Some(FieldPolicy::Real),
            "BOOLEAN" => Some(FieldPolicy::Boolean),
            _ => {
                warnings.push(format!("Omit unsupported {source_type} column {name}."));
                None
            }
        };
        fields.push(LocalField {
            name,
            source_type,
            suggested,
        });
    }
    if !found && key.is_some() {
        return Err(invalid("GeoParquet column missing from schema"));
    }
    let units = crs
        .as_ref()
        .and_then(|s| crate::vector::quiet_spatial_ref(s))
        .and_then(|s| {
            if s.is_geographic() {
                s.angular_units_name()
            } else {
                s.linear_units_name()
            }
        });
    let layer = LocalLayer {
        index: 0,
        name: path
            .file_stem()
            .unwrap_or_default()
            .to_string_lossy()
            .into_owned(),
        driver: "DuckDB Parquet".into(),
        geometry,
        fields,
        rows,
        units,
        crs,
        bands: vec![],
        warnings,
        blocked: None,
    };
    Ok(vec![(layer, Source::Parquet(path.to_path_buf(), key))])
}

pub(super) fn load(
    db: &Database,
    table: &str,
    path: &Path,
    geom: Option<&str>,
    choice: &LocalChoice,
) -> Result<()> {
    let columns = choice
        .fields
        .iter()
        .map(|f| quote_ident(&f.name))
        .collect::<Vec<_>>();
    let from = format!(
        "system.main.read_parquet({}, hive_partitioning=false)",
        relation(path)?
    );
    let geometry = geom
        .map(quote_ident)
        .unwrap_or_else(|| "NULL::GEOMETRY".into());
    db.local_project(table, choice, &columns, &from, &geometry)
}
