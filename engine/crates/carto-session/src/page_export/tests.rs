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
            fill: Some(RED),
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
    for format in [PageExportFormat::Png, PageExportFormat::Svg] {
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
    // Only the two kept files: no staging directory or partial file is left.
    let names: Vec<_> = std::fs::read_dir(dir.path())
        .unwrap()
        .map(|e| e.unwrap().file_name().into_string().unwrap())
        .collect();
    assert_eq!(names.len(), 2, "{names:?}");
    let jobs = s.jobs().list();
    assert_eq!(jobs.len(), 4);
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
    assert_eq!(PageExportFormat::from_path(Path::new("b.pdf")), None);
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
                fill: Some(Color::rgb(0x1a, 0x2b, 0x3c)),
                index: None,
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
