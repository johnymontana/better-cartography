//! Durable provenance for ordinary vectors generated from physical terrain.
//! Runtime jobs, staging tables and viewport state are deliberately absent.
mod classes;
pub use classes::{ClassDefinition, ClassKind, ClassSettings, ClassSimplification};

use serde::{Deserialize, Serialize};

use crate::LayerId;
use crate::terrain::{
    GridWindow, ManagedTerrainFile, ProcessingGrid, TerrainPreprocessing, TerrainSource,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum ContourUnit {
    Metres,
    InternationalFeet,
}
impl ContourUnit {
    pub fn metres_per_unit(self) -> f64 {
        match self {
            Self::Metres => 1.0,
            Self::InternationalFeet => 0.3048,
        }
    }
}

/// Global, completed-line simplification. No display-scale generalization.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(tag = "method", rename_all = "snake_case", deny_unknown_fields)]
pub enum ContourSimplification {
    None,
    /// Maximum distance from the raw line in processing-grid metres.
    /// A candidate that fails geometry/support validation retains its raw line.
    DouglasPeuckerV1 {
        tolerance_m: f64,
    },
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ContourSettings {
    /// Interval and base are expressed in `unit`; stored output elevations are metres.
    pub interval: f64,
    pub base: f64,
    pub unit: ContourUnit,
    pub index_every: u32,
    pub index_offset: i64,
    pub simplification: ContourSimplification,
}
impl Default for ContourSettings {
    fn default() -> Self {
        Self {
            interval: 100.0,
            base: 0.0,
            unit: ContourUnit::Metres,
            index_every: 5,
            index_offset: 0,
            simplification: ContourSimplification::None,
        }
    }
}
impl ContourSettings {
    pub fn validate(&self) -> Result<(), String> {
        if !self.interval.is_finite()
            || self.interval <= 0.0
            || !self.base.is_finite()
            || !self.interval_m().is_finite()
            || self.interval_m() <= 0.0
            || !self.base_m().is_finite()
        {
            return Err("contour interval must be positive and finite; base must be finite".into());
        }
        if self.index_every == 0 {
            return Err("index contour frequency must be positive".into());
        }
        if let ContourSimplification::DouglasPeuckerV1 { tolerance_m } = self.simplification
            && (!tolerance_m.is_finite() || tolerance_m <= 0.0)
        {
            return Err("contour simplification tolerance must be positive metres".into());
        }
        Ok(())
    }
    pub fn interval_m(&self) -> f64 {
        self.interval * self.unit.metres_per_unit()
    }
    pub fn base_m(&self) -> f64 {
        self.base * self.unit.metres_per_unit()
    }
    pub fn elevation_m(&self, level_index: i64) -> Result<f64, String> {
        self.validate()?;
        if level_index.unsigned_abs() > (1_u64 << 52) {
            return Err("contour level index exceeds exact numeric range".into());
        }
        let value = self.base_m() + level_index as f64 * self.interval_m();
        if !value.is_finite() {
            return Err("contour elevation overflows".into());
        }
        // Adjacent thresholds must remain distinguishable at this magnitude.
        if value + self.interval_m() == value || value - self.interval_m() == value {
            return Err("contour interval is too small for the elevation magnitude".into());
        }
        Ok(if value == 0.0 { 0.0 } else { value })
    }
    pub fn is_index(&self, level_index: i64) -> bool {
        self.index_every != 0
            && level_index.rem_euclid(i64::from(self.index_every))
                == self.index_offset.rem_euclid(i64::from(self.index_every))
    }
}

/// Frozen physical input, independently usable after deleting its terrain layer.
/// Only original support is supported in v1: `preprocessing.void_fill` is None.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct DerivedTerrainInput {
    /// Navigation convenience, not an ownership or recomputation dependency.
    pub source_layer: LayerId,
    pub sources: Vec<TerrainSource>,
    pub grid: ProcessingGrid,
    pub preprocessing: TerrainPreprocessing,
    pub managed_files: Vec<ManagedTerrainFile>,
}
impl DerivedTerrainInput {
    pub fn validate(&self) -> Result<(), String> {
        self.grid.validate().map_err(|e| e.to_string())?;
        self.preprocessing.validate().map_err(|e| e.to_string())?;
        if self.preprocessing.void_fill.is_some() {
            return Err(
                "derived terrain v1 requires original physical support, without void filling"
                    .into(),
            );
        }
        if self.sources.is_empty() || self.sources.len() > 256 {
            return Err("derived terrain needs 1–256 prepared sources".into());
        }
        for source in &self.sources {
            source
                .validate_prepared(&self.grid, &self.managed_files)
                .map_err(|e| {
                    e.iter()
                        .map(ToString::to_string)
                        .collect::<Vec<_>>()
                        .join("; ")
                })?;
        }
        Ok(())
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(tag = "product", content = "settings", rename_all = "snake_case")]
pub enum DerivedTerrainProduct {
    Contours(ContourSettings),
    /// Horn V1 physical degrees, strict original 3×3 support, four-connected cells.
    ClassPolygons(ClassSettings),
}

/// Versioned lineage shared by contour generation and physical class polygons.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct DerivedTerrainVector {
    #[schemars(range(min = 1, max = 1))]
    pub version: u32,
    pub input: DerivedTerrainInput,
    /// Complete sample AOI. Contours connect adjacent sample centres; class
    /// polygons cover whole classified cell footprints, using source halo outside the AOI.
    pub aoi: GridWindow,
    pub product: DerivedTerrainProduct,
    /// Full SHA-256 of versioned input/settings, excluding runtime IDs and table names.
    pub fingerprint: String,
    /// Full SHA-256 of sorted feature IDs, keys, geometry signatures and typed attributes.
    pub content_revision: String,
    pub feature_count: u64,
}
impl DerivedTerrainVector {
    pub fn validate(&self) -> Result<(), String> {
        if self.version != 1 {
            return Err("unsupported derived terrain version".into());
        }
        self.input.validate()?;
        match &self.product {
            DerivedTerrainProduct::Contours(settings) => {
                validate_aoi(&self.input.grid, self.aoi)?;
                settings.validate()?;
            }
            DerivedTerrainProduct::ClassPolygons(settings) => {
                validate_class_aoi(&self.input.grid, self.aoi)?;
                settings.validate()?;
            }
        }
        for hash in [&self.fingerprint, &self.content_revision] {
            if hash.len() != 64
                || !hash
                    .bytes()
                    .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
            {
                return Err(
                    "derived terrain revisions must be lowercase full SHA-256 values".into(),
                );
            }
        }
        Ok(())
    }
}

pub fn validate_aoi(grid: &ProcessingGrid, aoi: GridWindow) -> Result<(), String> {
    validate_aoi_bounds(grid, aoi, 2).map_err(|_| {
        "contour AOI must contain at least 2×2 samples within the processing grid".into()
    })
}

pub fn validate_class_aoi(grid: &ProcessingGrid, aoi: GridWindow) -> Result<(), String> {
    validate_aoi_bounds(grid, aoi, 1)
        .map_err(|_| "class AOI must contain at least one sample within the processing grid".into())
}

fn validate_aoi_bounds(grid: &ProcessingGrid, aoi: GridWindow, minimum: u32) -> Result<(), ()> {
    if aoi.x < 0
        || aoi.y < 0
        || aoi.width < minimum
        || aoi.height < minimum
        || aoi.x.checked_add(i64::from(aoi.width)).is_none()
        || aoi.y.checked_add(i64::from(aoi.height)).is_none()
        || (aoi.x as u64)
            .checked_add(u64::from(aoi.width))
            .is_none_or(|x| x > grid.width)
        || (aoi.y as u64)
            .checked_add(u64::from(aoi.height))
            .is_none_or(|y| y > grid.height)
    {
        return Err(());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn physical_levels_units_and_negative_index_offset() {
        let settings = ContourSettings {
            unit: ContourUnit::InternationalFeet,
            base: -50.,
            index_offset: -1,
            ..Default::default()
        };
        assert_eq!(settings.interval_m(), 30.48);
        assert_eq!(settings.elevation_m(1).unwrap(), 15.24);
        assert!(settings.is_index(-1));
        assert!(settings.is_index(4));
        assert!(!settings.is_index(0));
        assert!(settings.elevation_m(i64::MAX).is_err());
    }
    #[test]
    fn invalid_levels_are_refused_before_work() {
        for interval in [0., -1., f64::NAN, f64::INFINITY] {
            assert!(
                ContourSettings {
                    interval,
                    ..Default::default()
                }
                .validate()
                .is_err()
            );
        }
        assert!(
            ContourSettings {
                index_every: 0,
                ..Default::default()
            }
            .validate()
            .is_err()
        );
        let tiny = ContourSettings {
            interval: 1e-20,
            base: 1000.,
            ..Default::default()
        };
        assert!(tiny.elevation_m(0).is_err());
    }
}
