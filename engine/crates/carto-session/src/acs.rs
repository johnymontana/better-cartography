//! An explicit Census-only transfer followed by a private, two-command
//! join and thematic style transaction. Planning never resolves a key.
//! Retain just the current review in memory, never an API URL or raw body.

use crate::{ConnectionProfile, Secret, Session, SessionError, constraint_edits::EditIntent};
pub use carto_catalog::acs::AcsRequest;
use carto_catalog::acs::{self, AcsPlan, Estimate, Record};
use carto_core::{
    LayerSource,
    command::Command,
    thematic::{self, Observation, ThematicClass, ThematicSpec},
};
use carto_data::{
    http,
    join::{CensusJoin, JOIN_SNAPSHOT_PREFIX},
    quote_ident, quote_literal,
};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, BTreeSet},
    path::Path,
    sync::atomic::AtomicBool,
    time::Duration,
};

fn fail(text: &str) -> SessionError {
    SessionError::Other(text.into())
}
const KEY: &str =
    "Connect a Census API key for api.census.gov before requesting estimates. No request was sent.";
const CHANGED: &str = "The document, choices or ACS data changed. Preview this join again.";
const EXAMPLE: &str = "Simulated example · not Census estimates";

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Source {
    Api,
    Example,
}

impl Source {
    fn prefix(self) -> &'static str {
        match self {
            Self::Api => "ACS24_",
            Self::Example => "DEMO24_",
        }
    }
}

// The fixed-width text GEOIDs are recorded after clipping, in feature order.
// An edit to any other field should not invalidate this boundary layer.
const IDENTITY: &str = "Census GEOIDs in boundary order · SHA-256 ";
pub(crate) fn boundary_identity(keys: &[String]) -> String {
    let digest = crate::catalog_service::sha256_hex(keys.join("\n").as_bytes());
    format!("{IDENTITY}{digest}")
}

pub use carto_catalog::acs::{AcsCounts as Counts, AcsStatus as Status, AcsTarget as Target};
#[derive(Clone, Debug, Serialize)]
pub struct Preview {
    pub id: String,
    pub layer_id: String,
    pub plan: AcsPlan,
    pub source: Source,
    pub counts: Counts,
    pub classes: Vec<ThematicClass>,
    pub examples: Vec<Record>,
    pub unmatched: Vec<String>,
    pub blocked: Option<String>,
}

struct Binding {
    document: String,
    revision: u64,
    id: String,
    keys: Vec<String>,
    plan: AcsPlan,
    source: Source,
}

pub(crate) struct Pending {
    binding: Binding,
    records: Vec<Record>,
    preview: Preview,
}

pub struct Fetch {
    binding: Binding,
    key: Option<Secret>,
}

pub struct Response {
    binding: Binding,
    records: Vec<Record>,
}

impl Fetch {
    /// Called only after the host's explicit network consent, outside its lock.
    pub fn run(self) -> Result<Response, SessionError> {
        self.run_cancellable(&AtomicBool::new(false))
    }

    pub fn run_cancellable(self, cancel: &AtomicBool) -> Result<Response, SessionError> {
        if cancel.load(std::sync::atomic::Ordering::Acquire) {
            return Err(SessionError::Cancelled);
        }
        let plan = &self.binding.plan;
        let bytes = if let Some(secret) = self.key {
            // No caller-supplied host, path or query fragment. Census requires
            // the key in the query. Never log the request or transport errors.
            let key = secret.expose();
            if key.is_empty() || key.len() > 128 || !key.bytes().all(|b| b.is_ascii_alphanumeric())
            {
                return Err(fail(KEY));
            }
            let scope = if plan.level == "county" {
                "county:*&in=state:*"
            } else {
                "state:*"
            };
            let url = zeroize::Zeroizing::new(format!(
                "https://{}/data/2024/acs/acs5?get={}&for={scope}&key={key}",
                acs::HOST,
                plan.fields().join(",")
            ));
            let request = http::HttpRequest {
                url: &url,
                range: None,
                if_match: None,
                bearer: None,
                limit: acs::LIMIT,
                timeout: Duration::from_secs(20),
            };
            let response = http::fetch_once(&request, cancel).map_err(|_| {
                fail("ACS retrieval failed or exceeded the 2 MiB limit. Check your connection.")
            })?;
            if response.status != 200 {
                return Err(fail(
                    "Census declined the request. Check your API key and retry later.",
                ));
            }
            response.bytes
        } else {
            acs::EXAMPLE.to_vec()
        };
        let records = acs::parse(plan, &bytes).map_err(|e| fail(&e.to_string()))?;
        Ok(Response {
            binding: self.binding,
            records,
        })
    }
}

impl Session {
    /// Local, credential-free definitions and the last real preview summary,
    /// only while the chosen variables and current document still match.
    pub fn catalog_acs_describe(&self, request: AcsRequest) -> Result<Status, SessionError> {
        let _offline = http::NetworkDenied::enter();
        let plan = acs::plan(request).map_err(|e| fail(&e.to_string()))?;
        let descriptor = self
            .catalog()
            .describe(&plan.request.boundary_id)
            .ok_or_else(|| fail("Choose a listed Census boundary."))?;
        let boundaries: Vec<_> = self
            .list_layers()
            .into_iter()
            .filter_map(|summary| {
                let layer = self.project.layer(Self::parse_id(&summary.id).ok()?)?;
                let LayerSource::Catalog { snapshot } = layer.source.as_ref()? else {
                    return None;
                };
                (snapshot["provider_id"] == "census"
                    && snapshot["dataset_id"] == descriptor.id
                    && snapshot["release"]["id"] == descriptor.release.id)
                    .then_some(Target {
                        layer_id: summary.id,
                        name: descriptor.title.clone(),
                    })
            })
            .collect();
        let connected = self.connected_profile_for(acs::PROFILE).is_some();
        let join = self
            .acs_pending
            .as_ref()
            .filter(|p| {
                p.binding.source == Source::Api
                    && p.binding.plan == plan
                    && p.binding.revision == self.revision()
                    && p.binding.document == self.document_id().to_string()
            })
            .map(|p| p.preview.counts.clone());
        let next = if boundaries.is_empty() {
            "Review and add the matching Census boundaries first."
        } else if boundaries.len() > 1 {
            "Choose one matching boundary layer before previewing."
        } else if !connected {
            KEY
        } else if join.is_none() {
            "Authorize the Census request in Catalog to preview the join. No join counts are available yet."
        } else {
            "Review matched, duplicate and unmatched keys in Catalog before applying."
        };
        Ok(Status {
            plan,
            boundaries,
            connected,
            join,
            next: next.into(),
        })
    }

    fn acs_keys(
        &self,
        id: &str,
        plan: &AcsPlan,
        source: Source,
    ) -> Result<Vec<String>, SessionError> {
        self.require_mutable_vector_data(id)?;
        self.check_unlocked(Self::parse_id(id)?)?;
        let (table, _, _) = self.layer_table(id)?;
        let db = self.db.as_ref().ok_or(SessionError::NoDatabase)?;
        let keys = db.census_geoids(table, plan.level == "county")?;
        let report = self.layer_source(id)?.ok_or_else(|| fail(CHANGED))?;
        let mut identities = report
            .snapshot
            .transformations
            .iter()
            .filter(|s| s.starts_with(IDENTITY));
        let Some(saved) = identities.next() else {
            return Err(fail(
                "This layer has no saved Census GEOID check. Add a fresh copy of the 2024 boundaries for the ACS join.",
            ));
        };
        if saved != &boundary_identity(&keys) || identities.next().is_some() {
            return Err(fail(
                "The Census GEOIDs changed. Undo the edits or add a fresh copy of the boundaries.",
            ));
        }
        let columns = db.describe(table)?;
        for (field, _) in snapshot_fields(plan) {
            let target = format!("{}{field}", source.prefix());
            if columns.iter().any(|c| c.name.eq_ignore_ascii_case(&target)) {
                return Err(fail(&format!(
                    "This layer already has {target}. Undo the earlier join or add a fresh copy of the boundaries."
                )));
            }
        }
        Ok(keys)
    }

    pub fn prepare_acs_fetch(
        &mut self,
        request: AcsRequest,
        id: &str,
        source: Source,
        authorize: bool,
    ) -> Result<Fetch, SessionError> {
        self.acs_pending = None;
        let status = self.catalog_acs_describe(request)?;
        if !status.boundaries.iter().any(|t| t.layer_id == id) {
            return Err(fail(
                "Select the exact 2024 boundary layer. Geography or vintage mismatch needs a reviewed crosswalk.",
            ));
        }
        let plan = status.plan;
        let keys = self.acs_keys(id, &plan, source)?;
        let key = match source {
            Source::Example => {
                if plan.level != "county" || plan.variable.estimate != acs::TOTAL {
                    return Err(fail(
                        "The offline example covers only B01003 county population.",
                    ));
                }
                None
            }
            Source::Api => {
                if !authorize {
                    return Err(fail(
                        "Review and authorize the Census request before sending.",
                    ));
                }
                let profile_id = self
                    .connected_profile_for(acs::PROFILE)
                    .ok_or_else(|| fail(KEY))?;
                let profile = ConnectionProfile {
                    profile_id,
                    provider_profile: acs::PROFILE.into(),
                };
                Some(
                    self.credential_store
                        .as_ref()
                        .ok_or_else(|| fail(KEY))?
                        .resolve_for(&profile, acs::HOST)
                        .map_err(|_| fail(KEY))?,
                )
            }
        };
        Ok(Fetch {
            binding: Binding {
                document: self.document_id().to_string(),
                revision: self.revision(),
                id: id.into(),
                keys,
                plan,
                source,
            },
            key,
        })
    }

    fn validate_acs_binding(&self, b: &Binding) -> Result<(), SessionError> {
        if self.document_id().to_string() != b.document
            || self.revision() != b.revision
            || self.acs_keys(&b.id, &b.plan, b.source)? != b.keys
        {
            return Err(fail(CHANGED));
        }
        Ok(())
    }

    pub fn preview_acs(&mut self, response: Response) -> Result<Preview, SessionError> {
        let Response { binding, records } = response;
        self.validate_acs_binding(&binding)?;
        let preview = review(&binding, &records)?;
        self.acs_pending = Some(Pending {
            binding,
            records,
            preview: preview.clone(),
        });
        Ok(preview)
    }

    pub fn apply_acs(&mut self, review_id: &str) -> Result<Preview, SessionError> {
        let p = self
            .acs_pending
            .take()
            .filter(|p| p.preview.id == review_id)
            .ok_or_else(|| fail(CHANGED))?;
        if let Some(reason) = &p.preview.blocked {
            return Err(fail(reason));
        }
        self.validate_acs_binding(&p.binding)?;
        let b = &p.binding;
        self.terrain_writable()?;
        self.check_style_constraints(&b.id, EditIntent::Capability)?;
        let (table, _, _) = self.layer_table(&b.id)?;
        let prepared = self.prepare_data_publication()?;
        let name = format!("{JOIN_SNAPSHOT_PREFIX}{}", uuid::Uuid::new_v4().as_u128());
        let db = &prepared.database;
        let columns = write_snapshot(db, &name, b, &p.records)?;
        let summary = db.join_summary(table, "GEOID", &name, "GEOID")?;
        if summary.matched != p.preview.counts.matched as i64
            || summary.unmatched_layer_rows != p.preview.counts.unmatched_boundaries as i64
        {
            return Err(fail(CHANGED));
        }
        let mut join = Self::build_join(
            Some(CensusJoin {
                county: b.plan.level == "county",
                vintage: b.plan.vintage,
            }),
            db,
            prepared.link.clone(),
            table.to_owned(),
            Self::parse_id(&b.id)?,
            Path::new("ACS"),
            "GEOID",
            "GEOID",
            Some(&columns),
            Some(b.source.prefix()),
            name.clone(),
            db.describe(&name)?,
            &[],
        )?;
        // Re-run classification on real joined fields. Nothing has reached
        // History yet. Revert the private trial and publish both commands once.
        let mut candidate = self.project.clone();
        join.apply(&mut candidate)?;
        let style = self
            .capture_thematic(&b.id, b.spec()?)?
            .prepare_joined(db)?;
        if style.preview().classes != p.preview.classes {
            return Err(fail(CHANGED));
        }
        join.revert(&mut candidate)?;
        self.commit_prepared_data(
            prepared,
            format!("Join and classify {}", b.credit()),
            None,
            vec![Box::new(join), Box::new(style.into_command())],
        )?;
        Ok(p.preview)
    }
}

impl Binding {
    fn credit(&self) -> &'static str {
        match self.source {
            Source::Api => acs::CREDIT,
            Source::Example => EXAMPLE,
        }
    }
    fn spec(&self) -> Result<ThematicSpec, SessionError> {
        let measure = if self.plan.denominator.is_some() {
            "SHARE_PCT"
        } else {
            &self.plan.variable.estimate
        };
        let units = if self.source == Source::Example {
            "Simulated people · example only"
        } else if self.plan.denominator.is_some() {
            "% · U.S. Census Bureau ACS 2020–2024"
        } else {
            "people · U.S. Census Bureau ACS 2020–2024"
        };
        Ok(serde_json::from_value(serde_json::json!({
            "value_sql":format!("{}{measure}",self.source.prefix()),"method":"quantile","classes":5,
            "units":units,"low":"#DCF1EC","high":"#16476A","invalid_color":"#D3CBC1","null_color":"#E0DFDC"
        }))?)
    }
}

fn review(b: &Binding, records: &[Record]) -> Result<Preview, SessionError> {
    let mut counts = Counts::default();
    let mut by_id = BTreeMap::new();
    let mut duplicates = BTreeSet::new();
    for row in records {
        if by_id.insert(row.geoid.as_str(), row).is_some() {
            duplicates.insert(row.geoid.as_str());
        }
    }
    counts.duplicate_estimates = duplicates.len();
    let mut keys = BTreeMap::new();
    for id in &b.keys {
        *keys.entry(id.as_str()).or_insert(0usize) += 1;
    }
    counts.duplicate_boundaries = keys.values().filter(|n| **n > 1).count();
    counts.unmatched_estimates = by_id.keys().filter(|k| !keys.contains_key(**k)).count();
    let mut unmatched = Vec::new();
    let mut observations = Vec::with_capacity(keys.len());
    let mut examples = Vec::new();
    for (id, n) in keys {
        let Some(row) = by_id.get(id).copied() else {
            counts.unmatched_boundaries += 1;
            if unmatched.len() < 6 {
                unmatched.push(id.to_owned());
            }
            observations.push(Observation::Null);
            continue;
        };
        if duplicates.contains(id) || n > 1 {
            continue;
        }
        counts.matched += 1;
        if examples.len() < 6 {
            examples.push(row.clone());
        }
        match row.status {
            "zero" => counts.zero += 1,
            "missing" => counts.missing += 1,
            "suppressed" => counts.suppressed += 1,
            "zero_denominator" => counts.zero_denominator += 1,
            _ => {}
        }
        if row.mapped.is_some() {
            counts.usable += 1;
            if row.uncertainty.is_none() {
                counts.unavailable_margin += 1;
            }
        }
        observations.push(row.mapped.map_or(Observation::Null, Observation::Number));
    }
    let blocked = if counts.duplicate_boundaries + counts.duplicate_estimates > 0 {
        Some(
            "Resolve duplicate GEOIDs and preview again. No key will be chosen automatically."
                .into(),
        )
    } else if counts.usable == 0 {
        Some(
            "No matched, publishable estimates. Check the geography and review unmatched GEOIDs."
                .into(),
        )
    } else {
        None
    };
    let spec = b.spec()?;
    let classes = if blocked.is_none() {
        thematic::estimate(&spec, &observations, &AtomicBool::new(false))
            .map_err(SessionError::Other)?
            .0
    } else {
        vec![]
    };
    let digest = Sha256::digest(serde_json::to_vec(&(
        &b.document,
        b.revision,
        &b.id,
        &b.keys,
        &b.plan,
        b.source,
        records,
        &spec,
        &classes,
    ))?);
    Ok(Preview {
        id: format!("{digest:x}"),
        layer_id: b.id.clone(),
        plan: b.plan.clone(),
        source: b.source,
        counts,
        classes,
        examples,
        unmatched,
        blocked,
    })
}

fn estimate_sql(v: &Estimate) -> [String; 4] {
    let text = |a: &Option<String>| {
        a.as_deref()
            .map(quote_literal)
            .unwrap_or_else(|| "NULL".into())
    };
    let number = |a: Option<u32>| a.map(|n| n.to_string()).unwrap_or_else(|| "NULL".into());
    [
        number(v.value),
        number(v.margin),
        text(&v.annotation),
        text(&v.margin_annotation),
    ]
}

/// Preflight exactly the columns the resulting join will add.
fn snapshot_fields(plan: &AcsPlan) -> Vec<(&str, &'static str)> {
    let mut fields = Vec::new();
    for v in std::iter::once(&plan.variable).chain(&plan.denominator) {
        fields.extend(
            v.fields()
                .into_iter()
                .zip(["BIGINT", "BIGINT", "VARCHAR", "VARCHAR"]),
        );
    }
    if plan.denominator.is_some() {
        fields.extend([("SHARE_PCT", "DOUBLE"), ("SHARE_MOE", "DOUBLE")]);
    }
    fields.extend([("STATUS", "VARCHAR"), ("SOURCE", "VARCHAR")]);
    fields
}

/// Copy matched rows only, into a typed, private, immutable join snapshot.
/// Fixed SQL names come from the offline index. Quote every text value, even
/// after the Census parser has restricted annotations and geographic codes.
fn write_snapshot(
    db: &carto_data::Database,
    name: &str,
    b: &Binding,
    records: &[Record],
) -> Result<Vec<String>, SessionError> {
    let fields = snapshot_fields(&b.plan);
    let defs = fields
        .iter()
        .map(|(name, kind)| format!("{} {kind}", quote_ident(name)))
        .collect::<Vec<_>>()
        .join(",");
    let table = quote_ident(name);
    db.execute_batch(&format!(
        "CREATE TABLE {table} (GEOID VARCHAR,GEOLEVEL VARCHAR,VINTAGE INTEGER,{defs})"
    ))?;
    let keys: BTreeSet<_> = b.keys.iter().collect();
    let matched = records
        .iter()
        .filter(|row| keys.contains(&row.geoid))
        .collect::<Vec<_>>();
    for batch in matched.chunks(256) {
        let rows = batch
            .iter()
            .map(|row| {
                let mut cells = vec![
                    quote_literal(&row.geoid),
                    quote_literal(&b.plan.level),
                    b.plan.vintage.to_string(),
                ];
                cells.extend(estimate_sql(&row.estimate));
                if let Some(base) = &row.base {
                    cells.extend(estimate_sql(base));
                    for number in [row.mapped, row.uncertainty] {
                        cells.push(
                            number
                                .map(|v| format!("{v:e}"))
                                .unwrap_or_else(|| "NULL".into()),
                        );
                    }
                }
                cells.extend([quote_literal(row.status), quote_literal(b.credit())]);
                format!("({})", cells.join(","))
            })
            .collect::<Vec<_>>()
            .join(",");
        db.execute_batch(&format!("INSERT INTO {table} VALUES {rows}"))?;
    }
    Ok(fields
        .into_iter()
        .map(|(field, _)| field.to_owned())
        .collect())
}

#[cfg(test)]
mod tests {
    use super::*;
    pub(super) fn request() -> AcsRequest {
        AcsRequest {
            boundary_id: "census.county-2024-20m".into(),
            estimate: acs::TOTAL.into(),
            denominator: None,
            comparison_end_year: None,
        }
    }
    #[test]
    fn acs_duplicate_and_unmatched_review_cannot_be_applied() {
        let b = Binding {
            document: "doc".into(),
            revision: 0,
            id: "layer".into(),
            keys: ["01001", "01001", "01003", "02001"]
                .map(String::from)
                .to_vec(),
            plan: acs::plan(request()).unwrap(),
            source: Source::Example,
        };
        let mut rows = acs::parse(&b.plan, acs::EXAMPLE).unwrap();
        rows.push(rows[1].clone());
        let p = review(&b, &rows).unwrap();
        assert!(p.blocked.is_some());
        assert_eq!(p.counts.duplicate_estimates, 1);
        assert_eq!(p.counts.duplicate_boundaries, 1);
        assert_eq!(p.counts.unmatched_boundaries, 1);
        assert_eq!(p.counts.unmatched_estimates, 8);
        assert_eq!(p.counts.matched, 0);
    }

    #[test]
    fn acs_key_scope_and_offline_inspection() {
        use crate::{CredentialStore, MemoryCredentialStore};
        let profile = ConnectionProfile {
            profile_id: acs::PROFILE.into(),
            provider_profile: acs::PROFILE.into(),
        };
        let store = std::sync::Arc::new(MemoryCredentialStore::default());
        store
            .set_scoped(
                profile.clone(),
                Secret::new("FAKEKEY".into()).unwrap(),
                Some(acs::HOST.into()),
            )
            .unwrap();
        assert!(
            store
                .resolve_for(&profile, "api.census.gov.evil.org")
                .is_err()
        );
        assert!(store.resolve_for(&profile, "www2.census.gov").is_err());
        assert!(store.resolve_for(&profile, acs::HOST).is_ok());
        let mut s = Session::new("ACS");
        assert!(!s.catalog_acs_describe(request()).unwrap().connected);
        s.set_credential_store(Some(store));
        let p = s.catalog_acs_describe(request()).unwrap();
        assert!(p.connected && p.join.is_none());
        assert!(!serde_json::to_string(&p).unwrap().contains("FAKEKEY"));
    }
}
