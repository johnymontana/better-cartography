//! Resolve the same reviewed companion as scene drawing. Keep a separate
//! identity for the source selector and the scale's stable key. Neither a
//! rowid nor the current scale alone grants an edit to another generation.
use super::*;
use carto_core::command::SwapCoverageDrawing;
use carto_core::feature_override::GeometryOverride;
use carto_data::{GEN_GEOM, quote_ident};
use sha2::{Digest, Sha256};

#[derive(Default)]
pub(super) struct ScaleContext {
    pub drawing: Option<ScaleDrawing>,
    pub path: Option<SourcePath>,
    pub blocked: Option<String>,
    table: String,
}
impl ScaleContext {
    fn blocked(message: &str) -> Self {
        Self {
            blocked: Some(message.into()),
            ..Self::default()
        }
    }
    pub(super) fn resolve(
        s: &Session,
        target: &Target,
        geometry: &FeatureGeometryInspection,
        scale: f64,
    ) -> Result<Self, SessionError> {
        let layer = s
            .project
            .layer(target.layer)
            .ok_or_else(|| SessionError::LayerNotFound(geometry.layer_id.clone()))?;
        let LayerKind::Vector {
            style,
            source: VectorSource::Table {
                geometry_column, ..
            },
            ..
        } = &layer.kind
        else {
            return Ok(Self::default());
        };
        if layer.coverage.is_empty() {
            return Ok(Self::default());
        }
        let map = target.scope == FeatureScope::Layer;
        // A frame override obscures the inherited path. We still need
        // that path to decide whether Reset requires a source override.
        if map && geometry.representation.is_some() {
            return Ok(Self::blocked(
                "An all-scale path takes precedence. Review it in the attribute table before editing a scale drawing.",
            ));
        }
        let Some(variant) =
            carto_core::coverage::at_scale(&layer.coverage, scale).filter(|_| style.generalize)
        else {
            return Ok(if !map {
                Self::default()
            } else if !style.generalize {
                Self::blocked("Enable generalization in the layer style to edit a scale drawing.")
            } else {
                Self::blocked(
                    "Outside the enabled representations. Zoom to a saved range to move anchors.",
                )
            });
        };
        let db = s.db.as_ref().ok_or(SessionError::NoDatabase)?;
        if !db
            .coverage_current(
                &target.table,
                geometry_column,
                &geometry.crs.to_auth_string(),
                variant,
            )
            .unwrap_or(false)
        {
            return Ok(Self::blocked(
                "The source changed. Review this scale representation before editing.",
            ));
        }
        let row = s.one_rowid(target, &geometry.key)?;
        let sql = format!(
            "SELECT __carto_coverage_key AS k, ST_AsGeoJSON({GEN_GEOM}) AS path FROM {} WHERE rowid={row}",
            quote_ident(&variant.table)
        );
        let rows = db.query_json(&sql)?;
        let missing = || problem("/key", "Select a polygon with a unique coverage key.");
        let [data] = rows.as_slice() else {
            return Err(missing());
        };
        let record: serde_json::Value = serde_json::from_str(data)?;
        let key = record["k"].as_str().ok_or_else(missing)?;
        validate_key(key, false).map_err(|e| problem("/key", e))?;
        let settings = &variant.settings;
        let saved = variant.drawings.get(key);
        let drawn = match saved {
            Some(saved) if saved.base_hash == geometry.base_hash && saved.crs == geometry.crs => {
                saved.path.clone()
            }
            Some(_) => {
                return Err(problem(
                    "/base_hash",
                    "The saved scale drawing no longer matches this source.",
                ));
            }
            None => serde_json::from_value(record["path"].clone())?,
        };
        drawn.validate().map_err(|e| problem("/path", e))?;
        if drawn.kind() != geometry.source_path.kind() {
            return Err(problem(
                "/path",
                "The scale drawing is incompatible with the source polygon type.",
            ));
        }
        // Frames keep their own explicit scope. Start from the visible path.
        if !map {
            return Ok(Self {
                path: Some(drawn),
                ..Self::default()
            });
        }
        let digest = Sha256::digest(serde_json::to_vec(&(&variant.table, key, scale.to_bits()))?);
        let drawing = ScaleDrawing {
            name: settings.name.clone(),
            min_scale: settings.min_scale,
            max_scale: settings.max_scale,
            key_column: settings.key_column.clone(),
            key: key.into(),
            token: format!("{digest:x}"),
            edited: saved.is_some(),
        };
        Ok(Self {
            drawing: Some(drawing),
            blocked: settings
                .protected_keys
                .contains(key)
                .then(|| "This feature is protected in this representation.".into()),
            path: Some(drawn),
            table: variant.table.clone(),
        })
    }
    pub(super) fn commit(
        self,
        s: &mut Session,
        target: &Target,
        geometry: &FeatureGeometryInspection,
        path: Option<SourcePath>,
        intent: EditIntent,
    ) -> Result<FeatureOverrideEdit, SessionError> {
        let drawing = self
            .drawing
            .ok_or_else(|| problem("/drawing_token", "Select a scale representation."))?;
        s.terrain_writable()?;
        s.check_unlocked(target.layer)?;
        s.check_feature_override_constraints(&geometry.layer_id, intent)?;
        let value = if let Some(path) = path {
            s.validate_path(&path, &geometry.source_path)?;
            Some(GeometryOverride {
                base_hash: geometry.base_hash.clone(),
                crs: geometry.crs.clone(),
                path,
            })
        } else {
            None
        };
        let changed = if value.is_none() && !drawing.edited
            || value
                .as_ref()
                .is_some_and(|g| Some(&g.path) == self.path.as_ref())
        {
            false
        } else {
            s.execute_command(Some(Box::new(SwapCoverageDrawing {
                layer: target.layer,
                table: self.table,
                key: drawing.key.clone(),
                resetting: value.is_none(),
                value: value.clone(),
            })))?
        };
        let saved = if changed {
            value
        } else if drawing.edited {
            self.path.map(|path| GeometryOverride {
                path,
                base_hash: geometry.base_hash.clone(),
                crs: geometry.crs.clone(),
            })
        } else {
            None
        };
        Ok(FeatureOverrideEdit {
            changed,
            layer_id: geometry.layer_id.clone(),
            key: drawing.key,
            key_column: Some(drawing.key_column),
            scope: format!("scale:{}", drawing.name),
            feature_override: saved.map(|g| FeatureOverride {
                geometry: Some(g),
                ..Default::default()
            }),
            warnings: vec![],
        })
    }
}
