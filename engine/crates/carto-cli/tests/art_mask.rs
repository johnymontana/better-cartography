//! #882's acceptance through the real binary: a red rectangle and a group
//! of four grey bands (white to black) grouped, `carto art mask make
//! <group> --by <bands> --luminance`, the page exported to a PNG faded band
//! by band and an SVG with a `<mask>`; `carto art mask set` inverts it;
//! the PNG and the SVG drawn by resvg agree within #839's frozen raster
//! tolerances (M5-03); `--no-clip` keeps what the mask does not cover;
//! `carto art mask release` restores the unmasked pages exactly; cyclic and
//! other refused edits leave `project.json` byte-identical; and PDF export
//! of the masked page is refused naming #900.
use std::path::Path;
use std::process::Command;

use serde_json::Value;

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

fn json_of(args: &[&str]) -> Value {
    let lines = carto(args);
    assert_eq!(lines.len(), 1, "{lines:?}");
    serde_json::from_str(&lines[0]).unwrap_or_else(|e| panic!("{}: {e}", lines[0]))
}

fn path(p: &Path) -> &str {
    p.to_str().unwrap()
}

fn project_json(package: &str) -> String {
    std::fs::read_to_string(Path::new(package).join("project.json")).unwrap()
}

fn pages(package: &str) -> Value {
    let project: Value = serde_json::from_str(&project_json(package)).unwrap();
    project["pages"].clone()
}

/// The refusal `carto` prints for `args`, with `project.json` unchanged.
fn refused(package: &str, args: &[&str]) -> String {
    let before = project_json(package);
    let output = run(args);
    assert!(!output.status.success(), "carto {args:?} succeeded");
    assert_eq!(project_json(package), before, "carto {args:?} changed it");
    String::from_utf8_lossy(&output.stderr).into_owned()
}

/// The RGB of pixel (x, y) of a PNG.
fn pixel(file: &Path, x: u32, y: u32) -> [u8; 3] {
    let decoder = png::Decoder::new(std::io::BufReader::new(std::fs::File::open(file).unwrap()));
    let mut reader = decoder.read_info().unwrap();
    let mut buf = vec![0; reader.output_buffer_size().unwrap()];
    let info = reader.next_frame(&mut buf).unwrap();
    let channels = info.color_type.samples();
    let at = (y as usize * info.width as usize + x as usize) * channels;
    [buf[at], buf[at + 1], buf[at + 2]]
}

/// Red (#cc3333) kept by `l` of 1 over white.
fn faded(l: f64) -> [u8; 3] {
    let mix = |c: f64| (c * l + 255.0 * (1.0 - l)).round() as u8;
    [mix(204.0), mix(51.0), mix(51.0)]
}

fn near(a: [u8; 3], b: [u8; 3]) -> bool {
    a.iter().zip(b).all(|(x, y)| x.abs_diff(y) <= 6)
}

/// The SVG at `svg` drawn by resvg on white at one pixel a point, against
/// the PNG at `png` (exported at 72 dpi), within #839's frozen raster
/// tolerances: DSSIM and hard-edge alpha (M5-03).
fn svg_matches_png(svg: &Path, png: &Path) {
    use resvg::{tiny_skia, usvg};
    let reference = carto_testkit::golden::read_png(png).unwrap();
    let text = std::fs::read_to_string(svg).unwrap();
    let tree = usvg::Tree::from_str(&text, &usvg::Options::default()).unwrap();
    let mut pixmap = tiny_skia::Pixmap::new(reference.width, reference.height).unwrap();
    pixmap.fill(tiny_skia::Color::WHITE);
    // The SVG is sized in millimetres, which resvg draws at 96 dpi; draw
    // its point viewBox one pixel a point instead, as the PNG at 72 dpi.
    let scale = tiny_skia::Transform::from_scale(72.0 / 96.0, 72.0 / 96.0);
    resvg::render(&tree, scale, &mut pixmap.as_mut());
    let rgba = pixmap
        .pixels()
        .iter()
        .flat_map(|p| {
            let c = p.demultiply();
            [c.red(), c.green(), c.blue(), c.alpha()]
        })
        .collect();
    let actual = carto_testkit::golden::Image {
        width: reference.width,
        height: reference.height,
        rgba,
    };
    carto_testkit::tolerance::raster(&reference, &actual).assert("masked page, SVG against PNG");
}

fn export_png(p: &str, png: &Path) {
    carto(&[
        "page",
        "export",
        p,
        "--page",
        "1",
        "--out",
        path(png),
        "--dpi",
        "72",
    ]);
}

#[test]
fn mask_make_exports_faded_png_and_svg_and_release_restores() {
    let dir = tempfile::tempdir().unwrap();
    let package = dir.path().join("a.bcarto");
    let p = path(&package);
    carto(&["new", p]);
    carto(&["page", "add", p, "--size", "A4"]);
    let rect = |at: &str, size: &str, fill: &str| {
        let r = json_of(&[
            "art", "add", p, "rect", "--page", "1", "--at", at, "--size", size, "--fill", fill,
            "--json",
        ]);
        r["node"]["id"].as_str().unwrap().to_string()
    };
    let red = rect("100pt,100pt", "200pt,100pt", "#cc3333");
    // Four bands, 50 pt each: white, light grey, dark grey, black.
    let bands: Vec<String> = ["#ffffff", "#aaaaaa", "#555555", "#000000"]
        .iter()
        .enumerate()
        .map(|(i, fill)| rect(&format!("{}pt,100pt", 100 + 50 * i), "50pt,100pt", fill))
        .collect();
    let mut args = vec!["art", "group", p];
    args.extend(bands.iter().map(String::as_str));
    args.push("--json");
    let bands_group = json_of(&args)["node"]["id"].as_str().unwrap().to_string();
    let group = json_of(&["art", "group", p, &red, &bands_group, "--json"]);
    let g = group["node"]["id"].as_str().unwrap().to_string();
    let before_mask = pages(p);

    // Refusals: a node outside the group, the group itself (a cycle), a
    // band inside the band group (not directly in it), a non-group, and set
    // without a mask.
    let outside = rect("400pt,400pt", "10pt,10pt", "#000000");
    let error = refused(p, &["art", "mask", "make", p, &g, "--by", &outside]);
    assert!(error.contains("not directly in “Group 2”"), "{error}");
    let error = refused(p, &["art", "mask", "make", p, &g, "--by", &g]);
    assert!(error.contains("not directly in “Group 2”"), "{error}");
    let error = refused(p, &["art", "mask", "make", p, &g, "--by", &bands[0]]);
    assert!(error.contains("not directly in “Group 2”"), "{error}");
    // The band group cannot be masked by the group it is in.
    let error = refused(p, &["art", "mask", "make", p, &bands_group, "--by", &g]);
    assert!(error.contains("not directly in “Group 1”"), "{error}");
    let error = refused(p, &["art", "mask", "make", p, &red]);
    assert!(error.contains("not a group"), "{error}");
    let error = refused(p, &["art", "mask", "set", p, &g, "--invert"]);
    assert!(error.contains("has no mask"), "{error}");
    carto(&["art", "remove", p, &outside]);
    assert_eq!(pages(p), before_mask);

    let made = carto(&[
        "art",
        "mask",
        "make",
        p,
        &g,
        "--by",
        &bands_group,
        "--luminance",
    ]);
    assert!(made[0].starts_with("masked 1.1 "), "{made:?}");
    assert!(
        made[0].contains(&format!(" mask {bands_group} luminance fill")),
        "{made:?}"
    );
    let list = carto(&["art", "list", p]);
    assert!(
        list[0].contains(&format!(" mask {bands_group} luminance")),
        "{list:?}"
    );

    // The mask child cannot leave the group while it masks.
    let error = refused(p, &["art", "remove", p, &bands_group]);
    assert!(
        error.contains("“Group 1” is the mask of “Group 2”; release the mask first"),
        "{error}"
    );
    let error = refused(p, &["art", "reparent", p, &bands_group]);
    assert!(error.contains("release the mask first"), "{error}");

    // Exported at 72 dpi, one pixel a point: red kept by each band's
    // luminance, the bands themselves not drawn.
    let png = dir.path().join("p.png");
    let svg = dir.path().join("p.svg");
    export_png(p, &png);
    for (x, l) in [
        (125, 1.0),
        (175, 170.0 / 255.0),
        (225, 85.0 / 255.0),
        (275, 0.0),
    ] {
        let got = pixel(&png, x, 150);
        assert!(near(got, faded(l)), "x {x}: {got:?}, want {:?}", faded(l));
    }
    carto(&["page", "export", p, "--page", "1", "--out", path(&svg)]);
    let text = std::fs::read_to_string(&svg).unwrap();
    assert!(
        text.contains("<mask id=\"mask-1\" maskUnits=\"userSpaceOnUse\""),
        "{text}"
    );
    assert!(text.contains("mask=\"url(#mask-1)\""), "{text}");
    // The bands are in the mask, in the defs, not in the body.
    let (defs, body) = text.split_once("</defs>").unwrap();
    assert!(defs.contains("fill=\"#aaaaaa\""), "{text}");
    assert!(!body.contains("fill=\"#aaaaaa\""), "{text}");
    svg_matches_png(&svg, &png);

    // PDF export is refused until #900, writing nothing.
    let pdf = dir.path().join("p.pdf");
    let error = refused(
        p,
        &["page", "export", p, "--page", "1", "--out", path(&pdf)],
    );
    assert!(
        error.contains("opacity and luminance masks in PDF arrive with #900"),
        "{error}"
    );
    assert!(!pdf.exists());

    // Inverted: the black band keeps red, the white one hides it.
    let set = carto(&["art", "mask", "set", p, &g, "--invert"]);
    assert!(set[0].starts_with("changed 1.1 "), "{set:?}");
    assert!(set[0].contains(" luminance inverted fill"), "{set:?}");
    export_png(p, &png);
    assert!(near(pixel(&png, 125, 150), faded(0.0)));
    assert!(near(pixel(&png, 275, 150), faded(1.0)));
    let unchanged = carto(&["art", "mask", "set", p, &g, "--invert"]);
    assert!(unchanged[0].starts_with("unchanged 1.1 "), "{unchanged:?}");
    // Unclipped: the bands cover the whole rectangle, so it fades as
    // before, and the SVG still matches. An alpha mask that does not clip
    // is refused.
    let set = carto(&["art", "mask", "set", p, &g, "--no-invert", "--no-clip"]);
    assert!(set[0].contains(" luminance unclipped fill"), "{set:?}");
    export_png(p, &png);
    assert!(near(pixel(&png, 175, 150), faded(170.0 / 255.0)));
    carto(&["page", "export", p, "--page", "1", "--out", path(&svg)]);
    svg_matches_png(&svg, &png);
    let error = refused(p, &["art", "mask", "set", p, &g, "--alpha"]);
    assert!(error.contains("an alpha mask always clips"), "{error}");
    carto(&["art", "mask", "set", p, &g, "--clip", "--invert"]);
    // Alpha: every band is opaque, so red everywhere.
    carto(&["art", "mask", "set", p, &g, "--alpha", "--no-invert"]);
    export_png(p, &png);
    assert!(near(pixel(&png, 275, 150), faded(1.0)));

    // Release: every child draws again, and the pages are as before.
    let released = carto(&["art", "mask", "release", p, &g]);
    assert!(released[0].starts_with("released 1.1 "), "{released:?}");
    assert!(!released[0].contains(" mask "), "{released:?}");
    assert_eq!(pages(p), before_mask);
    let unchanged = carto(&["art", "mask", "release", p, &g]);
    assert!(unchanged[0].starts_with("unchanged 1.1 "), "{unchanged:?}");
    export_png(p, &png);
    // The bands draw over the red rectangle again.
    assert_eq!(pixel(&png, 175, 150), [0xaa, 0xaa, 0xaa]);
    carto(&["page", "export", p, "--page", "1", "--out", path(&svg)]);
    assert!(!std::fs::read_to_string(&svg).unwrap().contains("<mask"));

    // --json prints the record the FFI and the row return.
    let record = json_of(&[
        "art", "mask", "make", p, &g, "--alpha", "--invert", "--json",
    ]);
    assert_eq!(
        record["node"]["kind"]["mask"],
        serde_json::json!({"by": bands_group, "kind": "alpha", "invert": true})
    );
}
