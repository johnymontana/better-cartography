//! Prepare the membership ledger in the same transaction that reads the local point
//! geometry. Stable identifiers and arity are checked before any reviewer sees a count.
use super::*;
use carto_core::lookout_evidence::{Confidence, CuratedLookout, LookoutHeight};
use carto_core::visibility::{VisibilitySnapshot, cohorts::*};
use serde::Serialize;
use sha2::{Digest, Sha256};
use std::collections::BTreeSet;

pub fn source_stamp(
    fork: &GeographicFork,
    definition: &CohortDefinition,
) -> Result<String, DataError> {
    let mut h = Sha256::new();
    serde_json::to_writer(
        &mut h,
        &(
            "observer_cohort_source_v1",
            fork.layer_id,
            &fork.local_sha256,
            &fork.base_sha256,
            &fork.crs,
            &fork.incoming,
        ),
    )
    .map_err(invalid)?;
    for (id, e) in &fork.lookout_records {
        if definition
            .selected_features
            .as_ref()
            .is_none_or(|f| f.contains(id))
        {
            serde_json::to_writer(&mut h, &(id, e)).map_err(invalid)?;
        }
    }
    Ok(format!("{:x}", h.finalize()))
}

#[derive(Debug, Clone, serde::Deserialize, Serialize, schemars::JsonSchema)]
pub struct CohortPreviewRow {
    pub local_feature_id: String,
    pub site_id: String,
    pub decision: MembershipDecision,
    pub changed: bool,
}
pub struct CohortTable {
    db: Database,
    table: String,
    committed: bool,
    retained: bool,
}
impl CohortTable {
    pub fn commit(&mut self) -> Result<(), DataError> {
        self.db.conn().execute_batch("COMMIT")?;
        self.committed = true;
        Ok(())
    }
    pub fn retain(&mut self) {
        self.retained = true;
    }
}
impl Drop for CohortTable {
    fn drop(&mut self) {
        if !self.committed {
            let _ = self.db.conn().execute_batch("ROLLBACK");
        } else if !self.retained {
            let _ = self.db.conn().execute_batch(&format!(
                "DROP TABLE IF EXISTS {}",
                quote_ident(&self.table)
            ));
        }
    }
}

/// Only a unique, applicable measurement can be forwarded to the numerical observer.
fn measurement<'a>(
    entry: Option<&'a CuratedLookout>,
    decision: &MembershipDecision,
) -> Option<&'a LookoutHeight> {
    if decision.membership != Membership::Included {
        return None;
    }
    let record = &entry?.record;
    let mut matches = record.heights.values().filter(|h| {
        h.episode_id
            .as_ref()
            .is_none_or(|id| decision.episode_ids.contains(id))
            && h.structure_id
                .as_ref()
                .is_none_or(|id| decision.structure_ids.contains(id))
            && h.value.is_some()
            && record
                .citations
                .get(&h.citation_id)
                .is_some_and(|c| c.confidence == Confidence::Documented)
    });
    let one = matches.next()?;
    matches.next().is_none().then_some(one)
}
fn scalar<T: Serialize>(value: &T) -> Result<String, DataError> {
    serde_json::to_value(value)
        .map_err(invalid)?
        .as_str()
        .map(str::to_owned)
        .ok_or_else(|| invalid("Expected scalar enum"))
}
pub struct PreparedCohort {
    pub stage: CohortTable,
    pub receipt: CohortReceipt,
    pub rows: Vec<CohortPreviewRow>,
    pub removed_ids: Vec<String>,
}
pub struct CohortDestination {
    pub generation: Uuid,
    pub output: LayerId,
    pub source_revision: u64,
}
pub fn prepare_cohort(
    db: Database,
    fork: &GeographicFork,
    definition: &CohortDefinition,
    destination: CohortDestination,
    previous: Option<&CohortReceipt>,
    control: &TerrainReadControl,
) -> Result<PreparedCohort, DataError> {
    let CohortDestination {
        generation,
        output,
        source_revision,
    } = destination;
    definition.validate().map_err(invalid)?;
    if fork.layer_id != definition.source_fork || fork.incoming.is_some() {
        return Err(invalid(
            "Resolve outstanding source comparisons before preparing this scenario.",
        ));
    }
    db.conn().execute_batch("BEGIN TRANSACTION")?;
    let stage = CohortTable {
        db,
        table: carto_core::derived::result_table(generation, "output"),
        committed: false,
        retained: false,
    };
    let db = &stage.db;
    let _interrupt = InterruptGuard::new(
        db.conn(),
        control.cancellation_token().clone(),
        "observer-cohort-membership",
    )
    .map_err(invalid)?;
    let (base, current) = verified_tables(db, fork, control)?;
    if let Some(old) = previous {
        verify_saved(db, old, control)?;
    }
    let geom = quote_ident(&fork.geometry_column);
    let detached =
        serde_json::to_string(&fork.lookout_records.keys().collect::<Vec<_>>()).map_err(invalid)?;
    let ids_sql=format!("WITH annotated AS (SELECT unnest(?::JSON::VARCHAR[]) AS id), points AS
        (SELECT {LOCAL_ID} AS id,{SOURCE_KEYS} origins,system.main.ST_GeometryType({geom})::VARCHAR shape,
         CASE WHEN system.main.ST_GeometryType({geom})::VARCHAR='POINT' THEN system.main.hex(system.main.ST_AsWKB({geom})) END wkb FROM {current})
        SELECT coalesce(points.id,annotated.id) fid,points.origins,points.shape,points.wkb FROM points FULL JOIN annotated USING(id)
        ORDER BY fid LIMIT 50001");
    let feature_rows = {
        let mut stmt = db.conn().prepare(&ids_sql)?;
        stmt.query_map([&detached], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, Option<String>>(1)?,
                r.get::<_, Option<String>>(2)?,
                r.get::<_, Option<String>>(3)?,
            ))
        })?
        .collect::<Result<Vec<_>, _>>()?
    };
    if feature_rows.len() > 50_000 {
        return Err(invalid("Choose a fork with at most 50,000 point records."));
    }
    if feature_rows
        .iter()
        .any(|(_, _, kind, _)| kind.as_deref().is_some_and(|kind| kind != "POINT"))
    {
        return Err(invalid("Observer scenarios require a point layer."));
    }
    let ids: BTreeSet<_> = feature_rows.iter().map(|r| r.0.as_str()).collect();
    if definition
        .selected_features
        .as_ref()
        .is_some_and(|selected| selected.iter().any(|id| !ids.contains(id.as_str())))
    {
        return Err(invalid(
            "The explicit selection contains a feature that no longer exists.",
        ));
    }
    let table = quote_ident(&stage.table);
    db.conn().execute_batch("CREATE TEMP TABLE cohort_rows(membership_id VARCHAR,site_id VARCHAR,local_feature_id VARCHAR,
        membership VARCHAR, reason VARCHAR, episode_id VARCHAR, structure_id VARCHAR, citation_id VARCHAR,
        height_value VARCHAR,height_unit VARCHAR,height_reference VARCHAR,height_citation_id VARCHAR,evidence_sha256 VARCHAR,evidence_json VARCHAR,decision_json VARCHAR)")?;
    let mut counts = [0_u64; 3];
    let mut rows = Vec::new();
    let mut old = BTreeMap::new();
    if let Some(previous) = previous {
        let mut stmt = db.conn().prepare(&format!(
            "SELECT local_feature_id,decision_json,evidence_sha256 FROM {}",
            quote_ident(&previous.table())
        ))?;
        old = stmt
            .query_map([], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    (r.get::<_, String>(1)?, r.get::<_, String>(2)?),
                ))
            })?
            .collect::<Result<BTreeMap<_, _>, _>>()?;
    }
    let mut bytes = 0usize;
    {
        let mut insert = db
            .conn()
            .prepare("INSERT INTO cohort_rows VALUES (?,?,?,?,?,?,?,?,?,?,?,?,?,?,?)")?;
        for (id, origins, _, wkb) in feature_rows {
            check(control)?;
            let entry = fork.lookout_records.get(&id);
            let source_changed = match (entry, origins.as_deref()) {
                (Some(e), Some(keys)) => !lookout_binding_matches(
                    db,
                    fork,
                    &base,
                    e,
                    &serde_json::from_str::<Vec<String>>(keys).map_err(invalid)?,
                )?,
                (Some(_), None) => true,
                _ => false,
            };
            let site = entry.map_or(id.as_str(), |e| e.record.site_id.as_str());
            let decision = definition
                .decide(&id, entry.map(|e| &e.record), source_changed)
                .map_err(invalid)?;
            let height = measurement(entry, &decision);
            let dec_json = serde_json::to_string(&decision).map_err(invalid)?;
            let in_scope = definition
                .selected_features
                .as_ref()
                .is_none_or(|selected| selected.contains(&id));
            let cited = entry.filter(|_| in_scope);
            let evidence_json = cited
                .map(serde_json::to_string)
                .transpose()
                .map_err(invalid)?;
            bytes = bytes.saturating_add(
                dec_json.len()
                    + site.len()
                    + id.len()
                    + evidence_json.as_ref().map_or(0, String::len),
            );
            if bytes > 32 << 20 {
                return Err(invalid("The membership review exceeds its 32 MiB limit."));
            }
            let mut h = Sha256::new();
            serde_json::to_writer(&mut h, &(evidence_json.as_deref(), &wkb)).map_err(invalid)?;
            let evidence_hash = format!("{:x}", h.finalize());
            let changed = old.remove(&id).is_none_or(|(decision, evidence)| {
                decision != dec_json || evidence != evidence_hash
            });
            counts[match decision.membership {
                Membership::Included => 0,
                Membership::Excluded => 1,
                Membership::Uncertain => 2,
            }] += 1;
            // A physical site is counted once. Preserve every contributing citation, structure
            // and episode in decision_json. Only forward a singular ID when one is known.
            fn sole(s: &BTreeSet<String>) -> Option<&str> {
                if s.len() == 1 {
                    s.first().map(String::as_str)
                } else {
                    None
                }
            }
            insert.execute(duckdb::params![
                id,
                site,
                id,
                scalar(&decision.membership)?,
                decision.reason,
                sole(&decision.episode_ids),
                sole(&decision.structure_ids),
                sole(&decision.citation_ids),
                height.and_then(|h| h.value.as_deref()),
                height.map(|h| scalar(&h.unit)).transpose()?,
                height.map(|h| scalar(&h.reference)).transpose()?,
                height.map(|h| h.citation_id.as_str()),
                evidence_hash,
                evidence_json,
                dec_json
            ])?;
            rows.push(CohortPreviewRow {
                local_feature_id: id.clone(),
                site_id: site.into(),
                decision,
                changed,
            });
        }
    }
    let tag = generation.simple();
    db.conn().execute_batch(&format!(
        "CREATE TABLE {table} AS SELECT c.*,p.{geom} AS geom FROM cohort_rows c
        LEFT JOIN {current} p ON c.local_feature_id=p.{LOCAL_ID} ORDER BY c.membership_id;
        CREATE UNIQUE INDEX __carto_cohort_id_{tag} ON {table}(membership_id);
        CREATE INDEX __carto_cohort_geo_{tag} ON {table} USING RTREE(geom)"
    ))?;
    let (_, sha) = inspect_extract_input_on(
        db,
        &stage.table,
        "geom",
        &fork.crs.to_auth_string(),
        "membership_id",
        true,
        control,
    )?;
    let receipt = CohortReceipt {
        version: 1,
        generation,
        source_revision,
        definition: definition.clone(),
        source_sha256: source_stamp(fork, definition)?,
        source_crs: fork.crs.clone(),
        snapshot: VisibilitySnapshot {
            layer_id: output,
            sha256: sha.ok_or_else(|| invalid("Missing cohort fingerprint."))?,
        },
        included: counts[0],
        excluded: counts[1],
        uncertain: counts[2],
    };
    drop(_interrupt);
    Ok(PreparedCohort {
        stage,
        receipt,
        rows,
        removed_ids: old.into_keys().collect(),
    })
}

#[derive(Debug, Clone, Serialize, serde::Deserialize, schemars::JsonSchema)]
pub struct CohortPage {
    pub rows: Vec<CohortPreviewRow>,
    pub next: Option<String>,
}

pub(super) fn verify_saved(
    db: &Database,
    receipt: &CohortReceipt,
    ctl: &TerrainReadControl,
) -> Result<(), DataError> {
    receipt.validate().map_err(invalid)?;
    let (_, sha) = inspect_extract_input_on(
        db,
        &receipt.table(),
        "geom",
        &receipt.source_crs.to_auth_string(),
        "membership_id",
        true,
        ctl,
    )?;
    if sha.as_ref() != Some(&receipt.snapshot.sha256) {
        return Err(invalid(
            "The saved cohort no longer matches its checked membership and point geometry.",
        ));
    }
    let sql = format!("SELECT count(*), count(*) FILTER (WHERE membership='included'),
        count(*) FILTER (WHERE membership='excluded'), count(*) FILTER (WHERE membership='uncertain')
        FROM {}", quote_ident(&receipt.table()));
    let counts: (u64, u64, u64, u64) = db.conn().query_row(&sql, [], |r| {
        Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?))
    })?;
    if counts
        != (
            receipt.included + receipt.excluded + receipt.uncertain,
            receipt.included,
            receipt.excluded,
            receipt.uncertain,
        )
    {
        return Err(invalid(
            "The recorded scenario counts differ from its saved membership ledger.",
        ));
    }
    Ok(())
}

pub fn read_saved(
    db: Database,
    receipt: &CohortReceipt,
    after: Option<String>,
    ctl: &TerrainReadControl,
) -> Result<CohortPage, DataError> {
    db.conn().execute_batch("BEGIN TRANSACTION READ ONLY")?;
    verify_saved(&db, receipt, ctl)?;
    let mut stmt=db.conn().prepare(&format!("SELECT local_feature_id,site_id,decision_json FROM {} WHERE ?1::VARCHAR IS NULL OR local_feature_id>?1 ORDER BY local_feature_id LIMIT 51",quote_ident(&receipt.table())))?;
    let mut data = stmt.query([after])?;
    let mut rows = Vec::new();
    let mut next = None;
    while let Some(r) = data.next()? {
        check(ctl)?;
        if rows.len() == 50 {
            next = rows
                .last()
                .map(|r: &CohortPreviewRow| r.local_feature_id.clone());
            break;
        }
        rows.push(CohortPreviewRow {
            local_feature_id: r.get(0)?,
            site_id: r.get(1)?,
            decision: serde_json::from_str(&r.get::<_, String>(2)?).map_err(invalid)?,
            changed: false,
        });
    }
    Ok(CohortPage { rows, next })
}
