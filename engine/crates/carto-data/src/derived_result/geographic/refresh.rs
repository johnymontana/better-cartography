use super::*;
use carto_core::geographic_fork::{IncomingGeography, table};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum ResolveGeography {
    KeepLocal,
    UseIncoming,
}

pub(super) fn evidence_keys(fork: &GeographicFork) -> Result<String, DataError> {
    let mut keys = std::collections::BTreeSet::new();
    for record in fork.lookout_records.values() {
        keys.extend(record.original_records.keys());
        for review in &record.reconciliations {
            keys.extend(review.previous_records.keys());
            keys.extend(review.incoming_records.keys());
        }
    }
    serde_json::to_string(&keys).map_err(invalid)
}

/// One row per original identifier. A split or merge can have several local descendants;
/// they are never reassigned to an incoming record by name, coordinates or position.
pub(super) fn comparison_sql(
    fork: &GeographicFork,
    base: &str,
    current: &str,
    incoming: &str,
    fields: &[DerivedField],
) -> String {
    let key = quote_ident(&fork.key_column);
    let sig = row_digest(fields, &fork.geometry_column);
    let id = fork.layer_id;
    format!("WITH base_records AS (SELECT {key}::VARCHAR k, {sig} sig FROM {base}),
      incoming_records AS (SELECT {key}::VARCHAR k,{sig} sig FROM {incoming}),
      local_records AS (SELECT {LOCAL_ID} fid,{sig} sig,unnest({SOURCE_KEYS}::JSON::VARCHAR[]) k FROM {current}),
      relatives AS (SELECT k,count(*) n,min(fid) fid,min(sig) sig FROM local_records GROUP BY k),
      source_diff AS (SELECT coalesce(b.k,i.k) k,b.sig base_sig,i.sig incoming_sig FROM base_records b FULL JOIN incoming_records i ON b.k=i.k)
      SELECT d.k,d.base_sig,d.incoming_sig,coalesce(r.n,0) relatives,r.fid,
        CASE WHEN d.base_sig IS NOT DISTINCT FROM d.incoming_sig THEN 'unchanged'
             WHEN d.k IN (SELECT unnest(?1::JSON::VARCHAR[])) THEN 'conflict'
             WHEN d.base_sig IS NULL AND r.k IS NULL THEN 'use_incoming'
             WHEN d.incoming_sig IS NULL AND r.k IS NULL THEN 'converged'
             WHEN r.n=1 AND r.fid='site-'||system.main.sha256('{id}:'||d.k) AND r.sig=d.incoming_sig THEN 'converged'
             WHEN r.n=1 AND r.fid='site-'||system.main.sha256('{id}:'||d.k) AND r.sig=d.base_sig THEN 'use_incoming'
             ELSE 'conflict' END resolution,
        coalesce(r.n=1 AND r.fid='site-'||system.main.sha256('{id}:'||d.k),false) ordinary
        FROM source_diff d LEFT JOIN relatives r ON r.k=d.k")
}
fn compare(
    db: &Database,
    fork: &GeographicFork,
    base: &str,
    current: &str,
    incoming: &str,
    fields: &[DerivedField],
) -> Result<(), DataError> {
    let query = comparison_sql(fork, base, current, incoming, fields);
    db.conn().execute(
        &format!("CREATE TEMP TABLE __carto_geo_compare AS {query}"),
        [evidence_keys(fork)?],
    )?;
    Ok(())
}
pub(super) fn next(
    db: Database,
    fork: &GeographicFork,
    run: Uuid,
    signature: String,
) -> Result<ForkStage, DataError> {
    let mut f = fork.clone();
    if f.applied.len() >= 4096 || f.applied.insert(run, signature).is_some() || run.is_nil() {
        return Err(invalid("Invalid or reused geographic operation."));
    }
    ForkStage::begin(db, f)
}
pub(super) fn copy_digest(
    db: &Database,
    source: &str,
    fields: &[DerivedField],
    fork: &GeographicFork,
    control: &TerrainReadControl,
) -> Result<String, DataError> {
    let q = format!(
        "(SELECT {}::VARCHAR AS k,{} AS sig FROM {source}) source_rows",
        quote_ident(&fork.key_column),
        row_digest(fields, &fork.geometry_column)
    );
    hash_ledger(db, &q, fields, &fork.crs.to_auth_string(), control)
}
pub fn prepare_source_comparison(
    db: Database,
    fork: &GeographicFork,
    source_table: &str,
    run: Uuid,
    signature: String,
    control: &TerrainReadControl,
) -> Result<ForkStage, DataError> {
    if fork.incoming.is_some() {
        return Err(invalid(
            "Settle the current source comparison before capturing another.",
        ));
    }
    let mut stage = next(db, fork, run, signature)?;
    let name = table(fork.layer_id, run, true);
    stage.retain_names(&[&name]);
    let incoming = quote_ident(&name);
    let db = &stage.db;
    let _interrupt = InterruptGuard::new(
        db.conn(),
        control.cancellation_token().clone(),
        "geographic-source-compare",
    )
    .map_err(invalid)?;
    let geom = &fork.geometry_column;
    let (original, current) = verified_tables(db, fork, control)?;
    let source = inspect(db, source_table, geom, &fork.key_column)?;
    if source.estimate.fields != original.estimate.fields {
        return Err(invalid(
            "The incoming geographic schema changed. Reconcile fields before comparing values.",
        ));
    }
    let fields = &original.estimate.fields;
    let columns = fields
        .iter()
        .map(|f| quote_ident(&f.name))
        .collect::<Vec<_>>()
        .join(",");
    db.conn().execute_batch(&format!(
        "CREATE TABLE {incoming} AS SELECT {columns} FROM {}",
        source.qualified
    ))?;
    let digest = copy_digest(db, &incoming, fields, fork, control)?;
    compare(db, fork, &original.qualified, &current, &incoming, fields)?;
    let (source_added,source_removed,source_changed,conflicts)=db.conn().query_row("SELECT count(*) FILTER(WHERE base_sig IS NULL),count(*) FILTER(WHERE incoming_sig IS NULL),count(*) FILTER(WHERE base_sig IS NOT NULL AND incoming_sig IS NOT NULL AND base_sig<>incoming_sig),count(*) FILTER(WHERE resolution='conflict') FROM temp.main.__carto_geo_compare",[],
        |r|Ok((r.get(0)?,r.get(1)?,r.get(2)?,r.get(3)?)))?;
    stage.changed_features=db.conn().prepare("SELECT k FROM temp.main.__carto_geo_compare WHERE resolution<>'unchanged' ORDER BY (resolution='conflict') DESC,k LIMIT 64")?.query_map([],|r|r.get(0))?.collect::<Result<_,_>>()?;
    stage.fork.incoming = Some(IncomingGeography {
        generation: run,
        sha256: digest,
        source_added,
        source_removed,
        source_changed,
        conflicts,
    });
    check(control)?;
    Ok(stage)
}
pub fn settle_source_comparison(
    db: Database,
    fork: &GeographicFork,
    run: Uuid,
    signature: String,
    choices: Option<&BTreeMap<String, ResolveGeography>>,
    control: &TerrainReadControl,
) -> Result<ForkStage, DataError> {
    let pending = fork
        .incoming
        .as_ref()
        .ok_or_else(|| invalid("There is no reviewed geographic refresh."))?;
    let mut stage = next(db, fork, run, signature)?;
    stage.fork.incoming = None;
    let Some(choices) = choices else {
        return Ok(stage);
    };
    let geom = &fork.geometry_column;
    let name = table(fork.layer_id, run, false);
    stage.retain_names(&[&name]);
    let new = quote_ident(&name);
    let db = &stage.db;
    let _interrupt = InterruptGuard::new(
        db.conn(),
        control.cancellation_token().clone(),
        "geographic-source-apply",
    )
    .map_err(invalid)?;
    let (base, current) = verified_tables(db, fork, control)?;
    let incoming = inspect(
        db,
        &table(fork.layer_id, pending.generation, true),
        geom,
        &fork.key_column,
    )?;
    let fields = &base.estimate.fields;
    if fields != &incoming.estimate.fields
        || copy_digest(db, &incoming.qualified, fields, fork, control)? != pending.sha256
    {
        return Err(invalid(
            "The reviewed source or frozen base no longer matches its recorded schema and checksum.",
        ));
    }
    compare(
        db,
        fork,
        &base.qualified,
        &current,
        &incoming.qualified,
        fields,
    )?;
    let compare = "temp.main.__carto_geo_compare";
    let conflicts = db.conn().query_row(
        &format!("SELECT count(*) FROM {compare} WHERE resolution='conflict'"),
        [],
        |r| r.get::<_, usize>(0),
    )?;
    if conflicts != choices.len() || choices.len() > 4096 {
        return Err(invalid(
            "Make an explicit choice for every conflicting source key (up to 4,096).",
        ));
    }
    for (key, decision) in choices {
        check(control)?;
        let resolution = match decision {
            ResolveGeography::KeepLocal => "keep_local",
            ResolveGeography::UseIncoming => "use_incoming",
        };
        let count=db.conn().execute(&format!("UPDATE {compare} SET resolution=? WHERE k=? AND resolution='conflict' AND (?='keep_local' OR relatives=0 OR ordinary)"),duckdb::params![resolution,key,resolution])?;
        if count != 1 {
            return Err(invalid(format!(
                "Cannot apply choice for {key}. Keep split/merged descendants or reconcile their geography explicitly."
            )));
        }
    }
    let mut column_names = fields
        .iter()
        .map(|f| quote_ident(&f.name))
        .collect::<Vec<_>>();
    let attrs = column_names.join(",");
    column_names.iter_mut().for_each(|c| c.insert_str(0, "i."));
    let incoming_cols = column_names.join(",");
    let key = quote_ident(&fork.key_column);
    let id = fork.layer_id;
    let stable = format!("'site-'||system.main.sha256('{id}:'||d.k)");
    db.conn().execute_batch(&format!("CREATE TABLE {new} AS FROM {current};
       DELETE FROM {new} WHERE {LOCAL_ID} IN (SELECT fid FROM {compare} WHERE resolution='use_incoming' AND ordinary);
       INSERT INTO {new}(rowid,{LOCAL_ID},{PARENTS},{SOURCE_KEYS},{attrs}) SELECT
          ('0x'||system.main.substr(system.main.sha256({stable}),1,13))::BIGINT,{stable},'[]',system.main.to_json([d.k])::VARCHAR,{incoming_cols}
          FROM {} i JOIN {compare} d ON d.k=i.{key}::VARCHAR WHERE d.resolution='use_incoming'",incoming.qualified))?;
    stage.fork.base_generation = pending.generation;
    stage.fork.base_sha256 = pending.sha256.clone();
    stage.fork.generation = run;
    stage.finish(fields, control)?;
    Ok(stage)
}
