//! Thin typed CPU adapter; math and support live in the public pure kernels.
use super::{Result, cpu, invalid};
use crate::{BudgetedTerrainTile, TerrainReadControl, illumination::*};
use carto_core::terrain::*;
/// Resolve only the stored quality schedule, never a viewport/DPI heuristic.
/// This is deliberately independent of an executor-options record; after the
/// generalization integration its caller supplies the resolved Step.operation.
pub(crate) fn resolved_operation(
    operation: &TerrainOperation,
    quality: TerrainQuality,
) -> std::borrow::Cow<'_, TerrainOperation> {
    if let TerrainOperation::HorizonSkyViewV1 {
        elevation,
        radius_m,
        preview,
        final_sampling,
    } = operation
    {
        let sampling = match quality {
            TerrainQuality::Preview => *preview,
            TerrainQuality::Final => *final_sampling,
        };
        std::borrow::Cow::Owned(TerrainOperation::HorizonSkyViewV1 {
            elevation: *elevation,
            radius_m: *radius_m,
            preview: sampling,
            final_sampling: sampling,
        })
    } else {
        std::borrow::Cow::Borrowed(operation)
    }
}
pub(crate) fn owns(op: &TerrainOperation) -> bool {
    matches!(
        op,
        TerrainOperation::LocalCurvatureLightV1 { .. } | TerrainOperation::HorizonSkyViewV1 { .. }
    )
}
pub(crate) fn local_parameters(op: &TerrainOperation) -> Result<LocalLightParametersV1> {
    match op {
        TerrainOperation::LocalCurvatureLightV1 {
            radius_m,
            curvature_scale_per_m,
            azimuth_deg,
            altitude_deg,
            z_factor,
            max_turn_deg,
            strength,
            ..
        } => Ok(LocalLightParametersV1 {
            radius_m: *radius_m,
            curvature_scale_per_m: *curvature_scale_per_m,
            azimuth_deg: *azimuth_deg,
            altitude_deg: *altitude_deg,
            z_factor: *z_factor,
            max_turn_deg: *max_turn_deg,
            strength: *strength,
        }),
        _ => Err(invalid("expected local curvature light parameters")),
    }
}
enum Kernel {
    Local(LocalLightKernelV1),
    Horizon(HorizonSkyViewKernelV1),
}
pub(crate) fn execute(
    op: &TerrainOperation,
    inputs: &[&TerrainTile],
    window: GridWindow,
    grid: &ProcessingGrid,
    quality: TerrainQuality,
    control: &TerrainReadControl,
) -> Result<BudgetedTerrainTile> {
    if inputs.len() != 1 {
        return Err(invalid(
            "local illumination requires exactly one elevation input",
        ));
    }
    let input = inputs[0];
    let TerrainValues::Elevation(values) = &input.values else {
        return Err(invalid("local illumination requires physical elevation"));
    };
    let kernel =
        match op {
            TerrainOperation::LocalCurvatureLightV1 { .. } => Kernel::Local(
                LocalLightKernelV1::new(local_parameters(op)?, grid.resolution_m, control)?,
            ),
            TerrainOperation::HorizonSkyViewV1 {
                radius_m,
                preview,
                final_sampling,
                ..
            } => Kernel::Horizon(HorizonSkyViewKernelV1::new(
                HorizonSupportV1::for_quality(
                    *radius_m,
                    *preview,
                    *final_sampling,
                    quality,
                    grid.resolution_m,
                )?,
                control,
            )?),
            _ => return Err(invalid("unsupported local illumination operation")),
        };
    let count = window
        .checked_cells()
        .ok_or_else(|| invalid("invalid illumination output window"))?;
    let contributors = match &kernel {
        Kernel::Local(k) => k.support().contributors_per_output(),
        Kernel::Horizon(k) => k.support().contributors_per_output(),
    };
    contributors
        .checked_mul(count as u64)
        .ok_or_else(|| invalid("illumination work count overflow"))?;
    let (mut tile, memory) = cpu::allocate(window, false, control)?;
    let TerrainValues::ScalarShade(out) = &mut tile.values else {
        unreachable!()
    };
    let mut read = |x: i64, y: i64| -> Result<Option<ElevationSample>> {
        if x < 0 || y < 0 || x as u64 >= grid.width || y as u64 >= grid.height {
            return Ok(None);
        }
        let index = cpu::offset(input.window, x, y)?;
        Ok(input.valid[index].then_some(ElevationSample {
            metres: values[index],
            filled: input.filled[index],
        }))
    };
    for row in 0..window.height {
        control.check_cancelled()?;
        for col in 0..window.width {
            let x = window.x + i64::from(col);
            let y = window.y + i64::from(row);
            let sample = match &kernel {
                Kernel::Local(k) => k.evaluate(x, y, control, &mut read)?,
                Kernel::Horizon(k) => k.evaluate(x, y, control, &mut read)?,
            };
            if let Some(value) = sample {
                let i = (row as usize) * (window.width as usize) + col as usize;
                out[i] = value.value;
                tile.valid[i] = true;
                tile.filled[i] = value.filled;
            }
        }
    }
    BudgetedTerrainTile::new(tile, memory)
}
