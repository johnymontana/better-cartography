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
    let mm = 72.0 / 25.4;
    let s = bounds(&scaled[0]);
    tolerance::bounds(
        [-5.0 * mm, 5.0 * mm, 95.0 * mm, 65.0 * mm],
        s,
        Geometry::Analytic,
    )
    .assert("scaled 200% about its centre");
    // Reflected left to right about x = 100 mm: x ↦ 200 mm − x.
    let reflected = json_of(&[
        "art", "reflect", &p, &a, "--axis", "vertical", "--origin", "100mm,0", "--json",
    ]);
    tolerance::bounds(
        [200.0 * mm - s[2], s[1], 200.0 * mm - s[0], s[3]],
        bounds(&reflected[0]),
        Geometry::Analytic,
    )
    .assert("reflected");
    assert!(reflected[0]["node"]["transform"][0].as_f64().unwrap() < 0.0);
    let set = json_of(&[
        "art",
        "transform",
        &p,
        &a,
        "--matrix",
        "1,0,0,1,10mm,10mm",
        "--json",
    ]);
    let t: Vec<f64> = set[0]["node"]["transform"]
        .as_array()
        .unwrap()
        .iter()
        .map(|v| v.as_f64().unwrap())
        .collect();
    tolerance::length(1.0, t[0], Geometry::Analytic).assert("a");
    tolerance::length(1.0, t[3], Geometry::Analytic).assert("d");
    tolerance::length(10.0 * mm, t[4], Geometry::Analytic).assert("e = 28.3465 pt");
    tolerance::length(10.0 * mm, t[5], Geometry::Analytic).assert("f = 28.3465 pt");
    assert_eq!([t[1], t[2]], [0.0, 0.0]);
    tolerance::bounds(
        [10.0 * mm, 10.0 * mm, 60.0 * mm, 40.0 * mm],
        bounds(&set[0]),
        Geometry::Analytic,
    )
    .assert("set");
}

#[test]
fn an_unevenly_scaled_stroke_is_hit_where_it_draws_from_the_cli() {
    // A 100 × 40 pt rectangle with a 2 pt stroke, scaled 4 × 1 about
    // (100, 100) without keeping the stroke width: 8 pt wide on the left
    // and right, 2 pt on the top and bottom.
    let (_dir, p, _) = package();
    let added = json_of(&[
        "art",
        "add",
        &p,
        "rect",
        "--page",
        "1",
        "--at",
        "100,100",
        "--size",
        "100,40",
        "--stroke",
        "#000",
        "--stroke-width",
        "2",
        "--json",
    ]);
    let id = added["node"]["id"].as_str().unwrap().to_owned();
    carto(&[
        "art", "scale", &p, &id, "--factor", "4,1", "--origin", "100,100",
    ]);
    let hit = |at: &str| {
        let v = json_of(&["art", "hit", &p, "--page", "1", "--at", at, "--json"]);
        v["hits"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|h| h["art_id"] == id.as_str())
            .map(|h| h["part"].as_str().unwrap().to_owned())
            .collect::<Vec<_>>()
    };
    assert_eq!(hit("97,120"), ["stroke"], "inside the 8 pt side");
    assert!(hit("200,98.1").is_empty(), "outside the 2 pt top");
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

#[test]
fn art_snap_reports_the_page_guide_at_three_zoom_levels() {
    let (_dir, package, [moving, _]) = package();
    let pages = json_of(&["page", "list", &package, "--json"]);
    let y = 30.0 * (72.0 / 25.4);
    let args = serde_json::json!({"page_id":pages[0]["id"],
        "edit":{"type":"add","guide":{"axis":"horizontal","position_pt":y}}})
    .to_string();
    let decision = json_of(&[
        "capability",
        "check",
        &package,
        "page.guide.set",
        "--args",
        &args,
    ]);
    let mut command = vec![
        "capability",
        "invoke",
        &package,
        "page.guide.set",
        "--args",
        &args,
    ];
    if let Some(approval) = decision["approval_id"].as_str() {
        command.extend(["--approval", approval]);
    }
    carto(&command);
    let before = project_json(&package);
    for zoom in [0.25, 1., 4.] {
        let near = y + 5. / zoom;
        let at = format!("30pt,{}pt", near + 20.);
        let bounds = format!("10pt,{near}pt,50pt,{}pt", near + 40.);
        let result = json_of(&[
            "art",
            "snap",
            &package,
            "--page",
            "1",
            "--at",
            &at,
            "--moving-bounds",
            &bounds,
            "--exclude",
            &moving,
            "--zoom",
            &zoom.to_string(),
            "--json",
        ]);
        assert_eq!(
            result["y"]["source"],
            serde_json::json!({"type":"guide","index":0})
        );
        assert!((result["point_pt"][1].as_f64().unwrap() - (y + 20.)).abs() < 1e-10);
        assert_eq!(project_json(&package), before);
    }
}
