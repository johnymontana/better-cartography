//! Independent file-reader checks of the physical page and map pixel lattice.
//! Blank maps deliberately isolate metadata from terrain/provider arithmetic.
use super::*;
use crate::{ExportSize, RasterFormat, Session, SvgExportOptions, SvgUnit};
use carto_core::{Bbox, Crs};
use carto_data::TiffCompression;
use carto_terrain::TerrainReadControl;
use gdal::{Dataset, Metadata, spatial_ref::SpatialRef};
use std::{io::BufReader, path::Path};

#[derive(Clone, Copy)]
struct Page {
    mm: [f64; 2],
    dpi: f64,
    pixels: [u32; 2],
    pixels_per_metre: u32,
}

const PAGES: [Page; 4] = [
    Page {
        mm: [100., 50.],
        dpi: 150.,
        pixels: [591, 295],
        pixels_per_metre: 5906,
    },
    Page {
        mm: [100., 50.],
        dpi: 300.,
        pixels: [1181, 591],
        pixels_per_metre: 11811,
    },
    Page {
        mm: [100., 50.],
        dpi: 600.,
        pixels: [2362, 1181],
        pixels_per_metre: 23622,
    },
    Page {
        mm: [100.3, 49.7],
        dpi: 300.25,
        pixels: [1186, 587],
        pixels_per_metre: 11821,
    },
];

fn requested_extent() -> Bbox {
    Bbox::new(2_600_000.125, 1_100_000.375, 2_602_000.125, 1_101_000.375)
}

fn session() -> Session {
    let mut session = Session::new("Independent export metadata");
    session.project.crs = Crs::Epsg { code: 2056 };
    session.project.view.extent = requested_extent();
    assert!(session.db.is_none());
    session
}

fn control() -> MapExportControl {
    MapExportControl::from_terrain(TerrainReadControl::new(256 << 20).unwrap())
}

fn options(page: Page, format: MapExportFormat) -> MapExportOptions {
    MapExportOptions {
        size: ExportSize::Page {
            width_mm: page.mm[0],
            height_mm: page.mm[1],
            dpi: page.dpi,
        },
        extent: Some(requested_extent()),
        format,
        terrain_layer: None,
    }
}

fn raster(format: RasterFormat, bits: u8) -> MapExportFormat {
    MapExportFormat::Raster {
        format,
        bits,
        background: None,
        world_file: true,
    }
}

fn prepared(
    session: &Session,
    options: MapExportOptions,
    control: &MapExportControl,
) -> MapExportJob {
    let captured = session.capture_map_export(options, control).unwrap();
    session
        .finish_map_export(captured.prepare().unwrap())
        .unwrap()
}

fn committed(
    session: &Session,
    page: Page,
    format: MapExportFormat,
    path: &Path,
) -> MapExportResult {
    let before = session.project_json().unwrap();
    let undo = session.undo_label().map(str::to_owned);
    let control = control();
    let result = prepared(session, options(page, format), &control).run(path, &mut |_| true);
    assert_eq!(
        result.publication.state,
        ExportCommitState::Committed,
        "{:?}",
        result.publication.diagnostic
    );
    assert!(!result.cancelled);
    assert_eq!([result.layout.width, result.layout.height], page.pixels);
    assert_eq!(session.project_json().unwrap(), before);
    assert_eq!(session.undo_label(), undo.as_deref());
    assert_eq!(
        control.terrain().used_bytes(),
        result
            .publication
            ._leases
            .iter()
            .map(|lease| lease.bytes())
            .sum::<u64>(),
        "only returned publication metadata remains retained"
    );
    result
}

fn close(actual: f64, expected: f64, tolerance: f64) {
    assert!(
        (actual - expected).abs() <= tolerance,
        "actual={actual:.17}, expected={expected:.17}, tolerance={tolerance}"
    );
}

/// All pages are at least 2:1. The 1000 m requested height therefore stays
/// fixed and the fractional 100.3/49.7 page grows width about its fixed centre.
/// This oracle uses physical page dimensions, never the rounded pixel ratio or
/// ExportLayout's fit/grid/geotransform helpers.
fn expected_edges(page: Page) -> [f64; 4] {
    let half_width = 500. * page.mm[0] / page.mm[1];
    [
        2_601_000.125 - half_width,
        1_100_000.375,
        2_601_000.125 + half_width,
        1_101_000.375,
    ]
}

fn expected_transform(page: Page) -> [f64; 6] {
    let [left, bottom, right, top] = expected_edges(page);
    [
        left,
        (right - left) / f64::from(page.pixels[0]),
        0.,
        top,
        0.,
        -(top - bottom) / f64::from(page.pixels[1]),
    ]
}

fn world_file(path: &Path, page: Page) {
    let values: Vec<f64> = std::fs::read_to_string(path)
        .unwrap()
        .lines()
        .map(|line| line.parse().unwrap())
        .collect();
    assert_eq!(values.len(), 6);
    let expected = expected_transform(page);
    let oracle = [
        expected[1],
        0.,
        0.,
        expected[5],
        expected[0] + expected[1] / 2.,
        expected[3] + expected[5] / 2.,
    ];
    for (actual, expected) in values.iter().zip(oracle) {
        close(*actual, expected, 1e-8);
    }
}

fn projection_file(path: &Path) {
    let text = std::fs::read_to_string(path).unwrap();
    let actual = SpatialRef::from_wkt(&text).unwrap();
    assert_eq!(actual, SpatialRef::from_epsg(2056).unwrap());
}

#[test]
fn png_density_and_world_files_preserve_physical_page_before_pixel_rounding() {
    let directory = tempfile::tempdir().unwrap();
    let session = session();
    for (index, page) in PAGES.into_iter().enumerate() {
        let path = directory.path().join(format!("page-{index}.png"));
        let result = committed(&session, page, raster(RasterFormat::Png, 8), &path);
        let reader = png::Decoder::new(BufReader::new(std::fs::File::open(&path).unwrap()))
            .read_info()
            .unwrap();
        let info = reader.info();
        assert_eq!([info.width, info.height], page.pixels);
        assert_eq!(info.color_type, png::ColorType::Rgba);
        assert_eq!(info.bit_depth, png::BitDepth::Eight);
        let density = info.pixel_dims.expect("PNG must carry pHYs resolution");
        assert_eq!(density.unit, png::Unit::Meter);
        assert_eq!([density.xppu, density.yppu], [page.pixels_per_metre; 2]);
        // pHYs uses integer pixels/metre, so at most half a unit is lost.
        close(f64::from(density.xppu) * 0.0254, page.dpi, 0.0127);
        world_file(&path.with_extension("pgw"), page);
        projection_file(&path.with_extension("prj"));
        let edges = expected_edges(page);
        for (actual, expected) in [
            result.layout.extent.min_x,
            result.layout.extent.min_y,
            result.layout.extent.max_x,
            result.layout.extent.max_y,
        ]
        .into_iter()
        .zip(edges)
        {
            close(actual, expected, 1e-8);
        }
    }
}

#[test]
fn geotiff_has_independent_axis_spacings_corners_centres_crs_and_print_density() {
    let directory = tempfile::tempdir().unwrap();
    let session = session();
    // Test every physical/DPI case at Byte depth and the fractional case at
    // UInt16 too: container precision must not alter coordinates or density.
    for (page, bits) in PAGES
        .into_iter()
        .map(|page| (page, 8))
        .chain([(PAGES[3], 16)])
    {
        let path = directory
            .path()
            .join(format!("page-{}-{bits}.tif", page.dpi));
        committed(
            &session,
            page,
            raster(
                RasterFormat::Tiff {
                    compression: TiffCompression::Deflate,
                },
                bits,
            ),
            &path,
        );
        let dataset = Dataset::open(&path).unwrap();
        assert_eq!(
            dataset.raster_size(),
            (page.pixels[0] as usize, page.pixels[1] as usize)
        );
        assert_eq!(
            dataset.raster_count(),
            4,
            "blank transparent maps retain alpha"
        );
        assert_eq!(dataset.spatial_ref().unwrap().auth_code().unwrap(), 2056);
        let transform = dataset.geo_transform().unwrap();
        for (actual, expected) in transform.into_iter().zip(expected_transform(page)) {
            close(actual, expected, 1e-8);
        }
        if page.dpi != 600. {
            assert_ne!(
                transform[1], -transform[5],
                "rounding must not force square map pixels"
            );
        }
        let [left, bottom, right, top] = expected_edges(page);
        let map = |column: f64, row: f64| {
            [
                transform[0] + column * transform[1] + row * transform[2],
                transform[3] + column * transform[4] + row * transform[5],
            ]
        };
        for (pixel, expected) in [
            ([0., 0.], [left, top]),
            ([f64::from(page.pixels[0]), 0.], [right, top]),
            ([0., f64::from(page.pixels[1])], [left, bottom]),
            (
                [f64::from(page.pixels[0]), f64::from(page.pixels[1])],
                [right, bottom],
            ),
            (
                [0.5, 0.5],
                [
                    left + (right - left) / (2. * f64::from(page.pixels[0])),
                    top - (top - bottom) / (2. * f64::from(page.pixels[1])),
                ],
            ),
            (
                [
                    f64::from(page.pixels[0]) - 0.5,
                    f64::from(page.pixels[1]) - 0.5,
                ],
                [
                    right - (right - left) / (2. * f64::from(page.pixels[0])),
                    bottom + (top - bottom) / (2. * f64::from(page.pixels[1])),
                ],
            ),
        ] {
            for (actual, expected) in map(pixel[0], pixel[1]).into_iter().zip(expected) {
                close(actual, expected, 1e-8);
            }
        }
        for tag in ["TIFFTAG_XRESOLUTION", "TIFFTAG_YRESOLUTION"] {
            close(
                dataset.metadata_item(tag, "").unwrap().parse().unwrap(),
                page.dpi,
                1e-6,
            );
        }
        let unit = dataset.metadata_item("TIFFTAG_RESOLUTIONUNIT", "").unwrap();
        assert_eq!(unit.split_whitespace().next(), Some("2"));
        assert_eq!(
            dataset.rasterband(1).unwrap().band_type().name(),
            if bits == 8 { "Byte" } else { "UInt16" }
        );
        drop(dataset);
        world_file(&path.with_extension("tfw"), page);
        projection_file(&path.with_extension("prj"));
        assert!(
            !path.with_extension("tif.aux.xml").exists(),
            "georeferencing/density must be in the TIFF"
        );
    }
}

#[test]
fn svg_physical_size_and_point_viewbox_are_independent_of_dpi_and_path_precision() {
    let directory = tempfile::tempdir().unwrap();
    let session = session();
    for (index, page) in PAGES.into_iter().enumerate() {
        for (unit, suffix, units_per_inch) in [
            (SvgUnit::Mm, "mm", 25.4),
            (SvgUnit::Pt, "pt", 72.),
            (SvgUnit::Px, "px", 96.),
        ] {
            let path = directory.path().join(format!("page-{index}-{suffix}.svg"));
            committed(
                &session,
                page,
                MapExportFormat::Svg(SvgExportOptions {
                    precision: 0,
                    unit,
                    ..SvgExportOptions::default()
                }),
                &path,
            );
            let text = std::fs::read_to_string(path).unwrap();
            let xml = roxmltree::Document::parse(&text).unwrap();
            let root = xml.root_element();
            assert!(root.has_tag_name("svg"));
            for (attribute, mm) in [("width", page.mm[0]), ("height", page.mm[1])] {
                let declared = root.attribute(attribute).unwrap();
                let number = declared
                    .strip_suffix(suffix)
                    .unwrap()
                    .parse::<f64>()
                    .unwrap();
                close(number, mm / 25.4 * units_per_inch, 1e-10);
            }
            let view_box: Vec<f64> = root
                .attribute("viewBox")
                .unwrap()
                .split_whitespace()
                .map(|part| part.parse().unwrap())
                .collect();
            assert_eq!(view_box.len(), 4);
            for (actual, expected) in
                view_box
                    .into_iter()
                    .zip([0., 0., page.mm[0] / 25.4 * 72., page.mm[1] / 25.4 * 72.])
            {
                close(actual, expected, 1e-10);
            }
        }
    }
}

#[test]
fn cancellation_after_first_encoded_strip_preserves_main_and_georeferencing_files() {
    let session = session();
    for (format, extension, world_extension) in [
        (RasterFormat::Png, "png", "pgw"),
        (
            RasterFormat::Tiff {
                compression: TiffCompression::Deflate,
            },
            "tif",
            "tfw",
        ),
    ] {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join(format!("existing.{extension}"));
        let world = path.with_extension(world_extension);
        let projection = path.with_extension("prj");
        for (file, bytes) in [
            (&path, b"existing image".as_slice()),
            (&world, b"existing pixel centres".as_slice()),
            (&projection, b"existing projection".as_slice()),
        ] {
            std::fs::write(file, bytes).unwrap();
        }
        let before = session.project_json().unwrap();
        let undo = session.undo_label().map(str::to_owned);
        let control = control();
        let job = prepared(&session, options(PAGES[0], raster(format, 8)), &control);
        let mut callbacks = 0;
        let result = job.run(&path, &mut |progress| {
            callbacks += 1;
            assert_eq!(progress.done_rows, 1);
            assert!(
                progress.total_rows > 1,
                "cancel after real partial encoding, before final strip"
            );
            false
        });
        assert_eq!(callbacks, 1);
        assert_eq!(result.publication.state, ExportCommitState::Uncommitted);
        assert!(result.cancelled);
        assert!(result.publication.files.is_empty());
        assert!(result.publication.recovery_directory.is_none());
        assert_eq!(std::fs::read(path).unwrap(), b"existing image");
        assert_eq!(std::fs::read(world).unwrap(), b"existing pixel centres");
        assert_eq!(std::fs::read(projection).unwrap(), b"existing projection");
        assert_eq!(
            std::fs::read_dir(directory.path()).unwrap().count(),
            3,
            "discard all staging output"
        );
        assert_eq!(session.project_json().unwrap(), before);
        assert_eq!(session.undo_label(), undo.as_deref());
        drop(result);
        assert_eq!(control.terrain().used_bytes(), 0);
    }
}
