//! Named scale-dependent polygon representations. A representation is a
//! geometry-only rendering companion to one layer. Attributes, feature IDs,
//! ordinary exports and all geographic edits still address the source.
use crate::feature_override::{GeometryOverride, MAX_FEATURE_OVERRIDES, SourcePath};
use crate::{
    DocumentId, Layer, LayerId, LayerKind, VectorSource, derived::GENERATION_PREFIX,
    editable::Surface, feature_override::validate_key,
};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum ToleranceUnit {
    GroundMetres,
    PaperMillimetres,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct CoverageSettings {
    /// Unique on this source. A new review under the same name replaces it.
    pub name: String,
    pub key_column: String,
    pub min_scale: f64,
    pub target_scale: f64,
    pub max_scale: f64,
    pub tolerance: f64,
    pub unit: ToleranceUnit,
    /// A positive value additionally rejects narrow pre-existing gaps.
    pub gap_metres: f64,
    pub protected_keys: BTreeSet<String>,
    pub enabled: bool,
}
impl CoverageSettings {
    pub fn validate(&self) -> Result<(), String> {
        validate_key(&self.key_column, false)?;
        if self.name.trim() != self.name
            || self.name.is_empty()
            || self.name.len() > 128
            || self.name.chars().any(char::is_control)
        {
            return Err(
                "Give the representation a printable name of 1 to 128 bytes without outer spaces."
                    .into(),
            );
        }
        if !(self.min_scale >= 1.
            && self.min_scale <= self.target_scale
            && self.target_scale <= self.max_scale
            && self.max_scale <= 1e10)
        {
            return Err(
                "Use ordered denominators from 1 to ten billion, with the target inside the range."
                    .into(),
            );
        }
        if !(self.tolerance > 0.
            && self.ground_metres() <= 1e6
            && self.ground_metres() > 0.
            && (0.0..=1e6).contains(&self.gap_metres))
        {
            return Err("Use a finite, positive simplification tolerance and nonnegative gap width of at most 1,000 km each.".into());
        }
        if self.protected_keys.len() > crate::editable::MAX_FEATURES {
            return Err("Too many protected features.".into());
        }
        for key in &self.protected_keys {
            validate_key(key, false)?;
        }
        Ok(())
    }
    pub fn ground_metres(&self) -> f64 {
        match self.unit {
            ToleranceUnit::GroundMetres => self.tolerance,
            ToleranceUnit::PaperMillimetres => self.tolerance * self.target_scale / 1000.,
        }
    }
    pub fn matches(&self, scale: f64) -> bool {
        self.enabled && (self.min_scale..=self.max_scale).contains(&scale)
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct CoverageCounts {
    pub rows: usize,
    pub changed: usize,
    pub source_vertices: usize,
    pub result_vertices: usize,
}

/// Frozen operation. The GEOS coverage simplifier is run on the unprotected
/// subset with exterior simplification off. Outer borders never move.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum CoverageAlgorithm {
    Duckdb156GeosInteriorV1,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct CoverageVariant {
    pub algorithm: CoverageAlgorithm,
    pub settings: CoverageSettings,
    pub table: String,
    pub crs: String,
    pub source_snapshot: String,
    pub output_snapshot: String,
    /// Manual ink over this generation only, keyed by settings.key_column.
    /// The immutable generalized table remains the reset target.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub drawings: BTreeMap<String, GeometryOverride>,
    pub counts: CoverageCounts,
}
/// Subtracting large projected coordinates can shift a fitted viewport a
/// few ulps past an inclusive endpoint. Always prefer an exact interval.
/// If two very close ranges could match by roundoff, fall back to source.
pub fn at_scale(variants: &[CoverageVariant], scale: f64) -> Option<&CoverageVariant> {
    if !scale.is_finite() || scale <= 0. {
        return None;
    }
    if let Some(exact) = variants.iter().find(|v| v.settings.matches(scale)) {
        return Some(exact);
    }
    let margin = (scale * 1e-10).clamp(1e-8, 1e-5);
    let mut candidates = variants.iter().filter(|v| {
        v.settings.enabled
            && (scale - v.settings.min_scale)
                .abs()
                .min((scale - v.settings.max_scale).abs())
                <= margin
    });
    let first = candidates.next()?;
    candidates.next().is_none().then_some(first)
}

pub fn validate_layer(layer: &Layer) -> Result<(), String> {
    if layer.coverage.is_empty() {
        return Ok(());
    }
    let LayerKind::Vector {
        source: VectorSource::Table { derived: None, .. },
        ..
    } = &layer.kind
    else {
        return Err("Scale variants require a vector table.".into());
    };
    if layer.coverage.len() > 16 || layer.derived_result.is_some() {
        return Err("Use at most sixteen scale variants on an imported table.".into());
    }
    for (index, v) in layer.coverage.iter().enumerate() {
        let a = &v.settings;
        a.validate()?;
        if v.drawings.len() > v.counts.rows.min(MAX_FEATURE_OVERRIDES) {
            return Err("Too many edited features for this scale representation.".into());
        }
        for (key, path) in &v.drawings {
            validate_key(key, false)?;
            path.validate()?;
            if path.crs.to_auth_string() != v.crs
                || !matches!(
                    path.path,
                    SourcePath::Polygon(_) | SourcePath::MultiPolygon(_)
                )
                || a.protected_keys.contains(key)
            {
                return Err(
                    "A drawing needs an unprotected polygon in the representation CRS.".into(),
                );
            }
        }
        if !v
            .table
            .strip_prefix(GENERATION_PREFIX)
            .is_some_and(|s| s.len() == 32 && s.bytes().all(|b| b.is_ascii_hexdigit()))
            || [&v.source_snapshot, &v.output_snapshot]
                .iter()
                .any(|s| s.len() != 64 || !s.bytes().all(|b| b.is_ascii_hexdigit()))
            || v.crs.is_empty()
            || v.crs.len() > 256
            || v.counts.rows == 0
            || v.counts.rows > crate::editable::MAX_FEATURES
            || v.counts.changed > v.counts.rows
            || v.counts.result_vertices < 4 * v.counts.rows
            || v.counts.result_vertices > v.counts.source_vertices
        {
            return Err("Invalid coverage generation or lineage.".into());
        }
        for old in &layer.coverage[..index] {
            let b = &old.settings;
            if a.name == b.name
                || old.table == v.table
                || (a.enabled
                    && b.enabled
                    && a.min_scale <= b.max_scale
                    && b.min_scale <= a.max_scale)
            {
                return Err("Names must be unique and enabled scale ranges must not overlap, including endpoints.".into());
            }
        }
    }
    layer
        .feature_overrides
        .validate_geometry_capacity(0, drawing_vertices(layer))
}

pub(crate) fn drawing_vertices(layer: &Layer) -> usize {
    layer
        .coverage
        .iter()
        .flat_map(|v| v.drawings.values())
        .map(|g| g.path.vertex_count())
        .sum()
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct CoverageInspection {
    pub layer_id: LayerId,
    pub revision: u64,
    pub crs: String,
    pub metres_per_unit: Option<f64>,
    pub generalize: bool,
    pub variants: Vec<CoverageVariant>,
    pub stale: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct CoverageRequest {
    pub expected_revision: u64,
    pub settings: CoverageSettings,
}
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct CoverageReview {
    pub request: CoverageRequest,
    pub layer_id: LayerId,
    pub document_id: DocumentId,
    pub fingerprint: String,
}
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct CoveragePreview {
    pub review: CoverageReview,
    pub counts: CoverageCounts,
    pub ground_metres: f64,
    pub crs: String,
    pub before: Surface,
    pub after: Surface,
    pub warnings: Vec<String>,
}
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct CoverageResult {
    pub layer_id: LayerId,
    pub name: String,
    pub revision: u64,
}
#[derive(JsonSchema)]
pub struct CoverageSchema {
    pub inspection: CoverageInspection,
    pub preview: CoveragePreview,
    pub result: CoverageResult,
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn scale_variants_convert_paper_tolerance_and_enforce_ranges() {
        let mut s = CoverageSettings {
            name: "Overview".into(),
            key_column: "area_id".into(),
            min_scale: 1000.,
            target_scale: 10000.,
            max_scale: 20000.,
            tolerance: 0.3,
            unit: ToleranceUnit::PaperMillimetres,
            gap_metres: 0.,
            protected_keys: Default::default(),
            enabled: true,
        };
        s.validate().unwrap();
        assert_eq!(s.ground_metres(), 3.);
        assert!(s.matches(1000.) && s.matches(20000.) && !s.matches(100.));
        s.enabled = false;
        assert!(!s.matches(10000.));
        s.unit = ToleranceUnit::GroundMetres;
        assert_eq!(s.ground_metres(), 0.3);
        s.target_scale = 50.;
        assert!(s.validate().is_err());
        s.target_scale = 10000.;
        s.tolerance = f64::NAN;
        assert!(s.validate().is_err());
    }
}
