//! Immutable provider values live beside the working table in the same
//! private DuckDB candidate. Publication, Save As, undo and redo therefore
//! use the exact same table generation as the layer. Keep the delivered
//! (already clipped) rows only, never a second unbounded remote archive.
use super::*;
use crate::catalog_service::sha256_hex;

fn table_id(table: &str, snapshot: &SourceSnapshot) -> String {
    sha256_hex(
        format!(
            "{}\n{}\n{}\n{table}",
            snapshot.dataset_id, snapshot.release.id, snapshot.plan_id
        )
        .as_bytes(),
    )
}

pub(super) fn base(table: &str, snapshot: &SourceSnapshot) -> String {
    format!("__carto_refresh_base_{}", table_id(table, snapshot))
}

fn log_name(table: &str, snapshot: &SourceSnapshot) -> String {
    format!("__carto_refresh_log_{}", table_id(table, snapshot))
}

pub(super) fn capture(
    db: &Database,
    table: &str,
    snapshot: &SourceSnapshot,
) -> Result<(), SessionError> {
    let dest = quote_ident(&base(table, snapshot));
    let source = quote_ident(table);
    // Never replace an existing generation. A colliding name is a
    // preparation failure, not a reason to overwrite retained history.
    db.alter_table(
        table,
        &format!("CREATE TABLE {dest} AS SELECT * FROM {source} ORDER BY rowid;"),
    )?;
    Ok(())
}

pub(super) fn present(db: &Database, table: &str) -> Result<bool, SessionError> {
    let sql = format!(
        "SELECT 1 FROM duckdb_tables() WHERE database_name=current_database()
        AND schema_name='main' AND table_name={} LIMIT 1",
        literal(table)
    );
    Ok(!rows(db, &sql)?.is_empty())
}

/// A bounded account of the last published refresh, readable off line.
/// The old and new tables keep geometry and local attributes in full.
/// The provider baselines contain no working-copy edits.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RefreshHistory {
    pub previous_table: String,
    pub current_table: String,
    pub previous_release: Release,
    pub current_release: Release,
    pub previous_area: Option<carto_catalog::GeographicBounds>,
    pub current_area: Option<carto_catalog::GeographicBounds>,
    pub previous_detail: Option<String>,
    pub current_detail: Option<String>,
    pub revision: u64,
    pub counts: RefreshCounts,
    pub review_id: String,
    pub decisions: Vec<RefreshResolution>,
    pub label_overrides: RefreshLabelOverrides,
    pub records: Vec<RefreshRecord>,
}

pub(super) fn record(
    db: &Database,
    history: &RefreshHistory,
    snapshot: &SourceSnapshot,
) -> Result<(), SessionError> {
    let table = quote_ident(&log_name(&history.current_table, snapshot));
    let json = literal(&serde_json::to_string(history)?);
    db.alter_table(
        &history.current_table,
        &format!("CREATE TABLE {table} AS SELECT {json} AS receipt;"),
    )?;
    Ok(())
}

pub(super) fn history(
    db: &Database,
    table: &str,
    snapshot: &SourceSnapshot,
) -> Result<Option<RefreshHistory>, SessionError> {
    let name = log_name(table, snapshot);
    if !present(db, &name)? {
        return Ok(None);
    }
    let data = rows(
        db,
        &format!("SELECT receipt FROM {} LIMIT 2", quote_ident(&name)),
    )?;
    let Some(text) = data.first().and_then(|r| r["receipt"].as_str()) else {
        return Ok(None);
    };
    let receipt: RefreshHistory = serde_json::from_str(text)?;
    if data.len() != 1
        || receipt.current_table != table
        || receipt.current_release != snapshot.release
    {
        return Err(problem(
            "/layer_id",
            "stale",
            "The saved refresh receipt does not match this layer.",
        ));
    }
    Ok(Some(receipt))
}

/// Hash rows in bounded blocks. Use WKB to preserve geometry precisely
/// and bind the review to row order (label overrides can use rowids).
/// A field named like the table alias takes precedence in to_json, so the
/// alias must be reserved to ensure all attributes enter the signature.
pub(super) fn signature(
    db: &Database,
    table: &str,
    geometry: &str,
) -> Result<String, SessionError> {
    let t = quote_ident(table);
    let g = quote_ident(geometry);
    let blocks = rows(
        db,
        &format!(
            "SELECT sha256(string_agg(sha256(CAST(to_json(__carto_refresh_row) AS VARCHAR) \
             || coalesce(hex(ST_AsWKB(__carto_refresh_row.{g})), '')), '' \
             ORDER BY __carto_refresh_row.rowid)) AS digest \
             FROM {t} AS __carto_refresh_row GROUP BY __carto_refresh_row.rowid // 512 \
             ORDER BY __carto_refresh_row.rowid // 512"
        ),
    )?;
    Ok(sha256_hex(&serde_json::to_vec(&blocks)?))
}

/// Local, bounded previews for comparing saved versions, excluded from
/// the Assistant's source summary and the job record.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RefreshRecord {
    pub key: String,
    pub previous_geometry: Option<String>,
    pub current_geometry: Option<String>,
    pub previous_label: Option<LabelOverride>,
    pub current_label: Option<LabelOverride>,
}

pub(super) fn records(
    db: &Database,
    live: &Live,
    candidate: &str,
    preview: &RefreshPreview,
    labels: &BTreeMap<i64, LabelOverride>,
) -> Result<Vec<RefreshRecord>, SessionError> {
    let ids = override_keys(db, live)?;
    let mut keys = BTreeSet::new();
    for key in preview
        .analysis
        .conflicts
        .iter()
        .map(|c| &c.key)
        .chain(ids.values().flatten())
        .chain(preview.changed.iter().map(|c| &c.key))
        .chain(&preview.added)
        .chain(&preview.removed)
    {
        keys.insert(key.as_str());
        if keys.len() == LISTED {
            break;
        }
    }
    if keys.is_empty() {
        return Ok(Vec::new());
    }
    let list = keys.into_iter().map(literal).collect::<Vec<_>>().join(",");
    let k = quote_ident(&live.key.column);
    let g = quote_ident(&live.geometry_column);
    let version = |table: &str| {
        format!(
            "SELECT CAST({k} AS VARCHAR) AS id_key, rowid AS rid,
         CASE WHEN length(ST_AsText({g}))>512 THEN left(ST_AsText({g}),512)||'…'
         ELSE ST_AsText({g}) END AS shape
         FROM {} WHERE CAST({k} AS VARCHAR) IN ({list})
         QUALIFY count(*) OVER (PARTITION BY CAST({k} AS VARCHAR))=1",
            quote_ident(table)
        )
    };
    let sql = format!("WITH old AS ({}), fresh AS ({})
        SELECT coalesce(old.id_key,fresh.id_key) AS id_key,
        old.rid AS old_row, fresh.rid AS new_row, old.shape AS old_geometry, fresh.shape AS new_geometry
        FROM old FULL OUTER JOIN fresh ON old.id_key=fresh.id_key ORDER BY 1",version(&live.table),version(candidate));
    Ok(rows(db, &sql)?
        .into_iter()
        .map(|r| RefreshRecord {
            key: r["id_key"].as_str().unwrap_or_default().into(),
            previous_geometry: r["old_geometry"].as_str().map(str::to_owned),
            current_geometry: r["new_geometry"].as_str().map(str::to_owned),
            previous_label: r["old_row"]
                .as_i64()
                .and_then(|id| live.label_overrides.get(&id).cloned()),
            current_label: r["new_row"]
                .as_i64()
                .and_then(|id| labels.get(&id).cloned()),
        })
        .collect())
}

#[test]
fn refresh_signature_covers_every_field_even_when_src_is_null() {
    let db = Database::open_in_memory().unwrap();
    db.execute_batch("CREATE TABLE input AS SELECT NULL::VARCHAR AS src, 1 AS population, ST_Point(1, 2) AS geom").unwrap();
    let before = signature(&db, "input", "geom").unwrap();
    db.execute_batch("UPDATE input SET population = 2").unwrap();
    assert_ne!(signature(&db, "input", "geom").unwrap(), before);
}
