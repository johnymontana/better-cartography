//! Frozen thematic classification (#439). A binding is a recipe plus the
//! exact thresholds used to generate ordinary style rules. View changes,
//! layer refresh and reopening never estimate thresholds.
use crate::measurement::MeasurementPolicy;
use crate::style::{Color, Rule, SymbolLayer};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

mod breaks;
pub mod magnitude;
pub mod reuse;
pub use breaks::estimate;

pub const MAX_ROWS: usize = 100_000;
pub const MAX_CLASSES: usize = 24;
pub const MAX_CATEGORY_BYTES: usize = 128;
pub const VERSION: u8 = 1;

/// Quantiles keep ties at nearest ranks together, then start the next
/// class at the next distinct observed value. Exact cuts enter the higher class.
/// Natural breaks minimize weighted within-class SSE over distinct values,
/// choosing the earliest last split on exact ties. Both coalesce tied cuts.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Method {
    Categorical,
    Manual,
    EqualInterval,
    Quantile,
    NaturalBreaks,
}

/// The source is an existing DuckDB scalar expression. A column is simply
/// a quoted identifier. Density and a supplied ratio denominator are exclusive.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ThematicSpec {
    #[schemars(length(min = 1, max = 512))]
    pub value_sql: String,
    pub method: Method,
    /// Requested class count, or maximum category count for categorical.
    #[schemars(range(min = 1, max = 24))]
    pub classes: u8,
    /// Strictly increasing, finite cut points for manual classes.
    #[serde(default)]
    #[schemars(length(max = 23))]
    pub breaks: Vec<f64>,
    pub denominator_sql: Option<String>,
    #[serde(default)]
    pub per_square_km: bool,
    pub units: String,
    pub low: Color,
    pub high: Color,
    #[serde(default)]
    pub reverse: bool,
    pub null_color: Color,
    pub invalid_color: Color,
    /// Magnitude circle sizes, in addition to class colours.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub size: Option<magnitude::SizeSpec>,
    /// The actual ramp travels with the recipe; later library revisions never recolour old maps.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub palette: Option<crate::library::ColorRamp>,
    /// Present only when deliberately reusing an existing domain.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fixed_domain: Option<reuse::FixedDomain>,
}

impl ThematicSpec {
    pub fn validate(&self) -> Result<(), String> {
        if let Some(domain) = &self.fixed_domain {
            domain.validate(self)?;
        }
        if let Some(palette) = &self.palette {
            if !(2..=64).contains(&palette.stops.len())
                || palette.name.is_empty()
                || palette.name.len() > 128
                || palette.source.len() > 256
            {
                return Err("Choose a named palette with 2–64 stops.".into());
            }
            if palette.kind == crate::library::RampKind::Qualitative
                && (self.method != Method::Categorical
                    || usize::from(self.classes) > palette.stops.len())
            {
                return Err(
                    "Use categorical colors with no more classes than distinct palette stops."
                        .into(),
                );
            }
        }
        if let Some(size) = &self.size {
            size.validate(self)?;
        }
        let expression = |s: &str| !s.trim().is_empty() && s.len() <= 512 && !s.contains('\0');
        if !expression(&self.value_sql)
            || self
                .denominator_sql
                .as_deref()
                .is_some_and(|s| !expression(s))
            || self.units.len() > 64
            || self.units.chars().any(char::is_control)
        {
            return Err(
                "Supply SQL expressions of 1–512 bytes and up to 64 bytes of units.".into(),
            );
        }
        if !(1..=MAX_CLASSES).contains(&usize::from(self.classes)) {
            return Err(format!("Choose 1–{MAX_CLASSES} classes."));
        }
        if self.method == Method::Manual {
            if self.breaks.len() + 1 != usize::from(self.classes)
                || self.breaks.iter().any(|v| !v.is_finite())
                || self.breaks.windows(2).any(|pair| pair[0] >= pair[1])
            {
                return Err(
                    "Manual breaks need one fewer finite, increasing cuts than classes.".into(),
                );
            }
        } else if !self.breaks.is_empty() {
            return Err("Only manual classes take explicit cuts.".into());
        }
        if self.per_square_km && self.denominator_sql.is_some()
            || self.method == Method::Categorical
                && (self.per_square_km || self.denominator_sql.is_some())
        {
            return Err(
                "Choose one numeric normalization. Categories cannot be normalized.".into(),
            );
        }
        Ok(())
    }

    fn color(&self, i: usize, count: usize) -> Color {
        let t = i as f64 / count.saturating_sub(1).max(1) as f64;
        let (low, high, t) = if let Some(palette) = &self.palette {
            let i = if self.reverse { count - 1 - i } else { i };
            let t = i as f64 / count.saturating_sub(1).max(1) as f64;
            if palette.kind == crate::library::RampKind::Qualitative {
                return palette.stops[i];
            }
            let step = t * (palette.stops.len() - 1) as f64;
            let from = (step.floor() as usize).min(palette.stops.len() - 2);
            (
                palette.stops[from],
                palette.stops[from + 1],
                step - from as f64,
            )
        } else if self.reverse {
            (self.high, self.low, t)
        } else {
            (self.low, self.high, t)
        };
        let lerp = |a: u8, b: u8| (f64::from(a) * (1. - t) + f64::from(b) * t).round() as u8;
        Color::rgba(
            lerp(low.r, high.r),
            lerp(low.g, high.g),
            lerp(low.b, high.b),
            lerp(low.a, high.a),
        )
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Density {
    pub policy: MeasurementPolicy,
    pub source_crs: String,
    pub geometry_column: String,
    /// Required for a planar source. Never multiply square degrees by a constant.
    pub metres_per_unit: Option<f64>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum BreakPolicy {
    Fixed,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ThematicClass {
    /// Layer-local stable category or ordinal identity. The bounds are
    /// explicit so an open tail still classifies new outliers on refresh.
    pub id: String,
    pub label: String,
    pub lower_inclusive: Option<f64>,
    pub upper_exclusive: Option<f64>,
    pub category: Option<String>,
    pub color: Color,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Summary {
    pub rows: usize,
    pub minimum: Option<f64>,
    pub maximum: Option<f64>,
    pub negative: usize,
    pub nulls: usize,
    pub zero_denominators: usize,
    pub non_finite: usize,
    pub invalid: usize,
    pub excluded: usize,
    /// Numeric histogram, left-closed bins spanning minimum to maximum.
    /// The last bin includes the maximum. Constant values use one bin.
    pub histogram: Vec<usize>,
    /// Same order as classes, including explicit zero counts.
    pub counts: Vec<usize>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Binding {
    pub algorithm_version: u8,
    pub break_policy: BreakPolicy,
    pub input_revision: u64,
    pub spec: ThematicSpec,
    pub density: Option<Density>,
    pub classes: Vec<ThematicClass>,
    pub summary: Summary,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sizes: Option<magnitude::SizeReport>,
    /// The original symbol, including labels and the scale range, is
    /// retained for recalculation without ever touching the table.
    pub template: Rule,
}

/// Observation from a typed, bounded read. The relationship between null
/// and invalid is the same in this histogram and the generated filters.
#[derive(Debug, Clone, PartialEq)]
pub enum Observation {
    Number(f64),
    Category(String),
    Null,
    Invalid,
    NonFinite,
    ZeroDenominator,
}

impl Binding {
    pub fn class_id(&self, row: &Observation) -> &str {
        let classes = &self.classes;
        match row {
            Observation::Number(n) if self.spec.method != Method::Categorical => classes
                .iter()
                .find(|c| c.upper_exclusive.is_none_or(|cut| *n < cut)),
            Observation::Category(s) if self.spec.method == Method::Categorical => {
                classes.iter().find(|c| c.category.as_ref() == Some(s))
            }
            Observation::Null => return "null",
            _ => None,
        }
        .map_or("invalid", |c| c.id.as_str())
    }

    pub fn validate(&self) -> Result<(), String> {
        self.spec.validate()?;
        if self.algorithm_version != VERSION
            || self.classes.is_empty()
            || self.classes.len() > usize::from(self.spec.classes)
            || self.summary.counts.len() != self.classes.len()
            || self.summary.rows > MAX_ROWS
            || self.summary.histogram.len() > 10
            || self.summary.excluded > self.summary.rows
            || self
                .summary
                .counts
                .iter()
                .try_fold(self.summary.excluded, |s, v| s.checked_add(*v))
                != Some(self.summary.rows)
            || self.spec.per_square_km != self.density.is_some()
            || self.template.filter.is_some()
        {
            return Err("Invalid thematic recipe, version or class counts.".into());
        }
        let summary = &self.summary;
        let valid = summary.rows - summary.excluded;
        let total = |values: &[usize]| values.iter().try_fold(0usize, |s, v| s.checked_add(*v));
        let categorical = self.spec.method == Method::Categorical;
        if valid == 0
            || summary.negative > valid
            || total(&[
                summary.nulls,
                summary.zero_denominators,
                summary.non_finite,
                summary.invalid,
            ]) != Some(summary.excluded)
            || match (summary.minimum, summary.maximum) {
                (None, None) => {
                    !categorical || !summary.histogram.is_empty() || summary.negative != 0
                }
                (Some(lo), Some(hi)) => {
                    categorical
                        || !lo.is_finite()
                        || !hi.is_finite()
                        || lo > hi
                        || summary.histogram.len() != if lo == hi { 1 } else { 10 }
                        || total(&summary.histogram) != Some(valid)
                }
                _ => true,
            }
        {
            return Err("Invalid thematic domain, exclusions or histogram.".into());
        }
        if let Some(d) = &self.density {
            d.policy.validate()?;
            if d.geometry_column.is_empty()
                || d.geometry_column.len() > 512
                || d.geometry_column.contains('\0')
                || d.metres_per_unit.is_some_and(|x| !x.is_finite() || x <= 0.)
                || match d.policy.method {
                    crate::measurement::MeasurementMethod::Ellipsoidal => {
                        d.source_crs != "EPSG:4326" || d.metres_per_unit.is_some()
                    }
                    crate::measurement::MeasurementMethod::Planar => {
                        d.policy.processing_crs.as_ref() != Some(&d.source_crs)
                            || d.metres_per_unit.is_none()
                    }
                }
            {
                return Err("Invalid thematic density measurement policy.".into());
            }
        }
        let categories: Vec<_> = self
            .classes
            .iter()
            .filter_map(|c| c.category.clone())
            .collect();
        let cuts: Vec<_> = self
            .classes
            .iter()
            .filter_map(|c| c.upper_exclusive)
            .collect();
        if categories
            .iter()
            .any(|v| v.len() > MAX_CATEGORY_BYTES || v.contains('\0'))
            || categories.windows(2).any(|w| w[0] >= w[1])
            || cuts.iter().any(|v| !v.is_finite())
            || cuts.windows(2).any(|w| w[0] >= w[1])
            || self.spec.method == Method::Manual && cuts != self.spec.breaks
            || self
                .spec
                .fixed_domain
                .as_ref()
                .is_some_and(|fixed| fixed.cuts != cuts || fixed.categories != categories)
            || self.classes != classes(&self.spec, &categories, &cuts)
        {
            return Err("Invalid thematic thresholds, colours or identities.".into());
        }
        self.validate_sizes()
    }
}

fn classes(spec: &ThematicSpec, categories: &[String], cuts: &[f64]) -> Vec<ThematicClass> {
    if spec.method == Method::Categorical {
        return categories
            .iter()
            .enumerate()
            .map(|(i, value)| ThematicClass {
                id: format!("category:{value}"),
                label: format!("Category “{value}”"),
                lower_inclusive: None,
                upper_exclusive: None,
                category: Some(value.clone()),
                color: spec.color(i, categories.len()),
            })
            .collect();
    }
    let suffix = if spec.units.is_empty() {
        String::new()
    } else {
        format!(" {}", spec.units)
    };
    (0..=cuts.len())
        .map(|i| {
            let lower_inclusive = i.checked_sub(1).map(|index| cuts[index]);
            let upper_exclusive = cuts.get(i).copied();
            let label = match (lower_inclusive, upper_exclusive) {
                (None, None) => "All values".into(),
                (None, Some(b)) => format!("< {b}"),
                (Some(a), None) => format!("≥ {a}"),
                (Some(a), Some(b)) => format!("≥ {a} to < {b}"),
            };
            ThematicClass {
                id: format!("bin:{i}"),
                label: format!("{label}{suffix}"),
                lower_inclusive,
                upper_exclusive,
                category: None,
                color: spec.color(i, cuts.len() + 1),
            }
        })
        .collect()
}

/// Recolour the first solid fill, marker, or stroke. Preserve subordinate
/// strokes, scale constraints, the label stack and all layer-level settings.
pub fn recolor(rule: &mut Rule, color: Color) -> Result<(), String> {
    for layer in &mut rule.symbol.layers {
        match layer {
            SymbolLayer::Fill(fill) if fill.gradient.is_none() => fill.color = color.into(),
            SymbolLayer::Marker(marker) => marker.fill = color.into(),
            SymbolLayer::Stroke(stroke) if stroke.gradient.is_none() => stroke.color = color.into(),
            SymbolLayer::Label(_) => continue,
            _ => {
                return Err(
                    "Choose a simple solid fill, line or marker style before classifying.".into(),
                );
            }
        }
        return Ok(());
    }
    Err("Add a solid fill, line or marker before classifying.".into())
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Review {
    pub document_id: crate::DocumentId,
    pub layer_id: crate::LayerId,
    pub revision: u64,
    pub spec: ThematicSpec,
    pub fingerprint: String,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Preview {
    pub review: Review,
    pub classes: Vec<ThematicClass>,
    pub summary: Summary,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sizes: Option<magnitude::SizeReport>,
    /// Valid numeric zeros are classified observations, distinct from zero divisors.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub zero_values: Option<usize>,
    pub previous: Option<Summary>,
    /// Count where the fixed and proposed classes differ over today's
    /// rows, only meaningful when expression and normalization agree.
    pub membership_changes: Option<usize>,
    pub affected_legends: Vec<crate::ArtId>,
}

#[derive(JsonSchema)]
pub struct ThematicSchema {
    pub probe: magnitude::SizeProbe,
    pub effective_sizes: magnitude::EffectiveSizes,
    pub inspection: Inspection,
    pub library: reuse::Catalog,
    pub rebind: reuse::Rebind,
    pub spec: ThematicSpec,
    pub binding: Binding,
    pub preview: Preview,
    pub review: Review,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Inspection {
    pub revision: u64,
    pub binding: Option<Box<Binding>>,
}
