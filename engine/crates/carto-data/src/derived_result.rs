//! Private source, output and lineage tables for the first finite spatial
//! result operation. No source identifier is evaluated until it is verified
//! to be a physical table in this document's original catalog.
pub mod geographic;

use crate::{DataError, Database, interrupt_guard::InterruptGuard, quote_ident};
use carto_core::derived::{
    DerivedField, DerivedOperation, DerivedSelection, ResultId, result_table,
};
use carto_terrain::TerrainReadControl;
use sha2::{Digest, Sha256};
use std::collections::BTreeSet;

const MAX_ROWS: u64 = 500_000;
const MAX_SOURCE_BYTES: u64 = 256 << 20;
const MAX_ROW_BYTES: u64 = 4 << 20;
const MAX_COLUMNS: usize = 128;
fn invalid(reason: impl ToString) -> DataError {
    DataError::Other(reason.to_string())
}
fn check(c: &TerrainReadControl) -> Result<(), DataError> {
    c.check_cancelled().map_err(invalid)
}
fn integral(t: &str) -> bool {
    matches!(
        t,
        "TINYINT"
            | "SMALLINT"
            | "INTEGER"
            | "BIGINT"
            | "HUGEINT"
            | "UTINYINT"
            | "USMALLINT"
            | "UINTEGER"
            | "UBIGINT"
            | "UHUGEINT"
    )
}
/// Candidate types for source identity. Uniqueness and nullability are verified on the rows.
pub fn is_extract_key(name: &str, data_type: &str) -> bool {
    !name.eq_ignore_ascii_case("rowid")
        && (integral(data_type) || matches!(data_type, "VARCHAR" | "UUID"))
}
fn scalar(t: &str) -> bool {
    integral(t)
        || matches!(
            t,
            "VARCHAR"
                | "UUID"
                | "BOOLEAN"
                | "FLOAT"
                | "DOUBLE"
                | "DATE"
                | "TIME"
                | "TIMESTAMP"
                | "TIMESTAMP_S"
                | "TIMESTAMP_MS"
                | "TIMESTAMP_NS"
        )
        || t.starts_with("DECIMAL(")
}

#[derive(
    Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize, schemars::JsonSchema,
)]
pub struct ExtractEstimate {
    pub input_rows: u64,
    pub source_bytes: u64,
    pub fields: Vec<DerivedField>,
}
struct SourceFacts {
    qualified: String,
    estimate: ExtractEstimate,
}
fn physical_columns(
    db: &Database,
    qualified: &str,
) -> Result<Vec<(String, String, Option<String>)>, DataError> {
    let mut columns = db.conn().prepare(
        "SELECT name,type,dflt_value FROM system.main.pragma_table_info(?) ORDER BY cid LIMIT 129",
    )?;
    let fields = columns
        .query_map([qualified], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, Option<String>>(2)?,
            ))
        })?
        .collect::<Result<Vec<_>, _>>()?;
    if fields.is_empty()
        || fields.len() > MAX_COLUMNS
        || fields.iter().any(|(_, _, expr)| expr.is_some())
    {
        return Err(invalid(
            "Extraction requires at most 128 physical fields without generated or default expressions",
        ));
    }
    Ok(fields)
}

/// Read names and declared types from the catalog only. In particular, never
/// execute a user-supplied table or view to populate a native picker.
pub fn extract_key_columns(
    db: Database,
    table: &str,
    geometry: &str,
    control: &TerrainReadControl,
) -> Result<Vec<String>, DataError> {
    check(control)?;
    db.conn().execute_batch("BEGIN TRANSACTION")?;
    let _guard = InterruptGuard::new(
        db.conn(),
        control.cancellation_token().clone(),
        "extract-key-columns",
    )
    .map_err(invalid)?;
    let qualified = db
        .constraint_base_table(table, geometry)?
        .ok_or_else(|| invalid("Select a physical vector table in this project"))?;
    let fields = physical_columns(&db, &qualified)?;
    check(control)?;
    Ok(fields
        .into_iter()
        .filter(|(name, t, _)| name != geometry && is_extract_key(name, t))
        .map(|(name, _, _)| name)
        .collect())
}
fn inspect(
    db: &Database,
    table: &str,
    geometry: &str,
    key: &str,
) -> Result<SourceFacts, DataError> {
    let qualified = db
        .constraint_base_table(table, geometry)?
        .ok_or_else(|| invalid("Select a physical vector table in this project"))?;
    let fields = physical_columns(db, &qualified)?;
    let mut size = Vec::new();
    let mut out = Vec::new();
    for (name, data_type, _) in fields {
        let column = quote_ident(&name);
        if name.eq_ignore_ascii_case("rowid") {
            if (carto_core::derived::is_result_table(table)
                || carto_core::geographic_fork::is_features_table(table))
                && name == "rowid"
                && data_type == "BIGINT"
            {
                continue;
            }
            return Err(invalid(
                "Rename the explicit rowid attribute before extraction; it is reserved for the result's stable feature ID",
            ));
        }
        if name == geometry && (data_type == "GEOMETRY" || data_type.starts_with("GEOMETRY(")) {
            // Check complexity before encoding WKB. A nested collection can
            // have container overhead as well as coordinate bytes.
            size.push(format!("CASE WHEN system.main.ST_NPoints({column}) > 100000 THEN {} ELSE COALESCE(system.main.octet_length(system.main.ST_AsWKB({column})),0) END", MAX_ROW_BYTES+1));
        } else if scalar(&data_type) && name != geometry {
            size.push(if data_type == "VARCHAR" {
                format!("COALESCE(system.main.strlen({column}),0) + 8")
            } else {
                "64".to_owned()
            });
        } else {
            return Err(invalid(format!(
                "Field {name} of type {data_type} cannot be preserved by Extract features"
            )));
        }
        out.push(DerivedField { name, data_type });
    }
    if !out
        .iter()
        .any(|f| f.name == key && is_extract_key(&f.name, &f.data_type))
    {
        return Err(invalid(
            "Choose a unique text, integer, or UUID attribute as the source key",
        ));
    }
    let rows: u64 = db.conn().query_row(
        &format!(
            "SELECT count(*) FROM (SELECT 1 FROM {qualified} LIMIT {})",
            MAX_ROWS + 1
        ),
        [],
        |r| r.get(0),
    )?;
    if rows > MAX_ROWS {
        return Err(invalid(
            "Source exceeds the 500,000-feature limit; choose a smaller source",
        ));
    }
    let (total,widest):(u64,u64)=db.conn().query_row(&format!("SELECT COALESCE(sum(n),0)::UBIGINT,COALESCE(max(n),0)::UBIGINT FROM (SELECT ({})::UBIGINT AS n FROM {qualified})",size.join(" + ")),[],|r|Ok((r.get(0)?,r.get(1)?)))?;
    if widest > MAX_ROW_BYTES || total > MAX_SOURCE_BYTES {
        return Err(invalid(
            "Extraction supports up to 4 MiB per feature and 256 MiB of source data",
        ));
    }
    let k = quote_ident(key);
    let (unique,invalid_keys):(u64,u64)=db.conn().query_row(&format!(
        "SELECT count(DISTINCT {k}),count(*) FILTER(WHERE {k} IS NULL OR system.main.trim({k}::VARCHAR) = '' OR system.main.strlen({k}::VARCHAR)>512 OR system.main.regexp_matches({k}::VARCHAR,'[[:cntrl:]]')) FROM {qualified}"),[],|r|Ok((r.get(0)?,r.get(1)?)))?;
    if unique != rows || invalid_keys != 0 {
        return Err(invalid(
            "Every source key must be distinct, nonblank, control-free and at most 512 bytes",
        ));
    }
    Ok(SourceFacts {
        qualified,
        estimate: ExtractEstimate {
            input_rows: rows,
            source_bytes: total,
            fields: out,
        },
    })
}

#[derive(
    Debug, Clone, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize, schemars::JsonSchema,
)]
pub struct ExtractDelta {
    pub added: u64,
    pub removed: u64,
    pub changed: u64,
    pub unchanged: u64,
    /// Count all affected keys; retain only a bounded, sorted sample for UI.
    pub examples: Vec<String>,
    pub affected_label_ids: Vec<i64>,
    pub affected_override_keys: Vec<String>,
}

pub struct ExtractSpec<'a> {
    pub table: &'a str,
    pub geometry: &'a str,
    pub crs: &'a str,
    pub operation: &'a DerivedOperation,
    pub run_id: ResultId,
    pub previous_edges: Option<&'a str>,
    pub label_ids: &'a BTreeSet<i64>,
    pub override_keys: &'a BTreeSet<String>,
    /// The current override system keys by rowid or by an explicit attribute.
    pub override_column: Option<&'a str>,
}

pub struct PreparedExtract {
    pub geometry_report: Option<crate::geometry_validation::GeometryReport>,
    db: Database,
    pub run_id: ResultId,
    pub estimate: ExtractEstimate,
    pub input_hash: String,
    pub output_hash: String,
    pub output_rows: u64,
    pub missing_selected: u64,
    pub delta: ExtractDelta,
    committed: bool,
    retained: bool,
}

impl PreparedExtract {
    pub fn commit(&mut self) -> Result<(), DataError> {
        if self.committed {
            return Err(invalid("The staged result has already been committed"));
        }
        self.db.conn().execute_batch("COMMIT")?;
        self.committed = true;
        Ok(())
    }
    pub fn retain(&mut self) {
        debug_assert!(self.committed);
        self.retained = true;
    }
}
impl Drop for PreparedExtract {
    fn drop(&mut self) {
        if !self.committed {
            let _ = self.db.conn().execute_batch("ROLLBACK");
        } else if !self.retained {
            let sql = ["output", "input", "edges"]
                .iter()
                .map(|r| {
                    format!(
                        "DROP TABLE IF EXISTS {}",
                        quote_ident(&result_table(self.run_id, r))
                    )
                })
                .collect::<Vec<_>>()
                .join("; ");
            let _ = self
                .db
                .conn()
                .execute_batch(&format!("BEGIN TRANSACTION; {sql}; COMMIT"));
        }
    }
}

/// Hash each named and typed field as a separate JSON scalar (geometry uses
/// WKB). Hashes are combined in original schema order, independently of table
/// row order. JSON null and the string "null" are distinct.
fn row_digest(fields: &[DerivedField], geometry: &str) -> String {
    let terms = fields
        .iter()
        .map(|f| {
            let q = quote_ident(&f.name);
            let value = if f.name == geometry {
                format!("system.main.hex(system.main.ST_AsWKB({q}))")
            } else {
                q
            };
            format!("system.main.sha256(COALESCE(system.main.to_json({value})::VARCHAR,'null'))")
        })
        .collect::<Vec<_>>();
    format!("system.main.sha256({})", terms.join(" || "))
}
fn hash_ledger(
    db: &Database,
    table: &str,
    fields: &[DerivedField],
    crs: &str,
    control: &TerrainReadControl,
) -> Result<String, DataError> {
    let mut hash = Sha256::new();
    hash.update(b"carto-key-extract-v1\0");
    let schema = serde_json::to_vec(&(crs, fields)).map_err(invalid)?;
    hash.update((schema.len() as u64).to_be_bytes());
    hash.update(schema);
    // Aggregate fixed-size digests in batches in DuckDB; the result cursor
    // materializes at most 489 rows, never the whole attribute/geometry set.
    let mut s=db.conn().prepare(&format!("SELECT system.main.sha256(system.main.string_agg(d,'' ORDER BY k)) FROM (SELECT k, system.main.sha256(system.main.sha256(k)||sig) d, (row_number() OVER (ORDER BY k)-1)//1024 AS bucket FROM {table}) GROUP BY bucket ORDER BY bucket"))?;
    let mut rows = s.query([])?;
    while let Some(row) = rows.next()? {
        check(control)?;
        hash.update(row.get::<_, String>(0)?.as_bytes())
    }
    Ok(format!("{:x}", hash.finalize()))
}
/// Recheck live inputs without creating output tables, including in a
/// read-only map. Ownership of the connection ends this read transaction.
pub fn inspect_extract_input(
    db: Database,
    table: &str,
    geometry: &str,
    crs: &str,
    key: &str,
    fingerprint: bool,
    control: &TerrainReadControl,
) -> Result<(ExtractEstimate, Option<String>), DataError> {
    check(control)?;
    db.conn().execute_batch("BEGIN TRANSACTION READ ONLY")?;
    inspect_extract_input_on(&db, table, geometry, crs, key, fingerprint, control)
}
/// Compute the stable field/WKB fingerprint on the caller's existing transaction.
/// Callers requiring multiple checks must own and pin a single read snapshot.
pub fn inspect_extract_input_on(
    db: &Database,
    table: &str,
    geometry: &str,
    crs: &str,
    key: &str,
    fingerprint: bool,
    control: &TerrainReadControl,
) -> Result<(ExtractEstimate, Option<String>), DataError> {
    check(control)?;
    let _interrupt = InterruptGuard::new(
        db.conn(),
        control.cancellation_token().clone(),
        "extract-inspect-cancel",
    )
    .map_err(invalid)?;
    let source = inspect(db, table, geometry, key)?;
    let digest = if fingerprint {
        let query = format!(
            "(SELECT {}::VARCHAR AS k, {} AS sig FROM {}) source_rows",
            quote_ident(key),
            row_digest(&source.estimate.fields, geometry),
            source.qualified
        );
        Some(hash_ledger(
            db,
            &query,
            &source.estimate.fields,
            crs,
            control,
        )?)
    } else {
        None
    };
    check(control)?;
    Ok((source.estimate, digest))
}

/// Execute on a dedicated connection. The single SQL transaction also pins
/// the read snapshot: intake, estimates, checksums, copied values and lineage
/// describe identical input bytes.
/// Examine the same finite, typed physical table admitted by derived operations.
pub fn inspect_geometry_input(
    db: Database,
    table: &str,
    geometry: &str,
    key: &str,
    gap: Option<f64>,
    control: &TerrainReadControl,
) -> Result<crate::geometry_validation::GeometryReport, DataError> {
    check(control)?;
    db.conn().execute_batch("BEGIN TRANSACTION READ ONLY")?;
    let _guard = InterruptGuard::new(
        db.conn(),
        control.cancellation_token().clone(),
        "check-geometry-cancel",
    )
    .map_err(invalid)?;
    let source = inspect(&db, table, geometry, key)?;
    Ok(check_geometry_table(
        &db,
        &source.qualified,
        &quote_ident(key),
        geometry,
        gap,
        false,
        control,
    )?
    .report)
}
fn check_geometry_table(
    db: &Database,
    table: &str,
    quoted_key: &str,
    geometry: &str,
    gap: Option<f64>,
    repair: bool,
    control: &TerrainReadControl,
) -> Result<crate::geometry_validation::CheckedGeometries, DataError> {
    use crate::geometry_validation::{MAX_BYTES, MAX_FEATURE_BYTES, MAX_FEATURES};
    let geom = quote_ident(geometry);
    let (count, total, largest):(u64,u64,u64) = db.conn().query_row(&format!("SELECT count(*),coalesce(sum(n),0)::UBIGINT,coalesce(max(n),0)::UBIGINT FROM (SELECT system.main.octet_length(system.main.ST_AsWKB({geom})) n FROM {table})"),[],|r|Ok((r.get(0)?,r.get(1)?,r.get(2)?)))?;
    if count > MAX_FEATURES as u64 || total > MAX_BYTES as u64 || largest > MAX_FEATURE_BYTES as u64
    {
        return Err(invalid(
            "Choose a smaller input. Validation supports 8192 features, 512 KiB per geometry and 16 MiB of geometry per run.",
        ));
    }
    let _buffer = control
        .reserve_bytes(total + count * 600)
        .map_err(invalid)?;
    let mut q = db.conn().prepare(&format!(
        "SELECT {quoted_key}::VARCHAR, system.main.ST_AsWKB({geom}) FROM {table} ORDER BY 1"
    ))?;
    let mut cursor = q.query([])?;
    let mut rows = Vec::with_capacity(count as usize);
    while let Some(row) = cursor.next()? {
        check(control)?;
        rows.push((row.get(0)?, row.get(1)?));
    }
    crate::geometry_validation::check_geometries(&rows, gap, repair, control)
}

pub fn prepare_extract(
    db: Database,
    s: ExtractSpec<'_>,
    control: &TerrainReadControl,
) -> Result<PreparedExtract, DataError> {
    s.operation.validate().map_err(invalid)?;
    if s.run_id.is_nil() {
        return Err(invalid("Missing materialization identity"));
    }
    let key_column = s.operation.key_column();
    let selection = match s.operation {
        DerivedOperation::ExtractByKeyV1 { selection, .. } => selection,
        DerivedOperation::RepairLineworkV1 { .. } => &DerivedSelection::All,
    };
    db.conn().execute_batch("BEGIN TRANSACTION")?;
    let mut prepared = PreparedExtract {
        geometry_report: None,
        db,
        run_id: s.run_id,
        estimate: ExtractEstimate {
            input_rows: 0,
            source_bytes: 0,
            fields: Vec::new(),
        },
        input_hash: String::new(),
        output_hash: String::new(),
        output_rows: 0,
        missing_selected: 0,
        delta: ExtractDelta::default(),
        committed: false,
        retained: false,
    };
    let db = &prepared.db;
    let _guard = InterruptGuard::new(
        db.conn(),
        control.cancellation_token().clone(),
        "result-extract-cancel",
    )
    .map_err(invalid)?;
    check(control)?;
    let facts = inspect(db, s.table, s.geometry, key_column)?;
    let fields = &facts.estimate.fields;
    let columns = fields
        .iter()
        .map(|f| quote_ident(&f.name))
        .collect::<Vec<_>>()
        .join(", ");
    let key = quote_ident(key_column);
    let input = quote_ident(&result_table(s.run_id, "input"));
    let output = quote_ident(&result_table(s.run_id, "output"));
    let edges = quote_ident(&result_table(s.run_id, "edges"));
    // Private temporary helpers are scoped to the worker's connection.
    let ledger = "temp.main.__carto_key_ledger";
    let selected = "temp.main.__carto_selected_source_keys";
    let expression = row_digest(fields, s.geometry);
    db.conn().execute_batch(&format!("CREATE TABLE {input} AS SELECT {columns} FROM {}; CREATE TEMP TABLE __carto_key_ledger AS SELECT {key}::VARCHAR AS k, {expression} AS sig, ('0x'||system.main.substr(system.main.sha256({key}::VARCHAR),1,13))::BIGINT AS fid FROM {input}",facts.qualified))?;
    check(control)?;
    let predicate = match selection {
        DerivedSelection::All => "".into(),
        DerivedSelection::Keys { values } => {
            db.conn().execute_batch(
                "CREATE TEMP TABLE __carto_selected_source_keys(k VARCHAR PRIMARY KEY)",
            )?;
            {
                let mut a = db.conn().appender_to_catalog_and_db(
                    "__carto_selected_source_keys",
                    "temp",
                    "main",
                )?;
                for k in values {
                    check(control)?;
                    a.append_row([k.as_str()])?;
                }
                a.flush()?;
            }
            format!("WHERE k IN (SELECT k FROM {selected})")
        }
    };
    db.conn().execute_batch(&format!("CREATE TABLE {edges}(k VARCHAR PRIMARY KEY,sig VARCHAR NOT NULL,fid BIGINT UNIQUE NOT NULL); INSERT INTO {edges} SELECT k,sig,fid FROM {ledger} {predicate} ORDER BY k"))?;
    let output_columns = fields
        .iter()
        .map(|f| format!("src.{}", quote_ident(&f.name)))
        .collect::<Vec<_>>()
        .join(", ");
    db.conn().execute_batch(&format!("CREATE TABLE {output} AS SELECT edge.fid AS rowid,{output_columns} FROM {input} src JOIN {edges} edge ON src.{key}::VARCHAR=edge.k ORDER BY edge.k; CREATE UNIQUE INDEX {} ON {output}(rowid); CREATE INDEX {} ON {output} USING RTREE({})",quote_ident(&format!("__carto_fid_{}",s.run_id.simple())),quote_ident(&format!("__carto_rtree_{}",s.run_id.simple())),quote_ident(s.geometry)))?;
    check(control)?;
    if let DerivedOperation::RepairLineworkV1 {
        coverage_gap_width,
        geos_version,
        ..
    } = s.operation
    {
        if geos_version != &crate::geometry_validation::engine_version() {
            return Err(invalid(
                "The GEOS engine version changed. Prepare a new repair with the installed algorithm.",
            ));
        }
        let checked = check_geometry_table(
            db,
            &input,
            &key,
            s.geometry,
            *coverage_gap_width,
            true,
            control,
        )?;
        // Update private output only, by the stable original attribute. Every attribute and
        // original geometry remains in the immutable input. Re-hash the *output* ledger.
        db.conn().execute_batch(
            "CREATE TEMP TABLE __carto_geometry_repairs(k VARCHAR PRIMARY KEY,wkb BLOB)",
        )?;
        {
            let mut appender =
                db.conn()
                    .appender_to_catalog_and_db("__carto_geometry_repairs", "temp", "main")?;
            for (source_key, wkb) in checked.replacements {
                check(control)?;
                appender.append_row(duckdb::params![source_key, wkb])?;
            }
            appender.flush()?;
        }
        let geom = quote_ident(s.geometry);
        db.conn().execute_batch(&format!("UPDATE {output} AS o SET {geom}=system.main.ST_GeomFromWKB(r.wkb) FROM __carto_geometry_repairs r WHERE o.{key}::VARCHAR=r.k; UPDATE {edges} e SET sig=o.hash FROM (SELECT {key}::VARCHAR AS k, {expression} AS hash FROM {output}) o WHERE e.k=o.k"))?;
        prepared.geometry_report = Some(checked.report);
    }
    prepared.input_hash = hash_ledger(db, ledger, fields, s.crs, control)?;
    prepared.output_hash = hash_ledger(db, &edges, fields, s.crs, control)?;
    prepared.output_rows =
        db.conn()
            .query_row(&format!("SELECT count(*) FROM {edges}"), [], |r| r.get(0))?;
    if let DerivedSelection::Keys { values } = selection {
        prepared.missing_selected = values.len() as u64 - prepared.output_rows;
    }
    prepared.delta = if let Some(old) = s.previous_edges {
        reconcile(db, old, &edges, &s, control)?
    } else {
        ExtractDelta {
            added: prepared.output_rows,
            ..Default::default()
        }
    };
    prepared.estimate = facts.estimate;
    check(control)?;
    Ok(prepared)
}

fn reconcile(
    db: &Database,
    old: &str,
    new: &str,
    s: &ExtractSpec<'_>,
    control: &TerrainReadControl,
) -> Result<ExtractDelta, DataError> {
    if !carto_core::derived::is_result_table(old) || !old.ends_with("_edges") {
        return Err(invalid("Prior result has no verified lineage table"));
    }
    let old_edges = db
        .constraint_base_table(old, "k")?
        .ok_or_else(|| invalid("Prior result lineage is unavailable"))?;
    let diff = "temp.main.__carto_key_delta";
    db.conn().execute_batch(&format!(
        "CREATE TEMP TABLE __carto_key_delta AS SELECT COALESCE(o.k,n.k) AS k,o.fid AS old_id,
        CASE WHEN o.k IS NULL THEN 'added' WHEN n.k IS NULL THEN 'removed' WHEN o.sig<>n.sig THEN 'changed' ELSE 'unchanged' END AS status
        FROM {old_edges} o FULL JOIN {new} n ON o.k=n.k"))?;
    let mut delta=db.conn().query_row(&format!("SELECT count(*) FILTER (WHERE status='added'),count(*) FILTER (WHERE status='removed'),count(*) FILTER (WHERE status='changed'),count(*) FILTER (WHERE status='unchanged') FROM {diff}"),[],|r|Ok(ExtractDelta{added:r.get(0)?,removed:r.get(1)?,changed:r.get(2)?,unchanged:r.get(3)?,..Default::default()}))?;
    delta.examples = db
        .conn()
        .prepare(&format!(
            "SELECT k FROM {diff} WHERE status <> 'unchanged' ORDER BY k LIMIT 24"
        ))?
        .query_map([], |r| r.get(0))?
        .collect::<Result<_, _>>()?;
    if !s.label_ids.is_empty() || !s.override_keys.is_empty() {
        let old_output = old.strip_suffix("_edges").expect("checked role").to_owned() + "_output";
        let source = db
            .constraint_base_table(&old_output, "rowid")?
            .ok_or_else(|| {
                invalid("Prior result attributes are unavailable for override reconciliation")
            })?;
        // Only read the override column after verifying its exact physical
        // definition; a removed column is itself ambiguous, so retain all edits.
        let column = s.override_column.unwrap_or("rowid");
        let physical=db.conn().query_row("SELECT count(*) FROM system.main.pragma_table_info(?) WHERE name=? AND dflt_value IS NULL",duckdb::params![source,column],|r|r.get::<_,u64>(0))?==1;
        if !physical {
            delta.affected_override_keys = s.override_keys.iter().cloned().collect();
        }
        db.conn().execute_batch("CREATE TEMP TABLE __carto_label_checks(id BIGINT PRIMARY KEY); CREATE TEMP TABLE __carto_override_checks(k VARCHAR PRIMARY KEY)")?;
        {
            let mut a =
                db.conn()
                    .appender_to_catalog_and_db("__carto_label_checks", "temp", "main")?;
            for id in s.label_ids {
                a.append_row([id])?;
            }
            a.flush()?
        }
        {
            let mut a =
                db.conn()
                    .appender_to_catalog_and_db("__carto_override_checks", "temp", "main")?;
            for key in s.override_keys {
                a.append_row([key.as_str()])?;
            }
            a.flush()?
        }
        delta.affected_label_ids=db.conn().prepare(&format!("SELECT old_id FROM {diff} JOIN temp.main.__carto_label_checks ON old_id=id WHERE status IN ('removed','changed') ORDER BY old_id"))?.query_map([],|r|r.get(0))?.collect::<Result<_,_>>()?;
        if physical {
            delta.affected_override_keys=db.conn().prepare(&format!("SELECT DISTINCT overrides.k FROM {diff} d JOIN {source} p ON d.old_id=p.rowid JOIN temp.main.__carto_override_checks overrides ON overrides.k=p.{}::VARCHAR WHERE d.status IN ('removed','changed') ORDER BY overrides.k",quote_ident(column)))?.query_map([],|r|r.get(0))?.collect::<Result<_,_>>()?;
        }
    }
    check(control)?;
    Ok(delta)
}

#[cfg(test)]
mod tests {
    use super::*;
    fn extract(
        db: &Database,
        prior: Option<&str>,
        ids: &BTreeSet<i64>,
        overrides: &BTreeSet<String>,
    ) -> Result<PreparedExtract, DataError> {
        let operation = DerivedOperation::ExtractByKeyV1 {
            key_column: "gnis_id".into(),
            selection: DerivedSelection::All,
        };
        prepare_extract(
            db.try_clone()?,
            ExtractSpec {
                table: "lookouts",
                geometry: "geom",
                crs: "EPSG:4326",
                run_id: ResultId::new_v4(),
                operation: &operation,
                previous_edges: prior,
                label_ids: ids,
                override_keys: overrides,
                override_column: Some("name"),
            },
            &TerrainReadControl::new(16 << 20).unwrap(),
        )
    }
    fn sites() -> Database {
        let db = Database::open_in_memory().unwrap();
        db.conn().execute_batch("CREATE TABLE lookouts(gnis_id BIGINT, name VARCHAR, geom GEOMETRY('EPSG:4326')); INSERT INTO lookouts VALUES (41,'Thoma',ST_Point(-114.5,48.9)),(9,'Baptiste',ST_Point(-113.8,48.1))").unwrap();
        db
    }
    #[test]
    fn stage_reorders_refreshes_and_retains_exact_original() {
        let db = sites();
        let mut one = extract(&db, None, &Default::default(), &Default::default()).unwrap();
        let edges = result_table(one.run_id, "edges");
        let output = result_table(one.run_id, "output");
        let input = result_table(one.run_id, "input");
        // Staged rows are invisible from a separate connection.
        assert!(db.describe(&output).unwrap().is_empty());
        one.commit().unwrap();
        one.retain();
        let stable: i64 = db
            .conn()
            .query_row(
                &format!("SELECT rowid FROM {output} WHERE gnis_id=41"),
                [],
                |r| r.get(0),
            )
            .unwrap();
        db.conn().execute_batch("DELETE FROM lookouts; INSERT INTO lookouts VALUES(9,'Baptiste',ST_Point(-113.8,48.1)),(41,'Thoma',ST_Point(-114.5,48.9))").unwrap();
        let ids = BTreeSet::from([stable]);
        let edits = BTreeSet::from(["Thoma".into()]);
        let same = extract(&db, Some(&edges), &ids, &edits).unwrap();
        assert_eq!(one.input_hash, same.input_hash);
        assert_eq!(one.output_hash, same.output_hash);
        assert_eq!(same.delta.unchanged, 2);
        assert!(same.delta.affected_label_ids.is_empty());
        drop(same);
        db.conn().execute_batch("DELETE FROM lookouts WHERE gnis_id=9; UPDATE lookouts SET geom=ST_Point(-114.2,48.7) WHERE gnis_id=41; INSERT INTO lookouts VALUES (23,'Stahl',ST_Point(-114.6,48.4))").unwrap();
        let changed = extract(&db, Some(&edges), &ids, &edits).unwrap();
        assert_eq!(
            (
                changed.delta.added,
                changed.delta.removed,
                changed.delta.changed
            ),
            (1, 1, 1)
        );
        assert_eq!(changed.delta.affected_label_ids, [stable]);
        assert_eq!(changed.delta.affected_override_keys, ["Thoma"]);
        assert_eq!(
            db.conn()
                .query_row(
                    &format!("SELECT count(*) FROM {input} WHERE gnis_id=9"),
                    [],
                    |r| r.get::<_, i64>(0)
                )
                .unwrap(),
            1
        );
        let abandoned = result_table(changed.run_id, "output");
        drop(changed);
        assert!(db.describe(&abandoned).unwrap().is_empty());
    }
    #[test]
    fn duplicate_keys_or_generated_attributes_are_refused_before_publication() {
        let db = sites();
        db.conn()
            .execute_batch("INSERT INTO lookouts SELECT * FROM lookouts LIMIT 1")
            .unwrap();
        assert!(
            matches!(extract(&db,None,&Default::default(),&Default::default()),Err(e) if e.to_string().contains("distinct"))
        );
        db.conn().execute_batch("DROP TABLE lookouts; CREATE TABLE lookouts(gnis_id BIGINT, geom GEOMETRY, name VARCHAR GENERATED ALWAYS AS (error('generated expression executed')))").unwrap();
        assert!(
            matches!(extract(&db,None,&Default::default(),&Default::default()),Err(e) if e.to_string().contains("without generated"))
        );
    }
}

#[cfg(test)]
mod key_picker_tests {
    use super::*;
    #[test]
    fn key_picker_reads_physical_catalog_without_executing_a_view() {
        let db = Database::open_in_memory().unwrap();
        db.conn().execute_batch("CREATE TABLE source(id INTEGER,code VARCHAR,flag BOOLEAN, geom GEOMETRY); CREATE VIEW poisoned AS SELECT * FROM source WHERE error('view was evaluated')").unwrap();
        let control = TerrainReadControl::new(1 << 20).unwrap();
        assert_eq!(
            extract_key_columns(db.try_clone().unwrap(), "source", "geom", &control).unwrap(),
            ["id", "code"]
        );
        let err = extract_key_columns(db, "poisoned", "geom", &control)
            .unwrap_err()
            .to_string();
        assert!(err.contains("physical vector table"), "{err}");
    }
}
