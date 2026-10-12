//! Independent #31 oracles. Planes are generated from physical east/north
//! slopes, not by the production finite-difference helper. Expected lighting
//! is a geometric unit-normal dot product, and literal Mark values distinguish
//! aspect weights from legacy equal-four averaging.
//!
//! Primary references:
//! https://pubs.usgs.gov/of/1992/of92-422/of92-422.pdf
//! https://github.com/OSGeo/gdal/blob/v3.13.1/apps/gdaldem_lib.cpp#L1164
//! https://gdal.org/en/stable/programs/gdaldem.html
//! GDAL byte encoding/approximation is not the 1e-4 floating-point oracle.
use carto_core::{Crs, terrain::*};
use carto_terrain::{
    BudgetedTerrainTile, ElevationProvider, HillshadeParams, TerrainReadControl, TerrainReadError,
    executor::{ActualBackend, Backend, CompiledTerrainPlan, TerrainExecutor},
    shading::horn_derivatives_v1,
};

const SHADE_TOLERANCE: f64 = 1e-4;
// Degrees, for these ordinary-gradient admitted fixtures. Circular bearing
// distance, not subtraction across 360/0. Near-flat admission has its own test.
const DEGREE_TOLERANCE: f64 = 1e-4;
const BUDGET: u64 = 32 * 1024 * 1024;

#[test]
fn pinned_gdal_reference_matches_ridge_hole_and_flat_diagnostics() {
    use sha2::{Digest, Sha256};
    let reference: serde_json::Value = serde_json::from_str(include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../../testdata/terrain/shading-reference/reference.json"
    )))
    .unwrap();
    assert_eq!(reference["version"], 1);
    assert!(
        reference["gdal_version"]
            .as_str()
            .unwrap()
            .starts_with("GDAL 3.13.1 ")
    );
    let width = reference["width"].as_u64().unwrap() as u32;
    let height = reference["height"].as_u64().unwrap() as u32;
    let resolution = reference["resolution_m"].as_f64().unwrap();
    let nodata = reference["nodata"].as_f64().unwrap() as f32;
    let mut surface = Surface::from_fn(width, height, resolution, |_, _| 0.0);
    surface.values = reference["input_values"]
        .as_array()
        .unwrap()
        .iter()
        .map(|value| value.as_f64().unwrap() as f32)
        .collect();
    surface.valid = surface
        .values
        .iter()
        .map(|&value| value != nodata)
        .collect();
    let bytes: Vec<u8> = surface
        .values
        .iter()
        .flat_map(|v| v.to_le_bytes())
        .collect();
    assert_eq!(
        format!("{:x}", Sha256::digest(&bytes)),
        reference["input_f32_sha256"].as_str().unwrap()
    );
    let window = surface.whole();
    for (name, pipeline) in algorithm_cases()
        .into_iter()
        .filter(|(name, _)| ["classic", "slope", "aspect"].contains(name))
    {
        let actual = cpu(&pipeline, &mut surface, window);
        let expected = reference["outputs"][name]["values"].as_array().unwrap();
        assert_eq!(expected.len(), actual.valid.len());
        let shade = matches!(name, "classic" | "mark");
        let mut valid = 0;
        let mut missing = 0;
        let mut max_error = 0.0_f64;
        for (index, value) in expected.iter().enumerate() {
            let value = value.as_f64().unwrap();
            let present = if shade {
                value != 0.0
            } else {
                value != -9999.0
            };
            assert_eq!(actual.valid[index], present, "{name} mask at {index}");
            assert!(!actual.filled[index]);
            if !present {
                missing += 1;
                continue;
            }
            valid += 1;
            let expected = if shade { (value - 1.0) / 254.0 } else { value };
            let value = f64::from(scalar(&actual)[index]);
            let error = if name == "aspect" {
                circular_error(value, expected)
            } else {
                (value - expected).abs()
            };
            // This native byte diagnostic is deliberately separate from the
            // stricter floating CPU/Metal shade gate; no GPU tolerance changes.
            let tolerance = if shade {
                1.0 / 254.0 + 1e-7
            } else {
                DEGREE_TOLERANCE
            };
            assert!(
                error <= tolerance,
                "{name} at {index}: {value} vs {expected}"
            );
            max_error = max_error.max(error);
        }
        assert!(valid > 100 && missing > 50);
        eprintln!(
            "GDAL 3.13.1 diagnostic {name}: valid={valid} missing={missing} max_error={max_error:.9}"
        );
    }

    // GDAL 3.13.1 multidirectional uses a different angular weight convention.
    // Derive its oracle from the raw fixture and a geometric normal/light dot
    // product, without calling the production Horn or Mark implementation.
    let mark = cpu(
        &single(multi(MultidirectionalAlgorithm::MarkV1)),
        &mut surface,
        window,
    );
    let native = reference["outputs"]["mark"]["values"].as_array().unwrap();
    let mut count = 0;
    let mut max_error = 0.0_f64;
    for (index, value) in native.iter().enumerate() {
        let encoded = value.as_f64().unwrap();
        assert_eq!(
            mark.valid[index],
            encoded != 0.0,
            "multidirectional mask at {index}"
        );
        if encoded == 0.0 {
            continue;
        }
        let width = width as usize;
        let z: [f64; 9] = std::array::from_fn(|i| {
            f64::from(surface.values[index + (i / 3) * width + i % 3 - width - 1])
        });
        let east = ((z[2] - z[0]) + 2.0 * (z[5] - z[3]) + z[8] - z[6]) / (8.0 * resolution);
        let north = ((z[0] - z[6]) + 2.0 * (z[1] - z[7]) + z[2] - z[8]) / (8.0 * resolution);
        let expected = if east == 0.0 && north == 0.0 {
            45.0_f64.to_radians().sin()
        } else {
            let aspect = (-east).atan2(-north).to_degrees();
            [225.0, 270.0, 315.0, 360.0]
                .into_iter()
                .map(|azimuth_deg| {
                    let weight = (aspect - azimuth_deg).to_radians().cos().powi(2);
                    weight
                        * normal_light(
                            east,
                            north,
                            HillshadeParams {
                                azimuth_deg,
                                altitude_deg: 45.0,
                                z_factor: 1.0,
                            },
                        )
                })
                .sum::<f64>()
                / 2.0
        };
        let decoded = (encoded - 1.0) / 254.0;
        let error = (expected - decoded).abs();
        assert!(
            error <= 1.0 / 254.0 + 1e-7,
            "GDAL multidirectional at {index}: {expected} vs {decoded}"
        );
        max_error = max_error.max(error);
        count += 1;
    }
    assert!(count > 100);
    // A deliberate disagreement sentinel protects the declared paper-derived
    // sin² compass-aspect contract from accidental substitution with GDAL's
    // cos² result. Neither algorithm's comparison tolerance is relaxed.
    near(f64::from(scalar(&mark)[18]), 0.7072267532348633, 1e-7);
    assert_eq!(native[18].as_f64().unwrap(), 237.0);
    assert!((f64::from(scalar(&mark)[18]) - (237.0 - 1.0) / 254.0).abs() > 0.2);
    eprintln!(
        "GDAL 3.13.1 cos² diagnostic: valid={count} max_error={max_error:.9}; MarkV1 intentionally differs"
    );
}

#[derive(Clone)]
struct Surface {
    grid: ProcessingGrid,
    values: Vec<f32>,
    valid: Vec<bool>,
    filled: Vec<bool>,
    reads: usize,
}
impl Surface {
    fn from_fn(width: u32, height: u32, resolution: f64, f: impl Fn(f64, f64) -> f64) -> Self {
        let mut values = Vec::new();
        for row in 0..height {
            for col in 0..width {
                let east = (col as f64 - (width / 2) as f64) * resolution;
                let north = ((height / 2) as f64 - row as f64) * resolution;
                values.push(f(east, north) as f32);
            }
        }
        let count = values.len();
        Self {
            grid: ProcessingGrid {
                crs: Crs::Epsg { code: 2056 },
                origin: [2_600_000.0, 1_200_000.0],
                resolution_m: resolution,
                width: width.into(),
                height: height.into(),
            },
            values,
            valid: vec![true; count],
            filled: vec![false; count],
            reads: 0,
        }
    }
    fn plane(east: f64, north: f64) -> Self {
        Self::from_fn(17, 13, 8.0, |x, y| east * x + north * y)
    }
    fn whole(&self) -> GridWindow {
        GridWindow {
            x: 0,
            y: 0,
            width: self.grid.width as u32,
            height: self.grid.height as u32,
        }
    }
    fn center(&self) -> GridWindow {
        GridWindow {
            x: (self.grid.width / 2) as i64,
            y: (self.grid.height / 2) as i64,
            width: 1,
            height: 1,
        }
    }
    fn index(&self, x: u32, y: u32) -> usize {
        y as usize * self.grid.width as usize + x as usize
    }
}
impl ElevationProvider for Surface {
    fn grid(&self) -> &ProcessingGrid {
        &self.grid
    }
    fn read(
        &mut self,
        window: GridWindow,
        control: &TerrainReadControl,
    ) -> Result<BudgetedTerrainTile, TerrainReadError> {
        control.check_cancelled()?;
        self.reads += 1;
        let count = window.checked_cells().unwrap();
        let reservation = control.reserve_bytes(count as u64 * 6)?;
        let mut values = vec![f32::NAN; count];
        let mut valid = vec![false; count];
        let mut filled = vec![false; count];
        for y in 0..window.height {
            for x in 0..window.width {
                let (gx, gy) = (window.x + i64::from(x), window.y + i64::from(y));
                if gx < 0 || gy < 0 || gx as u64 >= self.grid.width || gy as u64 >= self.grid.height
                {
                    continue;
                }
                let dst = (y * window.width + x) as usize;
                let src = self.index(gx as u32, gy as u32);
                values[dst] = self.values[src];
                valid[dst] = self.valid[src];
                filled[dst] = self.filled[src];
            }
        }
        BudgetedTerrainTile::new(
            TerrainTile {
                window,
                values: TerrainValues::Elevation(values),
                valid,
                filled,
            },
            reservation,
        )
    }
}
fn node(operation: TerrainOperation) -> TerrainNode {
    TerrainNode {
        id: TerrainNodeId::new(),
        enabled: true,
        bypass: None,
        operation,
    }
}
fn single(operation: TerrainOperation) -> TerrainPipeline {
    let n = node(operation);
    TerrainPipeline {
        version: PIPELINE_VERSION,
        output: TerrainInput::Node { id: n.id },
        nodes: vec![n],
    }
}
fn classic(algorithm: ClassicAlgorithm, altitude: f64) -> TerrainOperation {
    TerrainOperation::Classic {
        elevation: TerrainInput::OriginalElevation,
        algorithm,
        azimuth_deg: 315.0,
        altitude_deg: altitude,
        z_factor: 1.0,
    }
}
fn multi(algorithm: MultidirectionalAlgorithm) -> TerrainOperation {
    TerrainOperation::Multidirectional {
        elevation: TerrainInput::OriginalElevation,
        algorithm,
        altitude_deg: 45.0,
        z_factor: 1.0,
    }
}
fn combined(first: TerrainOperation, second: TerrainOperation, weights: &[f64]) -> TerrainPipeline {
    let a = node(first);
    let b = node(second);
    let output = node(TerrainOperation::CombineShadeV1 {
        inputs: weights
            .iter()
            .enumerate()
            .map(|(index, &weight)| WeightedShade {
                input: TerrainInput::Node {
                    id: if index % 2 == 0 { a.id } else { b.id },
                },
                weight,
            })
            .collect(),
    });
    TerrainPipeline {
        version: PIPELINE_VERSION,
        output: TerrainInput::Node { id: output.id },
        nodes: vec![a, b, output],
    }
}
fn plan(pipeline: &TerrainPipeline, surface: &Surface) -> CompiledTerrainPlan {
    CompiledTerrainPlan::procedural(
        pipeline,
        &surface.grid,
        TerrainQuality::Final,
        "independent-shading-oracle-v1",
    )
    .unwrap()
}
fn scalar(tile: &TerrainTile) -> &[f32] {
    match &tile.values {
        TerrainValues::ScalarShade(v)
        | TerrainValues::SlopeDegrees(v)
        | TerrainValues::AspectDegrees(v) => v,
        other => panic!("unexpected analytical output {other:?}"),
    }
}
fn cpu(pipeline: &TerrainPipeline, surface: &mut Surface, window: GridWindow) -> TerrainTile {
    let p = plan(pipeline, surface);
    let c = TerrainReadControl::new(BUDGET).unwrap();
    let mut executor = TerrainExecutor::new(Backend::Cpu, 0);
    let result = executor.execute_window(&p, surface, window, &c).unwrap();
    let tile = TerrainTile::clone(&result.tile);
    drop(result);
    drop(executor);
    assert_eq!(c.used_bytes(), 0, "output/native scratch lease leaked");
    tile
}
fn near(actual: f64, expected: f64, tolerance: f64) {
    assert!(
        actual.is_finite() && (actual - expected).abs() <= tolerance,
        "actual={actual:.15} expected={expected:.15} tolerance={tolerance}"
    );
}
fn circular_error(actual: f64, expected: f64) -> f64 {
    let difference = (actual - expected).rem_euclid(360.0);
    difference.min(360.0 - difference)
}
// Independent geometry: plane z=p*x+q*y has upward normal [-p,-q,1].
fn normal_light(east: f64, north: f64, light: HillshadeParams) -> f64 {
    let normal = [-east * light.z_factor, -north * light.z_factor, 1.0];
    let length = normal[0].hypot(normal[1]).hypot(normal[2]);
    let (azimuth, altitude) = (
        light.azimuth_deg.to_radians(),
        light.altitude_deg.to_radians(),
    );
    let sun = [
        altitude.cos() * azimuth.sin(),
        altitude.cos() * azimuth.cos(),
        altitude.sin(),
    ];
    normal
        .into_iter()
        .zip(sun)
        .map(|(n, l)| n / length * l)
        .sum::<f64>()
        .clamp(0.0, 1.0)
}
fn plane_stencil(east: f64, north: f64, resolution: f64, offset: f64) -> [f32; 9] {
    std::array::from_fn(|i| {
        let x = (i % 3) as f64 - 1.0;
        let y = 1.0 - (i / 3) as f64;
        (offset + resolution * (east * x + north * y)) as f32
    })
}

#[test]
fn physical_horn_planes_use_grid_north_degrees_without_light_or_exaggeration() {
    for (east, north, aspect) in [
        (0.0, -1.0, 0.0),
        (-1.0, -1.0, 45.0),
        (-1.0, 0.0, 90.0),
        (-1.0, 1.0, 135.0),
        (0.0, 1.0, 180.0),
        (1.0, 1.0, 225.0),
        (1.0, 0.0, 270.0),
        (1.0, -1.0, 315.0),
    ] {
        for resolution in [0.5, 8.0, 30.0] {
            let derivatives =
                horn_derivatives_v1(plane_stencil(east, north, resolution, -128.0), resolution)
                    .unwrap();
            near(derivatives.east, east, 1e-12);
            near(derivatives.north, north, 1e-12);
            near(
                derivatives.slope_degrees(),
                east.hypot(north).atan().to_degrees(),
                1e-10,
            );
            near(
                circular_error(derivatives.aspect_degrees().unwrap(), aspect),
                0.0,
                1e-10,
            );
            // Lighting must not mutate or exaggerate the physical field.
            let _ = derivatives
                .classic(HillshadeParams {
                    z_factor: 8.0,
                    ..HillshadeParams::default()
                })
                .unwrap();
            near(
                derivatives.slope_degrees(),
                east.hypot(north).atan().to_degrees(),
                1e-10,
            );
        }
    }
}

#[test]
fn classic_is_an_independent_unit_normal_dot_product_including_valid_black() {
    for (east, north) in [(0.0, 0.0), (0.5, -0.5), (-0.5, 0.5), (4.0, 2.0)] {
        let derivatives = horn_derivatives_v1(plane_stencil(east, north, 8.0, 0.0), 8.0).unwrap();
        for azimuth_deg in [0.0, 45.0, 180.0, 315.0, -45.0, 675.0] {
            for altitude_deg in [10.0, 45.0, 90.0] {
                for z_factor in [0.25, 1.0, 4.0] {
                    let light = HillshadeParams {
                        azimuth_deg,
                        altitude_deg,
                        z_factor,
                    };
                    near(
                        derivatives.classic(light).unwrap(),
                        normal_light(east, north, light),
                        1e-12,
                    );
                }
            }
        }
    }
    let mut dark = Surface::plane(4.0, -4.0);
    let operation = TerrainOperation::Classic {
        elevation: TerrainInput::OriginalElevation,
        algorithm: ClassicAlgorithm::HornLambertV1,
        azimuth_deg: 135.0,
        altitude_deg: 10.0,
        z_factor: 1.0,
    };
    let center = dark.center();
    let result = cpu(&single(operation), &mut dark, center);
    assert!(result.valid[0]);
    assert_eq!(
        scalar(&result)[0],
        0.0,
        "valid black must not become nodata"
    );
}

#[test]
fn mark_has_oblique_weights_and_does_not_replace_legacy_equal_four() {
    let d = horn_derivatives_v1(plane_stencil(0.5, -0.5, 8.0, 0.0), 8.0).unwrap();
    near(d.slope_degrees(), 35.264_389_682_754_654, 1e-10);
    near(d.aspect_degrees().unwrap(), 315.0, 1e-10);
    near(
        d.classic(HillshadeParams::default()).unwrap(),
        0.985_598_559_653_488_9,
        1e-12,
    );
    near(d.mark(45.0, 1.0).unwrap(), 0.721_687_836_487_032_2, 1e-12);
    let mut surface = Surface::plane(0.5, -0.5);
    let center = surface.center();
    let mark = cpu(
        &single(multi(MultidirectionalAlgorithm::MarkV1)),
        &mut surface,
        center,
    );
    let legacy = cpu(
        &single(multi(MultidirectionalAlgorithm::LegacyEqualFourV0)),
        &mut surface,
        center,
    );
    near(scalar(&mark)[0].into(), 0.721_687_836_487_032_2, 1e-7);
    near(scalar(&legacy)[0].into(), 0.823_749_909_102_998, 1e-7);
    assert!((scalar(&mark)[0] - scalar(&legacy)[0]).abs() > 0.1);
}

#[test]
fn mark_rotated_planes_match_the_four_direction_reference_with_per_light_clipping() {
    for bearing in [0.0_f64, 23.0, 90.0, 147.0, 225.0, 315.0, 359.0] {
        let east = -2.0 * bearing.to_radians().sin();
        let north = -2.0 * bearing.to_radians().cos();
        let d = horn_derivatives_v1(plane_stencil(east, north, 8.0, 0.0), 8.0).unwrap();
        // Use the independently generated plane's direction; f32 input rounding
        // is allowed, but the production helper does not generate this oracle.
        for altitude in [15.0_f64, 30.0, 45.0, 90.0] {
            let mut weighted = 0.0;
            let mut weight_sum = 0.0;
            for direction in [225.0_f64, 270.0, 315.0, 0.0] {
                let weight = (bearing - direction).to_radians().sin().powi(2);
                weighted += weight
                    * normal_light(
                        east,
                        north,
                        HillshadeParams {
                            azimuth_deg: direction,
                            altitude_deg: altitude,
                            z_factor: 1.0,
                        },
                    );
                weight_sum += weight;
            }
            near(weight_sum, 2.0, 1e-14);
            near(d.mark(altitude, 1.0).unwrap(), weighted / weight_sum, 1e-7);
        }
    }
}

#[test]
fn flat_aspect_is_undefined_but_slope_and_shade_remain_valid_for_zero_and_negative_heights() {
    for height in [-120.0, 0.0, 100.0] {
        let d = horn_derivatives_v1([height as f32; 9], 30.0).unwrap();
        assert_eq!(d.slope_degrees(), 0.0);
        assert_eq!(d.aspect_degrees(), None);
        near(
            d.mark(45.0, 1.0).unwrap(),
            std::f64::consts::FRAC_1_SQRT_2,
            1e-12,
        );
        let mut surface = Surface::from_fn(9, 7, 30.0, |_, _| height);
        let center = surface.center();
        let slope = cpu(
            &single(TerrainOperation::SlopeDegreesV1 {
                elevation: TerrainInput::OriginalElevation,
            }),
            &mut surface,
            center,
        );
        let aspect = cpu(
            &single(TerrainOperation::AspectDegreesV1 {
                elevation: TerrainInput::OriginalElevation,
            }),
            &mut surface,
            center,
        );
        assert!(slope.valid[0]);
        assert_eq!(scalar(&slope)[0], 0.0);
        assert!(!aspect.valid[0]);
        assert!(!aspect.filled[0]);
    }
}

#[test]
fn every_missing_stencil_position_invalidates_v1_but_not_legacy_neighbor_substitution() {
    for missing in 0..9 {
        let mut surface = Surface::plane(0.5, -0.5);
        let center = surface.center();
        let index = surface.index(
            (center.x - 1 + (missing % 3) as i64) as u32,
            (center.y - 1 + (missing / 3) as i64) as u32,
        );
        surface.valid[index] = false;
        // Invalid payload is intentionally finite: validity must not be inferred.
        surface.values[index] = 100_000.0;
        for operation in [
            classic(ClassicAlgorithm::HornLambertV1, 45.0),
            multi(MultidirectionalAlgorithm::MarkV1),
            TerrainOperation::SlopeDegreesV1 {
                elevation: TerrainInput::OriginalElevation,
            },
            TerrainOperation::AspectDegreesV1 {
                elevation: TerrainInput::OriginalElevation,
            },
        ] {
            let result = cpu(&single(operation), &mut surface, center);
            assert!(!result.valid[0], "missing stencil position {missing}");
            assert!(!result.filled[0]);
        }
        let old = cpu(
            &single(classic(ClassicAlgorithm::LegacyHornLambertV0, 45.0)),
            &mut surface,
            center,
        );
        assert_eq!(
            old.valid[0],
            missing != 4,
            "legacy missing stencil {missing}"
        );
    }
}

#[test]
fn contributing_filled_samples_propagate_but_invalid_outputs_never_claim_filled() {
    for donor in 0..9 {
        let mut surface = Surface::plane(0.5, -0.5);
        let center = surface.center();
        let index = surface.index(
            (center.x - 1 + (donor % 3) as i64) as u32,
            (center.y - 1 + (donor / 3) as i64) as u32,
        );
        surface.filled[index] = true;
        for operation in [
            classic(ClassicAlgorithm::HornLambertV1, 45.0),
            multi(MultidirectionalAlgorithm::MarkV1),
            TerrainOperation::SlopeDegreesV1 {
                elevation: TerrainInput::OriginalElevation,
            },
            TerrainOperation::AspectDegreesV1 {
                elevation: TerrainInput::OriginalElevation,
            },
        ] {
            let result = cpu(&single(operation), &mut surface, center);
            assert!(result.valid[0] && result.filled[0], "donor {donor}");
        }
    }
}

#[test]
fn degree_graph_outputs_respect_circular_north_and_cannot_enter_shade_combine() {
    for bearing in [359.0_f64, 0.0, 1.0] {
        let mut surface = Surface::plane(-bearing.to_radians().sin(), -bearing.to_radians().cos());
        let center = surface.center();
        let aspect = cpu(
            &single(TerrainOperation::AspectDegreesV1 {
                elevation: TerrainInput::OriginalElevation,
            }),
            &mut surface,
            center,
        );
        let slope = cpu(
            &single(TerrainOperation::SlopeDegreesV1 {
                elevation: TerrainInput::OriginalElevation,
            }),
            &mut surface,
            center,
        );
        assert!(aspect.valid[0] && slope.valid[0]);
        near(
            circular_error(scalar(&aspect)[0].into(), bearing),
            0.0,
            DEGREE_TOLERANCE,
        );
        near(scalar(&slope)[0].into(), 45.0, DEGREE_TOLERANCE);
    }
    let surface = Surface::plane(0.5, -0.5);
    let invalid = combined(
        TerrainOperation::SlopeDegreesV1 {
            elevation: TerrainInput::OriginalElevation,
        },
        classic(ClassicAlgorithm::HornLambertV1, 45.0),
        &[1.0, 1.0],
    );
    assert!(
        CompiledTerrainPlan::procedural(
            &invalid,
            &surface.grid,
            TerrainQuality::Final,
            "wrong-units"
        )
        .is_err()
    );
}

#[test]
fn combine_uses_ordered_weights_repeated_inputs_and_never_renormalizes_missing_branches() {
    let mut flat = Surface::plane(0.0, 0.0);
    let center = flat.center();
    let pipeline = combined(
        classic(ClassicAlgorithm::HornLambertV1, 0.2_f64.asin().to_degrees()),
        classic(ClassicAlgorithm::HornLambertV1, 0.8_f64.asin().to_degrees()),
        &[1.0, 3.0],
    );
    let result = cpu(&pipeline, &mut flat, center);
    near(scalar(&result)[0].into(), 0.65, 1e-7);
    let weights = (0..256)
        .map(|i| if i % 2 == 0 { 1.0 } else { 3.0 })
        .collect::<Vec<_>>();
    let repeated = combined(
        classic(ClassicAlgorithm::HornLambertV1, 0.2_f64.asin().to_degrees()),
        classic(ClassicAlgorithm::HornLambertV1, 0.8_f64.asin().to_degrees()),
        &weights,
    );
    let result = cpu(&repeated, &mut flat, center);
    near(scalar(&result)[0].into(), 0.65, 1e-6);
    let mut surface = Surface::plane(0.5, -0.5);
    let edge = GridWindow {
        x: 0,
        y: 0,
        width: 1,
        height: 1,
    };
    for weight in [1.0, 1e-300] {
        let p = combined(
            classic(ClassicAlgorithm::LegacyHornLambertV0, 45.0),
            classic(ClassicAlgorithm::HornLambertV1, 45.0),
            &[1.0, weight],
        );
        let result = cpu(&p, &mut surface, edge);
        assert!(
            !result.valid[0],
            "positive weight {weight} must retain strict branch validity"
        );
    }
    let p = combined(
        classic(ClassicAlgorithm::LegacyHornLambertV0, 45.0),
        classic(ClassicAlgorithm::HornLambertV1, 45.0),
        &[1.0, 0.0],
    );
    let result = cpu(&p, &mut surface, edge);
    assert!(
        result.valid[0],
        "zero-weight invalid branch must not mask valid output"
    );
}

#[test]
fn invalid_combine_parameters_are_rejected_before_source_reads() {
    let source = Surface::plane(0.5, -0.5);
    for weights in [
        vec![],
        vec![0.0, 0.0],
        vec![1.0, -1.0],
        vec![1.0, f64::NAN],
        vec![f64::MAX, f64::MAX],
        vec![1.0; 257],
    ] {
        let p = combined(
            classic(ClassicAlgorithm::HornLambertV1, 45.0),
            multi(MultidirectionalAlgorithm::MarkV1),
            &weights,
        );
        assert!(
            CompiledTerrainPlan::procedural(
                &p,
                &source.grid,
                TerrainQuality::Final,
                "invalid-weights"
            )
            .is_err(),
            "weights={weights:?}"
        );
    }
    assert_eq!(source.reads, 0);
}

fn complex_surface() -> Surface {
    let mut surface = Surface::from_fn(35, 31, 8.0, |x, y| {
        0.3 * x - 0.4 * y + (x / 29.0).sin() * 5.0 + (y / 37.0).cos() * 4.0 - 100.0
    });
    for (x, y) in [(7, 8), (13, 18), (29, 22)] {
        let i = surface.index(x, y);
        surface.valid[i] = false;
    }
    for (x, y) in [(10, 13), (21, 9), (33, 29)] {
        let i = surface.index(x, y);
        surface.filled[i] = true;
    }
    surface
}
fn algorithm_cases() -> Vec<(&'static str, TerrainPipeline)> {
    vec![
        (
            "classic",
            single(classic(ClassicAlgorithm::HornLambertV1, 45.0)),
        ),
        ("mark", single(multi(MultidirectionalAlgorithm::MarkV1))),
        (
            "legacy-four",
            single(multi(MultidirectionalAlgorithm::LegacyEqualFourV0)),
        ),
        (
            "slope",
            single(TerrainOperation::SlopeDegreesV1 {
                elevation: TerrainInput::OriginalElevation,
            }),
        ),
        (
            "aspect",
            single(TerrainOperation::AspectDegreesV1 {
                elevation: TerrainInput::OriginalElevation,
            }),
        ),
        (
            "combine",
            combined(
                classic(ClassicAlgorithm::HornLambertV1, 45.0),
                multi(MultidirectionalAlgorithm::MarkV1),
                &[1.0, 3.0, 2.0],
            ),
        ),
    ]
}
fn windows(surface: &Surface, size: usize) -> Vec<GridWindow> {
    let mut result = Vec::new();
    for y in (0..surface.grid.height as usize).step_by(size) {
        for x in (0..surface.grid.width as usize).step_by(size) {
            result.push(GridWindow {
                x: x as i64,
                y: y as i64,
                width: (surface.grid.width as usize - x).min(size) as u32,
                height: (surface.grid.height as usize - y).min(size) as u32,
            });
        }
    }
    result
}
fn compare_window(actual: &TerrainTile, reference: &TerrainTile, bit_exact: bool) -> (usize, f64) {
    let mut compared = 0;
    let mut maximum = 0.0_f64;
    let bearing = matches!(actual.values, TerrainValues::AspectDegrees(_));
    let degrees = bearing || matches!(actual.values, TerrainValues::SlopeDegrees(_));
    for row in 0..actual.window.height {
        for col in 0..actual.window.width {
            let i = (row * actual.window.width + col) as usize;
            let x = actual.window.x + i64::from(col) - reference.window.x;
            let y = actual.window.y + i64::from(row) - reference.window.y;
            let j = y as usize * reference.window.width as usize + x as usize;
            assert_eq!(actual.valid[i], reference.valid[j], "valid at {x},{y}");
            assert_eq!(actual.filled[i], reference.filled[j], "filled at {x},{y}");
            if !actual.valid[i] {
                continue;
            }
            let (a, b) = (scalar(actual)[i], scalar(reference)[j]);
            assert!(a.is_finite() && b.is_finite());
            if bit_exact {
                assert_eq!(
                    a.to_bits(),
                    b.to_bits(),
                    "same-backend partition changed at {x},{y}"
                );
            }
            let error = if bearing {
                circular_error(a.into(), b.into())
            } else {
                f64::from((a - b).abs())
            };
            assert!(
                error
                    <= if degrees {
                        DEGREE_TOLERANCE
                    } else {
                        SHADE_TOLERANCE
                    },
                "at{x},{y}: actual={a}, reference={b}, error={error}"
            );
            maximum = maximum.max(error);
            compared += 1;
        }
    }
    (compared, maximum)
}

#[test]
fn every_new_primitive_is_partition_order_cache_and_mask_independent_on_cpu() {
    let mut surface = complex_surface();
    let whole = surface.whole();
    for (name, pipeline) in algorithm_cases() {
        let expected = cpu(&pipeline, &mut surface, whole);
        let p = plan(&pipeline, &surface);
        let c = TerrainReadControl::new(BUDGET).unwrap();
        let mut engine = TerrainExecutor::new(Backend::Cpu, 16 * 1024);
        for size in [1, 7, 13, 64] {
            let mut tiles = windows(&surface, size);
            for reverse in [false, true] {
                if reverse {
                    tiles.reverse();
                }
                let mut compared = 0;
                for &window in &tiles {
                    let result = engine.execute_window(&p, &mut surface, window, &c).unwrap();
                    compared += compare_window(&result.tile, &expected, true).0;
                }
                assert!(
                    compared > 500,
                    "{name}: no meaningful numerical comparisons"
                );
            }
        }
        drop(engine);
        assert_eq!(c.used_bytes(), 0);
    }
}

fn metal() -> Option<TerrainExecutor> {
    let engine = TerrainExecutor::new(Backend::RequireMetal, 0);
    if engine.metal_available() {
        return Some(engine);
    }
    assert!(
        std::env::var_os("CARTO_REQUIRE_GPU").is_none_or(|v| v != "1"),
        "Metal required: {:?}",
        engine.metal_unavailable_reason()
    );
    eprintln!("skipped #31 analytical Metal parity: no Metal device");
    None
}

#[test]
fn actual_metal_shades_and_degree_fields_match_independent_cpu_oracles_and_tiled_masks() {
    let Some(mut engine) = metal() else {
        return;
    };
    let mut surface = complex_surface();
    let whole = surface.whole();
    let c = TerrainReadControl::new(BUDGET).unwrap();
    for (name, pipeline) in algorithm_cases() {
        let expected = cpu(&pipeline, &mut surface, whole);
        let p = plan(&pipeline, &surface);
        let gpu_full = engine.execute_window(&p, &mut surface, whole, &c).unwrap();
        assert!(
            gpu_full
                .stats
                .nodes
                .iter()
                .all(|n| n.backend == ActualBackend::Metal),
            "{name} full reference did not execute on Metal"
        );
        let mut max_error = 0.0_f64;
        let mut compared = 0;
        for size in [7, 13, 64] {
            for window in windows(&surface, size).into_iter().rev() {
                let result = engine.execute_window(&p, &mut surface, window, &c).unwrap();
                assert!(
                    result
                        .stats
                        .nodes
                        .iter()
                        .all(|n| n.backend == ActualBackend::Metal),
                    "{name} did not execute on Metal"
                );
                let (count, error) = compare_window(&result.tile, &expected, false);
                // Same-backend partition independence is stricter than the
                // separate CPU/Metal numerical tolerance. Both masks and every
                // valid sample must match this full actual-Metal result exactly.
                assert_eq!(compare_window(&result.tile, &gpu_full.tile, true).0, count);
                compared += count;
                max_error = max_error.max(error);
            }
        }
        assert!(compared > 1_500, "{name}: insufficient valid comparisons");
        eprintln!("shading-quality {name}: compared={compared} max_error={max_error:.9}");
    }
    drop(engine);
    assert_eq!(c.used_bytes(), 0);
}

#[test]
fn subnormal_elevation_cannot_silently_change_nonflat_cpu_aspect_to_flat_on_metal() {
    let Some(mut required) = metal() else {
        return;
    };
    let unit = f64::from(f32::from_bits(32));
    let mut surface = Surface::from_fn(5, 5, 1.0, |x, y| unit * (x - y));
    let center = surface.center();
    let pipeline = single(TerrainOperation::AspectDegreesV1 {
        elevation: TerrainInput::OriginalElevation,
    });
    let expected = cpu(&pipeline, &mut surface, center);
    assert!(expected.valid[0]);
    near(scalar(&expected)[0].into(), 315.0, DEGREE_TOLERANCE);
    let p = plan(&pipeline, &surface);
    let c = TerrainReadControl::new(BUDGET).unwrap();
    assert!(
        required
            .execute_window(&p, &mut surface, center, &c)
            .is_err(),
        "subnormal elevation is outside declared Metal numeric admission"
    );
    let mut automatic = TerrainExecutor::new(Backend::Auto, 0);
    let result = automatic
        .execute_window(&p, &mut surface, center, &c)
        .unwrap();
    compare_window(&result.tile, &expected, false);
    if result
        .stats
        .nodes
        .iter()
        .any(|n| n.backend == ActualBackend::Cpu)
    {
        assert!(
            result.stats.nodes.iter().all(|n| n.fallback.is_some()),
            "Auto fallback must be reported"
        );
    }
}

#[test]
fn metal_combine_repeated_inputs_and_tiny_positive_masks_do_not_follow_rounded_weights() {
    let Some(mut required) = metal() else {
        return;
    };
    let c = TerrainReadControl::new(BUDGET).unwrap();
    let mut flat = Surface::plane(0.0, 0.0);
    let center = flat.center();
    let weights = (0..256)
        .map(|i| if i % 2 == 0 { 1.0 } else { 3.0 })
        .collect::<Vec<_>>();
    let many = combined(
        classic(ClassicAlgorithm::HornLambertV1, 0.2_f64.asin().to_degrees()),
        classic(ClassicAlgorithm::HornLambertV1, 0.8_f64.asin().to_degrees()),
        &weights,
    );
    let p = plan(&many, &flat);
    let result = required.execute_window(&p, &mut flat, center, &c).unwrap();
    near(scalar(&result.tile)[0].into(), 0.65, SHADE_TOLERANCE);
    assert!(
        result
            .stats
            .nodes
            .iter()
            .all(|n| n.backend == ActualBackend::Metal)
    );
    drop(result);

    let mut surface = complex_surface();
    let whole = surface.whole();
    for strict_weight in [0.0, 1e-300] {
        let graph = combined(
            classic(ClassicAlgorithm::LegacyHornLambertV0, 45.0),
            classic(ClassicAlgorithm::HornLambertV1, 45.0),
            &[1.0, strict_weight],
        );
        let expected = cpu(&graph, &mut surface, whole);
        let p = plan(&graph, &surface);
        match required.execute_window(&p, &mut surface, whole, &c) {
            Ok(result) => {
                compare_window(&result.tile, &expected, false);
                assert!(
                    result
                        .stats
                        .nodes
                        .iter()
                        .all(|n| n.backend == ActualBackend::Metal)
                );
            }
            Err(error) => assert!(
                strict_weight > 0.0,
                "ordinary zero-weight blend must run on Metal: {error}"
            ),
        }
        let mut automatic = TerrainExecutor::new(Backend::Auto, 0);
        let result = automatic
            .execute_window(&p, &mut surface, whole, &c)
            .unwrap();
        compare_window(&result.tile, &expected, false);
        for timing in &result.stats.nodes {
            if timing.backend == ActualBackend::Cpu {
                assert!(
                    timing.fallback.is_some(),
                    "numeric Combine fallback was not reported"
                );
            }
        }
    }
    drop(required);
    assert_eq!(c.used_bytes(), 0);
}

#[test]
fn cancellation_in_horn_terms_preserves_a_small_defined_gradient_or_explicitly_falls_back() {
    for (large, small) in [(16_777_216.0_f32, 0.25_f32), (1e15_f32, 1e-10_f32)] {
        // The equal diagonal terms cancel. Only 2*small / 8 remains east;
        // even the second case is nonflat. The expected result uses the exact
        // stored Float32 small sample, not a decimal idealization.
        let samples = [0.0, 0.0, large, 0.0, 0.0, small, large, 0.0, 0.0];
        let d = horn_derivatives_v1(samples, 1.0).unwrap();
        near(d.east, f64::from(small) / 4.0, 0.0);
        near(d.north, 0.0, 0.0);
        near(d.aspect_degrees().unwrap(), 270.0, 0.0);
        let Some(mut required) = metal() else {
            continue;
        };
        let mut surface = Surface::from_fn(5, 5, 1.0, |_, _| 0.0);
        for row in 0..3 {
            for col in 0..3 {
                let index = surface.index(col + 1, row + 1);
                surface.values[index] = samples[(row * 3 + col) as usize];
            }
        }
        let center = surface.center();
        let c = TerrainReadControl::new(BUDGET).unwrap();
        for operation in [
            TerrainOperation::SlopeDegreesV1 {
                elevation: TerrainInput::OriginalElevation,
            },
            TerrainOperation::AspectDegreesV1 {
                elevation: TerrainInput::OriginalElevation,
            },
            classic(ClassicAlgorithm::HornLambertV1, 45.0),
            multi(MultidirectionalAlgorithm::MarkV1),
        ] {
            let graph = single(operation);
            let expected = cpu(&graph, &mut surface, center);
            let p = plan(&graph, &surface);
            if let Ok(result) = required.execute_window(&p, &mut surface, center, &c) {
                compare_window(&result.tile, &expected, false);
            }
            let mut automatic = TerrainExecutor::new(Backend::Auto, 0);
            let result = automatic
                .execute_window(&p, &mut surface, center, &c)
                .unwrap();
            compare_window(&result.tile, &expected, false);
            for timing in &result.stats.nodes {
                if timing.backend == ActualBackend::Cpu {
                    assert!(
                        timing.fallback.is_some(),
                        "ill-conditioned derivative fallback must be explicit"
                    );
                }
            }
        }
    }
}

#[test]
fn reserved_legacy_equal_four_preserves_existing_grid_values_and_nodata_bits() {
    let mut surface = complex_surface();
    let original = carto_terrain::Grid::new(
        surface.grid.width as usize,
        surface.grid.height as usize,
        surface.grid.resolution_m,
        surface
            .values
            .iter()
            .zip(&surface.valid)
            .map(|(&value, &valid)| if valid { value } else { f32::NAN })
            .collect(),
    );
    let expected = carto_terrain::multidirectional(&original, 45.0, 1.0);
    let whole = surface.whole();
    let actual = cpu(
        &single(multi(MultidirectionalAlgorithm::LegacyEqualFourV0)),
        &mut surface,
        whole,
    );
    for (index, &reference) in expected.iter().enumerate() {
        assert_eq!(
            actual.valid[index],
            reference.is_finite(),
            "legacy mask at{index}"
        );
        if reference.is_finite() {
            assert_eq!(
                scalar(&actual)[index].to_bits(),
                reference.to_bits(),
                "legacy equal-four value changed at{index}"
            );
        }
    }
}
