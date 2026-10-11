//! Ordered last-valid-wins composition, before optional void filling.
use crate::{TerrainReadControl, TerrainReadError};
use carto_core::terrain::{TerrainTile, TerrainValues};

/// Streaming form of the same last-valid rule. Invalid samples preserve all
/// prior fields; valid samples replace both height and fill provenance.
pub fn compose_last_valid_sample(
    destination_value: &mut f32,
    destination_valid: &mut bool,
    destination_filled: &mut bool,
    source_value: f32,
    source_valid: bool,
    source_filled: bool,
) -> Result<(), TerrainReadError> {
    if (source_valid && !source_value.is_finite()) || (source_filled && !source_valid) {
        return Err(TerrainReadError::InvalidSource(
            "mosaic samples require finite valid heights and filled implies valid".into(),
        ));
    }
    if source_valid {
        *destination_value = source_value;
        *destination_valid = true;
        *destination_filled = source_filled;
    }
    Ok(())
}

/// Mutates private work-in-progress output. The provider must discard it on
/// error and publish only after all sources complete in declared list order.
pub fn compose_last_valid(
    destination: &mut TerrainTile,
    source: &TerrainTile,
    control: &TerrainReadControl,
) -> Result<(), TerrainReadError> {
    control.check_cancelled()?;
    destination
        .validate()
        .map_err(|e| TerrainReadError::InvalidSource(e.to_string()))?;
    source
        .validate()
        .map_err(|e| TerrainReadError::InvalidSource(e.to_string()))?;
    if destination.window != source.window {
        return Err(TerrainReadError::InvalidConfiguration(
            "mosaic windows differ".into(),
        ));
    }
    let (TerrainValues::Elevation(output), TerrainValues::Elevation(input)) =
        (&mut destination.values, &source.values)
    else {
        return Err(TerrainReadError::InvalidConfiguration(
            "elevation composition requires numeric elevation tiles".into(),
        ));
    };
    for i in 0..input.len() {
        if i % 4096 == 0 {
            control.check_cancelled()?;
        }
        compose_last_valid_sample(
            &mut output[i],
            &mut destination.valid[i],
            &mut destination.filled[i],
            input[i],
            source.valid[i],
            source.filled[i],
        )?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use carto_core::terrain::GridWindow;
    #[test]
    fn later_invalid_does_not_erase_valid_zero_or_negative_heights() {
        let make = |values, valid| TerrainTile {
            window: GridWindow {
                x: 4,
                y: 2,
                width: 3,
                height: 1,
            },
            values: TerrainValues::Elevation(values),
            valid,
            filled: vec![false; 3],
        };
        let mut output = make(vec![7.0, 8.0, 9.0], vec![true; 3]);
        let next = make(vec![0.0, f32::NAN, -2.0], vec![true, false, true]);
        let control = TerrainReadControl::new(1024).unwrap();
        compose_last_valid(&mut output, &next, &control).unwrap();
        assert_eq!(
            output.values,
            TerrainValues::Elevation(vec![0.0, 8.0, -2.0])
        );
        assert_eq!(output.valid, vec![true; 3]);
        let before = output.clone();
        control.cancel();
        assert_eq!(
            compose_last_valid(&mut output, &next, &control),
            Err(TerrainReadError::Cancelled)
        );
        assert_eq!(output, before);
    }
}
