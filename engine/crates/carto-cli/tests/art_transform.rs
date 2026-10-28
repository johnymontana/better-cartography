//! #846's acceptance through the real binary: `carto art rotate a.bcarto
//! <id> 30 && carto art align a.bcarto <id1> <id2> --left --to selection`
//! gives analytic bounds within GeometryAnalytic, hits find the expected
//! ids, and invalid input leaves `project.json` byte-identical.
use std::path::Path;
use std::process::Command;

use carto_testkit::tolerance::{self, Geometry};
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

fn bounds(v: &Value) -> [f64; 4] {
    let b = v["bounds_pt"].as_array().unwrap();
    [0, 1, 2, 3].map(|i| b[i].as_f64().unwrap())
}

/// A package with an A4 page and two rectangles: (dir, package, ids).
fn package() -> (tempfile::TempDir, String, [String; 2]) {
    let dir = tempfile::tempdir().unwrap();
    let package = dir.path().join("a.bcarto");
    let p = package.to_str().unwrap().to_string();
    carto(&["new", &p]);
    carto(&["page", "add", &p, "--size", "A4"]);
    let add = |at: &str, size: &str| {
        let r = json_of(&[
            "art", "add", &p, "rect", "--page", "1", "--at", at, "--size", size, "--fill", "#c33",
            "--stroke", "#000", "--json",
        ]);
        r["node"]["id"].as_str().unwrap().to_string()
    };
    let ids = [add("20mm,20mm", "50mm,30mm"), add("40mm,80mm", "30mm,20mm")];
    (dir, p, ids)
}

fn project_json(package: &str) -> Vec<u8> {
    std::fs::read(Path::new(package).join("project.json")).unwrap()
}

#[test]
fn rotate_then_align_left_gives_analytic_bounds() {
    let (_dir, p, [a, b]) = package();
    let mm = 72.0 / 25.4;
    let (w, h) = (50.0 * mm, 30.0 * mm);
    let centre = [20.0 * mm + w / 2.0, 20.0 * mm + h / 2.0];
    let rotated = carto(&["art", "rotate", &p, &a, "30"]);
    assert!(rotated[0].starts_with("rotated 1.1 "), "{rotated:?}");
    let (c, s) = (30f64.to_radians().cos(), 30f64.to_radians().sin());
    let half = [(w * c + h * s) / 2.0, (w * s + h * c) / 2.0];
    let expected = [
        centre[0] - half[0],
        centre[1] - half[1],
        centre[0] + half[0],
        centre[1] + half[1],
    ];
    let list = json_of(&["art", "list", &p, "--json"]);
    tolerance::bounds(expected, bounds(&list[0]), Geometry::Analytic).assert("rotated 30°");

    let aligned = carto(&["art", "align", &p, &a, &b, "--left", "--to", "selection"]);
    assert_eq!(aligned.len(), 2, "{aligned:?}");
    assert!(
        aligned.iter().all(|l| l.starts_with("aligned ")),
        "{aligned:?}"
    );
    let list = json_of(&["art", "list", &p, "--json"]);
    // The rotated one is leftmost, so it stays and the other moves to it.
    tolerance::bounds(expected, bounds(&list[0]), Geometry::Analytic).assert("kept");
    let second = bounds(&list[1]);
    tolerance::bounds(
        [expected[0], 80.0 * mm, expected[0] + 30.0 * mm, 100.0 * mm],
        second,
        Geometry::Analytic,
    )
    .assert("moved left");
    // Aligning again changes nothing and leaves the file alone.
    let before = project_json(&p);
    let again = carto(&["art", "align", &p, &a, &b, "--left"]);
    assert!(
        again.iter().all(|l| l.starts_with("unchanged ")),
        "{again:?}"
    );
    assert_eq!(project_json(&p), before);
    // A negative angle about an explicit origin, and the JSON form.
    let back = json_of(&["art", "rotate", &p, &a, "-30", "--origin", "0,0", "--json"]);
    assert_eq!(back.as_array().unwrap().len(), 1);
}

#[test]
fn hit_order_move_scale_reflect_and_transform_from_the_cli() {
    let (_dir, p, [a, b]) = package();
    // Overlap them, then the hit lists the top one first.
    carto(&["art", "move", &p, &b, "--by", "-10mm,-50mm"]);
    let hits = json_of(&[
        "art",
        "hit",
        &p,
        "--page",
        "1",
        "--at",
        "45mm,40mm",
        "--json",
    ]);
    let ids: Vec<&str> = hits["hits"]
        .as_array()
        .unwrap()
        .iter()
        .map(|h| h["art_id"].as_str().unwrap())
        .collect();
    assert_eq!(ids, [b.as_str(), a.as_str()]);
    let line = carto(&["art", "hit", &p, "--page", "1", "--at", "45mm,40mm"]);
    assert!(line[0].starts_with(&format!("{b} fill rect ")), "{line:?}");
    // On the stroke of the first, just outside its edge, with a tolerance.
    let stroke = json_of(&[
        "art",
        "hit",
        &p,
        "--page",
        "1",
        "--at",
        "19.9mm,25mm",
        "--tolerance",
        "1pt",
        "--json",
    ]);
    assert_eq!(stroke["hits"][0]["part"], "stroke");
    carto(&["art", "order", &p, &a, "--front"]);
    let hits = json_of(&[
        "art",
        "hit",
        &p,
        "--page",
        "1",
        "--at",
        "45mm,40mm",
        "--json",
    ]);
    assert_eq!(hits["hits"][0]["art_id"], a.as_str());
    let scaled = json_of(&[
        "art",
        "scale",
        &p,
        &a,
        "--factor",
        "200%",
        "--keep-stroke-width",
        "--json",
    ]);
    assert_eq!(scaled[0]["node"]["appearance"]["stroke"]["width_pt"], 0.5);
    carto(&["art", "reflect", &p, &a, "--axis", "vertical"]);
    let set = json_of(&[
        "art",
        "transform",
        &p,
        &a,
        "--matrix",
        "1,0,0,1,10mm,10mm",
        "--json",
    ]);
    assert_eq!(set[0]["node"]["transform"][0], 1.0);
}

#[test]
fn invalid_input_leaves_project_json_byte_identical() {
    let (_dir, p, [a, b]) = package();
    carto(&["art", "set", &p, &b, "--lock"]);
    let before = project_json(&p);
    let missing = "00000000-0000-0000-0000-000000000000";
    for args in [
        vec!["art", "scale", &p, &a, "--factor", "0"],
        vec!["art", "scale", &p, &a, "--factor", "1,0"],
        vec!["art", "transform", &p, &a, "--matrix", "1,2,2,4,0,0"],
        vec!["art", "rotate", &p, &a, &b, "30"],
        vec!["art", "rotate", &p, &a, missing, "30"],
        vec!["art", "move", &p, &a, &b, "--by", "1mm,1mm"],
        vec!["art", "move", &p, &a, "--by", "100000in,0"],
        vec!["art", "align", &p, &a, &b, "--top"],
        vec!["art", "align", &p, &a, "--left", "--distribute"],
        vec!["art", "order", &p, &a, &b, "--back"],
        vec![
            "art",
            "hit",
            &p,
            "--page",
            "1",
            "--at",
            "0,0",
            "--tolerance",
            "-1",
        ],
        vec!["art", "rotate", &p, &a],
        vec!["art", "align", &p, &a],
    ] {
        let output = run(&args);
        assert!(!output.status.success(), "carto {args:?} succeeded");
        assert_eq!(
            project_json(&p),
            before,
            "carto {args:?} changed the package"
        );
    }
}

#[test]
fn a_rotated_title_is_hit_and_aligned_by_its_shaped_box() {
    let (_dir, p, [a, _]) = package();
    let added = json_of(&[
        "art",
        "add",
        &p,
        "text",
        "--page",
        "1",
        "--at",
        "60mm,150mm",
        "--text",
        "Larkspur Range",
        "--font",
        "Georgia",
        "--size",
        "48pt",
        "--json",
    ]);
    let title = added["node"]["id"].as_str().unwrap().to_owned();
    let got = json_of(&["art", "get", &p, &title, "--json"]);
    if got["layout"]["substituted"] == true {
        eprintln!("skipped: Georgia is not installed");
        return;
    }
    carto(&["art", "rotate", &p, &title, "30"]);
    let got = json_of(&["art", "get", &p, &title, "--json"]);
    let shaped = bounds(&got);
    // The record's box is the shaper's, on the page.
    let layout = got["layout"]["page_bounds_pt"].as_array().unwrap();
    let layout = [0, 1, 2, 3].map(|i| layout[i].as_f64().unwrap());
    tolerance::bounds(layout, shaped, Geometry::Analytic).assert("bounds_pt");
    // Its glyph box's centre hits it, as a fill.
    let centre = format!(
        "{},{}",
        (shaped[0] + shaped[2]) / 2.0,
        (shaped[1] + shaped[3]) / 2.0
    );
    let hits = json_of(&["art", "hit", &p, "--page", "1", "--at", &centre, "--json"]);
    assert_eq!(hits["hits"][0]["art_id"], title.as_str());
    assert_eq!(hits["hits"][0]["part"], "fill");
    // Aligned left with a rectangle, by the shaped box, not the anchor.
    let rect_left = bounds(&json_of(&["art", "get", &p, &a, "--json"]))[0];
    carto(&[
        "art",
        "align",
        &p,
        &a,
        &title,
        "--left",
        "--to",
        "selection",
    ]);
    let left = rect_left.min(shaped[0]);
    for id in [&a, &title] {
        let b = bounds(&json_of(&["art", "get", &p, id, "--json"]));
        tolerance::length(left, b[0], Geometry::Analytic).assert("min_x");
    }
}
