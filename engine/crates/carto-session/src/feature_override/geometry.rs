//! Source-linked planar node editing. Only the representation command writes
//! project state. Both reads and acceptance inspect the same authoritative row.
use super::*;
use carto_core::Crs;
use carto_core::feature_override::{
    FeatureOverrideConflictReason, GeometryOverride, MAX_REPRESENTATION_VERTICES, SourcePath,
};
use carto_data::{quote_ident, quote_literal};

#[derive(Debug, Clone, Serialize, schemars::JsonSchema)]
pub struct FeatureGeometryInspection {
    pub document_id: String,
    pub revision: u64,
    pub layer_id: String,
    pub key: String,
    pub key_column: Option<String>,
    pub scope: String,
    pub base_hash: String,
    pub crs: Crs,
    pub source_path: SourcePath,
    /// The effective edited path, if its hash and CRS match the source.
    pub representation: Option<GeometryOverride>,
    /// "layer", "frame:<id>" or "source".
    pub origin: String,
    /// The saved edit held by refresh, for inspection before a re-edit.
    pub held: Option<GeometryOverride>,
    pub held_reason: Option<FeatureOverrideConflictReason>,
    pub warnings: Vec<String>,
}

#[derive(Debug, Clone, Deserialize, Serialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct FeatureGeometryEdit {
    pub document_id: String,
    pub revision: u64,
    pub base_hash: String,
    /// Explicit null resets only the edited geometry in this scope. An omitted
    /// key is a malformed request, never authority to clear a saved path.
    #[serde(deserialize_with = "Option::<SourcePath>::deserialize")]
    pub path: Option<SourcePath>,
}

impl Session {
    /// Resolve the native table selection to the same stable key as all
    /// other representation edits. The selected rowid is never saved as a
    /// substitute for an absent or ambiguous catalog key.
    pub fn feature_geometry_inspect_row(
        &self,
        layer_id: &str,
        rowid: i64,
        frame_id: Option<&str>,
    ) -> Result<FeatureGeometryInspection, SessionError> {
        let target = self.feature_target(layer_id, frame_id)?;
        let key = if let Some(column) = &target.key_column {
            let db = self.db.as_ref().ok_or(SessionError::NoDatabase)?;
            let limit = carto_core::feature_override::MAX_KEY_BYTES + 1;
            let sql = format!(
                "SELECT left(CAST({} AS VARCHAR), {limit}) AS k FROM {} WHERE rowid = {rowid}",
                quote_ident(column),
                quote_ident(&target.table)
            );
            let rows = db.query_json(&sql)?;
            rows.first()
                .and_then(|s| serde_json::from_str::<serde_json::Value>(s).ok())
                .and_then(|v| v["k"].as_str().map(str::to_owned))
                .ok_or_else(|| problem("/key", "the selected row has no source key"))?
        } else {
            rowid.to_string()
        };
        self.inspect_feature_geometry(&target, &key)
    }

    pub fn feature_geometry_get(
        &self,
        layer_id: &str,
        key: &str,
        frame_id: Option<&str>,
    ) -> Result<FeatureGeometryInspection, SessionError> {
        let target = self.feature_target(layer_id, frame_id)?;
        self.inspect_feature_geometry(&target, key)
    }

    fn inspect_feature_geometry(
        &self,
        target: &Target,
        key: &str,
    ) -> Result<FeatureGeometryInspection, SessionError> {
        let id = self.one_rowid(target, key)?;
        let layer = self
            .project
            .layer(target.layer)
            .ok_or_else(|| SessionError::LayerNotFound(target.layer.to_string()))?;
        let LayerKind::Vector {
            source:
                VectorSource::Table {
                    geometry_column,
                    crs,
                    ..
                },
            ..
        } = &layer.kind
        else {
            return Err(SessionError::NotVectorLayer(target.layer.to_string()));
        };
        let db = self.db.as_ref().ok_or(SessionError::NoDatabase)?;
        let g = quote_ident(geometry_column);
        let t = quote_ident(&target.table);
        let editable = carto_data::style_query::editable_geometry_condition(&g);
        let digest = carto_data::style_query::editable_geometry_hash(&g);
        let query = format!(
            "SELECT {g} IS NULL AS missing, {digest} AS digest, CASE WHEN {editable} THEN ST_AsGeoJSON({g}) END AS path FROM {t} WHERE rowid = {id}"
        );
        let row = db
            .query_json(&query)?
            .into_iter()
            .next()
            .ok_or_else(|| problem("/key", "the feature is no longer available"))?;
        let value: serde_json::Value = serde_json::from_str(&row)?;
        if value["missing"] == true {
            return Err(problem("/key", "a null geometry has no editable nodes"));
        }
        let uneditable = || {
            problem(
                "/key",
                format!(
                    "Edit a 2D point, line or polygon with 1–{MAX_REPRESENTATION_VERTICES} vertices. Empty, collection, Z and M geometries cannot be edited."
                ),
            )
        };
        let base_hash = value["digest"].as_str().ok_or_else(uneditable)?;
        let source_path: SourcePath =
            serde_json::from_value(value["path"].clone()).map_err(|_| uneditable())?;
        source_path.validate().map_err(|e| problem("/key", e))?;
        let overrides = &layer.feature_overrides;
        let mut warnings = target.warnings.clone();
        let candidate = overrides
            .get(target.scope, key)
            .and_then(|v| v.geometry.as_ref())
            .map(|g| (target.scope, g))
            .or_else(|| {
                overrides
                    .layer
                    .get(key)
                    .and_then(|v| v.geometry.as_ref())
                    .map(|g| (FeatureScope::Layer, g))
            });
        let (origin, representation) = match candidate {
            Some((scope, g)) if &g.crs == crs && g.base_hash == base_hash => {
                (scope.name(), Some(g.clone()))
            }
            Some(_) => {
                warnings.push("The accepted path has a different base. Showing source nodes until you re-edit or reset it.".into());
                ("source".into(), None)
            }
            None => ("source".into(), None),
        };
        let conflict = overrides.conflict(target.scope, key);
        let held = overrides.held_geometry(target.scope, key);
        if held.is_none() && conflict.is_some_and(|c| c.feature_override.geometry.is_some()) {
            warnings.push("This row number no longer identifies the earlier feature reliably. Its earlier edit remains parked with its original row number.".into());
        }
        Ok(FeatureGeometryInspection {
            document_id: self.project.document_id.to_string(),
            revision: self.revision(),
            layer_id: target.layer.to_string(),
            key: key.to_owned(),
            key_column: target.key_column.clone(),
            scope: target.scope.name(),
            base_hash: base_hash.to_owned(),
            crs: crs.clone(),
            source_path,
            representation,
            origin,
            held: held.and_then(|c| c.feature_override.geometry.clone()),
            held_reason: held.map(|c| c.reason),
            warnings,
        })
    }

    pub(super) fn validate_path(
        &self,
        path: &SourcePath,
        source: &SourcePath,
    ) -> Result<(), SessionError> {
        path.validate().map_err(|e| problem("/path", e))?;
        if path.kind() != source.kind() {
            return Err(problem(
                "/path",
                format!("keep the source geometry type {}", source.kind()),
            ));
        }
        let db = self.db.as_ref().ok_or(SessionError::NoDatabase)?;
        let encoded = quote_literal(&serde_json::to_string(&path)?);
        let result = db.query_json(&format!(
            "SELECT ST_IsValid(ST_GeomFromGeoJSON({encoded})) AS valid"
        ))?;
        let valid = result
            .first()
            .and_then(|s| serde_json::from_str::<serde_json::Value>(s).ok())
            .is_some_and(|v| v["valid"] == true);
        if !valid {
            return Err(problem("/path", "the edited path has invalid topology"));
        }
        Ok(())
    }

    pub fn feature_geometry_edit(
        &mut self,
        layer_id: &str,
        key: &str,
        frame_id: Option<&str>,
        edit: FeatureGeometryEdit,
    ) -> Result<FeatureOverrideEdit, SessionError> {
        self.feature_geometry_edit_for(layer_id, key, frame_id, edit, EditIntent::Manual)
    }

    pub(crate) fn feature_geometry_edit_for(
        &mut self,
        layer_id: &str,
        key: &str,
        frame_id: Option<&str>,
        edit: FeatureGeometryEdit,
        intent: EditIntent,
    ) -> Result<FeatureOverrideEdit, SessionError> {
        if edit.document_id != self.project.document_id.to_string() {
            return Err(problem(
                "/document_id",
                "the inspected document was replaced",
            ));
        }
        self.check_revision(Some(edit.revision))?;
        self.terrain_writable()?;
        let target = self.feature_target(layer_id, frame_id)?;
        self.check_unlocked(target.layer)?;
        self.check_scope_unlocked(target.scope)?;
        self.check_feature_override_constraints(layer_id, intent)?;
        let inspected = self.inspect_feature_geometry(&target, key)?;
        if edit.base_hash != inspected.base_hash {
            return Err(problem(
                "/base_hash",
                "the source geometry has changed; inspect its current nodes before editing",
            ));
        }
        let geometry = if let Some(path) = edit.path {
            self.validate_path(&path, &inspected.source_path)?;
            Some(GeometryOverride {
                base_hash: inspected.base_hash,
                crs: inspected.crs,
                path,
            })
        } else {
            None
        };
        let overrides = &self
            .project
            .layer(target.layer)
            .ok_or_else(|| SessionError::LayerNotFound(layer_id.to_string()))?
            .feature_overrides;
        let current = overrides.get(target.scope, key).cloned();
        let reconcile = inspected.held.is_some();
        let mut next = current.clone().unwrap_or_default();
        next.geometry = geometry;
        let next = (!next.is_empty()).then_some(next);
        if !reconcile && next == current {
            return Ok(self.feature_edit(&target, key, false, inspected.warnings));
        }
        let command = SetFeatureOverride::new(
            target.layer,
            target.scope,
            key,
            next,
            target.key_column.clone(),
        );
        let command = if reconcile {
            command.reconcile_geometry()
        } else {
            command
        };
        let changed = self.execute_command(Some(Box::new(command)))?;
        Ok(self.feature_edit(&target, key, changed, inspected.warnings))
    }
}

#[derive(schemars::JsonSchema)]
#[allow(dead_code)]
struct RepresentationSchemas {
    anchor_query: AnchorQuery,
    anchor_edit: AnchorEdit,
    anchor_inspection: AnchorSelection,
    inspection: FeatureGeometryInspection,
    result: FeatureOverrideEdit,
}

pub(crate) fn schema_file_contents() -> String {
    let schema = schemars::generate::SchemaSettings::draft2020_12()
        .into_generator()
        .into_root_schema_for::<RepresentationSchemas>();
    let mut json = serde_json::to_string_pretty(&schema).expect("a schema serializes");
    json.push('\n');
    json
}
