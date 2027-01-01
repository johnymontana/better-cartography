//! Per-field three-way comparison on unique provider identities. Analysis
//! and publication use the same SQL equality, including NULLs and WKB.
use super::*;

const MAX_CONFLICTS: usize = 128;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RefreshResolution {
    pub key: String,
    pub column: String,
    pub choice: EditPolicy,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RefreshApproval {
    pub review_id: String,
    #[serde(default)]
    pub decisions: Vec<RefreshResolution>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RefreshConflict {
    pub key: String,
    pub column: String,
    pub base: serde_json::Value,
    pub live: serde_json::Value,
    pub candidate: serde_json::Value,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RefreshFieldDelta {
    pub column: String,
    pub local: u64,
    pub upstream: u64,
    pub conflicts: u64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RefreshAnalysis {
    pub review_id: String,
    pub has_baseline: bool,
    pub fields: Vec<RefreshFieldDelta>,
    pub conflicts: Vec<RefreshConflict>,
    pub conflict_count: u64,
    /// Keys unique in the provider baseline and now repeated. No claim
    /// about lineage can be made when a provider assigns new keys.
    pub split_keys: Vec<String>,
    pub warnings: Vec<String>,
    pub from_licence: carto_catalog::Licence,
    pub to_licence: carto_catalog::Licence,
    pub from_area: Option<carto_catalog::GeographicBounds>,
    pub to_area: Option<carto_catalog::GeographicBounds>,
}

impl RefreshAnalysis {
    pub fn requires_review(&self) -> bool {
        self.conflict_count != 0 || !self.warnings.is_empty()
    }

    pub(super) fn validate(&self, review: Option<&RefreshApproval>) -> Result<(), SessionError> {
        let Some(review) = review else {
            if !self.requires_review() {
                return Ok(());
            }
            return Err(problem(
                "/review",
                "review_required",
                "Review the current comparison and confirm its review ID before applying.",
            ));
        };
        if review.review_id != self.review_id {
            return Err(problem(
                "/review/review_id",
                "stale_preview",
                "The provider data, document, terms or review changed. Preview again.",
            ));
        }
        let expected: BTreeSet<_> = self.conflicts.iter().map(|c| (&c.key, &c.column)).collect();
        let actual: BTreeSet<_> = review
            .decisions
            .iter()
            .map(|c| (&c.key, &c.column))
            .collect();
        if actual != expected
            || actual.len() != review.decisions.len()
            || actual.len() as u64 != self.conflict_count
        {
            return Err(problem(
                "/review/decisions",
                "unresolved",
                "Choose one value for every conflicting field. Unknown or duplicate choices are refused.",
            ));
        }
        Ok(())
    }
}

/// Bound both the three-way conflict and the ordinary change list in DuckDB.
/// Keep a recognizable prefix (32 scalars use at most 128 UTF-8 bytes) and
/// reserve the marker so a short literal cannot mimic a truncated value.
/// The JSON branches preserve the original types in the change list.
pub(super) fn preview_value(raw: &str) -> String {
    let text = format!("CAST({raw} AS VARCHAR)");
    format!(
        "CASE WHEN strlen({text}) > 256 OR starts_with({text}, '[Preview · ') \
         THEN to_json('[Preview · ' || strlen({text}) || ' bytes] ' || left({text}, 32) \
                      || '… [SHA-256 ' || sha256({text}) || ']') \
         ELSE to_json({raw}) END"
    )
}

#[test]
fn refresh_preview_values_bound_utf8_and_preserve_short_types() {
    let db = Database::open_in_memory().unwrap();
    let value = |raw: &str| {
        rows(&db, &format!("SELECT {} AS v", preview_value(raw))).unwrap()[0]["v"].clone()
    };
    assert_eq!(value("NULL::VARCHAR"), serde_json::Value::Null);
    assert_eq!(value("42"), 42);
    assert_eq!(value("repeat('é', 128)"), "é".repeat(128));
    let long = value("repeat('é', 129)");
    let marker = long.as_str().unwrap();
    assert!(marker.starts_with("[Preview · 258 bytes] é"));
    assert_eq!(marker.matches('é').count(), 32);
    assert!(value("repeat('🌍', 80)").as_str().unwrap().len() <= 256);
    assert_ne!(value(&literal(marker)), long);
}

struct Field {
    name: String,
    incoming: String,
    geometry: bool,
}
impl Field {
    fn sql(&self, alias: &str, candidate: bool) -> String {
        let name = quote_ident(if candidate {
            &self.incoming
        } else {
            &self.name
        });
        if self.geometry {
            format!("ST_AsWKB({alias}.{name})")
        } else {
            format!("{alias}.{name}")
        }
    }
    fn value(&self, alias: &str, candidate: bool) -> String {
        let raw = self.sql(alias, candidate);
        if self.geometry {
            // Never expose coordinates as a job diagnostic. A digest
            // identifies each shape while the table keeps the geometry.
            format!("sha256(hex({raw}))")
        } else {
            preview_value(&format!("CAST({raw} AS VARCHAR)"))
        }
    }
    fn local(&self) -> String {
        format!(
            "({} IS DISTINCT FROM {})",
            self.sql("lu", false),
            self.sql("bu", false)
        )
    }
    fn upstream(&self) -> String {
        format!(
            "({} IS DISTINCT FROM {})",
            self.sql("cu", true),
            self.sql("bu", false)
        )
    }
    fn conflict(&self) -> String {
        format!(
            "({} AND {} AND {} IS DISTINCT FROM {})",
            self.local(),
            self.upstream(),
            self.sql("lu", false),
            self.sql("cu", true)
        )
    }
}

fn unique_base(live: &Live) -> String {
    unique_rows(
        &baseline::base(&live.table, &live.snapshot),
        &live.key.column,
    )
}

/// Compare original, local and incoming columns, normalized to the
/// document's stable names. A provider rename does not rewrite style SQL.
pub(super) fn analyze(
    db: &Database,
    live: &Live,
    incoming: &SourceSnapshot,
    comparison: &Comparison,
    document_id: carto_core::DocumentId,
    revision: u64,
    blockers: &mut Vec<RefreshBlocker>,
) -> Result<(RefreshAnalysis, Vec<String>), SessionError> {
    let original = baseline::base(&live.table, &live.snapshot);
    let has_baseline = baseline::present(db, &original)?;
    let mut analysis = RefreshAnalysis {
        review_id: String::new(),
        has_baseline,
        fields: vec![],
        conflicts: vec![],
        conflict_count: 0,
        split_keys: vec![],
        warnings: vec![],
        from_licence: live.snapshot.licence.clone(),
        to_licence: incoming.licence.clone(),
        from_area: live.snapshot.delivered_area,
        to_area: incoming.delivered_area,
    };
    let counts = &comparison.counts;
    if !has_baseline {
        analysis.warnings.push("The original provider rows are unavailable. Local edit history is uncertain. Review every changed row before replacing it.".into());
    }
    if counts.ambiguous > 0 || counts.unkeyed_live + counts.unkeyed_candidate > 0 {
        analysis.warnings.push("Duplicate and missing IDs cannot be matched. Their incoming rows replace local rows without transferring edits.".into());
    }
    if !comparison.label_overrides.lost.is_empty() {
        analysis.warnings.push("Some label overrides have no unique destination. They remain only on the previous version.".into());
    }
    if incoming.licence != live.snapshot.licence
        || incoming.attribution != live.snapshot.attribution
    {
        analysis
            .warnings
            .push("Terms or credit changed. Review the new conditions before applying.".into());
    }
    if incoming.feature_key.as_ref().map(|k| &k.column) != Some(&live.key.column) {
        blockers.push(RefreshBlocker {
            code: "key_changed".into(),
            reason: "The new edition has a different feature key. Review it as a separate source."
                .into(),
        });
    }
    let mappings = &comparison.schema.mapping;
    if mappings
        .iter()
        .any(|m| m.kind == "dropped" || m.kind == "renamed")
    {
        analysis.warnings.push("Review proposed column renames and dropped fields. Unmapped values remain only in the previous version.".into());
    }
    if mappings.iter().any(|m| m.kind == "type_changed") {
        blockers.push(RefreshBlocker{code:"type_changed".into(),reason:"A field changed type. Review style and label bindings before importing it separately.".into()});
    }
    let candidate = &comparison.candidate_table;
    let key = &live.key.column;
    let mut local_keys = vec![];
    if has_baseline && blockers.is_empty() {
        let k = quote_ident(key);
        let old = quote_ident(&original);
        let current = quote_ident(&live.table);
        let next = quote_ident(candidate);
        // Capture preserves working row order. Verify identity at each
        // position, including NULLs. A set comparison misses CASE edits
        // that permute IDs and bind an update to a different feature.
        // Position never matches an incoming row to a provider row.
        let keys_changed = rows(
            db,
            &format!(
                "SELECT 1 FROM
            (SELECT row_number() OVER (ORDER BY rowid) AS pos, {k} AS identity_key FROM {old}) b
            FULL OUTER JOIN
            (SELECT row_number() OVER (ORDER BY rowid) AS pos, {k} AS identity_key FROM {current}) l
            ON b.pos=l.pos
            WHERE b.pos IS NULL OR l.pos IS NULL OR b.identity_key IS DISTINCT FROM l.identity_key
            LIMIT 1"
            ),
        )?;
        if !keys_changed.is_empty() {
            blockers.push(RefreshBlocker{code:"local_identity_changed".into(),reason:"Local feature IDs or rows changed. Restore the original identities or keep the versions separate.".into()});
        }
        analysis.split_keys=rows(db,&format!(
            "SELECT CAST({k} AS VARCHAR) AS id FROM {next} WHERE {k} IS NOT NULL AND {k} IN (SELECT {k} FROM {old} GROUP BY 1 HAVING count(*)=1) GROUP BY 1 HAVING count(*)>1 ORDER BY 1 LIMIT {LISTED}"
        ))?.into_iter().filter_map(|v|v["id"].as_str().map(str::to_owned)).collect();
        let base_columns = db.describe(&original)?;
        let mut fields: Vec<Field> = mappings
            .iter()
            .filter_map(|m| {
                let to = m.to.as_ref()?;
                (m.from != *key
                    && base_columns
                        .iter()
                        .any(|b| b.name == m.from && b.data_type == m.data_type_from))
                .then(|| Field {
                    name: m.from.clone(),
                    incoming: to.clone(),
                    geometry: false,
                })
            })
            .collect();
        if fields.len()
            != mappings
                .iter()
                .filter(|m| m.to.is_some() && m.from != *key)
                .count()
        {
            blockers.push(RefreshBlocker{code:"local_schema_changed".into(),reason:"A mapped field lacks a compatible original. Keep these versions separate until its identity is resolved.".into()});
        }
        fields.push(Field {
            name: live.geometry_column.clone(),
            incoming: comparison.candidate_geometry.clone(),
            geometry: true,
        });
        let with = format!(
            "{}, bu AS ({})",
            with_unique(&live.table, candidate, key),
            unique_base(live)
        );
        let joined = "FROM lu JOIN cu ON lu.__carto_refresh_key=cu.__carto_refresh_key JOIN bu ON lu.__carto_refresh_key=bu.__carto_refresh_key";
        let metrics=fields.iter().enumerate().map(|(i,f)|
            format!("count(*) FILTER(WHERE {}) AS l{i}, count(*) FILTER(WHERE {}) AS u{i}, count(*) FILTER(WHERE {}) AS c{i}",f.local(),f.upstream(),f.conflict())
        ).collect::<Vec<_>>().join(", ");
        let stats = rows(db, &format!("{with} SELECT {metrics} {joined}"))?
            .pop()
            .unwrap_or_default();
        for (i, f) in fields.iter().enumerate() {
            let local = u64_of(&stats[format!("l{i}")]);
            let upstream = u64_of(&stats[format!("u{i}")]);
            let conflicts = u64_of(&stats[format!("c{i}")]);
            if local == 0 && upstream == 0 {
                continue;
            }
            analysis.fields.push(RefreshFieldDelta {
                column: f.name.clone(),
                local,
                upstream,
                conflicts,
            });
            analysis.conflict_count += conflicts;
            let room = MAX_CONFLICTS - analysis.conflicts.len();
            if conflicts == 0 || room == 0 {
                continue;
            }
            let examples = rows(
                db,
                &format!(
                    "{with} SELECT lu.__carto_refresh_key AS id, {} AS original, {} AS mine, {} AS theirs {joined} WHERE {} ORDER BY 1 LIMIT {room}",
                    f.value("bu", false),
                    f.value("lu", false),
                    f.value("cu", true),
                    f.conflict()
                ),
            )?;
            for row in examples {
                analysis.conflicts.push(RefreshConflict {
                    key: row["id"].as_str().unwrap_or_default().into(),
                    column: f.name.clone(),
                    base: row["original"].clone(),
                    live: row["mine"].clone(),
                    candidate: row["theirs"].clone(),
                });
            }
        }
        if analysis.conflict_count > MAX_CONFLICTS as u64 {
            blockers.push(RefreshBlocker{code:"too_many_conflicts".into(),reason:"More than 128 conflicting fields. Resolve or export local edits first. No unlisted conflict can be applied.".into()});
        }
        let local = fields
            .iter()
            .map(Field::local)
            .collect::<Vec<_>>()
            .join(" OR ");
        if counts.removed>0 && !rows(db,&format!(
            "{with} SELECT 1 FROM lu JOIN bu ON lu.__carto_refresh_key=bu.__carto_refresh_key WHERE ({local}) AND NOT EXISTS(SELECT 1 FROM {next} c WHERE CAST(c.{k} AS VARCHAR)=lu.__carto_refresh_key) LIMIT 1"
        ))?.is_empty(){
            analysis.warnings.push("The provider removed a locally edited feature. Its values remain only in the previous version.".into());
        }
        if analysis.fields.iter().any(|f| f.local != 0) {
            local_keys = rows(
                db,
                &format!(
                    "{with} SELECT lu.__carto_refresh_key AS id {joined} WHERE {local} ORDER BY 1 LIMIT {LISTED}"
                ),
            )?
            .into_iter()
            .filter_map(|v| v["id"].as_str().map(str::to_owned))
            .collect();
        }
    }
    let signatures = [
        baseline::signature(db, &live.table, &live.geometry_column)?,
        baseline::signature(db, candidate, &comparison.candidate_geometry)?,
        if has_baseline {
            baseline::signature(db, &original, &live.geometry_column)?
        } else {
            String::new()
        },
    ];
    // Durable across a CLI re-open. No random job ID, network token or
    // temporary path can supply a review. A local edit changes the digest.
    analysis.review_id = crate::catalog_service::sha256_hex(&serde_json::to_vec(&(
        document_id,
        live.layer_id,
        revision,
        &live.snapshot,
        &live.style,
        &live.label_overrides,
        &live.feature_overrides,
        &incoming.release,
        &incoming.plan_id,
        &incoming.resolved_assets,
        &comparison.schema,
        &analysis,
        signatures,
    ))?);
    Ok((analysis, local_keys))
}

/// Each assignment is independently chosen. Provider-only changes remain
/// untouched. A local-only change travels forward on every refresh, even
/// if a neighbouring field conflict is resolved in favour of the provider.
pub(super) fn merge_sql(
    live: &Live,
    table: &str,
    mapping: &[RefreshColumnMapping],
    decisions: &[RefreshResolution],
) -> String {
    let mut assignments = Vec::new();
    let key = &live.key.column;
    let mut fields = mapping
        .iter()
        .filter(|m| m.to.is_some() && m.from != *key)
        .map(|m| Field {
            name: m.from.clone(),
            incoming: m.from.clone(),
            geometry: false,
        })
        .collect::<Vec<_>>();
    fields.push(Field {
        name: live.geometry_column.clone(),
        incoming: live.geometry_column.clone(),
        geometry: true,
    });
    let mut changes = Vec::new();
    for field in &fields {
        let name = quote_ident(&field.name);
        let mine = decisions
            .iter()
            .filter(|d| d.column == field.name && d.choice == EditPolicy::KeepMine)
            .map(|d| literal(&d.key))
            .collect::<Vec<_>>();
        let explicit = if mine.is_empty() {
            String::new()
        } else {
            format!(" OR lu.__carto_refresh_key IN ({})", mine.join(", "))
        };
        let keep = format!("({} AND NOT {}{explicit})", field.local(), field.upstream());
        changes.push(keep.clone());
        assignments.push(format!(
            "{name}=CASE WHEN {keep} THEN lu.{name} ELSE cu.{name} END"
        ));
    }
    let k = quote_ident(key);
    format!("UPDATE {t} AS cu SET {sets} FROM ({local}) lu JOIN ({original}) bu ON lu.__carto_refresh_key=bu.__carto_refresh_key
        WHERE CAST(cu.{k} AS VARCHAR)=lu.__carto_refresh_key AND cu.{k} IN (SELECT {k} FROM {t} WHERE {k} IS NOT NULL GROUP BY 1 HAVING count(*)=1) AND ({changed});\n",
        t=quote_ident(table),sets=assignments.join(", "),local=unique_rows(&live.table,key),
        original=unique_base(live),changed=changes.join(" OR "))
}

pub(super) fn kept_keys(
    db: &Database,
    live: &Live,
    table: &str,
    incoming: &SourceSnapshot,
    mapping: &[RefreshColumnMapping],
) -> Result<Vec<String>, SessionError> {
    let mut diff = mapping
        .iter()
        .filter(|m| m.to.is_some() && m.from != live.key.column)
        .map(|m| {
            let c = quote_ident(&m.from);
            format!("cu.{c} IS DISTINCT FROM bu.{c}")
        })
        .collect::<Vec<_>>();
    let g = quote_ident(&live.geometry_column);
    diff.push(format!(
        "ST_AsWKB(cu.{g}) IS DISTINCT FROM ST_AsWKB(bu.{g})"
    ));
    let query = format!(
        "SELECT cu.__carto_refresh_key AS id FROM ({}) cu JOIN ({}) bu ON cu.__carto_refresh_key=bu.__carto_refresh_key WHERE {} ORDER BY 1",
        unique_rows(table, &live.key.column),
        unique_rows(&baseline::base(table, incoming), &live.key.column),
        diff.join(" OR ")
    );
    Ok(rows(db, &query)?
        .into_iter()
        .filter_map(|v| v["id"].as_str().map(str::to_owned))
        .collect())
}
