//! #314's varying-tint DPI gate, through the immutable Final export path.
//! Expected colors come from literal premultiplied stop vectors on a fixed
//! source lattice, not production tint, shading, warp, or color-conversion code.
//! The predeclared RGBA8 intervals and field allowance are not fitted to output.
//! Existing nodata/lake and actual-Metal algorithm gates remain separate.
use super::*;
use crate::{Session, TerrainSourceOwnership, terrain::*};
use carto_core::{Bbox, Crs, terrain::*};
use carto_terrain::TerrainReadControl;
use gdal::{DriverManager, raster::Buffer, spatial_ref::SpatialRef};
use sha2::{Digest, Sha256};

const EAST: f64 = 2_600_000.125;
const NORTH: f64 = 1_200_200.375;
const X_PHASE: f64 = 0.137;
const Y_PHASE: f64 = 0.281;
const WIDTH_M: f64 = 100.;
const HEIGHT_M: f64 = 50.;
const SCALE: f64 = WIDTH_M / 0.0254;
const FIELD_ERROR: f64 = 1e-4;
const ARITHMETIC_SLACK: f64 = 1e-7;

fn extent() -> Bbox {
    Bbox::new(
        EAST + X_PHASE,
        NORTH - Y_PHASE - HEIGHT_M,
        EAST + X_PHASE + WIDTH_M,
        NORTH - Y_PHASE,
    )
}

fn node(operation: TerrainOperation) -> TerrainNode {
    TerrainNode {
        id: TerrainNodeId::new(),
        enabled: true,
        bypass: None,
        operation,
    }
}

fn fixture() -> (tempfile::TempDir, Session, String, ProcessingGrid) {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("varying-tint-plane.tif");
    let grid = ProcessingGrid {
        crs: Crs::Epsg { code: 2056 },
        origin: [EAST - 10., NORTH + 10.],
        resolution_m: 1.,
        width: 120,
        height: 70,
    };
    let mut dataset = DriverManager::get_driver_by_name("GTiff")
        .unwrap()
        .create_with_band_type::<f32, _>(&path, 120, 70, 1)
        .unwrap();
    dataset
        .set_spatial_ref(&SpatialRef::from_epsg(2056).unwrap())
        .unwrap();
    dataset
        .set_geo_transform(&[grid.origin[0], 1., 0., grid.origin[1], 0., -1.])
        .unwrap();
    // Exact Float32 samples: one metre eastward rise per cell, including
    // negative elevations. No automatic water or nodata interpretation.
    let heights = (0..120 * 70).map(|i| (i % 120) as f32 - 42.25).collect();
    dataset
        .rasterband(1)
        .unwrap()
        .write((0, 0), (120, 70), &mut Buffer::new((120, 70), heights))
        .unwrap();
    dataset.close().unwrap();

    let tint = node(TerrainOperation::TintV1 {
        elevation: TerrainInput::OriginalElevation,
        reference_m: 17.25,
        stepped: false,
        stops: vec![
            TerrainTintStop {
                elevation_m: -25.,
                srgb: [1., 0., 0., 0.5],
            },
            TerrainTintStop {
                elevation_m: 0.,
                srgb: [0., 1., 0., 0.75],
            },
            TerrainTintStop {
                elevation_m: 25.,
                srgb: [0., 0., 1., 1.],
            },
        ],
    });
    let shade = node(TerrainOperation::Classic {
        elevation: TerrainInput::OriginalElevation,
        algorithm: ClassicAlgorithm::HornLambertV1,
        azimuth_deg: 0.,
        altitude_deg: 45.,
        z_factor: 1.,
    });
    let output = node(TerrainOperation::ModulateColorV1 {
        color: TerrainInput::Node { id: tint.id },
        shade: TerrainInput::Node { id: shade.id },
        strength: 1.,
    });
    let pipeline = TerrainPipeline {
        version: PIPELINE_VERSION,
        output: TerrainInput::Node { id: output.id },
        nodes: vec![tint, shade, output],
    };
    let mut session = Session::new("Varying tint DPI oracle");
    session.project.crs = Crs::Epsg { code: 2056 };
    session.project.view.extent = extent();
    let mut source = TerrainSourceRequest::linked(path.to_str().unwrap());
    source.vertical_unit = Some(VerticalUnit::Metres);
    let prepared = session
        .snapshot_terrain_import(
            TerrainImportSpec {
                sources: vec![source],
                ownership: TerrainSourceOwnership::ManagedCopy,
                processing: TerrainGridRequest::Explicit { grid: grid.clone() },
                preprocessing: initial_preprocessing(),
                map_scale_denominator: SCALE,
                pipeline: Some(pipeline),
                parent: None,
                index: None,
            },
            TerrainReadControl::new(64 << 20).unwrap(),
        )
        .unwrap()
        .prepare()
        .unwrap();
    let id = session
        .commit_terrain_import(prepared, "Variable RGB and alpha")
        .unwrap()
        .id;
    std::fs::remove_file(path).unwrap();
    (directory, session, id, grid)
}

fn prepare(session: &Session, dpi: f64, control: &MapExportControl) -> MapExportJob {
    session
        .finish_map_export(
            session
                .capture_map_export(
                    MapExportOptions {
                        size: crate::ExportSize::Page {
                            width_mm: 25.4,
                            height_mm: 12.7,
                            dpi,
                        },
                        extent: Some(extent()),
                        terrain_layer: None,
                        format: MapExportFormat::Raster {
                            format: crate::RasterFormat::Png,
                            bits: 8,
                            background: None,
                            world_file: true,
                        },
                    },
                    control,
                )
                .unwrap()
                .prepare()
                .unwrap(),
        )
        .unwrap()
}

fn inventory(session: &Session, files: &[ManagedTerrainFile]) -> Vec<(String, String, u64)> {
    assert!(
        !files.is_empty(),
        "the original file was removed after managed import"
    );
    session
        .terrain_assets
        .require(files)
        .unwrap()
        .iter()
        .map(|lease| {
            let bytes = std::fs::read(lease.path()).unwrap();
            let sha256 = format!("{:x}", Sha256::digest(&bytes));
            let size = bytes.len() as u64;
            let descriptor = lease.descriptor();
            assert_eq!(sha256, descriptor.sha256);
            assert_eq!(size, descriptor.bytes);
            (descriptor.path.clone(), sha256, size)
        })
        .collect()
}

fn decode(path: &std::path::Path) -> (u32, u32, Vec<u8>) {
    let mut reader = png::Decoder::new(std::io::BufReader::new(std::fs::File::open(path).unwrap()))
        .read_info()
        .unwrap();
    let mut pixels = vec![0; reader.output_buffer_size().unwrap()];
    let info = reader.next_frame(&mut pixels).unwrap();
    assert_eq!(info.color_type, png::ColorType::Rgba);
    assert_eq!(info.bit_depth, png::BitDepth::Eight);
    pixels.truncate(info.buffer_size());
    (info.width, info.height, pixels)
}

// Independent source-cell oracle. Primary sRGB colors are exact linear bases;
// interpolation occurs AFTER stop premultiplication, before spatial sampling.
fn cell_color(column: i64) -> [f64; 4] {
    let q = column as f64 - 42.25 - 17.25;
    let red = [0.5, 0., 0., 0.5];
    let green = [0., 0.75, 0., 0.75];
    let blue = [0., 0., 1., 1.];
    let mut color = if q <= -25. {
        red
    } else if q >= 25. {
        blue
    } else {
        let (a, b, t) = if q < 0. {
            (red, green, (q + 25.) / 25.)
        } else {
            (green, blue, q / 25.)
        };
        std::array::from_fn(|c| a[c] + (b[c] - a[c]) * t)
    };
    // East slope=1, north slope=0; north light at45 degrees gives
    // cos(45 degrees)/sqrt(1+1²)=0.5. Modulation leaves alpha unchanged.
    for channel in &mut color[..3] {
        *channel *= 0.5;
    }
    color
}

fn oracle(x: usize, width: usize) -> [f64; 4] {
    // Absolute source pixel-corner coordinate, calculated in local metres so
    // the oracle does not inherit the production projection's world rounding.
    let source_x = 10. + X_PHASE + (x as f64 + 0.5) * WIDTH_M / width as f64;
    let left = (source_x - 0.5).floor() as i64;
    let t = source_x - 0.5 - left as f64;
    let a = cell_color(left);
    let b = cell_color(left + 1);
    std::array::from_fn(|c| a[c] + (b[c] - a[c]) * t)
}

fn linear(code: u8) -> f64 {
    let s = f64::from(code) / 255.;
    if s <= 0.04045 {
        s / 12.92
    } else {
        ((s + 0.055) / 1.055).powf(2.4)
    }
}

fn premultiplied(pixel: [u8; 4]) -> [f64; 4] {
    let alpha = f64::from(pixel[3]) / 255.;
    [
        linear(pixel[0]) * alpha,
        linear(pixel[1]) * alpha,
        linear(pixel[2]) * alpha,
        alpha,
    ]
}

fn interval(pixel: [u8; 4]) -> [[f64; 2]; 4] {
    // Frozen before execution: two straight-sRGB codes and one alpha code.
    // With alpha>=.5, the three 8-bit conversions contribute <=.5+1+.5
    // straight codes. Decoding and premultiplying these nonnegative intervals
    // yields a conservative range, including the independent alpha rounding.
    let alpha = [
        f64::from(pixel[3].saturating_sub(1)) / 255.,
        f64::from(pixel[3].saturating_add(1)) / 255.,
    ];
    std::array::from_fn(|c| {
        if c == 3 {
            alpha
        } else {
            [
                linear(pixel[c].saturating_sub(2)) * alpha[0],
                linear(pixel[c].saturating_add(2)) * alpha[1],
            ]
        }
    })
}

fn quantization_radius(pixel: [u8; 4]) -> [f64; 4] {
    let actual = premultiplied(pixel);
    let bounds = interval(pixel);
    std::array::from_fn(|c| (actual[c] - bounds[c][0]).max(bounds[c][1] - actual[c]))
}

fn check_profile(profile: &[[u8; 4]], dpi: u32) {
    let mut max_error = [0_f64; 4];
    for (x, &pixel) in profile.iter().enumerate() {
        let expected = oracle(x, profile.len());
        let bounds = interval(pixel);
        let actual = premultiplied(pixel);
        for c in 0..4 {
            max_error[c] = max_error[c].max((actual[c] - expected[c]).abs());
            assert!(
                expected[c] >= bounds[c][0] - FIELD_ERROR - ARITHMETIC_SLACK
                    && expected[c] <= bounds[c][1] + FIELD_ERROR + ARITHMETIC_SLACK,
                "DPI{dpi} x{x} channel{c}: {pixel:?}; expected {} outside {:?}",
                expected[c],
                bounds[c]
            );
        }
    }
    for (pixel, expected, name) in [
        (profile[0], [188_u8, 0, 0, 128], "red plateau"),
        (profile[profile.len() - 1], [0, 0, 188, 255], "blue plateau"),
    ] {
        assert_eq!(pixel[3], expected[3], "DPI{dpi} {name} alpha");
        for c in 0..3 {
            if expected[c] == 0 {
                assert_eq!(pixel[c], 0, "DPI{dpi} {name} absent channel{c}");
            } else {
                assert!(
                    pixel[c].abs_diff(expected[c]) <= 2,
                    "DPI{dpi} {name} modulation: {pixel:?}"
                );
            }
        }
    }
    eprintln!("varying tint DPI{dpi}: max point premultiplied error={max_error:?}");
}

fn check_common_footprints(coarse: &[[u8; 4]], fine: &[[u8; 4]], dpi: u32) {
    let coarse_pitch = WIDTH_M / coarse.len() as f64;
    let fine_pitch = WIDTH_M / fine.len() as f64;
    let mut max_raw = [0_f64; 4];
    let mut max_bias = [0_f64; 4];
    let mut max_residual = [0_f64; 4];
    let mut max_bound_use = [0_f64; 4];
    for (x, &pixel) in coarse.iter().enumerate() {
        let start = x as f64 * coarse_pitch;
        let end = (x + 1) as f64 * coarse_pitch;
        let first = (start / fine_pitch).floor() as usize;
        let after = ((end / fine_pitch).ceil() as usize).min(fine.len());
        let mut observed = [0.; 4];
        let mut expected = [0.; 4];
        let mut quantization = [0.; 4];
        let mut coverage = 0.;
        for (i, &sample) in fine.iter().enumerate().take(after).skip(first) {
            let overlap = end.min((i + 1) as f64 * fine_pitch) - start.max(i as f64 * fine_pitch);
            if overlap <= 0. {
                continue;
            }
            let weight = overlap / coarse_pitch;
            coverage += weight;
            let actual = premultiplied(sample);
            let literal = oracle(i, fine.len());
            let radius = quantization_radius(sample);
            for c in 0..4 {
                observed[c] += weight * actual[c];
                expected[c] += weight * literal[c];
                quantization[c] += weight * radius[c];
            }
        }
        assert!(
            (coverage - 1.).abs() < 1e-12,
            "DPI{dpi} footprint{x}: {coverage}"
        );
        let actual = premultiplied(pixel);
        let literal = oracle(x, coarse.len());
        let radius = quantization_radius(pixel);
        for c in 0..4 {
            let raw = observed[c] - actual[c];
            // Correct only the explicitly reported centre-sampling bias of
            // the independent lattice oracle, never an observed-output fit.
            let bias = expected[c] - literal[c];
            let residual = raw - bias;
            let bound = quantization[c] + radius[c] + 2. * FIELD_ERROR + ARITHMETIC_SLACK;
            assert!(
                residual.abs() <= bound,
                "DPI{dpi}->150 x{x} channel{c}: raw{raw}, bias{bias}, residual{residual}, bound{bound}"
            );
            max_raw[c] = max_raw[c].max(raw.abs());
            max_bias[c] = max_bias[c].max(bias.abs());
            max_residual[c] = max_residual[c].max(residual.abs());
            max_bound_use[c] = max_bound_use[c].max(residual.abs() / bound);
        }
    }
    eprintln!(
        "varying tint DPI{dpi}->150: max raw={max_raw:?}, independent bias={max_bias:?}, residual={max_residual:?}, bound fraction={max_bound_use:?}"
    );
}

#[test]
fn varying_tint_preserves_fixed_lattice_rgb_alpha_and_modulation_at_three_dpis() {
    let (directory, session, id, grid) = fixture();
    let project = session.project_json().unwrap();
    let undo = session.undo_label().map(str::to_owned);
    let redo = session.redo_label().map(str::to_owned);
    let document = session.terrain_document(&id).unwrap();
    let assets = inventory(&session, &document.managed_files);
    let mut identity = None;
    let mut reference_profile: Option<Vec<[u8; 4]>> = None;
    for (dpi, width, height) in [(150_u32, 150_u32, 75_u32), (300, 300, 150), (600, 600, 300)] {
        let control = MapExportControl::from_terrain(TerrainReadControl::new(256 << 20).unwrap());
        let job = prepare(&session, f64::from(dpi), &control);
        assert_eq!((job.layout().width, job.layout().height), (width, height));
        assert_eq!(job.layout().extent, extent());
        let dx = WIDTH_M / f64::from(width);
        let dy = HEIGHT_M / f64::from(height);
        assert_eq!(
            job.layout().geo_transform(),
            [EAST + X_PHASE, dx, 0., NORTH - Y_PHASE, 0., -dy]
        );
        assert_eq!(job.terrain.len(), 1);
        let frozen = &job.terrain[0].1;
        assert_eq!(frozen.quality(), TerrainQuality::Final);
        assert_eq!(frozen.plan().grid(), &grid);
        assert_eq!(frozen.document(), &document);
        assert_eq!(frozen.document().map_scale_denominator, Some(SCALE));
        let algorithms: Vec<_> = frozen
            .document()
            .pipeline
            .nodes
            .iter()
            .map(|n| n.operation.algorithm_id())
            .collect();
        assert_eq!(
            algorithms,
            [
                "linear-srgb-tint/1",
                "horn-lambert/1",
                "premultiplied-color-shade-modulation/1"
            ]
        );
        match identity {
            None => identity = Some(frozen.plan().identity()),
            Some(expected) => assert_eq!(
                frozen.plan().identity(),
                expected,
                "DPI changed the physical plan"
            ),
        }
        let path = directory.path().join(format!("varying-tint-{dpi}.png"));
        let result = job.run(&path, &mut |_| true);
        assert_eq!(
            result.publication.state,
            ExportCommitState::Committed,
            "DPI{dpi}: {:?}",
            result.publication.diagnostic
        );
        assert_eq!(result.terrain_color_bits, 8);
        drop(result);
        let world: Vec<f64> = std::fs::read_to_string(path.with_extension("pgw"))
            .unwrap()
            .lines()
            .map(|line| line.parse().unwrap())
            .collect();
        let expected_world = [
            dx,
            0.,
            0.,
            -dy,
            EAST + X_PHASE + dx / 2.,
            NORTH - Y_PHASE - dy / 2.,
        ];
        assert_eq!(world.len(), 6);
        for (actual, expected) in world.iter().zip(expected_world) {
            assert!(
                (actual - expected).abs() <= 1e-8,
                "DPI{dpi} world file {world:?}"
            );
        }
        let (w, h, pixels) = decode(&path);
        assert_eq!((w, h), (width, height));
        let stride = width as usize * 4;
        let reference = &pixels[height as usize / 2 * stride..(height as usize / 2 + 1) * stride];
        for (row, bytes) in pixels.chunks_exact(stride).enumerate() {
            assert_eq!(
                bytes, reference,
                "DPI{dpi} row{row}, including strip255/256"
            );
        }
        let profile: Vec<[u8; 4]> = reference
            .chunks_exact(4)
            .map(|p| p.try_into().unwrap())
            .collect();
        check_profile(&profile, dpi);
        if let Some(coarse) = &reference_profile {
            check_common_footprints(coarse, &profile, dpi);
        } else {
            reference_profile = Some(profile);
        }
        assert_eq!(control.terrain().used_bytes(), 0);
        assert_eq!(session.project_json().unwrap(), project);
        assert_eq!(session.undo_label(), undo.as_deref());
        assert_eq!(session.redo_label(), redo.as_deref());
        assert_eq!(session.terrain_document(&id).unwrap(), document);
        assert_eq!(inventory(&session, &document.managed_files), assets);
    }
}
