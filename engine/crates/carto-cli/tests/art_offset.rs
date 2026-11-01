//! #889's acceptance through the real binary: the analytic fixture's r50
//! circle (`geometry.analytic-shapes`, `circle-r50` at (400, 200)) added
//! as a path and `carto art offset --distance 2` to radius 52 within
//! #839's `GeometryDerived` tolerance, read back with `carto art get`;
//! `--preview` saves nothing; a 4 pt stroke dashed 10, 5 along an open
//! 100 pt line, butt-capped, outlined with `carto art outline-stroke` into
//! seven dashes of 280 pt² under evenodd; both exported with `carto page
//! export` and checked pixel by pixel; refused edits leave `project.json`
//! byte-identical.
use std::path::Path;
use std::process::Command;

use carto_testkit::tolerance::{self, Geometry};
use serde_json::Value;

/// The SVG path data of the fixture's r50 circle.
fn fixture_circle() -> String {
    let (_, bytes) = carto_testkit::m5::read("geometry.analytic-shapes");
    let doc: Value = serde_json::from_slice(&bytes).unwrap();
    let shape = doc["shapes"]
        .as_array()
        .unwrap()
        .iter()
        .find(|s| s["id"] == "circle-r50")
        .unwrap()
        .clone();
    let mut d = String::new();
    for command in shape["subpaths"][0].as_array().unwrap() {
        for v in command.as_array().unwrap() {
            match v {
                Value::String(s) => d.push_str(s),
                n => d.push_str(&format!(" {}", n.as_f64().unwrap())),
            }
        }
        d.push(' ');
    }
    d
}

/// Points along a path kind's subpaths read back as JSON, each segment
/// sampled at 256 steps.
fn sampled(kind: &Value) -> Vec<Vec<[f64; 2]>> {
    let xy = |v: &Value| -> [f64; 2] { serde_json::from_value(v.clone()).unwrap() };
    let handle = |v: &Value| (!v.is_null()).then(|| xy(v));
    kind["subpaths"]
        .as_array()
        .unwrap()
        .iter()
        .map(|subpath| {
            let nodes = subpath["nodes"].as_array().unwrap();
            let mut points = Vec::new();
            for (i, a) in nodes.iter().enumerate() {
                let b = &nodes[(i + 1) % nodes.len()];
                let (p0, p3) = (xy(&a["p"]), xy(&b["p"]));
                let p1 = handle(&a["out"]).unwrap_or(p0);
                let p2 = handle(&b["in"]).unwrap_or(p3);
                for k in 0..256 {
                    let t = k as f64 / 256.0;
                    let m = 1.0 - t;
                    let w = [m * m * m, 3.0 * m * m * t, 3.0 * m * t * t, t * t * t];
                    points.push(
                        [0, 1].map(|c| w[0] * p0[c] + w[1] * p1[c] + w[2] * p2[c] + w[3] * p3[c]),
                    );
                }
            }
            points
        })
        .collect()
}

/// The area the subpaths fill under evenodd (holes run the other way) and
/// their total length.
fn area_and_length(kind: &Value) -> (f64, f64) {
    let mut area = 0.0;
    let mut length = 0.0;
    for points in sampled(kind) {
        let n = points.len();
        for i in 0..n {
            let (a, b) = (points[i], points[(i + 1) % n]);
            area += (a[0] * b[1] - b[0] * a[1]) / 2.0;
            length += (b[0] - a[0]).hypot(b[1] - a[1]);
        }
    }
    (area.abs(), length)
}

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
const BLACK: [u8; 3] = [0, 0, 0];
const WHITE: [u8; 3] = [255, 255, 255];
const STROKE: &str = "00000000-0000-4000-8000-000000000002";

#[test]
fn offset_and_outline_stroke_through_the_binary_and_export() {
    let dir = tempfile::tempdir().unwrap();
    let package = dir.path().join("o.bcarto");
    let p = path(&package);
    carto(&["new", p]);
    carto(&["page", "add", p, "--size", "A4"]);
    let circle = json_of(&[
        "art",
        "add",
        p,
        "path",
        "--page",
        "1",
        "--svg-d",
        &fixture_circle(),
        "--name",
        "Circle",
        "--fill",
        "#cc3333",
        "--json",
    ])["node"]["id"]
        .as_str()
        .unwrap()
        .to_string();
    let open = json_of(&[
        "art",
        "add",
        p,
        "path",
        "--page",
        "1",
        "--svg-d",
        "M300 600 L340 640",
        "--stroke",
        "#000000",
        "--json",
    ])["node"]["id"]
        .as_str()
        .unwrap()
        .to_string();

    // Refusals change nothing: a distance of 0, a collapse, an open path.
    let error = refused(p, &["art", "offset", p, &circle, "--distance", "0"]);
    assert!(error.contains("not 0"), "{error}");
    let error = refused(p, &["art", "offset", p, &circle, "--distance", "-50"]);
    assert!(error.contains("collapses"), "{error}");
    let error = refused(p, &["art", "offset", p, &open, "--distance", "2"]);
    assert!(error.contains("outline"), "{error}");
    let error = refused(
        p,
        &[
            "art",
            "offset",
            p,
            &circle,
            "--distance",
            "2",
            "--join",
            "mitre",
        ],
    );
    assert!(error.contains("mitre"), "{error}");

    // --preview prints the result and saves nothing.
    let before = project_json(p);
    let preview = json_of(&[
        "art",
        "offset",
        p,
        &circle,
        "--distance",
        "2",
        "--join",
        "round",
        "--preview",
        "--json",
    ]);
    assert_eq!(project_json(p), before, "a preview saves nothing");
    assert_eq!(preview["operation"], "offset");
    assert!(preview["error_pt"].as_f64().unwrap() <= 0.05);
    let lines = carto(&["art", "offset", p, &circle, "--distance", "2", "--preview"]);
    assert!(lines[0].starts_with("preview "), "{lines:?}");
    assert!(lines[0].ends_with("nothing saved"), "{lines:?}");

    // The acceptance: radius 50 + 2 within GeometryDerived.
    let records = json_of(&[
        "art",
        "offset",
        p,
        &circle,
        "--distance",
        "2",
        "--join",
        "round",
        "--json",
    ]);
    let r = &records[0];
    assert_eq!(
        r["node"]["id"],
        Value::String(circle.clone()),
        "keeps its id"
    );
    assert_eq!(r["node"]["kind"]["fill_rule"], "evenodd");
    assert_eq!(r["node"], preview["nodes"][0], "what the preview showed");
    let got = json_of(&["art", "get", p, &circle, "--json"]);
    assert_eq!(got["node"], r["node"]);
    let bounds: [f64; 4] = serde_json::from_value(got["bounds_pt"].clone()).unwrap();
    tolerance::bounds([348.0, 148.0, 452.0, 252.0], bounds, Geometry::Derived)
        .assert("offset bounds");
    let samples: Vec<[f64; 2]> = sampled(&got["node"]["kind"]).concat();
    tolerance::distance_to(
        &samples,
        |q| (q[0] - 400.0).hypot(q[1] - 200.0) - 52.0,
        Geometry::Derived,
    )
    .assert("offset radius");

    // A 4 pt stroke dashed 10, 5 on an open 100 pt line, outlined.
    let line = json_of(&[
        "art",
        "add",
        p,
        "path",
        "--page",
        "1",
        "--svg-d",
        "M100 500 L200 500",
        "--name",
        "Dashes",
        "--stroke",
        "#000000",
        "--stroke-width",
        "4pt",
        "--json",
    ])["node"]["id"]
        .as_str()
        .unwrap()
        .to_string();
    carto(&[
        "art",
        "appearance",
        "set",
        p,
        &line,
        STROKE,
        "--dash",
        "10,5",
    ]);
    let error = refused(
        p,
        &[
            "art",
            "outline-stroke",
            p,
            &line,
            "--slot",
            "00000000-0000-4000-8000-000000000001",
        ],
    );
    assert!(error.contains("no slot"), "{error}");
    let records = json_of(&[
        "art",
        "outline-stroke",
        p,
        &line,
        "--slot",
        STROKE,
        "--json",
    ]);
    assert_eq!(records.as_array().unwrap().len(), 1, "replaced in place");
    let outline = &records[0]["node"];
    assert_eq!(outline["id"], Value::String(line.clone()));
    assert_eq!(outline["kind"]["fill_rule"], "evenodd");
    assert_eq!(
        outline["kind"]["subpaths"].as_array().unwrap().len(),
        7,
        "seven dashes"
    );
    let (area, length) = area_and_length(&outline["kind"]);
    tolerance::area(280.0, area, length, Geometry::Derived).assert("dashed outline area");

    // Exported at 72 dpi (one pixel a point): the grown circle and the
    // filled dashes.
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
    assert_eq!(pixel(&png, 400, 200), RED, "inside the circle");
    assert_eq!(pixel(&png, 450, 200), RED, "the new ring, r50 to r52");
    assert_eq!(pixel(&png, 453, 200), WHITE, "outside r52");
    assert_eq!(pixel(&png, 104, 499), BLACK, "a dash");
    assert_eq!(pixel(&png, 112, 499), WHITE, "a gap");
    assert_eq!(pixel(&png, 104, 503), WHITE, "beside the dash");
}
