//! CPU elevation wrappers. The complete declared neighbourhood must be valid.
use super::*;
use crate::generalization::{BilateralSupportV1, DiffusionSupportV1};

pub(super) fn execute(
    operation: &TerrainOperation,
    input: &TerrainTile,
    window: GridWindow,
    grid: &ProcessingGrid,
    control: &TerrainReadControl,
) -> Result<BudgetedTerrainTile> {
    match operation {
        TerrainOperation::GaussianV1 {
            sigma_m,
            truncate_sigma,
            ..
        } => gaussian(input, window, grid, *sigma_m, *truncate_sigma, control),
        TerrainOperation::BilateralV1 {
            spatial_sigma_m,
            range_sigma_m,
            truncate_sigma,
            ..
        } => {
            let support = BilateralSupportV1::resolve(
                *spatial_sigma_m,
                *range_sigma_m,
                *truncate_sigma,
                grid.resolution_m,
            )?;
            bilateral(input, window, grid, support, control)
        }
        TerrainOperation::PeronaMalikV1 {
            diffusion_sigma_m,
            gradient_threshold,
            ..
        } => {
            let support = DiffusionSupportV1::resolve(
                *diffusion_sigma_m,
                *gradient_threshold,
                grid.resolution_m,
            )?;
            diffusion(input, window, grid, support, control)
        }
        _ => Err(invalid("not an elevation generalization operation")),
    }
}
fn elevation(tile: &TerrainTile) -> Result<&[f32]> {
    match &tile.values {
        TerrainValues::Elevation(values) => Ok(values),
        _ => Err(invalid("generalization requires metre elevation")),
    }
}
fn output(
    window: GridWindow,
    control: &TerrainReadControl,
) -> Result<(TerrainTile, crate::TerrainMemoryReservation)> {
    let (mut tile, memory) = allocate(window, false, control)?;
    scalar_type(&mut tile, TerrainValueType::Elevation);
    Ok((tile, memory))
}
fn gaussian(
    input: &TerrainTile,
    window: GridWindow,
    grid: &ProcessingGrid,
    sigma_m: f64,
    truncate_sigma: f64,
    control: &TerrainReadControl,
) -> Result<BudgetedTerrainTile> {
    let kernel = crate::gaussian::GaussianKernelV1::new(
        crate::gaussian::GaussianSupportV1::resolve(sigma_m, truncate_sigma, grid.resolution_m)?,
        control,
    )?;
    let radius = i64::from(kernel.support().radius_cells());
    let top = (window.y - radius).max(0);
    let bottom = (window.y + i64::from(window.height) + radius).min(grid.height as i64);
    let middle_window = GridWindow {
        x: window.x,
        y: top,
        width: window.width,
        height: u32::try_from(bottom - top)
            .map_err(|_| invalid("Gaussian intermediate height overflow"))?,
    };
    let mut previous: Option<BudgetedTerrainTile> = None;
    for (horizontal, target) in [(true, middle_window), (false, window)] {
        let source = previous.as_deref().unwrap_or(input);
        let values = elevation(source)?;
        let (mut tile, memory) = output(target, control)?;
        let TerrainValues::Elevation(out) = &mut tile.values else {
            unreachable!()
        };
        for row in 0..target.height {
            control.check_cancelled()?;
            let y = target.y + i64::from(row);
            for column in 0..target.width {
                if column.is_multiple_of(32) {
                    control.check_cancelled()?;
                }
                let x = target.x + i64::from(column);
                if if horizontal {
                    x < radius || x + radius >= grid.width as i64
                } else {
                    y < radius || y + radius >= grid.height as i64
                } {
                    continue;
                }
                let center = offset(source.window, x, y)?;
                if !source.valid[center] {
                    continue;
                }
                let base = f64::from(values[center]);
                let (mut delta, mut valid, mut filled) = (0., true, false);
                for (k, weight) in kernel.weights().iter().enumerate() {
                    let d = k as i64 - radius;
                    let j = offset(
                        source.window,
                        x + if horizontal { d } else { 0 },
                        y + if horizontal { 0 } else { d },
                    )?;
                    if !source.valid[j] {
                        valid = false;
                        break;
                    }
                    delta += weight * (f64::from(values[j]) - base);
                    filled |= source.filled[j];
                }
                if valid {
                    let v = (base + delta) as f32;
                    if !v.is_finite() {
                        return Err(invalid("Gaussian elevation exceeded finite range"));
                    }
                    let i = (row * target.width + column) as usize;
                    out[i] = v;
                    tile.valid[i] = true;
                    tile.filled[i] = filled;
                }
            }
        }
        previous = Some(BudgetedTerrainTile::new(tile, memory)?);
    }
    previous.ok_or_else(|| invalid("Gaussian requires two separable passes"))
}
fn bilateral(
    input: &TerrainTile,
    window: GridWindow,
    grid: &ProcessingGrid,
    support: BilateralSupportV1,
    control: &TerrainReadControl,
) -> Result<BudgetedTerrainTile> {
    let values = elevation(input)?;
    let (mut tile, memory) = output(window, control)?;
    let TerrainValues::Elevation(out) = &mut tile.values else {
        unreachable!()
    };
    let r = i64::from(support.radius);
    for row in 0..window.height {
        control.check_cancelled()?;
        for column in 0..window.width {
            control.check_cancelled()?;
            let x = window.x + i64::from(column);
            let y = window.y + i64::from(row);
            let i = (row * window.width + column) as usize;
            if x < r || y < r || x + r >= grid.width as i64 || y + r >= grid.height as i64 {
                continue;
            }
            let centre = offset(input.window, x, y)?;
            if !input.valid[centre] {
                continue;
            }
            let centre_value = f64::from(values[centre]);
            let (mut numerator, mut denominator) = (0.0, 0.0);
            let mut valid = true;
            let mut filled = false;
            for dy in -r..=r {
                control.check_cancelled()?;
                for dx in -r..=r {
                    let j = offset(input.window, x + dx, y + dy)?;
                    if !input.valid[j] {
                        valid = false;
                        break;
                    }
                    filled |= input.filled[j];
                    let delta = f64::from(values[j]) - centre_value;
                    let sx = dx as f64 / support.sigma_cells;
                    let sy = dy as f64 / support.sigma_cells;
                    let range = delta / support.range_sigma_m;
                    let weight = (-0.5 * (sx * sx + sy * sy + range * range)).exp();
                    // A centred weighted mean preserves exact flat/DC values and
                    // avoids summing the large absolute elevation at every tap.
                    numerator += weight * delta;
                    denominator += weight;
                }
                if !valid {
                    break;
                }
            }
            if valid {
                let result = centre_value + numerator / denominator;
                let result = result as f32;
                if !result.is_finite() {
                    return Err(invalid("bilateral output exceeded finite range"));
                }
                out[i] = result;
                tile.valid[i] = true;
                tile.filled[i] = filled;
            }
        }
    }
    BudgetedTerrainTile::new(tile, memory)
}
fn diffusion(
    input: &TerrainTile,
    window: GridWindow,
    grid: &ProcessingGrid,
    support: DiffusionSupportV1,
    control: &TerrainReadControl,
) -> Result<BudgetedTerrainTile> {
    // Each stage computes precisely the region needed by its successors. This
    // keeps absolute stencil order identical for full/tiled execution and does
    // not need to publish meaningless values near the temporary halo boundary.
    let mut previous: Option<BudgetedTerrainTile> = None;
    for pass in 0..support.steps {
        control.check_cancelled()?;
        let remaining = support.steps - pass - 1;
        let target = super::super::CellInsets::radius(remaining).expand(window, grid)?;
        let source = previous.as_deref().unwrap_or(input);
        let values = elevation(source)?;
        let (mut tile, memory) = output(target, control)?;
        let TerrainValues::Elevation(out) = &mut tile.values else {
            unreachable!()
        };
        for row in 0..target.height {
            control.check_cancelled()?;
            for column in 0..target.width {
                if column.is_multiple_of(256) {
                    control.check_cancelled()?;
                }
                let x = target.x + i64::from(column);
                let y = target.y + i64::from(row);
                if x == 0 || y == 0 || x + 1 >= grid.width as i64 || y + 1 >= grid.height as i64 {
                    continue;
                }
                let centre = offset(source.window, x, y)?;
                if !source.valid[centre] {
                    continue;
                }
                let v = f64::from(values[centre]);
                let mut flux = 0.0;
                let mut valid = true;
                let mut filled = source.filled[centre];
                for (dx, dy) in [(0, -1), (1, 0), (0, 1), (-1, 0)] {
                    let j = offset(source.window, x + dx, y + dy)?;
                    if !source.valid[j] {
                        valid = false;
                        break;
                    }
                    filled |= source.filled[j];
                    let delta = f64::from(values[j]) - v;
                    let gradient = (delta / grid.resolution_m) / support.gradient_threshold;
                    flux += delta / (1.0 + gradient * gradient);
                }
                if valid {
                    let result = (v + support.lambda * flux) as f32;
                    if !result.is_finite() {
                        return Err(invalid("diffusion output exceeded finite range"));
                    }
                    let i = (row * target.width + column) as usize;
                    out[i] = result;
                    tile.valid[i] = true;
                    tile.filled[i] = filled;
                }
            }
        }
        previous = Some(BudgetedTerrainTile::new(tile, memory)?);
    }
    previous.ok_or_else(|| invalid("diffusion requires at least one pass"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use carto_core::Crs;
    fn grid() -> ProcessingGrid {
        ProcessingGrid {
            crs: Crs::Epsg { code: 2056 },
            origin: [2600000., 1200000.],
            resolution_m: 1.,
            width: 33,
            height: 33,
        }
    }
    fn source(f: impl Fn(u32, u32) -> f32) -> TerrainTile {
        let window = GridWindow {
            x: 0,
            y: 0,
            width: 33,
            height: 33,
        };
        let values = (0..33)
            .flat_map(|y| (0..33).map(move |x| (x, y)))
            .map(|(x, y)| f(x, y))
            .collect();
        TerrainTile {
            window,
            values: TerrainValues::Elevation(values),
            valid: vec![true; 1089],
            filled: vec![false; 1089],
        }
    }
    fn operations() -> [TerrainOperation; 3] {
        [
            TerrainOperation::GaussianV1 {
                elevation: TerrainInput::OriginalElevation,
                sigma_m: 1.,
                truncate_sigma: 2.,
            },
            TerrainOperation::BilateralV1 {
                elevation: TerrainInput::OriginalElevation,
                spatial_sigma_m: 1.,
                range_sigma_m: 10.,
                truncate_sigma: 2.,
            },
            TerrainOperation::PeronaMalikV1 {
                elevation: TerrainInput::OriginalElevation,
                diffusion_sigma_m: 1.,
                gradient_threshold: 10.,
            },
        ]
    }
    #[test]
    fn filters_preserve_signed_dc_planes_and_original_elevation() {
        for input in [
            source(|_, _| 0.),
            source(|_, _| -120.),
            source(|x, y| -20. + 2. * x as f32 - 0.5 * y as f32),
        ] {
            let original = input.clone();
            for operation in operations() {
                let control = TerrainReadControl::new(1024 * 1024).unwrap();
                let result = execute(&operation, &input, input.window, &grid(), &control).unwrap();
                let TerrainValues::Elevation(values) = &result.values else {
                    panic!()
                };
                let TerrainValues::Elevation(expected) = &input.values else {
                    panic!()
                };
                assert!(result.valid[16 * 33 + 16]);
                let constant = expected.iter().all(|&v| v == expected[0]);
                for i in 0..values.len() {
                    if result.valid[i] {
                        assert!(
                            (values[i] - expected[i]).abs() <= 1e-6,
                            "DC/plane pixel {i}: {} != {}",
                            values[i],
                            expected[i]
                        );
                        if constant {
                            assert_eq!(
                                values[i].to_bits(),
                                expected[i].to_bits(),
                                "exact DC pixel {i}"
                            );
                        }
                    }
                }
                assert_eq!(input, original);
                assert_eq!(control.used_bytes(), result.reserved_bytes());
                drop(result);
                assert_eq!(control.used_bytes(), 0);
            }
        }
    }
    #[test]
    fn generalization_support_has_strict_holes_and_filled_provenance() {
        for (kind, operation) in operations().into_iter().enumerate() {
            let mut input = source(|_, _| -5.);
            input.valid[16 * 33 + 16] = false;
            let TerrainValues::Elevation(values) = &mut input.values else {
                panic!()
            };
            values[16 * 33 + 16] = f32::NAN;
            input.filled[9 * 33 + 9] = true;
            let control = TerrainReadControl::new(1024 * 1024).unwrap();
            let result = execute(&operation, &input, input.window, &grid(), &control).unwrap();
            let radius = if kind < 2 { 2 } else { 3 };
            let inside = |dx: i32, dy: i32| {
                if kind < 2 {
                    dx.abs().max(dy.abs()) <= radius
                } else {
                    dx.abs() + dy.abs() <= radius
                }
            };
            for y in 0i32..33 {
                for x in 0i32..33 {
                    let i = (y * 33 + x) as usize;
                    let valid = x >= radius
                        && y >= radius
                        && x < 33 - radius
                        && y < 33 - radius
                        && !inside(x - 16, y - 16);
                    assert_eq!(result.valid[i], valid, "kind{kind} at{x},{y}");
                    if valid {
                        assert_eq!(result.filled[i], inside(x - 9, y - 9));
                    }
                }
            }
        }
    }
    #[test]
    fn filters_reduce_small_noise_while_preserving_a_large_ridge_step() {
        let input =
            source(|x, y| if x < 16 { 0. } else { 100. } + if (x + y) % 2 == 0 { 1. } else { -1. });
        let window = GridWindow {
            x: 8,
            y: 8,
            width: 17,
            height: 17,
        };
        for operation in [
            TerrainOperation::BilateralV1 {
                elevation: TerrainInput::OriginalElevation,
                spatial_sigma_m: 1.,
                range_sigma_m: 4.,
                truncate_sigma: 2.,
            },
            TerrainOperation::PeronaMalikV1 {
                elevation: TerrainInput::OriginalElevation,
                diffusion_sigma_m: 1.,
                gradient_threshold: 4.,
            },
        ] {
            let control = TerrainReadControl::new(1024 * 1024).unwrap();
            let result = execute(&operation, &input, window, &grid(), &control).unwrap();
            let TerrainValues::Elevation(values) = &result.values else {
                panic!()
            };
            assert!(result.valid.iter().all(|&v| v));
            let mut squared_error = 0.;
            for y in 0..17 {
                for x in 0..17 {
                    let expected = if x + 8 < 16 { 0. } else { 100. };
                    let value = values[y * 17 + x];
                    squared_error += f64::from(value - expected).powi(2);
                    assert!(
                        (value - expected).abs() < 1.,
                        "step overshoot or unsmoothed noise: {value}"
                    );
                }
            }
            let rmse = (squared_error / 289.).sqrt();
            assert!(rmse < 0.5, "fixed noise-removal gate: {rmse}");
            let left = values[8 * 17 + 7];
            let right = values[8 * 17 + 8];
            assert!(
                right - left > 98.,
                "ridge contrast was blurred: {left},{right}"
            );
        }
    }
    #[test]
    fn generalization_budget_errors_and_cancel_release_intermediates() {
        let input = source(|x, y| (x + y) as f32);
        for operation in operations() {
            let control = TerrainReadControl::new(128).unwrap();
            assert!(matches!(
                execute(&operation, &input, input.window, &grid(), &control),
                Err(crate::TerrainReadError::BudgetExceeded { .. })
            ));
            assert_eq!(control.used_bytes(), 0);
            let control = TerrainReadControl::new(1024 * 1024).unwrap();
            control.cancel();
            assert!(matches!(
                execute(&operation, &input, input.window, &grid(), &control),
                Err(crate::TerrainReadError::Cancelled)
            ));
            assert_eq!(control.used_bytes(), 0);
        }
    }
}
