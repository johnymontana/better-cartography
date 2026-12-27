//! Store fixed cuts and category keys in a #27 StylePreset. On another
//! layer, reuse the presentation settings with explicit field bindings.
//! The receiving layer supplies its own mark and labels.
use super::{Binding, MAX_CATEGORY_BYTES, Method, ThematicSpec};
use crate::library::ColorRamp;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct FixedDomain {
    pub cuts: Vec<f64>,
    pub categories: Vec<String>,
    /// Representative values travel with a fixed magnitude domain, including
    /// across layers where a class is empty. Explicit overrides take priority.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub size_samples: Vec<f64>,
}

impl FixedDomain {
    pub(super) fn validate(&self, spec: &ThematicSpec) -> Result<(), String> {
        if !self.size_samples.is_empty()
            && (spec.method == Method::Categorical
                || self.size_samples.len() != self.cuts.len() + 1
                || self
                    .size_samples
                    .iter()
                    .enumerate()
                    .any(|(i, x)| !x.is_finite() || self.cuts.partition_point(|cut| x >= cut) != i))
        {
            return Err("Keep one finite legend sample within each fixed numeric class.".into());
        }
        if spec.method == Method::Categorical {
            if !self.cuts.is_empty()
                || self.categories.is_empty()
                || self.categories.len() > usize::from(spec.classes)
                || self.categories.windows(2).any(|pair| pair[0] >= pair[1])
                || self
                    .categories
                    .iter()
                    .any(|key| key.len() > MAX_CATEGORY_BYTES || key.contains('\0'))
            {
                return Err("The preset needs distinct, sorted categories.".into());
            }
        } else if !self.categories.is_empty()
            || self.cuts.len() >= usize::from(spec.classes)
            || self.cuts.iter().any(|cut| !cut.is_finite())
            || self.cuts.windows(2).any(|pair| pair[0] >= pair[1])
            || spec.method == Method::Manual && self.cuts != spec.breaks
        {
            return Err("The preset needs a compatible, increasing numeric domain.".into());
        }
        Ok(())
    }
}

impl Binding {
    pub fn fixed_spec(&self) -> ThematicSpec {
        let mut spec = self.spec.clone();
        spec.fixed_domain = Some(FixedDomain {
            cuts: self
                .classes
                .iter()
                .filter_map(|entry| entry.upper_exclusive)
                .collect(),
            size_samples: self
                .sizes
                .iter()
                .flat_map(|report| report.entries.iter().filter_map(|e| e.value))
                .collect(),
            categories: self
                .classes
                .iter()
                .filter_map(|entry| entry.category.clone())
                .collect(),
        });
        spec
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Field {
    pub name: String,
    pub data_type: String,
    pub sql: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Starter {
    pub id: String,
    pub name: String,
    pub description: String,
    pub geometry: String,
    pub spec: ThematicSpec,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Catalog {
    pub fields: Vec<Field>,
    pub starters: Vec<Starter>,
    pub palettes: Vec<ColorRamp>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum ReusePolicy {
    Fixed,
    Recalculate,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Rebind {
    /// Exact field names, never interpreted as expressions.
    pub field: String,
    pub denominator: Option<String>,
    pub policy: ReusePolicy,
}

pub fn rebind(
    mut spec: ThematicSpec,
    request: Rebind,
    fields: &[Field],
) -> Result<ThematicSpec, String> {
    spec.validate()?;
    let bind = |name: &str| {
        fields
            .iter()
            .find(|f| f.name == name)
            .map(|f| f.sql.clone())
            .ok_or_else(|| format!("Select an existing field for “{name}”."))
    };
    spec.value_sql = bind(&request.field)?;
    if spec.denominator_sql.is_some() != request.denominator.is_some() {
        return Err("Match the preset’s normalization with an explicit denominator field.".into());
    }
    spec.denominator_sql = request.denominator.as_deref().map(bind).transpose()?;
    match request.policy {
        ReusePolicy::Fixed if spec.fixed_domain.is_none() && spec.method != Method::Manual => {
            return Err(
                "This starter has no saved breaks. Calculate them on the new field.".into(),
            );
        }
        ReusePolicy::Fixed => (),
        ReusePolicy::Recalculate => spec.fixed_domain = None,
    }
    spec.validate()?;
    Ok(spec)
}
