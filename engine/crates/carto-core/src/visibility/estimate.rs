//! A frozen planning model of the uncompressed numeric payload for one
//! grid and two networks. It is not a benchmark or job admission decision.
//! Excludes provider downloads, GDAL's internal allocations, compression,
//! filesystem overhead and any additional cached per-observer products.
use super::{VisibilityPlanningLimits, VisibilityRegion};
use schemars::JsonSchema;
use serde::Serialize;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, JsonSchema)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum VisibilityEstimate {
    Estimated {
        final_grid: VisibilityGridEstimate,
        preview_grid: VisibilityGridEstimate,
    },
    Unrepresentable,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, JsonSchema)]
pub struct VisibilityGridEstimate {
    pub width: u64,
    pub height: u64,
    /// Largest complete square sightline window, clipped to this grid.
    pub observer_window: [u64; 2],
    pub working_payload_bytes: u64,
    pub staging_payload_bytes: u64,
    /// A known payload alone can rule out a budget. Being below it does
    /// not prove that GDAL and other unestimated costs will fit.
    pub exceeds_working_limit: bool,
    pub exceeds_staging_limit: bool,
}

impl VisibilityRegion {
    /// Without actual grid dimensions there is nothing to estimate. Overflow
    /// is distinct from an unprepared grid, zero bytes or a passing budget.
    pub fn planning_estimate(
        &self,
        max_distance_m: f64,
        limits: &VisibilityPlanningLimits,
    ) -> Option<VisibilityEstimate> {
        let grid = self.grid.as_ref()?;
        let factor = u64::from(limits.preview_resolution_factor);
        if factor < 2
            || grid.validate().is_err()
            || !(max_distance_m.is_finite() && max_distance_m > 0.0)
        {
            return Some(VisibilityEstimate::Unrepresentable);
        }
        let estimate = |scale: u64| {
            let width = grid.width.div_ceil(scale);
            let height = grid.height.div_ceil(scale);
            let spacing_m = grid.resolution_m * scale as f64;
            if !spacing_m.is_finite() {
                return None;
            }
            // Validated axes are <= 2^52. Clamp before converting, even if
            // division of two finite inputs overflowed to positive infinity.
            let radius = (max_distance_m / spacing_m)
                .ceil()
                .min(width.max(height) as f64) as u64;
            let diameter = 2 * radius + 1;
            let observer_window = [width.min(diameter), height.min(diameter)];
            let window_cells = observer_window[0].checked_mul(observer_window[1])?;
            let grid_cells = width.checked_mul(height)?;
            // Live single-observer data: Float64 DEM, UInt8 validity,
            // UInt8 individual result and a UInt32 overlap accumulator.
            let working_payload_bytes = window_cells.checked_mul(8 + 1 + 1 + 4)?;
            // One DEM + validity (9). Old and staged replacements each
            // contain two UInt32 count bands with validity plus the single
            // comparison class (11). One UInt8 observer-window scratch file.
            let staging_payload_bytes = grid_cells
                .checked_mul(9 + 2 * 11)?
                .checked_add(window_cells)?;
            Some(VisibilityGridEstimate {
                width,
                height,
                observer_window,
                working_payload_bytes,
                staging_payload_bytes,
                exceeds_working_limit: working_payload_bytes > limits.max_working_bytes,
                exceeds_staging_limit: staging_payload_bytes > limits.max_staging_bytes,
            })
        };
        Some(match (estimate(1), estimate(factor)) {
            (Some(final_grid), Some(preview_grid)) => VisibilityEstimate::Estimated {
                final_grid,
                preview_grid,
            },
            _ => VisibilityEstimate::Unrepresentable,
        })
    }
}
