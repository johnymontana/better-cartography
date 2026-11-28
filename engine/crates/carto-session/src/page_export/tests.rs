//! #840's acceptance on the session: #837's rectangle exported at 72, 150,
//! 300 and 600 dpi has the same physical size (pHYs) and position (within
//! #839's 0.01 pt), the SVG is in points and the same at every DPI, a blank
//! page exports its trim box, Cancel leaves no file and a missing page is a
//! structured error.
use std::path::Path;

use carto_core::art::{PT_PER_MM, PageSize};
use carto_testkit::tolerance::{self, Geometry};

use super::*;
use crate::{JobState, PageSpec, RectSpec};

const RED: Color = Color::rgb(0xcc, 0x33, 0x33);

/// A session with an A4 page holding #837's acceptance rectangle, 50 × 30
/// mm at (20 mm, 20 mm), filled red: (session, page id).
fn a4_with_rect(bleed_pt: Option<f64>) -> (Session, String) {
    let mut s = Session::new("Pages");
    let page = s
        .add_page(PageSpec {
            name: None,
            size_pt: PageSize::A4.size_pt(false),
            margins_pt: None,
            bleed_pt,
            index: None,
        })
        .unwrap()
        .id
        .to_string();
    s.add_rect(
        &page,
        RectSpec {
            name: Some("Box".into()),
            at_pt: [20.0 * PT_PER_MM, 20.0 * PT_PER_MM],
            size_pt: [50.0 * PT_PER_MM, 30.0 * PT_PER_MM],
            corner_pt: None,
            fill: Some(RED.into()),
            stroke: None,
            stroke_width_pt: None,
            index: None,
        },
    )
    .unwrap();
    (s, page)
}

fn png(format: PageExportFormat, dpi: f64) -> PageExportOptions {
    PageExportOptions {
        format,
        dpi,
        ..PageExportOptions::default()
    }
}

fn export(s: &Session, page: &str, path: &Path, options: &PageExportOptions) -> PageExport {
    match s
        .export_page(page, path, options, JobRequest::default(), &mut |_| true)
        .unwrap()
    {
        Started::New(export) => export,
        Started::Existing(record) => panic!("existing {record:?}"),
    }
}

struct Decoded {
    width: u32,
    height: u32,
    /// Pixels per metre, from pHYs.
    ppm: u32,
    rgba: Vec<u8>,
}

fn decode(path: &Path) -> Decoded {
    let decoder = png::Decoder::new(std::io::BufReader::new(std::fs::File::open(path).unwrap()));
    let mut reader = decoder.read_info().unwrap();
    let dims = reader.info().pixel_dims.expect("a pHYs chunk");
    assert_eq!(dims.unit, png::Unit::Meter);
    assert_eq!(dims.xppu, dims.yppu);
    let mut buf = vec![0; reader.output_buffer_size().unwrap()];
    let info = reader.next_frame(&mut buf).unwrap();
    let rgba = match info.color_type {
        png::ColorType::Rgb => buf[..info.buffer_size()]
            .chunks_exact(3)
            .flat_map(|p| [p[0], p[1], p[2], 255])
            .collect(),
        png::ColorType::Rgba => buf[..info.buffer_size()].to_vec(),
        other => panic!("{other:?}"),
    };
    Decoded {
        width: info.width,
        height: info.height,
        ppm: dims.xppu,
        rgba,
    }
}

/// How much of pixel (x, y) the red fill covers, from its green channel:
/// 255 on white paper, 0x33 inside the rectangle.
fn coverage(image: &Decoded, x: u32, y: u32) -> f64 {
    let g = f64::from(image.rgba[((y * image.width + x) * 4 + 1) as usize]);
    ((255.0 - g) / (255.0 - 51.0)).clamp(0.0, 1.0)
}

/// The rectangle's edges `[left, top, right, bottom]` in device pixels,
/// measured to a fraction of a pixel: along the row (column) through the
/// rectangle's centre, the coverage summed from the image edge to the
/// centre is how far inside the centre the edge lies.
fn measured_edges_px(image: &Decoded, dpi: f64, centre_pt: [f64; 2]) -> [f64; 4] {
    let px_per_pt = dpi / 72.0;
    let (cx, cy) = (
        (centre_pt[0] * px_per_pt) as u32,
        (centre_pt[1] * px_per_pt) as u32,
    );
    let row = |range: std::ops::Range<u32>| range.map(|x| coverage(image, x, cy)).sum::<f64>();
    let column = |range: std::ops::Range<u32>| range.map(|y| coverage(image, cx, y)).sum::<f64>();
    [
        f64::from(cx) - row(0..cx),
        f64::from(cy) - column(0..cy),
        f64::from(cx) + row(cx..image.width),
        f64::from(cy) + column(cy..image.height),
    ]
}

/// How far a horizontal edge can be from where its anti-aliased pixels
/// put it: Skia's scan converter samples four sub-scanlines a pixel, so the
/// coverage across a horizontal edge comes in quarters of a pixel (half a
/// quarter either way), plus a level of 8-bit rounding.
const ROW_QUANTUM_PX: f64 = 0.125 + 1.0 / 255.0;

/// The rectangle's edges in `image` against `expected_pt` (page points of
/// the exported box): the left and right edges, which the rasterizer
/// covers analytically, within #839's 0.01 pt; the top and bottom within
/// the rasterizer's own row resolution ([`ROW_QUANTUM_PX`]), which is
/// 0.125 px (0.125 pt at 72 dpi, 0.015 pt at 600). The IR and the SVG carry
/// the exact position (`the_svg_is_in_points…`).
fn assert_edges(image: &Decoded, dpi: f64, expected_pt: [f64; 4], what: &str) {
    let px_per_pt = dpi / 72.0;
    let centre = [
        (expected_pt[0] + expected_pt[2]) / 2.0,
        (expected_pt[1] + expected_pt[3]) / 2.0,
    ];
    let px = measured_edges_px(image, dpi, centre);
    let pt = px.map(|v| v / px_per_pt);
    for (axis, i) in [("left", 0), ("right", 2)] {
        tolerance::length(expected_pt[i], pt[i], Geometry::Analytic)
            .assert(&format!("{what}: {axis} edge"));
    }
    for (axis, i) in [("top", 1), ("bottom", 3)] {
        let off = (px[i] - expected_pt[i] * px_per_pt).abs();
        assert!(
            off <= ROW_QUANTUM_PX,
            "{what}: {axis} edge {off:.4} px from {:.4} px",
            expected_pt[i] * px_per_pt
        );
    }
}

#[test]
fn the_rectangle_exports_at_its_physical_size_and_position_at_every_dpi() {
    let (s, page) = a4_with_rect(None);
    let dir = tempfile::tempdir().unwrap();
    let mm = PT_PER_MM;
    let expected = [20.0 * mm, 20.0 * mm, 70.0 * mm, 50.0 * mm];
    for dpi in [72.0, 150.0, 300.0, 600.0] {
        let path = dir.path().join(format!("page-{dpi}.png"));
        let done = export(&s, &page, &path, &png(PageExportFormat::Png, dpi));
        let image = decode(&path);
        // round(mm / 25.4 × dpi) pixels a side, as ExportSize::Page.
        let side = |mm: f64| (mm / 25.4 * dpi).round() as u32;
        assert_eq!((image.width, image.height), (side(210.0), side(297.0)));
        assert_eq!(
            (done.width_px, done.height_px),
            (Some(image.width), Some(image.height))
        );
        // pHYs: the physical size is the page's, to half a pixel.
        assert_eq!(image.ppm, (dpi / 0.0254).round() as u32);
        let width_mm = f64::from(image.width) / f64::from(image.ppm) * 1000.0;
        assert!(
            (width_mm - 210.0).abs() <= 25.4 / dpi / 2.0 + 1e-3,
            "{dpi} dpi: {width_mm} mm"
        );
        assert_edges(&image, dpi, expected, &format!("rectangle at {dpi} dpi"));
        assert_eq!(
            done.size_mm.map(|v| (v * 1e6).round() / 1e6),
            [210.0, 297.0]
        );
    }
}

/// #927's fixture page `page.paths-a4` (#839), an open S-curve and a closed
/// ring, exported at 150 dpi: the PNG matches carto-render's golden
/// `page-a4-paths-150dpi` within #839's raster tolerances (DSSIM and
/// hard-edge alpha), and the SVG carries each node's translation and its
/// cubic path data in points, the open curve unfilled.
#[test]
fn the_paths_fixture_page_exports_its_open_and_closed_paths() {
    let (_, bytes) = carto_testkit::m5::read("page.paths-a4");
    let page: carto_core::art::Page = serde_json::from_slice(&bytes).unwrap();
    let id = page.id.to_string();
    let mut s = Session::new("Paths");
    s.project.pages.push(page);
    let dir = tempfile::tempdir().unwrap();

    let path = dir.path().join("paths.png");
    let done = export(&s, &id, &path, &png(PageExportFormat::Png, 150.0));
    assert_eq!((done.width_px, done.height_px), (Some(1240), Some(1754)));
    let image = decode(&path);
    let golden = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../carto-render/tests/golden/page-a4-paths-150dpi.png");
    let reference = carto_testkit::golden::read_png(&golden).unwrap();
    let actual = carto_testkit::golden::Image {
        width: image.width,
        height: image.height,
        rgba: image.rgba,
    };
    tolerance::raster(&reference, &actual).assert("page.paths-a4 at 150 dpi");

    let path = dir.path().join("paths.svg");
    export(&s, &id, &path, &png(PageExportFormat::Svg, 150.0));
    let svg = std::fs::read_to_string(&path).unwrap();
    let doc = roxmltree::Document::parse(&svg).unwrap();
    let drawn = |name: &str| {
        let g = doc
            .descendants()
            .find(|n| n.attribute("data-name") == Some(name))
            .unwrap_or_else(|| panic!("{name}'s group in {svg}"));
        let paths: Vec<_> = g.descendants().filter(|n| n.has_tag_name("path")).collect();
        (g.attribute("transform").unwrap().to_owned(), paths)
    };
    let (transform, curve) = drawn("S-curve");
    assert_eq!(transform, "matrix(1 0 0 1 300 700)");
    let [curve] = curve.as_slice() else {
        panic!("{curve:?}");
    };
    assert_eq!(curve.attribute("d"), Some("M0 0C50 -100 150 100 200 0"));
    assert_eq!(curve.attribute("fill"), Some("none"));
    assert_eq!(curve.attribute("stroke"), Some("#000000"));
    let (transform, ring) = drawn("Ring");
    assert_eq!(transform, "matrix(1 0 0 1 140 440)");
    let [ring] = ring.as_slice() else {
        panic!("{ring:?}");
    };
    let d = ring.attribute("d").unwrap();
    assert_eq!(
        (d.matches('C').count(), d.matches('Z').count()),
        (8, 2),
        "{d}"
    );
    assert_eq!(ring.attribute("fill"), Some("#336699"));
}

#[test]
fn the_svg_is_in_points_with_a_physical_size_and_ignores_the_dpi() {
    let (s, page) = a4_with_rect(None);
    let dir = tempfile::tempdir().unwrap();
    let mut texts = Vec::new();
    for dpi in [72.0, 150.0, 300.0] {
        let path = dir.path().join(format!("page-{dpi}.svg"));
        let done = export(&s, &page, &path, &png(PageExportFormat::Svg, dpi));
        assert_eq!((done.dpi, done.width_px), (None, None));
        texts.push(std::fs::read_to_string(&path).unwrap());
    }
    assert!(
        texts.windows(2).all(|w| w[0] == w[1]),
        "the SVG depends on the dpi"
    );
    let svg = &texts[0];
    let doc = roxmltree::Document::parse(svg).unwrap();
    let root = doc.root_element();
    assert_eq!(root.attribute("width"), Some("210mm"));
    assert_eq!(root.attribute("height"), Some("297mm"));
    assert_eq!(root.attribute("viewBox"), Some("0 0 595.2756 841.8898"));
    let g = doc
        .descendants()
        .find(|n| n.attribute("data-name") == Some("Box"))
        .expect("the rectangle's group");
    assert_eq!(
        g.attribute("transform"),
        Some("matrix(1 0 0 1 56.6929 56.6929)")
    );
    let path = g.first_element_child().unwrap();
    assert_eq!(
        path.attribute("d"),
        Some("M0 0L141.7323 0L141.7323 85.0394L0 85.0394Z")
    );
    assert_eq!(path.attribute("fill"), Some("#cc3333"));
    // In points.
    let pt = s
        .export_page(
            &page,
            &dir.path().join("pt.svg"),
            &PageExportOptions {
                svg_unit: SvgUnit::Pt,
                ..png(PageExportFormat::Svg, 150.0)
            },
            JobRequest::default(),
            &mut |_| true,
        )
        .unwrap();
    assert!(matches!(pt, Started::New(_)));
    let text = std::fs::read_to_string(dir.path().join("pt.svg")).unwrap();
    assert!(
        text.contains("width=\"595.2756pt\" height=\"841.8898pt\""),
        "{text}"
    );
}

#[test]
fn a_blank_page_exports_its_blank_trim_box_and_bleed_grows_the_media_box() {
    let mut s = Session::new("Blank");
    let page = s
        .add_page(PageSpec {
            name: None,
            size_pt: [72.0, 144.0],
            margins_pt: None,
            bleed_pt: Some(9.0),
            index: None,
        })
        .unwrap()
        .id
        .to_string();
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("blank.png");
    let done = export(&s, &page, &path, &png(PageExportFormat::Png, 150.0));
    let image = decode(&path);
    assert_eq!((image.width, image.height), (150, 300));
    assert!(image.rgba.iter().all(|v| *v == 255), "not blank paper");
    assert_eq!((done.size_pt, done.include_bleed), ([72.0, 144.0], false));
    // With bleed, 9 pt more on every side.
    let bled = export(
        &s,
        &page,
        &dir.path().join("bled.png"),
        &PageExportOptions {
            include_bleed: true,
            ..png(PageExportFormat::Png, 72.0)
        },
    );
    assert_eq!(bled.size_pt, [90.0, 162.0]);
    assert_eq!((bled.width_px, bled.height_px), (Some(90), Some(162)));
}

#[test]
fn bleed_moves_the_artwork_by_the_bleed() {
    let (s, page) = a4_with_rect(Some(3.0 * PT_PER_MM));
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("bled.png");
    let options = PageExportOptions {
        include_bleed: true,
        ..png(PageExportFormat::Png, 300.0)
    };
    let done = export(&s, &page, &path, &options);
    assert_eq!(
        done.size_mm.map(|v| (v * 1e6).round() / 1e6),
        [216.0, 303.0]
    );
    let image = decode(&path);
    let mm = PT_PER_MM;
    assert_edges(
        &image,
        300.0,
        [23.0 * mm, 23.0 * mm, 73.0 * mm, 53.0 * mm],
        "rectangle with 3 mm bleed",
    );
}

#[test]
fn a_missing_page_bad_dpi_and_px_svg_are_structured_errors_and_write_nothing() {
    let (s, page) = a4_with_rect(None);
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("p.png");
    let missing = carto_core::art::PageId::new().to_string();
    let run = |page: &str, options: PageExportOptions| {
        s.export_page(page, &path, &options, JobRequest::default(), &mut |_| true)
    };
    assert!(matches!(
        run(&missing, png(PageExportFormat::Png, 150.0)),
        Err(SessionError::PageNotFound(id)) if id == missing
    ));
    assert!(matches!(
        run("not a uuid", png(PageExportFormat::Png, 150.0)),
        Err(SessionError::PageNotFound(_))
    ));
    for dpi in [0.0, -1.0, f64::NAN, MAX_PAGE_EXPORT_DPI + 1.0] {
        let Err(SessionError::Validation(problems)) = run(&page, png(PageExportFormat::Png, dpi))
        else {
            panic!("{dpi} dpi accepted");
        };
        assert_eq!(problems[0].path, "/dpi");
    }
    // A0 at 2400 dpi is wider than a PNG side may be.
    let mut big = Session::new("Big");
    let a0 = big
        .add_page(PageSpec {
            name: None,
            size_pt: PageSize::A0.size_pt(false),
            margins_pt: None,
            bleed_pt: None,
            index: None,
        })
        .unwrap()
        .id
        .to_string();
    let Err(SessionError::Validation(problems)) =
        big.prepare_page_export(&a0, &png(PageExportFormat::Png, 2400.0))
    else {
        panic!("a 79 000 px PNG accepted");
    };
    assert!(problems[0].message.contains("65535"), "{problems:?}");
    let Err(SessionError::Validation(problems)) = run(
        &page,
        PageExportOptions {
            svg_unit: SvgUnit::Px,
            ..png(PageExportFormat::Svg, 72.0)
        },
    ) else {
        panic!("px accepted");
    };
    assert_eq!(problems[0].path, "/size_attribute_unit");
    assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 0);
    assert!(
        s.jobs().list().is_empty(),
        "a refused export registers no job"
    );
}

#[test]
fn cancel_leaves_no_file_and_an_existing_file_untouched() {
    let (s, page) = a4_with_rect(None);
    let dir = tempfile::tempdir().unwrap();
    for format in [
        PageExportFormat::Png,
        PageExportFormat::Svg,
        PageExportFormat::Pdf,
    ] {
        let fresh = dir.path().join(format!("fresh.{}", format.name()));
        let result = s.export_page(
            &page,
            &fresh,
            &png(format, 300.0),
            JobRequest::default(),
            &mut |p| p.done_rows < 1,
        );
        assert!(
            matches!(result, Err(SessionError::Cancelled)),
            "{:?}",
            result.err()
        );
        assert!(!fresh.exists());
        let kept = dir.path().join(format!("kept.{}", format.name()));
        std::fs::write(&kept, b"older export").unwrap();
        let result = s.export_page(
            &page,
            &kept,
            &png(format, 300.0),
            JobRequest::default(),
            &mut |_| false,
        );
        assert!(
            matches!(result, Err(SessionError::Cancelled)),
            "{:?}",
            result.err()
        );
        assert_eq!(std::fs::read(&kept).unwrap(), b"older export");
    }
    // Only the kept files: no staging directory or partial file is left.
    let names: Vec<_> = std::fs::read_dir(dir.path())
        .unwrap()
        .map(|e| e.unwrap().file_name().into_string().unwrap())
        .collect();
    assert_eq!(names.len(), 3, "{names:?}");
    let jobs = s.jobs().list();
    assert_eq!(jobs.len(), 6);
    assert!(
        jobs.iter().all(|j| j.state == JobState::Cancelled
            && j.operation_id.as_deref() == Some("export.page.run"))
    );
}

#[test]
fn an_export_is_a_page_job_with_its_file_and_a_retried_key_writes_nothing() {
    let (s, page) = a4_with_rect(None);
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("p.png");
    let request = || JobRequest {
        idempotency_key: Some("page-once".into()),
        label: None,
    };
    let mut steps = Vec::new();
    let Started::New(done) = s
        .export_page(
            &page,
            &path,
            &png(PageExportFormat::Png, 150.0),
            request(),
            &mut |p| {
                steps.push((p.done_rows, p.total_rows));
                true
            },
        )
        .unwrap()
    else {
        panic!("not new");
    };
    assert_eq!(steps.last().map(|(d, t)| d == t), Some(true), "{steps:?}");
    let record = s.job_record(&done.job_id).unwrap();
    assert_eq!(record.state, JobState::Completed);
    assert_eq!(record.operation_id.as_deref(), Some("export.page.run"));
    assert_eq!(record.label, "Export p.png");
    assert_eq!(record.outputs.len(), 1);
    assert!(record.outputs[0].published && record.outputs[0].path == path);
    std::fs::remove_file(&path).unwrap();
    let again = s
        .export_page(
            &page,
            &path,
            &png(PageExportFormat::Png, 150.0),
            request(),
            &mut |_| true,
        )
        .unwrap();
    assert!(matches!(again, Started::Existing(r) if r.id.as_str() == done.job_id));
    assert!(!path.exists(), "a retried key wrote the file again");
}

#[test]
fn formats_come_from_the_extension() {
    assert_eq!(
        PageExportFormat::from_path(Path::new("a/b.PNG")),
        Some(PageExportFormat::Png)
    );
    assert_eq!(
        PageExportFormat::from_path(Path::new("b.svg")),
        Some(PageExportFormat::Svg)
    );
    assert_eq!(
        PageExportFormat::from_path(Path::new("b.Pdf")),
        Some(PageExportFormat::Pdf)
    );
    assert_eq!(PageExportFormat::from_path(Path::new("b.gif")), None);
    assert_eq!(PageExportFormat::from_path(Path::new("b")), None);
}

/// A session with an A4 page holding #845's title, "Larkspur Range" in
/// `family` 48 pt at (30 mm, 25 mm), filled #1a2b3c: (session, page, art).
fn a4_with_title(family: &str) -> (Session, String, String) {
    let mut s = Session::new("Title");
    let page = s
        .add_page(PageSpec {
            name: None,
            size_pt: PageSize::A4.size_pt(false),
            margins_pt: None,
            bleed_pt: None,
            index: None,
        })
        .unwrap()
        .id
        .to_string();
    let art = s
        .add_text(
            &page,
            crate::TextSpec {
                name: Some("Title".into()),
                at_pt: [30.0 * PT_PER_MM, 25.0 * PT_PER_MM],
                content: "Larkspur Range".into(),
                font: carto_core::art::FontSpec::new(family, 48.0),
                align: None,
                tracking_pt: None,
                fill: Some(Color::rgb(0x1a, 0x2b, 0x3c).into()),
                index: None,
                frame: None,
            },
        )
        .unwrap()
        .node
        .id
        .to_string();
    (s, page, art)
}

/// The ink's edges `[left, top, right, bottom]` in page points, measured in
/// `image` to a fraction of a pixel: the outermost row (column) with ink,
/// less the part of it the ink leaves uncovered at its most covered pixel.
/// Exact for a straight edge along the axis, which a serif's foot and side
/// are; the coverage is from the green channel against #1a2b3c's 0x2b.
fn measured_ink_pt(image: &Decoded, dpi: f64) -> [f64; 4] {
    let ink = |x: u32, y: u32| {
        let g = f64::from(image.rgba[((y * image.width + x) * 4 + 1) as usize]);
        ((255.0 - g) / (255.0 - 43.0)).clamp(0.0, 1.0)
    };
    let column = |x: u32| (0..image.height).map(|y| ink(x, y)).fold(0.0, f64::max);
    let row = |y: u32| (0..image.width).map(|x| ink(x, y)).fold(0.0, f64::max);
    fn first(range: impl Iterator<Item = u32>, f: impl Fn(u32) -> f64) -> (u32, f64) {
        let mut range = range;
        range
            .find_map(|i| Some((i, f(i))).filter(|(_, c)| *c > 0.0))
            .expect("some ink")
    }
    let (l, cl) = first(0..image.width, column);
    let (r, cr) = first((0..image.width).rev(), column);
    let (t, ct) = first(0..image.height, row);
    let (b, cb) = first((0..image.height).rev(), row);
    let px_per_pt = dpi / 72.0;
    [
        f64::from(l) + 1.0 - cl,
        f64::from(t) + 1.0 - ct,
        f64::from(r) + cr,
        f64::from(b) + cb,
    ]
    .map(|v| v / px_per_pt)
}

/// #845's acceptance on the session: the title exported to PNG inks
/// exactly the box the label shaper lays it out in (the canvas draws the
/// same layout), within 0.1 pt, and the SVG carries it as a real `<text>`
/// element at its anchor, in its font and fill.
#[test]
fn a_point_text_title_exports_as_real_text_at_its_shaped_metrics() {
    let (s, page, art) = a4_with_title("Georgia");
    let layout = s.text_get(&art).unwrap().layout;
    if layout.substituted {
        eprintln!("skipped: Georgia is not installed");
        return;
    }
    let expected = layout.ink_bounds_pt.unwrap();
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("t.png");
    let dpi = 600.0;
    let done = export(&s, &page, &path, &png(PageExportFormat::Png, dpi));
    assert!(done.warnings.is_empty(), "{:?}", done.warnings);
    let measured = measured_ink_pt(&decode(&path), dpi);
    for (edge, i) in [("left", 0), ("top", 1), ("right", 2), ("bottom", 3)] {
        let off = (measured[i] - expected[i]).abs();
        assert!(
            off <= 0.1,
            "the title's {edge} ink edge is {off:.3} pt from the layout's: {measured:?} against \
             {expected:?}"
        );
    }

    let path = dir.path().join("t.svg");
    let done = export(&s, &page, &path, &png(PageExportFormat::Svg, 150.0));
    assert!(done.warnings.is_empty(), "{:?}", done.warnings);
    let svg = std::fs::read_to_string(&path).unwrap();
    let doc = roxmltree::Document::parse(&svg).unwrap();
    let g = doc
        .descendants()
        .find(|n| n.attribute("data-name") == Some("Title"))
        .unwrap_or_else(|| panic!("the title's group in {svg}"));
    assert_eq!(
        g.attribute("transform"),
        Some("matrix(1 0 0 1 85.0394 70.8661)")
    );
    let text = g
        .descendants()
        .find(|n| n.has_tag_name("text"))
        .unwrap_or_else(|| panic!("a <text> in {svg}"));
    assert_eq!(text.text(), Some("Larkspur Range"));
    assert_eq!(
        (text.attribute("x"), text.attribute("y")),
        (Some("0"), Some("0"))
    );
    assert_eq!(text.attribute("font-family"), Some("'Georgia'"));
    assert_eq!(text.attribute("font-size"), Some("48"));
    assert_eq!(text.attribute("fill"), Some("#1a2b3c"));
    assert!(
        !g.descendants().any(|n| n.has_tag_name("path")),
        "not outlined"
    );
}

/// Multilingual content reaches the SVG unnormalized, a line a `<tspan>`;
/// a family that is not installed is set in the fallback face, which the
/// PNG and the SVG both use, and the export says so in its warnings.
#[test]
fn multilingual_text_and_a_substituted_font_export_truthfully() {
    let content = "A\u{30A}lesund Ο\u{313}\u{301}λυμπος\n槍ヶ岳";
    let (mut s, page, art) = a4_with_title("Aventa Next 4c1d");
    s.set_text(
        &art,
        crate::TextPatch {
            content: Some(content.into()),
            ..crate::TextPatch::default()
        },
    )
    .unwrap();
    let layout = s.text_get(&art).unwrap().layout;
    assert!(layout.substituted);
    let fallback = layout.resolved_family.clone().unwrap();
    let dir = tempfile::tempdir().unwrap();
    for name in ["m.png", "m.svg"] {
        let path = dir.path().join(name);
        let options = png(PageExportFormat::from_path(&path).unwrap(), 150.0);
        let done = export(&s, &page, &path, &options);
        let [warning] = done.warnings.as_slice() else {
            panic!("{name}: {:?}", done.warnings);
        };
        assert!(
            warning.contains("“Aventa Next 4c1d”, which is not installed")
                && warning.contains(&format!("“{fallback}” instead")),
            "{warning}"
        );
    }
    let svg = std::fs::read_to_string(dir.path().join("m.svg")).unwrap();
    let doc = roxmltree::Document::parse(&svg).unwrap();
    let text = doc
        .descendants()
        .find(|n| n.has_tag_name("text"))
        .unwrap_or_else(|| panic!("a <text> in {svg}"));
    assert_eq!(
        text.attribute("font-family"),
        Some(format!("'{fallback}'").as_str())
    );
    let lines: Vec<&str> = text
        .children()
        .filter(|n| n.has_tag_name("tspan"))
        .filter_map(|n| n.text())
        .collect();
    assert_eq!(lines, ["A\u{30A}lesund Ο\u{313}\u{301}λυμπος", "槍ヶ岳"]);
}

/// Whether poppler (`pdftoppm`, `pdfinfo`) and `qpdf` are installed; a
/// skip notice for `test` when they are not.
pub(super) fn pdf_tools(test: &str) -> bool {
    let runs = |tool: &str, arg: &str| std::process::Command::new(tool).arg(arg).output().is_ok();
    let found = runs("pdftoppm", "-v") && runs("pdfinfo", "-v") && runs("qpdf", "--version");
    if !found {
        eprintln!("skipped {test}: no poppler/qpdf");
    }
    found
}

/// `pdfinfo -box`'s line for `name` (`"MediaBox"`), its numbers single
/// spaced: `"MediaBox: 0.00 0.00 595.28 841.89"`.
fn pdf_box(pdf: &Path, name: &str) -> String {
    let out = std::process::Command::new("pdfinfo")
        .arg("-box")
        .arg(pdf)
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let text = String::from_utf8(out.stdout).unwrap();
    let line = (text.lines())
        .find(|l| l.starts_with(&format!("{name}:")))
        .unwrap_or_else(|| panic!("no {name} in {text}"));
    line.split_whitespace().collect::<Vec<_>>().join(" ")
}

pub(super) fn qpdf_check(pdf: &Path) {
    let out = std::process::Command::new("qpdf")
        .arg("--check")
        .arg(pdf)
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "qpdf --check {}: {}{}",
        pdf.display(),
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
}

/// `pdf` rasterized by poppler's `tool`, `pdftoppm` (Splash) or
/// `pdftocairo` (Cairo), to exactly `width` × `height` pixels: at a
/// resolution alone poppler rounds A4 at 150 dpi to 1241 pixels, the
/// export's rule (`pixels`) to 1240.
fn poppler_png_with(
    tool: &str,
    pdf: &Path,
    (width, height): (u32, u32),
) -> carto_testkit::golden::Image {
    // `-singlefile` writes `<root>.png`.
    let stem = pdf.file_stem().unwrap().to_str().unwrap();
    let out = pdf.with_file_name(format!("{stem}-poppler"));
    let status = std::process::Command::new(tool)
        .args(["-png", "-singlefile", "-scale-to-x"])
        .arg(width.to_string())
        .arg("-scale-to-y")
        .arg(height.to_string())
        .arg(pdf)
        .arg(&out)
        .status()
        .unwrap();
    assert!(status.success());
    let image = carto_testkit::golden::read_png(&pdf.with_file_name(format!("{stem}-poppler.png")))
        .unwrap();
    assert_eq!((image.width, image.height), (width, height));
    image
}

/// The PDF of `page` against its PNG export at 150 dpi: poppler's raster
/// within the golden DSSIM (0.02).
fn assert_pdf_matches_png(s: &Session, page: &str, dir: &Path, name: &str) {
    assert_pdf_matches_png_with("pdftoppm", s, page, dir, name);
}

/// [`assert_pdf_matches_png`] rasterized by poppler's `tool`.
fn assert_pdf_matches_png_with(tool: &str, s: &Session, page: &str, dir: &Path, name: &str) {
    let png_path = dir.join(format!("{name}.png"));
    let done = export(s, page, &png_path, &png(PageExportFormat::Png, 150.0));
    let size = (done.width_px.unwrap(), done.height_px.unwrap());
    let pdf_path = dir.join(format!("{name}.pdf"));
    let pdf = export(s, page, &pdf_path, &png(PageExportFormat::Pdf, 150.0));
    assert_eq!(pdf.format, PageExportFormat::Pdf);
    assert_eq!((pdf.dpi, pdf.width_px, pdf.height_px), (None, None, None));
    assert_eq!(pdf.size_pt, done.size_pt);
    qpdf_check(&pdf_path);
    let reference = carto_testkit::golden::read_png(&png_path).unwrap();
    let actual = poppler_png_with(tool, &pdf_path, size);
    let score = carto_testkit::golden::dssim(&reference.rgba, &actual.rgba, size.0, size.1);
    let bound = tolerance::Tolerance::RasterDssim.bound();
    let differing = (reference.rgba.chunks_exact(4))
        .zip(actual.rgba.chunks_exact(4))
        .filter(|(a, b)| a != b)
        .count();
    eprintln!(
        "{name}: {tool} vs PNG at 150 dpi, {differing} pixels differ, DSSIM {score:e} (bound \
         {bound})"
    );
    assert!(
        differing > 0,
        "{name}: poppler drew exactly what Skia drew?"
    );
    assert!(score <= bound, "{name}: DSSIM {score} > {bound}");
}

#[test]
fn the_pdf_matches_the_png_export_and_has_its_boxes() {
    if !pdf_tools("the_pdf_matches_the_png_export_and_has_its_boxes") {
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let (s, page) = a4_with_rect(Some(3.0 * PT_PER_MM));
    assert_pdf_matches_png(&s, &page, dir.path(), "rect");
    let trimmed = dir.path().join("rect.pdf");
    assert_eq!(
        pdf_box(&trimmed, "MediaBox"),
        "MediaBox: 0.00 0.00 595.28 841.89"
    );
    assert_eq!(
        pdf_box(&trimmed, "BleedBox"),
        "BleedBox: 0.00 0.00 595.28 841.89"
    );
    assert_eq!(
        pdf_box(&trimmed, "TrimBox"),
        "TrimBox: 0.00 0.00 595.28 841.89"
    );
    let bytes = std::fs::read(&trimmed).unwrap();
    assert!(String::from_utf8_lossy(&bytes).contains("/Title (Page 1)"));

    // With 3 mm of bleed exported, the media box grows by it on every side
    // and the trim box is the page inside it.
    let bled = dir.path().join("bleed.pdf");
    let done = export(
        &s,
        &page,
        &bled,
        &PageExportOptions {
            include_bleed: true,
            ..png(PageExportFormat::Pdf, 150.0)
        },
    );
    assert!(done.include_bleed);
    qpdf_check(&bled);
    assert_eq!(
        pdf_box(&bled, "MediaBox"),
        "MediaBox: 0.00 0.00 612.28 858.90"
    );
    assert_eq!(
        pdf_box(&bled, "BleedBox"),
        "BleedBox: 0.00 0.00 612.28 858.90"
    );
    assert_eq!(
        pdf_box(&bled, "TrimBox"),
        "TrimBox: 8.50 8.50 603.78 850.39"
    );
    // Byte-identical when written again.
    let again = dir.path().join("again.pdf");
    export(
        &s,
        &page,
        &again,
        &PageExportOptions {
            include_bleed: true,
            ..png(PageExportFormat::Pdf, 150.0)
        },
    );
    assert_eq!(
        std::fs::read(&bled).unwrap(),
        std::fs::read(&again).unwrap()
    );

    // #842's open and closed Bézier paths.
    let (_, bytes) = carto_testkit::m5::read("page.paths-a4");
    let paths: carto_core::art::Page = serde_json::from_slice(&bytes).unwrap();
    let id = paths.id.to_string();
    let mut s = Session::new("Paths");
    s.project.pages.push(paths);
    assert_pdf_matches_png(&s, &id, dir.path(), "paths");
}

/// Whether `pdftotext`, `pdffonts` and `pdftocairo` are installed, beside
/// [`pdf_tools`]'s; a skip notice for `test` when any is not.
fn pdf_text_tools(test: &str) -> bool {
    let runs = |tool: &str| std::process::Command::new(tool).arg("-v").output().is_ok();
    pdf_tools(test) && {
        let found = runs("pdftotext") && runs("pdffonts") && runs("pdftocairo");
        if !found {
            eprintln!("skipped {test}: no poppler/qpdf");
        }
        found
    }
}

fn tool_stdout(tool: &str, args: &[&std::ffi::OsStr]) -> String {
    let out = std::process::Command::new(tool)
        .args(args)
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{tool}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8(out.stdout).unwrap()
}

/// The text fixture's page (#845) in a fresh session: (session, page id),
/// or `None` with a skip notice when Georgia or Helvetica is not installed.
fn text_fixture(test: &str) -> Option<(Session, String)> {
    let (_, bytes) = carto_testkit::m5::read("page.text-a4");
    let page: carto_core::art::Page = serde_json::from_slice(&bytes).unwrap();
    let id = page.id.to_string();
    let items: Vec<String> = page.items.iter().map(|n| n.id.to_string()).collect();
    let mut s = Session::new("Text");
    s.project.pages.push(page);
    for item in items {
        if s.text_get(&item).unwrap().layout.substituted {
            eprintln!("skipped {test}: Georgia or Helvetica is not installed");
            return None;
        }
    }
    Some((s, id))
}

/// #857's acceptance on the session: the text fixture exported as PDF
/// passes `qpdf --check`; `pdftotext` prints the title, the Greek line and
/// the Japanese line exactly; `pdffonts` lists every font embedded as a
/// subset (`XXXXXX+` names) with a ToUnicode map; and poppler draws it as
/// the PNG export does, within the golden DSSIM.
#[test]
fn a_page_with_text_exports_to_pdf_with_selectable_text_in_embedded_subset_fonts() {
    let test = "a_page_with_text_exports_to_pdf_with_selectable_text_in_embedded_subset_fonts";
    if !pdf_text_tools(test) {
        return;
    }
    let Some((s, id)) = text_fixture(test) else {
        return;
    };
    let dir = tempfile::tempdir().unwrap();
    // Through Cairo: Splash (`pdftoppm`) sets text through its own glyph
    // cache, snapping each glyph's origin to its grid, so it draws this
    // page's text about 0.05 DSSIM from the same glyphs drawn as filled
    // outlines; Cairo draws both within 0.001 of each other, and the text
    // within the golden bound of Skia's PNG.
    assert_pdf_matches_png_with("pdftocairo", &s, &id, dir.path(), "text");
    let pdf = dir.path().join("text.pdf");
    let text = tool_stdout("pdftotext", &[pdf.as_os_str(), "-".as_ref()]);
    let lines: Vec<&str> = text
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .collect();
    // Exactly the content, unnormalized: the fixture's Å and Ὄ are
    // decomposed, and each glyph maps to the characters of its cluster as
    // the content has them.
    assert_eq!(
        lines,
        [
            "Larkspur Range",
            "A\u{30A}lesund · Ο\u{313}\u{301}λυμπος",
            "槍ヶ岳"
        ],
        "{text}"
    );

    let fonts = tool_stdout("pdffonts", &[pdf.as_os_str()]);
    let rows: Vec<Vec<&str>> = (fonts.lines().skip(2))
        .map(|l| l.split_whitespace().collect())
        .collect();
    assert!(rows.len() >= 2, "{fonts}");
    for row in &rows {
        let name = row[0];
        let (tag, _) = name
            .split_once('+')
            .unwrap_or_else(|| panic!("{name}: {fonts}"));
        assert!(
            tag.len() == 6 && tag.chars().all(|c| c.is_ascii_uppercase()),
            "{fonts}"
        );
        let n = row.len();
        // … emb sub uni object ID
        assert_eq!(row[n - 5..n - 2], ["yes", "yes", "yes"], "{fonts}");
    }
    assert!(rows.iter().any(|r| r[0].ends_with("+Georgia")), "{fonts}");
    assert!(rows.iter().any(|r| r[0].ends_with("+Helvetica")), "{fonts}");
}

/// The authored plate traverses the normal page compiler and export backends.
#[test]
fn fire_finder_canvas_and_exports_share_bearings_and_live_captions() {
    let mut s = Session::new("Fire Finder");
    let page = s
        .add_page(PageSpec {
            name: None,
            size_pt: [512., 640.],
            margins_pt: None,
            bleed_pt: None,
            index: None,
        })
        .unwrap()
        .id
        .to_string();
    s.add_fire_finder(
        &page,
        crate::FireFinderPlacement {
            at_pt: Some([8., 8.]),
            width_pt: Some(175. * PT_PER_MM),
        },
    )
    .unwrap();

    let (_, canvas) = s.compile_canvas_page(&page).unwrap();
    for format in [
        PageExportFormat::Svg,
        PageExportFormat::Png,
        PageExportFormat::Pdf,
    ] {
        let job = s.prepare_page_export(&page, &png(format, 150.)).unwrap();
        assert_eq!(canvas.as_ref(), job.display_list(), "{format:?}");
    }

    let dir = tempfile::tempdir().unwrap();
    let dpi = 150.;
    let png_path = dir.path().join("fire-finder-canvas.png");
    export(&s, &page, &png_path, &png(PageExportFormat::Png, dpi));
    if let Some(gpu) = carto_render::metal::offscreen::Offscreen::for_test(
        "fire_finder_canvas_and_exports_share_bearings_and_live_captions",
    ) {
        let image = decode(&png_path);
        let scale = dpi / 72.;
        let texture = gpu.texture(image.width, image.height);
        unsafe { s.render_page_into_texture(&page, &gpu.target(&texture), scale, [0., 0.]) }
            .unwrap();
        let shown = gpu.read_rgba(&texture);
        // Compare a caption and a section of the red sight line in opaque
        // parts of the plate. One device pixel is the M5 canvas allowance.
        for (name, region) in [
            ("title", [8., 35., 380., 67.]),
            ("bearing A", [105., 452., 120., 475.]),
        ] {
            let [left, top, right, bottom] = region.map(|v| ((v + 8.) * scale) as u32);
            let ink = |rgba: &[u8]| {
                let mut bounds = [u32::MAX, u32::MAX, 0, 0];
                for y in top..bottom {
                    for x in left..right {
                        let i = ((y * image.width + x) * 4 + 1) as usize;
                        if rgba[i] < 150 {
                            bounds[0] = bounds[0].min(x);
                            bounds[1] = bounds[1].min(y);
                            bounds[2] = bounds[2].max(x);
                            bounds[3] = bounds[3].max(y);
                        }
                    }
                }
                assert!(
                    bounds[0] < bounds[2] && bounds[1] < bounds[3],
                    "no ink for {name}"
                );
                bounds
            };
            let (canvas_bounds, png_bounds) = (ink(&shown), ink(&image.rgba));
            assert!(
                canvas_bounds
                    .iter()
                    .zip(png_bounds)
                    .all(|(a, b)| a.abs_diff(b) <= 1),
                "{name}: canvas {canvas_bounds:?}, PNG {png_bounds:?}"
            );
        }
    }

    let svg_path = dir.path().join("fire-finder.svg");
    export(&s, &page, &svg_path, &png(PageExportFormat::Svg, 150.));
    let svg = std::fs::read_to_string(svg_path).unwrap();
    let doc = roxmltree::Document::parse(&svg).unwrap();
    let named = |name: &str| {
        doc.descendants()
            .find(|node| node.attribute("data-name") == Some(name))
            .unwrap_or_else(|| panic!("missing SVG group {name}"))
    };
    assert_eq!(
        named("Osborne Fire Finder · editable schematic").attribute("transform"),
        Some("matrix(1 0 0 1 8 8)")
    );
    // The stations sit 23 mm and 81 mm from the panel's left edge, on
    // its 177 mm line. The line drawings start at the centers of the towers.
    for (name, x_mm) in [
        ("Station A · bearing 045", 23.),
        ("Station B · bearing 315", 81.),
    ] {
        // Export outlines the semantic stroke and its arrowhead together.
        // The midpoint of the two butt-cap vertices is the editable start.
        let path = named(name)
            .descendants()
            .find(|n| n.has_tag_name("path"))
            .unwrap();
        let cap: Vec<[f64; 2]> = path
            .attribute("d")
            .unwrap()
            .split(['M', 'L', 'Z'])
            .filter(|segment| !segment.is_empty())
            .map(|segment| {
                let mut xy = segment
                    .split_whitespace()
                    .map(|v| v.parse::<f64>().unwrap());
                [xy.next().unwrap(), xy.next().unwrap()]
            })
            .filter(|p| (p[1] - 177. * PT_PER_MM).abs() < 1.)
            .collect();
        let [a, b] = cap.as_slice() else {
            panic!("missing butt cap in {name}: {cap:?}")
        };
        let center = [(a[0] + b[0]) / 2., (a[1] + b[1]) / 2.];
        tolerance::points(
            &[[x_mm * PT_PER_MM, 177. * PT_PER_MM]],
            &[center],
            Geometry::Analytic,
        )
        .assert(name);
    }
    let text = named("Title")
        .descendants()
        .find(|node| node.has_tag_name("text"))
        .unwrap();
    assert_eq!(text.text(), Some("The Osborne Fire Finder"));

    if pdf_text_tools("fire_finder_canvas_and_exports_share_bearings_and_live_captions") {
        assert_pdf_matches_png_with("pdftocairo", &s, &page, dir.path(), "fire-finder");
        let pdf = dir.path().join("fire-finder.pdf");
        let text = tool_stdout("pdftotext", &[pdf.as_os_str(), "-".as_ref()]);
        for caption in [
            "The Osborne Fire Finder",
            "True north follows a meridian.",
            "Grid north follows the projected grid.",
            "Magnetic north follows a compass.",
        ] {
            assert!(text.contains(caption), "missing PDF caption {caption}");
        }
        let outlines = dir.path().join("outlines.pdf");
        export(
            &s,
            &page,
            &outlines,
            &PageExportOptions {
                fonts: crate::FontPolicy::OutlineAll,
                ..png(PageExportFormat::Pdf, 150.)
            },
        );
        let text = tool_stdout("pdftotext", &[outlines.as_os_str(), "-".as_ref()]);
        assert!(
            text.trim().is_empty(),
            "outlined captions were extractable: {text}"
        );
    }
}

/// A page with an image (a raster layer in a map frame) exports to PDF
/// (#863): the raster an image XObject, the frame's layer an optional
/// content group named after the frame; through poppler as the PNG export
/// draws it, where installed. The same page still exports as SVG.
#[test]
fn a_page_with_a_raster_layer_exports_to_pdf_with_its_image_and_layers() {
    let dir = tempfile::tempdir().unwrap();
    let raster = dir.path().join("rgb.tif");
    carto_data::raster::test_rasters::write_rgb(&raster);
    let mut s = Session::new("Image");
    s.import_raster(&raster, Some("Imagery")).unwrap();
    let id = s
        .add_page(PageSpec {
            name: None,
            size_pt: PageSize::A4.size_pt(false),
            margins_pt: None,
            bleed_pt: None,
            index: None,
        })
        .unwrap()
        .id
        .to_string();
    s.add_frame(
        &id,
        crate::FrameSpec {
            name: Some("Map".into()),
            at_pt: Some([20.0, 20.0]),
            size_pt: Some([200.0, 200.0]),
            center: Some([16.0, 16.0]),
            scale_denominator: Some(50_000_000.0),
            rotation_deg: None,
            clip: None,
            fill: None,
            stroke: None,
            stroke_width_pt: None,
            index: None,
        },
    )
    .unwrap();
    let out = tempfile::tempdir().unwrap();
    let path = out.path().join("t.pdf");
    let done = export(&s, &id, &path, &png(PageExportFormat::Pdf, 150.0));
    assert_eq!(done.format, PageExportFormat::Pdf);
    let bytes = std::fs::read(&path).unwrap();
    let text = String::from_utf8_lossy(&bytes);
    assert!(text.contains("/Subtype /Image"), "the raster is an image");
    assert_eq!(text.matches("/Type /OCG").count(), 1);
    assert!(
        text.contains("/Name (Map / Imagery)"),
        "named after the frame"
    );
    export(
        &s,
        &id,
        &out.path().join("t.svg"),
        &png(PageExportFormat::Svg, 150.0),
    );
    if pdf_tools("a_page_with_a_raster_layer_exports_to_pdf_with_its_image_and_layers") {
        qpdf_check(&path);
        // Through Cairo, which filters the upsampled raster as Skia does
        // (0.004 DSSIM); Splash resamples it its own way, just over the
        // bound (0.021).
        assert_pdf_matches_png_with("pdftocairo", &s, &id, out.path(), "raster");
    }
}

/// #851's fixture page `page.text-frames-a4` in a session, with only the
/// items named in `shown` visible: (session, page id).
fn text_frames_page(shown: &[&str]) -> (Session, String) {
    let (_, bytes) = carto_testkit::m5::read("page.text-frames-a4");
    let mut page: carto_core::art::Page = serde_json::from_slice(&bytes).unwrap();
    for item in &mut page.items {
        item.visible = shown.contains(&item.name.as_str());
    }
    let id = page.id.to_string();
    let mut s = Session::new("Text frames");
    s.project.pages.push(page);
    (s, id)
}

/// Each glyph's origin on the page, in points, as resvg's layout engine
/// (usvg, with the system fonts) sets the SVG at `svg`, in drawing order:
/// an independent reading of the `<textPath>` the writer produced. usvg
/// measures a path's length to 0.5 of a display unit, so the file is read
/// at 50 display units per point (its width and height replaced, its
/// viewBox kept), which makes that 0.01 pt.
fn usvg_glyph_origins(svg: &Path, size_pt: [f64; 2]) -> Vec<[f64; 2]> {
    use resvg::usvg;
    const ZOOM: f64 = 50.0;
    let text = std::fs::read_to_string(svg).unwrap();
    let (w, h) = (size_pt[0] * ZOOM, size_pt[1] * ZOOM);
    let root = text.find("<svg ").unwrap();
    let end = root + text[root..].find('>').unwrap();
    let head = &text[root..end];
    let attr = |name: &str| {
        let at = head.find(&format!(" {name}=\"")).unwrap() + name.len() + 3;
        let close = at + head[at..].find('"').unwrap();
        head[at - name.len() - 3..=close].to_string()
    };
    let zoomed_head = head
        .replace(&attr("width"), &format!(" width=\"{w}\""))
        .replace(&attr("height"), &format!(" height=\"{h}\""));
    let zoomed = format!("{}{zoomed_head}{}", &text[..root], &text[end..]);
    let mut options = usvg::Options::default();
    options.fontdb_mut().load_system_fonts();
    let tree = usvg::Tree::from_str(&zoomed, &options).unwrap();
    assert!((f64::from(tree.size().width()) - w).abs() < 1.0);
    let mut origins = Vec::new();
    fn walk(group: &usvg::Group, out: &mut Vec<[f64; 2]>) {
        for node in group.children() {
            match node {
                usvg::Node::Group(g) => walk(g, out),
                usvg::Node::Text(text) => {
                    let abs = text.abs_transform();
                    for span in text.layouted() {
                        for glyph in &span.positioned_glyphs {
                            let ts = abs.pre_concat(glyph.transform());
                            out.push([f64::from(ts.tx) / ZOOM, f64::from(ts.ty) / ZOOM]);
                        }
                    }
                }
                _ => {}
            }
        }
    }
    walk(tree.root(), &mut origins);
    origins
}

/// #851's acceptance on the session: the fixture's curved title, set
/// along its arc, inks the same box in the PNG at 600 dpi as its layout
/// says (within 0.1 pt), and the SVG carries it as a real `<textPath>` on
/// that arc whose glyphs a second layout engine (usvg, with the system
/// fonts) puts at the layout's glyph origins, within #839's frozen
/// `text_position` tolerance of 0.1 pt.
#[test]
fn a_curved_title_exports_as_a_text_path_that_agrees_with_the_png() {
    let (s, page) = text_frames_page(&["Curved title"]);
    let art = s.project.pages[0].items[1].id.to_string();
    let layout = s.text_get(&art).unwrap().layout;
    if layout.substituted {
        eprintln!("skipped: Georgia is not installed");
        return;
    }
    assert_eq!(layout.frame, crate::LayoutFrame::OnPath);
    assert!(!layout.overset, "{layout:?}");
    let expected = layout.ink_bounds_pt.unwrap();
    let dir = tempfile::tempdir().unwrap();
    let dpi = 600.0;
    let png_path = dir.path().join("c.png");
    let done = export(&s, &page, &png_path, &png(PageExportFormat::Png, dpi));
    assert!(done.warnings.is_empty(), "{:?}", done.warnings);
    let from_png = measured_ink_pt(&decode(&png_path), dpi);
    for (edge, i) in [("left", 0), ("top", 1), ("right", 2), ("bottom", 3)] {
        let off = (from_png[i] - expected[i]).abs();
        assert!(
            off <= 0.1,
            "the PNG's {edge} ink edge is {off:.3} pt from the layout's: {from_png:?} against \
             {expected:?}"
        );
    }

    let svg_path = dir.path().join("c.svg");
    let done = export(&s, &page, &svg_path, &png(PageExportFormat::Svg, 150.0));
    assert!(done.warnings.is_empty(), "{:?}", done.warnings);
    let svg = std::fs::read_to_string(&svg_path).unwrap();
    let doc = roxmltree::Document::parse(&svg).unwrap();
    let text_path = doc
        .descendants()
        .find(|n| n.has_tag_name("textPath"))
        .unwrap_or_else(|| panic!("a <textPath> in {svg}"));
    assert_eq!(text_path.text(), Some("Larkspur Range"));
    assert_eq!(text_path.attribute("startOffset"), Some("220"));
    let ours: Vec<[f64; 2]> = (layout.glyph_runs.iter())
        .flat_map(|run| run.glyphs.iter().map(|g| g.origin_pt))
        .collect();
    assert_eq!(ours.len(), "Larkspur Range".chars().count());
    let theirs = usvg_glyph_origins(&svg_path, s.project.pages[0].size_pt);
    assert_eq!(theirs.len(), ours.len(), "{theirs:?}");
    let mut worst: f64 = 0.0;
    for (i, (a, b)) in ours.iter().zip(&theirs).enumerate() {
        let off = ((a[0] - b[0]).powi(2) + (a[1] - b[1]).powi(2)).sqrt();
        worst = worst.max(off);
        assert!(
            off <= 0.1,
            "glyph {i}: the SVG's origin {b:?} is {off:.3} pt from the layout's {a:?}"
        );
    }
    eprintln!("curved title: glyph origins within {worst:.4} pt of usvg's <textPath> layout");
    // The angles follow the arc: the title turns from rising to falling.
    let angles: Vec<f64> = (layout.glyph_runs.iter())
        .flat_map(|run| run.glyphs.iter().map(|g| g.angle_deg))
        .collect();
    assert!(
        angles[0] < -5.0 && angles[angles.len() - 1] > 5.0,
        "{angles:?}"
    );
}

/// #851: the fixture's boxes. The wrapped paragraphs fit; the one-line box
/// is overset, its hidden words kept, and the export says so; the Hebrew
/// line is set right to left at the box's right inset.
#[test]
fn the_text_frames_fixture_wraps_flags_overset_and_sets_rtl() {
    let (s, page) = text_frames_page(&["Arc", "Curved title", "Wrapped", "Overset", "Hebrew"]);
    let id = |name: &str| {
        (s.project.pages[0].items.iter())
            .find(|n| n.name == name)
            .unwrap()
            .id
            .to_string()
    };
    let wrapped = s.text_layout(&id("Wrapped")).unwrap();
    if wrapped.substituted {
        eprintln!("skipped: Helvetica is not installed");
        return;
    }
    assert!(!wrapped.overset, "{wrapped:?}");
    assert!(wrapped.line_count > 3, "{wrapped:?}");
    let overset = s.text_layout(&id("Overset")).unwrap();
    assert!(
        overset.overset && overset.visible_line_count == 1,
        "{overset:?}"
    );
    let hebrew = s.text_layout(&id("Hebrew")).unwrap();
    assert!(!hebrew.overset, "{hebrew:?}");
    let [_, _, x1, _] = hebrew.ink_bounds_pt.unwrap();
    assert!(
        x1 <= 330.0 + 180.0 - 4.0 + 0.5 && x1 > 330.0 + 180.0 - 30.0,
        "right-aligned at the inset: {x1}"
    );
    let dir = tempfile::tempdir().unwrap();
    let done = export(
        &s,
        &page,
        &dir.path().join("f.svg"),
        &png(PageExportFormat::Svg, 150.0),
    );
    let warnings: Vec<&String> = (done.warnings.iter())
        .filter(|w| w.contains("overset"))
        .collect();
    assert_eq!(warnings.len(), 1, "{:?}", done.warnings);
    assert!(warnings[0].contains("“Overset”"), "{warnings:?}");
    let svg = std::fs::read_to_string(dir.path().join("f.svg")).unwrap();
    assert!(
        svg.contains("This box is one line high"),
        "the visible line"
    );
    assert!(!svg.contains("kept in full"), "overset words are not drawn");
}

/// Text in a font whose licence forbids embedding (Ayuthaya's `fsType` is
/// restricted) refuses PDF at `/format` with code `font_not_embeddable`,
/// naming the font and the remedy, before any job or file; outlined
/// (#862), it exports with no font.
#[test]
fn a_font_that_forbids_embedding_refuses_pdf_naming_it() {
    let test = "a_font_that_forbids_embedding_refuses_pdf_naming_it";
    let (mut s, page, art) = a4_with_title("Ayuthaya");
    if s.text_get(&art).unwrap().layout.substituted {
        eprintln!("skipped {test}: Ayuthaya is not installed");
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("t.pdf");
    let Err(SessionError::Validation(problems)) = s.export_page(
        &page,
        &path,
        &png(PageExportFormat::Pdf, 150.0),
        JobRequest::default(),
        &mut |_| true,
    ) else {
        panic!("a restricted font was embedded");
    };
    assert_eq!(
        problems,
        [ValidationProblem {
            path: "/format".into(),
            code: "font_not_embeddable".into(),
            message: "the font “Ayuthaya” cannot be embedded in a PDF: its licence does not \
                      permit embedding; export with --fonts outline or outline the text \
                      (art.text_outline.add)"
                .into(),
        }]
    );
    assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 0);
    assert!(s.jobs().list().is_empty());
    // Outlined, it exports, and the file has no font (#862).
    export(
        &s,
        &page,
        &path,
        &PageExportOptions {
            fonts: crate::FontPolicy::OutlineAll,
            ..png(PageExportFormat::Pdf, 150.0)
        },
    );
    assert!(!String::from_utf8_lossy(&std::fs::read(&path).unwrap()).contains("/FontFile"));
    std::fs::remove_file(&path).unwrap();
    // In Georgia it exports.
    s.set_text(
        &art,
        crate::TextPatch {
            font: Some(crate::FontPatch {
                family: Some("Georgia".into()),
                ..Default::default()
            }),
            ..crate::TextPatch::default()
        },
    )
    .unwrap();
    export(&s, &page, &path, &png(PageExportFormat::Pdf, 150.0));
    assert!(path.exists());
}

/// #862's acceptance on the session: the font substitution fixture
/// refuses PDF under the `refuse` policy at `/fonts` (its "Aventa Next"
/// title is substituted; with the title hidden, its Helvetica line has a
/// character no font has), before any job or file; under `outline_all` it
/// exports with `pdffonts` listing no font and `pdftotext` finding no
/// text, and Cairo draws it as the PNG export does; the project's text is
/// unchanged and still editable.
#[test]
fn the_font_policy_outlines_or_refuses_the_substitution_fixture() {
    let test = "the_font_policy_outlines_or_refuses_the_substitution_fixture";
    let (_, bytes) = carto_testkit::m5::read("page.font-substitution-a4");
    let fixture: carto_core::art::Page = serde_json::from_slice(&bytes).unwrap();
    let page = fixture.id.to_string();
    let title = fixture.items[0].id.to_string();
    let mut s = Session::new("Fonts");
    s.project.pages.push(fixture);
    if s.text_get(&s.project.pages[0].items[1].id.to_string())
        .unwrap()
        .layout
        .substituted
    {
        eprintln!("skipped {test}: Helvetica is not installed");
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("p.pdf");
    let with = |fonts| PageExportOptions {
        fonts,
        ..png(PageExportFormat::Pdf, 150.0)
    };
    let refused = |s: &Session| match s.export_page(
        &page,
        &path,
        &with(crate::FontPolicy::Refuse),
        JobRequest::default(),
        &mut |_| true,
    ) {
        Err(SessionError::Validation(problems)) => {
            assert_eq!(problems[0].path, "/fonts");
            (problems[0].code.clone(), problems[0].message.clone())
        }
        Err(other) => panic!("{other:?}"),
        Ok(_) => panic!("written"),
    };
    let (code, message) = refused(&s);
    assert_eq!(code, "font_substituted");
    assert!(
        message.contains("“Aventa Next” is not installed"),
        "{message}"
    );
    s.project.pages[0].items[0].visible = false;
    let (code, message) = refused(&s);
    assert_eq!(code, "missing_glyphs");
    assert!(message.contains("(U+10FFFD)"), "{message}");
    s.project.pages[0].items[0].visible = true;
    assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 0);
    assert!(s.jobs().list().is_empty());

    let before = crate::revision::content_json(&s.project_json().unwrap());
    let done = export(&s, &page, &path, &with(crate::FontPolicy::OutlineAll));
    assert_eq!(done.format, PageExportFormat::Pdf);
    // The substitution is still a warning: outlining draws what the
    // canvas draws.
    assert!(
        done.warnings.iter().any(|w| w.contains("Aventa Next")),
        "{:?}",
        done.warnings
    );
    assert!(!String::from_utf8_lossy(&std::fs::read(&path).unwrap()).contains("/FontFile"));
    assert_eq!(
        crate::revision::content_json(&s.project_json().unwrap()),
        before
    );
    assert!(s.text_get(&title).is_ok(), "the text stays text");
    if !pdf_text_tools(test) {
        return;
    }
    qpdf_check(&path);
    let fonts = tool_stdout("pdffonts", &[path.as_os_str()]);
    assert_eq!(fonts.lines().count(), 2, "only the header: {fonts}");
    let text = tool_stdout("pdftotext", &[path.as_os_str(), "-".as_ref()]);
    assert!(text.trim().is_empty(), "{text}");
    // Cairo draws the outlines as Skia draws the text.
    let png_path = dir.path().join("p.png");
    let png_done = export(&s, &page, &png_path, &png(PageExportFormat::Png, 150.0));
    let size = (png_done.width_px.unwrap(), png_done.height_px.unwrap());
    let reference = carto_testkit::golden::read_png(&png_path).unwrap();
    let actual = poppler_png_with("pdftocairo", &path, size);
    let score = carto_testkit::golden::dssim(&reference.rgba, &actual.rgba, size.0, size.1);
    let bound = tolerance::Tolerance::RasterDssim.bound();
    eprintln!("outlined fixture: pdftocairo vs PNG at 150 dpi, DSSIM {score:e} (bound {bound})");
    assert!(score <= bound, "DSSIM {score} > {bound}");
}

/// #884's second acceptance: an attribution block's credits are real text
/// in the page's SVG (a `<text>` element holding each credit) and in its
/// PDF (`pdftotext` prints them), through the one text pipeline. The PDF
/// half skips without poppler/qpdf.
#[test]
fn an_attribution_block_exports_its_credits_as_svg_and_pdf_text() {
    use crate::AttributionSpec;
    use crate::art::attribution_tests::{catalog_layer, session, spec};
    const OVERTURE_OSM: &str = "© OpenStreetMap contributors, Overture Maps Foundation";
    const NATURAL_EARTH: &str = "Made with Natural Earth";

    let (mut s, data, page, _) = session();
    catalog_layer(&mut s, data.path(), "Roads", "overture.transportation");
    catalog_layer(
        &mut s,
        data.path(),
        "Countries",
        "natural-earth.ne_110m_admin_0_countries",
    );
    s.add_attribution(
        &page,
        AttributionSpec {
            prefix: Some("Sources: ".into()),
            ..spec()
        },
    )
    .unwrap();
    let dir = tempfile::tempdir().unwrap();

    let svg = dir.path().join("credits.svg");
    export(&s, &page, &svg, &png(PageExportFormat::Svg, 150.0));
    let text = std::fs::read_to_string(&svg).unwrap();
    let doc = roxmltree::Document::parse(&text).unwrap();
    let texts: Vec<String> = doc
        .descendants()
        .filter(|n| n.has_tag_name("text"))
        .map(|n| {
            n.descendants()
                .filter(|d| d.is_text())
                .filter_map(|d| d.text())
                .collect()
        })
        .collect();
    assert!(
        texts
            .iter()
            .any(|t| t.contains(&format!("Sources: {OVERTURE_OSM}")) && t.contains(NATURAL_EARTH)),
        "{texts:?}"
    );

    let test = "an_attribution_block_exports_its_credits_as_svg_and_pdf_text";
    if !pdf_text_tools(test) {
        return;
    }
    let pdf = dir.path().join("credits.pdf");
    export(&s, &page, &pdf, &png(PageExportFormat::Pdf, 150.0));
    qpdf_check(&pdf);
    let printed = tool_stdout("pdftotext", &[pdf.as_os_str(), "-".as_ref()]);
    let lines: Vec<&str> = printed
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .collect();
    assert!(
        lines.contains(&format!("Sources: {OVERTURE_OSM}").as_str()),
        "{printed}"
    );
    assert!(lines.contains(&NATURAL_EARTH), "{printed}");
}
