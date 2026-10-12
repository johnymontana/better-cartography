//! Actual immutable exports of painted artwork at three physical-page DPIs.
//! The capsule's straight sides and plateaus are literal geometry, independent
//! of stroke rasterization. No production brush/sampler computes the oracle.
use super::*;
use crate::{Session, TerrainSourceOwnership, terrain::*};
use carto_core::{Bbox, Crs};
use gdal::{DriverManager, raster::Buffer, spatial_ref::SpatialRef};
use sha2::{Digest, Sha256};
use std::path::Path;

const EAST: f64 = 2_600_000.125;
const SOUTH: f64 = 1_200_000.375;
const WIDTH: usize = 464;
const HEIGHT: usize = 264;
const PAGE_WIDTH_M: f64 = 400.;
const PAGE_HEIGHT_M: f64 = 200.;

fn node(operation: TerrainOperation) -> TerrainNode {
    TerrainNode {
        id: TerrainNodeId::new(),
        enabled: true,
        bypass: None,
        operation,
    }
}
fn input(node: &TerrainNode) -> TerrainInput {
    TerrainInput::Node { id: node.id }
}
fn control() -> MapExportControl {
    MapExportControl::from_terrain(TerrainReadControl::new(256 << 20).unwrap())
}
fn extent() -> Bbox {
    // Phase differs from both the edit grid and all three output lattices.
    Bbox::new(
        EAST + 0.137,
        SOUTH + 0.281,
        EAST + PAGE_WIDTH_M + 0.137,
        SOUTH + PAGE_HEIGHT_M + 0.281,
    )
}
fn options(dpi: f64) -> MapExportOptions {
    MapExportOptions {
        size: crate::ExportSize::Page {
            width_mm: 100.,
            height_mm: 50.,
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
    }
}

fn fixture() -> (tempfile::TempDir, Session, String, ProcessingGrid) {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("negative-zero-hole.tif");
    let grid = ProcessingGrid {
        crs: Crs::Epsg { code: 2056 },
        origin: [EAST - 32., SOUTH + 232.],
        resolution_m: 1.,
        width: WIDTH as u64,
        height: HEIGHT as u64,
    };
    let heights = (0..HEIGHT)
        .flat_map(|row| {
            (0..WIDTH).map(move |col| {
                let x = col as f64 + 0.5 - 32.;
                let y = 232. - (row as f64 + 0.5);
                if (60. ..80.).contains(&x) && (20. ..40.).contains(&y) {
                    f32::NAN
                } else if x < 200. {
                    -10.
                } else {
                    0.
                }
            })
        })
        .collect();
    let mut ds = DriverManager::get_driver_by_name("GTiff")
        .unwrap()
        .create_with_band_type::<f32, _>(&path, WIDTH, HEIGHT, 1)
        .unwrap();
    ds.set_spatial_ref(&SpatialRef::from_epsg(2056).unwrap())
        .unwrap();
    ds.set_geo_transform(&[grid.origin[0], 1., 0., grid.origin[1], 0., -1.])
        .unwrap();
    let mut band = ds.rasterband(1).unwrap();
    band.set_no_data_value(Some(f64::NAN)).unwrap();
    band.write(
        (0, 0),
        (WIDTH, HEIGHT),
        &mut Buffer::new((WIDTH, HEIGHT), heights),
    )
    .unwrap();
    ds.close().unwrap();

    let mut session = Session::new("Painted mask physical DPI oracle");
    session.project.crs = grid.crs.clone();
    session.project.view.extent = extent();
    let shade = node(TerrainOperation::Classic {
        elevation: TerrainInput::OriginalElevation,
        algorithm: ClassicAlgorithm::HornLambertV1,
        azimuth_deg: 315.,
        altitude_deg: 30.,
        z_factor: 1.,
    });
    let zero = node(TerrainOperation::ClampShadeV1 {
        shade: input(&shade),
        range: [0., 0.],
    });
    let initial_output = node(TerrainOperation::ShadeToColorV1 {
        shade: input(&zero),
    });
    let mut source = TerrainSourceRequest::linked(path.to_str().unwrap());
    source.vertical_unit = Some(VerticalUnit::Metres);
    let prepared = session
        .snapshot_terrain_import(
            TerrainImportSpec {
                sources: vec![source],
                ownership: TerrainSourceOwnership::ManagedCopy,
                processing: TerrainGridRequest::Explicit { grid: grid.clone() },
                preprocessing: initial_preprocessing(),
                map_scale_denominator: 4000.,
                pipeline: Some(TerrainPipeline {
                    version: PIPELINE_VERSION,
                    output: input(&initial_output),
                    nodes: vec![shade.clone(), zero.clone(), initial_output],
                }),
                parent: None,
                index: None,
            },
            TerrainReadControl::new(64 << 20).unwrap(),
        )
        .unwrap()
        .prepare()
        .unwrap();
    let id = session
        .commit_terrain_import(prepared, "Painted capsule relief")
        .unwrap()
        .id;
    let artwork = session
        .add_terrain_retouch(&id, TerrainRetouchKind::Mask, None)
        .unwrap();
    let mask = session
        .terrain_document(&id)
        .unwrap()
        .pipeline
        .nodes
        .iter()
        .find(|n| matches!(n.operation, TerrainOperation::PaintedMaskV1 { edits } if edits == artwork))
        .unwrap()
        .clone();
    let feather = node(TerrainOperation::FeatherMaskV1 {
        mask: input(&mask),
        sigma_m: 8.,
    });
    let flat = node(TerrainOperation::FlattenShadeV1 {
        shade: input(&zero),
        mask: input(&feather),
    });
    let tint = node(TerrainOperation::TintV1 {
        elevation: TerrainInput::OriginalElevation,
        reference_m: 0.,
        stepped: false,
        stops: vec![
            TerrainTintStop {
                elevation_m: -10.,
                srgb: [1., 1., 1., 0.5],
            },
            TerrainTintStop {
                elevation_m: 10.,
                srgb: [1., 1., 1., 0.5],
            },
        ],
    });
    let output = node(TerrainOperation::ModulateColorV1 {
        color: input(&tint),
        shade: input(&flat),
        strength: 1.,
    });
    session
        .set_terrain_pipeline(
            &id,
            TerrainPipeline {
                version: PIPELINE_VERSION,
                output: input(&output),
                nodes: vec![shade, zero, mask, feather, flat, tint, output],
            },
        )
        .unwrap();
    let token = session.begin_terrain_stroke(&id, artwork).unwrap();
    let stroke = TerrainStrokeV1 {
        version: RETOUCH_VERSION,
        mode: TerrainBrushMode::PaintMask,
        brush: TerrainBrushV1 {
            radius_m: 40.,
            hardness: 1.,
            strength: 1.,
        },
        // World endpoints are (EAST+200,SOUTH-80) and (EAST+200,SOUTH+280).
        // Both endcaps lie outside the page and every 24 m feather support.
        // Straight sides are therefore exactly EAST+160 and EAST+240.
        points: vec![
            TerrainEditPoint::from_pixel_corner([232., 312.]).unwrap(),
            TerrainEditPoint::from_pixel_corner([232., -48.]).unwrap(),
        ],
    };
    let c = TerrainReadControl::new(128 << 20).unwrap();
    let prepared = session
        .capture_terrain_stroke(token, &stroke, &c)
        .unwrap()
        .prepare()
        .unwrap();
    session.preview_terrain_stroke(prepared).unwrap();
    assert!(session.commit_terrain_stroke(token).unwrap());
    std::fs::remove_file(path).unwrap();
    (directory, session, id, grid)
}

fn inventory(session: &Session, files: &[ManagedTerrainFile]) -> Vec<(String, String)> {
    session
        .terrain_assets
        .require(files)
        .unwrap()
        .iter()
        .map(|lease| {
            let bytes = std::fs::read(lease.path()).unwrap();
            let descriptor = lease.descriptor();
            assert_eq!(bytes.len() as u64, descriptor.bytes);
            let digest = format!("{:x}", Sha256::digest(&bytes));
            assert_eq!(digest, descriptor.sha256);
            (descriptor.path.clone(), digest)
        })
        .collect()
}

fn decode(path: &Path) -> (u32, u32, Vec<u8>) {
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
fn pixel(pixels: &[u8], width: u32, x: u32, y: u32) -> [u8; 4] {
    pixels[((y * width + x) * 4) as usize..((y * width + x) * 4 + 4) as usize]
        .try_into()
        .unwrap()
}
fn linear(code: u8) -> f64 {
    let v = f64::from(code) / 255.;
    if v <= 0.04045 {
        v / 12.92
    } else {
        ((v + 0.055) / 1.055).powf(2.4)
    }
}
fn address(world: [f64; 2], width: u32, height: u32) -> [u32; 2] {
    let view = extent();
    [
        ((world[0] - view.min_x) * f64::from(width) / PAGE_WIDTH_M).floor() as u32,
        ((view.max_y - world[1]) * f64::from(height) / PAGE_HEIGHT_M).floor() as u32,
    ]
}
fn world_file(path: &Path, width: u32, height: u32) -> [f64; 6] {
    let values: Vec<f64> = std::fs::read_to_string(path.with_extension("pgw"))
        .unwrap()
        .lines()
        .map(|line| line.parse().unwrap())
        .collect();
    let actual: [f64; 6] = values.try_into().unwrap();
    let dx = PAGE_WIDTH_M / f64::from(width);
    let dy = PAGE_HEIGHT_M / f64::from(height);
    let expected = [
        dx,
        0.,
        0.,
        -dy,
        extent().min_x + dx / 2.,
        extent().max_y - dy / 2.,
    ];
    for (a, b) in actual.iter().zip(expected) {
        assert!((a - b).abs() <= 1e-9, "world file {actual:?}");
    }
    actual
}

fn crossings(pixels: &[u8], width: u32, row: u32, pgw: &[f64; 6]) -> Vec<f64> {
    let mut result = Vec::new();
    let mut previous = linear(pixel(pixels, width, 0, row)[0]);
    for x in 1..width {
        let now = linear(pixel(pixels, width, x, row)[0]);
        if (previous < 0.5 && now >= 0.5) || (previous > 0.5 && now <= 0.5) {
            let fraction = (0.5 - previous) / (now - previous);
            result.push(pgw[4] + (f64::from(x - 1) + fraction) * pgw[0]);
        }
        previous = now;
    }
    result
}

#[test]
fn painted_capsule_preserves_metre_edges_partial_alpha_and_resources_at_three_dpis() {
    let (directory, session, id, grid) = fixture();
    let document = session.terrain_document(&id).unwrap();
    assert_eq!(document.retouch.len(), 1);
    assert_eq!(document.retouch[0].grid, grid);
    assert!(!document.retouch[0].resources.is_empty());
    let original_files = inventory(&session, &document.managed_files);
    let original_project = session.project_json().unwrap();
    let original_undo = session.undo_label().map(str::to_owned);
    let mut identity = None;
    for (dpi, width, height) in [(150., 591, 295), (300., 1181, 591), (600., 2362, 1181)] {
        let c = control();
        let prepared = session
            .capture_map_export(options(dpi), &c)
            .unwrap()
            .prepare()
            .unwrap();
        let job = session.finish_map_export(prepared).unwrap();
        assert_eq!((job.layout().width, job.layout().height), (width, height));
        assert_eq!(job.layout().extent, extent());
        let frozen = &job.terrain[0].1;
        assert_eq!(frozen.quality(), TerrainQuality::Final);
        assert_eq!(frozen.document(), &document);
        assert_eq!(frozen.plan().grid(), &grid);
        assert_eq!(frozen.document().map_scale_denominator, Some(4000.));
        match identity {
            None => identity = Some(frozen.plan().identity()),
            Some(expected) => assert_eq!(frozen.plan().identity(), expected),
        }
        let path = directory.path().join(format!("painted-mask-{dpi}.png"));
        let result = job.run(&path, &mut |_| true);
        assert_eq!(
            result.publication.state,
            ExportCommitState::Committed,
            "{:?}",
            result.publication.diagnostic
        );
        assert!(!result.cancelled);
        drop(result);
        let (w, h, pixels) = decode(&path);
        assert_eq!((w, h), (width, height));
        let pgw = world_file(&path, width, height);
        for (world, expected) in [
            ([EAST + 100., SOUTH + 100.], [0, 0, 0, 128]), // valid -10 m
            ([EAST + 300., SOUTH + 100.], [0, 0, 0, 128]), // valid zero
            ([EAST + 200., SOUTH + 100.], [255, 255, 255, 128]),
            ([EAST + 70., SOUTH + 30.], [0, 0, 0, 0]), // deep physical nodata
        ] {
            let [x, y] = address(world, width, height);
            assert_eq!(pixel(&pixels, width, x, y), expected, "DPI{dpi} {world:?}");
        }
        // Finite Gaussian support gives exact plateaus. Symmetry fixes both
        // 50% centres at the literal capsule sides even after feathering. We
        // allow independently declared RGBA8 uncertainty, not a fitted bound:
        // ±2 straight sRGB codes, d(linear)/d(sRGB)<=2.275, and Gaussian slope
        // >=0.049/m within one metre of centre (sigma8, integer support ±24).
        // This yields <0.365 m; one output pixel additionally covers sampling.
        let quantization_m = (2. / 255.) * 2.275 / 0.049;
        let tolerance_m = quantization_m + pgw[0];
        for north in [80., 100., 120.] {
            let [_, row] = address([EAST + 200., SOUTH + north], width, height);
            let found = crossings(&pixels, width, row, &pgw);
            assert_eq!(found.len(), 2, "DPI{dpi} y{north}: {found:?}");
            for (actual, expected) in found.iter().zip([EAST + 160., EAST + 240.]) {
                assert!(
                    (actual - expected).abs() <= tolerance_m,
                    "DPI{dpi} y{north}: crossing {actual}, literal {expected}, bound {tolerance_m}"
                );
            }
            for x in 0..width {
                let rgba = pixel(&pixels, width, x, row);
                assert_eq!(rgba[3], 128, "DPI{dpi} alpha fringe at {x},{row}");
                assert_eq!(rgba[0], rgba[1]);
                assert_eq!(rgba[1], rgba[2]);
                let world_x = pgw[4] + f64::from(x) * pgw[0] - EAST;
                if (184.5..=215.5).contains(&world_x) {
                    assert_eq!(rgba, [255, 255, 255, 128], "neutral capsule interior");
                } else if !(135.5..=264.5).contains(&world_x) {
                    assert_eq!(rgba, [0, 0, 0, 128], "no painted or feathered coverage");
                }
            }
        }
        assert_eq!(session.terrain_document(&id).unwrap(), document);
        assert_eq!(inventory(&session, &document.managed_files), original_files);
        assert_eq!(session.project_json().unwrap(), original_project);
        assert_eq!(session.undo_label(), original_undo.as_deref());
        assert_eq!(c.terrain().used_bytes(), 0);
    }
}
