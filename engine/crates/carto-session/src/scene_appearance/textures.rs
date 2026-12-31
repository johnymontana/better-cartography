//! Render the same geographic lattice twice. Lighting is evaluated only by
//! terrain graph nodes, never by a second camera-relative material.
use super::{AppearanceCapture, ScenePalette, SceneSurface, SceneTextures, SessionError};
use carto_core::terrain::*;
use carto_data::terrain::{
    NativeElevationProvider,
    vector_masks::{PreparedVectorMasks, prepare_vector_masks},
};
use carto_terrain::{
    BudgetedTerrainTile, ElevationProvider, TerrainReadControl, TerrainReadError,
    color_sampling::linear_premultiplied_to_rgba8,
    executor::{Backend, CompiledTerrainPlan, TerrainExecution, TerrainExecutor},
    fill::{fill_bounded_idw_v1, fill_support_window},
    tint::linear_premultiplied,
};

/// Retain the exact sample centres and phase even when the crop is offset
/// inside a much larger grid. The executor can request neighbours outside
/// this window for metric kernels. It never needs a full-resolution mosaic.
struct Lattice<'a> {
    native: &'a mut NativeElevationProvider,
    grid: ProcessingGrid,
    stride: u32,
    phase: [u32; 2],
    fill: Option<BoundedIdwV1>,
}
impl Lattice<'_> {
    fn original(
        &mut self,
        w: GridWindow,
        control: &TerrainReadControl,
    ) -> Result<BudgetedTerrainTile, TerrainReadError> {
        let count = w
            .checked_cells()
            .filter(|n| *n <= 1_048_576)
            .ok_or_else(|| {
                TerrainReadError::InvalidConfiguration(
                    "Scene texture support is too large. Reduce the terrain kernel radius.".into(),
                )
            })?;
        let memory = control.reserve_bytes(count as u64 * 6)?;
        let samples = self.native.read_original_samples(
            GridWindow {
                x: i64::from(self.phase[0]) + w.x * i64::from(self.stride),
                y: i64::from(self.phase[1]) + w.y * i64::from(self.stride),
                ..w
            },
            self.stride,
            control,
        )?;
        let mut values = Vec::with_capacity(count);
        let mut valid = Vec::with_capacity(count);
        for z in samples {
            values.push(z.unwrap_or(f32::NAN));
            valid.push(z.is_some());
        }
        BudgetedTerrainTile::new(
            TerrainTile {
                window: w,
                values: TerrainValues::Elevation(values),
                valid,
                filled: vec![false; count],
            },
            memory,
        )
    }
}
impl ElevationProvider for Lattice<'_> {
    fn grid(&self) -> &ProcessingGrid {
        &self.grid
    }
    fn read(
        &mut self,
        w: GridWindow,
        control: &TerrainReadControl,
    ) -> Result<BudgetedTerrainTile, TerrainReadError> {
        if self.stride == 1 {
            return self.native.read(w, control);
        }
        let Some(policy) = self.fill else {
            return self.original(w, control);
        };
        let region = fill_support_window(&self.grid, w, &policy)?;
        let support = self.original(region, control)?;
        fill_bounded_idw_v1(&self.grid, w, &support, &policy, control)
    }
}

fn tint(palette: ScenePalette, elevation: TerrainInput) -> TerrainOperation {
    let colors: &[(f64, [u8; 3])] = match palette {
        ScenePalette::Linked => &[(0., [255; 3]), (1., [255; 3])],
        ScenePalette::Alpine => &[
            (0., [58, 103, 87]),
            (1850., [112, 148, 108]),
            (2350., [167, 184, 131]),
            (2980., [201, 181, 137]),
            (3480., [158, 141, 131]),
            (4080., [247, 247, 244]),
        ],
        ScenePalette::Parchment => &[
            (0., [181, 155, 112]),
            (1750., [227, 206, 165]),
            (3050., [220, 187, 140]),
            (4250., [255, 248, 226]),
        ],
    };
    TerrainOperation::TintV1 {
        elevation,
        stepped: false,
        reference_m: 0.,
        stops: colors
            .iter()
            .map(|&(elevation_m, [r, g, b])| TerrainTintStop {
                elevation_m,
                srgb: [
                    f64::from(r) / 255.,
                    f64::from(g) / 255.,
                    f64::from(b) / 255.,
                    1.,
                ],
            })
            .collect(),
    }
}

/// Transform private graph copies. Preserve elevation retouch, masked blends
/// and disabled branches. A shade-only map has white diffuse reflectance.
pub(crate) fn pass(pipeline: &mut TerrainPipeline, palette: ScenePalette, shaded: bool) {
    use TerrainOperation::*;
    let local = palette != ScenePalette::Linked;
    let mut id = TerrainNodeId(uuid::Uuid::from_u128(1));
    while pipeline.nodes.iter().any(|n| n.id == id) {
        id = TerrainNodeId(uuid::Uuid::from_u128(id.0.as_u128() + 1));
    }
    let mut add_tint = false;
    for node in pipeline.nodes.iter_mut().filter(|n| n.enabled) {
        match node.operation {
            TintV1 { elevation, .. } if local => node.operation = tint(palette, elevation),
            ModulateColorV1 { color, .. } if !shaded => {
                node.enabled = false;
                node.bypass = Some(color);
            }
            ShadeToColorV1 { .. } if !shaded => {
                node.operation = tint(palette, TerrainInput::OriginalElevation)
            }
            ShadeToColorV1 { shade } if local => {
                add_tint = true;
                node.operation = ModulateColorV1 {
                    color: TerrainInput::Node { id },
                    shade,
                    strength: 0.78,
                };
            }
            _ => (),
        }
    }
    if add_tint {
        pipeline.nodes.push(TerrainNode {
            id,
            enabled: true,
            bypass: None,
            operation: tint(palette, TerrainInput::OriginalElevation),
        });
    }
}

impl AppearanceCapture {
    pub(crate) fn apply(
        self,
        s: &mut SceneSurface,
        native: &mut NativeElevationProvider,
        control: &TerrainReadControl,
        separate_water: bool,
    ) -> Result<(), SessionError> {
        let stride = s.stride;
        let phase = [s.x % stride, s.y % stride];
        let mut grid = native.grid().clone();
        let offset = |p: u32| (f64::from(p) + 0.5 - 0.5 * f64::from(stride)) * s.resolution_m;
        grid.origin[0] += offset(phase[0]);
        grid.origin[1] -= offset(phase[1]);
        grid.resolution_m *= f64::from(stride);
        grid.width = (grid.width - u64::from(phase[0])).div_ceil(u64::from(stride));
        grid.height = (grid.height - u64::from(phase[1])).div_ceil(u64::from(stride));
        let window = GridWindow {
            x: i64::from(s.x / stride),
            y: i64::from(s.y / stride),
            width: s.width,
            height: s.height,
        };
        let fill = self
            .document
            .preprocessing
            .as_ref()
            .and_then(|p| p.void_fill);
        let mut provider = Lattice {
            native,
            grid: grid.clone(),
            phase,
            stride,
            fill,
        };
        control.check_cancelled()?;
        let db = self.db.map(|pending| pending.initialize()).transpose()?;
        control.check_cancelled()?;
        let mut masks = if let Some(db) = &db {
            prepare_vector_masks(db, self.requests, grid.clone(), control)?
        } else {
            PreparedVectorMasks::default()
        };
        let mut water_mask = vec![0; s.heights_m.len()];
        let water_fingerprint = self.water.map(|i| {
            masks.masks[i]
                .fingerprint()
                .iter()
                .map(|b| format!("{b:02x}"))
                .collect()
        });
        if let Some(i) = self.water {
            let mask = masks.masks[i].read_window(window, control)?;
            let TerrainValues::Mask(values) = &mask.values else {
                return Err(SessionError::Other(
                    "Expected geographic mask coverage".into(),
                ));
            };
            for (i, out) in water_mask.iter_mut().enumerate() {
                if s.heights_m[i].is_some() && mask.valid[i] {
                    *out = (values[i] * 255.).round() as u8;
                }
            }
        }
        let mut render = |shaded: bool| -> Result<TerrainExecution, SessionError> {
            let mut document = self.document.clone();
            let processing = document
                .processing
                .as_mut()
                .ok_or_else(|| SessionError::Other("Prepare the terrain grid first.".into()))?;
            processing.grid = grid.clone();
            pass(&mut document.pipeline, self.style.palette, shaded);
            let plan = CompiledTerrainPlan::compile(&document, TerrainQuality::Preview, |crs| {
                // Only CRSs from the source check and native provider above.
                if crs == &grid.crs {
                    Ok(TerrainCrsFacts {
                        projected: true,
                        metres_per_unit: Some(1.),
                    })
                } else if document
                    .sources
                    .iter()
                    .any(|source| source.horizontal_crs.as_ref() == Some(crs))
                {
                    Ok(TerrainCrsFacts {
                        projected: false,
                        metres_per_unit: None,
                    })
                } else {
                    Err("Unverified scene CRS".into())
                }
            })?;
            Ok(
                TerrainExecutor::new(Backend::Cpu, 0).execute_window_with_masks(
                    &plan,
                    &mut provider,
                    &mut masks,
                    window,
                    control,
                )?,
            )
        };
        let base = render(false)?;
        let relief = render(true)?;
        let (TerrainValues::Color(albedo), TerrainValues::Color(shaded)) =
            (&base.tile.values, &relief.tile.values)
        else {
            return Err(SessionError::Other(
                "Choose a terrain recipe with a color output.".into(),
            ));
        };
        let mut land_albedo_rgba = Vec::with_capacity(s.rgba.len());
        let mut albedo_rgba = Vec::with_capacity(s.rgba.len());
        let mut shaded_rgba = Vec::with_capacity(s.rgba.len());
        let lake = linear_premultiplied(super::LAKE_SRGB);
        for (i, &mask) in water_mask.iter().enumerate() {
            if i.is_multiple_of(s.width as usize) {
                control.check_cancelled()?;
            }
            // A swappable decal must leave no painted shoreline on the land.
            let water = if separate_water {
                0.
            } else {
                f64::from(mask) / 255.
            };
            let pixel = |color: [f32; 4]| {
                let mixed =
                    std::array::from_fn(|k| lake[k] * water + f64::from(color[k]) * (1. - water));
                linear_premultiplied_to_rgba8(mixed)
            };
            let diffuse = if base.tile.valid[i] && s.heights_m[i].is_some() {
                albedo[i]
            } else {
                [0.; 4]
            };
            // An unsupported gradient at a grid edge has no relief, not a
            // black rim. Never create geometry where the raw DEM has gaps.
            let lit = if relief.tile.valid[i] && s.heights_m[i].is_some() {
                shaded[i]
            } else {
                diffuse
            };
            land_albedo_rgba
                .extend_from_slice(&linear_premultiplied_to_rgba8(diffuse.map(f64::from))?);
            albedo_rgba.extend_from_slice(&pixel(diffuse)?);
            shaded_rgba.extend_from_slice(&pixel(lit)?);
        }
        s.rgba.clone_from(if self.style.shaded {
            &shaded_rgba
        } else {
            &albedo_rgba
        });
        s.textures = Some(SceneTextures {
            land_albedo_rgba,
            albedo_rgba,
            shaded_rgba,
            water_mask,
            water_fingerprint,
            color_space: "sRGB".into(),
            warnings: self.warnings.clone(),
            data: self.version,
        });
        Ok(())
    }
}
