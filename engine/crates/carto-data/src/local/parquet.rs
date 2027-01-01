//! One physical file. Inspect the footer before constructing a projection.
//! Each declared geometry is an explicit choice, never an implicit cast.
use super::*;
use crate::{quote_ident, quote_literal};
use serde_json::Value;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ParquetRead {
    pub stable_key: String,
    pub filter_field: Option<String>,
    pub filter_equals: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ParquetReview {
    pub selection: LocalSelection,
    pub column: Option<String>,
    pub key: String,
    pub rows: i64,
    pub retained: i64,
    pub added: i64,
    pub removed: i64,
    pub warnings: Vec<String>,
}

#[derive(Debug)]
pub(super) struct ParquetColumn {
    path: PathBuf,
    name: Option<String>,
    metadata: Value,
}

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

fn dimensions(desc: &Value) -> Result<String> {
    let Some(bbox) = desc.get("bbox") else {
        return Ok("no declared bounds".into());
    };
    let bounds = bbox
        .as_array()
        .filter(|b| matches!(b.len(), 4 | 6))
        .ok_or_else(|| invalid("Expected four or six bounding coordinates"))?;
    if bounds
        .iter()
        .any(|v| v.as_f64().is_none_or(|n| !n.is_finite()))
    {
        return Err(invalid("Non-numeric GeoParquet bounds"));
    }
    Ok(format!("declared extent {bbox}"))
}

fn suggested(ty: &str) -> Option<FieldPolicy> {
    match ty {
        "VARCHAR" | "UBIGINT" => Some(FieldPolicy::Text),
        "INTEGER" | "SMALLINT" | "TINYINT" | "BIGINT" | "UINTEGER" | "USMALLINT" | "UTINYINT" => {
            Some(FieldPolicy::Integer)
        }
        "FLOAT" | "DOUBLE" => Some(FieldPolicy::Real),
        "BOOLEAN" => Some(FieldPolicy::Boolean),
        _ => None,
    }
}

pub(super) fn inspect(path: &Path) -> Result<Vec<(LocalLayer, Source)>> {
    let db = Database::open_local_candidate(None)?;
    let p = relation(path)?;
    let rows: u64 = db.run(|c| {
        c.query_row(
            &format!("SELECT num_rows FROM system.main.parquet_file_metadata({p})"),
            [],
            |r| r.get(0),
        )
    })?;
    let bytes:i64=db.run(|c|c.query_row(&format!("SELECT coalesce(sum(total_uncompressed_size),0)::BIGINT FROM system.main.parquet_metadata({p})"),[],|r|r.get(0)))?;
    if rows > 5_000_000 || !(0..=536870912).contains(&bytes) {
        return Err(invalid(
            "Parquet exceeds five million rows or 512 MiB of uncompressed column chunks",
        ));
    }
    let metadata:Vec<String>=db.run(|c|{
        let mut st=c.prepare(&format!("SELECT CASE WHEN octet_length(value)>1048576 THEN error('GeoParquet metadata exceeds 1 MiB') ELSE system.main.decode(value) END FROM system.main.parquet_kv_metadata({p}) WHERE key='geo' LIMIT 2"))?;
        st.query_map([],|r|r.get(0))?.collect()
    })?;
    let mut common = vec![format!(
        "Single file. {rows} rows before filtering, {bytes} bytes of uncompressed column chunks. Additional index and output space is needed. No sibling files are included."
    )];
    let mut choices = vec![];
    let mut declared = std::collections::BTreeSet::new();
    let stem = path.file_stem().unwrap_or_default().to_string_lossy();
    match metadata.as_slice() {
        [] => {
            common.push("Ordinary Parquet. Select coordinates or import attributes only. Binary values are not inferred as geometry.".into());
            choices.push((None, None, None, Value::Null, vec![]))
        }
        [raw] => {
            let geo: Value =
                serde_json::from_str(raw).map_err(|_| invalid("Malformed GeoParquet metadata"))?;
            let version = geo["version"]
                .as_str()
                .ok_or_else(|| invalid("Missing GeoParquet version"))?;
            if !matches!(version, "1.0.0" | "1.1.0") {
                return Err(invalid(format!("Unsupported GeoParquet version {version}")));
            }
            let primary = geo["primary_column"]
                .as_str()
                .ok_or_else(|| invalid("Missing primary geometry column"))?;
            let cols = geo["columns"]
                .as_object()
                .ok_or_else(|| invalid("Missing GeoParquet columns"))?;
            if !cols.contains_key(primary) || cols.len() > 8 {
                return Err(invalid(
                    "Choose a file with one to eight geometry columns including the primary",
                ));
            }
            for (name, desc) in cols {
                if !declared.insert(name.to_ascii_lowercase()) || name.is_empty() {
                    return Err(invalid("Ambiguous geometry columns"));
                }
                if desc["encoding"] != "WKB" {
                    return Err(invalid(format!("{name} requires a declared WKB encoding")));
                }
                if desc.get("edges").is_some_and(|e| e != "planar") || desc.get("epoch").is_some() {
                    return Err(invalid(
                        "Spherical edges and dynamic coordinate epochs are unsupported",
                    ));
                }
                let mut warnings = vec![dimensions(desc)?];
                let crs = match desc.get("crs") {
                    None | Some(Value::Null) => {
                        warnings.push(
                            "Supply an explicit CRS for this column. No default CRS is applied."
                                .into(),
                        );
                        None
                    }
                    Some(v) if v.is_object() => {
                        let sr = crate::vector::quiet_spatial_ref(&v.to_string())
                            .ok_or_else(|| invalid("Unsupported GeoParquet CRS object"))?;
                        let s = crate::vector::crs_from_srs(&sr)
                            .ok_or_else(|| invalid("Unrecognized GeoParquet CRS"))?
                            .to_auth_string();
                        crate::validate_crs(&s)?;
                        Some(s)
                    }
                    _ => {
                        return Err(invalid(
                            "GeoParquet requires PROJJSON or an explicit missing CRS choice",
                        ));
                    }
                };
                let role = if name == primary {
                    "primary"
                } else {
                    "secondary"
                };
                let geometry = format!(
                    "{name} · {role} · GeoParquet {version} WKB · {}",
                    desc["geometry_types"]
                );
                choices.push((
                    Some(name.clone()),
                    Some(geometry),
                    crs,
                    serde_json::json!({"version":version,"primary":primary,"descriptor":desc}),
                    warnings,
                ))
            }
            if choices.len() > 1 {
                common.push("Select each geometry explicitly. Each chosen geometry creates a separate layer with its selected attributes.".into())
            }
        }
        _ => return Err(invalid("Ambiguous GeoParquet metadata")),
    }
    // Keep WKB as bytes until the requested column reaches the geometry
    // decoder. DuckDB's implicit conversion may assume CRS84 for absent CRS.
    db.execute_batch("SET SESSION enable_geoparquet_conversion=false")?;
    let columns: Vec<(String, String)> = db.run(|c| {
        let mut st = c.prepare(&format!(
            "DESCRIBE SELECT * FROM system.main.read_parquet({p}, hive_partitioning=false)"
        ))?;
        st.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?.collect()
    })?;
    let mut fields = vec![];
    let mut found = 0;
    for (name, source_type) in columns {
        if declared.contains(&name.to_ascii_lowercase()) {
            if source_type != "BLOB" || !choices.iter().any(|c| c.0.as_ref() == Some(&name)) {
                return Err(invalid(
                    "Declared geometry must name an exact WKB binary column",
                ));
            }
            found += 1;
            continue;
        }
        let suggested = suggested(&source_type);
        if suggested.is_none() {
            common.push(format!(
                "Omit unsupported {source_type} field {name}. Nested fields are not flattened."
            ))
        }
        fields.push(LocalField {
            name,
            source_type,
            suggested,
        });
    }
    if found != declared.len() {
        return Err(invalid("GeoParquet column missing from schema"));
    }
    let multiple = choices.len() > 1;
    let mut output = vec![];
    for (column, geometry, crs, metadata, mut warnings) in choices {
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
        warnings.extend(common.iter().cloned());
        let name = if multiple {
            format!("{stem} / {}", column.as_deref().unwrap_or_default())
        } else {
            stem.to_string()
        };
        let layer = LocalLayer {
            index: 0,
            name,
            driver: "DuckDB Parquet".into(),
            geometry,
            fields: fields.clone(),
            rows,
            units,
            crs,
            bands: vec![],
            warnings,
            blocked: None,
        };
        output.push((
            layer,
            Source::Parquet(Box::new(ParquetColumn {
                path: path.to_owned(),
                name: column,
                metadata,
            })),
        ))
    }
    Ok(output)
}

impl LocalFile {
    pub fn parquet_source(&self, index: u32) -> Option<(Option<&str>, &Value)> {
        match self.sources.get(index as usize)? {
            Source::Parquet(column) => Some((column.name.as_deref(), &column.metadata)),
            _ => None,
        }
    }
}

fn scalar<'a>(layer: &'a LocalLayer, name: &str) -> Result<&'a LocalField> {
    layer
        .fields
        .iter()
        .find(|f| f.name == name && f.suggested.is_some())
        .ok_or_else(|| invalid("Choose a supported scalar Parquet field"))
}

impl ParquetColumn {
    pub(super) fn load(
        &self,
        db: &Database,
        table: &str,
        layer: &LocalLayer,
        choice: &LocalChoice,
        stop: &AtomicBool,
    ) -> Result<u64> {
        let mut filter = String::new();
        if let Some(opts) = &choice.parquet {
            let field = scalar(layer, &opts.stable_key)?;
            if !matches!(
                field.suggested,
                Some(FieldPolicy::Text | FieldPolicy::Integer)
            ) || !choice.fields.iter().any(|c| {
                c.name == field.name
                    && (c.policy == FieldPolicy::Text || Some(c.policy) == field.suggested)
            }) {
                return Err(invalid(
                    "Include a stable text or integer key without lossy conversion",
                ));
            }
            match (&opts.filter_field, &opts.filter_equals) {
                (None, None) => (),
                (Some(name), Some(value)) if value.len() <= 4096 && !value.contains('\0') => {
                    scalar(layer, name)?;
                    filter = format!(
                        " WHERE CAST({} AS VARCHAR)={}",
                        quote_ident(name),
                        quote_literal(value)
                    );
                }
                _ => {
                    return Err(invalid(
                        "Supply both filter field and exact text value (up to 4096 bytes)",
                    ));
                }
            }
        }
        let cols = choice
            .fields
            .iter()
            .map(|f| quote_ident(&f.name))
            .collect::<Vec<_>>();
        let from = format!(
            "system.main.read_parquet({}, hive_partitioning=false){filter}",
            relation(&self.path)?
        );
        let geometry = self.name.as_ref().map_or_else(
            || "NULL::GEOMETRY".into(),
            |name| format!("system.main.ST_GeomFromWKB({})", quote_ident(name)),
        );
        let expected = if filter.is_empty() {
            layer.rows
        } else {
            db.run(|c| c.query_row(&format!("SELECT count(*) FROM {from}"), [], |r| r.get(0)))?
        };
        check(stop)?;
        db.load_import_extension("parquet")?;
        db.execute_batch("SET SESSION enable_geoparquet_conversion=false;")?;
        let status = db.local_project(table, choice, &cols, &from, &geometry);
        let reset = db.execute_batch("RESET SESSION enable_geoparquet_conversion;");
        status?;
        reset?;
        if let Some(options) = &choice.parquet {
            db.check_parquet_key(table, &options.stable_key)?
        }
        Ok(expected)
    }
}

impl Database {
    fn check_parquet_key(&self, table: &str, key: &str) -> Result<()> {
        let key = quote_ident(key);
        let valid: bool = self.run(|c| {
            c.query_row(
                &format!(
                    "SELECT count(*)=count(DISTINCT {key}) FROM {}",
                    quote_ident(table)
                ),
                [],
                |r| r.get(0),
            )
        })?;
        if !valid {
            return Err(invalid("A stable Parquet key must be unique and non-null"));
        }
        Ok(())
    }
    pub fn compare_parquet_keys(&self, original: &str, revision: &str, key: &str) -> Result<i64> {
        self.check_parquet_key(original, key)?;
        let k = quote_ident(key);
        self.run(|c| {
            c.query_row(
                &format!(
                    "SELECT count(*) FROM {} a JOIN {} b ON a.{k}=b.{k}",
                    quote_ident(original),
                    quote_ident(revision)
                ),
                [],
                |r| r.get(0),
            )
        })
    }
}
