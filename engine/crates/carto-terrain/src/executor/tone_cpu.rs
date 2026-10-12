use super::{Result, cpu, invalid};
use crate::{
    BudgetedTerrainTile, TerrainReadControl,
    gaussian::{GaussianKernelV1, GaussianSupportV1},
    tone,
};
use carto_core::terrain::*;

pub(crate) fn owns(op: &TerrainOperation) -> bool {
    matches!(
        op,
        TerrainOperation::AerialPerspectiveV1 { .. }
            | TerrainOperation::CurveV1 { .. }
            | TerrainOperation::LevelsV1 { .. }
            | TerrainOperation::ClampShadeV1 { .. }
            | TerrainOperation::BlurShadeV1 { .. }
            | TerrainOperation::UnsharpShadeV1 { .. }
            | TerrainOperation::BlendV1 { .. }
    )
}

pub(crate) fn execute(
    op: &TerrainOperation,
    inputs: &[&TerrainTile],
    window: GridWindow,
    grid: &ProcessingGrid,
    control: &TerrainReadControl,
) -> Result<BudgetedTerrainTile> {
    control.check_cancelled()?;
    match op {
        TerrainOperation::BlendV1 {
            mask,
            mode,
            opacity,
            ..
        } => {
            return blend(inputs, window, mask.is_some(), *mode, *opacity, control);
        }
        TerrainOperation::BlurShadeV1 {
            sigma_m,
            truncate_sigma,
            ..
        }
        | TerrainOperation::UnsharpShadeV1 {
            sigma_m,
            truncate_sigma,
            ..
        } => {
            if inputs.len() != 1 {
                return Err(invalid("blur requires one shade input"));
            }
            let amount = if let TerrainOperation::UnsharpShadeV1 { amount, .. } = op {
                Some(*amount)
            } else {
                None
            };
            return blur(
                inputs[0],
                window,
                grid,
                *sigma_m,
                *truncate_sigma,
                amount,
                control,
            );
        }
        _ => {}
    }
    let input = inputs
        .first()
        .ok_or_else(|| invalid("tone input is missing"))?;
    let TerrainValues::ScalarShade(values) = &input.values else {
        return Err(invalid("tone requires scalar shade"));
    };
    let elevation = if matches!(op, TerrainOperation::AerialPerspectiveV1 { .. }) {
        if inputs.len() != 2 {
            return Err(invalid("aerial perspective requires shade and elevation"));
        }
        let TerrainValues::Elevation(values) = &inputs[1].values else {
            return Err(invalid("aerial perspective requires physical elevation"));
        };
        Some((inputs[1], values))
    } else {
        if inputs.len() != 1 {
            return Err(invalid("scalar tone requires one shade input"));
        }
        None
    };
    let (mut result, memory) = cpu::allocate(window, false, control)?;
    let TerrainValues::ScalarShade(out) = &mut result.values else {
        unreachable!()
    };
    for row in 0..window.height {
        control.check_cancelled()?;
        for column in 0..window.width {
            if column.is_multiple_of(256) {
                control.check_cancelled()?;
            }
            let (x, y) = (window.x + i64::from(column), window.y + i64::from(row));
            let i = (row * window.width + column) as usize;
            let j = cpu::offset(input.window, x, y)?;
            if !input.valid[j] {
                continue;
            }
            let mut filled = input.filled[j];
            let shade = f64::from(values[j]);
            let value = match op {
                TerrainOperation::AerialPerspectiveV1 {
                    range_m,
                    strength,
                    brightness,
                    ..
                } => {
                    let (elevation, values) =
                        elevation.ok_or_else(|| invalid("missing elevation"))?;
                    let k = cpu::offset(elevation.window, x, y)?;
                    if !elevation.valid[k] {
                        continue;
                    }
                    filled |= elevation.filled[k];
                    tone::aerial(
                        shade,
                        f64::from(values[k]),
                        *range_m,
                        *strength,
                        *brightness,
                    )
                }
                TerrainOperation::CurveV1 { points, .. } => tone::curve(shade, points),
                TerrainOperation::LevelsV1 {
                    input_range,
                    gamma,
                    output_range,
                    ..
                } => tone::levels(shade, *input_range, *gamma, *output_range),
                TerrainOperation::ClampShadeV1 { range, .. } => shade.clamp(range[0], range[1]),
                _ => return Err(invalid("unsupported tone operation")),
            };
            if !value.is_finite() {
                return Err(invalid("tone output exceeded finite range"));
            }
            out[i] = value.clamp(0.0, 1.0) as f32;
            result.valid[i] = true;
            result.filled[i] = filled;
        }
    }
    control.check_cancelled()?;
    BudgetedTerrainTile::new(result, memory)
}

#[allow(clippy::too_many_arguments)]
fn blur(
    input: &TerrainTile,
    window: GridWindow,
    grid: &ProcessingGrid,
    sigma_m: f64,
    truncate_sigma: f64,
    amount: Option<f64>,
    control: &TerrainReadControl,
) -> Result<BudgetedTerrainTile> {
    let TerrainValues::ScalarShade(values) = &input.values else {
        return Err(invalid("blur requires scalar shade"));
    };
    let kernel = GaussianKernelV1::new(
        GaussianSupportV1::resolve(sigma_m, truncate_sigma, grid.resolution_m)?,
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
            .map_err(|_| invalid("blur intermediate height overflow"))?,
    };
    let (mut middle, _middle_memory) = cpu::allocate(middle_window, false, control)?;
    let TerrainValues::ScalarShade(mid) = &mut middle.values else {
        unreachable!()
    };
    for row in 0..middle_window.height {
        control.check_cancelled()?;
        let y = middle_window.y + i64::from(row);
        for column in 0..middle_window.width {
            if column.is_multiple_of(32) {
                control.check_cancelled()?;
            }
            let x = middle_window.x + i64::from(column);
            if x < radius || x + radius >= grid.width as i64 {
                continue;
            }
            let i = (row * middle_window.width + column) as usize;
            let (mut value, mut valid, mut filled) = (0.0, true, false);
            for (k, weight) in kernel.weights().iter().enumerate() {
                let j = cpu::offset(input.window, x + k as i64 - radius, y)?;
                if !input.valid[j] {
                    valid = false;
                    break;
                }
                value += weight * f64::from(values[j]);
                filled |= input.filled[j];
            }
            if valid {
                mid[i] = value.clamp(0.0, 1.0) as f32;
                middle.valid[i] = true;
                middle.filled[i] = filled;
            }
        }
    }
    let (mut result, memory) = cpu::allocate(window, false, control)?;
    let TerrainValues::ScalarShade(out) = &mut result.values else {
        unreachable!()
    };
    for row in 0..window.height {
        control.check_cancelled()?;
        let y = window.y + i64::from(row);
        if y < radius || y + radius >= grid.height as i64 {
            continue;
        }
        for column in 0..window.width {
            if column.is_multiple_of(32) {
                control.check_cancelled()?;
            }
            let x = window.x + i64::from(column);
            let i = (row * window.width + column) as usize;
            let (mut value, mut valid, mut filled) = (0.0, true, false);
            for (k, weight) in kernel.weights().iter().enumerate() {
                let j = cpu::offset(middle_window, x, y + k as i64 - radius)?;
                if !middle.valid[j] {
                    valid = false;
                    break;
                }
                value += weight * f64::from(mid[j]);
                filled |= middle.filled[j];
            }
            if valid {
                if let Some(amount) = amount {
                    let original = f64::from(values[cpu::offset(input.window, x, y)?]);
                    value = original + amount * (original - value);
                }
                out[i] = value.clamp(0.0, 1.0) as f32;
                result.valid[i] = true;
                result.filled[i] = filled;
            }
        }
    }
    control.check_cancelled()?;
    BudgetedTerrainTile::new(result, memory)
}

fn blend(
    inputs: &[&TerrainTile],
    window: GridWindow,
    has_mask: bool,
    mode: TerrainBlend,
    opacity: f64,
    control: &TerrainReadControl,
) -> Result<BudgetedTerrainTile> {
    if inputs.len() != if has_mask { 3 } else { 2 } {
        return Err(invalid("blend input count differs"));
    }
    let (TerrainValues::Color(bottom), TerrainValues::Color(top)) =
        (&inputs[0].values, &inputs[1].values)
    else {
        return Err(invalid("blend requires premultiplied color inputs"));
    };
    let mask = if has_mask {
        let TerrainValues::Mask(values) = &inputs[2].values else {
            return Err(invalid("blend requires typed mask"));
        };
        Some((inputs[2], values))
    } else {
        None
    };
    let (mut result, memory) = cpu::allocate(window, true, control)?;
    let TerrainValues::Color(out) = &mut result.values else {
        unreachable!()
    };
    for row in 0..window.height {
        control.check_cancelled()?;
        for column in 0..window.width {
            if column.is_multiple_of(256) {
                control.check_cancelled()?;
            }
            let (x, y) = (window.x + i64::from(column), window.y + i64::from(row));
            let i = (row * window.width + column) as usize;
            let b = cpu::offset(inputs[0].window, x, y)?;
            let t = cpu::offset(inputs[1].window, x, y)?;
            let bottom_valid = inputs[0].valid[b];
            let mut top_valid = inputs[1].valid[t];
            let (factor, mask_filled) = if let Some((mask, values)) = mask {
                let m = cpu::offset(mask.window, x, y)?;
                top_valid &= mask.valid[m];
                (
                    if mask.valid[m] {
                        opacity * f64::from(values[m])
                    } else {
                        0.0
                    },
                    mask.valid[m] && mask.filled[m],
                )
            } else {
                (opacity, false)
            };
            if !bottom_valid && !top_valid {
                continue;
            }
            let bottom_value = if bottom_valid { bottom[b] } else { [0.; 4] };
            let top_value = if top_valid { top[t] } else { [0.; 4] };
            out[i] = tone::blend(bottom_value, top_value, mode, factor);
            let alpha_top = f64::from(top_value[3]) * factor;
            result.valid[i] = true;
            result.filled[i] = (bottom_value[3] > 0.0
                && (alpha_top < 1.0 || mode != TerrainBlend::Normal)
                && inputs[0].filled[b])
                || (alpha_top > 0.0 && (inputs[1].filled[t] || mask_filled));
        }
    }
    control.check_cancelled()?;
    BudgetedTerrainTile::new(result, memory)
}

#[cfg(test)]
mod tests {
    use super::*;
    use carto_core::Crs;
    fn grid(width: u32, height: u32) -> ProcessingGrid {
        ProcessingGrid {
            crs: Crs::Epsg { code: 2056 },
            origin: [0., height as f64],
            resolution_m: 1.,
            width: width.into(),
            height: height.into(),
        }
    }
    fn window(width: u32, height: u32) -> GridWindow {
        GridWindow {
            x: 0,
            y: 0,
            width,
            height,
        }
    }
    #[test]
    fn blur_impulse_has_independent_weights_and_strict_hole_support() {
        let grid = grid(9, 9);
        let window = window(9, 9);
        let mut input = TerrainTile {
            window,
            values: TerrainValues::ScalarShade(vec![0.; 81]),
            valid: vec![true; 81],
            filled: vec![false; 81],
        };
        if let TerrainValues::ScalarShade(values) = &mut input.values {
            values[40] = 1.;
        }
        input.filled[40] = true;
        let control = TerrainReadControl::new(32768).unwrap();
        let output = blur(&input, window, &grid, 1., 1., None, &control).unwrap();
        let TerrainValues::ScalarShade(values) = &output.values else {
            unreachable!()
        };
        assert!((values[40] - 0.20417996).abs() < 1e-7);
        assert!((values[39] - 0.123841405).abs() < 1e-7);
        assert!((values[30] - 0.07511361).abs() < 1e-7);
        assert!((values.iter().sum::<f32>() - 1.).abs() < 2e-7);
        assert_eq!(output.valid.iter().filter(|&&v| v).count(), 49);
        assert_eq!(output.filled.iter().filter(|&&v| v).count(), 9);
        assert!(output.valid[10]);
        assert_eq!(values[10], 0.); // valid black
        drop(output);
        input.valid[40] = false;
        input.filled[40] = false;
        if let TerrainValues::ScalarShade(values) = &mut input.values {
            values[40] = f32::NAN;
        }
        let output = blur(&input, window, &grid, 1., 1., None, &control).unwrap();
        assert_eq!(output.valid.iter().filter(|&&v| v).count(), 40);
        assert!(!output.valid[40]);
        assert!(output.valid[10]);
        assert!(output.filled.iter().all(|v| !v));
        drop(output);
        assert_eq!(control.used_bytes(), 0);
    }
    #[test]
    fn alpha_masks_and_missing_top_preserve_valid_lower_color_without_dark_edges() {
        let w = window(4, 1);
        let control = TerrainReadControl::new(32768).unwrap();
        let bottom = TerrainTile {
            window: w,
            values: TerrainValues::Color(vec![[0., 0., 0.5, 0.5]; 4]),
            valid: vec![true; 4],
            filled: vec![false; 4],
        };
        let top = TerrainTile {
            window: w,
            values: TerrainValues::Color(vec![
                [0.5, 0., 0., 0.5],
                [f32::NAN; 4],
                [0.; 4],
                [0.5, 0., 0., 0.5],
            ]),
            valid: vec![true, false, true, true],
            filled: vec![false; 4],
        };
        let mask = TerrainTile {
            window: w,
            values: TerrainValues::Mask(vec![1., 1., 0., f32::NAN]),
            valid: vec![true, true, true, false],
            filled: vec![false; 4],
        };
        let result = blend(
            &[&bottom, &top, &mask],
            w,
            true,
            TerrainBlend::Normal,
            1.,
            &control,
        )
        .unwrap();
        let TerrainValues::Color(values) = &result.values else {
            unreachable!()
        };
        assert_eq!(values[0], [0.5, 0., 0.25, 0.75]);
        assert!(values[1..].iter().all(|v| *v == [0., 0., 0.5, 0.5]));
        assert!(result.valid.iter().all(|v| *v));
        drop(result);
        assert_eq!(control.used_bytes(), 0);
    }
    #[test]
    fn opaque_blends_keep_bottom_provenance_when_its_color_contributes() {
        let w = window(1, 1);
        let control = TerrainReadControl::new(32768).unwrap();
        let bottom = TerrainTile {
            window: w,
            values: TerrainValues::Color(vec![[0.25, 0.25, 0.25, 1.]]),
            valid: vec![true],
            filled: vec![true],
        };
        let top = TerrainTile {
            window: w,
            values: TerrainValues::Color(vec![[0.75, 0.75, 0.75, 1.]]),
            valid: vec![true],
            filled: vec![false],
        };
        for mode in [
            TerrainBlend::Normal,
            TerrainBlend::Multiply,
            TerrainBlend::Screen,
            TerrainBlend::Overlay,
        ] {
            let result = blend(&[&bottom, &top], w, false, mode, 1., &control).unwrap();
            assert_eq!(result.filled[0], mode != TerrainBlend::Normal);
        }
        assert_eq!(control.used_bytes(), 0);
    }
}
