//! #879's acceptance through the real binary: two rectangles and an
//! ellipse path grouped, `carto art clip make <group> --by <ellipse>`, and
//! the page exported to PNG and SVG clipped to the ellipse (the SVG with a
//! `<clipPath>`); `carto art clip release` restores the unclipped pages
//! exactly, and refused edits leave `project.json` byte-identical.
use std::path::Path;
use std::process::Command;

use serde_json::Value;

/// An ellipse of radii 100 × 60 pt centred on (100, 60) in its own space,
/// as four cubic arcs (path data takes no arcs).
const ELLIPSE: &str = "M 200 60 C 200 93.14 155.23 120 100 120 C 44.77 120 0 93.14 0 60 \
                       C 0 26.86 44.77 0 100 0 C 155.23 0 200 26.86 200 60 Z";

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

const RED: [u8; 3] = [0xcc, 0x33, 0x33];
const BLUE: [u8; 3] = [0x33, 0x66, 0x99];
const WHITE: [u8; 3] = [255, 255, 255];

#[test]
fn clip_make_exports_clipped_png_and_svg_and_release_restores() {
    let dir = tempfile::tempdir().unwrap();
    let package = dir.path().join("a.bcarto");
    let p = path(&package);
    carto(&["new", p]);
    carto(&["page", "add", p, "--size", "A4"]);
    let rect = |at: &str, fill: &str| {
        let r = json_of(&[
            "art",
            "add",
            p,
            "rect",
            "--page",
            "1",
            "--at",
            at,
            "--size",
            "120pt,160pt",
            "--fill",
            fill,
            "--json",
        ]);
        r["node"]["id"].as_str().unwrap().to_string()
    };
    let red = rect("100pt,100pt", "#cc3333");
    let blue = rect("220pt,100pt", "#336699");
    let ellipse = json_of(&[
        "art",
        "add",
        p,
        "path",
        "--page",
        "1",
        "--svg-d",
        ELLIPSE,
        "--at",
        "120pt,120pt",
        "--name",
        "Ellipse",
        "--stroke",
        "#000000",
        "--json",
    ])["node"]["id"]
        .as_str()
        .unwrap()
        .to_string();
    let group = json_of(&["art", "group", p, &red, &blue, &ellipse, "--json"]);
    let g = group["node"]["id"].as_str().unwrap().to_string();
    let before_clip = pages(p);

    // Refusals: a node outside the group, a non-group.
    let outside = rect("400pt,400pt", "#000000");
    let before_refusals = pages(p);
    let error = refused(p, &["art", "clip", "make", p, &g, "--by", &outside]);
    assert!(error.contains("not directly in “Group 1”"), "{error}");
    let error = refused(p, &["art", "clip", "make", p, &red]);
    assert!(error.contains("not a group"), "{error}");
    carto(&["art", "remove", p, &outside]);
    assert_ne!(pages(p), before_refusals);
    assert_eq!(pages(p), before_clip);

    let made = carto(&["art", "clip", "make", p, &g, "--by", &ellipse]);
    assert!(made[0].starts_with("clipped 1.1 "), "{made:?}");
    assert!(made[0].contains(&format!(" clip {ellipse}")), "{made:?}");
    // The group's bounds are the ellipse's: (120, 120)–(320, 240) pt.
    assert!(
        made[0].contains("bounds 42.33,42.33–112.89,84.67 mm"),
        "{made:?}"
    );
    let list = carto(&["art", "list", p]);
    assert!(list[0].contains(&format!(" clip {ellipse}")), "{list:?}");

    // The clip child cannot leave the group while it clips.
    let error = refused(p, &["art", "remove", p, &ellipse]);
    assert!(
        error.contains("“Ellipse” is the clipping path of “Group 1”; release the clip first"),
        "{error}"
    );
    let error = refused(p, &["art", "reparent", p, &ellipse]);
    assert!(error.contains("release the clip first"), "{error}");

    // Exported: at 72 dpi one pixel is one point. The ellipse is centred
    // on (220, 180) with radii 100 × 60; red covers x 100–220, blue
    // 220–340, y 100–260.
    let png = dir.path().join("p.png");
    let svg = dir.path().join("p.svg");
    carto(&[
        "page",
        "export",
        p,
        "--page",
        "1",
        "--out",
        path(&png),
        "--dpi",
        "72",
    ]);
    carto(&["page", "export", p, "--page", "1", "--out", path(&svg)]);
    for (x, y, want) in [
        (160, 180, RED),
        (280, 180, BLUE),
        (105, 105, WHITE),
        (335, 255, WHITE),
        (220, 250, WHITE),
    ] {
        assert_eq!(pixel(&png, x, y), want, "({x}, {y})");
    }
    let text = std::fs::read_to_string(&svg).unwrap();
    assert!(text.contains("<clipPath"), "{text}");
    assert!(text.contains("clip-path=\"url(#"), "{text}");
    // The ellipse's black stroke is not drawn.
    assert!(!text.contains("stroke=\"#000000\""), "{text}");

    // Release: every child draws again, and the pages are as before.
    let released = carto(&["art", "clip", "release", p, &g]);
    assert!(released[0].starts_with("released 1.1 "), "{released:?}");
    assert!(!released[0].contains(" clip "), "{released:?}");
    assert_eq!(pages(p), before_clip);
    let unchanged = carto(&["art", "clip", "release", p, &g]);
    assert!(unchanged[0].starts_with("unchanged 1.1 "), "{unchanged:?}");
    carto(&[
        "page",
        "export",
        p,
        "--page",
        "1",
        "--out",
        path(&png),
        "--dpi",
        "72",
    ]);
    assert_eq!(pixel(&png, 105, 105), RED);
    carto(&["page", "export", p, "--page", "1", "--out", path(&svg)]);
    let text = std::fs::read_to_string(&svg).unwrap();
    assert!(!text.contains("<clipPath"), "{text}");
    assert!(text.contains("stroke=\"#000000\""), "{text}");

    // --json prints the record the FFI and the row return.
    let record = json_of(&["art", "clip", "make", p, &g, "--json"]);
    assert_eq!(record["node"]["kind"]["clip"], ellipse);
}
