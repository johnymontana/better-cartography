use super::*;
use crate::{Session, TerrainSourceOwnership, terrain::*};
use carto_core::{Bbox, Crs, Layer, LayerKind, VectorSource, VectorStyle, terrain::*};
use carto_terrain::TerrainReadControl;
use gdal::{DriverManager, raster::Buffer, spatial_ref::SpatialRef};

fn control() -> MapExportControl {
    MapExportControl::from_terrain(TerrainReadControl::new(256 << 20).unwrap())
}
fn options() -> MapExportOptions {
    MapExportOptions {
        size: crate::ExportSize::Pixels {
            width: 32,
            height: 32,
            dpi: 72.,
        },
        extent: Some(Bbox::new(0., 0., 32., 32.)),
        format: MapExportFormat::Raster {
            format: crate::RasterFormat::Png,
            bits: 8,
            background: None,
            world_file: false,
        },
        terrain_layer: None,
    }
}
pub(super) fn setup(ownership: TerrainSourceOwnership) -> (tempfile::TempDir, Session, String) {
    setup_samples(ownership, vec![1.; 1024])
}
fn setup_samples(
    ownership: TerrainSourceOwnership,
    samples: Vec<f32>,
) -> (tempfile::TempDir, Session, String) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("dem.tif");
    let mut ds = DriverManager::get_driver_by_name("GTiff")
        .unwrap()
        .create_with_band_type::<f32, _>(&path, 32, 32, 1)
        .unwrap();
    ds.set_spatial_ref(&SpatialRef::from_epsg(3857).unwrap())
        .unwrap();
    ds.set_geo_transform(&[0., 1., 0., 32., 0., -1.]).unwrap();
    ds.rasterband(1)
        .unwrap()
        .set_no_data_value(Some(f64::NAN))
        .unwrap();
    ds.rasterband(1)
        .unwrap()
        .write((0, 0), (32, 32), &mut Buffer::new((32, 32), samples))
        .unwrap();
    ds.close().unwrap();
    let mut session = Session::new("export fixture");
    session.project.crs = Crs::Epsg { code: 3857 };
    session.project.view.extent = Bbox::new(0., 0., 32., 32.);
    let mut source = TerrainSourceRequest::linked(path.to_str().unwrap());
    source.vertical_unit = Some(VerticalUnit::Metres);
    let prepared = session
        .snapshot_terrain_import(
            TerrainImportSpec {
                sources: vec![source],
                ownership,
                processing: TerrainGridRequest::SourceExtent {
                    crs: Crs::Epsg { code: 3857 },
                    resolution_m: 1.,
                },
                preprocessing: initial_preprocessing(),
                map_scale_denominator: 25_000.,
                pipeline: None,
                parent: None,
                index: None,
            },
            control().terrain().clone(),
        )
        .unwrap()
        .prepare()
        .unwrap();
    let id = session
        .commit_terrain_import(prepared, "Relief")
        .unwrap()
        .id;
    (dir, session, id)
}
fn job(session: &Session, control: &MapExportControl) -> MapExportJob {
    session
        .finish_map_export(
            session
                .capture_map_export(options(), control)
                .unwrap()
                .prepare()
                .unwrap(),
        )
        .unwrap()
}
fn png(path: &std::path::Path) -> Vec<u8> {
    let mut reader = png::Decoder::new(std::io::BufReader::new(std::fs::File::open(path).unwrap()))
        .read_info()
        .unwrap();
    let mut output = vec![0; reader.output_buffer_size().unwrap()];
    let info = reader.next_frame(&mut output).unwrap();
    output.truncate(info.buffer_size());
    output
}

#[test]
fn disk_full_during_png_encoding_preserves_existing_outputs_and_history() {
    let mut random = 19u32;
    let samples = (0..1024)
        .map(|_| {
            random = random.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            (random >> 8) as f32 / (1u32 << 24) as f32
        })
        .collect();
    let (dir, session, id) = setup_samples(TerrainSourceOwnership::ManagedCopy, samples);
    let path = dir.path().join("existing.png");
    let world = path.with_extension("pgw");
    let projection = path.with_extension("prj");
    for (file, content) in [
        (&path, b"prior image".as_slice()),
        (&world, b"prior world file".as_slice()),
        (&projection, b"prior projection".as_slice()),
    ] {
        std::fs::write(file, content).unwrap();
    }
    let before_files: std::collections::BTreeSet<_> = std::fs::read_dir(dir.path())
        .unwrap()
        .map(|entry| entry.unwrap().file_name())
        .collect();
    let before = session.project_json().unwrap();
    let undo = session.undo_label().map(str::to_owned);
    let c = control();
    let mut options = options();
    options.terrain_layer = Some(id.parse().unwrap());
    options.size = crate::ExportSize::Pixels {
        width: 1024,
        height: 1024,
        dpi: 300.,
    };
    options.format = MapExportFormat::Raster {
        format: crate::RasterFormat::Png,
        bits: 8,
        background: None,
        world_file: true,
    };
    let export = session
        .finish_map_export(
            session
                .capture_map_export(options, &c)
                .unwrap()
                .prepare()
                .unwrap(),
        )
        .unwrap();
    let fault = super::raster::PngWriteFault::new();
    let mut last_progress = None;
    let result = export.run(&path, &mut |progress| {
        assert!(
            progress.done_rows < progress.total_rows,
            "fault must surface during strip encoding, before finish"
        );
        last_progress = Some(progress);
        fault.arm();
        true
    });
    assert!(
        last_progress.is_some(),
        "at least one real strip was encoded before ENOSPC"
    );
    assert!(
        fault.failed(),
        "the actual PNG output writer must encounter ENOSPC"
    );
    assert_eq!(result.publication.state, ExportCommitState::Uncommitted);
    assert!(!result.cancelled, "an I/O error is not cancellation");
    assert!(result.publication.files.is_empty());
    assert!(result.publication.recovery_directory.is_none());
    assert!(
        result
            .publication
            .diagnostic
            .as_deref()
            .unwrap()
            .contains("No space left")
    );
    assert_eq!(std::fs::read(&path).unwrap(), b"prior image");
    assert_eq!(std::fs::read(world).unwrap(), b"prior world file");
    assert_eq!(std::fs::read(projection).unwrap(), b"prior projection");
    let after_files: std::collections::BTreeSet<_> = std::fs::read_dir(dir.path())
        .unwrap()
        .map(|entry| entry.unwrap().file_name())
        .collect();
    assert_eq!(
        after_files, before_files,
        "partial staging output is removed"
    );
    assert_eq!(session.project_json().unwrap(), before);
    assert_eq!(session.undo_label(), undo.as_deref());
    drop(result);
    assert_eq!(c.terrain().used_bytes(), 0);
}

#[test]
fn map_export_uses_durable_final_and_transient_gesture_does_not_invalidate_capture() {
    let (_dir, mut session, id) = setup(TerrainSourceOwnership::ManagedCopy);
    let token = session.begin_terrain_edit(&id).unwrap();
    session
        .preview_terrain_settings(
            token,
            TerrainSettings {
                map_scale_denominator: 50_000.,
            },
        )
        .unwrap();
    let before = session.project_json().unwrap();
    let undo = session.undo_label().map(str::to_owned);
    let c = control();
    let prepared = session
        .capture_map_export(options(), &c)
        .unwrap()
        .prepare()
        .unwrap();
    session
        .preview_terrain_settings(
            token,
            TerrainSettings {
                map_scale_denominator: 75_000.,
            },
        )
        .unwrap();
    let exported = session.finish_map_export(prepared).unwrap();
    assert_eq!(
        exported.terrain[0].1.document().map_scale_denominator,
        Some(25_000.)
    );
    assert_eq!(exported.terrain[0].1.quality(), TerrainQuality::Final);
    assert_eq!(
        session
            .terrain_preview(token)
            .unwrap()
            .map_scale_denominator,
        Some(75_000.)
    );
    assert_eq!(session.project_json().unwrap(), before);
    assert_eq!(session.undo_label(), undo.as_deref());
    drop(exported);
    assert_eq!(c.terrain().used_bytes(), 0);
}

#[test]
fn map_export_publication_refuses_durable_view_and_overlay_epoch_changes() {
    for mode in 0..3 {
        let (_dir, mut session, id) = setup(TerrainSourceOwnership::ManagedCopy);
        if mode == 2 {
            let db = carto_data::Database::open_in_memory().unwrap();
            db.execute_batch(
                "CREATE TABLE unrelated(value INTEGER); INSERT INTO unrelated VALUES(1)",
            )
            .unwrap();
            session.data.set(db.try_clone().unwrap());
            session.db = Some(db);
        }
        let c = control();
        let prepared = session
            .capture_map_export(options(), &c)
            .unwrap()
            .prepare()
            .unwrap();
        match mode {
            0 => {
                session
                    .set_terrain_settings(
                        &id,
                        TerrainSettings {
                            map_scale_denominator: 50_000.,
                        },
                    )
                    .unwrap();
            }
            1 => session.project.view.extent = Bbox::new(0., 0., 16., 16.),
            _ => {
                session
                    .db
                    .as_ref()
                    .unwrap()
                    .execute_batch("UPDATE unrelated SET value=2")
                    .unwrap();
                session.invalidate_data();
            }
        }
        let before = session.project_json().unwrap();
        let undo = session.undo_label().map(str::to_owned);
        assert!(session.finish_map_export(prepared).is_err());
        assert_eq!(session.project_json().unwrap(), before);
        assert_eq!(session.undo_label(), undo.as_deref());
        assert_eq!(c.terrain().used_bytes(), 0);
    }
}

#[test]
fn map_export_is_immutable_after_close_and_refuses_changed_linked_source() {
    let (dir, mut session, id) = setup(TerrainSourceOwnership::ManagedCopy);
    let c = control();
    let exported = job(&session, &c);
    session
        .set_terrain_settings(
            &id,
            TerrainSettings {
                map_scale_denominator: 50_000.,
            },
        )
        .unwrap();
    session.close_terrain_authoring();
    std::fs::remove_file(dir.path().join("dem.tif")).unwrap();
    drop(session);
    let path = dir.path().join("relief.png");
    let result = exported.run(&path, &mut |_| true);
    assert_eq!(result.publication.state, ExportCommitState::Committed);
    let pixels = png(&path);
    assert!(
        pixels
            .chunks_exact(4)
            .any(|p| p[3] > 0 && p[0] > 0 && p[0] < 255)
    );
    drop(result);
    assert_eq!(c.terrain().used_bytes(), 0);
    let (dir, session, _) = setup(TerrainSourceOwnership::Linked);
    let c = control();
    let exported = job(&session, &c);
    std::fs::write(dir.path().join("dem.tif"), b"source changed").unwrap();
    let path = dir.path().join("old.png");
    std::fs::write(&path, b"existing").unwrap();
    let result = exported.run(&path, &mut |_| true);
    assert_eq!(result.publication.state, ExportCommitState::Uncommitted);
    assert_eq!(std::fs::read(path).unwrap(), b"existing");
    drop(result);
    assert_eq!(c.terrain().used_bytes(), 0);
}

#[test]
fn map_export_cancelled_rows_preserve_target_and_history_and_release_leases() {
    let (dir, session, _) = setup(TerrainSourceOwnership::ManagedCopy);
    let c = control();
    let exported = job(&session, &c);
    let before = session.project_json().unwrap();
    let undo = session.undo_label().map(str::to_owned);
    let path = dir.path().join("old.png");
    std::fs::write(&path, b"existing").unwrap();
    let result = exported.run(&path, &mut |_| false);
    assert_eq!(result.publication.state, ExportCommitState::Uncommitted);
    assert!(result.cancelled);
    assert_eq!(std::fs::read(path).unwrap(), b"existing");
    assert_eq!(session.project_json().unwrap(), before);
    assert_eq!(session.undo_label(), undo.as_deref());
    drop(result);
    assert_eq!(c.terrain().used_bytes(), 0);
}

#[test]
fn map_export_preparation_refuses_cancel_rotation_and_insufficient_budget_without_outputs() {
    let (_dir, mut session, _) = setup(TerrainSourceOwnership::ManagedCopy);
    let c = control();
    c.cancel();
    assert!(session.capture_map_export(options(), &c).is_err());
    session.project.view.rotation_deg = 1.;
    assert!(session.capture_map_export(options(), &control()).is_err());
    session.project.view.rotation_deg = 0.;
    let c = MapExportControl::from_terrain(TerrainReadControl::new(1).unwrap());
    assert!(session.capture_map_export(options(), &c).is_err());
    assert_eq!(c.terrain().used_bytes(), 0);
}

#[test]
fn map_export_svg_stream_retains_vector_order_and_embeds_relief() {
    let (dir, mut session, _) = setup(TerrainSourceOwnership::ManagedCopy);
    let db = carto_data::Database::open_in_memory().unwrap();
    db.execute_batch("CREATE TABLE lakes(rowid BIGINT,geom GEOMETRY('EPSG:3857')); INSERT INTO lakes VALUES(1,ST_GeomFromText('POLYGON((5 5,20 5,20 20,5 20,5 5))'))").unwrap();
    session.data.set(db.try_clone().unwrap());
    session.db = Some(db);
    session.project.layers.push(Layer::new(
        "lake overlay",
        LayerKind::Vector {
            source: VectorSource::Table {
                table: "lakes".into(),
                geometry_column: "geom".into(),
                crs: Crs::Epsg { code: 3857 },
                derived: None,
            },
            style: VectorStyle::default(),
            label_overrides: Default::default(),
        },
    ));
    let mut o = options();
    o.format = MapExportFormat::Svg(crate::SvgExportOptions {
        precision: 3,
        unit: crate::SvgUnit::Mm,
        illustrator: true,
        ..Default::default()
    });
    // A tiny SVG must fit below the former 64 MiB scene + 128 MiB XML
    // upfront allocation. The scene grant and the XML ceiling still apply.
    let c = MapExportControl::from_terrain(TerrainReadControl::new(180 << 20).unwrap());
    let prepared = session
        .capture_map_export(o, &c)
        .unwrap()
        .prepare()
        .unwrap();
    let exported = session.finish_map_export(prepared).unwrap();
    let path = dir.path().join("map.svg");
    let result = exported.run(&path, &mut |_| true);
    assert_eq!(
        result.publication.state,
        ExportCommitState::Committed,
        "{:?}",
        result.publication.diagnostic
    );
    let xml = std::fs::read_to_string(&path).unwrap();
    let parsed = roxmltree::Document::parse(&xml).unwrap();
    assert!(parsed.descendants().any(|n| {
        n.has_tag_name("image")
            && n.attributes()
                .any(|a| a.name() == "href" && a.value().starts_with("data:image/png;base64,"))
    }));
    assert!(parsed.descendants().any(|n| n.has_tag_name("path")));
    assert!(
        xml.find("Relief").unwrap()
            < xml
                .find("lake overlay")
                .or_else(|| xml.find("lake-overlay"))
                .unwrap()
    );
    drop(result);
    assert_eq!(c.terrain().used_bytes(), 0);

    // Cancel after writing the first row of embedded tiles. The writer must
    // release the live XML charges and leave the published SVG untouched.
    let prepared = session
        .capture_map_export(o, &c)
        .unwrap()
        .prepare()
        .unwrap();
    let exported = session.finish_map_export(prepared).unwrap();
    let mut saw_row = false;
    let cancelled = exported.run(&path, &mut |_| {
        saw_row = true;
        false
    });
    assert!(saw_row);
    assert_eq!(cancelled.publication.state, ExportCommitState::Uncommitted);
    drop(cancelled);
    assert_eq!(c.terrain().used_bytes(), 0);
    assert_eq!(std::fs::read_to_string(path).unwrap(), xml);
}

fn constant_tint(session: &mut Session, id: &str) {
    let node = TerrainNode {
        id: TerrainNodeId::new(),
        enabled: true,
        bypass: None,
        operation: TerrainOperation::TintV1 {
            elevation: TerrainInput::OriginalElevation,
            reference_m: 0.,
            stepped: false,
            stops: vec![
                TerrainTintStop {
                    elevation_m: 0.,
                    srgb: [1., 0., 0., 0.5],
                },
                TerrainTintStop {
                    elevation_m: 2.,
                    srgb: [1., 0., 0., 0.5],
                },
            ],
        },
    };
    session
        .set_terrain_pipeline(
            id,
            TerrainPipeline {
                version: PIPELINE_VERSION,
                output: TerrainInput::Node { id: node.id },
                nodes: vec![node],
            },
        )
        .unwrap();
    session.set_layer_opacity(id, 0.5).unwrap();
}
fn fill_image(
    group: &mut carto_core::display_list::Group,
    id: &str,
    image: &carto_core::display_list::ImageItem,
) {
    if group.id.as_deref() == Some(id) {
        group.items = vec![carto_core::display_list::Item::Image(image.clone())];
        return;
    }
    for item in &mut group.items {
        if let carto_core::display_list::Item::Group(g) = item {
            fill_image(g, id, image);
        }
    }
}
fn svg_rgba(path: &std::path::Path, width: u32, height: u32) -> Vec<u8> {
    let bytes = std::fs::read(path).unwrap();
    let tree = resvg::usvg::Tree::from_data(&bytes, &resvg::usvg::Options::default()).unwrap();
    let mut pixmap = resvg::tiny_skia::Pixmap::new(width, height).unwrap();
    resvg::render(
        &tree,
        resvg::tiny_skia::Transform::from_scale(
            width as f32 / tree.size().width(),
            height as f32 / tree.size().height(),
        ),
        &mut pixmap.as_mut(),
    );
    pixmap
        .data()
        .chunks_exact(4)
        .flat_map(|p| {
            let a = u32::from(p[3]);
            if a == 0 {
                [0; 4]
            } else {
                [
                    (u32::from(p[0]) * 255 + a / 2)
                        .checked_div(a)
                        .unwrap()
                        .min(255) as u8,
                    (u32::from(p[1]) * 255 + a / 2)
                        .checked_div(a)
                        .unwrap()
                        .min(255) as u8,
                    (u32::from(p[2]) * 255 + a / 2)
                        .checked_div(a)
                        .unwrap()
                        .min(255) as u8,
                    p[3],
                ]
            }
        })
        .collect()
}

#[test]
fn map_export_streamed_tiles_match_full_ir_and_independent_svg_without_alpha_seams() {
    use carto_terrain::executor::{Backend, TerrainExecutor};
    let mut samples = vec![1.; 1024];
    // A real source-nodata hole, off the literal centre control, exercises
    // transparent coverage independently of image/tile edge admission.
    for y in 8..12 {
        for x in 8..12 {
            samples[y * 32 + x] = f32::NAN;
        }
    }
    let (directory, mut session, id) = setup_samples(TerrainSourceOwnership::ManagedCopy, samples);
    constant_tint(&mut session, &id);
    let before = session.project_json().unwrap();
    let undo = session.undo_label().map(str::to_owned);
    let c = MapExportControl::from_terrain(TerrainReadControl::new(512 << 20).unwrap());
    let mut options = options();
    options.size = crate::ExportSize::Pixels {
        width: 513,
        height: 517,
        dpi: 72.,
    };
    let mut job = session
        .finish_map_export(
            session
                .capture_map_export(options, &c)
                .unwrap()
                .prepare()
                .unwrap(),
        )
        .unwrap();
    let grid = job.layout.grid(0, 0, 513, 517).unwrap();
    let mut executor = TerrainExecutor::new(Backend::Cpu, 0);
    let full = job.terrain[0]
        .1
        .render(&mut executor, grid, c.terrain())
        .unwrap();
    let mut reference = job.scene.clone();
    fill_image(
        &mut reference.root,
        &id,
        &carto_core::display_list::ImageItem {
            width: 513,
            height: 517,
            rgba: full.pixels,
            dest: grid.dest.map(|v| v as f32),
        },
    );
    let expected = carto_render::render_rgba(&reference, 513, 517, None).unwrap();
    drop(full.stats);
    drop(reference);
    drop(executor);
    let path = directory.path().join("tiles.png");
    let result = job.run(&path, &mut |_| true);
    assert_eq!(
        result.publication.state,
        ExportCommitState::Committed,
        "{:?}",
        result.publication.diagnostic
    );
    drop(result);
    let raster = png(&path);
    assert_eq!(
        raster, expected,
        "same IR backend, absolute lattice and disjoint clips must be bit identical"
    );
    for x in [254, 255, 256, 257, 510, 511, 512] {
        for y in [255, 256, 257, 510, 511, 512] {
            let at = (y * 513 + x) * 4;
            assert_eq!(
                &raster[at..at + 4],
                &expected[at..at + 4],
                "tile seam {x},{y}"
            );
        }
    }
    assert_eq!(
        &raster[(258 * 513 + 256) * 4..(258 * 513 + 256) * 4 + 4],
        &[255, 0, 0, 64],
        "tint alpha and layer alpha each applied once"
    );
    assert!(raster.chunks_exact(4).any(|p| p[3] == 0));
    assert!(
        raster
            .chunks_exact(4)
            .filter(|p| p[3] > 0)
            .all(|p| p[0] == 255 && p[1] == 0 && p[2] == 0),
        "transparent edges never introduce dark color fringes"
    );
    options.format = MapExportFormat::Svg(crate::SvgExportOptions {
        precision: 6,
        unit: crate::SvgUnit::Pt,
        ..Default::default()
    });
    let job = session
        .finish_map_export(
            session
                .capture_map_export(options, &c)
                .unwrap()
                .prepare()
                .unwrap(),
        )
        .unwrap();
    let svg = directory.path().join("tiles.svg");
    let result = job.run(&svg, &mut |_| true);
    assert_eq!(
        result.publication.state,
        ExportCommitState::Committed,
        "{:?}",
        result.publication.diagnostic
    );
    drop(result);
    let independent = svg_rgba(&svg, 513, 517);
    let premultiplied = |p: &[u8]| {
        let alpha = u16::from(p[3]);
        [
            (u16::from(p[0]) * alpha + 127) / 255,
            (u16::from(p[1]) * alpha + 127) / 255,
            (u16::from(p[2]) * alpha + 127) / 255,
            alpha,
        ]
    };
    // Two independent 8-bit compositors may round alpha by one code. Compare
    // the contribution to a background: unpremultiplied RGB is undefined at
    // alpha zero and can jump from 0 to255 when alpha rounds from0 to1.
    // The tolerance remains one code in each premultiplied channel and alpha;
    // the literal interior alpha and same-backend seam gates remain exact.
    for (i, (a, b)) in raster
        .chunks_exact(4)
        .zip(independent.chunks_exact(4))
        .enumerate()
    {
        assert!(
            premultiplied(a)
                .iter()
                .zip(premultiplied(b))
                .all(|(a, b)| a.abs_diff(b) <= 1),
            "independent SVG premultiplied pixel {},{}: {a:?} vs {b:?}",
            i % 513,
            i / 513
        );
    }
    assert_eq!(session.project_json().unwrap(), before);
    assert_eq!(session.undo_label(), undo.as_deref());
    assert_eq!(c.terrain().used_bytes(), 0);
}

#[test]
fn output_terrain_settings_match_final_export_artifacts_and_georeferencing() {
    use crate::capabilities::conformance::invoke_approved;
    use crate::{InvokeRequest, Outcome};
    use serde_json::json;
    let (dir, mut session, id) = setup(TerrainSourceOwnership::ManagedCopy);
    let before = session.project_json().unwrap();
    let undo = session.undo_label().map(str::to_owned);
    for (i, (format, bits, compression)) in [
        ("png", 8, "lzw"),
        ("tiff", 8, "deflate"),
        ("tiff", 16, "none"),
        ("jpeg", 8, "lzw"),
    ]
    .into_iter()
    .enumerate()
    {
        let ext = match format {
            "tiff" => "tif",
            "jpeg" => "jpg",
            _ => "png",
        };
        let path = dir.path().join(format!("agent-{i}.{ext}"));
        let direct = dir.path().join(format!("native-{i}.{ext}"));
        let mut args = json!({"path":path,"format":format,"page_width":25.4,"page_height":12.7,"dpi":150.,"extent_mode":"custom","extent":Bbox::new(0.,0.,32.,32.),"terrain_layer":id,"transparent":format!="jpeg","world_file":true});
        if format == "tiff" {
            args["bits"] = json!(bits);
            args["compression"] = json!(compression);
        }
        if format == "jpeg" {
            args["quality"] = json!(87);
        }
        let mut parsed = crate::capabilities::registry::Arguments::new(
            args.as_object().unwrap().clone(),
            crate::capabilities::registry::Registry::PRODUCTION,
        );
        let plan = crate::capabilities::output_options(&mut parsed, "export.raster.run").unwrap();
        let c = control();
        let expected = session
            .finish_map_export(
                session
                    .capture_map_export(plan.options, &c)
                    .unwrap()
                    .prepare()
                    .unwrap(),
            )
            .unwrap()
            .run(&direct, &mut |_| true);
        assert_eq!(expected.publication.state, ExportCommitState::Committed);
        let outcome = invoke_approved(
            &mut session,
            InvokeRequest::new("export.raster.run", args)
                .with_idempotency_key(Some(format!("terrain-{i}"))),
        );
        let Outcome::Success { result, .. } = outcome else {
            panic!("{}", outcome.to_json())
        };
        assert_eq!(result["commit_state"], "committed");
        assert_eq!(result["terrain_color_bits"], 8);
        assert_eq!(result["width"], 150);
        assert_eq!(result["height"], 75);
        let actual = gdal::Dataset::open(&path).unwrap();
        let native = gdal::Dataset::open(&direct).unwrap();
        assert_eq!(
            actual.geo_transform().unwrap(),
            native.geo_transform().unwrap()
        );
        assert_eq!(actual.projection(), native.projection());
        assert_eq!(
            actual.rasterband(1).unwrap().band_type(),
            native.rasterband(1).unwrap().band_type()
        );
        for band in 1..=actual.raster_count() {
            assert_eq!(
                actual
                    .rasterband(band)
                    .unwrap()
                    .read_as::<u16>((0, 0), (150, 75), (150, 75), None)
                    .unwrap()
                    .data(),
                native
                    .rasterband(band)
                    .unwrap()
                    .read_as::<u16>((0, 0), (150, 75), (150, 75), None)
                    .unwrap()
                    .data()
            );
        }
        let timing = session.invoke(InvokeRequest::new(
            "export.timing.get",
            json!({"job_id":result["job_id"]}),
        ));
        assert!(matches!(timing,Outcome::Success{result,..} if result.is_object()));
    }
    for (i, linked) in [false, true].into_iter().enumerate() {
        let folder = dir.path().join(format!("svg-agent-{i}"));
        let native_folder = dir.path().join(format!("svg-native-{i}"));
        std::fs::create_dir(&folder).unwrap();
        std::fs::create_dir(&native_folder).unwrap();
        let args = json!({"path":folder.join("map.svg"),"page_width":25.4,"page_height":12.7,"dpi":150.,"extent_mode":"custom","extent":Bbox::new(0.,0.,32.,32.),"terrain_layer":id,"precision":4,"size_attribute_unit":"mm","illustrator":true,"link_images":linked,"outline_text":true});
        let mut parsed = crate::capabilities::registry::Arguments::new(
            args.as_object().unwrap().clone(),
            crate::capabilities::registry::Registry::PRODUCTION,
        );
        let plan = crate::capabilities::output_options(&mut parsed, "export.svg.run").unwrap();
        let c = control();
        let native = session
            .finish_map_export(
                session
                    .capture_map_export(plan.options, &c)
                    .unwrap()
                    .prepare()
                    .unwrap(),
            )
            .unwrap()
            .run(&native_folder.join("map.svg"), &mut |_| true);
        assert_eq!(native.publication.state, ExportCommitState::Committed);
        let outcome = invoke_approved(&mut session, InvokeRequest::new("export.svg.run", args));
        assert!(outcome.is_ok(), "{}", outcome.to_json());
        let mut actual_svg = std::fs::read_to_string(folder.join("map.svg")).unwrap();
        let mut native_svg = std::fs::read_to_string(native_folder.join("map.svg")).unwrap();
        let links = |svg: &str| {
            roxmltree::Document::parse(svg)
                .unwrap()
                .descendants()
                .filter(|node| node.has_tag_name("image"))
                .filter_map(|node| node.attribute(("http://www.w3.org/1999/xlink", "href")))
                .filter(|href| !href.starts_with("data:"))
                .map(str::to_owned)
                .collect::<Vec<_>>()
        };
        let actual_links = links(&actual_svg);
        let native_links = links(&native_svg);
        assert_eq!(actual_links.len(), native_links.len());
        for (i, (actual, native)) in actual_links.iter().zip(&native_links).enumerate() {
            assert_eq!(
                std::fs::read(folder.join(actual)).unwrap(),
                std::fs::read(native_folder.join(native)).unwrap()
            );
            // Staged linked assets deliberately carry a fresh publication
            // generation. Only those filenames differ; XML/settings and actual
            // referenced image bytes must agree.
            actual_svg = actual_svg.replace(actual, &format!("asset-{i}.png"));
            native_svg = native_svg.replace(native, &format!("asset-{i}.png"));
        }
        assert_eq!(actual_svg, native_svg);
        assert_eq!(
            std::fs::read_dir(&folder).unwrap().count(),
            actual_links.len() + 1
        );
    }
    assert_eq!(session.project_json().unwrap(), before);
    assert_eq!(session.undo_label(), undo.as_deref());
}

#[test]
fn output_standalone_local_relief_does_not_require_unrelated_raster_network_authority() {
    use crate::capabilities::conformance::invoke_approved;
    use crate::{InvokeRequest, Outcome};
    use serde_json::json;
    let (dir, mut session, id) = setup(TerrainSourceOwnership::ManagedCopy);
    session.project.layers.push(Layer::raster(
        "Unrelated generic raster",
        carto_core::RasterSource::File {
            path: dir.path().join("never-open-this.vrt"),
            managed: None,
        },
        Default::default(),
    ));
    let path = dir.path().join("standalone.png");
    let args = json!({"path":path,"format":"png","width":32,"height":32,"terrain_layer":id});
    let outcome = invoke_approved(
        &mut session,
        InvokeRequest::new("export.raster.run", args.clone()),
    );
    assert!(outcome.is_ok(), "{}", outcome.to_json());
    assert!(path.is_file());
    let mut all = args;
    all["extent_mode"] = json!("all_layers");
    all["path"] = json!(dir.path().join("all-bounds.png"));
    assert!(
        matches!(invoke_approved(&mut session,InvokeRequest::new("export.raster.run",all)),Outcome::ValidationError{errors} if errors[0].code=="network_authority_required")
    );
}

#[test]
fn output_local_terrain_worker_refuses_changed_nested_vrt_before_any_connection() {
    use crate::{InvokeRequest, Outcome, PreparedInvocation};
    use serde_json::json;
    let (dir, mut session, _) = setup(TerrainSourceOwnership::Linked);
    let nested = dir.path().join("nested.vrt");
    let root = dir.path().join("root.vrt");
    let write_vrt = |path: &std::path::Path, child: &str| {
        std::fs::write(
            path,
            format!(
                r#"<VRTDataset rasterXSize="32" rasterYSize="32">
<SRS>EPSG:3857</SRS><GeoTransform>0,1,0,32,0,-1</GeoTransform>
<VRTRasterBand dataType="Float32" band="1"><SimpleSource>
<SourceFilename relativeToVRT="0">{child}</SourceFilename><SourceBand>1</SourceBand>
</SimpleSource></VRTRasterBand></VRTDataset>"#
            ),
        )
        .unwrap();
    };
    write_vrt(&nested, dir.path().join("dem.tif").to_str().unwrap());
    write_vrt(&root, nested.to_str().unwrap());
    let mut source = TerrainSourceRequest::linked(root.to_str().unwrap());
    source.vertical_unit = Some(VerticalUnit::Metres);
    let imported = session
        .snapshot_terrain_import(
            TerrainImportSpec {
                sources: vec![source],
                ownership: TerrainSourceOwnership::Linked,
                processing: TerrainGridRequest::SourceExtent {
                    crs: Crs::Epsg { code: 3857 },
                    resolution_m: 1.,
                },
                preprocessing: initial_preprocessing(),
                map_scale_denominator: 25_000.,
                pipeline: None,
                parent: None,
                index: None,
            },
            control().terrain().clone(),
        )
        .unwrap()
        .prepare()
        .unwrap();
    let id = session
        .commit_terrain_import(imported, "Linked descriptor")
        .unwrap()
        .id;
    let path = dir.path().join("retained.png");
    std::fs::write(&path, b"prior output").unwrap();
    let request = InvokeRequest::new(
        "export.raster.run",
        json!({"path":path,"format":"png","width":32,"height":32,"terrain_layer":id}),
    );
    let Outcome::NeedsApproval { approval_id, .. } = session.invoke(request.clone()) else {
        panic!("file approval")
    };
    session.grant_approval(&approval_id).unwrap();
    let PreparedInvocation::Output(invocation) = session.prepare_invocation(InvokeRequest {
        approval_id: Some(approval_id),
        ..request
    }) else {
        panic!("local output capture")
    };
    // The captured root and saved manifest still describe local dependencies.
    // Replace only its nested descriptor after capture, before worker traversal.
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    listener.set_nonblocking(true).unwrap();
    // Capture both local-authority paths while the descriptor is still local.
    // Mutating it afterward tests each worker's retained resolver independently
    // of the now-shared preflight validator.
    let PreparedInvocation::Preview(preview) = session.prepare_invocation(InvokeRequest::new(
        "render.png.render",
        json!({"width":32,"height":32}),
    )) else {
        panic!("local preview capture")
    };
    write_vrt(
        &nested,
        &format!(
            "/vsicurl/https://{}/dem.tif",
            listener.local_addr().unwrap()
        ),
    );
    let outcome = invocation
        .prepare()
        .err()
        .expect("local resolver must reject remote child");
    assert!(
        outcome
            .to_json()
            .contains(&carto_terrain::TerrainReadError::NetworkRequired.to_string()),
        "{}",
        outcome.to_json()
    );
    assert!(matches!(listener.accept(),Err(error) if error.kind()==std::io::ErrorKind::WouldBlock));
    assert_eq!(std::fs::read(&path).unwrap(), b"prior output");
    let record = session
        .jobs()
        .list()
        .into_iter()
        .find(|job| job.operation_id.as_deref() == Some("export.raster.run"))
        .unwrap();
    assert_eq!(record.state, crate::JobState::Failed);
    // The same retained worker authority applies to read-only preview capture.
    let outcome = preview
        .prepare()
        .err()
        .expect("preview rejects remote child");
    assert!(
        outcome
            .to_json()
            .contains(&carto_terrain::TerrainReadError::NetworkRequired.to_string()),
        "{}",
        outcome.to_json()
    );
    assert!(matches!(listener.accept(),Err(error) if error.kind()==std::io::ErrorKind::WouldBlock));
}
