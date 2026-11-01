//! #873's acceptance through the real binary: the two circles of the
//! analytic fixture's ring (`geometry.analytic-shapes`, `ring-r60-r25`: r60
//! and r25 at (200, 500)) added as paths, `carto art boolean subtract`, the
//! ring read back with `carto art get` (evenodd, two subpaths, the
//! fixture's bounds and area within #839's `GeometryDerived` tolerance) and
//! exported to PNG with a hole; `carto art compound make` and `release`;
//! refused edits leave `project.json` byte-identical.
use std::path::Path;
use std::process::Command;

use carto_testkit::tolerance::{self, Geometry};
use serde_json::Value;

/// The fixture ring: its expected values and the SVG path data of its two
/// subpaths (outer circle, inner circle).
fn fixture_ring() -> (Value, Vec<String>) {
    let (fixture, bytes) = carto_testkit::m5::read("geometry.analytic-shapes");
    let doc: Value = serde_json::from_slice(&bytes).unwrap();
    let shape = doc["shapes"]
        .as_array()
        .unwrap()
        .iter()
        .find(|s| s["id"] == "ring-r60-r25")
        .unwrap()
        .clone();
    let subpaths = shape["subpaths"]
        .as_array()
        .unwrap()
        .iter()
        .map(|subpath| {
            let mut d = String::new();
            for command in subpath.as_array().unwrap() {
                for v in command.as_array().unwrap() {
                    match v {
                        Value::String(s) => d.push_str(s),
                        n => d.push_str(&format!(" {}", n.as_f64().unwrap())),
                    }
                }
                d.push(' ');
            }
            d
        })
        .collect();
    (fixture.expected["shapes"]["ring-r60-r25"].clone(), subpaths)
}

/// The signed area of a path kind's subpaths read back as JSON, by the
/// shoelace formula over each segment sampled at 1024 steps (far finer
/// than the 0.05 pt bound): evenodd holes run the other way, so the sum's
/// magnitude is the filled area when the subpaths do not cross.
fn area_of(kind: &Value) -> f64 {
    let xy = |v: &Value| -> [f64; 2] { serde_json::from_value(v.clone()).unwrap() };
    let handle = |v: &Value| (!v.is_null()).then(|| xy(v));
    let mut total = 0.0;
    for subpath in kind["subpaths"].as_array().unwrap() {
        let nodes = subpath["nodes"].as_array().unwrap();
        let mut points = Vec::new();
        for (i, a) in nodes.iter().enumerate() {
            let b = &nodes[(i + 1) % nodes.len()];
            let (p0, p3) = (xy(&a["p"]), xy(&b["p"]));
            let p1 = handle(&a["out"]).unwrap_or(p0);
            let p2 = handle(&b["in"]).unwrap_or(p3);
            for k in 0..1024 {
                let t = k as f64 / 1024.0;
                let m = 1.0 - t;
                let w = [m * m * m, 3.0 * m * m * t, 3.0 * m * t * t, t * t * t];
                points.push(
                    [0, 1].map(|c| w[0] * p0[c] + w[1] * p1[c] + w[2] * p2[c] + w[3] * p3[c]),
                );
            }
        }
        let n = points.len();
        total += (0..n)
            .map(|i| {
                let (a, b) = (points[i], points[(i + 1) % n]);
                a[0] * b[1] - b[0] * a[1]
            })
            .sum::<f64>()
            / 2.0;
    }
    total.abs()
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
const WHITE: [u8; 3] = [255, 255, 255];

fn add(p: &str, d: &str, name: &str) -> String {
    json_of(&[
        "art", "add", p, "path", "--page", "1", "--svg-d", d, "--name", name, "--fill", "#cc3333",
        "--json",
    ])["node"]["id"]
        .as_str()
        .unwrap()
        .to_string()
}

#[test]
fn subtract_makes_a_ring_with_an_evenodd_hole_and_compounds_round_trip() {
    let dir = tempfile::tempdir().unwrap();
    let package = dir.path().join("a.bcarto");
    let p = path(&package);
    carto(&["new", p]);
    carto(&["page", "add", p, "--size", "A4"]);
    let (expected, circles) = fixture_ring();
    let a = add(p, &circles[0], "Outer");
    let b = add(p, &circles[1], "Inner");
    let before = project_json(p);

    // Refusals: one operand, an unknown boolean.
    let error = refused(p, &["art", "boolean", "subtract", p, &a, &a]);
    assert!(error.contains("at least two"), "{error}");
    let output = run(&["art", "boolean", "minus", p, &a, &b]);
    assert!(!output.status.success());
    assert_eq!(project_json(p), before);

    let ring = json_of(&["art", "boolean", "subtract", p, &a, &b, "--json"]);
    let id = ring["node"]["id"].as_str().unwrap().to_string();
    assert_eq!(ring["node"]["kind"]["fill_rule"], "evenodd");
    assert_eq!(
        ring["node"]["kind"]["subpaths"].as_array().unwrap().len(),
        2
    );
    assert_eq!(ring["node"]["name"], "Inner", "the top operand's");
    // `art get` reads back the same ring: the fixture's bounds and area
    // within #839's boolean tolerance (GeometryDerived, 0.05 pt).
    let got = json_of(&["art", "get", p, &id, "--json"]);
    assert_eq!(got["node"], ring["node"]);
    let bounds: [f64; 4] = serde_json::from_value(got["bounds_pt"].clone()).unwrap();
    let want_bounds: [f64; 4] = serde_json::from_value(expected["bounds_pt"].clone()).unwrap();
    tolerance::bounds(want_bounds, bounds, Geometry::Derived).assert("ring bounds");
    tolerance::area(
        expected["area_pt2"].as_f64().unwrap(),
        area_of(&got["node"]["kind"]),
        expected["length_pt"].as_f64().unwrap(),
        Geometry::Derived,
    )
    .assert("ring area");
    let list = carto(&["art", "list", p]);
    assert_eq!(list.len(), 1, "{list:?}");

    // Exported at 72 dpi (one pixel a point): filled ring, empty hole.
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
    assert_eq!(pixel(&png, 150, 500), RED, "the ring");
    assert_eq!(pixel(&png, 200, 500), WHITE, "the hole");
    assert_eq!(pixel(&png, 300, 500), WHITE, "outside");

    // Release the ring into two paths, then make them a compound again.
    let pieces = carto(&["art", "compound", "release", p, &id]);
    assert_eq!(pieces.len(), 2, "{pieces:?}");
    assert!(
        pieces.iter().all(|l| l.starts_with("released 1.")),
        "{pieces:?}"
    );
    let records: Value =
        serde_json::from_str(&carto(&["art", "list", p, "--json"]).join("\n")).unwrap();
    let ids: Vec<String> = records
        .as_array()
        .unwrap()
        .iter()
        .map(|r| r["node"]["id"].as_str().unwrap().to_string())
        .collect();
    let compound = json_of(&[
        "art",
        "compound",
        "make",
        p,
        &ids[0],
        &ids[1],
        "--fill-rule",
        "nonzero",
        "--json",
    ]);
    assert_eq!(compound["node"]["kind"]["fill_rule"], "nonzero");
    let error = refused(
        p,
        &[
            "art",
            "compound",
            "release",
            p,
            "00000000-0000-0000-0000-000000000000",
        ],
    );
    assert!(
        error.contains("not found") || error.contains("no artwork"),
        "{error}"
    );
}
