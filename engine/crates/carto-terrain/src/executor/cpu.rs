mod generalization;
use super::{Result, invalid};
use crate::provider::filled_buffer;
use crate::{BudgetedTerrainTile, TerrainReadControl};
use carto_core::terrain::*;

pub(crate) fn allocate(
    window: GridWindow,
    color: bool,
    control: &TerrainReadControl,
) -> Result<(TerrainTile, crate::TerrainMemoryReservation)> {
    let count = window
        .checked_cells()
        .ok_or_else(|| invalid("invalid tile dimensions"))?;
    let bytes = count
        .checked_mul(if color { 18 } else { 6 })
        .ok_or_else(|| invalid("tile size overflow"))? as u64;
    let reservation = control.reserve_bytes(bytes)?;
    let values = if color {
        TerrainValues::Color(filled_buffer(count, [0.0; 4])?)
    } else {
        TerrainValues::ScalarShade(filled_buffer(count, 0.0)?)
    };
    let tile = TerrainTile {
        window,
        values,
        valid: filled_buffer(count, false)?,
        filled: filled_buffer(count, false)?,
    };
    Ok((tile, reservation))
}
pub(crate) fn offset(w: GridWindow, x: i64, y: i64) -> Result<usize> {
    if x < w.x || y < w.y || x >= w.x + w.width as i64 || y >= w.y + w.height as i64 {
        return Err(invalid("planner omitted required source support"));
    }
    Ok((y - w.y) as usize * w.width as usize + (x - w.x) as usize)
}
pub(crate) fn execute(
    operation: &TerrainOperation,
    inputs: &[&TerrainTile],
    window: GridWindow,
    plan: &super::CompiledTerrainPlan,
    control: &TerrainReadControl,
    timing: &mut super::NodeTiming,
) -> Result<BudgetedTerrainTile> {
    let started = std::time::Instant::now();
    let grid = &plan.grid;
    if super::illumination_cpu::owns(operation) {
        let result = super::illumination_cpu::execute(
            operation,
            inputs,
            window,
            grid,
            plan.quality,
            control,
        )?;
        timing.cpu_ns = super::ns(started);
        return Ok(result);
    }
    if matches!(
        operation,
        TerrainOperation::TintV1 { .. } | TerrainOperation::ModulateColorV1 { .. }
    ) {
        let result = super::tint_cpu::execute(operation, inputs, window, control)?;
        timing.cpu_ns = super::ns(started);
        return Ok(result);
    }
    if matches!(
        operation,
        TerrainOperation::ElevationMaskV1 { .. }
            | TerrainOperation::SlopeMaskV1 { .. }
            | TerrainOperation::AspectMaskV1 { .. }
            | TerrainOperation::InvertMaskV1 { .. }
            | TerrainOperation::CombineMaskV1 { .. }
            | TerrainOperation::FeatherMaskV1 { .. }
            | TerrainOperation::FlattenShadeV1 { .. }
    ) {
        let result = crate::masks::execute(operation, inputs, window, grid, control)?;
        timing.cpu_ns = super::ns(started);
        return Ok(result);
    }

    if super::tone_cpu::owns(operation) {
        let result = super::tone_cpu::execute(operation, inputs, window, grid, control)?;
        timing.cpu_ns = super::ns(started);
        return Ok(result);
    }
    if let TerrainOperation::CombineShadeV1 { inputs: weights } = operation {
        let result = combine(weights, inputs, window, control)?;
        timing.cpu_ns = super::ns(started);
        return Ok(result);
    }
    let input = inputs
        .first()
        .ok_or_else(|| invalid("missing kernel input"))?;
    if matches!(
        operation,
        TerrainOperation::GaussianV1 { .. }
            | TerrainOperation::BilateralV1 { .. }
            | TerrainOperation::PeronaMalikV1 { .. }
    ) {
        let result = generalization::execute(operation, input, window, grid, control)?;
        timing.cpu_ns = super::ns(started);
        return Ok(result);
    }
    let color = matches!(operation, TerrainOperation::ShadeToColorV1 { .. });
    let (mut tile, memory) = allocate(window, color, control)?;
    scalar_type(&mut tile, operation.output_type());
    match (operation, &input.values, &mut tile.values) {
        (
            TerrainOperation::Classic {
                algorithm: ClassicAlgorithm::LegacyHornLambertV0,
                azimuth_deg,
                altitude_deg,
                z_factor,
                ..
            },
            TerrainValues::Elevation(elevation),
            TerrainValues::ScalarShade(out),
        ) => {
            let zenith = (90.0 - altitude_deg).to_radians();
            let azimuth = (360.0 - azimuth_deg + 90.0).to_radians();
            let (cos_z, sin_z) = (zenith.cos(), zenith.sin());
            for row in 0..window.height {
                control.check_cancelled()?;
                for column in 0..window.width {
                    if column.is_multiple_of(1024) {
                        control.check_cancelled()?;
                    }
                    let x = window.x + column as i64;
                    let y = window.y + row as i64;
                    let i = (row * window.width + column) as usize;
                    let center = offset(input.window, x, y)?;
                    if !input.valid[center] {
                        continue;
                    }
                    let mut filled = input.filled[center];
                    let mut sample = |dx: i64, dy: i64| -> Result<f64> {
                        let sx = (x + dx).clamp(0, grid.width as i64 - 1);
                        let sy = (y + dy).clamp(0, grid.height as i64 - 1);
                        let j = offset(input.window, sx, sy)?;
                        if input.valid[j] {
                            filled |= input.filled[j];
                            Ok(elevation[j] as f64)
                        } else {
                            Ok(elevation[center] as f64)
                        }
                    };
                    let (a, b, c) = (sample(-1, -1)?, sample(0, -1)?, sample(1, -1)?);
                    let (d, f) = (sample(-1, 0)?, sample(1, 0)?);
                    let (g, h, j) = (sample(-1, 1)?, sample(0, 1)?, sample(1, 1)?);
                    let dx = ((c + 2.0 * f + j) - (a + 2.0 * d + g)) / (8.0 * grid.resolution_m);
                    let dy = ((g + 2.0 * h + j) - (a + 2.0 * b + c)) / (8.0 * grid.resolution_m);
                    let slope = (z_factor * (dx * dx + dy * dy).sqrt()).atan();
                    let aspect = dy.atan2(-dx);
                    let shade = (cos_z * slope.cos()
                        + sin_z * slope.sin() * (azimuth - aspect).cos())
                    .clamp(0.0, 1.0);
                    if !shade.is_finite() {
                        return Err(invalid("classic arithmetic exceeded finite range"));
                    }
                    out[i] = shade as f32;
                    tile.valid[i] = true;
                    tile.filled[i] = filled;
                }
            }
        }
        (
            TerrainOperation::Multidirectional {
                algorithm: MultidirectionalAlgorithm::LegacyEqualFourV0,
                altitude_deg,
                z_factor,
                ..
            },
            TerrainValues::Elevation(elevation),
            TerrainValues::ScalarShade(out),
        ) => {
            for row in 0..window.height {
                control.check_cancelled()?;
                for column in 0..window.width {
                    if column.is_multiple_of(1024) {
                        control.check_cancelled()?;
                    }
                    let x = window.x + column as i64;
                    let y = window.y + row as i64;
                    let i = (row * window.width + column) as usize;
                    let center = offset(input.window, x, y)?;
                    if !input.valid[center] {
                        continue;
                    }
                    let mut samples = [0.0; 9];
                    let mut filled = false;
                    for dy in -1..=1 {
                        for dx in -1..=1 {
                            let j = offset(
                                input.window,
                                (x + dx).clamp(0, grid.width as i64 - 1),
                                (y + dy).clamp(0, grid.height as i64 - 1),
                            )?;
                            samples[((dy + 1) * 3 + dx + 1) as usize] = if input.valid[j] {
                                elevation[j] as f64
                            } else {
                                elevation[center] as f64
                            };
                            filled |= input.valid[j] && input.filled[j];
                        }
                    }
                    let [a, b, c, d, _, f, g, h, j] = samples;
                    let dx = ((c + 2.0 * f + j) - (a + 2.0 * d + g)) / (8.0 * grid.resolution_m);
                    let dy = ((g + 2.0 * h + j) - (a + 2.0 * b + c)) / (8.0 * grid.resolution_m);
                    let slope = (z_factor * (dx * dx + dy * dy).sqrt()).atan();
                    let aspect = dy.atan2(-dx);
                    let zenith = (90.0 - altitude_deg).to_radians();
                    let mut acc = 0.0f32;
                    for az in [225.0f64, 270.0, 315.0, 360.0] {
                        let azimuth = (360.0 - az + 90.0).to_radians();
                        let shade = (zenith.cos() * slope.cos()
                            + zenith.sin() * slope.sin() * (azimuth - aspect).cos())
                        .clamp(0.0, 1.0);
                        if !shade.is_finite() {
                            return Err(invalid(
                                "legacy multidirectional arithmetic exceeded finite range",
                            ));
                        }
                        // Exact historical f32 cast, division and input order.
                        acc += shade as f32 / 4.0;
                    }
                    out[i] = acc;
                    tile.valid[i] = true;
                    tile.filled[i] = filled;
                }
            }
        }
        (
            TerrainOperation::Classic {
                algorithm: ClassicAlgorithm::HornLambertV1,
                ..
            }
            | TerrainOperation::Multidirectional {
                algorithm: MultidirectionalAlgorithm::MarkV1,
                ..
            }
            | TerrainOperation::SlopeDegreesV1 { .. }
            | TerrainOperation::AspectDegreesV1 { .. },
            TerrainValues::Elevation(elevation),
            TerrainValues::ScalarShade(out)
            | TerrainValues::SlopeDegrees(out)
            | TerrainValues::AspectDegrees(out),
        ) => {
            for row in 0..window.height {
                control.check_cancelled()?;
                for column in 0..window.width {
                    if column.is_multiple_of(1024) {
                        control.check_cancelled()?;
                    }
                    let x = window.x + column as i64;
                    let y = window.y + row as i64;
                    if x == 0 || y == 0 || x + 1 >= grid.width as i64 || y + 1 >= grid.height as i64
                    {
                        continue;
                    }
                    let i = (row * window.width + column) as usize;
                    let mut samples = [0.0f32; 9];
                    let mut valid = true;
                    let mut filled = false;
                    for dy in -1..=1 {
                        for dx in -1..=1 {
                            let j = offset(input.window, x + dx, y + dy)?;
                            valid &= input.valid[j];
                            filled |= input.filled[j];
                            samples[((dy + 1) * 3 + dx + 1) as usize] = elevation[j];
                        }
                    }
                    if !valid {
                        continue;
                    }
                    let derivatives =
                        crate::shading::horn_derivatives_v1(samples, grid.resolution_m)?;
                    let value = match operation {
                        TerrainOperation::Classic {
                            azimuth_deg,
                            altitude_deg,
                            z_factor,
                            ..
                        } => Some(derivatives.classic(crate::HillshadeParams {
                            azimuth_deg: *azimuth_deg,
                            altitude_deg: *altitude_deg,
                            z_factor: *z_factor,
                        })?),
                        TerrainOperation::Multidirectional {
                            altitude_deg,
                            z_factor,
                            ..
                        } => Some(derivatives.mark(*altitude_deg, *z_factor)?),
                        TerrainOperation::SlopeDegreesV1 { .. } => {
                            Some(derivatives.slope_degrees())
                        }
                        TerrainOperation::AspectDegreesV1 { .. } => derivatives.aspect_degrees(),
                        _ => unreachable!(),
                    };
                    if let Some(value) = value {
                        let value = value as f32;
                        // A bearing immediately below 360 can round up in f32.
                        out[i] = if matches!(operation, TerrainOperation::AspectDegreesV1 { .. })
                            && value == 360.0
                        {
                            0.0
                        } else {
                            value
                        };
                        tile.valid[i] = true;
                        tile.filled[i] = filled;
                    }
                }
            }
        }
        (
            TerrainOperation::ShadeToColorV1 { .. },
            TerrainValues::ScalarShade(shade),
            TerrainValues::Color(out),
        ) => {
            for row in 0..window.height {
                control.check_cancelled()?;
                for column in 0..window.width {
                    if column.is_multiple_of(1024) {
                        control.check_cancelled()?;
                    }
                    let j = offset(
                        input.window,
                        window.x + column as i64,
                        window.y + row as i64,
                    )?;
                    let i = (row * window.width + column) as usize;
                    if input.valid[j] {
                        let v = shade[j];
                        out[i] = [v, v, v, 1.0];
                        tile.valid[i] = true;
                        tile.filled[i] = input.filled[j];
                    }
                }
            }
        }
        _ => return Err(invalid("kernel input type or algorithm is unsupported")),
    }
    control.check_cancelled()?;
    timing.cpu_ns = super::ns(started);
    BudgetedTerrainTile::new(tile, memory)
}
pub(crate) fn crop(
    input: &TerrainTile,
    window: GridWindow,
    control: &TerrainReadControl,
) -> Result<BudgetedTerrainTile> {
    let color = matches!(input.values, TerrainValues::Color(_));
    let (mut tile, memory) = allocate(window, color, control)?;
    tile.values = match &input.values {
        TerrainValues::Elevation(_) => match tile.values {
            TerrainValues::ScalarShade(v) => TerrainValues::Elevation(v),
            _ => unreachable!(),
        },
        TerrainValues::SlopeDegrees(_) => match tile.values {
            TerrainValues::ScalarShade(v) => TerrainValues::SlopeDegrees(v),
            _ => unreachable!(),
        },
        TerrainValues::AspectDegrees(_) => match tile.values {
            TerrainValues::ScalarShade(v) => TerrainValues::AspectDegrees(v),
            _ => unreachable!(),
        },
        TerrainValues::Mask(_) => match tile.values {
            TerrainValues::ScalarShade(v) => TerrainValues::Mask(v),
            _ => unreachable!(),
        },
        _ => tile.values,
    };
    for row in 0..window.height {
        control.check_cancelled()?;
        for col in 0..window.width {
            if col.is_multiple_of(1024) {
                control.check_cancelled()?;
            }
            let i = (row * window.width + col) as usize;
            let j = offset(input.window, window.x + col as i64, window.y + row as i64)?;
            tile.valid[i] = input.valid[j];
            tile.filled[i] = input.filled[j];
            match (&input.values, &mut tile.values) {
                (TerrainValues::Elevation(a), TerrainValues::Elevation(b))
                | (TerrainValues::ScalarShade(a), TerrainValues::ScalarShade(b))
                | (TerrainValues::SlopeDegrees(a), TerrainValues::SlopeDegrees(b))
                | (TerrainValues::AspectDegrees(a), TerrainValues::AspectDegrees(b))
                | (TerrainValues::Mask(a), TerrainValues::Mask(b)) => b[i] = a[j],
                (TerrainValues::Color(a), TerrainValues::Color(b)) => b[i] = a[j],
                _ => unreachable!(),
            }
        }
    }
    BudgetedTerrainTile::new(tile, memory)
}

pub(crate) fn scalar_type(tile: &mut TerrainTile, kind: TerrainValueType) {
    if let TerrainValues::ScalarShade(values) = &mut tile.values {
        match kind {
            TerrainValueType::Elevation => {
                tile.values = TerrainValues::Elevation(std::mem::take(values))
            }
            TerrainValueType::Mask => tile.values = TerrainValues::Mask(std::mem::take(values)),
            TerrainValueType::SlopeDegrees => {
                tile.values = TerrainValues::SlopeDegrees(std::mem::take(values))
            }
            TerrainValueType::AspectDegrees => {
                tile.values = TerrainValues::AspectDegrees(std::mem::take(values))
            }
            _ => {}
        }
    }
}

fn combine(
    weights: &[WeightedShade],
    inputs: &[&TerrainTile],
    window: GridWindow,
    control: &TerrainReadControl,
) -> Result<BudgetedTerrainTile> {
    let sum: f64 = weights.iter().map(|weight| weight.weight).sum();
    if !sum.is_finite()
        || sum <= 0.0
        || weights
            .iter()
            .any(|w| !w.weight.is_finite() || w.weight < 0.0)
    {
        return Err(invalid("invalid shade combination weights"));
    }
    let active: Vec<_> = weights
        .iter()
        .filter(|weight| weight.weight > 0.0)
        .collect();
    if active.len() != inputs.len() {
        return Err(invalid("shade combination input count differs"));
    }
    let (mut tile, memory) = allocate(window, false, control)?;
    let TerrainValues::ScalarShade(out) = &mut tile.values else {
        unreachable!()
    };
    for row in 0..window.height {
        control.check_cancelled()?;
        for column in 0..window.width {
            if column.is_multiple_of(1024) {
                control.check_cancelled()?;
            }
            let i = (row * window.width + column) as usize;
            let mut value = 0.0;
            let mut valid = true;
            let mut filled = false;
            for (weight, input) in active.iter().zip(inputs) {
                let TerrainValues::ScalarShade(values) = &input.values else {
                    return Err(invalid("Combine needs scalar shade"));
                };
                let j = offset(
                    input.window,
                    window.x + column as i64,
                    window.y + row as i64,
                )?;
                valid &= input.valid[j];
                if input.valid[j] {
                    // Normalize first: multiplying by large finite raw weights can overflow.
                    value += (weight.weight / sum) * values[j] as f64;
                    filled |= input.filled[j];
                }
            }
            if valid {
                out[i] = value.clamp(0.0, 1.0) as f32;
                tile.valid[i] = true;
                tile.filled[i] = filled;
            }
        }
    }
    control.check_cancelled()?;
    BudgetedTerrainTile::new(tile, memory)
}
