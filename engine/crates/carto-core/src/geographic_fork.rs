//! An editable local geographic layer owns immutable table generations. Its source remains
//! independently identifiable even when the original layer is removed from the map.
use crate::{Crs, LayerId, LayerKind, Project, VectorSource};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use uuid::Uuid;

pub const LOCAL_ID: &str = "carto_feature_id";
pub const PARENTS: &str = "carto_parent_ids";
pub const SOURCE_KEYS: &str = "carto_source_keys";
pub fn table(fork: LayerId, generation: Uuid, base: bool) -> String {
    let role = if base { "base" } else { "features" };
    format!(
        "__carto_derived_geo_{}_{}_{role}",
        fork.0.simple(),
        generation.simple()
    )
}
pub fn is_features_table(name: &str) -> bool {
    let Some(body) = name
        .strip_prefix("__carto_derived_geo_")
        .and_then(|s| s.strip_suffix("_features"))
    else {
        return false;
    };
    let Some((layer, generation)) = body.split_once('_') else {
        return false;
    };
    [layer, generation].iter().all(|id| {
        id.len() == 32
            && id
                .bytes()
                .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
    })
}
/// A reviewed incoming snapshot is retained separately until the user applies or discards it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct IncomingGeography {
    pub generation: Uuid,
    pub sha256: String,
    pub source_added: u64,
    pub source_removed: u64,
    pub source_changed: u64,
    pub conflicts: u64,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct GeographicFork {
    pub layer_id: LayerId,
    pub source_id: LayerId,
    pub key_column: String,
    pub geometry_column: String,
    pub crs: Crs,
    pub base_generation: Uuid,
    pub generation: Uuid,
    pub base_sha256: String,
    pub local_sha256: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub incoming: Option<IncomingGeography>,
    /// Record notes belong to a specific local feature. Split/merge descendants never
    /// inherit them without a new attribution review.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub lookout_records: BTreeMap<String, crate::lookout_evidence::CuratedLookout>,
    /// Replaying the same approved request can never allocate a second set of children.
    pub applied: BTreeMap<Uuid, String>,
}
impl GeographicFork {
    pub fn base_table(&self) -> String {
        table(self.layer_id, self.base_generation, true)
    }
    pub fn current_table(&self) -> String {
        table(self.layer_id, self.generation, false)
    }
    pub fn validate(&self, key: LayerId, project: &Project) -> Result<(), String> {
        let hash = |s: &str| {
            s.len() == 64
                && s.bytes()
                    .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
        };
        let field = |s: &str| {
            !s.trim().is_empty()
                && s.len() <= 256
                && !s.chars().any(char::is_control)
                && !["rowid", LOCAL_ID, PARENTS, SOURCE_KEYS]
                    .iter()
                    .any(|x| x.eq_ignore_ascii_case(s))
        };
        if self.layer_id != key
            || key.0.is_nil()
            || self.source_id.0.is_nil()
            || self.source_id == key
            || self.base_generation.is_nil()
            || self.generation.is_nil()
            || !field(&self.key_column)
            || !field(&self.geometry_column)
            || self.key_column.eq_ignore_ascii_case(&self.geometry_column)
            || !hash(&self.base_sha256)
            || !hash(&self.local_sha256)
            || self.applied.len() > 4096
            || !self.applied.contains_key(&self.base_generation)
            || !self.applied.contains_key(&self.generation)
            || self
                .applied
                .iter()
                .any(|(id, sha)| id.is_nil() || !hash(sha))
        {
            return Err("Invalid editable geographic layer identity, field or generation.".into());
        }
        if self.lookout_records.len() > 50_000 {
            return Err("Too many curated local records.".into());
        }
        let original_keys = |records: &BTreeMap<String, String>| {
            records.len() <= 128
                && records.iter().all(|(key, h)| {
                    !key.is_empty()
                        && key.len() <= 512
                        && !key.chars().any(char::is_control)
                        && hash(h)
                })
        };
        let mut sites = std::collections::BTreeSet::new();
        for (id, entry) in &self.lookout_records {
            if id.is_empty()
                || id.len() > 256
                || id.chars().any(char::is_control)
                || !sites.insert(&entry.record.site_id)
                || !self.applied.contains_key(&entry.original_generation)
                || !original_keys(&entry.original_records)
                || entry.reconciliations.len() > 128
                || !entry.consistent_source_history()
                || entry.reconciliations.iter().any(|r| {
                    !self.applied.contains_key(&r.previous_generation)
                        || !self.applied.contains_key(&r.incoming_generation)
                        || !original_keys(&r.previous_records)
                        || !original_keys(&r.incoming_records)
                        || r.decision.validate(&entry.record).is_err()
                })
                || entry.corrections.len() > 128
                || entry.corrections.iter().any(|c| {
                    !entry.record.citations.contains_key(&c.citation_id)
                        || c.reason.trim().is_empty()
                        || c.reason.len() > 4096
                        || c.previous_geometry_wkt.len() > 4096
                        || c.corrected_geometry_wkt.len() > 4096
                })
            {
                return Err("Invalid local lookout identity, frozen originals or coordinate-correction history.".into());
            }
            entry.record.validate()?;
        }
        if let Some(incoming) = &self.incoming
            && (!self.applied.contains_key(&incoming.generation)
                || incoming.generation == self.base_generation
                || !hash(&incoming.sha256))
        {
            return Err("The pending geographic refresh has an invalid source receipt.".into());
        }
        if let Some(layer) = project.layer(key)
            && !matches!(&layer.kind,LayerKind::Vector {source:VectorSource::Table{table,geometry_column,crs,derived:None},..}
            if table==&self.current_table() && geometry_column==&self.geometry_column && *crs==self.crs)
        {
            return Err(
                "The editable geographic layer must display its own current generation.".into(),
            );
        }
        Ok(())
    }
}
