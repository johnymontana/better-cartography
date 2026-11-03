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
//!
//! Representation nodes (#902) are retained in the vector table's source
//! CRS. A refresh checks their source WKB digest. A changed path is held
//! for explicit re-editing against the new source. Other appearance fields
//! continue to apply when the key remains unique.
//!
//! A source refresh (#883) carries the appearance overrides across by key: one whose
//! key names exactly one feature on both sides stays where it is; one whose
//! feature is gone, or whose key names several features after the refresh,
//! moves to [`FeatureOverrides::conflicts`], where it draws nothing until it
//! is kept (left inactive, the decision recorded), relinked to another key
//! or reset. The renderer reads only `layer` and `frames`, so a conflict is
//! inert, and a key a later release brings back does not quietly revive it.

mod geometry;
pub use geometry::{
    GeometryOverride, MAX_LAYER_REPRESENTATION_VERTICES, MAX_REPRESENTATION_VERTICES, SourcePath,
};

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
    /// A source-linked edited path, scoped like the other fields.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub geometry: Option<GeometryOverride>,
}

impl FeatureOverride {
    /// Whether it changes nothing: every field is its default.
    pub fn is_empty(&self) -> bool {
        *self == FeatureOverride::default()
    }

    /// Whether the feature also has styling to retain separately from its nodes.
    pub fn has_appearance(&self) -> bool {
        self.recolours() || self.hidden || self.offset_pt.is_some()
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
            geometry: self.geometry.as_ref().or(base.geometry.as_ref()).cloned(),
        }
    }

    /// Refuse a displacement that is not finite or too large.
    pub fn validate(&self) -> Result<(), String> {
        if let Some(path) = &self.geometry {
            path.validate()?;
        }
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

impl std::str::FromStr for FeatureScope {
    type Err = String;

    /// The inverse of [`FeatureScope::name`].
    fn from_str(s: &str) -> Result<Self, Self::Err> {
        if s == "layer" {
            return Ok(FeatureScope::Layer);
        }
        s.strip_prefix("frame:")
            .and_then(|id| id.parse().ok())
            .map(FeatureScope::Frame)
            .ok_or_else(|| format!("a scope is “layer” or “frame:<id>”, not “{s}”"))
    }
}

/// A [`FeatureScope`] stored as its [`name`](FeatureScope::name).
mod scope_text {
    use super::FeatureScope;
    use serde::{Deserialize, Deserializer, Serializer};

    pub fn serialize<S: Serializer>(scope: &FeatureScope, s: S) -> Result<S::Ok, S::Error> {
        s.serialize_str(&scope.name())
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<FeatureScope, D::Error> {
        let text = String::deserialize(d)?;
        text.parse().map_err(serde::de::Error::custom)
    }
}

/// Why a refresh could not carry an override to exactly one feature.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum FeatureOverrideConflictReason {
    /// Its feature is gone: no feature of the new release has its key
    /// (or the key named no feature before the refresh).
    Orphaned,
    /// Its key names several features, before or after the refresh.
    Ambiguous,
    /// The key still matches but its source path differs from the accepted base.
    GeometryChanged,
}

/// An override a refresh held back (see the module documentation): kept
/// as it was, drawn nowhere, until it is kept, relinked or reset.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct FeatureOverrideConflict {
    /// `layer`, or `frame:<id>`: the scope it applied in.
    #[serde(with = "scope_text")]
    #[schemars(with = "String")]
    pub scope: FeatureScope,
    /// Its key, as stored before the refresh (a value of
    /// [`FeatureOverrides::key_column`], or a rowid of the table before it).
    pub key: String,
    pub reason: FeatureOverrideConflictReason,
    /// The release of the source the override was made against: the one
    /// the refresh replaced.
    pub from_release: String,
    #[serde(rename = "override")]
    pub feature_override: FeatureOverride,
    /// Whether it was kept on purpose: left inactive, the decision made.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub kept: bool,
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
    /// Overrides a refresh could not carry to exactly one feature (#883),
    /// in the order they arose, at most one per scope and key. Never
    /// drawn.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub conflicts: Vec<FeatureOverrideConflict>,
}

impl FeatureOverrides {
    /// No override in any scope and no conflict.
    pub fn is_empty(&self) -> bool {
        self.layer.is_empty()
            && self.frames.values().all(BTreeMap::is_empty)
            && self.conflicts.is_empty()
    }

    /// How many overrides there are, over every scope, conflicts included:
    /// what [`MAX_FEATURE_OVERRIDES`] bounds.
    pub fn len(&self) -> usize {
        self.layer.len()
            + self.frames.values().map(BTreeMap::len).sum::<usize>()
            + self.conflicts.len()
    }

    /// Every active override with its scope: layer-wide first, then each
    /// frame's, each in key order.
    pub fn active(&self) -> impl Iterator<Item = (FeatureScope, &String, &FeatureOverride)> {
        let layer = self.layer.iter().map(|(k, o)| (FeatureScope::Layer, k, o));
        let frames = self.frames.iter().flat_map(|(frame, map)| {
            map.iter()
                .map(move |(k, o)| (FeatureScope::Frame(*frame), k, o))
        });
        layer.chain(frames)
    }

    /// Active and held representation paths share the same per-layer budget.
    pub fn geometries(&self) -> impl Iterator<Item = &GeometryOverride> {
        self.active()
            .map(|(_, _, value)| value)
            .chain(self.conflicts.iter().map(|c| &c.feature_override))
            .filter_map(|value| value.geometry.as_ref())
    }

    pub(crate) fn validate_geometry_capacity(
        &self,
        removed: usize,
        added: usize,
    ) -> Result<(), String> {
        let vertices = self
            .geometries()
            .map(|g| g.path.vertex_count())
            .sum::<usize>()
            - removed
            + added;
        if vertices > MAX_LAYER_REPRESENTATION_VERTICES {
            Err(format!(
                "a layer can retain at most {MAX_LAYER_REPRESENTATION_VERTICES} edited representation vertices"
            ))
        } else {
            Ok(())
        }
    }

    /// Held nodes a uniquely resolved *current* row may reconcile. A matched
    /// changed base followed its feature through refresh. An orphaned or
    /// ambiguous rowid can instead be recycled for a different feature.
    pub fn held_geometry(
        &self,
        scope: FeatureScope,
        key: &str,
    ) -> Option<&FeatureOverrideConflict> {
        self.conflict(scope, key).filter(|c| {
            c.feature_override.geometry.is_some()
                && (c.reason == FeatureOverrideConflictReason::GeometryChanged
                    || self.key_column.is_some())
        })
    }

    /// The position of the conflict of `key` in `scope`, if there is one.
    pub fn conflict_index(&self, scope: FeatureScope, key: &str) -> Option<usize> {
        self.conflicts
            .iter()
            .position(|c| c.scope == scope && c.key == key)
    }

    /// The conflict of `key` in `scope`, if there is one.
    pub fn conflict(&self, scope: FeatureScope, key: &str) -> Option<&FeatureOverrideConflict> {
        self.conflict_index(scope, key).map(|i| &self.conflicts[i])
    }

    /// Hold `conflict` back, replacing an older conflict of the same scope
    /// and key: the newer override is the one set last.
    pub fn push_conflict(&mut self, conflict: FeatureOverrideConflict) {
        match self.conflict_index(conflict.scope, &conflict.key) {
            Some(i) => self.conflicts[i] = conflict,
            None => self.conflicts.push(conflict),
        }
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
            conflicts: Vec::new(),
        }
    }

    /// Check the overrides of a layer of kind `kind`: vector layers only,
    /// at most [`MAX_FEATURE_OVERRIDES`] (conflicts included), every key 1
    /// to [`MAX_KEY_BYTES`] printable bytes (an integer when keyed by
    /// `rowid`), every displacement finite and bounded, and at most one
    /// conflict per scope and key.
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
        if self.geometries().next().is_some()
            && !matches!(
                kind,
                LayerKind::Vector {
                    source: crate::VectorSource::Table { .. },
                    ..
                }
            )
        {
            return Err(
                "edited representation nodes require a project database vector table".into(),
            );
        }
        self.validate_geometry_capacity(0, 0)?;
        let scopes = std::iter::once(&self.layer).chain(self.frames.values());
        for map in scopes {
            for (key, o) in map {
                validate_key(key, self.key_column.is_none())?;
                o.validate().map_err(|e| format!("feature “{key}”: {e}"))?;
            }
        }
        let mut seen = std::collections::HashSet::new();
        for c in &self.conflicts {
            let key = &c.key;
            if c.reason == FeatureOverrideConflictReason::GeometryChanged
                && (c.feature_override.geometry.is_none() || c.feature_override.has_appearance())
            {
                return Err(format!(
                    "the changed-geometry conflict of feature “{key}” must hold only its retained path"
                ));
            }
            validate_key(key, self.key_column.is_none())?;
            c.feature_override
                .validate()
                .map_err(|e| format!("feature “{key}”: {e}"))?;
            if c.from_release.len() > MAX_KEY_BYTES {
                return Err(format!(
                    "the release of the conflict of “{key}” is longer than {MAX_KEY_BYTES} bytes"
                ));
            }
            if !seen.insert((c.scope, key.as_str())) {
                return Err(format!(
                    "feature “{key}” has two conflicts in scope {}",
                    c.scope.name()
                ));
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
    owned.refresh_schema_version();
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

    #[test]
    fn nested_active_and_held_nodes_choose_the_smallest_lossless_reader() {
        let schema = jsonschema::validator_for(&crate::schema::project().to_value()).unwrap();
        let mut p = Project::new("Readers");
        let mut layer = vector("Roads");
        let id = layer.id;
        let frame = ArtId::new();
        let edited = FeatureOverride {
            geometry: Some(GeometryOverride {
                base_hash: "c".repeat(64),
                crs: Crs::WGS84,
                path: SourcePath::LineString(vec![[1., 2.], [2., 3.]]),
            }),
            ..Default::default()
        };
        layer
            .feature_overrides
            .set(FeatureScope::Frame(frame), "0", Some(edited.clone()));
        p.layers.push(Layer::group("Nested", vec![layer]));
        p.refresh_schema_version();
        assert_eq!(p.schema_version, 12);
        let v = serde_json::to_value(&p).unwrap();
        assert!(schema.is_valid(&v), "nested frame path requires reader 12");
        assert_eq!(serde_json::from_value::<Project>(v).unwrap(), p);
        let visibility = crate::visibility::VisibilitySettings::montana_atlas(p.document_id);
        p.set_visibility(Some(visibility));
        assert_eq!(p.schema_version, 12);
        let edited_group = p.layers[0].id;
        let mut terrain = Layer::group("Relief and contours", vec![]);
        terrain.source = Some(crate::LayerSource::TerrainSurfaceV1 {
            recipe: crate::TerrainSurfaceRecipe {
                source_layer: crate::LayerId::new(),
                azimuth_deg: 315.,
                altitude_deg: 45.,
                z_factor: 1.,
                fill_small_voids: false,
                contour_interval_m: 10.,
            },
        });
        let terrain_id = terrain.id;
        p.attach(None, 1, terrain).unwrap();
        let removed = p.detach(edited_group).unwrap();
        assert_eq!(p.schema_version, 8);
        assert!(schema.is_valid(&serde_json::to_value(&p).unwrap()));
        p.attach(None, 0, removed).unwrap();
        assert_eq!(p.schema_version, 12);
        // A parent with effects cannot hide a newer reader required by a descendant.
        use crate::art::{Effect, EffectKind, effects::EdgeLight};
        p.layer_mut(edited_group)
            .unwrap()
            .effects
            .push(Effect::new(EffectKind::InnerGlow(EdgeLight {
                size_pt: 2.,
                choke: 0.,
                opacity: 0.5,
                color: crate::color::ColorValue::rgb(Color::BLACK),
                blend: Default::default(),
            })));
        p.refresh_schema_version();
        assert_eq!(p.schema_version, 12);
        let o = &mut p.layer_mut(id).unwrap().feature_overrides;
        o.set(FeatureScope::Frame(frame), "0", None);
        o.push_conflict(FeatureOverrideConflict {
            scope: FeatureScope::Frame(frame),
            key: "0".into(),
            reason: FeatureOverrideConflictReason::GeometryChanged,
            from_release: "v1".into(),
            feature_override: edited,
            kept: true,
        });
        p.refresh_schema_version();
        assert_eq!(p.schema_version, 12);
        p.measurement_policy = Some(crate::measurement::MeasurementPolicy::default());
        p.refresh_schema_version();
        assert_eq!(p.schema_version, 12);
        let hash = "1".repeat(64);
        let mut sheet = crate::art::Page::new("Sources", [420., 594.]);
        sheet.items.push(crate::art::ArtNode::new(
            "Relief",
            crate::art::ArtKind::Image {
                asset: "relief.png".into(),
                sha256: hash.clone(),
                px: [2, 2],
                crop_px: [0., 0., 2., 2.],
                w: 20.,
                h: 20.,
                profile: None,
                link: Some(crate::art::image::ImageLink {
                    bookmark: uuid::Uuid::new_v4(),
                    last_hash: hash,
                    portability: crate::art::image::ImagePortability::Permitted,
                }),
                source_name: "relief.png".into(),
            },
        ));
        p.pages.push(sheet);
        p.refresh_schema_version();
        assert_eq!(
            p.schema_version, 12,
            "linked artwork must not hide a held path"
        );
        let held = serde_json::to_value(&p).unwrap();
        assert!(schema.is_valid(&held), "held path requires reader 12");
        assert_eq!(serde_json::from_value::<Project>(held.clone()).unwrap(), p);
        for bad_version in [6, 7, 8, 9, 10, 11, 13] {
            let mut bad = held.clone();
            bad["schema_version"] = bad_version.into();
            assert!(
                !schema.is_valid(&bad),
                "schema admitted reader {bad_version}"
            );
            assert!(
                serde_json::from_value::<Project>(bad).is_err(),
                "{bad_version}"
            );
        }
        // Page paint takes precedence over the separately held representation geometry.
        use crate::art::{Appearance, ArtKind, ArtNode, Page};
        let mut page = Page::new("Paint", [100., 100.]);
        let mut patch = ArtNode::new(
            "Key",
            ArtKind::Rect {
                w: 12.,
                h: 8.,
                corner: 0.,
            },
        );
        patch.appearance = Appearance::fill(serde_json::from_value(serde_json::json!({
            "type":"gradient", "shape":"linear", "units":"object", "start":[0.,0.], "end":[1.,0.],
            "stops":[{"offset":0.,"color":"#000000"},{"offset":1.,"color":"#ffffff"}]
        })).unwrap());
        page.items.push(patch);
        p.pages.push(page);
        p.refresh_schema_version();
        assert_eq!(p.schema_version, 13);
        let painted = serde_json::to_value(&p).unwrap();
        assert!(schema.is_valid(&painted));
        assert_eq!(
            serde_json::from_value::<Project>(painted.clone()).unwrap(),
            p
        );
        let mut too_old = painted;
        too_old["schema_version"] = 12.into();
        assert!(!schema.is_valid(&too_old));
        assert!(serde_json::from_value::<Project>(too_old).is_err());
        {
            // A detailed stroke nested in the page and a held road edit both survive reopen.
            use crate::art::{AppearanceSlot, SlotId, SlotKind, StrokeAlign};
            use crate::{Appearance, ArtKind, ArtNode, Page, Paint};
            let mut page = Page::new("Inset", [180., 120.]);
            let mut casing = ArtNode::new(
                "Casing",
                ArtKind::Rect {
                    w: 20.,
                    h: 20.,
                    corner: 0.,
                },
            );
            let mut stroke = SlotKind::stroke(4.);
            if let SlotKind::Stroke { align, .. } = &mut stroke {
                *align = StrokeAlign::Inside;
            }
            casing.appearance = Appearance::from_slots(vec![AppearanceSlot::new(
                SlotId::new(),
                stroke,
                Paint::solid(Color::BLACK),
            )]);
            let casing_id = casing.id;
            page.items.push(ArtNode::new(
                "Inset key",
                ArtKind::Group {
                    children: vec![casing],
                    clip: None,
                    mask: None,
                },
            ));
            p.pages.push(page);
            p.refresh_schema_version();
            assert_eq!(p.schema_version, 15);
            let combined = serde_json::to_value(&p).unwrap();
            assert!(schema.is_valid(&combined));
            assert_eq!(Project::from_json(&combined.to_string()).unwrap(), p);
            for wrong in [9, 10, 11, 12, 13, 14] {
                let mut bad = combined.clone();
                bad["schema_version"] = wrong.into();
                assert!(!schema.is_valid(&bad));
                assert!(Project::from_json(&bad.to_string()).is_err());
            }
            // Clear the casing through the real appearance command. The paint,
            // held road geometry and parent glow remain present on every edit.
            let appearance = p.art(casing_id).unwrap().appearance.clone();
            let mut history = crate::command::History::new();
            history
                .execute(
                    &mut p,
                    Box::new(crate::command::SetArtAppearance::new(
                        casing_id,
                        appearance,
                        Appearance::fill(Paint::solid(Color::BLACK)),
                    )),
                )
                .unwrap();
            assert_eq!(p.schema_version, 13);
            assert!(schema.is_valid(&serde_json::to_value(&p).unwrap()));
            history.undo(&mut p).unwrap();
            assert_eq!(p.schema_version, 15);
            assert!(schema.is_valid(&serde_json::to_value(&p).unwrap()));
            history.redo(&mut p).unwrap();
            assert_eq!(p.schema_version, 13);
            p.pages.pop();
            p.refresh_schema_version();
            assert_eq!(p.schema_version, 13);
        }
        p.pages.pop();
        p.refresh_schema_version();
        assert_eq!(p.schema_version, 12);
        p.layer_mut(id).unwrap().feature_overrides.conflicts.clear();
        p.refresh_schema_version();
        assert_eq!(p.schema_version, 11);
        let effects = serde_json::to_value(&p).unwrap();
        assert!(schema.is_valid(&effects));
        assert_eq!(serde_json::from_value::<Project>(effects).unwrap(), p);
        p.layer_mut(edited_group).unwrap().effects.clear();
        p.refresh_schema_version();
        assert_eq!(p.schema_version, 10, "removing effects retains the link");
        let linked = serde_json::to_value(&p).unwrap();
        assert!(schema.is_valid(&linked));
        assert_eq!(
            serde_json::from_value::<Project>(linked.clone()).unwrap(),
            p
        );
        for wrong in [9, 11, 12] {
            let mut invalid = linked.clone();
            invalid["schema_version"] = wrong.into();
            assert!(!schema.is_valid(&invalid));
            assert!(serde_json::from_value::<Project>(invalid).is_err());
        }
        p.pages.clear();
        p.refresh_schema_version();
        assert_eq!(p.schema_version, 9);
        let measured = serde_json::to_value(&p).unwrap();
        assert!(schema.is_valid(&measured));
        assert_eq!(serde_json::from_value::<Project>(measured).unwrap(), p);
        p.measurement_policy = None;
        p.refresh_schema_version();
        assert_eq!(p.schema_version, 8);
        assert!(schema.is_valid(&serde_json::to_value(&p).unwrap()));
        p.detach(terrain_id).unwrap();
        assert_eq!(p.schema_version, 7);
        assert!(schema.is_valid(&serde_json::to_value(&p).unwrap()));
        p.set_visibility(None);
        assert_eq!(p.schema_version, 6);
        assert!(schema.is_valid(&serde_json::to_value(&p).unwrap()));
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
                geometry: None,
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
    /// #883: held-back overrides round-trip with their scope as text, are
    /// never drawn (`in_frame` leaves them out), count toward the cap and
    /// are validated like active ones, at most one per scope and key.
    #[test]
    fn conflicts_round_trip_count_and_validate() {
        let frame = ArtId::new();
        let mut layer = vector("Places");
        let o = &mut layer.feature_overrides;
        o.key_column = Some("id".into());
        o.set(FeatureScope::Layer, "A", Some(red()));
        let held = |scope, key: &str, reason| FeatureOverrideConflict {
            scope,
            key: key.into(),
            reason,
            from_release: "v1".into(),
            feature_override: red(),
            kept: false,
        };
        o.push_conflict(held(
            FeatureScope::Layer,
            "C",
            FeatureOverrideConflictReason::Orphaned,
        ));
        o.push_conflict(held(
            FeatureScope::Frame(frame),
            "F",
            FeatureOverrideConflictReason::Ambiguous,
        ));
        assert_eq!(o.len(), 3);
        assert!(!o.is_empty());
        assert_eq!(o.active().count(), 1);
        let mut p = Project::new("Conflicts");
        p.layers.push(layer);
        let json = p.to_json().unwrap();
        assert!(
            json.contains(&format!(r#""scope": "frame:{frame}""#)),
            "{json}"
        );
        assert!(json.contains(r#""reason": "ambiguous""#), "{json}");
        assert!(!json.contains(r#""kept""#), "{json}");
        let back = Project::from_json(&json).unwrap();
        assert_eq!(back, p);
        let o = &mut p.layers[0].feature_overrides;
        assert!(o.in_frame(frame).conflicts.is_empty());
        assert!(o.in_frame(frame).layer.contains_key("A"));
        // A newer conflict of the same scope and key replaces the older.
        let mut newer = held(
            FeatureScope::Layer,
            "C",
            FeatureOverrideConflictReason::Ambiguous,
        );
        newer.from_release = "v2".into();
        o.push_conflict(newer);
        assert_eq!(o.conflicts.len(), 2);
        assert_eq!(
            o.conflict(FeatureScope::Layer, "C").unwrap().from_release,
            "v2"
        );
        p.validate_terrain_storage().unwrap();
        // Two of one scope and key, a bad key and a bad scope are refused.
        let o = &mut p.layers[0].feature_overrides;
        let twin = o.conflicts[0].clone();
        o.conflicts.push(twin);
        let e = p.validate_terrain_storage().unwrap_err();
        assert!(e.contains("two conflicts"), "{e}");
        p.layers[0].feature_overrides.conflicts.pop();
        p.layers[0].feature_overrides.conflicts[0].key = String::new();
        assert!(p.validate_terrain_storage().is_err());
        let bad = json.replace(&format!("frame:{frame}"), "frame:nope");
        assert!(Project::from_json(&bad).is_err());
        assert_eq!("layer".parse::<FeatureScope>(), Ok(FeatureScope::Layer));
        assert_eq!(
            format!("frame:{frame}").parse::<FeatureScope>(),
            Ok(FeatureScope::Frame(frame))
        );
        // The cap counts conflicts.
        let mut full = FeatureOverrides {
            key_column: Some("id".into()),
            ..FeatureOverrides::default()
        };
        for i in 0..MAX_FEATURE_OVERRIDES {
            full.layer.insert(i.to_string(), red());
        }
        full.push_conflict(held(
            FeatureScope::Layer,
            "x",
            FeatureOverrideConflictReason::Orphaned,
        ));
        let kind = &p.layers[0].kind;
        let e = full.validate_for(kind).unwrap_err();
        assert!(e.contains("at most 10000"), "{e}");
    }
}
