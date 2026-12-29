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
        &format!("CREATE TABLE {dest} AS SELECT * FROM {source}"),
    )?;
    Ok(())
}

pub(super) fn present(db: &Database, table: &str) -> Result<bool, SessionError> {
    Ok(!rows(db,&format!("SELECT 1 FROM duckdb_tables() WHERE database_name=current_database() AND schema_name='main' AND table_name={} LIMIT 1",literal(table)))?.is_empty())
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
        &format!("CREATE TABLE {table} AS SELECT {json} AS receipt"),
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
            "SELECT sha256(string_agg(sha256(CAST(to_json(src) AS VARCHAR) || coalesce(hex(ST_AsWKB(src.{g})), '')), '' ORDER BY src.rowid)) AS digest FROM {t} AS src GROUP BY src.rowid // 512 ORDER BY src.rowid // 512"
        ),
    )?;
    Ok(sha256_hex(&serde_json::to_vec(&blocks)?))
}
