//! Curatorial edits use the same immutable geographic generation, with citations and location
//! review published together. Inspect actual per-source rows before accepting a refresh.
use super::*;
use carto_core::lookout_evidence::{
    CoordinateCorrection, CuratedLookout, EvidenceReason, LookoutRecord, SourceReconciliation,
};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct CorrectLookoutLocation {
    pub source_xy: [f64; 2],
    pub evidence: EvidenceReason,
}
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct LookoutUpdate {
    pub feature_id: String,
    pub record: LookoutRecord,
    pub correction: Option<CorrectLookoutLocation>,
    pub reconcile_source: Option<EvidenceReason>,
}

fn validate_observer_xy(crs: &carto_core::Crs, xy: [f64; 2]) -> Result<(), DataError> {
    let sr = crate::vector::quiet_spatial_ref(&crs.to_auth_string())
        .ok_or_else(|| invalid("Choose a recognized geographic or projected source CRS."))?;
    if !xy.iter().all(|v| v.is_finite()) || !(sr.is_geographic() || sr.is_projected()) {
        return Err(invalid(
            "Enter finite coordinates in a geographic or projected source CRS.",
        ));
    }
    if sr.is_geographic() {
        // OGR point data use traditional X/Y order. Geographic CRSs can use degrees,
        // radians or grads; compare in radians before writing the source point.
        let unit = sr.angular_units();
        let [lon, lat] = xy.map(|v| v.abs() * unit);
        if !unit.is_finite()
            || unit <= 0.0
            || lon > std::f64::consts::PI + 4.0 * f64::EPSILON
            || lat > std::f64::consts::FRAC_PI_2 + 4.0 * f64::EPSILON
        {
            return Err(invalid(
                "The longitude or latitude is outside the source CRS angular domain.",
            ));
        }
    }
    Ok(())
}

pub fn prepare_lookout_update(
    db: Database,
    fork: &GeographicFork,
    run: Uuid,
    signature: String,
    update: &LookoutUpdate,
    control: &TerrainReadControl,
) -> Result<ForkStage, DataError> {
    update.record.validate().map_err(invalid)?;
    if fork.incoming.is_some() {
        return Err(invalid(
            "Resolve the pending geographic source comparison before editing evidence.",
        ));
    }
    let feature = &update.feature_id;
    let mut stage = if let Some(c) = &update.correction {
        c.evidence.validate(&update.record).map_err(invalid)?;
        validate_observer_xy(&fork.crs, c.source_xy)?;
        prepare_edit(
            db,
            fork,
            run,
            signature,
            &FeatureEdit::Geometry {
                feature: feature.clone(),
                edit: GeographicEdit::MoveVertex {
                    path: Default::default(),
                    vertex: 0,
                    xy: c.source_xy,
                },
            },
            control,
        )?
    } else {
        refresh::next(db, fork, run, signature)?
    };
    let db = &stage.db;
    let _interrupt = InterruptGuard::new(
        db.conn(),
        control.cancellation_token().clone(),
        "lookout-record-edit",
    )
    .map_err(invalid)?;
    let (base, current) = verified_tables(db, fork, control)?;
    let geom = quote_ident(&fork.geometry_column);
    let geom_query = |table: &str| {
        format!(
            "SELECT system.main.ST_GeometryType({geom})::VARCHAR,system.main.ST_AsText({geom}),{SOURCE_KEYS} FROM {table} WHERE {LOCAL_ID}=?"
        )
    };
    let (kind, old_wkt, keys): (String, String, String) =
        db.conn().query_row(&geom_query(&current), [feature], |r| {
            Ok((r.get(0)?, r.get(1)?, r.get(2)?))
        })?;
    if kind != "POINT" {
        return Err(invalid(
            "Lookout evidence needs one geographic point feature.",
        ));
    }
    let origins: Vec<String> = serde_json::from_str(&keys).map_err(invalid)?;
    let mut hashes = BTreeMap::new();
    for key in &origins {
        if let Some(hash) = source_row_hash(db, fork, &base, key)? {
            hashes.insert(key.clone(), hash);
        }
    }
    let old = fork.lookout_records.get(feature);
    let mut corrections = old.map(|r| r.corrections.clone()).unwrap_or_default();
    let mut reconciliations = old.map(|r| r.reconciliations.clone()).unwrap_or_default();
    if let Some(old) = old {
        if old.record.site_id != update.record.site_id {
            return Err(invalid(
                "A curated site's identifier cannot be reassigned to another physical site.",
            ));
        }
        if old.original_records != hashes {
            let decision=update.reconcile_source.as_ref().ok_or_else(||invalid("The frozen source row changed. Review the original and incoming evidence before reattaching these notes."))?;
            decision.validate(&update.record).map_err(invalid)?;
            reconciliations.push(SourceReconciliation {
                previous_generation: old.original_generation,
                incoming_generation: fork.base_generation,
                previous_records: old.original_records.clone(),
                incoming_records: hashes.clone(),
                decision: decision.clone(),
            });
        } else if update.reconcile_source.is_some() {
            return Err(invalid(
                "The original source has no changed evidence binding to reconcile.",
            ));
        }
        // A historical reference must continue to point to the same source, including
        // when editing other records in the same geographic detail panel.
        for citation in corrections.iter().map(|c| &c.citation_id).chain(
            reconciliations
                .iter()
                .take(old.reconciliations.len())
                .map(|r| &r.decision.citation_id),
        ) {
            if old.record.citations.get(citation) != update.record.citations.get(citation) {
                return Err(invalid(
                    "Keep the citation attached to earlier coordinate and reconciliation decisions. Add a new citation for new evidence.",
                ));
            }
        }
    } else if update.reconcile_source.is_some() {
        return Err(invalid("This is a new evidence binding."));
    }
    if let Some(c) = &update.correction {
        let new_wkt: String = db.conn().query_row(
            &geom_query(&quote_ident(&stage.fork.current_table())),
            [feature],
            |r| r.get(1),
        )?;
        if new_wkt == old_wkt {
            return Err(invalid("The revised point has the same coordinates."));
        }
        corrections.push(CoordinateCorrection {
            previous_geometry_wkt: old_wkt,
            corrected_geometry_wkt: new_wkt,
            reason: c.evidence.reason.clone(),
            citation_id: c.evidence.citation_id.clone(),
        });
    }
    if corrections.len() > 128 || reconciliations.len() > 128 {
        return Err(invalid(
            "The geographic decision history reached its 128-entry limit.",
        ));
    }
    let entry = CuratedLookout {
        record: update.record.clone(),
        original_generation: old
            .filter(|r| r.original_records == hashes)
            .map_or(fork.base_generation, |r| r.original_generation),
        original_records: hashes,
        corrections,
        reconciliations,
    };
    if old == Some(&entry) {
        return Err(invalid(
            "The proposed record has no changed evidence or coordinates.",
        ));
    }
    stage.fork.lookout_records.insert(feature.clone(), entry);
    stage.changed_features = vec![feature.clone()];
    check(control)?;
    Ok(stage)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum LookoutFilter {
    All,
    MissingEvidence,
    PossibleContradiction,
    DuplicateCandidate,
    SourceChanged,
}

pub(super) fn source_row_hash(
    db: &Database,
    fork: &GeographicFork,
    base: &SourceFacts,
    key: &str,
) -> Result<Option<String>, DataError> {
    let sql = format!(
        "SELECT {} FROM {} WHERE {}::VARCHAR=?",
        row_digest(&base.estimate.fields, &fork.geometry_column),
        base.qualified,
        quote_ident(&fork.key_column)
    );
    let mut stmt = db.conn().prepare(&sql)?;
    let mut rows = stmt.query([key])?;
    Ok(rows.next()?.map(|r| r.get(0)).transpose()?)
}

pub(super) fn lookout_binding_matches(
    db: &Database,
    fork: &GeographicFork,
    base: &SourceFacts,
    entry: &CuratedLookout,
    keys: &[String],
) -> Result<bool, DataError> {
    let mut present = 0;
    for key in keys {
        let hash = source_row_hash(db, fork, base, key)?;
        if hash.as_ref() != entry.original_records.get(key) {
            return Ok(false);
        }
        present += usize::from(hash.is_some());
    }
    Ok(present == entry.original_records.len())
}

pub(super) fn evidence_flags(evidence: Option<&CuratedLookout>) -> Vec<LookoutFilter> {
    use carto_core::lookout_evidence::{HeightReference, OperationalStatus};
    let Some(entry) = evidence else {
        return vec![LookoutFilter::MissingEvidence];
    };
    let record = &entry.record;
    let mut flags = Vec::new();
    if record.citations.is_empty()
        || !record.episodes.values().any(|e| {
            e.status != OperationalStatus::Unknown
                && (e.observed_on.is_some()
                    || e.first_operated.is_some()
                    || e.last_operated.is_some())
        })
        || !record.heights.values().any(|h| {
            h.value.is_some()
                && h.unit.metres_per_unit().is_some()
                && h.reference != HeightReference::Unknown
        })
    {
        flags.push(LookoutFilter::MissingEvidence);
    }
    if record.duplicate_candidate_of.is_some() {
        flags.push(LookoutFilter::DuplicateCandidate);
    }
    if record.episodes.values().enumerate().any(|(i, a)| {
        record
            .episodes
            .values()
            .skip(i + 1)
            .any(|b| a.possibly_contradicts(b))
    }) || record.heights.values().enumerate().any(|(i, a)| {
        record.heights.values().skip(i + 1).any(|b| {
            if a.reference == HeightReference::Unknown
                || a.reference != b.reference
                || a.structure_id != b.structure_id
                || a.episode_id != b.episode_id
            {
                return false;
            }
            let metres = |h: &carto_core::lookout_evidence::LookoutHeight| {
                Some(h.value.as_ref()?.parse::<f64>().ok()? * h.unit.metres_per_unit()?)
            };
            matches!((metres(a),metres(b)), (Some(x),Some(y)) if (x-y).abs()>1e-6)
        })
    }) {
        flags.push(LookoutFilter::PossibleContradiction);
    }
    flags
}

pub(super) fn lookout_queue(
    db: &Database,
    fork: &GeographicFork,
    base: &SourceFacts,
    current: &str,
    filter: LookoutFilter,
    after: Option<&str>,
    control: &TerrainReadControl,
) -> Result<GeographicPage, DataError> {
    let geom = quote_ident(&fork.geometry_column);
    let stored_ids =
        serde_json::to_string(&fork.lookout_records.keys().collect::<Vec<_>>()).map_err(invalid)?;
    let sql=format!("WITH saved AS (SELECT unnest(?1::JSON::VARCHAR[]) AS fid),
        points AS (SELECT {LOCAL_ID} fid,{SOURCE_KEYS} origins FROM {current} WHERE {geom} IS NULL OR system.main.ST_GeometryType({geom})='POINT')
        SELECT coalesce(points.fid,saved.fid) AS id,points.origins FROM points FULL JOIN saved USING(fid)
        WHERE ?2::VARCHAR IS NULL OR coalesce(points.fid,saved.fid)>?2 ORDER BY id");
    let mut stmt = db.conn().prepare(&sql)?;
    let mut rows = stmt.query(duckdb::params![stored_ids, after])?;
    let mut ids = Vec::new();
    let mut next = None;
    while let Some(row) = rows.next()? {
        check(control)?;
        let id: String = row.get(0)?;
        let entry = fork.lookout_records.get(&id);
        let include = match filter {
            LookoutFilter::All => true,
            LookoutFilter::SourceChanged => match (entry, row.get::<_, Option<String>>(1)?) {
                (Some(e), Some(origins)) => !lookout_binding_matches(
                    db,
                    fork,
                    base,
                    e,
                    &serde_json::from_str::<Vec<String>>(&origins).map_err(invalid)?,
                )?,
                (Some(_), None) => true,
                _ => false,
            },
            _ => evidence_flags(entry).contains(&filter),
        };
        if include {
            if ids.len() == 50 {
                next = ids.last().cloned();
                break;
            }
            ids.push(id);
        }
    }
    Ok(GeographicPage::Ids { ids, next })
}

#[cfg(test)]
mod tests {
    use super::*;
    use carto_core::{Crs, lookout_evidence::OperatingEpisode};
    use serde_json::json;

    #[test]
    fn geographic_domains_use_the_source_angular_unit_and_preserve_projected_coordinates() {
        assert!(validate_observer_xy(&Crs::Epsg { code: 4326 }, [-113.0, 999.0]).is_err());
        assert!(validate_observer_xy(&Crs::Epsg { code: 4269 }, [181.0, 60.0]).is_err());
        assert!(validate_observer_xy(&Crs::Epsg { code: 4326 }, [-180.0, 90.0]).is_ok());
        // NTF (Paris) uses grads. Its northern limit is 100 grads.
        assert!(validate_observer_xy(&Crs::Epsg { code: 4807 }, [0.0, 99.0]).is_ok());
        assert!(validate_observer_xy(&Crs::Epsg { code: 4807 }, [0.0, 101.0]).is_err());
        assert!(validate_observer_xy(&Crs::Epsg { code: 32100 }, [242005.0, 492995.0]).is_ok());
    }

    #[test]
    fn queue_compares_observations_and_explicit_intervals_without_inventing_continuity() {
        let year = |v| json!({"year":v,"qualifier":"reported"});
        let mut a: OperatingEpisode = serde_json::from_value(
            json!({"structure_id":"cab","status":"staffed","continuous":true,
            "first_operated":year(1960), "last_operated":year(1970), "citation_id":"a"}),
        )
        .unwrap();
        let b: OperatingEpisode = serde_json::from_value(
            json!({"structure_id":"cab","status":"closed","continuous":true,
            "first_operated":year(1966), "last_operated":year(1966), "citation_id":"b"}),
        )
        .unwrap();
        let mut observed:OperatingEpisode=serde_json::from_value(json!({"structure_id":"cab","status":"unstaffed","continuous":false,
            "observed_on":{"year":1966,"month":7,"day":1,"qualifier":"reported"},"citation_id":"log"})).unwrap();
        assert!(a.possibly_contradicts(&b));
        assert!(a.possibly_contradicts(&observed));
        observed.structure_id = Some("replacement".into());
        assert!(!a.possibly_contradicts(&observed));
        a.continuous = false;
        assert!(!a.possibly_contradicts(&b));
    }
}
