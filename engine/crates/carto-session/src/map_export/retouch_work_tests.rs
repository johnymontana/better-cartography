//! Whole-job distance admission and immutable-file integrity through the real
//! format writers. Small test-only limits preserve the production algorithms.
use super::*;
use crate::{Session, TerrainSourceOwnership, terrain::*};
use carto_core::{Bbox, Crs, terrain::*};
use carto_terrain::TerrainReadControl;
use gdal::{DriverManager, raster::Buffer, spatial_ref::SpatialRef};
use std::{collections::BTreeSet, path::Path};

fn control() -> MapExportControl {
    MapExportControl::from_terrain(TerrainReadControl::new(512 << 20).unwrap())
}
fn fixture(width: u32, layers: usize) -> (tempfile::TempDir, Session, Vec<String>) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("flat.tif");
    let mut ds = DriverManager::get_driver_by_name("GTiff")
        .unwrap()
        .create_with_band_type::<f32, _>(&path, width as usize, 32, 1)
        .unwrap();
    ds.set_spatial_ref(&SpatialRef::from_epsg(3857).unwrap())
        .unwrap();
    ds.set_geo_transform(&[0., 1., 0., 32., 0., -1.]).unwrap();
    ds.rasterband(1)
        .unwrap()
        .write(
            (0, 0),
            (width as usize, 32),
            &mut Buffer::new((width as usize, 32), vec![0.; width as usize * 32]),
        )
        .unwrap();
    ds.close().unwrap();
    let mut s = Session::new("retouch export work");
    s.project.crs = Crs::Epsg { code: 3857 };
    s.project.view.extent = Bbox::new(0., 0., f64::from(width), 32.);
    let mut ids = Vec::new();
    for i in 0..layers {
        let mut source = TerrainSourceRequest::linked(path.to_str().unwrap());
        source.vertical_unit = Some(VerticalUnit::Metres);
        let prepared = s
            .snapshot_terrain_import(
                TerrainImportSpec {
                    sources: vec![source],
                    ownership: TerrainSourceOwnership::ManagedCopy,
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
        let id = s
            .commit_terrain_import(prepared, "retouched relief")
            .unwrap()
            .id;
        let shade = s
            .terrain_document(&id)
            .unwrap()
            .pipeline
            .nodes
            .iter()
            .find(|n| n.operation.output_type() == TerrainValueType::ScalarShade)
            .unwrap()
            .id;
        let edits = s
            .add_terrain_retouch(
                &id,
                TerrainRetouchKind::Shade,
                Some(TerrainInput::Node { id: shade }),
            )
            .unwrap();
        let token = s.begin_terrain_stroke(&id, edits).unwrap();
        // One distance test per subcell. The hard disk covers the entire
        // source, including valid zero elevations. Different strengths keep
        // the two layers' semantic cache identities distinct.
        let stroke = TerrainStrokeV1 {
            version: RETOUCH_VERSION,
            mode: TerrainBrushMode::Lighten,
            brush: TerrainBrushV1 {
                radius_m: 1_000.,
                hardness: 1.,
                strength: if i == 0 { 1. } else { 0.5 },
            },
            points: vec![
                TerrainEditPoint::from_pixel_corner([f64::from(width) / 2., 16.]).unwrap(),
            ],
        };
        let prepared = s
            .capture_terrain_stroke(token, &stroke, control().terrain())
            .unwrap()
            .prepare()
            .unwrap();
        s.preview_terrain_stroke(prepared).unwrap();
        assert!(s.commit_terrain_stroke(token).unwrap());
        ids.push(id);
    }
    (dir, s, ids)
}
fn options(svg: bool, extent: Bbox, selected: Option<&str>) -> MapExportOptions {
    MapExportOptions {
        size: crate::ExportSize::Pixels {
            width: (extent.max_x - extent.min_x) as u32,
            height: 32,
            dpi: 72.,
        },
        extent: Some(extent),
        terrain_layer: selected.map(|id| id.parse().unwrap()),
        format: if svg {
            MapExportFormat::Svg(crate::SvgExportOptions {
                link_images: true,
                ..Default::default()
            })
        } else {
            MapExportFormat::Raster {
                format: crate::RasterFormat::Png,
                bits: 8,
                background: None,
                world_file: true,
            }
        },
    }
}
fn job(s: &Session, c: &MapExportControl, options: MapExportOptions) -> MapExportJob {
    s.finish_map_export(s.capture_map_export(options, c).unwrap().prepare().unwrap())
        .unwrap()
}
fn files(dir: &Path) -> BTreeSet<std::ffi::OsString> {
    std::fs::read_dir(dir)
        .unwrap()
        .map(|f| f.unwrap().file_name())
        .collect()
}
fn assert_refusal(
    s: &Session,
    c: &MapExportControl,
    job: MapExportJob,
    path: &Path,
    message: &str,
) {
    std::fs::write(path, b"old main").unwrap();
    let world = path.with_extension("pgw");
    let projection = path.with_extension("prj");
    std::fs::write(&world, b"old georeferencing").unwrap();
    std::fs::write(&projection, b"old CRS").unwrap();
    let before_files = files(path.parent().unwrap());
    let before = s.project_json().unwrap();
    let undo = s.undo_label().map(str::to_owned);
    let result = job.run(path, &mut |_| true);
    assert_eq!(result.publication.state, ExportCommitState::Uncommitted);
    assert!(!result.cancelled);
    assert!(
        result
            .publication
            .diagnostic
            .as_deref()
            .unwrap()
            .contains(message),
        "{:?}",
        result.publication.diagnostic
    );
    assert!(result.publication.files.is_empty());
    assert!(result.publication.recovery_directory.is_none());
    assert_eq!(std::fs::read(path).unwrap(), b"old main");
    assert_eq!(std::fs::read(world).unwrap(), b"old georeferencing");
    assert_eq!(std::fs::read(projection).unwrap(), b"old CRS");
    assert_eq!(
        files(path.parent().unwrap()),
        before_files,
        "staged files and SVG companions must be removed"
    );
    assert_eq!(s.project_json().unwrap(), before);
    assert_eq!(s.undo_label(), undo.as_deref());
    drop(result);
    assert_eq!(c.terrain().used_bytes(), 0);
}

#[test]
fn png_and_linked_svg_share_distance_limit_across_layers() {
    let (dir, s, ids) = fixture(32, 2);
    // Each complete layer costs exactly 32*32*16 = 16,384 subcell tests.
    // Either layer alone fits. The combined 32,768 tests must not reset at
    // a new terrain worker, even when upstream elevation/shade is cached.
    let _limit = super::raster::RetouchWorkLimit::new(20_000);
    for svg in [false, true] {
        let ext = if svg { "svg" } else { "png" };
        for (i, id) in ids.iter().enumerate() {
            let c = control();
            let result = job(&s, &c, options(svg, s.project.view.extent, Some(id)))
                .run(&dir.path().join(format!("single-{i}.{ext}")), &mut |_| true);
            assert_eq!(
                result.publication.state,
                ExportCommitState::Committed,
                "{:?}",
                result.publication.diagnostic
            );
            drop(result);
            assert_eq!(c.terrain().used_bytes(), 0);
        }
        let c = control();
        assert_refusal(
            &s,
            &c,
            job(&s, &c, options(svg, s.project.view.extent, None)),
            &dir.path().join(format!("combined.{ext}")),
            "retouch distance work exceeds",
        );
    }
}

#[test]
fn png_and_linked_svg_share_distance_limit_across_output_tiles() {
    let (dir, s, ids) = fixture(600, 1);
    // A 256-pixel output tile (including SVG's one-pixel seam support)
    // touches at most three 128-column source windows. The whole 600-column
    // page costs 307,200 distance tests and cannot fit this 196,608 cap.
    let _limit = super::raster::RetouchWorkLimit::new(3 * 128 * 32 * 16);
    for svg in [false, true] {
        let ext = if svg { "svg" } else { "png" };
        for (i, extent) in [Bbox::new(0., 0., 256., 32.), Bbox::new(344., 0., 600., 32.)]
            .into_iter()
            .enumerate()
        {
            let c = control();
            let result = job(&s, &c, options(svg, extent, Some(&ids[0])))
                .run(&dir.path().join(format!("partial-{i}.{ext}")), &mut |_| {
                    true
                });
            assert_eq!(
                result.publication.state,
                ExportCommitState::Committed,
                "{:?}",
                result.publication.diagnostic
            );
            drop(result);
            assert_eq!(c.terrain().used_bytes(), 0);
        }
        let c = control();
        assert_refusal(
            &s,
            &c,
            job(&s, &c, options(svg, s.project.view.extent, Some(&ids[0]))),
            &dir.path().join(format!("whole.{ext}")),
            "retouch distance work exceeds",
        );
    }
}

#[test]
fn changed_captured_stroke_refuses_export_and_preserves_old_output() {
    let (dir, s, ids) = fixture(32, 1);
    let document = s.terrain_document(&ids[0]).unwrap();
    let layer = &document.retouch[0];
    let chunk = layer
        .resources
        .iter()
        .find(|r| Some(*r) != layer.manifest.as_ref())
        .unwrap();
    let leases = s
        .terrain_assets
        .require(std::slice::from_ref(chunk))
        .unwrap();
    let path = leases[0].path();
    let original = std::fs::read(path).unwrap();
    for svg in [false, true] {
        std::fs::write(path, &original).unwrap();
        let c = control();
        let export = job(&s, &c, options(svg, s.project.view.extent, Some(&ids[0])));
        let mut changed = original.clone();
        let end = changed.len() - 1;
        changed[end] ^= 1;
        std::fs::write(path, changed).unwrap();
        assert_refusal(
            &s,
            &c,
            export,
            &dir.path()
                .join(if svg { "corrupt.svg" } else { "corrupt.png" }),
            "retouch",
        );
    }
}

#[test]
fn stroke_across_source_and_output_seams_matches_png_tiff_and_linked_svg() {
    let (dir, mut s, ids) = fixture(600, 1);
    let document = s.terrain_document(&ids[0]).unwrap();
    let token = s
        .begin_terrain_stroke(&ids[0], document.retouch[0].id)
        .unwrap();
    // The ordered Darken follows full-strength Lighten, making an exact black
    // interior on a white field, with fractional disk coverage at its edge.
    // x=256 is both a source-window and output-tile seam.
    let stroke = TerrainStrokeV1 {
        version: RETOUCH_VERSION,
        mode: TerrainBrushMode::Darken,
        brush: TerrainBrushV1 {
            radius_m: 6.,
            hardness: 1.,
            strength: 1.,
        },
        points: vec![TerrainEditPoint::from_pixel_corner([255.5, 16.5]).unwrap()],
    };
    let prepared = s
        .capture_terrain_stroke(token, &stroke, control().terrain())
        .unwrap()
        .prepare()
        .unwrap();
    s.preview_terrain_stroke(prepared).unwrap();
    assert!(s.commit_terrain_stroke(token).unwrap());
    let extent = s.project.view.extent;
    let png_path = dir.path().join("seam.png");
    let baseline =
        job(&s, &control(), options(false, extent, Some(&ids[0]))).run(&png_path, &mut |_| true);
    assert_eq!(baseline.publication.state, ExportCommitState::Committed);
    let read_bands = |path: &Path| {
        let ds = gdal::Dataset::open(path).unwrap();
        assert_eq!(ds.raster_size(), (600, 32));
        assert_eq!(ds.raster_count(), 4);
        (1..=4)
            .map(|band| {
                ds.rasterband(band)
                    .unwrap()
                    .read_band_as::<u16>()
                    .unwrap()
                    .data()
                    .to_vec()
            })
            .collect::<Vec<_>>()
    };
    let png = read_bands(&png_path);
    for x in [255, 256] {
        assert_eq!(
            [
                png[0][16 * 600 + x],
                png[1][16 * 600 + x],
                png[2][16 * 600 + x],
                png[3][16 * 600 + x]
            ],
            [0, 0, 0, 255]
        );
    }
    for x in [240, 270] {
        assert_eq!(
            [
                png[0][16 * 600 + x],
                png[1][16 * 600 + x],
                png[2][16 * 600 + x],
                png[3][16 * 600 + x]
            ],
            [255; 4]
        );
    }
    assert!(
        png[0].iter().any(|v| *v > 0 && *v < 255),
        "disk must have actual fractional coverage"
    );
    for bits in [8, 16] {
        let mut opts = options(false, extent, Some(&ids[0]));
        opts.format = MapExportFormat::Raster {
            format: crate::RasterFormat::Tiff {
                compression: carto_data::TiffCompression::Deflate,
            },
            bits,
            background: None,
            world_file: true,
        };
        let path = dir.path().join(format!("seam-{bits}.tif"));
        let c = control();
        let result = job(&s, &c, opts).run(&path, &mut |_| true);
        assert_eq!(
            result.publication.state,
            ExportCommitState::Committed,
            "{:?}",
            result.publication.diagnostic
        );
        let ds = gdal::Dataset::open(&path).unwrap();
        assert_eq!(ds.geo_transform().unwrap(), [0., 1., 0., 32., 0., -1.]);
        assert_eq!(ds.spatial_ref().unwrap().auth_code().unwrap(), 3857);
        assert_eq!(ds.rasterband(1).unwrap().block_size(), (256, 256));
        assert_eq!(
            ds.rasterband(1).unwrap().band_type().name(),
            if bits == 16 { "UInt16" } else { "Byte" }
        );
        let tiff = read_bands(&path);
        for (actual, expected) in tiff.iter().flatten().zip(png.iter().flatten()) {
            // The shared IR is RGBA8. UInt16 encoding/compositing may add
            // precision but cannot change the image by more than one code.
            if bits == 8 {
                assert_eq!(actual, expected);
            } else {
                assert!((i32::from(*actual) - i32::from(*expected) * 257).abs() <= 257);
            }
        }
        drop(result);
        assert_eq!(c.terrain().used_bytes(), 0);
    }
    let svg_path = dir.path().join("seam.svg");
    let c = control();
    let result = job(&s, &c, options(true, extent, Some(&ids[0]))).run(&svg_path, &mut |_| true);
    assert_eq!(
        result.publication.state,
        ExportCommitState::Committed,
        "{:?}",
        result.publication.diagnostic
    );
    let text = std::fs::read_to_string(&svg_path).unwrap();
    assert!(
        text.matches("<image").count() >= 3,
        "exercise multiple linked image tiles"
    );
    let tree = resvg::usvg::Tree::from_data(
        text.as_bytes(),
        &resvg::usvg::Options {
            resources_dir: Some(dir.path().to_path_buf()),
            ..Default::default()
        },
    )
    .unwrap();
    let mut image = resvg::tiny_skia::Pixmap::new(600, 32).unwrap();
    resvg::render(
        &tree,
        resvg::tiny_skia::Transform::from_scale(
            600. / tree.size().width(),
            32. / tree.size().height(),
        ),
        &mut image.as_mut(),
    );
    for (i, actual) in image.data().chunks_exact(4).enumerate() {
        let alpha = u32::from(png[3][i]);
        for channel in 0..4 {
            let expected = if channel == 3 {
                alpha
            } else {
                (u32::from(png[channel][i]) * alpha + 127) / 255
            };
            assert!(
                (i32::from(actual[channel]) - expected as i32).abs() <= 1,
                "SVG mismatch at {},{} channel{channel}",
                i % 600,
                i / 600
            );
        }
    }
    drop(result);
    assert_eq!(c.terrain().used_bytes(), 0);
}
