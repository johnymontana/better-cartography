//! Feature overrides a source refresh held back (#883): list them and
//! resolve each as one undo step. A refresh (`acquisition::refresh`) keeps
//! an override whose key names one feature before and after; one whose
//! feature is gone (`orphaned`) or whose key names several features
//! (`ambiguous`) moves to the layer's `FeatureOverrides::conflicts`, where
//! it draws nothing. Each is then kept (left inactive, the decision
//! recorded), relinked to another key of its scope, which must name
//! exactly one feature and have no override there yet, or reset (deleted),
//! through `carto_core::command::ResolveFeatureOverrideConflict`. Board 16's
//! vocabulary: keep, relink, reset.
//!
//! The CLI (`carto feature override conflicts|resolve`), the FFI
//! (`Engine.feature_override_conflicts`, `.feature_override_resolve`) and
//! the `feature.override_conflict.list` and `.set_resolution` rows call these methods.

use carto_core::command::{ConflictResolution, ResolveFeatureOverrideConflict};
use carto_core::feature_override::{
    FeatureOverrideConflict, FeatureOverrideConflictReason, FeatureScope,
};
use carto_core::{FeatureOverride, LayerId, LayerKind};
use serde::{Deserialize, Serialize};

use crate::constraint_edits::EditIntent;
use crate::{Session, SessionError, ValidationProblem};

fn problem(path: &str, code: &str, message: impl Into<String>) -> SessionError {
    SessionError::Validation(vec![ValidationProblem {
        path: path.into(),
        code: code.into(),
        message: message.into(),
    }])
}

/// What to do with a held-back override.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(tag = "action", rename_all = "snake_case")]
pub enum FeatureOverrideResolution {
    /// Leave it inactive, and record that this was decided.
    Keep,
    /// Make it the override of key `to` in its scope.
    Relink { to: String },
    /// Delete it.
    Reset,
}

impl FeatureOverrideResolution {
    /// `keep`, `relink` or `reset`.
    pub fn name(&self) -> &'static str {
        match self {
            FeatureOverrideResolution::Keep => "keep",
            FeatureOverrideResolution::Relink { .. } => "relink",
            FeatureOverrideResolution::Reset => "reset",
        }
    }
}

/// One held-back override.
#[derive(Debug, Clone, PartialEq, Serialize, schemars::JsonSchema)]
pub struct FeatureOverrideConflictEntry {
    /// `layer`, or `frame:<id>`.
    pub scope: String,
    /// The map frame's artwork id of a frame-local override.
    pub frame_id: Option<String>,
    pub key: String,
    pub reason: FeatureOverrideConflictReason,
    /// The release the override was made against.
    pub from_release: String,
    #[serde(rename = "override")]
    pub feature_override: FeatureOverride,
    /// Whether it was kept on purpose.
    pub kept: bool,
}

impl From<&FeatureOverrideConflict> for FeatureOverrideConflictEntry {
    fn from(c: &FeatureOverrideConflict) -> Self {
        FeatureOverrideConflictEntry {
            scope: c.scope.name(),
            frame_id: match c.scope {
                FeatureScope::Layer => None,
                FeatureScope::Frame(id) => Some(id.to_string()),
            },
            key: c.key.clone(),
            reason: c.reason,
            from_release: c.from_release.clone(),
            feature_override: c.feature_override.clone(),
            kept: c.kept,
        }
    }
}

/// `feature.override_conflict.list`: a layer's held-back overrides, in the
/// order they arose.
#[derive(Debug, Clone, PartialEq, Serialize, schemars::JsonSchema)]
pub struct FeatureOverrideConflictList {
    pub layer_id: String,
    pub key_column: Option<String>,
    pub conflicts: Vec<FeatureOverrideConflictEntry>,
}

/// What a resolve did.
#[derive(Debug, Clone, PartialEq, Serialize, schemars::JsonSchema)]
pub struct FeatureOverrideResolveEdit {
    pub changed: bool,
    pub layer_id: String,
    pub scope: String,
    pub key: String,
    /// `keep`, `relink` or `reset`.
    pub action: String,
    /// The conflict as it stands now: kept, or `None` once relinked or
    /// reset.
    pub conflict: Option<FeatureOverrideConflictEntry>,
    /// A relink's key.
    pub relinked_to: Option<String>,
    /// The override now active under `relinked_to`.
    #[serde(rename = "override")]
    pub feature_override: Option<FeatureOverride>,
    pub warnings: Vec<String>,
}

/// `error` with each problem at `/key` moved to `/to`: a relink checks
/// its new key with the checks a set makes of its key.
fn at_to(error: SessionError) -> SessionError {
    match error {
        SessionError::Validation(mut problems) => {
            for p in &mut problems {
                if p.path == "/key" {
                    p.path = "/to".into();
                }
            }
            SessionError::Validation(problems)
        }
        other => other,
    }
}

impl Session {
    /// The vector layer `layer_id`, refused as `feature_override_list`
    /// refuses it.
    fn conflict_layer(&self, layer_id: &str) -> Result<LayerId, SessionError> {
        let id = self.existing_layer(layer_id)?;
        let layer = self
            .project
            .layer(id)
            .ok_or_else(|| SessionError::LayerNotFound(layer_id.to_string()))?;
        if !matches!(layer.kind, LayerKind::Vector { .. }) {
            return Err(SessionError::NotVectorLayer(layer_id.to_string()));
        }
        Ok(id)
    }

    /// A vector layer's held-back feature overrides, in the order they
    /// arose.
    pub fn feature_override_conflicts(
        &self,
        layer_id: &str,
    ) -> Result<FeatureOverrideConflictList, SessionError> {
        let id = self.conflict_layer(layer_id)?;
        let o = self
            .project
            .layer(id)
            .map(|l| &l.feature_overrides)
            .ok_or_else(|| SessionError::LayerNotFound(layer_id.to_string()))?;
        Ok(FeatureOverrideConflictList {
            layer_id: id.to_string(),
            key_column: o.key_column.clone(),
            conflicts: o.conflicts.iter().map(Into::into).collect(),
        })
    }

    /// Resolve the held-back override of `key` in the layer-wide scope or,
    /// with `frame_id`, in that map frame, as one undo step: keep it
    /// (inactive; `changed: false` when it was already kept), relink it to
    /// key `to`, or reset it. Refused when it has no such conflict
    /// (`range` at `/key`), the layer or the frame is locked, and for a
    /// relink when the frame is gone, `to` names no feature or several
    /// (`range` at `/to`) or `to` already has an override in the scope
    /// (`conflict` at `/to`).
    pub fn feature_override_resolve(
        &mut self,
        layer_id: &str,
        key: &str,
        frame_id: Option<&str>,
        resolution: FeatureOverrideResolution,
    ) -> Result<FeatureOverrideResolveEdit, SessionError> {
        self.feature_override_resolve_for(layer_id, key, frame_id, resolution, EditIntent::Manual)
    }

    pub(crate) fn feature_override_resolve_for(
        &mut self,
        layer_id: &str,
        key: &str,
        frame_id: Option<&str>,
        resolution: FeatureOverrideResolution,
        intent: EditIntent,
    ) -> Result<FeatureOverrideResolveEdit, SessionError> {
        let id = self.conflict_layer(layer_id)?;
        let scope = match frame_id {
            None => FeatureScope::Layer,
            Some(frame) => FeatureScope::Frame(
                frame
                    .parse()
                    .map_err(|_| SessionError::ArtNotFound(frame.to_string()))?,
            ),
        };
        let overrides = self
            .project
            .layer(id)
            .map(|l| l.feature_overrides.clone())
            .unwrap_or_default();
        let Some(conflict) = overrides.conflict(scope, key) else {
            return Err(problem(
                "/key",
                "range",
                format!(
                    "feature “{key}” has no override held back in scope {}; the layer's \
                     held-back overrides are listed by feature.override_conflict.list \
                     (`carto feature override conflicts`)",
                    scope.name()
                ),
            ));
        };
        self.check_unlocked(id)?;
        self.check_scope_unlocked(scope)?;
        let mut warnings = Vec::new();
        let command = match &resolution {
            FeatureOverrideResolution::Keep if conflict.kept => {
                return Ok(self.resolve_edit(id, scope, key, &resolution, false, warnings));
            }
            FeatureOverrideResolution::Keep => ConflictResolution::Keep,
            FeatureOverrideResolution::Reset => ConflictResolution::Reset,
            FeatureOverrideResolution::Relink { to } => {
                if conflict.feature_override.geometry.is_some() {
                    return Err(problem(
                        "/action",
                        "conflict",
                        "This held override contains source-linked nodes. Inspect the current geometry and explicitly re-edit the path.",
                    ));
                }
                // The frame must still be one, and `to` name one feature.
                let target = self.feature_target(layer_id, frame_id)?;
                self.one_rowid(&target, to).map_err(at_to)?;
                if overrides.get(scope, to).is_some() {
                    return Err(problem(
                        "/to",
                        "conflict",
                        format!(
                            "feature “{to}” already has an override in scope {}; remove it or \
                             relink to another key",
                            scope.name()
                        ),
                    ));
                }
                warnings = target.warnings;
                ConflictResolution::Relink { to: to.clone() }
            }
        };
        self.check_feature_override_constraints(layer_id, intent)?;
        let command = ResolveFeatureOverrideConflict::new(id, scope, key, command);
        let changed = self.execute_command(Some(Box::new(command)))?;
        Ok(self.resolve_edit(id, scope, key, &resolution, changed, warnings))
    }

    fn resolve_edit(
        &self,
        id: LayerId,
        scope: FeatureScope,
        key: &str,
        resolution: &FeatureOverrideResolution,
        changed: bool,
        warnings: Vec<String>,
    ) -> FeatureOverrideResolveEdit {
        let o = self.project.layer(id).map(|l| &l.feature_overrides);
        let relinked_to = match resolution {
            FeatureOverrideResolution::Relink { to } => Some(to.clone()),
            _ => None,
        };
        FeatureOverrideResolveEdit {
            changed,
            layer_id: id.to_string(),
            scope: scope.name(),
            key: key.to_string(),
            action: resolution.name().into(),
            conflict: o
                .and_then(|o| o.conflict(scope, key))
                .map(FeatureOverrideConflictEntry::from),
            feature_override: relinked_to
                .as_deref()
                .and_then(|to| o.and_then(|o| o.get(scope, to)))
                .cloned(),
            relinked_to,
            warnings,
        }
    }
}
