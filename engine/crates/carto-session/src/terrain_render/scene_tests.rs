//! End-to-end canvas fixtures: actual managed sources, optional database,
//! prepared masks and scene assembly. Expected colors/control points are
//! independent of the terrain warp implementation; no downloaded data needed.
use super::*;
use crate::{TerrainSourceOwnership, terrain::*};
use carto_core::{
    Bbox, Color, FillSymbol, Symbol, SymbolLayer, VectorSource, VectorStyle,
    display_list::{DisplayList, Group, Item},
};
use carto_render::{
    ViewTransform, Viewport,
    metal::{MetalRenderer, offscreen::Offscreen},
    raster::render_rgba,
};
use carto_terrain::TerrainReadControl;
use gdal::{
    DriverManager,
    raster::Buffer,
    spatial_ref::{AxisMappingStrategy, CoordTransform, SpatialRef},
};

const SIDE: u32 = 64;
const EAST: f64 = 2_600_000.;
const NORTH: f64 = 1_200_000.;
const CELL: f64 = 10.;

fn tint(srgb: [f64; 4]) -> TerrainOperation {
    TerrainOperation::TintV1 {
        elevation: TerrainInput::OriginalElevation,
        reference_m: 0.,
        stepped: false,
        stops: vec![
            TerrainTintStop {
                elevation_m: -1.,
                srgb,
            },
            TerrainTintStop {
                elevation_m: 1.,
                srgb,
            },
        ],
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
fn setup(alpha: f64) -> (Session, LayerId) {
    setup_with_nodata(alpha, false)
}
fn setup_with_nodata(alpha: f64, all_nodata: bool) -> (Session, LayerId) {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join(if all_nodata {
        "scene-all-nodata.tif"
    } else {
        "scene-zero-with-hole.tif"
    });
    let mut dataset = DriverManager::get_driver_by_name("GTiff")
        .unwrap()
        .create_with_band_type::<f32, _>(&path, SIDE as usize, SIDE as usize, 1)
        .unwrap();
    dataset
        .set_spatial_ref(&SpatialRef::from_epsg(2056).unwrap())
        .unwrap();
    dataset
        .set_geo_transform(&[EAST, CELL, 0., NORTH, 0., -CELL])
        .unwrap();
    let mut values = vec![if all_nodata { -9999. } else { 0. }; (SIDE * SIDE) as usize];
    // A wide hole, well away from the mask and source boundary. The central
    // probe remains invalid under the declared cubic support policy.
    for y in 8..16 {
        for x in 44..52 {
            values[y * SIDE as usize + x] = -9999.;
        }
    }
    {
        let mut band = dataset.rasterband(1).unwrap();
        band.set_no_data_value(Some(-9999.)).unwrap();
        band.write(
            (0, 0),
            (SIDE as usize, SIDE as usize),
            &mut Buffer::new((SIDE as usize, SIDE as usize), values),
        )
        .unwrap();
    }
    dataset.close().unwrap();
    let color = node(tint([1., 0., 0., alpha]));
    let pipeline = TerrainPipeline {
        version: PIPELINE_VERSION,
        output: TerrainInput::Node { id: color.id },
        nodes: vec![color],
    };
    let mut source = TerrainSourceRequest::linked(path.to_str().unwrap());
    source.vertical_unit = Some(VerticalUnit::Metres);
    let mut session = Session::new("managed terrain scene");
    session.project.crs = Crs::Epsg { code: 2056 };
    let prepared = session
        .snapshot_terrain_import(
            TerrainImportSpec {
                sources: vec![source],
                ownership: TerrainSourceOwnership::ManagedCopy,
                processing: TerrainGridRequest::SourceExtent {
                    crs: Crs::Epsg { code: 2056 },
                    resolution_m: CELL,
                },
                preprocessing: initial_preprocessing(),
                map_scale_denominator: 25_000.,
                pipeline: Some(pipeline),
                parent: None,
                index: None,
            },
            TerrainReadControl::new(64 << 20).unwrap(),
        )
        .unwrap()
        .prepare()
        .unwrap();
    let id = Session::parse_id(
        &session
            .commit_terrain_import(prepared, "Tinted relief")
            .unwrap()
            .id,
    )
    .unwrap();
    // Exercise the managed copy, not an accidentally retained original path.
    drop(directory);
    assert!(
        session.db.is_none(),
        "terrain-only import must not create a vector DB"
    );
    let scheduler =
        Arc::new(TerrainScheduler::new(Backend::Cpu, 128 << 20, 512 << 20, 8, 16 << 20).unwrap());
    let controller = TerrainSceneController::new(scheduler).unwrap();
    session.scene.set_terrain_source(Some(controller.clone()));
    session.terrain_scene = Some(controller);
    (session, id)
}
fn add_mask_and_overlay(session: &mut Session, terrain: LayerId) -> LayerId {
    let database = carto_data::Database::open_in_memory().unwrap();
    // Literal metre coordinates are independent of the display sampler. The
    // selected square occupies source cells [16,48) in both axes.
    database.execute_batch(
        "CREATE TABLE scene_regions(keep BOOLEAN,geom GEOMETRY('EPSG:2056'));\
         INSERT INTO scene_regions VALUES(true, ST_GeomFromText(\
         'POLYGON((2600160 1199840,2600480 1199840,2600480 1199520,2600160 1199520,2600160 1199840))'))"
    ).unwrap();
    session.data.set(database.try_clone().unwrap());
    session.db = Some(database);
    let mut overlay = Layer::new(
        "Blue vector mask outline",
        LayerKind::Vector {
            source: VectorSource::Table {
                table: "scene_regions".into(),
                geometry_column: "geom".into(),
                crs: Crs::Epsg { code: 2056 },
                derived: None,
            },
            style: VectorStyle::simple(Symbol {
                layers: vec![SymbolLayer::Fill(FillSymbol {
                    color: Color::rgb(0, 0, 255).into(),
                    gradient: None,
                })],
            }),
            label_overrides: Default::default(),
        },
    );
    overlay.opacity = 0.5;
    let overlay_id = overlay.id;
    // Layer array order is drawing order: terrain then overlaid vector.
    session.project.layers.push(overlay);
    let bottom = node(tint([1., 0., 0., 1.]));
    let top = node(tint([0., 1., 0., 1.]));
    let mask = node(TerrainOperation::VectorMaskV1 {
        layer: overlay_id,
        filter: Some("keep".into()),
    });
    let blended = node(TerrainOperation::BlendV1 {
        bottom: TerrainInput::Node { id: bottom.id },
        top: TerrainInput::Node { id: top.id },
        mask: Some(TerrainInput::Node { id: mask.id }),
        mode: TerrainBlend::Normal,
        opacity: 1.,
    });
    session
        .set_terrain_pipeline(
            &terrain.to_string(),
            TerrainPipeline {
                version: PIPELINE_VERSION,
                output: TerrainInput::Node { id: blended.id },
                nodes: vec![bottom, top, mask, blended],
            },
        )
        .unwrap();
    session
        .set_layer_opacity(&terrain.to_string(), 0.5)
        .unwrap();
    overlay_id
}
// Independent GDAL test oracle for world control points. Never calls the
// production TerrainDisplayTransform, its inverse, or its pixel-grid helpers.
fn projected(code: u32, column: f64, row: f64) -> [f64; 2] {
    let mut x = [EAST + column * CELL];
    let mut y = [NORTH - row * CELL];
    if code != 2056 {
        let mut from = SpatialRef::from_epsg(2056).unwrap();
        let mut to = SpatialRef::from_epsg(code).unwrap();
        from.set_axis_mapping_strategy(AxisMappingStrategy::TraditionalGisOrder);
        to.set_axis_mapping_strategy(AxisMappingStrategy::TraditionalGisOrder);
        CoordTransform::new(&from, &to)
            .unwrap()
            .transform_coords(&mut x, &mut y, &mut [])
            .unwrap();
    }
    [x[0], y[0]]
}
fn view(code: u32) -> Viewport {
    let mut bounds = [
        f64::INFINITY,
        f64::INFINITY,
        f64::NEG_INFINITY,
        f64::NEG_INFINITY,
    ];
    // Only an independent extent/control oracle, not an alternative resampler.
    for t in 0..=8 {
        let v = SIDE as f64 * t as f64 / 8.;
        for [x, y] in [[v, 0.], [v, SIDE as f64], [0., v], [SIDE as f64, v]] {
            let [x, y] = projected(code, x, y);
            bounds[0] = bounds[0].min(x);
            bounds[1] = bounds[1].min(y);
            bounds[2] = bounds[2].max(x);
            bounds[3] = bounds[3].max(y);
        }
    }
    Viewport::fit(
        Bbox::new(bounds[0], bounds[1], bounds[2], bounds[3]),
        SIDE,
        SIDE,
    )
}
fn scene(session: &mut Session, code: u32) -> (DisplayList, Viewport) {
    session.project.crs = Crs::Epsg { code };
    let viewport = view(code);
    session.project.view.extent = viewport.extent;
    session.terrain_model_changed();
    session
        .synchronize_terrain_scene(TerrainQuality::Final)
        .unwrap();
    session
        .scene
        .set_terrain_database_version(session.db.as_ref().map(|db| {
            carto_render::terrain_scene::TerrainDatabaseVersion {
                database_id: db.id(),
                revision: session.data_revision,
            }
        }));
    session.scene.set_terrain_target(Some((SIDE, SIDE, 1.)));
    session.scene.set_assets(&session.assets);
    let model = session.project_json().unwrap();
    let history = (
        session.undo_label().map(str::to_owned),
        session.redo_label().map(str::to_owned),
    );
    let list = {
        let frame = session
            .scene
            .settled_scene_with_optional_database(session.db.as_ref(), &session.project, viewport)
            .unwrap();
        assert!(!frame.stale, "settled scene cannot return an old texture");
        assert!(frame.list.warnings.is_empty(), "{:?}", frame.list.warnings);
        frame.list.clone()
    };
    assert_eq!(session.project_json().unwrap(), model);
    assert_eq!(
        (
            session.undo_label().map(str::to_owned),
            session.redo_label().map(str::to_owned)
        ),
        history
    );
    assert!(
        session
            .terrain_render_status()
            .iter()
            .all(|s| s.stage == TerrainRenderStage::Ready
                && s.available_quality == Some(TerrainQuality::Final))
    );
    (list, viewport)
}
fn images(group: &Group) -> Vec<&ImageItem> {
    let mut out = Vec::new();
    for item in &group.items {
        match item {
            Item::Group(group) => out.extend(images(group)),
            Item::Image(image) => out.push(image),
            _ => (),
        }
    }
    out
}
fn pixel(bytes: &[u8], x: u32, y: u32) -> [u8; 4] {
    let i = ((y * SIDE + x) * 4) as usize;
    bytes[i..i + 4].try_into().unwrap()
}
fn output_pixel(viewport: Viewport, code: u32, column: f64, row: f64) -> [u32; 2] {
    let [x, y] = projected(code, column, row);
    // Explicit independent north-up mapping to an integer output pixel.
    let scale = SIDE as f64 / viewport.extent.width();
    let x = ((x - viewport.extent.min_x) * scale).floor() as u32;
    let y = ((viewport.extent.max_y - y) * scale).floor() as u32;
    assert!(
        x < SIDE && y < SIDE,
        "EPSG:{code} source ({column}, {row}) maps outside output: ({x}, {y})"
    );
    [x, y]
}
fn at(bytes: &[u8], viewport: Viewport, code: u32, column: f64, row: f64) -> [u8; 4] {
    let [x, y] = output_pixel(viewport, code, column, row);
    pixel(bytes, x, y)
}
#[track_caller]
fn assert_at(
    stage: &str,
    bytes: &[u8],
    viewport: Viewport,
    code: u32,
    probe: [f64; 2],
    expected: [u8; 4],
    tolerance: u8,
) {
    let [x, y] = output_pixel(viewport, code, probe[0], probe[1]);
    let actual = pixel(bytes, x, y);
    assert!(
        actual
            .into_iter()
            .zip(expected)
            .all(|(a, e)| a.abs_diff(e) <= tolerance),
        "{stage}: EPSG:{code}, source pixel {probe:?}, output ({x}, {y}), map {:?}, extent {:?}: actual {actual:?}, expected {expected:?} ±{tolerance}",
        projected(code, probe[0], probe[1]),
        viewport.extent
    );
}
#[track_caller]
fn close(actual: [u8; 4], expected: [u8; 4], tolerance: u8) {
    assert!(
        actual
            .into_iter()
            .zip(expected)
            .all(|(a, e)| a.abs_diff(e) <= tolerance),
        "actual {actual:?}, expected {expected:?} ±{tolerance}"
    );
}

#[test]
fn managed_zero_dem_without_database_reaches_leased_image_and_cpu_pixels() {
    let (mut session, _) = setup(0.5);
    let (list, viewport) = scene(&mut session, 2056);
    assert!(session.db.is_none());
    let drawn = images(&list.root);
    assert_eq!(drawn.len(), 1);
    let image = drawn[0];
    assert_eq!((image.width, image.height), (SIDE, SIDE));
    assert_eq!(image.dest, [0., 0., 64., 64.]);
    assert!(image.rgba.has_owner());
    assert_eq!(pixel(&image.rgba, 8, 32), [255, 0, 0, 128]);
    assert_eq!(pixel(&image.rgba, 48, 12), [0, 0, 0, 0]);
    let transparent = render_rgba(&list, SIDE, SIDE, None).unwrap();
    close(
        at(&transparent, viewport, 2056, 8.5, 32.5),
        [255, 0, 0, 128],
        1,
    );
    assert_eq!(at(&transparent, viewport, 2056, 48.5, 12.5), [0; 4]);
    let white = render_rgba(&list, SIDE, SIDE, Some(Color::WHITE)).unwrap();
    close(
        at(&white, viewport, 2056, 8.5, 32.5),
        [255, 127, 127, 255],
        1,
    );
    assert_eq!(at(&white, viewport, 2056, 48.5, 12.5), [255; 4]);
}

#[test]
fn all_nodata_managed_dem_finishes_ordinary_scene_and_immutable_export_transparently() {
    // Keep all scheduler/session owners in the watched thread, so a stalled
    // all-invalid job cannot make timeout unwinding block on their destruction.
    let (done, received) = std::sync::mpsc::sync_channel(1);
    let worker = std::thread::spawn(move || {
        use crate::map_export::{
            ExportCommitState, MapExportControl, MapExportFormat, MapExportOptions,
        };
        for all_nodata in [false, true] {
            // Valid zero is the positive control: the same graph must produce
            // red half-alpha terrain. A skipped layer/empty map cannot pass it.
            let (mut session, _) = setup_with_nodata(0.5, all_nodata);
            let (list, viewport) = scene(&mut session, 2056);
            assert_eq!(session.project.layers.len(), 1);
            assert!(session.db.is_none());
            assert_eq!(session.terrain_render_status().len(), 1);
            let drawn = images(&list.root);
            assert_eq!(drawn.len(), 1, "all-invalid work still finishes an image");
            let image = drawn[0];
            assert_eq!((image.width, image.height), (SIDE, SIDE));
            assert!(image.rgba.has_owner());
            let canvas = render_rgba(&list, SIDE, SIDE, None).unwrap();
            if all_nodata {
                assert!(image.rgba.iter().all(|&v| v == 0));
                assert!(canvas.iter().all(|&v| v == 0));
                let white = render_rgba(&list, SIDE, SIDE, Some(Color::WHITE)).unwrap();
                assert!(white.iter().all(|&v| v == 255));
            } else {
                assert_eq!(pixel(&image.rgba, 8, 32), [255, 0, 0, 128]);
                close(pixel(&canvas, 8, 32), [255, 0, 0, 128], 1);
            }
            let before = session.project_json().unwrap();
            let history = (
                session.undo_label().map(str::to_owned),
                session.redo_label().map(str::to_owned),
            );
            let control =
                MapExportControl::from_terrain(TerrainReadControl::new(128 << 20).unwrap());
            let export = session
                .finish_map_export(
                    session
                        .capture_map_export(
                            MapExportOptions {
                                size: crate::ExportSize::Pixels {
                                    width: SIDE,
                                    height: SIDE,
                                    dpi: 72.,
                                },
                                extent: Some(viewport.extent),
                                format: MapExportFormat::Raster {
                                    format: crate::RasterFormat::Png,
                                    bits: 8,
                                    background: None,
                                    world_file: false,
                                },
                                terrain_layer: None,
                            },
                            &control,
                        )
                        .unwrap()
                        .prepare()
                        .unwrap(),
                )
                .unwrap();
            let directory = tempfile::tempdir().unwrap();
            let path = directory.path().join("ordinary-map.png");
            let result = export.run(&path, &mut |_| true);
            assert_eq!(
                result.publication.state,
                ExportCommitState::Committed,
                "{:?}",
                result.publication.diagnostic
            );
            assert!(!result.cancelled);
            let mut reader =
                png::Decoder::new(std::io::BufReader::new(std::fs::File::open(path).unwrap()))
                    .read_info()
                    .unwrap();
            let mut pixels = vec![0; reader.output_buffer_size().unwrap()];
            let info = reader.next_frame(&mut pixels).unwrap();
            assert_eq!((info.width, info.height), (SIDE, SIDE));
            assert_eq!(info.color_type, png::ColorType::Rgba);
            pixels.truncate(info.buffer_size());
            assert_eq!(pixels.len(), (SIDE * SIDE * 4) as usize);
            if all_nodata {
                assert!(pixels.iter().all(|&v| v == 0));
            } else {
                close(pixel(&pixels, 8, 32), [255, 0, 0, 128], 1);
            }
            assert_eq!(session.project_json().unwrap(), before);
            assert_eq!(
                (
                    session.undo_label().map(str::to_owned),
                    session.redo_label().map(str::to_owned)
                ),
                history
            );
            drop(result);
            assert_eq!(control.terrain().used_bytes(), 0);
        }
        done.send(()).unwrap();
    });
    received
        .recv_timeout(std::time::Duration::from_secs(30))
        .expect("ordinary all-nodata scene/export must finish without a stuck pending job");
    worker.join().unwrap();
}

#[test]
fn prepared_vector_mask_and_overlay_share_world_alignment_and_layer_opacity_in_two_crs() {
    let (mut session, terrain) = setup(1.);
    let overlay = add_mask_and_overlay(&mut session, terrain);
    for code in [2056, 3857] {
        let (list, viewport) = scene(&mut session, code);
        let groups: Vec<_> = list
            .root
            .items
            .iter()
            .filter_map(|item| match item {
                Item::Group(group) => group.id.as_deref(),
                _ => None,
            })
            .collect();
        let lower = groups
            .iter()
            .position(|id| *id == terrain.to_string())
            .unwrap();
        let upper = groups
            .iter()
            .position(|id| *id == overlay.to_string())
            .unwrap();
        assert!(lower < upper);
        let drawn = images(&list.root);
        assert_eq!(drawn.len(), 1);
        let raw = &drawn[0].rgba;
        assert_at(
            "raw center",
            raw,
            viewport,
            code,
            [32.5, 32.5],
            [0, 255, 0, 255],
            1,
        );
        assert_at(
            "raw outside mask",
            raw,
            viewport,
            code,
            [12.5, 32.5],
            [255, 0, 0, 255],
            1,
        );
        assert_at(
            "raw inside mask",
            raw,
            viewport,
            code,
            [19.5, 32.5],
            [0, 255, 0, 255],
            1,
        );
        let cpu = render_rgba(&list, SIDE, SIDE, Some(Color::WHITE)).unwrap();
        // Half-opacity green terrain over white, then half-opacity blue vector.
        assert_at(
            "CPU center",
            &cpu,
            viewport,
            code,
            [32.5, 32.5],
            [64, 128, 192, 255],
            2,
        );
        assert_at(
            "CPU inside mask",
            &cpu,
            viewport,
            code,
            [19.5, 32.5],
            [64, 128, 192, 255],
            2,
        );
        assert_at(
            "CPU outside mask",
            &cpu,
            viewport,
            code,
            [12.5, 32.5],
            [255, 128, 128, 255],
            2,
        );
        assert_at(
            "CPU nodata hole",
            &cpu,
            viewport,
            code,
            [48.5, 12.5],
            [255; 4],
            0,
        );
        if code == 2056 {
            // At identity scale each output centre is exactly one source centre.
            // Adjacent-cell probes forbid a one-pixel mask/vector offset from
            // hiding behind the wider interior probes used for reprojection.
            for column in [15.5, 48.5] {
                assert_at(
                    "raw outside exact edge",
                    raw,
                    viewport,
                    code,
                    [column, 32.5],
                    [255, 0, 0, 255],
                    0,
                );
                assert_at(
                    "CPU outside exact edge",
                    &cpu,
                    viewport,
                    code,
                    [column, 32.5],
                    [255, 128, 128, 255],
                    2,
                );
            }
            for column in [16.5, 47.5] {
                assert_at(
                    "raw inside exact edge",
                    raw,
                    viewport,
                    code,
                    [column, 32.5],
                    [0, 255, 0, 255],
                    0,
                );
                assert_at(
                    "CPU inside exact edge",
                    &cpu,
                    viewport,
                    code,
                    [column, 32.5],
                    [64, 128, 192, 255],
                    2,
                );
            }
        }
    }
}

#[test]
fn actual_metal_consumes_the_same_prepared_scene_as_cpu_and_session_canvas() {
    let Some(gpu) = Offscreen::for_test("terrain_scene_native_cpu_metal") else {
        return;
    };
    let (mut session, terrain) = setup(1.);
    add_mask_and_overlay(&mut session, terrain);
    for code in [2056, 3857] {
        let (list, viewport) = scene(&mut session, code);
        let cpu = render_rgba(&list, SIDE, SIDE, Some(Color::WHITE)).unwrap();
        let texture = gpu.texture(SIDE, SIDE);
        let target = gpu.target(&texture);
        let mut renderer = unsafe { MetalRenderer::new(target.device, target.queue) }.unwrap();
        unsafe { renderer.render(&target, &list, Some(Color::WHITE), ViewTransform::IDENTITY) }
            .unwrap();
        let metal = gpu.read_rgba(&texture);
        // Identical empty terrain on both backends is not a parity success.
        // Each backend must first satisfy the independent literal-color oracle.
        for (probe, expected) in [
            ([32.5, 32.5], [64, 128, 192, 255]),
            ([19.5, 32.5], [64, 128, 192, 255]),
            ([12.5, 32.5], [255, 128, 128, 255]),
            ([48.5, 12.5], [255; 4]),
        ] {
            assert_at(
                "CPU absolute control",
                &cpu,
                viewport,
                code,
                probe,
                expected,
                2,
            );
            assert_at(
                "Metal absolute control",
                &metal,
                viewport,
                code,
                probe,
                expected,
                2,
            );
        }
        // CPU analytical vector coverage and native 4x MSAA differ at polygon
        // edges. Interior color/alpha controls remain strict, while the existing
        // M1 antialiasing envelope is applied separately to the complete image.
        for (column, row) in [(32.5, 32.5), (19.5, 32.5), (12.5, 32.5), (48.5, 12.5)] {
            assert_at(
                "Metal/CPU parity",
                &metal,
                viewport,
                code,
                [column, row],
                at(&cpu, viewport, code, column, row),
                2,
            );
        }
        let excessive = cpu
            .chunks_exact(4)
            .zip(metal.chunks_exact(4))
            .filter(|(a, b)| a.iter().zip(b.iter()).any(|(a, b)| a.abs_diff(*b) > 40))
            .count();
        assert!(
            excessive <= (SIDE * SIDE / 50) as usize,
            "{code}: {excessive} pixels exceed AA envelope"
        );
        // Also exercise the real Session draw_canvas entry, including optional
        // database state, Final synchronization, target scale and cached IR.
        let canvas = gpu.texture(SIDE, SIDE);
        unsafe { session.draw_canvas(&gpu.target(&canvas), 1., viewport.extent, None, false) }
            .unwrap();
        assert!(session.terrain_render_status().iter().all(|status| {
            status.available_quality == Some(TerrainQuality::Final)
                && status.displayed_quality == Some(TerrainQuality::Final)
        }));
        let canvas = gpu.read_rgba(&canvas);
        for (column, row) in [(32.5, 32.5), (12.5, 32.5), (48.5, 12.5)] {
            assert_at(
                "Session/Metal parity",
                &canvas,
                viewport,
                code,
                [column, row],
                at(&metal, viewport, code, column, row),
                1,
            );
        }
    }
}

#[test]
fn swiss_display_center_is_not_rejected_as_projection_domain() {
    let grid = ProcessingGrid {
        crs: Crs::Epsg { code: 2056 },
        origin: [EAST, NORTH],
        resolution_m: CELL,
        width: SIDE as u64,
        height: SIDE as u64,
    };
    let control = TerrainReadControl::new(128 << 20).unwrap();
    let transform =
        TerrainDisplayTransform::prepare(&grid, &Crs::Epsg { code: 3857 }, &control).unwrap();
    let centre = [32.5, 32.5];
    let pinned = transform.pixel_to_map(centre).unwrap().unwrap();
    let independent = projected(3857, centre[0], centre[1]);
    for (name, map) in [
        ("pinned forward", pinned),
        ("independent GDAL", independent),
    ] {
        let inverse = transform.map_to_pixel(map).unwrap();
        eprintln!(
            "Swiss centre {name}: source={centre:?}, map={map:?}, inverse={inverse:?}, pinned-forward={pinned:?}, independent-forward={independent:?}, operation={}",
            transform.operation().pipeline
        );
        assert!(
            inverse.is_some(),
            "valid interior Swiss centre became transparent: {name}, map={map:?}, operation={}",
            transform.operation().pipeline
        );
    }
}
