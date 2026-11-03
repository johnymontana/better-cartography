//! #840's acceptance through the real binary: #837's rectangle on an A4 page
//! exported with `carto page export` at 72, 150 and 300 dpi is the same
//! physical size (pHYs) and the rectangle is in the same place; the SVG is
//! in mm with a viewBox in points; a page that does not exist fails and
//! writes nothing. #848: the same page as a PDF passes `qpdf --check`, has
//! its boxes and rasterizes as the PNG does; #857: a page with a title, a
//! Greek and a Japanese line exports to PDF, and `pdftotext` reads them.
use std::path::Path;
use std::process::Command;

fn run(args: &[&str]) -> std::process::Output {
    Command::new(env!("CARGO_BIN_EXE_carto"))
        .env("CARTO_JOB_JOURNAL_DIR", "")
        .args(args)
        .output()
        .unwrap()
}

fn carto(args: &[&str]) -> Vec<String> {
    let output = run(args);
    assert!(
        output.status.success(),
        "carto {args:?}: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8(output.stdout)
        .unwrap()
        .lines()
        .map(str::to_owned)
        .collect()
}

fn path(p: &Path) -> &str {
    p.to_str().unwrap()
}

/// (width, height, pixels per metre, RGB rows) of a PNG.
fn decode(file: &Path) -> (u32, u32, u32, Vec<u8>) {
    let decoder = png::Decoder::new(std::io::BufReader::new(std::fs::File::open(file).unwrap()));
    let mut reader = decoder.read_info().unwrap();
    let dims = reader.info().pixel_dims.expect("pHYs");
    assert_eq!(dims.unit, png::Unit::Meter);
    let mut buf = vec![0; reader.output_buffer_size().unwrap()];
    let info = reader.next_frame(&mut buf).unwrap();
    assert_eq!(info.color_type, png::ColorType::Rgb);
    buf.truncate(info.buffer_size());
    (info.width, info.height, dims.xppu, buf)
}

#[test]
fn a_page_exports_from_the_cli_at_its_physical_size() {
    let dir = tempfile::tempdir().unwrap();
    let package = dir.path().join("a.bcarto");
    let p = path(&package);
    carto(&["new", p]);
    carto(&["page", "add", p, "--size", "A4"]);
    carto(&[
        "art",
        "add",
        p,
        "rect",
        "--page",
        "1",
        "--at",
        "20mm,20mm",
        "--size",
        "50mm,30mm",
        "--fill",
        "#c33",
    ]);
    for dpi in [72u32, 150, 300] {
        let out = dir.path().join(format!("p{dpi}.png"));
        let lines = carto(&[
            "page",
            "export",
            p,
            "--page",
            "1",
            "--out",
            path(&out),
            "--dpi",
            &dpi.to_string(),
        ]);
        let (w, h, ppm, rgb) = decode(&out);
        let side = |mm: f64| (mm / 25.4 * f64::from(dpi)).round() as u32;
        assert_eq!((w, h), (side(210.0), side(297.0)));
        assert_eq!(
            lines,
            [format!(
                "wrote {} ({w}×{h} px at {dpi} dpi, 210×297 mm)",
                out.display()
            )]
        );
        assert_eq!(ppm, (f64::from(dpi) / 0.0254).round() as u32);
        // The pixel at the rectangle's centre (45 mm, 35 mm) is red, and
        // one 1 mm outside its left edge (19 mm) is paper, at every dpi.
        let at = |x_mm: f64, y_mm: f64| {
            let (x, y) = (
                (x_mm / 25.4 * f64::from(dpi)) as usize,
                (y_mm / 25.4 * f64::from(dpi)) as usize,
            );
            let i = (y * w as usize + x) * 3;
            [rgb[i], rgb[i + 1], rgb[i + 2]]
        };
        assert_eq!(at(45.0, 35.0), [0xcc, 0x33, 0x33]);
        assert_eq!(at(19.0, 35.0), [0xff, 0xff, 0xff]);
        assert_eq!(at(45.0, 51.0), [0xff, 0xff, 0xff]);
    }
    let svg = dir.path().join("p.svg");
    let lines = carto(&["page", "export", p, "--page", "1", "-o", path(&svg)]);
    assert_eq!(lines, [format!("wrote {} (210×297 mm)", svg.display())]);
    let text = std::fs::read_to_string(&svg).unwrap();
    assert!(
        text.contains("width=\"210mm\" height=\"297mm\" viewBox=\"0 0 595.2756 841.8898\""),
        "{text}"
    );
    assert!(text.contains("matrix(1 0 0 1 56.6929 56.6929)"), "{text}");
    // JSON, by page id.
    let pages = carto(&["page", "list", p, "--json"]);
    let pages: serde_json::Value = serde_json::from_str(&pages[0]).unwrap();
    let id = pages[0]["id"].as_str().unwrap();
    let json = carto(&[
        "page",
        "export",
        p,
        "--page",
        id,
        "-o",
        path(&dir.path().join("j.png")),
        "--json",
    ]);
    let done: serde_json::Value = serde_json::from_str(&json[0]).unwrap();
    assert_eq!(done["page_id"], id);
    assert_eq!(
        (done["width_px"].as_u64(), done["dpi"].as_f64()),
        (Some(1240), Some(150.0))
    );

    // Refusals write nothing.
    let before = std::fs::read_dir(dir.path()).unwrap().count();
    for (args, words) in [
        (vec!["--page", "2", "-o", "x.png"], "there is no page 2"),
        (
            vec!["--page", "1", "-o", "x.gif"],
            "must end in .png, .svg or .pdf",
        ),
        (
            vec!["--page", "1", "-o", "x.svg", "--dpi", "300"],
            "--dpi applies to a PNG",
        ),
        (
            vec!["--page", "1", "-o", "x.png", "--dpi", "0"],
            "resolution",
        ),
    ] {
        let out_dir = dir.path().to_str().unwrap().to_string();
        let args: Vec<String> = args
            .iter()
            .map(|a| {
                if a.starts_with("x.") {
                    format!("{out_dir}/{a}")
                } else {
                    a.to_string()
                }
            })
            .collect();
        let mut full = vec!["page", "export", p];
        full.extend(args.iter().map(String::as_str));
        let output = run(&full);
        assert!(!output.status.success(), "{full:?}");
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(stderr.contains(words), "{full:?}: {stderr}");
    }
    assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), before);
}

/// Whether `tool --version`-style `arg` runs.
fn has(tool: &str, arg: &str) -> bool {
    Command::new(tool).arg(arg).output().is_ok()
}

#[test]
fn a_page_exports_as_pdf_from_the_cli() {
    let dir = tempfile::tempdir().unwrap();
    let package = dir.path().join("a.bcarto");
    let p = path(&package);
    carto(&["new", p]);
    carto(&["page", "add", p, "--size", "A4"]);
    carto(&[
        "art",
        "add",
        p,
        "rect",
        "--page",
        "1",
        "--at",
        "20mm,20mm",
        "--size",
        "50mm,30mm",
        "--fill",
        "#c33",
    ]);
    let pdf = dir.path().join("p.pdf");
    let lines = carto(&["page", "export", p, "--page", "1", "--out", path(&pdf)]);
    assert_eq!(lines, [format!("wrote {} (210×297 mm)", pdf.display())]);
    let bytes = std::fs::read(&pdf).unwrap();
    assert!(bytes.starts_with(b"%PDF-1.7"));
    let json = carto(&[
        "page",
        "export",
        p,
        "--page",
        "1",
        "-o",
        path(&pdf),
        "--json",
    ]);
    let done: serde_json::Value = serde_json::from_str(&json[0]).unwrap();
    assert_eq!(done["format"], "pdf");
    assert!(done["dpi"].is_null() && done["width_px"].is_null());

    if has("qpdf", "--version") && has("pdfinfo", "-v") && has("pdftoppm", "-v") {
        let check = Command::new("qpdf")
            .arg("--check")
            .arg(&pdf)
            .output()
            .unwrap();
        assert!(
            check.status.success(),
            "{}",
            String::from_utf8_lossy(&check.stdout)
        );
        let info = Command::new("pdfinfo")
            .arg("-box")
            .arg(&pdf)
            .output()
            .unwrap();
        let info = String::from_utf8(info.stdout).unwrap();
        assert!(
            info.lines()
                .any(|l| l.split_whitespace().collect::<Vec<_>>()
                    == ["MediaBox:", "0.00", "0.00", "595.28", "841.89"]),
            "{info}"
        );
        // Poppler at the PNG's 150 dpi size, against the PNG export.
        let png = dir.path().join("p.png");
        carto(&[
            "page",
            "export",
            p,
            "--page",
            "1",
            "--out",
            path(&png),
            "--dpi",
            "150",
        ]);
        let raster = dir.path().join("poppler");
        let status = Command::new("pdftoppm")
            .args([
                "-png",
                "-singlefile",
                "-scale-to-x",
                "1240",
                "-scale-to-y",
                "1754",
            ])
            .arg(&pdf)
            .arg(&raster)
            .status()
            .unwrap();
        assert!(status.success());
        let reference = carto_testkit::golden::read_png(&png).unwrap();
        let actual = carto_testkit::golden::read_png(&raster.with_extension("png")).unwrap();
        assert_ne!(reference.rgba, actual.rgba, "two renderers, two rasters");
        let score = carto_testkit::golden::dssim(&reference.rgba, &actual.rgba, 1240, 1754);
        eprintln!("pdftoppm vs PNG at 150 dpi: DSSIM {score:e}");
        assert!(score <= carto_testkit::golden::THRESHOLD, "DSSIM {score}");
    } else {
        eprintln!("skipped a_page_exports_as_pdf_from_the_cli: no poppler/qpdf");
    }

    // Text (#857): the title, a Greek and a Japanese line, written with
    // their fonts embedded, and the text comes back out.
    for (at, text, font, size, align) in [
        ("30mm,25mm", "Larkspur Range", "Georgia", "48pt", "left"),
        (
            "105mm,60mm",
            "Ålesund · Ὄλυμπος",
            "Helvetica",
            "18pt",
            "center",
        ),
        ("105mm,70mm", "槍ヶ岳", "Helvetica", "18pt", "center"),
    ] {
        carto(&[
            "art", "add", p, "text", "--page", "1", "--at", at, "--text", text, "--font", font,
            "--size", size, "--align", align,
        ]);
    }
    let refused = dir.path().join("t.pdf");
    let lines = carto(&["page", "export", p, "--page", "1", "--out", path(&refused)]);
    assert_eq!(lines, [format!("wrote {} (210×297 mm)", refused.display())]);
    if has("pdftotext", "-v") && has("pdffonts", "-v") {
        let text = Command::new("pdftotext")
            .arg(&refused)
            .arg("-")
            .output()
            .unwrap();
        let text = String::from_utf8(text.stdout).unwrap();
        for line in ["Larkspur Range", "Ålesund · Ὄλυμπος", "槍ヶ岳"] {
            assert!(text.contains(line), "{line:?} in {text:?}");
        }
        let fonts = Command::new("pdffonts").arg(&refused).output().unwrap();
        let fonts = String::from_utf8(fonts.stdout).unwrap();
        assert!(fonts.contains("+Georgia"), "{fonts}");
    } else {
        eprintln!(
            "skipped the PDF text check in a_page_exports_as_pdf_from_the_cli: no poppler/qpdf"
        );
    }
    std::fs::remove_file(&refused).unwrap();
    let output = run(&[
        "page",
        "export",
        p,
        "--page",
        "1",
        "--out",
        path(&refused),
        "--dpi",
        "300",
    ]);
    assert!(!output.status.success());
    assert!(String::from_utf8_lossy(&output.stderr).contains("--dpi applies to a PNG"));
    assert!(!refused.exists());
}

/// #863: `--pages` writes several pages into one PDF, each its own size,
/// in the order given (`1-2`, `2,1`, `all`); it needs a `.pdf` and
/// excludes `--page`, and one of them is required.
#[test]
fn several_pages_export_to_one_pdf_from_the_cli() {
    let dir = tempfile::tempdir().unwrap();
    let package = dir.path().join("a.bcarto");
    let p = path(&package);
    carto(&["new", p]);
    carto(&["page", "add", p, "--size", "A2", "--name", "Poster"]);
    carto(&["page", "add", p, "--size", "A4", "--name", "Back"]);
    let pdf = dir.path().join("d.pdf");
    let lines = carto(&["page", "export", p, "--pages", "1-2", "--out", path(&pdf)]);
    assert_eq!(
        lines,
        [
            format!("wrote {} (2 pages)", pdf.display()),
            "page 1 Poster 420×594 mm 0 layers".into(),
            "page 2 Back 210×297 mm 0 layers".into(),
        ]
    );
    let json = carto(&[
        "page",
        "export",
        p,
        "--pages",
        "2,1",
        "--out",
        path(&pdf),
        "--json",
    ]);
    let done: serde_json::Value = serde_json::from_str(&json[0]).unwrap();
    let names: Vec<&str> = (done["pages"].as_array().unwrap().iter())
        .map(|p| p["name"].as_str().unwrap())
        .collect();
    assert_eq!(names, ["Back", "Poster"]);
    let all = carto(&["page", "export", p, "--pages", "all", "--out", path(&pdf)]);
    assert_eq!(all[0], format!("wrote {} (2 pages)", pdf.display()));

    let fails = |args: &[&str], says: &str| {
        let out = run(args);
        assert!(!out.status.success(), "{args:?}");
        let err = String::from_utf8_lossy(&out.stderr);
        assert!(err.contains(says), "{args:?}: {err}");
    };
    let png = dir.path().join("d.png");
    fails(
        &["page", "export", p, "--pages", "1-2", "--out", path(&png)],
        "must end in .pdf",
    );
    fails(
        &[
            "page",
            "export",
            p,
            "--page",
            "1",
            "--pages",
            "1-2",
            "--out",
            path(&pdf),
        ],
        "cannot be used with",
    );
    fails(&["page", "export", p, "--out", path(&pdf)], "--page");
    fails(
        &["page", "export", p, "--pages", "1-3", "--out", path(&pdf)],
        "there is no page 3",
    );
    assert!(!png.exists());

    if has("pdfinfo", "-v") && has("qpdf", "--version") {
        let check = Command::new("qpdf")
            .arg("--check")
            .arg(&pdf)
            .output()
            .unwrap();
        assert!(check.status.success());
        let info = Command::new("pdfinfo")
            .args(["-f", "1", "-l", "2", "-box"])
            .arg(&pdf)
            .output()
            .unwrap();
        let info = String::from_utf8(info.stdout).unwrap();
        let sizes: Vec<String> = info
            .lines()
            .filter(|l| l.starts_with("Page ") && l.contains(" size:"))
            .map(|l| l.split_whitespace().collect::<Vec<_>>().join(" "))
            .collect();
        assert_eq!(
            sizes,
            [
                "Page 1 size: 1190.55 x 1683.78 pts (A2)",
                "Page 2 size: 595.276 x 841.89 pts (A4)"
            ],
            "{info}"
        );
    } else {
        eprintln!(
            "skipped the pdfinfo check of several_pages_export_to_one_pdf_from_the_cli: no poppler/qpdf"
        );
    }
}

/// A georeference applies to one explicit frame or a page with one frame.
/// A refusal to georeference a composite must still allow its ordinary PNG.
#[test]
fn frame_raster_export_preserves_the_selected_scope() {
    let dir = tempfile::tempdir().unwrap();
    let package = dir.path().join("rotated.bcarto");
    let p = path(&package);
    carto(&["new", p, "--crs", "EPSG:32632"]);
    carto(&["page", "add", p, "--size", "A4"]);
    let frame = |center: &str| {
        let lines = carto(&[
            "art",
            "add",
            p,
            "frame",
            "--page",
            "1",
            "--size",
            "72pt,54pt",
            "--center",
            center,
            "--scale",
            "25000",
            "--rotation",
            "30",
        ]);
        lines[0].split_whitespace().nth(2).unwrap().to_owned()
    };
    let first = frame("652049,5207105");
    let _inset = frame("658000,5207105");
    let tiff = dir.path().join("frame.tif");
    let lines = carto(&[
        "page",
        "export",
        p,
        "--frame",
        &first,
        "--world-file",
        "--dpi",
        "72",
        "-o",
        path(&tiff),
        "--json",
    ]);
    let report: serde_json::Value = serde_json::from_str(&lines[0]).unwrap();
    assert_eq!(report["frame_id"], first);
    assert_eq!(report["frame_only"], true);
    assert_eq!(report["width"], 72);
    assert_eq!(report["height"], 54);
    assert!(report["geo_transform"][2].as_f64().unwrap() > 0.);
    assert!(tiff.with_extension("tfw").is_file() && tiff.with_extension("prj").is_file());
    let prior = std::fs::read(&tiff).unwrap();
    let denied = run(&["page", "export", p, "--page", "1", "-o", path(&tiff)]);
    assert!(!denied.status.success());
    assert!(
        String::from_utf8(denied.stderr)
            .unwrap()
            .contains("multiple map frames")
    );
    assert_eq!(std::fs::read(&tiff).unwrap(), prior);
    let png = dir.path().join("page.png");
    carto(&[
        "page",
        "export",
        p,
        "--page",
        "1",
        "--dpi",
        "72",
        "-o",
        path(&png),
    ]);
    let image = std::fs::read(&png).unwrap();
    let rejected = run(&[
        "page",
        "export",
        p,
        "--page",
        "1",
        "--world-file",
        "-o",
        path(&png),
    ]);
    assert!(!rejected.status.success());
    assert!(
        String::from_utf8(rejected.stderr)
            .unwrap()
            .contains("multiple map frames")
    );
    assert!(!png.with_extension("pgw").exists());
    // A PRJ may belong to a same-basename vector layer. It is preserved.
    std::fs::write(png.with_extension("prj"), b"vector SRS").unwrap();
    carto(&[
        "page",
        "export",
        p,
        "--page",
        "1",
        "--dpi",
        "72",
        "-o",
        path(&png),
    ]);
    assert_eq!(
        std::fs::read(png.with_extension("prj")).unwrap(),
        b"vector SRS"
    );
    for suffix in ["pgw", "pngw", "wld"] {
        let sidecar = png.with_extension(suffix);
        let previous = b"2\n0\n0\n-2\n11\n19\n";
        std::fs::write(&sidecar, previous).unwrap();
        let denied = run(&[
            "page",
            "export",
            p,
            "--page",
            "1",
            "--dpi",
            "72",
            "-o",
            path(&png),
        ]);
        assert!(!denied.status.success());
        assert!(
            String::from_utf8(denied.stderr)
                .unwrap()
                .contains("existing world file")
        );
        assert_eq!(std::fs::read(&png).unwrap(), image);
        assert_eq!(std::fs::read(&sidecar).unwrap(), previous);
        std::fs::remove_file(sidecar).unwrap();
    }
    let stale = b"<PAMDataset><SRS>EPSG:4326</SRS><GeoTransform>-114,1,0,49,0,-1</GeoTransform></PAMDataset>";
    for (file, selector, value) in [(&png, "--page", "1"), (&tiff, "--frame", &*first)] {
        let previous = std::fs::read(file).unwrap();
        let pam = file.with_added_extension("aux.xml");
        std::fs::write(&pam, stale).unwrap();
        let denied = run(&[
            "page",
            "export",
            p,
            selector,
            value,
            "--dpi",
            "72",
            "-o",
            path(file),
        ]);
        assert!(!denied.status.success());
        assert!(
            String::from_utf8(denied.stderr)
                .unwrap()
                .contains("existing GDAL auxiliary metadata")
        );
        assert_eq!(std::fs::read(file).unwrap(), previous);
        assert_eq!(std::fs::read(pam).unwrap(), stale);
    }
}
