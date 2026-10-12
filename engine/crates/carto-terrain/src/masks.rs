//! Versioned mask math. Values represent coverage, never color alpha or nodata.
use crate::provider::filled_buffer;
use crate::{BudgetedTerrainTile, TerrainReadControl, TerrainReadError};
use carto_core::terrain::*;
type Result<T> = std::result::Result<T, TerrainReadError>;
fn invalid(message: &str) -> TerrainReadError {
    TerrainReadError::InvalidConfiguration(message.into())
}

/// Native implementations prepare immutable polygon inputs off the session lock.
/// A missing definition is an error, including empty/missing source distinctions.
pub trait VectorMaskProvider {
    fn validate_grid(&self, grid: &ProcessingGrid) -> Result<()>;
    fn revision(&self, layer: carto_core::LayerId, filter: Option<&str>) -> Option<[u8; 32]>;
    fn read(
        &mut self,
        layer: carto_core::LayerId,
        filter: Option<&str>,
        window: GridWindow,
        control: &TerrainReadControl,
    ) -> Result<BudgetedTerrainTile>;
}
pub struct NoVectorMasks;
impl VectorMaskProvider for NoVectorMasks {
    fn validate_grid(&self, _: &ProcessingGrid) -> Result<()> {
        Ok(())
    }
    fn revision(&self, _: carto_core::LayerId, _: Option<&str>) -> Option<[u8; 32]> {
        None
    }
    fn read(
        &mut self,
        _: carto_core::LayerId,
        _: Option<&str>,
        _: GridWindow,
        _: &TerrainReadControl,
    ) -> Result<BudgetedTerrainTile> {
        Err(invalid(
            "vector mask inputs must be prepared before execution",
        ))
    }
}

pub fn feather_radius(sigma_m: f64, resolution_m: f64) -> Result<u32> {
    if !sigma_m.is_finite() || sigma_m < 0. || !resolution_m.is_finite() || resolution_m <= 0. {
        return Err(invalid(
            "mask feather requires finite nonnegative sigma and positive resolution",
        ));
    }
    let sigma_cells = sigma_m / resolution_m;
    if sigma_m > 0. && sigma_cells == 0. {
        return Err(invalid(
            "positive mask feather support is unrepresentable at this cell size",
        ));
    }
    let radius = (3. * sigma_cells).ceil();
    if !radius.is_finite() || radius > u32::MAX as f64 {
        return Err(invalid(
            "mask feather support exceeds the processing address range",
        ));
    }
    Ok(radius as u32)
}
fn index(w: GridWindow, x: i64, y: i64) -> Option<usize> {
    (x >= w.x && y >= w.y && x < w.x + i64::from(w.width) && y < w.y + i64::from(w.height))
        .then(|| ((y - w.y) * i64::from(w.width) + (x - w.x)) as usize)
}
fn scalar(t: &TerrainTile) -> Result<&[f32]> {
    match &t.values {
        TerrainValues::Elevation(v)
        | TerrainValues::SlopeDegrees(v)
        | TerrainValues::AspectDegrees(v)
        | TerrainValues::ScalarShade(v)
        | TerrainValues::Mask(v) => Ok(v),
        _ => Err(invalid("mask kernel received wrong value type")),
    }
}
/// Shared CPU path; only accepts the operations implemented here.
pub fn execute(
    operation: &TerrainOperation,
    inputs: &[&TerrainTile],
    window: GridWindow,
    grid: &ProcessingGrid,
    control: &TerrainReadControl,
) -> Result<BudgetedTerrainTile> {
    control.check_cancelled()?;
    validate_inputs(operation, inputs, window, grid)?;
    if let TerrainOperation::FeatherMaskV1 { sigma_m, .. } = operation {
        return feather(
            inputs
                .first()
                .ok_or_else(|| invalid("missing mask input"))?,
            window,
            grid,
            *sigma_m,
            control,
        );
    }
    let count = window
        .checked_cells()
        .ok_or_else(|| invalid("invalid mask window"))?;
    let reservation = control.reserve_bytes(
        (count as u64)
            .checked_mul(6)
            .ok_or_else(|| invalid("mask allocation overflow"))?,
    )?;
    let mut values = filled_buffer(count, 0.0f32)?;
    let mut valid = filled_buffer(count, false)?;
    let mut filled = filled_buffer(count, false)?;
    for row in 0..window.height {
        control.check_cancelled()?;
        for col in 0..window.width {
            if col.is_multiple_of(1024) {
                control.check_cancelled()?;
            }
            let x = window.x + i64::from(col);
            let y = window.y + i64::from(row);
            let mut samples = [0.0f64; 2];
            let mut good = true;
            let mut provenance = false;
            if inputs.is_empty() || inputs.len() > 2 {
                return Err(invalid("incorrect mask input count"));
            }
            for (slot, input) in inputs.iter().enumerate() {
                let Some(i) = index(input.window, x, y) else {
                    return Err(invalid("planner omitted mask input support"));
                };
                if slot == 1
                    && matches!(operation, TerrainOperation::AspectMaskV1 { .. })
                    && samples[0] == 0.
                {
                    continue; // Explicit known-flat policy; undefined aspect is not missing slope support.
                }
                if !input.valid[i] {
                    good = false;
                    break;
                }
                samples[slot] = f64::from(scalar(input)?[i]);
                provenance |= input.filled[i];
            }
            if !good {
                continue;
            }
            let value = match operation {
                TerrainOperation::ElevationMaskV1 { range_m, .. } if inputs.len() == 1 => {
                    if samples[0] >= range_m[0] && samples[0] <= range_m[1] {
                        1.
                    } else {
                        0.
                    }
                }
                TerrainOperation::SlopeMaskV1 { range_deg, .. } => {
                    if samples[0] >= range_deg[0] && samples[0] <= range_deg[1] {
                        1.
                    } else {
                        0.
                    }
                }
                TerrainOperation::AspectMaskV1 { range, flat, .. } => {
                    let selected = if samples[0] == 0. {
                        *flat == TerrainFlatAspect::Include
                    } else {
                        match range {
                            TerrainAspectRange::FullCircle => true,
                            TerrainAspectRange::Sector { start_deg, end_deg } => {
                                if start_deg < end_deg {
                                    samples[1] >= *start_deg && samples[1] <= *end_deg
                                } else {
                                    samples[1] >= *start_deg || samples[1] <= *end_deg
                                }
                            }
                        }
                    };
                    if selected { 1. } else { 0. }
                }
                TerrainOperation::InvertMaskV1 { .. } if inputs.len() == 1 => 1. - samples[0],
                TerrainOperation::CombineMaskV1 { mode, .. } if inputs.len() == 2 => match mode {
                    TerrainMaskCombine::Union => samples[0].max(samples[1]),
                    TerrainMaskCombine::Intersection => samples[0].min(samples[1]),
                    TerrainMaskCombine::Subtract => samples[0].min(1. - samples[1]),
                },
                TerrainOperation::FlattenShadeV1 { .. } if inputs.len() == 2 => {
                    (1. - samples[1]) * samples[0] + samples[1]
                }
                _ => return Err(invalid("unsupported mask kernel or input arity")),
            };
            let i = (row * window.width + col) as usize;
            values[i] = value as f32;
            valid[i] = true;
            filled[i] = provenance;
        }
    }
    let values = if matches!(operation, TerrainOperation::FlattenShadeV1 { .. }) {
        TerrainValues::ScalarShade(values)
    } else {
        TerrainValues::Mask(values)
    };
    BudgetedTerrainTile::new(
        TerrainTile {
            window,
            values,
            valid,
            filled,
        },
        reservation,
    )
}

pub(crate) fn validate_inputs(
    operation: &TerrainOperation,
    inputs: &[&TerrainTile],
    window: GridWindow,
    grid: &ProcessingGrid,
) -> Result<()> {
    grid.validate().map_err(|e| invalid(&e.to_string()))?;
    if window.checked_cells().is_none()
        || window.x < 0
        || window.y < 0
        || window.x as u64 + u64::from(window.width) > grid.width
        || window.y as u64 + u64::from(window.height) > grid.height
    {
        return Err(invalid("mask output window is outside the processing grid"));
    }
    let expected: &[TerrainValueType] = match operation {
        TerrainOperation::ElevationMaskV1 { range_m, .. } => {
            if !range_m.iter().all(|v| v.is_finite()) || range_m[0] >= range_m[1] {
                return Err(invalid("mask elevation bounds must be finite and ordered"));
            }
            &[TerrainValueType::Elevation]
        }
        TerrainOperation::SlopeMaskV1 { range_deg, .. } => {
            if !range_deg.iter().all(|v| v.is_finite())
                || range_deg[0] < 0.
                || range_deg[1] > 90.
                || range_deg[0] >= range_deg[1]
            {
                return Err(invalid(
                    "mask slope bounds must be ordered within 0–90 degrees",
                ));
            }
            &[TerrainValueType::SlopeDegrees]
        }
        TerrainOperation::AspectMaskV1 { range, .. } => {
            if let TerrainAspectRange::Sector { start_deg, end_deg } = range
                && (!start_deg.is_finite()
                    || !end_deg.is_finite()
                    || !(0.0..360.0).contains(start_deg)
                    || !(0.0..360.0).contains(end_deg)
                    || start_deg == end_deg)
            {
                return Err(invalid(
                    "mask aspect sector needs distinct bearings within [0,360)",
                ));
            }
            &[
                TerrainValueType::SlopeDegrees,
                TerrainValueType::AspectDegrees,
            ]
        }
        TerrainOperation::InvertMaskV1 { .. } | TerrainOperation::FeatherMaskV1 { .. } => {
            &[TerrainValueType::Mask]
        }
        TerrainOperation::CombineMaskV1 { .. } => &[TerrainValueType::Mask, TerrainValueType::Mask],
        TerrainOperation::FlattenShadeV1 { .. } => {
            &[TerrainValueType::ScalarShade, TerrainValueType::Mask]
        }
        _ => return Err(invalid("unsupported mask operation")),
    };
    if inputs.len() != expected.len() {
        return Err(invalid("incorrect mask input count"));
    }
    for (input, kind) in inputs.iter().zip(expected) {
        input.validate().map_err(|e| invalid(&e.to_string()))?;
        let correct = matches!(
            (&input.values, kind),
            (TerrainValues::Elevation(_), TerrainValueType::Elevation)
                | (TerrainValues::ScalarShade(_), TerrainValueType::ScalarShade)
                | (TerrainValues::Mask(_), TerrainValueType::Mask)
                | (
                    TerrainValues::SlopeDegrees(_),
                    TerrainValueType::SlopeDegrees
                )
                | (
                    TerrainValues::AspectDegrees(_),
                    TerrainValueType::AspectDegrees
                )
        );
        if !correct {
            return Err(invalid("mask kernel received wrong value type"));
        }
    }
    let radius = if let TerrainOperation::FeatherMaskV1 { sigma_m, .. } = operation {
        i64::from(feather_radius(*sigma_m, grid.resolution_m)?)
    } else {
        0
    };
    let left = (window.x - radius).max(0);
    let top = (window.y - radius).max(0);
    let right = (window.x + i64::from(window.width) + radius).min(grid.width as i64);
    let bottom = (window.y + i64::from(window.height) + radius).min(grid.height as i64);
    for input in inputs {
        if input.window.x > left
            || input.window.y > top
            || input.window.x + i64::from(input.window.width) < right
            || input.window.y + i64::from(input.window.height) < bottom
        {
            return Err(invalid("planner omitted required mask support"));
        }
    }
    Ok(())
}

fn feather(
    input: &TerrainTile,
    window: GridWindow,
    grid: &ProcessingGrid,
    sigma: f64,
    control: &TerrainReadControl,
) -> Result<BudgetedTerrainTile> {
    let TerrainValues::Mask(source) = &input.values else {
        return Err(invalid("feather input must be a mask"));
    };
    let radius = feather_radius(sigma, grid.resolution_m)? as i64;
    let count = window
        .checked_cells()
        .ok_or_else(|| invalid("invalid feather window"))?;
    let weight_count =
        usize::try_from(radius * 2 + 1).map_err(|_| invalid("feather support overflow"))?;
    let output_reservation = control.reserve_bytes(
        (count as u64)
            .checked_mul(6)
            .ok_or_else(|| invalid("mask allocation overflow"))?,
    )?;
    let mut output = filled_buffer(count, 0.0f32)?;
    let mut valid = filled_buffer(count, false)?;
    let mut filled = filled_buffer(count, false)?;
    let rows = usize::try_from(i64::from(window.height) + 2 * radius)
        .map_err(|_| invalid("feather row overflow"))?;
    let cells = rows
        .checked_mul(window.width as usize)
        .ok_or_else(|| invalid("feather scratch overflow"))?;
    let scratch = (cells as u64)
        .checked_mul(10)
        .and_then(|v| v.checked_add(weight_count as u64 * 8))
        .ok_or_else(|| invalid("feather scratch overflow"))?;
    let _scratch = control.reserve_bytes(scratch)?;
    let mut horizontal = filled_buffer(cells, 0.0f64)?;
    let mut h_valid = filled_buffer(cells, false)?;
    let mut h_filled = filled_buffer(cells, false)?;
    let mut weights = filled_buffer(weight_count, 0.0f64)?;
    let mut sum = 0.;
    for d in -radius..=radius {
        control.check_cancelled()?;
        let v = if radius == 0 {
            1.
        } else {
            (-0.5 * (d as f64 * grid.resolution_m / sigma).powi(2)).exp()
        };
        weights[(d + radius) as usize] = v;
        sum += v;
    }
    for w in &mut weights {
        *w /= sum;
    }
    for row in 0..rows {
        control.check_cancelled()?;
        let y = window.y - radius + row as i64;
        for col in 0..window.width {
            let x = window.x + i64::from(col);
            let mut value = 0.;
            let mut good = true;
            let mut provenance = false;
            for d in -radius..=radius {
                if d.rem_euclid(1024) == 0 {
                    control.check_cancelled()?;
                }
                if x + d < 0 || y < 0 || x + d >= grid.width as i64 || y >= grid.height as i64 {
                    good = false;
                    break;
                }
                let i = index(input.window, x + d, y)
                    .ok_or_else(|| invalid("planner omitted feather halo"))?;
                if !input.valid[i] {
                    good = false;
                    break;
                }
                value += weights[(d + radius) as usize] * f64::from(source[i]);
                provenance |= input.filled[i];
            }
            let i = row * window.width as usize + col as usize;
            horizontal[i] = value;
            h_valid[i] = good;
            h_filled[i] = provenance;
        }
    }
    for row in 0..window.height {
        control.check_cancelled()?;
        for col in 0..window.width {
            let mut value = 0.;
            let mut good = true;
            let mut provenance = false;
            for (d, weight) in weights.iter().enumerate() {
                if d.is_multiple_of(1024) {
                    control.check_cancelled()?;
                }
                let i = (row as usize + d) * window.width as usize + col as usize;
                if !h_valid[i] {
                    good = false;
                    break;
                }
                value += weight * horizontal[i];
                provenance |= h_filled[i];
            }
            let i = (row * window.width + col) as usize;
            if good {
                output[i] = value.clamp(0., 1.) as f32;
                valid[i] = true;
                filled[i] = provenance;
            }
        }
    }
    BudgetedTerrainTile::new(
        TerrainTile {
            window,
            values: TerrainValues::Mask(output),
            valid,
            filled,
        },
        output_reservation,
    )
}
