//! Independent physical-page oracle. The expected values below come from a
//! flat Lambert surface and a symmetric, finite Gaussian step, not from export
//! layout/warp/color helpers or a full-image render of the same implementation.
use super::*;
use crate::{Session, TerrainSourceOwnership, terrain::*};
use carto_core::{Bbox, Crs, Layer, LayerKind, VectorSource, VectorStyle, terrain::*};
use carto_terrain::TerrainReadControl;
use gdal::{DriverManager, raster::Buffer, spatial_ref::SpatialRef};

const EAST: f64 = 2_600_000.125;
const NORTH: f64 = 1_200_200.375;
const WIDTH_M: f64 = 400.;
const HEIGHT_M: f64 = 200.;
const CROSSING_10: f64 = -10.222_284_672_623_628;
const CROSSING_90: f64 = 10.222_284_672_623_628;
// The literal inverse-CDF brackets at the 10%/90% thresholds after ±2 RGBA8
// straight-channel codes. Computed from sum(exp(-k²/128)), k=-24..24, followed
// by standard sRGB transfer, independently of all production kernel/samplers.
const CROSSING_10_QUANTIZED: [f64; 2] = [-11.460_706_812_118_056, -9.167_708_910_758_513];
const CROSSING_90_QUANTIZED: [f64; 2] = [8.824_781_045_946_983, 12.057_380_184_159_13];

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
fn fixture() -> (tempfile::TempDir, Session, String, ProcessingGrid) {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("physical-flat.tif");
    let grid = ProcessingGrid {
        crs: Crs::Epsg { code: 2056 },
        origin: [EAST - 24., NORTH + 24.],
        resolution_m: 1.,
        width: 448,
        height: 248,
    };
    let mut ds = DriverManager::get_driver_by_name("GTiff")
        .unwrap()
        .create_with_band_type::<f32, _>(&path, 448, 248, 1)
        .unwrap();
    ds.set_spatial_ref(&SpatialRef::from_epsg(2056).unwrap())
        .unwrap();
    ds.set_geo_transform(&[grid.origin[0], 1., 0., grid.origin[1], 0., -1.])
        .unwrap();
    ds.rasterband(1)
        .unwrap()
        .write(
            (0, 0),
            (448, 248),
            &mut Buffer::new((448, 248), vec![10.; 448 * 248]),
        )
        .unwrap();
    ds.close().unwrap();
    let db = carto_data::Database::open_in_memory().unwrap();
    // A half-plane over every required processing row. Its boundary is an
    // exact cell edge and the exact centre of the fractional physical extent.
    db.execute_batch(&format!(
        "CREATE TABLE dpi_mask(keep BOOLEAN,geom GEOMETRY('EPSG:2056'));\
         INSERT INTO dpi_mask VALUES(true,ST_GeomFromText('POLYGON(({x} {top},{right} {top},{right} {bottom},{x} {bottom},{x} {top}))'))",
        x=EAST+200.,right=EAST+500.,top=NORTH+100.,bottom=NORTH-300.
    )).unwrap();
    let mut session = Session::new("physical DPI oracle");
    session.project.crs = Crs::Epsg { code: 2056 };
    session.project.view.extent = Bbox::new(EAST, NORTH - HEIGHT_M, EAST + WIDTH_M, NORTH);
    session.data.set(db.try_clone().unwrap());
    session.db = Some(db);
    let mut mask_layer = Layer::new(
        "Hidden polygon input",
        LayerKind::Vector {
            source: VectorSource::Table {
                table: "dpi_mask".into(),
                geometry_column: "geom".into(),
                crs: Crs::Epsg { code: 2056 },
                derived: None,
            },
            style: VectorStyle::default(),
            label_overrides: Default::default(),
        },
    );
    mask_layer.visible = false;
    let mask_id = mask_layer.id;
    session.project.layers.push(mask_layer);
    let shade = node(TerrainOperation::Classic {
        elevation: TerrainInput::OriginalElevation,
        algorithm: ClassicAlgorithm::HornLambertV1,
        azimuth_deg: 315.,
        altitude_deg: 30.,
        z_factor: 1.,
    });
    let mask = node(TerrainOperation::VectorMaskV1 {
        layer: mask_id,
        filter: Some("keep".into()),
    });
    let feather = node(TerrainOperation::FeatherMaskV1 {
        mask: input(&mask),
        sigma_m: 8.,
    });
    let flat = node(TerrainOperation::FlattenShadeV1 {
        shade: input(&shade),
        mask: input(&feather),
    });
    let tint = node(TerrainOperation::TintV1 {
        elevation: TerrainInput::OriginalElevation,
        reference_m: 0.,
        stepped: false,
        stops: vec![
            TerrainTintStop {
                elevation_m: 0.,
                srgb: [1., 1., 1., 0.5],
            },
            TerrainTintStop {
                elevation_m: 20.,
                srgb: [1., 1., 1., 0.5],
            },
        ],
    });
    let output = node(TerrainOperation::ModulateColorV1 {
        color: input(&tint),
        shade: input(&flat),
        strength: 1.,
    });
    let pipeline = TerrainPipeline {
        version: PIPELINE_VERSION,
        output: input(&output),
        nodes: vec![shade, mask, feather, flat, tint, output],
    };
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
        .commit_terrain_import(prepared, "Feathered physical relief")
        .unwrap()
        .id;
    std::fs::remove_file(path).unwrap();
    (directory, session, id, grid)
}
fn options(dpi: f64) -> MapExportOptions {
    MapExportOptions {
        size: crate::ExportSize::Page {
            width_mm: 100.,
            height_mm: 50.,
            dpi,
        },
        extent: Some(Bbox::new(EAST, NORTH - HEIGHT_M, EAST + WIDTH_M, NORTH)),
        terrain_layer: None,
        format: MapExportFormat::Raster {
            format: crate::RasterFormat::Png,
            bits: 8,
            background: None,
            world_file: true,
        },
    }
}
fn prepare(session: &Session, dpi: f64, c: &MapExportControl) -> MapExportJob {
    session
        .finish_map_export(
            session
                .capture_map_export(options(dpi), c)
                .unwrap()
                .prepare()
                .unwrap(),
        )
        .unwrap()
}
fn decode(path: &std::path::Path) -> (u32, u32, Vec<u8>) {
    let mut reader = png::Decoder::new(std::io::BufReader::new(std::fs::File::open(path).unwrap()))
        .read_info()
        .unwrap();
    let mut pixels = vec![0; reader.output_buffer_size().unwrap()];
    let info = reader.next_frame(&mut pixels).unwrap();
    assert_eq!(info.color_type, png::ColorType::Rgba);
    pixels.truncate(info.buffer_size());
    (info.width, info.height, pixels)
}
fn pixel(pixels: &[u8], width: u32, x: u32, y: u32) -> [u8; 4] {
    pixels[((y * width + x) * 4) as usize..((y * width + x) * 4 + 4) as usize]
        .try_into()
        .unwrap()
}
fn gray(actual: [u8; 4], value: u8, alpha: u8, context: &str) {
    assert_eq!(actual[3], alpha, "{context}: {actual:?}");
    for c in &actual[..3] {
        assert!(
            c.abs_diff(value) <= 2,
            "{context}: {actual:?} versus gray {value}"
        );
    }
    assert_eq!(actual[0], actual[1], "neutral ramp must stay neutral");
    assert_eq!(actual[1], actual[2]);
}
fn linear(code: u8) -> f64 {
    let v = f64::from(code) / 255.;
    if v <= 0.04045 {
        v / 12.92
    } else {
        ((v + 0.055) / 1.055).powf(2.4)
    }
}
fn crossing(pixels: &[u8], width: u32, height: u32, threshold: f64) -> f64 {
    let y = height / 2;
    let mut last = 2. * linear(pixel(pixels, width, 0, y)[0]) - 1.;
    for x in 1..width {
        let now = 2. * linear(pixel(pixels, width, x, y)[0]) - 1.;
        if last <= threshold && now >= threshold && now > last {
            let fraction = (threshold - last) / (now - last);
            return (f64::from(x) - 0.5 + fraction) * WIDTH_M / f64::from(width) - WIDTH_M / 2.;
        }
        last = now;
    }
    panic!("missing physical mask crossing {threshold}");
}

// Independent box integration on the physical x axis. The fixture is exactly
// constant north/south (asserted at every strip boundary), so this is also the
// two-dimensional area downsample. No production warp/sampler/layout is called.
fn area_downsample_profile(source: &[[f64; 4]], width: usize) -> Vec<[f64; 4]> {
    (0..width)
        .map(|x| {
            let left = x as f64 / width as f64;
            let right = (x + 1) as f64 / width as f64;
            let start = (left * source.len() as f64).floor() as usize;
            let end = ((right * source.len() as f64).ceil() as usize).min(source.len());
            let mut result = [0.; 4];
            for (i, value) in source.iter().enumerate().take(end).skip(start) {
                let a = left.max(i as f64 / source.len() as f64);
                let b = right.min((i + 1) as f64 / source.len() as f64);
                let weight = (b - a).max(0.) / (right - left);
                for axis in 0..4 {
                    result[axis] += weight * value[axis];
                }
            }
            result
        })
        .collect()
}

#[test]
fn immutable_map_export_preserves_physical_mask_modulation_and_alpha_at_three_dpis() {
    let (directory, mut session, id, grid) = fixture();
    let project = session.project_json().unwrap();
    let undo = session.undo_label().map(str::to_owned);
    let mut identity = None;
    let mut reference_profile: Option<Vec<[f64; 4]>> = None;
    for (dpi, width, height) in [(150., 591, 295), (300., 1181, 591), (600., 2362, 1181)] {
        let c = control();
        let job = prepare(&session, dpi, &c);
        assert_eq!((job.layout().width, job.layout().height), (width, height));
        assert_eq!(
            job.layout().extent,
            Bbox::new(EAST, NORTH - HEIGHT_M, EAST + WIDTH_M, NORTH)
        );
        let gt = job.layout().geo_transform();
        assert_eq!(
            gt,
            [
                EAST,
                WIDTH_M / f64::from(width),
                0.,
                NORTH,
                0.,
                -HEIGHT_M / f64::from(height)
            ]
        );
        let frozen = &job.terrain[0].1;
        assert_eq!(frozen.quality(), TerrainQuality::Final);
        assert_eq!(frozen.plan().grid(), &grid);
        assert_eq!(frozen.document().map_scale_denominator, Some(4000.));
        let ids: Vec<_> = frozen
            .document()
            .pipeline
            .nodes
            .iter()
            .map(|n| n.operation.algorithm_id())
            .collect();
        assert_eq!(
            ids,
            [
                "horn-lambert/1",
                "vector-coverage-4x4/1",
                "gaussian-mask-3sigma/1",
                "flatten-shade/1",
                "linear-srgb-tint/1",
                "premultiplied-color-shade-modulation/1"
            ]
        );
        match identity {
            None => identity = Some(frozen.plan().identity()),
            Some(expected) => assert_eq!(
                frozen.plan().identity(),
                expected,
                "DPI must not alter graph/grid/source identity"
            ),
        }
        let path = directory.path().join(format!("physical-{dpi}.png"));
        let result = job.run(&path, &mut |_| true);
        assert_eq!(
            result.publication.state,
            ExportCommitState::Committed,
            "{:?}",
            result.publication.diagnostic
        );
        assert_eq!(result.terrain_color_bits, 8);
        drop(result);
        let (w, h, pixels) = decode(&path);
        assert_eq!((w, h), (width, height));
        let y = height / 2;
        gray(
            pixel(&pixels, width, width / 4, y),
            188,
            128,
            "unmasked flat30 degree light",
        );
        gray(
            pixel(&pixels, width, 3 * width / 4, y),
            255,
            128,
            "masked neutral white",
        );
        // Odd widths sample the physical symmetry plane exactly. The even
        // width straddles it by equal distances; symmetry is tested in linear
        // space, without calling any production resampler or color helper.
        if width % 2 == 1 {
            gray(
                pixel(&pixels, width, width / 2, y),
                225,
                128,
                "physical feather midpoint",
            );
        } else {
            let left = pixel(&pixels, width, width / 2 - 1, y);
            let right = pixel(&pixels, width, width / 2, y);
            assert_eq!((left[3], right[3]), (128, 128));
            let mean = (linear(left[0]) + linear(right[0])) / 2.;
            let limit = (linear(227) - 0.75).abs().max((linear(223) - 0.75).abs());
            assert!(
                (mean - 0.75).abs() <= limit,
                "symmetric physical midpoint: {left:?}/{right:?}"
            );
        }
        let spacing = WIDTH_M / f64::from(width);
        let q10 = crossing(&pixels, width, height, 0.1);
        let q90 = crossing(&pixels, width, height, 0.9);
        assert!(
            (CROSSING_10_QUANTIZED[0] - spacing..=CROSSING_10_QUANTIZED[1] + spacing)
                .contains(&q10),
            "{dpi} DPI10% crossing {q10}"
        );
        assert!(
            (CROSSING_90_QUANTIZED[0] - spacing..=CROSSING_90_QUANTIZED[1] + spacing)
                .contains(&q90),
            "{dpi} DPI90% crossing {q90}"
        );
        let width_error = (CROSSING_90_QUANTIZED[1] - CROSSING_90)
            + (CROSSING_10 - CROSSING_10_QUANTIZED[0])
            + 2. * spacing;
        assert!(
            ((q90 - q10) - (CROSSING_90 - CROSSING_10)).abs() <= width_error,
            "feather remains8 physical metres sigma at {dpi} DPI"
        );
        // Horizontal strip boundaries are not geography. This mask is constant
        // north/south, so every byte in the central rows must be identical.
        for row in [255, 256, 257, 511, 512, 513] {
            if row < height {
                for x in 0..width {
                    assert_eq!(
                        pixel(&pixels, width, x, row),
                        pixel(&pixels, width, x, y),
                        "DPI{dpi} strip seam {x},{row}"
                    );
                }
            }
        }
        let profile: Vec<[f64; 4]> = (0..width)
            .map(|x| {
                let value = pixel(&pixels, width, x, y);
                let alpha = f64::from(value[3]) / 255.;
                [
                    linear(value[0]) * alpha,
                    linear(value[1]) * alpha,
                    linear(value[2]) * alpha,
                    alpha,
                ]
            })
            .collect();
        if let Some(reference) = &reference_profile {
            let reduced = area_downsample_profile(&profile, reference.len());
            // Freeze the comparison bound from two independent ingredients:
            // each RGBA8/compositor result may differ by the same ±2 straight
            // codes admitted by literal controls; d(linear)/d(sRGB) <=2.275.
            // Mask interpolation is Lipschitz with central Gaussian weight
            // 0.04997675360149001/m; modulation gain is1/2. Centre-vs-area
            // sampling differs by at most L*(coarse_pitch/4+fine_pitch/2).
            let alpha = 128. / 255.;
            let quantization = 2. * 2. / 255. * 2.275 * alpha;
            let lipschitz = alpha * 0.5 * 0.049_976_753_601_490_01;
            let sampling = lipschitz
                * (WIDTH_M / reference.len() as f64 / 4. + WIDTH_M / f64::from(width) / 2.);
            let tolerance = quantization + sampling + 1e-12;
            for (x, (a, b)) in reduced.iter().zip(reference).enumerate() {
                assert!(
                    (a[3] - b[3]).abs() < 1e-12,
                    "DPI{dpi} downsample alpha x{x}"
                );
                for axis in 0..3 {
                    assert!(
                        (a[axis] - b[axis]).abs() <= tolerance,
                        "DPI{dpi} physical downsample x{x} channel{axis}: {} > {tolerance}",
                        (a[axis] - b[axis]).abs()
                    );
                }
            }
        } else {
            reference_profile = Some(profile);
        }
        assert_eq!(c.terrain().used_bytes(), 0);
        assert_eq!(session.project_json().unwrap(), project);
        assert_eq!(session.undo_label(), undo.as_deref());
    }
    // A separate map-level opacity must compose once, after the modulation
    // operation has preserved Tint's alpha bits.
    session.set_layer_opacity(&id, 0.5).unwrap();
    let c = control();
    let job = prepare(&session, 300., &c);
    let path = directory.path().join("map-opacity.png");
    let result = job.run(&path, &mut |_| true);
    assert_eq!(
        result.publication.state,
        ExportCommitState::Committed,
        "{:?}",
        result.publication.diagnostic
    );
    drop(result);
    let (w, h, pixels) = decode(&path);
    gray(
        pixel(&pixels, w, w / 4, h / 2),
        188,
        64,
        "map opacity on unmasked color",
    );
    gray(
        pixel(&pixels, w, 3 * w / 4, h / 2),
        255,
        64,
        "map opacity on masked color",
    );
    assert_eq!(c.terrain().used_bytes(), 0);
}
