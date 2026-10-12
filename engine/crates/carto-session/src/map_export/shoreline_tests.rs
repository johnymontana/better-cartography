//! #313's exported shoreline gate, independent of mask/warp sampling helpers.
//! A literal rectangle with a square island has four transitions on each
//! transect. The 50% linear-light contour measures shoreline position; it is
//! deliberately separate from the intentional width of a feathered boundary.
use super::*;
use crate::{Session, TerrainSourceOwnership, terrain::*};
use carto_core::{Bbox, Crs, Layer, LayerKind, VectorSource, VectorStyle, terrain::*};
use carto_terrain::TerrainReadControl;
use gdal::{DriverManager, raster::Buffer, spatial_ref::SpatialRef};

const EAST: f64 = 2_600_000.125;
const SOUTH: f64 = 1_200_000.375;
const WIDTH_M: f64 = 400.;
const HEIGHT_M: f64 = 200.;
// Fractional offsets relative to the fixed 1 m processing grid, not just a
// fractional CRS origin. DPI changes neither these coordinates nor the grid.
const VIEW_EAST: f64 = EAST + 0.137;
const VIEW_SOUTH: f64 = SOUTH + 0.281;
const X_EDGES: [f64; 4] = [40., 170., 230., 360.];
const Y_EDGES: [f64; 4] = [20., 70., 130., 180.];
const MAX_ERROR_PIXELS: f64 = 1.;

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
fn extent() -> Bbox {
    Bbox::new(
        VIEW_EAST,
        VIEW_SOUTH,
        VIEW_EAST + WIDTH_M,
        VIEW_SOUTH + HEIGHT_M,
    )
}

fn fixture(feather: bool) -> (tempfile::TempDir, Session, ProcessingGrid) {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("flat-shoreline.tif");
    // All output/support stays inside this source, including the sigma8 m
    // feather's 24 m halo. Shape edges are exact processing-cell edges, so this
    // fixture measures export alignment rather than subcell vector discretization.
    let grid = ProcessingGrid {
        crs: Crs::Epsg { code: 2056 },
        origin: [EAST - 32., SOUTH + HEIGHT_M + 32.],
        resolution_m: 1.,
        width: 464,
        height: 264,
    };
    let mut ds = DriverManager::get_driver_by_name("GTiff")
        .unwrap()
        .create_with_band_type::<f32, _>(&path, 464, 264, 1)
        .unwrap();
    ds.set_spatial_ref(&SpatialRef::from_epsg(2056).unwrap())
        .unwrap();
    ds.set_geo_transform(&[grid.origin[0], 1., 0., grid.origin[1], 0., -1.])
        .unwrap();
    ds.rasterband(1)
        .unwrap()
        .write(
            (0, 0),
            (464, 264),
            &mut Buffer::new((464, 264), vec![10.; 464 * 264]),
        )
        .unwrap();
    ds.close().unwrap();

    let db = carto_data::Database::open_in_memory().unwrap();
    let ring = |x0: f64, y0: f64, x1: f64, y1: f64| {
        format!(
            "({} {},{} {},{} {},{} {},{} {})",
            EAST + x0,
            SOUTH + y0,
            EAST + x1,
            SOUTH + y0,
            EAST + x1,
            SOUTH + y1,
            EAST + x0,
            SOUTH + y1,
            EAST + x0,
            SOUTH + y0,
        )
    };
    // The second polygon would make the entire output white if the explicit
    // filter were lost. The first polygon's interior ring is an actual island.
    db.execute_batch(&format!(
        "CREATE TABLE shoreline(keep BOOLEAN,geom GEOMETRY('EPSG:2056'));\
         INSERT INTO shoreline VALUES\
         (true,ST_GeomFromText('POLYGON({}, {})')),\
         (false,ST_GeomFromText('POLYGON({})'))",
        ring(40., 20., 360., 180.),
        ring(170., 70., 230., 130.),
        ring(-10., -10., 410., 210.),
    ))
    .unwrap();
    let mut session = Session::new("literal exported shoreline");
    session.project.crs = Crs::Epsg { code: 2056 };
    session.project.view.extent = extent();
    session.data.set(db.try_clone().unwrap());
    session.db = Some(db);
    let mut mask_layer = Layer::new(
        "Hidden filtered lake and island",
        LayerKind::Vector {
            source: VectorSource::Table {
                table: "shoreline".into(),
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

    let classic = node(TerrainOperation::Classic {
        elevation: TerrainInput::OriginalElevation,
        algorithm: ClassicAlgorithm::HornLambertV1,
        azimuth_deg: 315.,
        altitude_deg: 30.,
        z_factor: 1.,
    });
    let black = node(TerrainOperation::ClampShadeV1 {
        shade: input(&classic),
        range: [0., 0.],
    });
    let mask = node(TerrainOperation::VectorMaskV1 {
        layer: mask_id,
        filter: Some("keep".into()),
    });
    let mut selected_mask = input(&mask);
    let mut nodes = vec![classic, black.clone(), mask];
    if feather {
        let blur = node(TerrainOperation::FeatherMaskV1 {
            mask: selected_mask,
            sigma_m: 8.,
        });
        selected_mask = input(&blur);
        nodes.push(blur);
    }
    let flattened = node(TerrainOperation::FlattenShadeV1 {
        shade: input(&black),
        mask: selected_mask,
    });
    let output = node(TerrainOperation::ShadeToColorV1 {
        shade: input(&flattened),
    });
    let pipeline = TerrainPipeline {
        version: PIPELINE_VERSION,
        output: input(&output),
        nodes: {
            nodes.extend([flattened, output]);
            nodes
        },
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
    session
        .commit_terrain_import(prepared, "Lake with square island")
        .unwrap();
    std::fs::remove_file(path).unwrap();
    (directory, session, grid)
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
fn linear(code: u8) -> f64 {
    let v = f64::from(code) / 255.;
    if v <= 0.04045 {
        v / 12.92
    } else {
        ((v + 0.055) / 1.055).powf(2.4)
    }
}
fn pixel(pixels: &[u8], width: u32, x: u32, y: u32) -> [u8; 4] {
    pixels[((y * width + x) * 4) as usize..((y * width + x) * 4 + 4) as usize]
        .try_into()
        .unwrap()
}

// This oracle knows only encoded pixels and literal world coordinates. It does
// not call any production transform, coverage, blur, resampling or layout helper.
fn crossing_errors(
    profile: impl Iterator<Item = u8>,
    first_center: f64,
    pitch: f64,
    expected: [f64; 4],
    context: &str,
) -> [f64; 4] {
    let mut previous = None;
    let mut crossings = Vec::new();
    for (i, code) in profile.enumerate() {
        let next = linear(code);
        if let Some(last) = previous
            && (last < 0.5) != (next < 0.5)
        {
            let fraction = (0.5 - last) / (next - last);
            assert!((0. ..=1.).contains(&fraction), "{context}");
            let world = first_center + (i as f64 - 1. + fraction) * pitch;
            crossings.push((world, next > last));
        }
        previous = Some(next);
    }
    assert_eq!(crossings.len(), 4, "{context}: {crossings:?}");
    std::array::from_fn(|i| {
        assert_eq!(
            crossings[i].1,
            i % 2 == 0,
            "{context}: lake/island topology"
        );
        (crossings[i].0 - expected[i]).abs() / pitch
    })
}

fn assert_shorelines(feather: bool) {
    let (directory, session, grid) = fixture(feather);
    let original = session.project_json().unwrap();
    let undo = session.undo_label().map(str::to_owned);
    let mut plan_identity = None;
    let mut all_max = 0f64;
    for (dpi, width, height) in [(150., 591, 295), (300., 1181, 591), (600., 2362, 1181)] {
        let control = MapExportControl::from_terrain(TerrainReadControl::new(256 << 20).unwrap());
        let options = MapExportOptions {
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
        };
        let job = session
            .finish_map_export(
                session
                    .capture_map_export(options, &control)
                    .unwrap()
                    .prepare()
                    .unwrap(),
            )
            .unwrap();
        assert_eq!((job.layout().width, job.layout().height), (width, height));
        assert_eq!(job.layout().extent, extent());
        let x_pitch = WIDTH_M / f64::from(width);
        let y_pitch = HEIGHT_M / f64::from(height);
        assert_eq!(
            job.layout().geo_transform(),
            [VIEW_EAST, x_pitch, 0., VIEW_SOUTH + HEIGHT_M, 0., -y_pitch]
        );
        assert_eq!(job.terrain.len(), 1);
        let frozen = &job.terrain[0].1;
        assert_eq!(frozen.quality(), TerrainQuality::Final);
        assert_eq!(frozen.plan().grid(), &grid);
        assert_eq!(frozen.document().map_scale_denominator, Some(4000.));
        if let Some(identity) = plan_identity {
            assert_eq!(
                frozen.plan().identity(),
                identity,
                "DPI changed numeric inputs"
            );
        } else {
            plan_identity = Some(frozen.plan().identity());
        }
        let path = directory
            .path()
            .join(format!("shoreline-{feather}-{dpi}.png"));
        let result = job.run(&path, &mut |_| true);
        assert_eq!(
            result.publication.state,
            ExportCommitState::Committed,
            "{:?}",
            result.publication.diagnostic
        );
        drop(result);
        let (w, h, pixels) = decode(&path);
        assert_eq!((w, h), (width, height));
        // Check the actual emitted georeferencing before using it to locate
        // crossings. The expected coefficients come only from literal extent
        // and independently declared output dimensions, not ExportLayout.
        let world: Vec<f64> = std::fs::read_to_string(path.with_extension("pgw"))
            .unwrap()
            .lines()
            .map(|line| line.parse().unwrap())
            .collect();
        let expected_world = [
            x_pitch,
            0.,
            0.,
            -y_pitch,
            VIEW_EAST + x_pitch / 2.,
            VIEW_SOUTH + HEIGHT_M - y_pitch / 2.,
        ];
        assert_eq!(world.len(), 6);
        for (actual, expected) in world.iter().zip(expected_world) {
            assert!((actual - expected).abs() <= 1e-9, "worldfile {world:?}");
        }
        for rgba in pixels.chunks_exact(4) {
            assert_eq!(rgba[3], 255, "all output has valid opaque source support");
            assert_eq!((rgba[0], rgba[1]), (rgba[1], rgba[2]), "neutral coverage");
        }
        let at = |x: f64, y: f64| {
            let column = ((EAST + x - VIEW_EAST) / x_pitch).floor() as u32;
            let row = ((VIEW_SOUTH + HEIGHT_M - (SOUTH + y)) / y_pitch).floor() as u32;
            pixel(&pixels, width, column, row)
        };
        // Exact plateaus also reject an empty image, ignored polygon filter,
        // filled island, inverted coverage and alpha-based pseudo-shorelines.
        for (x, y, value) in [
            (5., 100., 0),
            (100., 100., 255),
            (200., 100., 0),
            (300., 100., 255),
            (395., 100., 0),
        ] {
            assert_eq!(
                at(x, y),
                [value, value, value, 255],
                "DPI{dpi}, feather{feather}, occupancy{x},{y}"
            );
        }
        let mut x_errors = [0f64; 4];
        let mut y_errors = [0f64; 4];
        // Every chosen scanline is beyond the 24m feather support of the
        // nearest corner, so a symmetric straight edge has its centre at 50%.
        for y in [96., 100., 104.] {
            let row = ((VIEW_SOUTH + HEIGHT_M - (SOUTH + y)) / y_pitch).floor() as u32;
            let errors = crossing_errors(
                (0..width).map(|x| pixel(&pixels, width, x, row)[0]),
                world[4],
                world[0],
                X_EDGES.map(|x| EAST + x),
                &format!("DPI{dpi}, feather{feather}, horizontal{y}"),
            );
            for i in 0..4 {
                x_errors[i] = x_errors[i].max(errors[i]);
            }
        }
        for x in [196., 200., 204.] {
            let column = ((EAST + x - VIEW_EAST) / x_pitch).floor() as u32;
            let errors = crossing_errors(
                (0..height).map(|y| pixel(&pixels, width, column, height - 1 - y)[0]),
                world[5] + f64::from(height - 1) * world[3],
                -world[3],
                Y_EDGES.map(|y| SOUTH + y),
                &format!("DPI{dpi}, feather{feather}, vertical{x}"),
            );
            for i in 0..4 {
                y_errors[i] = y_errors[i].max(errors[i]);
            }
        }
        eprintln!(
            "shoreline feather={feather} dpi={dpi}: X max errors/output-pixel {x_errors:?}; Y {y_errors:?}"
        );
        all_max = x_errors.into_iter().chain(y_errors).fold(all_max, f64::max);
        assert_eq!(
            control.terrain().used_bytes(),
            0,
            "completed export releases leases"
        );
    }
    assert_eq!(session.project_json().unwrap(), original);
    assert_eq!(session.undo_label().map(str::to_owned), undo);
    assert!(
        all_max <= MAX_ERROR_PIXELS,
        "feather={feather}: maximum shoreline error {all_max} output pixels exceeds the predeclared {MAX_ERROR_PIXELS}"
    );
}

#[test]
fn exported_hard_mask_rectangle_and_island_shorelines_stay_within_one_output_pixel() {
    assert_shorelines(false);
}

#[test]
fn exported_symmetric_feather_centres_stay_within_one_output_pixel() {
    assert_shorelines(true);
}
