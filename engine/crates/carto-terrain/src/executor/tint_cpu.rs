use super::{Result, cpu, invalid};
use crate::{BudgetedTerrainTile, TerrainReadControl, tint::PreparedTintV1};
use carto_core::terrain::*;

pub(crate) fn execute(
    operation: &TerrainOperation,
    inputs: &[&TerrainTile],
    window: GridWindow,
    control: &TerrainReadControl,
) -> Result<BudgetedTerrainTile> {
    control.check_cancelled()?;
    if let TerrainOperation::ModulateColorV1 { strength, .. } = operation {
        return modulate(inputs, window, *strength, control);
    }
    let TerrainOperation::TintV1 {
        stops,
        reference_m,
        stepped,
        ..
    } = operation
    else {
        return Err(invalid("expected tint operation"));
    };
    let [input] = inputs else {
        return Err(invalid("tint requires one physical elevation input"));
    };
    let TerrainValues::Elevation(elevation) = &input.values else {
        return Err(invalid("tint requires physical elevation, not shade"));
    };
    let ramp = PreparedTintV1::new(stops, *reference_m, *stepped, control)?;
    let (mut tile, memory) = cpu::allocate(window, true, control)?;
    let TerrainValues::Color(out) = &mut tile.values else {
        unreachable!()
    };
    for row in 0..window.height {
        control.check_cancelled()?;
        for column in 0..window.width {
            if column.is_multiple_of(256) {
                control.check_cancelled()?;
            }
            let i = (row * window.width + column) as usize;
            let j = cpu::offset(
                input.window,
                window.x + i64::from(column),
                window.y + i64::from(row),
            )?;
            if !input.valid[j] {
                continue;
            }
            if !elevation[j].is_finite() {
                return Err(invalid("valid tint elevation must be finite"));
            }
            out[i] = ramp.sample(elevation[j]);
            tile.valid[i] = true;
            tile.filled[i] = input.filled[j];
        }
    }
    control.check_cancelled()?;
    BudgetedTerrainTile::new(tile, memory)
}

/// RGB gain only: this is not Porter-Duff compositing and never changes alpha.
fn modulate(
    inputs: &[&TerrainTile],
    window: GridWindow,
    strength: f64,
    control: &TerrainReadControl,
) -> Result<BudgetedTerrainTile> {
    if !strength.is_finite() || !(0.0..=1.0).contains(&strength) {
        return Err(invalid("modulation strength must be finite and in [0,1]"));
    }
    let [color, shade] = inputs else {
        return Err(invalid(
            "modulation requires color followed by scalar shade",
        ));
    };
    let (TerrainValues::Color(colors), TerrainValues::ScalarShade(shades)) =
        (&color.values, &shade.values)
    else {
        return Err(invalid(
            "modulation requires color followed by scalar shade",
        ));
    };
    let (mut tile, memory) = cpu::allocate(window, true, control)?;
    let TerrainValues::Color(out) = &mut tile.values else {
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
            let c = cpu::offset(color.window, x, y)?;
            let s = cpu::offset(shade.window, x, y)?;
            if !color.valid[c] {
                continue;
            }
            let rgba = colors[c];
            if !rgba
                .iter()
                .all(|v| v.is_finite() && (0.0..=1.0).contains(v))
                || rgba[..3].iter().any(|v| *v > rgba[3])
            {
                return Err(invalid(
                    "valid modulation color must be premultiplied linear RGBA",
                ));
            }
            // Copy first so missing shade and strength=0 are exact identity,
            // including signed zero. Alpha never enters floating arithmetic.
            out[i] = rgba;
            tile.valid[i] = true;
            tile.filled[i] = color.filled[c];
            if strength > 0.0 && shade.valid[s] {
                let value = f64::from(shades[s]);
                if !value.is_finite() || !(0.0..=1.0).contains(&value) {
                    return Err(invalid("valid modulation shade must be in [0,1]"));
                }
                let factor = (1.0 - strength) + strength * value;
                for channel in &mut out[i][..3] {
                    *channel = (f64::from(*channel) * factor) as f32;
                }
                tile.filled[i] |= shade.filled[s];
            }
        }
    }
    control.check_cancelled()?;
    BudgetedTerrainTile::new(tile, memory)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::TerrainReadError;
    use std::sync::atomic::Ordering;

    fn inputs() -> (TerrainTile, TerrainTile) {
        let window = GridWindow {
            x: 7,
            y: -2,
            width: 6,
            height: 1,
        };
        (
            TerrainTile {
                window,
                values: TerrainValues::Color(vec![
                    [0.5, 0.25, 0.125, 0.5],
                    [0.25, 0.125, 0.0625, 0.5],
                    [f32::NAN; 4],
                    [0.0, -0.0, 0.0, -0.0],
                    [0.5, 0.25, 0.125, 0.5],
                    [0.5, 0.25, 0.125, 0.5],
                ]),
                valid: vec![true, true, false, true, true, true],
                filled: vec![false, true, false, false, false, false],
            },
            TerrainTile {
                window,
                values: TerrainValues::ScalarShade(vec![0.25, f32::NAN, 1., 0.5, 0., 1.]),
                valid: vec![true, false, true, true, true, true],
                filled: vec![true, false, true, true, false, false],
            },
        )
    }
    fn operation(strength: f64) -> TerrainOperation {
        TerrainOperation::ModulateColorV1 {
            color: TerrainInput::OriginalElevation,
            shade: TerrainInput::OriginalElevation,
            strength,
        }
    }
    #[test]
    fn modulation_uses_literal_rgb_gain_and_preserves_alpha_mask_and_provenance() {
        let (color, shade) = inputs();
        let control = TerrainReadControl::new(4096).unwrap();
        let result = execute(&operation(0.5), &[&color, &shade], color.window, &control).unwrap();
        let TerrainValues::Color(values) = &result.values else {
            panic!()
        };
        assert_eq!(values[0], [0.3125, 0.15625, 0.078125, 0.5]);
        assert_eq!(values[1], [0.25, 0.125, 0.0625, 0.5]);
        assert_eq!(values[2], [0.; 4]);
        assert_eq!(values[3][3].to_bits(), (-0.0f32).to_bits());
        assert_eq!(values[4], [0.25, 0.125, 0.0625, 0.5]);
        assert_eq!(values[5], [0.5, 0.25, 0.125, 0.5]);
        assert_eq!(result.valid, color.valid);
        assert_eq!(result.filled, [true, true, false, true, false, false]);
        let full = execute(&operation(1.0), &[&color, &shade], color.window, &control).unwrap();
        let TerrainValues::Color(values) = &full.values else {
            panic!()
        };
        assert_eq!(values[4], [0., 0., 0., 0.5]);
        drop(result);
        drop(full);
        assert_eq!(control.used_bytes(), 0);
    }
    #[test]
    fn modulation_zero_strength_is_bit_identity_but_requires_both_typed_inputs() {
        let (color, shade) = inputs();
        let control = TerrainReadControl::new(4096).unwrap();
        let result = execute(&operation(0.0), &[&color, &shade], color.window, &control).unwrap();
        let (TerrainValues::Color(actual), TerrainValues::Color(expected)) =
            (&result.values, &color.values)
        else {
            panic!()
        };
        for (i, rgba) in actual.iter().enumerate() {
            if color.valid[i] {
                assert_eq!(rgba.map(f32::to_bits), expected[i].map(f32::to_bits));
            } else {
                assert_eq!(*rgba, [0.; 4]);
            }
        }
        assert_eq!(result.valid, color.valid);
        assert_eq!(result.filled, color.filled);
        assert!(execute(&operation(0.), &[&color], color.window, &control).is_err());
        assert!(execute(&operation(0.), &[&shade, &color], color.window, &control).is_err());
    }
    #[test]
    fn modulation_crops_each_window_and_releases_budget_on_error_or_cancel() {
        let (color, mut shade) = inputs();
        shade.window.x -= 1;
        shade.window.width += 1;
        let TerrainValues::ScalarShade(values) = &mut shade.values else {
            panic!()
        };
        values.insert(0, f32::NAN);
        shade.valid.insert(0, false);
        shade.filled.insert(0, false);
        let control = TerrainReadControl::new(4096).unwrap();
        let window = GridWindow {
            x: 8,
            width: 3,
            ..color.window
        };
        let result = execute(&operation(0.5), &[&color, &shade], window, &control).unwrap();
        assert_eq!(result.valid, [true, false, true]);
        assert_eq!(result.filled, [true, false, true]);
        drop(result);
        for strength in [f64::NAN, f64::INFINITY, -0.1, 1.1] {
            assert!(execute(&operation(strength), &[&color, &shade], window, &control).is_err());
        }
        let small = TerrainReadControl::new(1).unwrap();
        assert!(matches!(
            execute(&operation(1.), &[&color, &shade], window, &small),
            Err(TerrainReadError::BudgetExceeded { .. })
        ));
        assert_eq!(small.used_bytes(), 0);
        control.cancellation_token().store(true, Ordering::Relaxed);
        assert!(matches!(
            execute(&operation(1.), &[&color, &shade], window, &control),
            Err(TerrainReadError::Cancelled)
        ));
        assert_eq!(control.used_bytes(), 0);
    }
}
