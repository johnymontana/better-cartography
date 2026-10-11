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
    input: &TerrainTile,
    window: GridWindow,
    grid: &ProcessingGrid,
    control: &TerrainReadControl,
    timing: &mut super::NodeTiming,
) -> Result<BudgetedTerrainTile> {
    let started = std::time::Instant::now();
    let color = matches!(operation, TerrainOperation::ShadeToColorV1 { .. });
    let (mut tile, memory) = allocate(window, color, control)?;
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
            TerrainOperation::ShadeToColorV1 { .. },
            TerrainValues::ScalarShade(shade),
            TerrainValues::Color(out),
        ) => {
            for row in 0..window.height {
                control.check_cancelled()?;
                for column in 0..window.width {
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
        TerrainValues::Mask(_) => match tile.values {
            TerrainValues::ScalarShade(v) => TerrainValues::Mask(v),
            _ => unreachable!(),
        },
        _ => tile.values,
    };
    for row in 0..window.height {
        control.check_cancelled()?;
        for col in 0..window.width {
            let i = (row * window.width + col) as usize;
            let j = offset(input.window, window.x + col as i64, window.y + row as i64)?;
            tile.valid[i] = input.valid[j];
            tile.filled[i] = input.filled[j];
            match (&input.values, &mut tile.values) {
                (TerrainValues::Elevation(a), TerrainValues::Elevation(b))
                | (TerrainValues::ScalarShade(a), TerrainValues::ScalarShade(b))
                | (TerrainValues::Mask(a), TerrainValues::Mask(b)) => b[i] = a[j],
                (TerrainValues::Color(a), TerrainValues::Color(b)) => b[i] = a[j],
                _ => unreachable!(),
            }
        }
    }
    BudgetedTerrainTile::new(tile, memory)
}
