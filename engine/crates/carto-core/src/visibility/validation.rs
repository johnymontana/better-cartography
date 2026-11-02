//! Structural validation at edit, document-load and save boundaries. The
//! version-one declaration supports one known projected metric candidate.
//! Materializing any grid still requires checking the real source metadata.
use super::*;
use std::collections::BTreeSet;
use thiserror::Error;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum VisibilityErrorCode {
    UnsupportedVersion,
    InvalidIdentity,
    UnsupportedCrs,
    UnitMismatch,
    InvalidValue,
    Unavailable,
}

impl VisibilityErrorCode {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::UnsupportedVersion => "unsupported_version",
            Self::InvalidIdentity => "invalid_identity",
            Self::UnsupportedCrs => "unsupported_crs",
            Self::UnitMismatch => "unit_mismatch",
            Self::InvalidValue => "invalid_value",
            Self::Unavailable => "unavailable",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Error)]
#[error("visibility.{field}: {message}")]
pub struct VisibilityError {
    pub code: VisibilityErrorCode,
    pub field: &'static str,
    pub message: &'static str,
}

fn fail<T>(
    code: VisibilityErrorCode,
    field: &'static str,
    message: &'static str,
) -> Result<T, VisibilityError> {
    Err(VisibilityError {
        code,
        field,
        message,
    })
}

fn positive(value: f64) -> bool {
    value.is_finite() && value > 0.0
}

fn identifier(text: &str) -> bool {
    !text.trim().is_empty() && text.len() <= 256 && !text.chars().any(char::is_control)
}

impl VisibilitySnapshot {
    pub(super) fn valid(&self) -> bool {
        !self.layer_id.0.is_nil()
            && self.sha256.len() == 64
            && self
                .sha256
                .bytes()
                .all(|c| c.is_ascii_hexdigit() && !c.is_ascii_uppercase())
    }
}

impl VisibilitySettings {
    pub fn validate(&self) -> Result<(), VisibilityError> {
        use VisibilityErrorCode::*;
        if self.version != VISIBILITY_VERSION {
            return fail(
                UnsupportedVersion,
                "version",
                "open with an app supporting this visibility format; this app supports version 1",
            );
        }
        if self.analysis_id.is_nil() {
            return fail(
                InvalidIdentity,
                "analysis_id",
                "select a declaration with a non-nil identifier",
            );
        }
        if self.revision == 0 {
            return fail(
                InvalidIdentity,
                "revision",
                "the first declaration revision is 1",
            );
        }
        if self.processing_crs != (Crs::Epsg { code: 32100 }) {
            return fail(
                UnsupportedCrs,
                "processing_crs",
                "choose EPSG:32100, the projected metric candidate supported by this reference preset",
            );
        }
        if self.horizontal_unit != VerticalUnit::Metres {
            return fail(
                UnitMismatch,
                "horizontal_unit",
                "use metres for the projected analysis grid",
            );
        }
        if self.vertical_unit != VerticalUnit::Metres {
            return fail(
                UnitMismatch,
                "vertical_unit",
                "declare heights in metres; convert and verify source elevations before use",
            );
        }
        if let VerticalReference::Named { name } = &self.vertical_reference
            && !identifier(name)
        {
            return fail(
                InvalidValue,
                "vertical_reference",
                "provide a datum name or retain unknown",
            );
        }
        if self
            .observer_height_m
            .is_some_and(|value| !value.is_finite() || value < 0.0)
        {
            return fail(
                InvalidValue,
                "observer_height_m",
                "use a finite nonnegative fallback height in metres, or leave it unknown",
            );
        }
        if !self.target_height_m.is_finite() || self.target_height_m < 0.0 {
            return fail(
                InvalidValue,
                "target_height_m",
                "use a finite nonnegative target height in metres",
            );
        }
        if !positive(self.max_distance_m) {
            return fail(
                InvalidValue,
                "max_distance_m",
                "use a finite positive maximum distance in metres",
            );
        }
        if !(0.0..=1.0).contains(&self.curvature_coefficient) {
            return fail(
                InvalidValue,
                "curvature_coefficient",
                "use a finite coefficient between 0 (flat Earth) and 1 (curvature without refraction)",
            );
        }
        if self.executed_library_version.is_some() {
            return fail(
                Unavailable,
                "executed_library_version",
                "a planned analysis has no executed library version",
            );
        }
        if !self.poster_mm.iter().copied().all(positive) {
            return fail(
                InvalidValue,
                "poster_mm",
                "specify positive finite paper width and height in millimetres",
            );
        }
        if self.sensitivity_distances_m.is_empty()
            || self.sensitivity_distances_m.len() > 32
            || !self.sensitivity_distances_m.iter().copied().all(positive)
            || !self
                .sensitivity_distances_m
                .windows(2)
                .all(|pair| pair[0] < pair[1])
        {
            return fail(
                InvalidValue,
                "sensitivity_distances_m",
                "list 1–32 increasing finite positive distances in metres",
            );
        }
        if self.regions.is_empty() || self.regions.len() > 64 {
            return fail(
                InvalidValue,
                "regions",
                "declare between 1 and 64 study areas",
            );
        }
        let mut names = BTreeSet::new();
        for region in &self.regions {
            if !identifier(&region.name)
                || !names.insert(&region.name)
                || !positive(region.resolution_m)
            {
                return fail(
                    InvalidValue,
                    "regions",
                    "give each study area a unique name and a positive finite metre resolution",
                );
            }
            if region
                .elevation
                .as_ref()
                .is_some_and(|source| !source.valid())
            {
                return fail(
                    InvalidIdentity,
                    "regions",
                    "pin elevation inputs to a layer ID and a lowercase SHA-256 digest",
                );
            }
            if let Some(grid) = &region.grid
                && (grid.crs != self.processing_crs
                    || grid.resolution_m != region.resolution_m
                    || grid.validate().is_err())
            {
                return fail(
                    InvalidValue,
                    "regions",
                    "supply a valid aligned grid in the declared processing CRS and resolution, or leave it unprepared",
                );
            }
        }
        if self.scenarios.is_empty() || self.scenarios.len() > 64 {
            return fail(
                InvalidValue,
                "scenarios",
                "declare between 1 and 64 scenarios",
            );
        }
        let mut ids = BTreeSet::new();
        let mut outputs = BTreeSet::new();
        let mut generations = BTreeSet::new();
        for scenario in &self.scenarios {
            if !identifier(&scenario.id) || !ids.insert(&scenario.id) {
                return fail(
                    InvalidIdentity,
                    "scenarios",
                    "give each scenario a unique stable ID",
                );
            }
            if let Some(cohort) = &scenario.cohort
                && (cohort.validate().is_err()
                    || !outputs.insert(cohort.snapshot.layer_id)
                    || !generations.insert(cohort.generation)
                    || scenario
                        .membership
                        .as_ref()
                        .is_some_and(|s| *s != cohort.snapshot))
            {
                return fail(
                    InvalidValue,
                    "scenarios",
                    "each cohort must own a unique output and generation matching its recipe and membership snapshot",
                );
            }
            if scenario
                .membership
                .as_ref()
                .is_some_and(|source| !source.valid())
            {
                return fail(
                    InvalidIdentity,
                    "scenarios",
                    "pin cohort membership to a layer ID and a lowercase SHA-256 digest",
                );
            }
        }
        let limits = &self.limits;
        if !(1..=MAX_WORKING_BYTES).contains(&limits.max_working_bytes)
            || !(1..=MAX_STAGING_BYTES).contains(&limits.max_staging_bytes)
            || limits.preview_resolution_factor < 2
        {
            return fail(
                InvalidValue,
                "limits",
                "choose positive budgets up to 512 MiB working and 128 GiB staging, with a preview spacing factor of at least two",
            );
        }
        Ok(())
    }
}
