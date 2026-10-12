//! Ground-unit generalization. These filters only produce derived elevation;
//! source samples and analytical branches are immutable. No zoom or DPI enters
//! their parameters. See ADR 0009 for the fixed discrete methods and masks.
use crate::TerrainReadError;
use carto_core::terrain::*;

type Result<T> = std::result::Result<T, TerrainReadError>;
fn invalid(message: &str) -> TerrainReadError {
    TerrainReadError::InvalidConfiguration(message.into())
}
/// Explicit admission bounds never reduce support or approximation quality.
pub const MAX_BILATERAL_RADIUS: u32 = 64;
pub const MAX_DIFFUSION_STEPS: u32 = 256;

#[derive(Debug, Clone, Copy)]
pub struct BilateralSupportV1 {
    pub radius: u32,
    pub sigma_cells: f64,
    pub range_sigma_m: f64,
}
impl BilateralSupportV1 {
    pub fn resolve(
        spatial_sigma_m: f64,
        range_sigma_m: f64,
        truncate_sigma: f64,
        resolution_m: f64,
    ) -> Result<Self> {
        if ![spatial_sigma_m, range_sigma_m, truncate_sigma, resolution_m]
            .iter()
            .all(|v| v.is_finite() && *v > 0.0)
            || truncate_sigma > 8.0
        {
            return Err(invalid(
                "bilateral requires positive finite sigmas/cell size and truncation in (0,8]",
            ));
        }
        let sigma_cells = spatial_sigma_m / resolution_m;
        let radius = (sigma_cells * truncate_sigma).ceil();
        if !sigma_cells.is_finite()
            || sigma_cells <= 0.0
            || !radius.is_finite()
            || !(1.0..=f64::from(MAX_BILATERAL_RADIUS)).contains(&radius)
        {
            return Err(invalid(
                "bilateral support is unrepresentable or exceeds 64 cells; use a supported grid/parameter pair",
            ));
        }
        Ok(Self {
            radius: radius as u32,
            sigma_cells,
            range_sigma_m,
        })
    }
}

/// Perona-Malik V1: four cardinal neighbours, conductivity 1/(1+(g/k)^2).
/// Physical diffusion time t=sigma_m²/2, with N=ceil(t/(0.2*cell²)) and
/// lambda=t/(N*cell²)<=0.2. Jacobi ping-pong passes, never in-place updates.
#[derive(Debug, Clone, Copy)]
pub struct DiffusionSupportV1 {
    pub steps: u32,
    pub lambda: f64,
    pub gradient_threshold: f64,
}
impl DiffusionSupportV1 {
    pub fn resolve(
        diffusion_sigma_m: f64,
        gradient_threshold: f64,
        resolution_m: f64,
    ) -> Result<Self> {
        if ![diffusion_sigma_m, gradient_threshold, resolution_m]
            .iter()
            .all(|v| v.is_finite() && *v > 0.0)
        {
            return Err(invalid(
                "Perona-Malik requires positive finite physical length, gradient threshold and cell size",
            ));
        }
        let ratio = diffusion_sigma_m / resolution_m;
        let time_cells = 0.5 * ratio * ratio;
        let steps = (time_cells / 0.2).ceil();
        if !time_cells.is_finite()
            || time_cells <= 0.0
            || !(1.0..=f64::from(MAX_DIFFUSION_STEPS)).contains(&steps)
        {
            return Err(invalid(
                "Perona-Malik support is unrepresentable or exceeds 256 iterations; use a supported grid/parameter pair",
            ));
        }
        let lambda = time_cells / steps;
        if !lambda.is_finite() || lambda <= 0.0 || lambda > 0.2 {
            return Err(invalid("Perona-Malik time step is not representable"));
        }
        Ok(Self {
            steps: steps as u32,
            lambda,
            gradient_threshold,
        })
    }
}

/// Only the stored cartographic denominator controls the blend. Logs are taken
/// separately to avoid overflowing a ratio of otherwise finite anchors.
pub fn scale_blend_weight(scale: f64, anchors: [f64; 2]) -> Result<f64> {
    if !scale.is_finite()
        || scale <= 0.0
        || !anchors.iter().all(|a| a.is_finite() && *a > 0.0)
        || anchors[0] >= anchors[1]
    {
        return Err(invalid(
            "scale blend needs a positive finite map scale and increasing positive anchors",
        ));
    }
    if scale <= anchors[0] {
        return Ok(0.0);
    }
    if scale >= anchors[1] {
        return Ok(1.0);
    }
    // ln_1p preserves distinguishable nearby anchors. Division may overflow for
    // extremely separated scales, in which case the separate-log form is safe.
    let logarithm = |a: f64, b: f64| {
        let delta = (a - b) / b;
        if delta.is_finite() {
            delta.ln_1p()
        } else {
            a.ln() - b.ln()
        }
    };
    let weight = logarithm(scale, anchors[0]) / logarithm(anchors[1], anchors[0]);
    if !weight.is_finite() {
        return Err(invalid("scale blend arithmetic is not representable"));
    }
    Ok(weight.clamp(0.0, 1.0))
}

/// Lower a durable scale operation to the existing weighted-shade execution
/// path. The original parameters/scale remain in plan identity and document.
pub fn resolved_scale_operation(
    operation: &TerrainOperation,
    scale: Option<f64>,
) -> Result<TerrainOperation> {
    let TerrainOperation::ScaleBlendShadeV1 {
        fine,
        coarse,
        scale_anchors,
    } = operation
    else {
        return Ok(operation.clone());
    };
    let weight = scale_blend_weight(
        scale.ok_or_else(|| {
            invalid("scale-dependent graph requires an explicit map-scale denominator")
        })?,
        *scale_anchors,
    )?;
    Ok(TerrainOperation::CombineShadeV1 {
        inputs: vec![
            WeightedShade {
                input: *fine,
                weight: 1.0 - weight,
            },
            WeightedShade {
                input: *coarse,
                weight,
            },
        ],
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn physical_support_and_stability_are_checked() {
        let b = BilateralSupportV1::resolve(15.0, 20.0, 3.0, 10.0).unwrap();
        assert_eq!(b.radius, 5);
        let d = DiffusionSupportV1::resolve(10.0, 1.0, 10.0).unwrap();
        assert_eq!(d.steps, 3);
        assert!((d.lambda - 1.0 / 6.0).abs() < 1e-15);
        for length in [0.0, -1.0, f64::NAN, f64::INFINITY, f64::MAX] {
            assert!(BilateralSupportV1::resolve(length, 1.0, 3.0, 1.0).is_err());
            assert!(DiffusionSupportV1::resolve(length, 1.0, 1.0).is_err());
        }
    }
    #[test]
    fn scale_is_clamped_logarithmic_and_stable_at_extreme_anchors() {
        assert_eq!(scale_blend_weight(100.0, [25000.0, 500000.0]).unwrap(), 0.0);
        assert_eq!(scale_blend_weight(1e9, [25000.0, 500000.0]).unwrap(), 1.0);
        assert!(
            (scale_blend_weight((25000.0_f64 * 500000.0).sqrt(), [25000.0, 500000.0]).unwrap()
                - 0.5)
                .abs()
                < 1e-15
        );
        assert!((scale_blend_weight(1.0, [1e-300, 1e300]).unwrap() - 0.5).abs() < 1e-15);
        assert!(scale_blend_weight(0.0, [1.0, 2.0]).is_err());
        assert!(scale_blend_weight(1.0, [2.0, 1.0]).is_err());
    }
}
