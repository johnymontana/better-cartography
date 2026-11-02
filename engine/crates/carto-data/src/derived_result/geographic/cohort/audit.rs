//! Audit the saved generation, including its original evidence after the live fork changes.
use super::*;
use crate::derived_result::geographic::lookout::{LookoutFilter, evidence_flags};
use carto_core::lookout_evidence::OperationalStatus;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

#[derive(Default, Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct SourceAuditCounts {
    pub included: u64,
    pub excluded: u64,
    pub uncertain: u64,
    pub outside_selection: u64,
    pub no_cited_source: u64,
    pub no_documented_dated_status: u64,
    pub included_without_selected_height: u64,
    pub duplicate_candidates: u64,
    pub potential_contradictions: u64,
    pub sites_with_reconciliations: u64,
    pub sites_with_location_corrections: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct SourceAuditRow {
    pub local_feature_id: String,
    pub site_id: String,
    pub decision: MembershipDecision,
    pub evidence: Option<CuratedLookout>,
    pub outside_selection: bool,
    pub flags: Vec<LookoutFilter>,
    pub height_citation_id: Option<String>,
    pub geometry_wkt: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct SourceAuditPage {
    pub counts: SourceAuditCounts,
    pub rows: Vec<SourceAuditRow>,
    pub next: Option<String>,
}
pub fn read_audit(
    db: Database,
    receipt: &CohortReceipt,
    after: Option<&str>,
    filter: Option<Membership>,
    ctl: &TerrainReadControl,
) -> Result<SourceAuditPage, DataError> {
    verify_saved(&db, receipt, ctl)?;
    let mut stmt = db.conn().prepare(&format!(
        "SELECT local_feature_id,site_id,decision_json,evidence_json,height_citation_id,system.main.ST_AsText(geom)
         FROM {} ORDER BY local_feature_id", quote_ident(&receipt.table())
    ))?;
    let mut result = stmt.query([])?;
    let mut counts = SourceAuditCounts::default();
    let mut rows = Vec::new();
    let mut more = false;
    while let Some(row) = result.next()? {
        check(ctl)?;
        let id: String = row.get(0)?;
        let site: String = row.get(1)?;
        let decision: MembershipDecision =
            serde_json::from_str(&row.get::<_, String>(2)?).map_err(invalid)?;
        let evidence: Option<CuratedLookout> = row
            .get::<_, Option<String>>(3)?
            .as_deref()
            .map(serde_json::from_str)
            .transpose()
            .map_err(invalid)?;
        let height_citation_id: Option<String> = row.get(4)?;
        match decision.membership {
            Membership::Included => counts.included += 1,
            Membership::Excluded => counts.excluded += 1,
            Membership::Uncertain => counts.uncertain += 1,
        }
        let outside = receipt
            .definition
            .selected_features
            .as_ref()
            .is_some_and(|s| !s.contains(&id));
        let mut flags = Vec::new();
        if outside {
            counts.outside_selection += 1;
        } else {
            let record = evidence.as_ref().map(|e| &e.record);
            flags = evidence_flags(evidence.as_ref());
            counts.no_cited_source += u64::from(record.is_none_or(|r| r.citations.is_empty()));
            counts.no_documented_dated_status += u64::from(!record.is_some_and(|r| {
                r.episodes.values().any(|e| {
                    e.status != OperationalStatus::Unknown
                        && (e.observed_on.is_some()
                            || e.first_operated.is_some()
                            || e.last_operated.is_some())
                        && r.citations
                            .get(&e.citation_id)
                            .is_some_and(|c| c.confidence == Confidence::Documented)
                })
            }));
            counts.included_without_selected_height += u64::from(
                decision.membership == Membership::Included && height_citation_id.is_none(),
            );
            counts.duplicate_candidates +=
                u64::from(flags.contains(&LookoutFilter::DuplicateCandidate));
            counts.potential_contradictions +=
                u64::from(flags.contains(&LookoutFilter::PossibleContradiction));
            counts.sites_with_reconciliations += u64::from(
                evidence
                    .as_ref()
                    .is_some_and(|e| !e.reconciliations.is_empty()),
            );
            counts.sites_with_location_corrections +=
                u64::from(evidence.as_ref().is_some_and(|e| !e.corrections.is_empty()));
        }
        if filter.is_some_and(|m| m != decision.membership)
            || after.is_some_and(|key| id.as_str() <= key)
        {
            continue;
        }
        if rows.len() == 25 {
            more = true;
            continue;
        }
        rows.push(SourceAuditRow {
            local_feature_id: id,
            site_id: site,
            decision,
            evidence,
            outside_selection: outside,
            flags,
            height_citation_id,
            geometry_wkt: row.get(5)?,
        });
    }
    if (counts.included, counts.excluded, counts.uncertain)
        != (receipt.included, receipt.excluded, receipt.uncertain)
    {
        return Err(invalid(
            "Saved membership counts differ from the published evidence ledger.",
        ));
    }
    let next = more
        .then(|| rows.last().map(|r| r.local_feature_id.clone()))
        .flatten();
    Ok(SourceAuditPage { counts, rows, next })
}
