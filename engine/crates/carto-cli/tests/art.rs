//! #837's acceptance through the real binary: a blank document gets an A4
//! page and a rectangle from the CLI, `art list --json` after reopening
//! shows the same ids and points, and a schema 5 package opens as 6 without
//! its file being rewritten.
use std::path::Path;
use std::process::Command;

use serde_json::{Value, json};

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

fn close(a: &Value, b: f64) -> bool {
    (a.as_f64().unwrap() - b).abs() < 1e-9
}

#[test]
fn a_page_and_a_rectangle_from_the_cli_survive_reopening() {
    let dir = tempfile::tempdir().unwrap();
    let package = dir.path().join("a.bcarto");
    let p = path(&package);
    carto(&["new", p]);
    let added = carto(&["page", "add", p, "--size", "A4"]);
    assert!(added[0].starts_with("added page 1 "), "{added:?}");
    assert!(added[0].ends_with("“Page 1” 210×297 mm"), "{added:?}");
    let rect = carto(&[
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
    assert!(
        rect[0].ends_with("rect “Rectangle 1” at 20,20 mm size 50×30 mm fill #cc3333 stroke none"),
        "{rect:?}"
    );

    // A fresh process reads the saved package: the same ids and points.
    let pages = json_of(&["page", "list", p, "--json"]);
    let page_id = pages[0]["id"].as_str().unwrap().to_string();
    assert_eq!(pages[0]["item_count"], 1);
    assert!(close(&pages[0]["size_pt"][0], 595.275_590_551_181_1));
    assert!(close(&pages[0]["size_pt"][1], 841.889_763_779_527_6));
    let list = json_of(&["art", "list", p, "--json"]);
    let records = list.as_array().unwrap();
    assert_eq!(records.len(), 1);
    let record = &records[0];
    assert_eq!(record["page_id"], page_id);
    assert_eq!(
        (record["page_index"].clone(), record["index"].clone()),
        (json!(0), json!(0))
    );
    let node = &record["node"];
    let id = node["id"].as_str().unwrap().to_string();
    assert!(rect[0].contains(&id), "{rect:?}");
    assert_eq!(node["kind"]["type"], "rect");
    let t = &node["transform"];
    assert_eq!(
        (t[0].clone(), t[1].clone(), t[2].clone(), t[3].clone()),
        (json!(1.0), json!(0.0), json!(0.0), json!(1.0))
    );
    assert!(close(&t[4], 56.692_913_385_826_77));
    assert!(close(&t[5], 56.692_913_385_826_77));
    assert!(close(&node["kind"]["w"], 141.732_283_464_566_93));
    assert!(close(&node["kind"]["h"], 85.039_370_078_740_16));
    assert_eq!(
        node["appearance"]["fill"],
        json!({"type": "solid", "color": "#cc3333"})
    );
    assert_eq!(node["appearance"]["stroke"], Value::Null);
    // The page filter, by number and by id, gives the same.
    assert_eq!(json_of(&["art", "list", p, "--page", "1", "--json"]), list);
    assert_eq!(
        json_of(&["art", "list", p, "--page", &page_id, "--json"]),
        list
    );
    // project.json is schema 6 and holds the page.
    let project: Value =
        serde_json::from_slice(&std::fs::read(package.join("project.json")).unwrap()).unwrap();
    assert_eq!(project["schema_version"], 6);
    assert_eq!(project["pages"][0]["items"][0], *node);
    let card = carto(&["describe", p]);
    assert!(card.contains(&"schema_version 6".to_string()), "{card:?}");
    assert!(
        !card.iter().any(|l| l.starts_with("migrated_from_schema")),
        "{card:?}"
    );
    assert!(card.contains(&"revision 2".to_string()), "{card:?}");

    // Edits, each saved; a locked node refuses until unlocked.
    let set = carto(&[
        "art", "set", p, &id, "--at", "1in,0", "--stroke", "#000", "--lock",
    ]);
    assert!(set[0].starts_with("edited, locked 1.1 "), "{set:?}");
    let refused = run(&["art", "set", p, &id, "--hide"]);
    assert!(!refused.status.success());
    assert!(String::from_utf8_lossy(&refused.stderr).contains("is locked"));
    let refused = run(&["art", "remove", p, &id]);
    assert!(!refused.status.success());
    let set = carto(&["art", "set", p, &id, "--unlock", "--fill", "none"]);
    assert!(set[0].starts_with("unlocked, edited "), "{set:?}");
    assert!(
        set[0].contains("fill none stroke #000000 0.35 mm"),
        "{set:?}"
    );
    let unchanged = carto(&["art", "set", p, &id, "--fill", "none"]);
    assert!(unchanged[0].starts_with("unchanged "), "{unchanged:?}");
    let page = carto(&[
        "page",
        "set",
        p,
        "1",
        "--landscape",
        "--margins",
        "10mm",
        "--name",
        "Cover",
    ]);
    assert!(
        page[0].contains(" Cover 297×210 mm margins 10,10,10,10 mm bleed 0 mm 1 items"),
        "{page:?}"
    );
    assert_eq!(
        carto(&["art", "remove", p, &id]),
        ["removed 1 artwork item(s)"]
    );
    assert_eq!(json_of(&["art", "list", p, "--json"]), json!([]));
    // Units read in any case.
    let upper = carto(&[
        "art",
        "add",
        p,
        "rect",
        "--page",
        "1",
        "--at",
        "50MM,1IN",
        "--size",
        "10Mm,10PT",
    ]);
    assert!(
        upper[0].contains(" at 50,25.4 mm size 10×3.53 mm"),
        "{upper:?}"
    );
    // A page that is not there is the caller's error.
    let missing = run(&[
        "art", "add", p, "rect", "--page", "2", "--at", "0,0", "--size", "1,1",
    ]);
    assert!(!missing.status.success());
    assert!(String::from_utf8_lossy(&missing.stderr).contains("no page 2"));
}

/// A package written before schema 6 opens as 6 with no pages and says it
/// was migrated; reading it never rewrites it.
#[test]
fn a_schema_5_package_opens_as_6_without_being_rewritten() {
    let dir = tempfile::tempdir().unwrap();
    let package = dir.path().join("Five.bcarto");
    std::fs::create_dir_all(package.join("assets")).unwrap();
    let id = "5b0e9f0e-1c2d-4e3f-8a9b-0c1d2e3f4a5b";
    let text = json!({
        "schema_version": 5,
        "document_id": id,
        "revision": 4,
        "name": "Five",
        "crs": {"kind": "epsg", "code": 3857},
        "view": {"extent": {"min_x": 0.0, "min_y": 0.0, "max_x": 10.0, "max_y": 10.0},
                 "rotation_deg": 0.0},
        "layers": [],
        "terrain_presets": {}
    })
    .to_string();
    let file = package.join("project.json");
    std::fs::write(&file, &text).unwrap();
    let p = path(&package);
    let card = carto(&["describe", p]);
    assert_eq!(card[0], format!("document_id {id}"));
    assert_eq!(
        card[2..6],
        [
            "revision 4",
            "schema_version 6",
            "migrated_from_schema 5",
            "name Five"
        ]
    );
    let info = json_of(&["describe", p, "--json"]);
    assert_eq!(
        (
            info["schema_version"].clone(),
            info["migrated_from_schema"].clone()
        ),
        (json!(6), json!(5))
    );
    assert_eq!(json_of(&["page", "list", p, "--json"]), json!([]));
    assert_eq!(json_of(&["art", "list", p, "--json"]), json!([]));
    assert_eq!(
        std::fs::read_to_string(&file).unwrap(),
        text,
        "the file is untouched"
    );
    // A schema 5 file that claims pages is refused, and left as it is.
    let mut bad: Value = serde_json::from_str(&text).unwrap();
    bad["pages"] = json!([]);
    let bad = bad.to_string();
    std::fs::write(&file, &bad).unwrap();
    let refused = run(&["describe", p]);
    assert!(!refused.status.success());
    assert!(String::from_utf8_lossy(&refused.stderr).contains("before 6 cannot contain pages"));
    assert_eq!(std::fs::read_to_string(&file).unwrap(), bad);
    // So is a kind this build does not know, in a schema 6 file.
    let mut future: Value = serde_json::from_str(&text).unwrap();
    future["schema_version"] = 6.into();
    future["pages"] = json!([{"id": id, "name": "P", "size_pt": [100.0, 100.0],
        "margins_pt": [0.0, 0.0, 0.0, 0.0], "bleed_pt": 0.0,
        "items": [{"id": id, "name": "S", "visible": true, "locked": false,
                   "transform": [1.0, 0.0, 0.0, 1.0, 0.0, 0.0],
                   "appearance": {"fill": null, "stroke": null},
                   "kind": {"type": "spiral", "turns": 3}}]}]);
    let future = future.to_string();
    std::fs::write(&file, &future).unwrap();
    let refused = run(&["art", "list", p]);
    assert!(!refused.status.success());
    let refused = run(&["page", "add", p, "--size", "A5"]);
    assert!(!refused.status.success());
    assert_eq!(
        std::fs::read_to_string(&file).unwrap(),
        future,
        "never rewritten"
    );
}

/// #842's acceptance through the real binary: the issue's curve from SVG
/// path data, read back with nodes, handles and exact bounds; a closed
/// ring; invalid input changes nothing; nodes are replaced and read back.
#[test]
fn bezier_paths_from_the_cli_show_nodes_handles_and_exact_bounds() {
    let dir = tempfile::tempdir().unwrap();
    let package = dir.path().join("a.bcarto");
    let p = path(&package);
    carto(&["new", p]);
    carto(&["page", "add", p, "--size", "A4"]);
    let added = carto(&[
        "art",
        "add",
        p,
        "path",
        "--page",
        "1",
        "--svg-d",
        "M10 10 C40 0 60 40 90 10",
        "--stroke",
        "#000",
    ]);
    // Bounds in mm: x 10–90 pt, y at t = (5 ∓ √13)/12.
    assert!(
        added[0].ends_with(
            "path “Path 1” at 0,0 mm nodes 2 open bounds 3.53,2.95–31.75,7.54 mm \
             fill none stroke #000000 0.35 mm"
        ),
        "{added:?}"
    );
    let list = json_of(&["art", "list", p, "--json"]);
    let id = list[0]["node"]["id"].as_str().unwrap().to_string();
    let got = json_of(&["art", "get", p, &id, "--json"]);
    assert_eq!(got["node"], list[0]["node"]);
    assert_eq!(got["bounds_pt"], list[0]["bounds_pt"]);
    assert_eq!(
        got["node"]["kind"],
        json!({"type": "path", "fill_rule": "nonzero", "subpaths": [{"closed": false, "nodes": [
            {"id": 1, "p": [10.0, 10.0], "out": [40.0, 0.0], "mode": "corner"},
            {"id": 2, "p": [90.0, 10.0], "in": [60.0, 40.0], "mode": "corner"}]}]})
    );
    assert_eq!(got["svg_d"], "M10 10 C40 0 60 40 90 10");
    assert_eq!(
        (got["node_count"].clone(), got["closed"].clone()),
        (json!(2), json!([false]))
    );
    let y = |t: f64| {
        let m = 1.0 - t;
        m * m * m * 10.0 + 3.0 * m * t * t * 40.0 + t * t * t * 10.0
    };
    let r = 13f64.sqrt();
    let analytic = [10.0, y((5.0 - r) / 12.0), 90.0, y((5.0 + r) / 12.0)];
    for (i, want) in analytic.iter().enumerate() {
        // #839's analytic tolerance, 0.01 pt.
        assert!(
            (got["bounds_pt"][i].as_f64().unwrap() - want).abs() <= 0.01,
            "{got}"
        );
    }
    let text = carto(&["art", "get", p, &id]);
    // Its line, the path data and one line per node on the page (#861).
    assert_eq!(text.len(), 4, "{text:?}");
    assert_eq!(text[1], "svg-d M10 10 C40 0 60 40 90 10");
    assert_eq!(
        text[2],
        "node 1 subpath 1 corner at 3.53,3.53 mm in none out 14.11,0 mm"
    );

    // A closed ring, placed with --at, from Subpath JSON.
    let ring = json!([{"closed": true, "nodes": [
        {"id": 1, "p": [0, 50], "in": [0, 116], "out": [0, -16], "mode": "symmetric"},
        {"id": 2, "p": [100, 50], "in": [100, -16], "out": [100, 116], "mode": "symmetric"}]}]);
    let added = carto(&[
        "art",
        "add",
        p,
        "path",
        "--page",
        "1",
        "--subpaths",
        &ring.to_string(),
        "--at",
        "20mm,20mm",
        "--fill",
        "#336699",
        "--fill-rule",
        "evenodd",
        "--name",
        "Lens",
    ]);
    assert!(
        added[0].contains("path “Lens” at 20,20 mm nodes 2 closed "),
        "{added:?}"
    );

    // Invalid input fails and leaves the package as it was.
    let project = || std::fs::read(package.join("project.json")).unwrap();
    let before = project();
    for args in [
        vec!["art", "add", p, "path", "--page", "1", "--svg-d", "M10 10"],
        vec![
            "art",
            "add",
            p,
            "path",
            "--page",
            "1",
            "--svg-d",
            "M0 0 A5 5 0 0 1 10 0",
        ],
        vec!["art", "add", p, "path", "--page", "1", "--subpaths", "[]"],
        vec!["art", "add", p, "path", "--page", "1"],
        vec!["art", "set", p, &id, "--svg-d", "M0 0 L1"],
        vec!["art", "set", p, &id, "--size", "1,1"],
    ] {
        let out = run(&args);
        assert!(!out.status.success(), "{args:?}");
        assert!(!String::from_utf8_lossy(&out.stderr).is_empty(), "{args:?}");
    }
    assert_eq!(project(), before, "nothing was written");

    // Replacing the nodes is saved; the same nodes again are not. (The CLI
    // has no undo command: the exact undo of a node replacement is checked
    // in carto-session and carto-ffi.)
    let set = carto(&["art", "set", p, &id, "--svg-d", "M0 0 L10 0 L10 10 Z"]);
    assert!(set[0].starts_with("nodes replaced 1.1 "), "{set:?}");
    assert!(
        set[0].contains("nodes 3 closed bounds 0,0–3.53,3.53 mm"),
        "{set:?}"
    );
    let again = carto(&["art", "set", p, &id, "--svg-d", "M0 0 L10 0 L10 10 Z"]);
    assert!(again[0].starts_with("unchanged "), "{again:?}");
    let text = carto(&["art", "get", p, &id]);
    assert_eq!(text[1], "svg-d M0 0 L10 0 L10 10 Z");
}

/// #845 through the real binary: the issue's title from `carto art add
/// text`, read back with its layout, exported to an SVG with a real
/// `<text>` and edited; an unknown family is a warning on the export, never
/// silent. (Undo is the session's: `carto_session::art::text`'s tests.)
#[test]
fn point_text_from_the_cli_exports_as_text_and_survives_reopening() {
    let dir = tempfile::tempdir().unwrap();
    let package = dir.path().join("t.bcarto");
    let p = path(&package);
    carto(&["new", p]);
    carto(&["page", "add", p, "--size", "A4"]);
    let content = "A\u{30A}lesund Ο\u{313}\u{301}λυμπος\n槍ヶ岳";
    let added = json_of(&[
        "art",
        "add",
        p,
        "text",
        "--page",
        "1",
        "--at",
        "30mm,25mm",
        "--text",
        content,
        "--font",
        "Georgia",
        "--size",
        "48pt",
        "--align",
        "center",
        "--json",
    ]);
    let id = added["node"]["id"].as_str().unwrap().to_owned();
    assert_eq!(added["node"]["kind"]["type"], "text");
    assert_eq!(added["node"]["kind"]["content"], content);
    assert_eq!(added["node"]["kind"]["font"]["family"], "Georgia");
    assert!(close(&added["node"]["kind"]["font"]["size_pt"], 48.0));
    assert_eq!(added["node"]["kind"]["align"], "center");
    assert!(close(&added["node"]["transform"][4], 30.0 * 72.0 / 25.4));
    // Reopened: the same bytes, two lines, and the face it is set in.
    let got = json_of(&["art", "get", p, &id, "--json"]);
    assert_eq!(
        got["node"]["kind"]["content"].as_str().unwrap().as_bytes(),
        content.as_bytes()
    );
    assert_eq!(got["layout"]["lines"].as_array().unwrap().len(), 2);
    let lines = carto(&["art", "get", p, &id]);
    assert!(
        lines[0].contains("+1 lines font “Georgia” 48 pt center"),
        "{lines:?}"
    );
    assert!(lines.iter().any(|l| l == "line 2 “槍ヶ岳”"), "{lines:?}");
    // The SVG carries a real <text> element.
    let svg = dir.path().join("t.svg");
    carto(&["page", "export", p, "--page", "1", "--out", path(&svg)]);
    let text = std::fs::read_to_string(&svg).unwrap();
    assert!(text.contains("<text "), "{text}");
    assert!(text.contains("槍ヶ岳"), "{text}");
    // An edit to the font, saved and reopened.
    let edited = carto(&[
        "art",
        "set",
        p,
        &id,
        "--font",
        "Aventa Next 4c1d",
        "--font-size",
        "24pt",
    ]);
    assert!(edited[0].starts_with("text edited"), "{edited:?}");
    let got = json_of(&["art", "get", p, &id, "--json"]);
    assert_eq!(got["node"]["kind"]["font"]["family"], "Aventa Next 4c1d");
    assert_eq!(got["layout"]["substituted"], true);
    assert_eq!(got["node"]["kind"]["content"], content);
    // The export reports the substitution on stderr and still writes.
    let png = dir.path().join("t.png");
    let output = run(&["page", "export", p, "--page", "1", "--out", path(&png)]);
    assert!(output.status.success());
    let stderr = String::from_utf8(output.stderr).unwrap();
    assert!(
        stderr.contains("warning: artwork “")
            && stderr.contains("“Aventa Next 4c1d”, which is not installed"),
        "{stderr}"
    );
    assert!(png.exists());
}

/// #851's click path through the real binary: an overset box reports
/// `overset: true` in `art get --layout --json`, a bigger `--box` clears
/// it, a title set `--on-path` along a path exports as a real
/// `<textPath>`, and the overset box's hidden words survive reopening.
#[test]
fn area_and_path_text_from_the_cli_report_overset_and_export_a_text_path() {
    let dir = tempfile::tempdir().unwrap();
    let package = dir.path().join("f.bcarto");
    let p = path(&package);
    carto(&["new", p]);
    carto(&["page", "add", p, "--size", "A4"]);
    let arc = json_of(&[
        "art",
        "add",
        p,
        "path",
        "--page",
        "1",
        "--at",
        "85pt,120pt",
        "--svg-d",
        "M0 120 C150 0 270 0 420 120",
        "--stroke",
        "#888",
        "--json",
    ]);
    let arc = arc["node"]["id"].as_str().unwrap().to_owned();
    let content = "This box is one line high, so most of this sentence does not fit: it is \
        overset, kept in full and not drawn.";
    let boxed = json_of(&[
        "art",
        "add",
        p,
        "text",
        "--page",
        "1",
        "--at",
        "85pt,300pt",
        "--text",
        content,
        "--font",
        "Helvetica",
        "--size",
        "12pt",
        "--box",
        "180pt,24pt",
        "--inset",
        "4pt",
        "--json",
    ]);
    let boxed = boxed["node"]["id"].as_str().unwrap().to_owned();
    let layout = json_of(&["art", "get", p, &boxed, "--layout", "--json"]);
    assert_eq!(layout["frame"], "area");
    assert_eq!(layout["overset"], true, "{layout}");
    let lines = carto(&["art", "get", p, &boxed, "--layout"]);
    assert!(
        lines[0].contains(" box 63.5×8.47 mm inset 1.41 mm"),
        "{lines:?}"
    );
    assert!(lines[1].ends_with(" overset"), "{lines:?}");
    let set = carto(&["art", "set", p, &boxed, "--box", "180pt,200pt"]);
    assert!(set[0].starts_with("text frame set"), "{set:?}");
    let layout = json_of(&["art", "get", p, &boxed, "--layout", "--json"]);
    assert_eq!(layout["overset"], false, "{layout}");
    assert_eq!(layout["line_count"], layout["visible_line_count"]);
    // Back to one line: overset again, and its words are kept on reopening.
    carto(&["art", "set", p, &boxed, "--box", "180pt,24pt"]);
    let got = json_of(&["art", "get", p, &boxed, "--json"]);
    assert_eq!(got["node"]["kind"]["content"], content);
    assert_eq!(got["node"]["kind"]["frame"]["h"], 24.0);
    assert_eq!(got["layout"]["overset"], true);

    let curved = json_of(&[
        "art",
        "add",
        p,
        "text",
        "--page",
        "1",
        "--at",
        "0,0",
        "--text",
        "Larkspur Range",
        "--font",
        "Georgia",
        "--size",
        "36pt",
        "--align",
        "center",
        "--on-path",
        &arc,
        "--offset",
        "220pt",
        "--json",
    ]);
    assert_eq!(curved["node"]["kind"]["frame"]["type"], "on_path");
    assert_eq!(curved["node"]["kind"]["frame"]["path"], arc.as_str());
    let curved = curved["node"]["id"].as_str().unwrap().to_owned();
    let layout = json_of(&["art", "get", p, &curved, "--layout", "--json"]);
    assert_eq!(layout["overset"], false, "{layout}");
    let svg = dir.path().join("f.svg");
    let output = run(&["page", "export", p, "--page", "1", "--out", path(&svg)]);
    assert!(output.status.success());
    let stderr = String::from_utf8(output.stderr).unwrap();
    assert!(
        stderr.contains("is overset: 1 of its") && stderr.contains("the text is kept"),
        "{stderr}"
    );
    let text = std::fs::read_to_string(&svg).unwrap();
    assert!(text.contains("<textPath "), "{text}");
    assert!(text.contains(">Larkspur Range</textPath>"), "{text}");
    assert!(
        !text.contains("kept in full"),
        "overset words are not drawn"
    );
    let png = dir.path().join("f.png");
    carto(&["page", "export", p, "--page", "1", "--out", path(&png)]);
    // Refusals change nothing: a frame option for the wrong frame, a path
    // that is not a path.
    let bad = run(&["art", "set", p, &curved, "--on-path", &boxed]);
    assert!(!bad.status.success());
    assert!(
        String::from_utf8(bad.stderr)
            .unwrap()
            .contains("not a path"),
        "a text is not a path"
    );
    let bad = run(&["art", "set", p, &boxed, "--inset", "2pt", "--on-path", &arc]);
    assert!(!bad.status.success());
    let again = json_of(&["art", "get", p, &curved, "--json"]);
    assert_eq!(again["node"]["kind"]["frame"]["path"], arc.as_str());
}

#[test]
fn cli_parametric_shape_round_trips_physical_size_and_expands_in_place() {
    let temp = tempfile::tempdir().unwrap();
    let package = temp.path().join("shapes.bcarto");
    let p = path(&package);
    carto(&["new", p]);
    carto(&["page", "add", p, "--size", "A4"]);
    let added = json_of(&[
        "art",
        "shape",
        "add",
        p,
        "--page",
        "1",
        "--at",
        "20mm,30mm",
        "--fill",
        "#0080aa",
        "--json",
        "ellipse",
        "--size",
        "20mm,20mm",
    ]);
    let id = added["node"]["id"].as_str().unwrap();
    assert_eq!(
        json_of(&[
            "art",
            "shape",
            "set",
            p,
            id,
            "--json",
            "ellipse",
            "--size",
            "40mm,40mm"
        ]),
        true
    );
    let saved = json_of(&["art", "get", p, id, "--json"]);
    assert_eq!(saved["node"]["kind"]["type"], "ellipse");
    assert!(close(&saved["node"]["kind"]["w"], 40. * 72. / 25.4));
    let file = package.join("project.json");
    let bytes = std::fs::read(&file).unwrap();
    let refused = run(&[
        "art",
        "shape",
        "set",
        p,
        id,
        "polygon",
        "--size",
        "10mm,20mm",
        "--sides",
        "4",
    ]);
    assert!(!refused.status.success());
    assert_eq!(std::fs::read(file).unwrap(), bytes);
    assert_eq!(json_of(&["art", "shape", "expand", p, id, "--json"]), true);
    let listed = json_of(&["art", "list", p, "--json"]);
    assert_eq!(listed[0]["node"]["id"], id);
    assert_eq!(listed[0]["node"]["kind"]["type"], "path");
    assert_eq!(listed[0]["node"]["appearance"], saved["node"]["appearance"]);
    assert_eq!(listed[0]["bounds_pt"], saved["bounds_pt"]);
}
