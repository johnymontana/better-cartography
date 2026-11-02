//! Reject raw Parquet field types which GDAL would expose after a precision
//! conversion. Read footer schemas only, from the admitted local snapshot.
use super::problem;
use crate::DataError;
use std::{
    fs::File,
    io::{Read, Seek, SeekFrom},
    path::Path,
};

pub(super) fn qualify(path: &Path) -> Result<(), DataError> {
    let mut file = File::open(path).map_err(problem)?;
    file.seek(SeekFrom::End(-8)).map_err(problem)?;
    let mut tail = [0; 8];
    file.read_exact(&mut tail).map_err(problem)?;
    let length = u32::from_le_bytes(tail[..4].try_into().expect("four footer-length bytes"));
    if &tail[4..] != b"PAR1"
        || length > 16 << 20
        || u64::from(length) + 12 > file.metadata().map_err(problem)?.len()
    {
        return Err(problem(
            "Parquet needs a valid, unencrypted footer of at most 16 MiB",
        ));
    }
    let c = duckdb::Connection::open_in_memory_with_flags(crate::runtime::offline_config()?)?;
    c.execute_batch("LOAD parquet")?;
    let name = path
        .to_str()
        .ok_or_else(|| problem("Local Parquet path requires UTF-8"))?;
    let mut fields = c.prepare("SELECT name, type, converted_type, logical_type, precision FROM parquet_schema(?) LIMIT 4097")?;
    let mut rows = fields.query([name])?;
    let mut count = 0;
    while let Some(row) = rows.next()? {
        count += 1;
        if count > 4096 {
            return Err(problem(
                "Parquet footer exceeds the 4096-field schema budget",
            ));
        }
        let field: String = row.get(0)?;
        let physical: Option<String> = row.get(1)?;
        let converted: Option<String> = row.get(2)?;
        let logical: Option<String> = row.get(3)?;
        let precision: Option<i64> = row.get(4)?;
        let logical = logical.unwrap_or_default().to_lowercase();
        let unsupported = precision.is_some_and(|n| n > 0)
            || physical.as_deref() == Some("INT96")
            || matches!(converted.as_deref(), Some("DECIMAL" | "UINT_64"))
            || logical.contains("decimal")
            || logical.contains("nanos")
            || (logical.contains("bitwidth=64") && logical.contains("issigned=0"));
        if unsupported {
            return Err(problem(format!(
                "Parquet field {field:?} uses {}, {} {logical}; its original precision is not qualified. Export it as a lossless text or supported numeric column first.",
                physical.as_deref().unwrap_or("group"),
                converted.as_deref().unwrap_or("")
            )));
        }
    }
    let mut metadata =
        c.prepare("SELECT decode(value) FROM parquet_kv_metadata(?) WHERE key='geo' LIMIT 2")?;
    let mut rows = metadata.query([name])?;
    if let Some(row) = rows.next()? {
        let json: String = row.get(0)?;
        if json.len() > 1 << 20 || rows.next()?.is_some() {
            return Err(problem("Invalid or oversized GeoParquet spatial metadata"));
        }
        let geo: serde_json::Value = serde_json::from_str(&json).map_err(problem)?;
        if let Some(columns) = geo.get("columns").and_then(|v| v.as_object()) {
            for (name, column) in columns {
                if column
                    .get("edges")
                    .and_then(|v| v.as_str())
                    .is_some_and(|e| e != "planar")
                {
                    return Err(problem(format!(
                        "GeoParquet column {name:?} has non-planar edges. Geographic edge semantics cannot be preserved by this adapter."
                    )));
                }
            }
        }
    }
    Ok(())
}
