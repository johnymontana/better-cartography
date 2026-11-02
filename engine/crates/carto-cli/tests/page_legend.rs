//! #856's acceptance through the real binary on a small synthetic countries
//! file (D-3; the Natural Earth run is the session's
//! `natural_earth_countries_list_three_rules_then_four`): three population
//! rules give a legend of three samples, `carto style set` adds a fourth
//! and the re-export lists four; the SVG holds each sample's path and a
//! `<text>` per label; the legend's own options are one more step; removing
//! its frame needs a choice. A test passes, with a note, when DuckDB's
//! spatial extension cannot be loaded.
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

/// The id in an `art add` line: `added <page>.<n> <id> …`.
fn id_of(line: &str) -> String {
    line.split_whitespace().nth(2).unwrap().to_string()
}

/// Three countries, one per population class.
const COUNTRIES: &str = r#"{"type":"FeatureCollection","features":[
  {"type":"Feature","properties":{"NAME":"A","POP_EST":5e6},"geometry":{"type":"Polygon","coordinates":[[[-60,-10],[-40,-10],[-40,10],[-60,10],[-60,-10]]]}},
  {"type":"Feature","properties":{"NAME":"B","POP_EST":5e7},"geometry":{"type":"Polygon","coordinates":[[[0,-10],[20,-10],[20,10],[0,10],[0,-10]]]}},
  {"type":"Feature","properties":{"NAME":"C","POP_EST":5e8},"geometry":{"type":"Polygon","coordinates":[[[60,-10],[80,-10],[80,10],[60,10],[60,-10]]]}}
]}"#;

fn rule(name: &str, filter: &str, color: &str) -> serde_json::Value {
    serde_json::json!({"name": name, "filter": filter, "symbol": {"layers": [
        {"type": "fill", "color": color},
        {"type": "stroke", "color": "#ffffff", "width": 0.25}]}})
}

/// The labels of the `data-name="Legend"` group's `<text>` elements, and
/// how many `<path>` elements with geometry it holds.
fn svg_legend(svg: &Path) -> (Vec<String>, usize) {
    let text = std::fs::read_to_string(svg).unwrap();
    let doc = roxmltree::Document::parse(&text).unwrap();
    let legend = doc
        .descendants()
        .find(|n| n.has_tag_name("g") && n.attribute("data-name") == Some("Legend"))
        .expect("the legend's group");
    let texts = legend
        .descendants()
        .filter(|n| n.has_tag_name("text"))
        .map(|n| {
            n.descendants()
                .filter(|d| d.is_text())
                .filter_map(|d| d.text())
                .collect::<String>()
        })
        .collect();
    let paths = legend
        .descendants()
        .filter(|n| n.has_tag_name("path"))
        .filter(|n| n.attribute("d").is_some_and(|d| !d.is_empty()))
        .count();
    (texts, paths)
}

#[test]
fn a_legend_is_added_read_and_follows_a_new_rule_from_the_cli() {
    if let Err(e) = carto_data::Database::open_in_memory() {
        eprintln!("skipped: spatial extension unavailable ({e})");
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let package = dir.path().join("legend.bcarto");
    let p = path(&package);
    let data = dir.path().join("countries.geojson");
    std::fs::write(&data, COUNTRIES).unwrap();
    carto(&["new", p, "--name", "Legend", "--crs", "EPSG:8857"]);
    let added = carto(&["add", p, path(&data)]);
    let layer = added
        .iter()
        .find_map(|l| l.split("id=").nth(1))
        .expect("the layer's id")
        .to_string();
    let three = serde_json::json!({"rules": [
        rule("Under 10 million", "POP_EST < 1e7", "#c7e9c0"),
        rule("10 to 100 million", "POP_EST >= 1e7 AND POP_EST < 1e8", "#74c476"),
        rule("100 million or more", "POP_EST >= 1e8", "#238b45"),
    ]});
    carto(&["style", "set", p, &layer, "--json", &three.to_string()]);
    carto(&["page", "add", p, "--size", "A4"]);
    let frame = carto(&[
        "art",
        "add",
        p,
        "frame",
        "--page",
        "1",
        "--at",
        "15mm,15mm",
        "--size",
        "180mm,105mm",
        "--center",
        "0,0",
        "--scale",
        "180000000",
        "--stroke",
        "#000000",
        "--name",
        "World",
    ]);
    let frame = id_of(&frame[0]);
    let added = carto(&[
        "art",
        "add",
        p,
        "legend",
        "--page",
        "1",
        "--frame",
        &frame,
        "--at",
        "15mm,130mm",
        "--heading",
        "Population",
        "--name",
        "Legend",
    ]);
    assert!(
        added[0].contains(" legend “Legend” at 15,130 mm frame ")
            && added[0].contains(" all_rules 1 column font “Helvetica” 8 pt heading “Population”"),
        "{added:?}"
    );
    assert_eq!(added[1], "legend 3 of 3 entries in 1 column");
    assert!(
        added[2].starts_with("entry 1,1 fill “Under 10 million” layer “countries” rule 0"),
        "{added:?}"
    );
    let legend = id_of(&added[0]);

    let svg = dir.path().join("three.svg");
    carto(&["page", "export", p, "--page", "1", "--out", path(&svg)]);
    let (texts, paths) = svg_legend(&svg);
    assert_eq!(
        texts,
        [
            "Population",
            "Under 10 million",
            "10 to 100 million",
            "100 million or more"
        ]
    );
    assert_eq!(paths, 3);
    let png = dir.path().join("three.png");
    let wrote = carto(&["page", "export", p, "--page", "1", "--out", path(&png)]);
    assert!(wrote[0].starts_with("wrote "), "{wrote:?}");

    // A fourth rule; the legend follows and the re-export lists four.
    let mut four = three.clone();
    four["rules"]
        .as_array_mut()
        .unwrap()
        .push(rule("No estimate", "POP_EST IS NULL", "#bdbdbd"));
    carto(&["style", "set", p, &layer, "--json", &four.to_string()]);
    let got = carto(&["art", "get", p, &legend]);
    assert_eq!(got[1], "legend 4 of 4 entries in 1 column");
    assert!(
        got[5].starts_with("entry 1,4 fill “No estimate”"),
        "{got:?}"
    );
    let json: serde_json::Value =
        serde_json::from_str(&carto(&["art", "get", p, &legend, "--json"])[0]).unwrap();
    assert_eq!(json["entries"].as_array().unwrap().len(), 4);
    assert_eq!(json["entries"][3]["id"]["rule_index"], 3);
    assert_eq!(json["entries"][3]["id"]["rule_name"], "No estimate");
    let svg = dir.path().join("four.svg");
    carto(&["page", "export", p, "--page", "1", "--out", path(&svg)]);
    let (texts, paths) = svg_legend(&svg);
    assert_eq!(texts.len(), 5);
    assert_eq!(texts[4], "No estimate");
    assert_eq!(paths, 4);

    // Its own options: one more step; two columns of two.
    let set = carto(&[
        "art",
        "set",
        p,
        &legend,
        "--columns",
        "2",
        "--heading",
        "",
        "--font-size",
        "9pt",
    ]);
    assert!(set[0].starts_with("legend changed "), "{set:?}");
    assert!(
        set[0].contains(" 2 columns font “Helvetica” 9 pt fill"),
        "{set:?}"
    );
    let got = carto(&["art", "get", p, &legend]);
    assert_eq!(got[1], "legend 4 of 4 entries in 2 columns");
    // Edit a row through the controlled CLI and re-open it through an export.
    let ids = serde_json::json!({"art_id":legend}).to_string();
    let list = carto(&[
        "capability",
        "invoke",
        p,
        "page.legend_override.list",
        "--args",
        &ids,
    ]);
    let list: serde_json::Value = serde_json::from_str(&list[0]).unwrap();
    let list = &list["result"];
    let edit = serde_json::json!({"art_id":legend,"expected_revision":list["revision"],
        "action":{"op":"set","entry_id":list["entries"][0]["entry_id"],"label":"Manual legend title"}}).to_string();
    let decision = carto(&[
        "capability",
        "check",
        p,
        "page.legend_override.apply",
        "--args",
        &edit,
    ]);
    let decision: serde_json::Value = serde_json::from_str(&decision[0]).unwrap();
    let mut args = vec![
        "capability",
        "invoke",
        p,
        "page.legend_override.apply",
        "--args",
        &edit,
    ];
    if let Some(token) = decision["approval_id"].as_str() {
        args.extend(["--approval", token]);
    }
    carto(&args);
    let renamed = dir.path().join("renamed.svg");
    carto(&["page", "export", p, "--page", "1", "--out", path(&renamed)]);
    assert!(
        svg_legend(&renamed)
            .0
            .iter()
            .any(|t| t == "Manual legend title")
    );
    // A too-short column leaves entries over, named, never dropped.
    carto(&["art", "set", p, &legend, "--max-height", "5mm"]);
    let got = carto(&["art", "get", p, &legend]);
    assert_eq!(got[1], "legend 2 of 4 entries in 2 columns, 2 do not fit");
    assert!(
        got.iter()
            .any(|l| l.starts_with("over “100 million or more”")),
        "{got:?}"
    );
    assert!(
        got.iter().any(|l| l.contains("2 of 4 entries do not fit")),
        "{got:?}"
    );
    // A rectangle is no frame to list.
    let rect = carto(&[
        "art", "add", p, "rect", "--page", "1", "--at", "0,0", "--size", "10,10",
    ]);
    let rect = id_of(&rect[0]);
    let refused = run(&["art", "set", p, &legend, "--frame", &rect]);
    assert!(!refused.status.success());
    assert!(
        String::from_utf8_lossy(&refused.stderr).contains("a legend lists a map frame"),
        "{}",
        String::from_utf8_lossy(&refused.stderr)
    );

    // Removing the frame needs a choice; with one it is one step.
    let refused = run(&["art", "remove", p, &frame]);
    assert!(!refused.status.success());
    assert!(String::from_utf8_lossy(&refused.stderr).contains("“Legend”"));
    carto(&["art", "remove", p, &frame, "--remove-linked"]);
    assert!(!run(&["art", "get", p, &legend]).status.success());
}
