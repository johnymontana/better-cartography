//! Per-feature representation overrides (#876): one feature of a vector
//! layer drawn with another fill or stroke colour, hidden, or its symbol
//! displaced by a distance in points, without touching its source row.
//!
//! An override is keyed by the feature's source key: the value of the
//! layer's catalog feature key column ([`FeatureOverrides::key_column`],
//! e.g. `NE_ID` for Natural Earth), as text, so it survives a refresh that
//! keeps the key; or, for a layer without one, by its `rowid`
//! (`key_column` `None`), which a reimport or refresh does not keep. Keys
//! are strings either way, as JSON object keys are.
//!
//! Overrides are layer-wide ([`FeatureOverrides::layer`]) or local to one
//! map frame ([`FeatureOverrides::frames`], keyed by the frame's
//! [`ArtId`]). A frame draws its own over the layer-wide ones, field by
//! field ([`FeatureOverride::over`]); the map view and map exports draw only
//! the layer-wide ones, so a frame-local edit reaches no other output
//! ([`for_frame`]).
//!
//! The renderer applies them after a feature's rule is resolved
//! (`carto_render::scene`): `fill` replaces the colour of its fills,
//! hatches and marker fills, `stroke` that of its strokes and marker
//! outlines, `hidden` drops its symbol and label, and `offset_pt` moves its
//! symbol, not its label, by `[dx, dy]` points, x right and y down (ADR
//! 0015). Label overrides (`LayerKind::Vector::label_overrides`) are
//! separate and unchanged.

use std::borrow::Cow;
use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::art::{ArtId, MAX_PAGE_SIDE_PT};
use crate::project::{Layer, LayerKind, Project};
use crate::style::Color;

/// The longest key, in bytes.
pub const MAX_KEY_BYTES: usize = 256;
/// The most overrides one layer holds, over every scope.
pub const MAX_FEATURE_OVERRIDES: usize = 10_000;
/// The largest displacement on either axis, in points: one of the largest
/// page side.
pub const MAX_OFFSET_PT: f64 = MAX_PAGE_SIDE_PT;

/// One feature's override. Every field is optional; one that is its
/// default leaves the rule's value.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct FeatureOverride {
    /// Replaces the colour of the feature's fills, hatches and marker fills.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fill: Option<Color>,
    /// Replaces the colour of its strokes and marker outlines.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stroke: Option<Color>,
    /// Draws neither its symbol nor its label.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub hidden: bool,
    /// Moves its symbol (not its label) by `[dx, dy]` points, x right and
    /// y down, each at most [`MAX_OFFSET_PT`] in magnitude.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub offset_pt: Option<[f64; 2]>,
}

impl FeatureOverride {
    /// Whether it changes nothing: every field is its default.
    pub fn is_empty(&self) -> bool {
        *self == FeatureOverride::default()
    }

    /// Whether it recolours anything.
    pub fn recolours(&self) -> bool {
        self.fill.is_some() || self.stroke.is_some()
    }

    /// `self` drawn over `base`, field by field: a field `self` sets wins,
    /// and a feature either hides is hidden.
    pub fn over(&self, base: &FeatureOverride) -> FeatureOverride {
        FeatureOverride {
            fill: self.fill.or(base.fill),
            stroke: self.stroke.or(base.stroke),
            hidden: self.hidden || base.hidden,
            offset_pt: self.offset_pt.or(base.offset_pt),
        }
    }

    /// Refuse a displacement that is not finite or too large.
    pub fn validate(&self) -> Result<(), String> {
        if let Some(offset) = self.offset_pt
            && !offset
                .iter()
                .all(|v| v.is_finite() && v.abs() <= MAX_OFFSET_PT)
        {
            return Err(format!(
                "offset_pt must be two finite numbers of at most {MAX_OFFSET_PT} pt"
            ));
        }
        Ok(())
    }
}

/// Where an override applies: the whole layer, or one map frame.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum FeatureScope {
    Layer,
    Frame(ArtId),
}

impl FeatureScope {
    /// `layer`, or `frame:<id>`: how reports name it.
    pub fn name(&self) -> String {
        match self {
            FeatureScope::Layer => "layer".into(),
            FeatureScope::Frame(id) => format!("frame:{id}"),
        }
    }
}

/// A vector layer's feature overrides (see the module documentation).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct FeatureOverrides {
    /// The column whose value (as text) keys every override: the layer's
    /// catalog feature key when the first override was set. `None` keys
    /// them by `rowid`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub key_column: Option<String>,
    /// Layer-wide overrides, per key.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub layer: BTreeMap<String, FeatureOverride>,
    /// Overrides of one map frame, per frame id and key, drawn over the
    /// layer-wide ones in that frame only.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub frames: BTreeMap<ArtId, BTreeMap<String, FeatureOverride>>,
}

impl FeatureOverrides {
    /// No override in any scope.
    pub fn is_empty(&self) -> bool {
        self.layer.is_empty() && self.frames.values().all(BTreeMap::is_empty)
    }

    /// How many overrides there are, over every scope.
    pub fn len(&self) -> usize {
        self.layer.len() + self.frames.values().map(BTreeMap::len).sum::<usize>()
    }

    /// The overrides of one scope, if it has any.
    pub fn scope(&self, scope: FeatureScope) -> Option<&BTreeMap<String, FeatureOverride>> {
        match scope {
            FeatureScope::Layer => Some(&self.layer),
            FeatureScope::Frame(id) => self.frames.get(&id),
        }
    }

    /// The override of `key` in `scope`, as stored.
    pub fn get(&self, scope: FeatureScope, key: &str) -> Option<&FeatureOverride> {
        self.scope(scope)?.get(key)
    }

    /// Set (`Some`) or remove (`None`) the override of `key` in `scope`,
    /// returning the one it replaces. A frame left without overrides is
    /// dropped, so the stored form never holds an empty frame.
    pub fn set(
        &mut self,
        scope: FeatureScope,
        key: &str,
        next: Option<FeatureOverride>,
    ) -> Option<FeatureOverride> {
        let map = match scope {
            FeatureScope::Layer => &mut self.layer,
            FeatureScope::Frame(id) => self.frames.entry(id).or_default(),
        };
        let previous = match next {
            Some(o) => map.insert(key.to_string(), o),
            None => map.remove(key),
        };
        if let FeatureScope::Frame(id) = scope
            && self.frames.get(&id).is_some_and(BTreeMap::is_empty)
        {
            self.frames.remove(&id);
        }
        previous
    }

    /// What frame `frame` draws: its overrides over the layer-wide ones,
    /// as the layer-wide overrides of a copy without frames.
    pub fn in_frame(&self, frame: ArtId) -> FeatureOverrides {
        let mut layer = self.layer.clone();
        for (key, local) in self.frames.get(&frame).into_iter().flatten() {
            let base = layer.get(key).cloned().unwrap_or_default();
            layer.insert(key.clone(), local.over(&base));
        }
        FeatureOverrides {
            key_column: self.key_column.clone(),
            layer,
            frames: BTreeMap::new(),
        }
    }

    /// Check the overrides of a layer of kind `kind`: vector layers only,
    /// at most [`MAX_FEATURE_OVERRIDES`], every key 1 to [`MAX_KEY_BYTES`]
    /// printable bytes (an integer when keyed by `rowid`) and every
    /// displacement finite and bounded.
    pub fn validate_for(&self, kind: &LayerKind) -> Result<(), String> {
        if self.is_empty() {
            return Ok(());
        }
        if !matches!(kind, LayerKind::Vector { .. }) {
            return Err(format!(
                "only vector layers have feature overrides, not a {} layer",
                kind.type_name()
            ));
        }
        if let Some(column) = &self.key_column
            && (column.is_empty() || column.len() > MAX_KEY_BYTES)
        {
            return Err("the feature key column must be 1 to 256 bytes".into());
        }
        if self.len() > MAX_FEATURE_OVERRIDES {
            return Err(format!(
                "a layer holds at most {MAX_FEATURE_OVERRIDES} feature overrides"
            ));
        }
        let scopes = std::iter::once(&self.layer).chain(self.frames.values());
        for map in scopes {
            for (key, o) in map {
                validate_key(key, self.key_column.is_none())?;
                o.validate().map_err(|e| format!("feature “{key}”: {e}"))?;
            }
        }
        Ok(())
    }
}

/// Refuse a key that is empty, longer than [`MAX_KEY_BYTES`] or holds a
/// control character, and one that is not an integer when `rowid` keys it.
pub fn validate_key(key: &str, by_rowid: bool) -> Result<(), String> {
    if key.is_empty() || key.len() > MAX_KEY_BYTES || key.chars().any(char::is_control) {
        return Err(format!(
            "a feature key is 1 to {MAX_KEY_BYTES} printable bytes"
        ));
    }
    if by_rowid && key.parse::<i64>().is_err() {
        return Err(format!(
            "feature key “{key}” is not a rowid, and the layer has no key column"
        ));
    }
    Ok(())
}

/// `project` as map frame `frame` draws it: each layer's overrides of the
/// frame folded over its layer-wide ones ([`FeatureOverrides::in_frame`]).
/// Borrowed unchanged when no layer has overrides of that frame; a clone
/// otherwise, so the document itself is never changed.
pub fn for_frame(project: Cow<'_, Project>, frame: ArtId) -> Cow<'_, Project> {
    fn local(layers: &[Layer], frame: ArtId) -> bool {
        layers.iter().any(|l| {
            l.feature_overrides.frames.contains_key(&frame)
                || l.children().is_some_and(|c| local(c, frame))
        })
    }
    fn fold(layers: &mut [Layer], frame: ArtId) {
        for layer in layers {
            if !layer.feature_overrides.frames.is_empty() {
                layer.feature_overrides = layer.feature_overrides.in_frame(frame);
            }
            if let Some(children) = layer.children_mut() {
                fold(children, frame);
            }
        }
    }
    if !local(&project.layers, frame) {
        return project;
    }
    let mut owned = project.into_owned();
    fold(&mut owned.layers, frame);
    Cow::Owned(owned)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::project::{Layer, VectorSource};
    use crate::{Crs, VectorStyle};

    fn red() -> FeatureOverride {
        FeatureOverride {
            fill: Some(Color::rgb(0xcc, 0, 0)),
            ..FeatureOverride::default()
        }
    }

    fn vector(name: &str) -> Layer {
        Layer::vector(
            name,
            VectorSource::Table {
                table: "countries".into(),
                geometry_column: "geom".into(),
                crs: Crs::default(),
                derived: None,
            },
            VectorStyle::default(),
        )
    }

    /// Overrides on a top-level layer and on one inside a group (read
    /// through serde's buffered content) round-trip exactly, frame keys
    /// included; a layer without any writes no field.
    #[test]
    fn overrides_round_trip_at_the_top_level_and_in_a_group() {
        let frame = ArtId::new();
        let mut top = vector("Countries");
        top.feature_overrides.key_column = Some("NE_ID".into());
        top.feature_overrides
            .set(FeatureScope::Layer, "1159320379", Some(red()));
        let mut nested = vector("Nested");
        nested.feature_overrides.set(
            FeatureScope::Frame(frame),
            "3",
            Some(FeatureOverride {
                stroke: Some(Color::BLACK),
                hidden: true,
                offset_pt: Some([2.5, -4.0]),
                ..FeatureOverride::default()
            }),
        );
        let plain = vector("Plain");
        let mut p = Project::new("Overrides");
        p.layers = vec![top, Layer::group("Group", vec![nested, plain])];
        let json = p.to_json().unwrap();
        assert!(json.contains(r#""feature_overrides""#), "{json}");
        assert!(json.contains(r##""fill": "#cc0000""##), "{json}");
        assert!(json.contains(&format!(r#""{frame}""#)), "{json}");
        let back = Project::from_json(&json).unwrap();
        assert_eq!(back, p);
        let plain = serde_json::to_value(&p.layers[1].children().unwrap()[1]).unwrap();
        assert!(plain.get("feature_overrides").is_none(), "{plain}");
    }

    #[test]
    fn unknown_fields_bad_offsets_and_non_vector_layers_are_refused() {
        let mut p = Project::new("Bad");
        let mut layer = vector("Countries");
        layer.feature_overrides.layer.insert(
            "1".into(),
            FeatureOverride {
                offset_pt: Some([f64::MAX, 0.0]),
                ..FeatureOverride::default()
            },
        );
        p.layers.push(layer);
        let e = p.validate_terrain_storage().unwrap_err();
        assert!(e.contains("offset_pt"), "{e}");
        p.layers[0].feature_overrides.layer.clear();
        p.layers[0]
            .feature_overrides
            .layer
            .insert("ITA".into(), red());
        let e = p.validate_terrain_storage().unwrap_err();
        assert!(e.contains("not a rowid"), "{e}");
        let mut group = Layer::group("Group", vec![]);
        group.feature_overrides.layer.insert("1".into(), red());
        p.layers = vec![group];
        let e = p.validate_terrain_storage().unwrap_err();
        assert!(e.contains("only vector layers"), "{e}");
        let bad: Result<FeatureOverride, _> = serde_json::from_str(r##"{"fill":"#c00","x":1}"##);
        assert!(bad.is_err());
    }

    /// A frame draws its own over the layer-wide overrides, field by
    /// field; the project is cloned only for a frame that has overrides,
    /// and the clone has no frame overrides left.
    #[test]
    fn a_frame_folds_its_overrides_over_the_layer_wide_ones() {
        let (a, b) = (ArtId::new(), ArtId::new());
        let mut layer = vector("Countries");
        let o = &mut layer.feature_overrides;
        o.set(
            FeatureScope::Layer,
            "1",
            Some(FeatureOverride {
                stroke: Some(Color::WHITE),
                offset_pt: Some([1.0, 1.0]),
                ..red()
            }),
        );
        o.set(
            FeatureScope::Frame(a),
            "1",
            Some(FeatureOverride {
                fill: Some(Color::BLACK),
                ..FeatureOverride::default()
            }),
        );
        o.set(
            FeatureScope::Frame(a),
            "2",
            Some(FeatureOverride {
                hidden: true,
                ..FeatureOverride::default()
            }),
        );
        let mut p = Project::new("Frames");
        p.layers = vec![Layer::group("Group", vec![layer])];
        let folded = for_frame(Cow::Borrowed(&p), a);
        assert!(matches!(folded, Cow::Owned(_)));
        let got = &folded.layers[0].children().unwrap()[0].feature_overrides;
        assert!(got.frames.is_empty());
        assert_eq!(
            got.layer["1"],
            FeatureOverride {
                fill: Some(Color::BLACK),
                stroke: Some(Color::WHITE),
                hidden: false,
                offset_pt: Some([1.0, 1.0]),
            }
        );
        assert!(got.layer["2"].hidden);
        assert!(matches!(for_frame(Cow::Borrowed(&p), b), Cow::Borrowed(_)));
        // Removing a frame's last override drops the frame.
        let o = &mut p.layers[0].children_mut().unwrap()[0].feature_overrides;
        o.set(FeatureScope::Frame(a), "1", None);
        o.set(FeatureScope::Frame(a), "2", None);
        assert!(o.frames.is_empty());
        assert!(!o.is_empty());
    }
}
