//! Bounded, keyed snapshots for spatial materialization. Inspect only an
//! existing local base table, never a view, replacement scan or supplied SQL.
//! The same digest machinery checks live inputs and previous generations.
pub mod coverage;
pub mod editable;
pub mod geometry;
pub mod process;
pub mod profile;
pub mod sampling;

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use carto_core::derived::{
    DerivedColumn, GENERATION_PREFIX, MAX_DERIVED_BYTES, MAX_DERIVED_COLUMNS, MAX_DERIVED_ROWS,
    MAX_SELECTED_KEYS,
};
use carto_core::feature_override::{MAX_KEY_BYTES, validate_key};
use carto_terrain::TerrainReadControl;
use sha2::{Digest, Sha256};

use super::{InterruptGuard, PreparedDerivedVector, is_generation_table};
use crate::{DataError, Database, quote_ident, quote_literal};

fn invalid(reason: impl Into<String>) -> DataError {
    DataError::Other(reason.into())
}

#[derive(Debug, Clone)]
pub struct ExtractInput {
    pub table: String,
    pub geometry: String,
    pub key: String,
}

pub struct ExtractPlan {
    qualified: String,
    pub columns: Vec<DerivedColumn>,
    pub candidates: Vec<String>,
    pub rows: u64,
}

/// Each feature's stable render id and content signature. A result retains
/// the original named key in addition to its explicit 52-bit rowid.
#[derive(Clone, Debug)]
pub struct FeatureStamp {
    pub id: i64,
    pub signature: String,
}
#[derive(Clone, Debug)]
pub struct ExtractSnapshot {
    pub columns: Vec<DerivedColumn>,
    pub features: BTreeMap<String, FeatureStamp>,
    pub fingerprint: String,
    pub bytes: u64,
}

pub enum VectorTask<'a> {
    Extract,
    Repair,
    Process(process::ProcessSources<'a>),
    Sample(sampling::SampleSources<'a>),
}

#[derive(Clone)]
pub struct ExtractComparison {
    pub process: Option<process::ProcessComparison>,
    pub sample: Option<sampling::SampleReview>,
    pub repair: Option<geometry::RepairReview>,
    pub input: ExtractSnapshot,
    pub previous: Option<ExtractSnapshot>,
    pub output: ExtractSnapshot,
}

fn key_type(data: &str) -> bool {
    matches!(
        data,
        "VARCHAR"
            | "TINYINT"
            | "SMALLINT"
            | "INTEGER"
            | "BIGINT"
            | "UTINYINT"
            | "USMALLINT"
            | "UINTEGER"
            | "UBIGINT"
    )
}

impl ExtractInput {
    pub fn estimate(&self, db: &Database) -> Result<ExtractPlan, DataError> {
        self.plan(db, is_generation_table(&self.table))
    }

    fn plan(&self, db: &Database, generated: bool) -> Result<ExtractPlan, DataError> {
        if generated != is_generation_table(&self.table)
            || (generated && !self.table.starts_with(GENERATION_PREFIX))
        {
            return Err(invalid(
                "choose an ordinary imported vector table as the source",
            ));
        }
        let qualified = db
            .constraint_base_table(&self.table, &self.geometry)?
            .ok_or_else(|| {
                invalid("extract requires a local project table with a geometry column")
            })?;
        let mut metadata = db.conn().prepare(
            "SELECT name, type, dflt_value FROM system.main.pragma_table_info(?) ORDER BY cid",
        )?;
        let mut rows = metadata.query([&qualified])?;
        let mut columns = vec![];
        let mut candidates = vec![];
        let mut has_id = false;
        let mut has_geometry = false;
        while let Some(row) = rows.next()? {
            let name: String = row.get(0)?;
            let data_type: String = row.get(1)?;
            if row.get::<_, Option<String>>(2)?.is_some() {
                return Err(invalid(
                    "generated or defaulted fields require explicit import",
                ));
            }
            if name.eq_ignore_ascii_case("rowid") {
                if !generated || has_id || data_type != "BIGINT" {
                    return Err(invalid("rowid is reserved for stable result identities"));
                }
                has_id = true;
                continue;
            }
            if name.is_empty()
                || name.len() > 256
                || name.chars().any(char::is_control)
                || columns.len() == MAX_DERIVED_COLUMNS
            {
                return Err(invalid("extract requires at most 128 named fields"));
            }
            if name == self.geometry {
                if !data_type.starts_with("GEOMETRY") {
                    return Err(invalid("the selected field is not a geometry"));
                }
                has_geometry = true;
            } else if key_type(&data_type) {
                // GDAL's synthesized OGC_FID commonly changes on reimport.
                if !name.eq_ignore_ascii_case("OGC_FID") {
                    candidates.push(name.clone());
                }
            } else if !matches!(
                data_type.as_str(),
                "BOOLEAN"
                    | "DOUBLE"
                    | "FLOAT"
                    | "DATE"
                    | "TIME"
                    | "TIMESTAMP"
                    | "TIMESTAMP_MS"
                    | "TIMESTAMP_NS"
                    | "TIMESTAMP_S"
                    | "UUID"
                    | "BLOB"
            ) && !(data_type.starts_with("DECIMAL(") && data_type.ends_with(')'))
            {
                return Err(invalid(format!(
                    "unsupported field type {data_type} for {name}"
                )));
            }
            columns.push(DerivedColumn { name, data_type });
        }
        if !has_geometry || generated != has_id || !candidates.contains(&self.key) {
            return Err(invalid(
                "choose a stable text or integer key column, excluding auto-assigned IDs",
            ));
        }
        let rows: u64 = db.conn().query_row(
            &format!("SELECT system.main.count(*) FROM {qualified}"),
            [],
            |row| row.get(0),
        )?;
        if rows > MAX_DERIVED_ROWS {
            return Err(invalid(format!(
                "extraction supports up to {MAX_DERIVED_ROWS} input rows"
            )));
        }
        Ok(ExtractPlan {
            qualified,
            rows,
            columns,
            candidates,
        })
    }

    fn key_expr(&self) -> String {
        format!("CAST({} AS VARCHAR)", quote_ident(&self.key))
    }

    // Keep ids within the exact integer range of a double. Fail on the
    // (unlikely) collision instead of assigning ids according to row order.
    fn id_expr(&self) -> String {
        format!(
            "CAST('0x' || system.main.left(system.main.sha256({}), 13) AS BIGINT)",
            self.key_expr()
        )
    }

    pub fn snapshot(
        &self,
        db: &Database,
        control: &TerrainReadControl,
    ) -> Result<ExtractSnapshot, DataError> {
        self.read(db, control, is_generation_table(&self.table))
    }

    fn read(
        &self,
        db: &Database,
        control: &TerrainReadControl,
        generated: bool,
    ) -> Result<ExtractSnapshot, DataError> {
        let ExtractPlan {
            qualified,
            rows: count,
            columns,
            ..
        } = self.plan(db, generated)?;
        // Hash fixed-width per-field digests. NULL uses a separate value, so
        // empty values and concatenations never alias. Bound payload, key
        // expansion and the result set before pulling any rows into Rust.
        let mut lengths = vec![];
        let mut fields = vec![];
        for field in &columns {
            let col = quote_ident(&field.name);
            let bytes = if field.name == self.geometry {
                format!("system.main.ST_AsWKB({col})")
            } else if field.data_type == "BLOB" {
                col
            } else {
                format!("system.main.encode(CAST({col} AS VARCHAR))")
            };
            lengths.push(format!("coalesce(system.main.octet_length({bytes}), 0)"));
            fields.push(format!(
                "coalesce(system.main.sha256({bytes}), system.main.repeat('-', 64))"
            ));
        }
        let key = self.key_expr();
        let sizes = format!(
            "SELECT coalesce(system.main.sum({} + {}), 0)::UBIGINT, coalesce(system.main.max(system.main.octet_length(system.main.encode({key}))), 0)::UBIGINT FROM {qualified}",
            8 + columns.len() * 8,
            lengths.join(" + ")
        );
        let (bytes, key_len): (u64, u64) = db
            .conn()
            .query_row(&sizes, [], |row| Ok((row.get(0)?, row.get(1)?)))?;
        if bytes > MAX_DERIVED_BYTES || key_len > MAX_KEY_BYTES as u64 {
            return Err(invalid(
                "input exceeds the 64 MiB extract budget or a key exceeds 256 bytes",
            ));
        }
        let expression = format!(
            "SELECT {key}, {}, system.main.sha256(system.main.concat({})) FROM {qualified}",
            if generated {
                "rowid".into()
            } else {
                self.id_expr()
            },
            fields.join(", ")
        );
        let mut query = db.conn().prepare(&expression)?;
        let mut rows = query.query([])?;
        let mut features = BTreeMap::new();
        let mut ids = BTreeSet::new();
        while let Some(row) = rows.next()? {
            control
                .check_cancelled()
                .map_err(|_| invalid("cancelled"))?;
            let key = row
                .get::<_, Option<String>>(0)?
                .ok_or_else(|| invalid("a source key is null"))?;
            validate_key(&key, false).map_err(invalid)?;
            let stamp = FeatureStamp {
                id: row.get(1)?,
                signature: row.get(2)?,
            };
            if !ids.insert(stamp.id) || features.insert(key, stamp).is_some() {
                return Err(invalid(
                    "a source key or derived feature identity is duplicated",
                ));
            }
        }
        if count != features.len() as u64 {
            return Err(invalid("the source changed while reading its snapshot"));
        }
        let mut digest = Sha256::new();
        digest.update(b"keyed-feature-snapshot-v1");
        digest.update(serde_json::to_vec(&columns).map_err(|e| invalid(e.to_string()))?);
        for (key, stamp) in &features {
            digest.update((key.len() as u64).to_le_bytes());
            digest.update(key.as_bytes());
            digest.update(stamp.id.to_le_bytes());
            digest.update(stamp.signature.as_bytes());
        }
        Ok(ExtractSnapshot {
            columns,
            features,
            bytes,
            fingerprint: format!("{:x}", digest.finalize()),
        })
    }

    /// Build in one worker-owned transaction. A dropped preview rolls back
    /// through the same owner as a terrain generation. No file is published.
    pub fn prepare(
        &self,
        db: Database,
        table: String,
        keys: Option<&[String]>,
        previous: Option<&ExtractInput>,
        task: VectorTask<'_>,
        control: &TerrainReadControl,
    ) -> Result<PreparedDerivedVector<ExtractComparison>, DataError> {
        if !table.strip_prefix(GENERATION_PREFIX).is_some_and(|suffix| {
            suffix.len() == 32 && suffix.bytes().all(|b| b.is_ascii_hexdigit())
        }) {
            return Err(invalid("invalid spatial generation table name"));
        }
        let cancelled = || control.check_cancelled().map_err(|_| invalid("cancelled"));
        cancelled()?;
        let guard = InterruptGuard::new(
            db.conn(),
            Arc::clone(control.cancellation_token()),
            "spatial-extract",
        )
        .map_err(|e| invalid(e.to_string()))?;
        db.conn().execute_batch("BEGIN")?;
        let input = self.snapshot(&db, control)?;
        let previous = previous
            .map(|prior| prior.read(&db, control, true))
            .transpose()?;
        let key = self.key_expr();
        let filter = match keys {
            None => String::new(),
            Some(keys) if !keys.is_empty() && keys.len() <= MAX_SELECTED_KEYS => {
                for k in keys {
                    validate_key(k, false).map_err(invalid)?;
                }
                let values = keys
                    .iter()
                    .map(|k| quote_literal(k))
                    .collect::<Vec<_>>()
                    .join(",");
                format!("WHERE {key} IN ({values})")
            }
            Some(_) => return Err(invalid("unsupported selection length")),
        };
        let source = self.estimate(&db)?.qualified;
        let target = quote_ident(&table);
        let index = quote_ident(&format!("{table}_rtree"));
        let geom = quote_ident(&self.geometry);
        cancelled()?;
        let repair = matches!(task, VectorTask::Repair);
        let mut process = None;
        let mut sample = None;
        let result = if let VectorTask::Process(sources) = task {
            process = Some(process::materialize(
                process::Stage {
                    db: &db,
                    input: self,
                    snapshot: &input,
                    filter: &filter,
                    target: &table,
                    control,
                },
                sources,
            )?);
            Self {
                table: table.clone(),
                geometry: carto_core::derived::process::RESULT_GEOMETRY.into(),
                key: carto_core::derived::process::RESULT_KEY.into(),
            }
        } else if let VectorTask::Sample(sources) = task {
            sample = Some(sampling::materialize(
                &db, self, &table, &filter, sources, control,
            )?);
            Self {
                table: table.clone(),
                ..self.clone()
            }
        } else {
            let id = self.id_expr();
            let projection = if repair {
                geometry::repair_projection(&db, &source, &geom, &filter)?
            } else {
                "*".into()
            };
            db.conn().execute_batch(&format!(
                "CREATE TABLE {target} AS SELECT {id} AS rowid, {projection} FROM {source} {filter} ORDER BY {key}"
            ))?;
            Self {
                table: table.clone(),
                ..self.clone()
            }
        };
        db.conn().execute_batch(&format!(
            "CREATE INDEX {index} ON {target} USING RTREE ({})",
            quote_ident(&result.geometry)
        ))?;
        let output = result.read(&db, control, true)?;
        if let Some(comp) = &mut process {
            comp.review.fields = output.columns.clone();
        }
        let repair = repair
            .then(|| geometry::repair_review(&db, &source, &target, &quote_ident(&self.key), &geom))
            .transpose()?;
        cancelled()?;
        drop(guard);
        let descriptor = ExtractComparison {
            process,
            sample,
            repair,
            input,
            previous,
            output,
        };
        Ok(PreparedDerivedVector {
            db,
            table,
            descriptor,
            committed: false,
            published: false,
        })
    }
}
