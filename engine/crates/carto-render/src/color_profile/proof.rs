//! Display-only CMYK proof, sampled in encoded sRGB after page composition.
//! The display list and all export paths retain the original paint values.

use carto_core::color_profile::RenderingIntent;
use lcms2::{
    ColorSpaceSignature, Flags, Intent, PixelFormat, Profile, ProfileClassSignature, Transform,
};

const EDGE: usize = 33;

/// Core Image's CIColorCube layout, red varying fastest, then green, then
/// blue. Native-endian RGBA float32, alpha one. The caller owns the cube
/// for the lifetime of this presentation choice, across zooms and edits.
pub fn cube(
    bytes: &[u8],
    intent: RenderingIntent,
    paper: bool,
    black: bool,
) -> Result<Vec<u8>, String> {
    if bytes.is_empty() || bytes.len() > 16 * 1024 * 1024 {
        return Err("Choose a non-empty CMYK print profile up to 16 MiB.".into());
    }
    let press =
        Profile::new_icc(bytes).map_err(|_| "Choose a readable ICC profile.".to_string())?;
    if press.color_space() != ColorSpaceSignature::CmykData
        || press.device_class() != ProfileClassSignature::OutputClass
    {
        return Err("Choose a CMYK printer profile for Proof Colors.".into());
    }
    let srgb = Profile::new_srgb();
    // Separate passes keep the chosen rendering intent for the press
    // conversion independent of paper and black simulation on the return.
    let ink: Transform<[f32; 3], [f32; 4]> = Transform::new(
        &srgb,
        PixelFormat::RGB_FLT,
        &press,
        PixelFormat::CMYK_FLT,
        super::intent(intent),
    )
    .map_err(|_| "The profile cannot separate RGB into CMYK.".to_string())?;
    // Absolute colorimetry includes both the paper white and ink black.
    // With relative white, compensation instead maps ink black to screen black.
    let display: Transform<[f32; 4], [f32; 3]> = Transform::new_flags(
        &press,
        PixelFormat::CMYK_FLT,
        &srgb,
        PixelFormat::RGB_FLT,
        if paper {
            Intent::AbsoluteColorimetric
        } else {
            Intent::RelativeColorimetric
        },
        if black || paper {
            Flags::default()
        } else {
            Flags::BLACKPOINT_COMPENSATION
        },
    )
    .map_err(|_| "The profile cannot simulate CMYK on screen.".to_string())?;
    let mut rgb = Vec::with_capacity(EDGE.pow(3));
    for b in 0..EDGE {
        for g in 0..EDGE {
            for r in 0..EDGE {
                rgb.push([r, g, b].map(|v| v as f32 / (EDGE - 1) as f32));
            }
        }
    }
    let mut cmyk = vec![[0.0; 4]; rgb.len()];
    ink.transform_pixels(&rgb, &mut cmyk);
    display.transform_pixels(&cmyk, &mut rgb);
    let mut data = Vec::with_capacity(16 * rgb.len());
    for [r, g, b] in rgb {
        for v in [r, g, b, 1.0] {
            if !v.is_finite() {
                return Err("Non-finite proof color. Choose another CMYK profile.".into());
            }
            data.extend_from_slice(&v.clamp(0.0, 1.0).to_ne_bytes());
        }
    }
    Ok(data)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn proof_needs_a_readable_print_profile() {
        for invalid in [vec![], vec![1; 128], Profile::new_srgb().icc().unwrap()] {
            assert!(cube(&invalid, RenderingIntent::default(), false, false).is_err());
        }
    }

    #[test]
    fn the_proof_cube_is_red_first_and_simulates_ink_black() {
        let Some(bytes) = super::super::tests::generic_cmyk() else {
            return;
        };
        let ink = cube(&bytes, RenderingIntent::default(), false, true).unwrap();
        assert_eq!(ink.len(), 16 * EDGE.pow(3));
        let pixel = |n: usize| {
            let i = n * 16;
            std::array::from_fn::<_, 4, _>(|j| {
                let start = i + 4 * j;
                f32::from_ne_bytes(ink[start..start + 4].try_into().unwrap())
            })
        };
        let [r, g, b, a] = pixel(EDGE - 1);
        assert!(r > g && r > b && a == 1.0);
        let [r, g, b, _] = pixel(EDGE * EDGE * (EDGE - 1));
        assert!(b > g && b > r);
        // Compare the display cube against the independent one-call proofing
        // pipeline. No monitor or Metal device is involved in this check.
        let rgb = Profile::new_srgb();
        let profile = Profile::new_icc(&bytes).unwrap();
        let direct: Transform<[f32; 3], [f32; 3]> = Transform::new_proofing(
            &rgb,
            PixelFormat::RGB_FLT,
            &rgb,
            PixelFormat::RGB_FLT,
            &profile,
            Intent::RelativeColorimetric,
            Intent::RelativeColorimetric,
            Flags::SOFT_PROOFING,
        )
        .unwrap();
        for [r, g, b] in [
            [4, 10, 18],
            [25, 16, 8],
            [16, 16, 16],
            [0, 0, 0],
            [32, 32, 32],
        ] {
            let sample = [r, g, b].map(|v| v as f32 / 32.0);
            let mut result = [[0.0; 3]];
            direct.transform_pixels(&[sample], &mut result);
            let actual = pixel(r + g * EDGE + b * EDGE * EDGE);
            for (reference, value) in result[0].into_iter().zip(actual) {
                assert!(
                    (reference.clamp(0.0, 1.0) - value).abs() < 0.01,
                    "{sample:?}: {actual:?} vs {result:?}"
                );
            }
        }
        let compensated = cube(&bytes, RenderingIntent::default(), false, false).unwrap();
        assert!(ink != compensated);
        let paper = cube(&bytes, RenderingIntent::default(), true, false).unwrap();
        assert!(paper == cube(&bytes, RenderingIntent::default(), true, true).unwrap());
    }
}
