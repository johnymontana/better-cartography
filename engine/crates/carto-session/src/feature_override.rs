//! Per-feature overrides (#876): recolour one feature, hide it or move its
//! symbol by a distance in points, layer-wide or in one map frame, without
//! changing its geometry. Each edit is one undo step through
//! `carto_core::command::SetFeatureOverride`; the CLI (`carto feature
//! override`), the FFI (`Engine.feature_override_*`) and the
//! `feature.override.*` rows call these methods. The model and how the
//! scene draws it are `carto_core::feature_override` and
//! `carto_render::scene`.
//!
//! A key is the value of the layer's catalog feature key column (as text:
//! `NE_ID` for Natural Earth, `id` for Overture), read from its source
//! record (`Session::layer_source`) when its first override is set and
//! kept with its overrides. A layer without one, or whose table lacks it,
//! is keyed by `rowid`, with a warning: a reimport or refresh does not
//! keep a rowid. Setting an override refuses, as `range` at `/key`, a key
//! that names no feature or several; a tile layer, whose features have no
//! stable key, is refused at `/layer_id`.
//!
//! [`feature_override_get`](Session::feature_override_get) reports each
//! field's effective value and where it comes from: the frame's override,
//! the layer's, or the rule, resolved by `carto_render::scene::rule_symbol`
//! at the scale of the default 1600 × 1000 export of the map view, or at a
//! frame's own scale.

mod anchors;
pub use anchors::{
    AnchorAction, AnchorEdit, AnchorInspection, AnchorQuery, AnchorSelection, AnchorSelector,
    AnchorSurface,
};
mod geometry;
pub(crate) use geometry::schema_file_contents;
pub use geometry::{FeatureGeometryEdit, FeatureGeometryInspection};

use carto_core::art::{ArtId, ArtKind};
use carto_core::command::SetFeatureOverride;
use carto_core::feature_override::{
    FeatureScope, MAX_FEATURE_OVERRIDES, MAX_OFFSET_PT, validate_key,
};
use carto_core::{Color, FeatureOverride, LayerId, LayerKind, VectorSource};
use carto_render::Viewport;
use serde::{Deserialize, Serialize};

use crate::constraint_edits::EditIntent;
use crate::{Session, SessionError, ValidationProblem};

/// The size of the map view `feature_override_get` resolves rules at: the
/// default size of `carto export`.
const RULE_VIEW_SIZE: (u32, u32) = (1600, 1000);

fn problem(path: &str, message: impl Into<String>) -> SessionError {
    SessionError::Validation(vec![ValidationProblem {
        path: path.into(),
        code: "range".into(),
        message: message.into(),
    }])
}

/// One field of an override, as `clear` names it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum FeatureOverrideField {
    Fill,
    Stroke,
    Hidden,
    OffsetPt,
}

/// An edit of one feature's override: the fields given are set, those in
/// `clear` go back to the rule's, the rest are kept.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct FeatureOverridePatch {
    #[serde(default)]
    pub fill: Option<Color>,
    #[serde(default)]
    pub stroke: Option<Color>,
    #[serde(default)]
    pub hidden: Option<bool>,
    /// `[dx, dy]` points, x right and y down.
    #[serde(default)]
    pub offset_pt: Option<[f64; 2]>,
    #[serde(default)]
    pub clear: Vec<FeatureOverrideField>,
}

impl FeatureOverridePatch {
    /// `current` with the patch applied.
    fn apply(&self, current: &FeatureOverride) -> Result<FeatureOverride, SessionError> {
        let given = |f: FeatureOverrideField| match f {
            FeatureOverrideField::Fill => self.fill.is_some(),
            FeatureOverrideField::Stroke => self.stroke.is_some(),
            FeatureOverrideField::Hidden => self.hidden.is_some(),
            FeatureOverrideField::OffsetPt => self.offset_pt.is_some(),
        };
        if let Some(both) = self.clear.iter().find(|f| given(**f)) {
            let name = serde_json::to_value(both)
                .ok()
                .and_then(|v| v.as_str().map(str::to_owned))
                .unwrap_or_default();
            return Err(problem("/clear", format!("{name} is both set and cleared")));
        }
        if let Some(offset) = self.offset_pt
            && !offset
                .iter()
                .all(|v| v.is_finite() && v.abs() <= MAX_OFFSET_PT)
        {
            return Err(problem(
                "/offset_pt",
                format!("an offset is two finite numbers of at most {MAX_OFFSET_PT} pt"),
            ));
        }
        let mut next = current.clone();
        for field in &self.clear {
            match field {
                FeatureOverrideField::Fill => next.fill = None,
                FeatureOverrideField::Stroke => next.stroke = None,
                FeatureOverrideField::Hidden => next.hidden = false,
                FeatureOverrideField::OffsetPt => next.offset_pt = None,
            }
        }
        next.fill = self.fill.or(next.fill);
        next.stroke = self.stroke.or(next.stroke);
        next.hidden = self.hidden.unwrap_or(next.hidden);
        next.offset_pt = self.offset_pt.or(next.offset_pt);
        Ok(next)
    }
}

/// What a set or remove did: whether it changed the document, the
/// feature's override now (`None` when it has none in the scope) and what
/// to know about its key.
#[derive(Debug, Clone, PartialEq, Serialize, schemars::JsonSchema)]
pub struct FeatureOverrideEdit {
    pub changed: bool,
    pub layer_id: String,
    pub key: String,
    /// The column the key is a value of; `None` for `rowid`.
    pub key_column: Option<String>,
    /// `layer`, or `frame:<id>`.
    pub scope: String,
    #[serde(rename = "override")]
    pub feature_override: Option<FeatureOverride>,
    pub warnings: Vec<String>,
}

/// Where an effective value comes from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum FeatureOverrideOrigin {
    Frame,
    Layer,
    Rule,
}

/// One field's effective value and its origin.
#[derive(Debug, Clone, PartialEq, Serialize, schemars::JsonSchema)]
pub struct FeatureOverrideValue<T> {
    pub value: T,
    pub origin: FeatureOverrideOrigin,
}

/// Every field's effective value.
#[derive(Debug, Clone, PartialEq, Serialize, schemars::JsonSchema)]
pub struct FeatureOverrideFields {
    /// The fill colour; `null` when the rule has no fill.
    pub fill: FeatureOverrideValue<Option<Color>>,
    /// The stroke colour; `null` when the rule has no stroke.
    pub stroke: FeatureOverrideValue<Option<Color>>,
    /// Hidden by an override, or by no rule drawing the feature.
    pub hidden: FeatureOverrideValue<bool>,
    pub offset_pt: FeatureOverrideValue<[f64; 2]>,
}

/// `feature.override.get`: one feature's effective representation.
#[derive(Debug, Clone, PartialEq, Serialize, schemars::JsonSchema)]
pub struct FeatureOverrideReport {
    pub layer_id: String,
    pub key: String,
    pub key_column: Option<String>,
    pub scope: String,
    /// The feature's `rowid`; `None` when the key names no feature now.
    pub rowid: Option<i64>,
    /// The rule that draws it on top, if any.
    pub rule: Option<String>,
    /// The scale the rule was resolved at.
    pub scale_denominator: f64,
    pub fields: FeatureOverrideFields,
    pub warnings: Vec<String>,
}

/// One stored override.
#[derive(Debug, Clone, PartialEq, Serialize, schemars::JsonSchema)]
pub struct FeatureOverrideEntry {
    pub scope: String,
    pub key: String,
    #[serde(rename = "override")]
    pub feature_override: FeatureOverride,
}

/// `feature.override.list`: a layer's overrides, layer-wide first, in key
/// order, then each frame's.
#[derive(Debug, Clone, PartialEq, Serialize, schemars::JsonSchema)]
pub struct FeatureOverrideList {
    pub layer_id: String,
    pub key_column: Option<String>,
    pub overrides: Vec<FeatureOverrideEntry>,
}

/// A resolved target: the layer, its table and key column, the scope.
pub(crate) struct Target {
    pub(crate) layer: LayerId,
    table: String,
    pub(crate) key_column: Option<String>,
    pub(crate) scope: FeatureScope,
    pub(crate) warnings: Vec<String>,
}

impl Session {
    pub(crate) fn feature_target(
        &self,
        layer_id: &str,
        frame_id: Option<&str>,
    ) -> Result<Target, SessionError> {
        let id = self.existing_layer(layer_id)?;
        let layer = self
            .project
            .layer(id)
            .ok_or_else(|| SessionError::LayerNotFound(layer_id.to_string()))?;
        let table = match &layer.kind {
            LayerKind::Vector {
                source: VectorSource::Table { table, .. },
                ..
            } => table.clone(),
            LayerKind::Vector {
                source: VectorSource::Tiles { .. },
                ..
            } => {
                return Err(problem(
                    "/layer_id",
                    format!(
                        "layer “{}” is a tile layer: its features have no stable key to override",
                        layer.name
                    ),
                ));
            }
            LayerKind::Vector { .. } => {
                return Err(problem(
                    "/layer_id",
                    format!(
                        "layer “{}” reads a file, not a table of the project database",
                        layer.name
                    ),
                ));
            }
            _ => return Err(SessionError::NotVectorLayer(layer_id.to_string())),
        };
        let scope = match frame_id {
            None => FeatureScope::Layer,
            Some(frame) => {
                let art: ArtId = frame
                    .parse()
                    .map_err(|_| SessionError::ArtNotFound(frame.to_string()))?;
                let node = self
                    .project
                    .art(art)
                    .ok_or_else(|| SessionError::ArtNotFound(frame.to_string()))?;
                if !matches!(node.kind, ArtKind::Frame { .. }) {
                    return Err(problem(
                        "/frame_id",
                        format!("“{}” is not a map frame", node.name),
                    ));
                }
                FeatureScope::Frame(art)
            }
        };
        let db = self.db.as_ref().ok_or(SessionError::NoDatabase)?;
        let columns = db.describe(&table)?;
        let has = |c: &str| columns.iter().any(|col| col.name == c);
        let mut warnings = Vec::new();
        let overrides = &layer.feature_overrides;
        let key_column = if !overrides.is_empty() {
            if let Some(c) = &overrides.key_column
                && !has(c)
            {
                return Err(problem(
                    "/layer_id",
                    format!(
                        "the feature overrides of layer “{}” are keyed by column “{c}”, which its \
                         table does not have; remove them to start again",
                        layer.name
                    ),
                ));
            }
            overrides.key_column.clone()
        } else if let Some(descriptor) = &layer.derived_result {
            let carto_core::derived::DerivedRecipe::ExtractV1 { key_column, .. } =
                &descriptor.recipe;
            Some(key_column.clone())
        } else {
            let catalog = self
                .layer_source(layer_id)
                .ok()
                .flatten()
                .and_then(|r| r.snapshot.feature_key)
                .map(|k| k.column);
            match catalog {
                Some(c) if has(&c) => Some(c),
                Some(c) => {
                    warnings.push(format!(
                        "the source's feature key column “{c}” is not in the layer's table"
                    ));
                    None
                }
                None => None,
            }
        };
        if key_column.is_none() {
            warnings.push(
                "keyed by rowid; a reimport or refresh does not keep it, so the override may \
                 then name another feature"
                    .into(),
            );
        }
        Ok(Target {
            layer: id,
            table,
            key_column,
            scope,
            warnings,
        })
    }

    /// The rowid feature `key` names: refused at `/key` when it names none
    /// or several.
    fn feature_rows(&self, target: &Target, key: &str) -> Result<Option<(i64, u64)>, SessionError> {
        validate_key(key, target.key_column.is_none()).map_err(|e| problem("/key", e))?;
        let db = self.db.as_ref().ok_or(SessionError::NoDatabase)?;
        Ok(db
            .feature_key_counts(&target.table, target.key_column.as_deref(), &[key])?
            .pop()
            .map(|(_, id, count)| (id, count)))
    }

    pub(crate) fn one_rowid(&self, target: &Target, key: &str) -> Result<i64, SessionError> {
        let rows = self.feature_rows(target, key)?;
        Self::unique_rowid(target, key, rows)
    }

    fn unique_rowid(
        target: &Target,
        key: &str,
        rows: Option<(i64, u64)>,
    ) -> Result<i64, SessionError> {
        let by = match &target.key_column {
            Some(c) => format!("{c} “{key}”"),
            None => format!("rowid {key}"),
        };
        match rows {
            Some((id, 1)) => Ok(id),
            None => Err(problem("/key", format!("no feature has {by}"))),
            Some((_, count)) => Err(problem(
                "/key",
                format!("{count} features have {by}; an override's key must name one"),
            )),
        }
    }

    fn feature_edit(
        &self,
        target: &Target,
        key: &str,
        changed: bool,
        warnings: Vec<String>,
    ) -> FeatureOverrideEdit {
        self.scoped_edit(
            target.layer,
            target.scope,
            target.key_column.clone(),
            key,
            changed,
            warnings,
        )
    }

    fn scoped_edit(
        &self,
        id: LayerId,
        scope: FeatureScope,
        key_column: Option<String>,
        key: &str,
        changed: bool,
        warnings: Vec<String>,
    ) -> FeatureOverrideEdit {
        let layer = self.project.layer(id);
        FeatureOverrideEdit {
            changed,
            layer_id: id.to_string(),
            key: key.to_string(),
            key_column,
            scope: scope.name(),
            feature_override: layer
                .and_then(|l| l.feature_overrides.get(scope, key))
                .cloned(),
            warnings,
        }
    }

    /// A frame-local override changes what that frame draws, so a locked
    /// frame (or one in a locked group) refuses it, as
    /// `art.frame_override.set` does. A frame that is gone has no lock.
    pub(crate) fn check_scope_unlocked(&self, scope: FeatureScope) -> Result<(), SessionError> {
        match scope {
            FeatureScope::Layer => Ok(()),
            FeatureScope::Frame(art) => self.check_art_unlocked(art),
        }
    }

    /// The scope `frame_id` names when it already holds an override of
    /// `key`, whether or not the frame or the key column is still there.
    fn stored_scope(&self, id: LayerId, frame_id: Option<&str>, key: &str) -> Option<FeatureScope> {
        let overrides = &self.project.layer(id)?.feature_overrides;
        let scope = match frame_id {
            None => FeatureScope::Layer,
            Some(frame) => FeatureScope::Frame(frame.parse().ok()?),
        };
        overrides.get(scope, key).is_some().then_some(scope)
    }

    /// Set fields of one feature's override (see [`FeatureOverridePatch`])
    /// as one undo step, layer-wide or, with `frame_id`, in that map frame
    /// only. Returns `changed: false`, recording nothing, when the override
    /// would not change. Refused when the layer or the frame is locked, for
    /// a key that names no feature or several, for a new key on a layer
    /// that already holds [`MAX_FEATURE_OVERRIDES`], and for an offset that
    /// is not finite or over [`MAX_OFFSET_PT`].
    pub fn feature_override_set(
        &mut self,
        layer_id: &str,
        key: &str,
        frame_id: Option<&str>,
        patch: FeatureOverridePatch,
    ) -> Result<FeatureOverrideEdit, SessionError> {
        self.feature_override_set_for(layer_id, key, frame_id, patch, EditIntent::Manual)
    }

    pub(crate) fn feature_override_set_for(
        &mut self,
        layer_id: &str,
        key: &str,
        frame_id: Option<&str>,
        patch: FeatureOverridePatch,
        intent: EditIntent,
    ) -> Result<FeatureOverrideEdit, SessionError> {
        let target = self.feature_target(layer_id, frame_id)?;
        self.check_unlocked(target.layer)?;
        self.check_scope_unlocked(target.scope)?;
        self.one_rowid(&target, key)?;
        let current = self
            .project
            .layer(target.layer)
            .and_then(|l| l.feature_overrides.get(target.scope, key))
            .cloned();
        let next = patch.apply(&current.clone().unwrap_or_default())?;
        let next = (!next.is_empty()).then_some(next);
        if current == next {
            let warnings = target.warnings.clone();
            return Ok(self.feature_edit(&target, key, false, warnings));
        }
        if current.is_none()
            && let Some(layer) = self.project.layer(target.layer)
            && layer.feature_overrides.len() >= MAX_FEATURE_OVERRIDES
        {
            return Err(problem(
                "/key",
                format!(
                    "layer “{}” already holds {MAX_FEATURE_OVERRIDES} feature overrides, the \
                     most a layer holds; remove one first",
                    layer.name
                ),
            ));
        }
        self.check_feature_override_constraints(layer_id, intent)?;
        let command = SetFeatureOverride::new(
            target.layer,
            target.scope,
            key,
            next,
            target.key_column.clone(),
        );
        let changed = self.execute_command(Some(Box::new(command)))?;
        let warnings = target.warnings.clone();
        Ok(self.feature_edit(&target, key, changed, warnings))
    }

    /// Remove one feature's override in the scope, as one undo step: it
    /// draws as its rule (and, in a frame, the layer-wide override) says.
    /// `changed: false` when it had none. Refused when the layer or the
    /// frame is locked. A stored override is removed even when its key
    /// names no feature any more, its frame was deleted or the layer's
    /// table lost its key column.
    pub fn feature_override_remove(
        &mut self,
        layer_id: &str,
        key: &str,
        frame_id: Option<&str>,
    ) -> Result<FeatureOverrideEdit, SessionError> {
        self.feature_override_remove_for(layer_id, key, frame_id, EditIntent::Manual)
    }

    pub(crate) fn feature_override_remove_for(
        &mut self,
        layer_id: &str,
        key: &str,
        frame_id: Option<&str>,
        intent: EditIntent,
    ) -> Result<FeatureOverrideEdit, SessionError> {
        let id = self.existing_layer(layer_id)?;
        // A stored override can always be removed, even once its frame is
        // deleted or its key column has left the table: only the layer's
        // and the frame's locks and the constraints apply.
        let Some(scope) = self.stored_scope(id, frame_id, key) else {
            let target = self.feature_target(layer_id, frame_id)?;
            self.check_unlocked(target.layer)?;
            self.check_scope_unlocked(target.scope)?;
            validate_key(key, target.key_column.is_none()).map_err(|e| problem("/key", e))?;
            // A removal warns about nothing a set would.
            return Ok(self.feature_edit(&target, key, false, Vec::new()));
        };
        self.check_unlocked(id)?;
        self.check_scope_unlocked(scope)?;
        self.check_feature_override_constraints(layer_id, intent)?;
        let key_column = self
            .project
            .layer(id)
            .and_then(|l| l.feature_overrides.key_column.clone());
        let command = SetFeatureOverride::new(id, scope, key, None, key_column.clone());
        let changed = self.execute_command(Some(Box::new(command)))?;
        Ok(self.scoped_edit(id, scope, key_column, key, changed, Vec::new()))
    }

    /// One feature's effective fill, stroke, hidden and offset, each with
    /// its origin (`frame`, `layer` or `rule`; see the module
    /// documentation), in the layer-wide scope or in map frame `frame_id`.
    pub fn feature_override_get(
        &self,
        layer_id: &str,
        key: &str,
        frame_id: Option<&str>,
    ) -> Result<FeatureOverrideReport, SessionError> {
        let mut target = self.feature_target(layer_id, frame_id)?;
        let layer = self
            .project
            .layer(target.layer)
            .ok_or_else(|| SessionError::LayerNotFound(layer_id.to_string()))?;
        let overrides = &layer.feature_overrides;
        let layer_o = overrides.layer.get(key);
        let frame_o = match target.scope {
            FeatureScope::Layer => None,
            FeatureScope::Frame(_) => overrides.get(target.scope, key),
        };
        let rows = self.feature_rows(&target, key)?;
        let rowid = if rows.is_none() && (layer_o.is_some() || frame_o.is_some()) {
            target.warnings.push(format!(
                "no feature has key “{key}” now; its override draws nothing"
            ));
            None
        } else {
            Some(Self::unique_rowid(&target, key, rows)?)
        };
        let db = self.db.as_ref().ok_or(SessionError::NoDatabase)?;
        // The rule at the scale the scope is drawn at: a frame's own, in
        // its CRS, or the map view's at the default export size.
        let (project, vp) = match target.scope {
            FeatureScope::Frame(art) => {
                let Some(ArtKind::Frame { w, h, view, .. }) =
                    self.project.art(art).map(|n| &n.kind)
                else {
                    return Err(SessionError::ArtNotFound(art.to_string()));
                };
                let (project, _) = carto_render::page::frame::frame_project(&self.project, view);
                let degrees =
                    carto_data::geographic_degrees_per_unit(&project.crs.to_auth_string());
                let vp = carto_render::page::frame::frame_viewport(view, *w, *h, degrees);
                (project, vp)
            }
            FeatureScope::Layer => (
                std::borrow::Cow::Borrowed(&self.project),
                Viewport::fit(self.project.view.extent, RULE_VIEW_SIZE.0, RULE_VIEW_SIZE.1),
            ),
        };
        let scale_denominator = carto_render::map_scale_denominator(&project, &vp);
        let rule = match rowid {
            Some(id) => carto_render::scene::rule_symbol_with_geometry(
                db,
                &project,
                layer,
                &vp,
                id,
                frame_o
                    .and_then(|o| o.geometry.as_ref())
                    .or_else(|| layer_o.and_then(|o| o.geometry.as_ref())),
            )?,
            None => carto_render::scene::RuleSymbol::default(),
        };
        fn pick<T>(frame: Option<T>, layer: Option<T>, rule: T) -> FeatureOverrideValue<T> {
            match (frame, layer) {
                (Some(value), _) => FeatureOverrideValue {
                    value,
                    origin: FeatureOverrideOrigin::Frame,
                },
                (None, Some(value)) => FeatureOverrideValue {
                    value,
                    origin: FeatureOverrideOrigin::Layer,
                },
                (None, None) => FeatureOverrideValue {
                    value: rule,
                    origin: FeatureOverrideOrigin::Rule,
                },
            }
        }
        let fields = FeatureOverrideFields {
            fill: pick(
                frame_o.and_then(|o| o.fill).map(Some),
                layer_o.and_then(|o| o.fill).map(Some),
                rule.fill,
            ),
            stroke: pick(
                frame_o.and_then(|o| o.stroke).map(Some),
                layer_o.and_then(|o| o.stroke).map(Some),
                rule.stroke,
            ),
            hidden: pick(
                frame_o.filter(|o| o.hidden).map(|_| true),
                layer_o.filter(|o| o.hidden).map(|_| true),
                rowid.is_some() && rule.rule.is_none(),
            ),
            offset_pt: pick(
                frame_o.and_then(|o| o.offset_pt),
                layer_o.and_then(|o| o.offset_pt),
                [0.0, 0.0],
            ),
        };
        Ok(FeatureOverrideReport {
            layer_id: target.layer.to_string(),
            key: key.to_string(),
            key_column: target.key_column,
            scope: target.scope.name(),
            rowid,
            rule: rule.rule,
            scale_denominator,
            fields,
            warnings: target.warnings,
        })
    }

    /// A vector layer's stored feature overrides, layer-wide first, then
    /// each frame's, each in key order.
    pub fn feature_override_list(
        &self,
        layer_id: &str,
    ) -> Result<FeatureOverrideList, SessionError> {
        let id = self.existing_layer(layer_id)?;
        let layer = self
            .project
            .layer(id)
            .ok_or_else(|| SessionError::LayerNotFound(layer_id.to_string()))?;
        if !matches!(layer.kind, LayerKind::Vector { .. }) {
            return Err(SessionError::NotVectorLayer(layer_id.to_string()));
        }
        let o = &layer.feature_overrides;
        let scoped = std::iter::once((FeatureScope::Layer, &o.layer)).chain(
            o.frames
                .iter()
                .map(|(frame, map)| (FeatureScope::Frame(*frame), map)),
        );
        let overrides = scoped
            .flat_map(|(scope, map)| {
                map.iter().map(move |(key, o)| FeatureOverrideEntry {
                    scope: scope.name(),
                    key: key.clone(),
                    feature_override: o.clone(),
                })
            })
            .collect();
        Ok(FeatureOverrideList {
            layer_id: id.to_string(),
            key_column: o.key_column.clone(),
            overrides,
        })
    }
}

#[cfg(test)]
mod tests;
