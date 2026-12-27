//! Closed, versioned spatial operations. Field names are identifiers, never
//! query fragments. Feature selections and this recipe travel together.
use super::*;
mod distance;
use crate::measurement::MeasurementMethod;
pub use distance::*;

pub const RESULT_KEY: &str = "bc_id";
pub const LEFT_KEYS: &str = "bc_left_ids";
pub const RIGHT_KEYS: &str = "bc_right_ids";
pub const RESULT_GEOMETRY: &str = "bc_geometry";

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SpatialProcess {
    /// Explicitly projected EPSG coordinate system used to compute and store the result.
    pub processing_epsg: u32,
    /// None retains double precision. Otherwise snap to 10^-n source coordinate units.
    pub decimal_places: Option<u8>,
    pub operation: SpatialOperation,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SecondaryLayer {
    pub layer: LayerId,
    pub key_column: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct FieldFilter {
    pub field: String,
    pub comparison: Comparison,
    /// Exact text for equality. Ordered comparisons use a finite numeric value.
    pub value: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Comparison {
    Equal,
    NotEqual,
    Less,
    AtMost,
    Greater,
    AtLeast,
    IsNull,
    IsNotNull,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Aggregate {
    /// Leave empty only for a count of matching rows.
    pub field: Option<String>,
    pub function: Reduction,
    pub output: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Reduction {
    Count,
    Sum,
    Min,
    Max,
    Mean,
}

/// The primary geometry is the left operand of every predicate.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum SpatialPredicate {
    Intersects,
    Within,
    CoveredBy,
    Contains,
    Covers,
    Touches,
    Overlaps,
    Crosses,
    Equals,
}

fn retain_unmatched() -> bool {
    true
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "mode", rename_all = "snake_case", deny_unknown_fields)]
pub enum LocationOutput {
    Extract,
    OneToMany {
        prefix: String,
        #[serde(default = "retain_unmatched")]
        keep_unmatched: bool,
    },
    Summary {
        aggregates: Vec<Aggregate>,
        #[serde(default = "retain_unmatched")]
        keep_unmatched: bool,
    },
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum SpatialOperation {
    ByLocation {
        other: SecondaryLayer,
        predicate: SpatialPredicate,
        output: LocationOutput,
    },
    NearestJoin {
        other: SecondaryLayer,
        method: MeasurementMethod,
        unit: DistanceUnit,
        maximum: Option<f64>,
        prefix: String,
        #[serde(default = "retain_unmatched")]
        keep_unmatched: bool,
    },
    Buffer {
        settings: BufferSettings,
    },
    Measure {
        method: MeasurementMethod,
        unit: DistanceUnit,
    },
    Nearest {
        other: SecondaryLayer,
        method: MeasurementMethod,
        unit: DistanceUnit,
        maximum: Option<f64>,
    },
    Extract {
        filter: Option<FieldFilter>,
    },
    Merge {
        other: SecondaryLayer,
    },
    Clip {
        other: SecondaryLayer,
    },
    Intersect {
        other: SecondaryLayer,
        prefix: String,
    },
    Difference {
        other: SecondaryLayer,
    },
    Dissolve {
        group_by: Vec<String>,
        aggregates: Vec<Aggregate>,
    },
}

impl SpatialOperation {
    pub fn other(&self) -> Option<&SecondaryLayer> {
        match self {
            Self::ByLocation { other, .. }
            | Self::NearestJoin { other, .. }
            | Self::Nearest { other, .. }
            | Self::Merge { other }
            | Self::Clip { other }
            | Self::Intersect { other, .. }
            | Self::Difference { other } => Some(other),
            Self::Measure { .. }
            | Self::Buffer { .. }
            | Self::Extract { .. }
            | Self::Dissolve { .. } => None,
        }
    }
    pub fn lineage(&self) -> DerivedLineage {
        match self {
            Self::ByLocation {
                output: LocationOutput::OneToMany { .. },
                ..
            }
            | Self::Intersect { .. } => DerivedLineage::Split {
                key_column: RESULT_KEY.into(),
                part_column: RIGHT_KEYS.into(),
            },
            Self::Buffer {
                settings: BufferSettings { dissolve: true, .. },
            }
            | Self::Dissolve { .. } => DerivedLineage::Aggregate {
                key_column: RESULT_KEY.into(),
                members_column: LEFT_KEYS.into(),
            },
            _ => DerivedLineage::OneToOne {
                key_column: RESULT_KEY.into(),
            },
        }
    }
}

impl SpatialProcess {
    pub fn crs(&self) -> crate::Crs {
        crate::Crs::Epsg {
            code: self.processing_epsg,
        }
    }
    pub fn validate(&self, primary: LayerId) -> Result<(), String> {
        if self.processing_epsg == 0 || self.decimal_places.is_some_and(|n| n > 8) {
            return Err(
                "choose a projected EPSG code and 0 to 8 decimal places or full precision".into(),
            );
        }
        if let Some(other) = self.operation.other() {
            if other.layer == primary {
                return Err("choose a distinct secondary layer".into());
            }
            validate_key(&other.key_column, false)?;
        }
        if matches!(
            self.operation,
            SpatialOperation::Buffer { .. }
                | SpatialOperation::Measure { .. }
                | SpatialOperation::NearestJoin { .. }
                | SpatialOperation::Nearest { .. }
        ) && self.decimal_places.is_some()
        {
            return Err("choose full precision for buffers, distances and measurements".into());
        }
        match &self.operation {
            SpatialOperation::Buffer { settings } => settings.validate()?,
            SpatialOperation::ByLocation { output, .. } => match output {
                LocationOutput::Extract => {}
                LocationOutput::OneToMany { prefix, .. } => validate_key(prefix, false)?,
                LocationOutput::Summary { aggregates, .. } => validate_aggregates(aggregates)?,
            },
            SpatialOperation::NearestJoin {
                method, maximum, ..
            }
            | SpatialOperation::Nearest {
                method, maximum, ..
            } => {
                if let SpatialOperation::NearestJoin { prefix, .. } = &self.operation {
                    validate_key(prefix, false)?;
                }
                if *method != MeasurementMethod::Planar {
                    return Err("nearest distance requires an explicit local planar method".into());
                }
                if maximum.is_some_and(|v| !v.is_finite() || v < 0.) {
                    return Err("a maximum distance must be finite and non-negative".into());
                }
            }
            SpatialOperation::Extract {
                filter: Some(filter),
            } => {
                validate_key(&filter.field, false)?;
                let needs_value = !matches!(
                    filter.comparison,
                    Comparison::IsNull | Comparison::IsNotNull
                );
                if filter.value.is_some() != needs_value {
                    return Err("supply a value only for a comparison against a value".into());
                }
                if let Some(value) = &filter.value
                    && (value.len() > 4096 || value.chars().any(char::is_control))
                {
                    return Err("invalid filter literal".into());
                }
            }
            SpatialOperation::Intersect { prefix, .. } => validate_key(prefix, false)?,
            SpatialOperation::Dissolve {
                group_by,
                aggregates,
            } => {
                if group_by.len() > 8 {
                    return Err("choose at most eight grouping fields".into());
                }
                for field in group_by {
                    validate_key(field, false)?;
                }
                validate_aggregates(aggregates)?;
            }
            _ => {}
        }
        Ok(())
    }
}

pub fn validate_aggregates(aggregates: &[Aggregate]) -> Result<(), String> {
    if aggregates.len() > 16 {
        return Err("choose at most sixteen aggregate fields".into());
    }
    for agg in aggregates {
        validate_key(&agg.output, false)?;
        if let Some(field) = &agg.field {
            validate_key(field, false)?;
        } else if agg.function != Reduction::Count {
            return Err("only count accepts no input column".into());
        }
    }
    Ok(())
}
