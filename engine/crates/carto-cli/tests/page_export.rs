//! #840's acceptance through the real binary: #837's rectangle on an A4 page
//! exported with `carto page export` at 72, 150 and 300 dpi is the same
//! physical size (pHYs) and the rectangle is in the same place; the SVG is
//! in mm with a viewBox in points; a page that does not exist fails and
//! writes nothing.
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
            vec!["--page", "1", "-o", "x.pdf"],
            "must end in .png or .svg",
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
