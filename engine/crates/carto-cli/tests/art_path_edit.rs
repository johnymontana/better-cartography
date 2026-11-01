//! #861 through the real binary: the issue's transcript (`carto new`, an
//! A4 page, `art add path --svg-d 'M10 10 C40 0 60 40 90 10'`, `art node
//! mode … smooth`, `art node move … --x 50mm`, `art get`, `page export`),
//! `art get`'s node lines agreeing with its JSON's `page_nodes`, page
//! coordinates through a rotated path, the subpath edits, and refused
//! edits leaving `project.json` byte-identical.
use std::path::Path;
use std::process::Command;

use carto_testkit::tolerance::{self, Geometry};
use serde_json::Value;

const PT_PER_MM: f64 = 72.0 / 25.4;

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

fn xy(v: &Value) -> [f64; 2] {
    serde_json::from_value(v.clone()).unwrap()
}

/// `x,y mm` as `carto` prints a page point: millimetres to 0.01, without
/// trailing zeros.
fn mm(p: [f64; 2]) -> String {
    let one = |v: f64| {
        let text = format!("{:.2}", v / PT_PER_MM);
        let text = text.trim_end_matches('0').trim_end_matches('.').to_string();
        if text == "-0" { "0".into() } else { text }
    };
    format!("{},{} mm", one(p[0]), one(p[1]))
}

/// A package with an A4 page and the issue's curve: (dir, package, id).
fn package() -> (tempfile::TempDir, String, String) {
    let dir = tempfile::tempdir().unwrap();
    let p = dir.path().join("a.bcarto").to_str().unwrap().to_string();
    carto(&["new", &p]);
    carto(&["page", "add", &p, "--size", "A4"]);
    let added = json_of(&[
        "art",
        "add",
        &p,
        "path",
        "--page",
        "1",
        "--svg-d",
        "M10 10 C40 0 60 40 90 10",
        "--stroke",
        "#000000",
        "--stroke-width",
        "2pt",
        "--json",
    ]);
    let id = added["node"]["id"].as_str().unwrap().to_string();
    (dir, p, id)
}

fn project(p: &str) -> Vec<u8> {
    std::fs::read(Path::new(p).join("project.json")).unwrap()
}

#[test]
fn the_issue_transcript_edits_nodes_in_page_millimetres() {
    let (dir, p, id) = package();
    // Smooth: node 2 has only its in handle and no next neighbour.
    let mode = carto(&["art", "node", "mode", &p, &id, "2", "smooth"]);
    assert_eq!(
        mode,
        [
            "node 1 subpath 1 corner at 3.53,3.53 mm in none out 14.11,0 mm",
            "node 2 subpath 1 smooth at 31.75,3.53 mm in 21.17,14.11 mm out none",
        ]
    );
    // x = 50 mm on the page, y kept: the anchor and its handle move.
    let moved = carto(&["art", "node", "move", &p, &id, "2", "--x", "50mm"]);
    assert_eq!(
        moved[1],
        "node 2 subpath 1 smooth at 50,3.53 mm in 39.42,14.11 mm out none"
    );
    // The same edit again changes nothing.
    let again = carto(&["art", "node", "move", &p, &id, "2", "--x", "50mm"]);
    assert_eq!(again[0], "unchanged");
    // art get: its line, the path data, and one line per node, the same
    // values as the JSON's page nodes.
    let got = carto(&["art", "get", &p, &id]);
    assert!(got[0].contains("path “Path 1”"), "{got:?}");
    // The path data stays in the path's own space (here the page's).
    assert!(got[1].starts_with("svg-d M10 10 C40 0 "), "{got:?}");
    let json = json_of(&["art", "get", &p, &id, "--json"]);
    let nodes = json["page_nodes"].as_array().unwrap();
    assert_eq!(got.len(), 2 + nodes.len());
    for (line, node) in got[2..].iter().zip(nodes) {
        let handle = |h: &Value| {
            if h.is_null() {
                "none".to_string()
            } else {
                mm(xy(h))
            }
        };
        assert_eq!(
            *line,
            format!(
                "node {} subpath {} {} at {} in {} out {}",
                node["id"],
                node["subpath"].as_u64().unwrap() + 1,
                node["mode"].as_str().unwrap(),
                mm(xy(&node["p"])),
                handle(&node["in"]),
                handle(&node["out"])
            )
        );
    }
    tolerance::points(
        &[[50.0 * PT_PER_MM, 10.0]],
        &[xy(&nodes[1]["p"])],
        Geometry::Analytic,
    )
    .assert("x = 50 mm");
    // The page exports with the edited curve.
    let png = dir.path().join("p.png");
    let wrote = carto(&[
        "page",
        "export",
        &p,
        "--page",
        "1",
        "--out",
        png.to_str().unwrap(),
    ]);
    assert!(wrote[0].starts_with("wrote "), "{wrote:?}");
    assert!(std::fs::metadata(&png).unwrap().len() > 0);
}

#[test]
fn a_rotated_path_takes_page_lengths_through_its_transform() {
    let (_dir, p, id) = package();
    carto(&["art", "move", &p, &id, "--by", "100pt,200pt"]);
    carto(&["art", "rotate", &p, &id, "90", "--origin", "110pt,210pt"]);
    // Node 2 at (90, 10) in the path's space is on the page at (110, 290).
    let json = json_of(&["art", "get", &p, &id, "--json"]);
    tolerance::points(
        &[[110.0, 290.0]],
        &[xy(&json["page_nodes"][1]["p"])],
        Geometry::Analytic,
    )
    .assert("rotated");
    let lines = carto(&["art", "node", "move", &p, &id, "2", "--y", "100mm"]);
    assert!(
        lines[1].starts_with("node 2 subpath 1 corner at 38.81,100 mm"),
        "{lines:?}"
    );
    let json = json_of(&["art", "get", &p, &id, "--json"]);
    tolerance::points(
        &[[110.0, 100.0 * PT_PER_MM]],
        &[xy(&json["page_nodes"][1]["p"])],
        Geometry::Analytic,
    )
    .assert("y on the page");
    // The handle: x only, through the rotation.
    carto(&[
        "art", "node", "move", &p, &id, "2", "--handle", "in", "--x", "30mm",
    ]);
    let json = json_of(&["art", "get", &p, &id, "--json"]);
    tolerance::points(
        &[[30.0 * PT_PER_MM, xy(&json["page_nodes"][1]["in"])[1]]],
        &[xy(&json["page_nodes"][1]["in"])],
        Geometry::Analytic,
    )
    .assert("in handle x");
}

#[test]
fn subpath_edits_keep_ids_and_refusals_change_nothing() {
    let (_dir, p, id) = package();
    let inserted = carto(&["art", "node", "insert", &p, &id, "1", "--t", "0.5"]);
    assert_eq!(inserted[0], "inserted node 3");
    assert_eq!(inserted.len(), 4);
    let split = carto(&["art", "path", "split", &p, &id, "3"]);
    assert_eq!(split[0], "split at 3, copy 4");
    assert!(split[3].starts_with("node 4 subpath 2 smooth"), "{split:?}");
    let joined = carto(&["art", "path", "join", &p, &id, "3", "4"]);
    assert_eq!(joined.len(), 3, "merged back: {joined:?}");
    carto(&["art", "path", "close", &p, &id, "1"]);
    assert_eq!(
        json_of(&["art", "get", &p, &id, "--json"])["closed"],
        serde_json::json!([true])
    );
    carto(&["art", "path", "open", &p, &id, "1"]);
    let reversed = carto(&["art", "path", "reverse", &p, &id]);
    assert!(reversed[0].starts_with("node 2 "), "{reversed:?}");
    carto(&["art", "node", "delete", &p, &id, "3"]);

    let before = project(&p);
    for args in [
        vec!["art", "node", "delete", &p, &id, "1"],
        vec!["art", "node", "move", &p, &id, "9", "--x", "1mm"],
        vec!["art", "node", "move", &p, &id, "1"],
        vec!["art", "node", "insert", &p, &id, "1", "--t", "1"],
        vec!["art", "node", "mode", &p, &id, "1", "curvy"],
        vec!["art", "path", "split", &p, &id, "2"],
        vec!["art", "path", "join", &p, &id, "1", "1"],
    ] {
        let output = run(&args);
        assert!(!output.status.success(), "{args:?} succeeded");
        assert_eq!(project(&p), before, "{args:?} changed the package");
    }
    // A locked path takes none.
    carto(&["art", "set", &p, &id, "--lock"]);
    let locked = project(&p);
    let output = run(&["art", "path", "reverse", &p, &id]);
    assert!(!output.status.success());
    assert!(String::from_utf8_lossy(&output.stderr).contains("locked"));
    assert_eq!(project(&p), locked);
}
