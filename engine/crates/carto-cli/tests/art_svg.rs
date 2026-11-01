//! #907's acceptance through the real binary: `carto art import-svg
//! a.bcarto icon.svg --page 1 --json` lists the imported elements and the
//! unsupported filter, the imported paths are edited with `art set
//! --svg-d`, the page exports to PNG with the icon drawn, a dry run leaves
//! the package alone, an external href is reported and not fetched, and a
//! malformed or oversized SVG fails with `project.json` byte-identical.
use std::path::Path;
use std::process::Command;

use serde_json::Value;

/// A 96 × 48 px icon (72 × 36 pt): a red square in a moved group, a blue
/// triangle under a blur filter, an image linked over the network.
const ICON: &str = r##"<?xml version="1.0" encoding="UTF-8"?>
<svg xmlns="http://www.w3.org/2000/svg" width="96" height="48" viewBox="0 0 96 48">
  <filter id="soft"><feGaussianBlur stdDeviation="1"/></filter>
  <g id="badge" transform="translate(8 8)">
    <rect id="plate" width="32" height="32" fill="#cc3333"/>
  </g>
  <path id="arrow" d="M 48 8 L 88 24 L 48 40 Z" fill="#336699" filter="url(#soft)"/>
  <image href="http://example.invalid/photo.png" width="10" height="10"/>
</svg>
"##;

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
fn an_svg_is_imported_edited_and_refused_from_the_cli() {
    let dir = tempfile::tempdir().unwrap();
    let package = dir.path().join("a.bcarto");
    let p = path(&package);
    let icon = dir.path().join("icon.svg");
    std::fs::write(&icon, ICON).unwrap();
    carto(&["new", p]);
    carto(&["page", "add", p, "--size", "A4"]);

    // A dry run reports and changes nothing.
    let before = project_json(p);
    let report = json_of(&["art", "import-svg", p, path(&icon), "--dry-run", "--json"]);
    assert_eq!(report["art_nodes"], 4);
    assert_eq!(project_json(p), before);

    // The import: one group at (100, 200) pt holding the badge group, the
    // plate and the arrow; the filter and the image are reported, the
    // image's href listed, not fetched.
    let result = json_of(&[
        "art",
        "import-svg",
        p,
        path(&icon),
        "--page",
        "1",
        "--at",
        "100pt,200pt",
        "--json",
    ]);
    let report = &result["report"];
    assert_eq!(report["size_pt"], serde_json::json!([72.0, 36.0]));
    let supported: Vec<(&str, &str)> = report["supported"]
        .as_array()
        .unwrap()
        .iter()
        .map(|e| (e["code"].as_str().unwrap(), e["tag"].as_str().unwrap()))
        .collect();
    assert_eq!(
        supported,
        [("path", "rect"), ("group", "g"), ("path", "path")],
        "{report}"
    );
    let unsupported = report["unsupported"].as_array().unwrap();
    let filter = unsupported.iter().find(|e| e["code"] == "filter").unwrap();
    assert!(
        filter["message"]
            .as_str()
            .unwrap()
            .contains("feGaussianBlur"),
        "{filter}"
    );
    assert!(unsupported.iter().any(|e| e["code"] == "image"));
    assert_eq!(
        report["external_refs"][0]["href"],
        "http://example.invalid/photo.png"
    );

    // The paths are editable: read the arrow and move its tip.
    let list = json_of(&["art", "list", p, "--json"]);
    let list = list.as_array().unwrap();
    assert_eq!(list.len(), 4, "{list:?}");
    let named = |name: &str| {
        list.iter()
            .find(|r| r["node"]["name"] == name)
            .unwrap_or_else(|| panic!("no {name}"))
    };
    assert_eq!(named("icon")["node"]["id"], result["art_id"]);
    assert_eq!(named("plate")["parent_id"], named("badge")["node"]["id"]);
    let arrow = named("arrow")["node"]["id"].as_str().unwrap().to_string();
    let read = json_of(&["art", "get", p, &arrow, "--json"]);
    assert_eq!(read["node_count"], 3);
    assert_eq!(read["svg_d"], "M48 8 L88 24 L48 40 Z");
    carto(&[
        "art",
        "set",
        p,
        &arrow,
        "--svg-d",
        "M 48 8 L 96 24 L 48 40 Z",
    ]);
    let moved = json_of(&["art", "get", p, &arrow, "--json"]);
    assert_eq!(moved["svg_d"], "M48 8 L96 24 L48 40 Z");
    // (96 px across the import) · 0.75 + 100 = 172 pt.
    assert_eq!(moved["bounds_pt"][2], 172.0);

    // At 72 dpi a pixel is a point: the plate covers (106, 206)–(130, 230),
    // the arrow (136, 206)–(172, 230), unfiltered.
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
        "72",
    ]);
    assert_eq!(pixel(&png, 118, 218), RED);
    assert_eq!(pixel(&png, 145, 218), BLUE);
    assert_eq!(pixel(&png, 90, 190), WHITE);

    // Refusals: malformed, oversized, not an SVG, a missing page.
    let broken = dir.path().join("broken.svg");
    std::fs::write(
        &broken,
        "<svg xmlns=\"http://www.w3.org/2000/svg\"><g></svg>",
    )
    .unwrap();
    let error = refused(p, &["art", "import-svg", p, path(&broken), "--page", "1"]);
    assert!(error.contains("not well-formed XML"), "{error}");
    let big = dir.path().join("big.svg");
    std::fs::File::create(&big)
        .unwrap()
        .set_len(16 * 1024 * 1024 + 1)
        .unwrap();
    let error = refused(p, &["art", "import-svg", p, path(&big), "--page", "1"]);
    assert!(error.contains("at most 16777216 bytes"), "{error}");
    let error = refused(p, &["art", "import-svg", p, path(&icon), "--page", "2"]);
    assert!(error.contains("no page 2"), "{error}");
}
