//! Premultiplied RGBA8 composition in encoded sRGB (PM-10, RD-08).
use super::manifest::ComposeStep;
use super::tiles::TILE_PX;
use std::collections::HashSet;
use thiserror::Error;

pub const LOSSLESS_TOLERANCE: u8 = 2;

#[derive(Debug, Error, PartialEq)]
pub enum ComposeError {
    #[error("invalid tile or plane dimensions")]
    Size,
    #[error("RGBA channels exceed the premultiplied alpha")]
    Alpha,
    #[error("nested frame steps are unsupported")]
    NestedFrame,
    #[error(
        "lossless composition differs from the direct render by {max_difference}/255 (limit 2/255)"
    )]
    Fidelity { max_difference: u8 },
}

fn multiply(a: u8, b: u8) -> u8 {
    ((u16::from(a) * u16::from(b) + 127) / 255) as u8
}

/// Validate a colour plane after decoding, including hidden planes.
pub fn check_premultiplied(rgba: &[u8]) -> Result<(), ComposeError> {
    if rgba.is_empty() || !rgba.len().is_multiple_of(4) {
        return Err(ComposeError::Size);
    }
    if rgba
        .chunks_exact(4)
        .any(|p| p[..3].iter().any(|&c| c > p[3]))
    {
        return Err(ComposeError::Alpha);
    }
    Ok(())
}

/// Source-over, with one rounded product per channel including alpha.
/// Opacity and effects are already resolved within each plane.
pub fn over(dst: &mut [u8], src: &[u8]) -> Result<(), ComposeError> {
    if dst.len() != src.len() {
        return Err(ComposeError::Size);
    }
    check_premultiplied(src)?;
    for (d, s) in dst.chunks_exact_mut(4).zip(src.chunks_exact(4)) {
        let inverse = 255 - s[3];
        for c in 0..4 {
            d[c] = s[c] + multiply(d[c], inverse);
        }
    }
    Ok(())
}

/// Apply a frame's A8 coverage to the assembled frame exactly once.
pub fn mask(rgba: &mut [u8], coverage: &[u8]) -> Result<(), ComposeError> {
    if coverage.is_empty() || coverage.len().checked_mul(4) != Some(rgba.len()) {
        return Err(ComposeError::Size);
    }
    for (pixel, &alpha) in rgba.chunks_exact_mut(4).zip(coverage) {
        for channel in pixel {
            *channel = multiply(*channel, alpha);
        }
    }
    Ok(())
}

/// Evaluate one tile, in paint order, over transparent black. A source
/// supplies A8 for masks or premultiplied RGBA8 for colour planes.
pub fn compose_tile<E: From<ComposeError>>(
    size: [u32; 2],
    program: &[ComposeStep],
    hidden: &HashSet<String>,
    mut load: impl FnMut(u32) -> Result<Vec<u8>, E>,
) -> Result<Vec<u8>, E> {
    if !size.iter().all(|n| (1..=TILE_PX).contains(n)) {
        return Err(ComposeError::Size.into());
    }
    let mut output = vec![0; (size[0] * size[1] * 4) as usize];
    fn draw<E: From<ComposeError>>(
        dst: &mut [u8],
        step: &ComposeStep,
        hidden: &HashSet<String>,
        load: &mut impl FnMut(u32) -> Result<Vec<u8>, E>,
    ) -> Result<(), E> {
        let ComposeStep::Plane { plane, group } = step else {
            return Err(ComposeError::NestedFrame.into());
        };
        if !group.as_ref().is_some_and(|id| hidden.contains(id)) {
            over(dst, &load(*plane)?)?;
        }
        Ok(())
    }
    for step in program {
        match step {
            ComposeStep::Plane { .. } => draw(&mut output, step, hidden, &mut load)?,
            ComposeStep::Frame {
                mask: id, steps, ..
            } => {
                let mut frame = vec![0; output.len()];
                for layer in steps {
                    draw(&mut frame, layer, hidden, &mut load)?;
                }
                mask(&mut frame, &load(*id)?)?;
                over(&mut output, &frame)?;
            }
        }
    }
    Ok(output)
}

/// Fail a lossless bake if even one component exceeds the agreed error.
/// The reference must be the direct all-on sheet render, at the same size.
pub fn check_lossless(reference: &[u8], actual: &[u8]) -> Result<u8, ComposeError> {
    if reference.len() != actual.len() || !actual.len().is_multiple_of(4) {
        return Err(ComposeError::Size);
    }
    let max_difference = reference
        .iter()
        .zip(actual)
        .map(|(a, b)| a.abs_diff(*b))
        .max()
        .ok_or(ComposeError::Size)?;
    if max_difference > LOSSLESS_TOLERANCE {
        return Err(ComposeError::Fidelity { max_difference });
    }
    Ok(max_difference)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clip_once_after_drawing_the_bands() {
        let program = [
            ComposeStep::Plane {
                plane: 1,
                group: None,
            },
            ComposeStep::Frame {
                frame: "inset".into(),
                mask: 4,
                steps: vec![
                    ComposeStep::Plane {
                        plane: 2,
                        group: None,
                    },
                    ComposeStep::Plane {
                        plane: 3,
                        group: Some("water".into()),
                    },
                ],
            },
        ];
        let render = |hidden: HashSet<String>| {
            compose_tile([1, 1], &program, &hidden, |id| -> Result<_, ComposeError> {
                Ok(match id {
                    1 => vec![20, 40, 60, 255],
                    2 => vec![128, 0, 0, 128],
                    3 if hidden.is_empty() => vec![0, 128, 0, 128],
                    4 => vec![128],
                    _ => panic!("unexpected plane"),
                })
            })
            .unwrap()
        };
        assert_eq!(render(HashSet::new()), [44, 89, 37, 255]);
        assert_eq!(render(HashSet::from(["water".into()])), [79, 30, 45, 255]);
    }

    #[test]
    fn each_coverage_value_matches_float_rounded_to_nearest() {
        for a in 0..=255 {
            for b in 0..=255 {
                assert_eq!(
                    multiply(a, b),
                    (f64::from(a) * f64::from(b) / 255.).round() as u8
                );
            }
        }
    }

    #[test]
    fn every_component_counts_for_lossless_parity() {
        let reference = [32, 87, 39, 255];
        assert_eq!(check_lossless(&reference, &[30, 89, 37, 255]), Ok(2));
        for i in 0..4 {
            let mut actual = reference;
            actual[i] -= 3;
            assert_eq!(
                check_lossless(&reference, &actual),
                Err(ComposeError::Fidelity { max_difference: 3 })
            );
        }
        assert_eq!(check_lossless(&reference, &[]), Err(ComposeError::Size));
        assert_eq!(check_lossless(&[], &[]), Err(ComposeError::Size));
        assert_eq!(
            over(&mut [255; 4], &[255, 0, 0, 1]),
            Err(ComposeError::Alpha)
        );
        assert_eq!(mask(&mut [0; 4], &[]), Err(ComposeError::Size));
    }
}
