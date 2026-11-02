//! #853's acceptance through the real binary, on the two-frame A2 poster
//! (testdata/m5/recipes/two-frame-a2.json) without its fetched countries
//! layer (D-3: the bar measures the frame, not the data): the main frame,
//! given EPSG:32632 at 500000,5200000 (its central meridian, k = 0.9996)
//! and 1:25 000, gets a bar that reads 0–1 km at 39.98 mm, and 0–2 km at
//! the same length at 1:50 000; the world Equal Earth locator's bar says
//! the scale varies. Removing the frame needs a choice; the page exports.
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

#[test]
fn a_scale_bar_is_added_read_and_follows_its_frame_from_the_cli() {
    let dir = tempfile::tempdir().unwrap();
    let package = dir.path().join("poster.bcarto");
    let p = path(&package);
    carto(&["new", p, "--name", "Two frames", "--crs", "EPSG:8857"]);
    carto(&[
        "page",
        "add",
        p,
        "--size",
        "A2",
        "--margins",
        "15mm",
        "--bleed",
        "3mm",
    ]);
    let main = carto(&[
        "art",
        "add",
        p,
        "frame",
        "--page",
        "1",
        "--at",
        "15mm,15mm",
        "--size",
        "390mm,450mm",
        "--center",
        "0,0",
        "--scale",
        "15000000",
        "--stroke",
        "#000000",
        "--name",
        "Main map",
    ]);
    let main = id_of(&main[0]);
    let locator = carto(&[
        "art",
        "add",
        p,
        "frame",
        "--page",
        "1",
        "--at",
        "15mm,480mm",
        "--size",
        "120mm,90mm",
        "--center",
        "0,0",
        "--scale",
        "300000000",
        "--stroke",
        "#000000",
        "--name",
        "Locator",
    ]);
    let locator = id_of(&locator[0]);
    // The 1:25 000 frame: UTM 32N on its central meridian.
    carto(&[
        "art",
        "set",
        p,
        &main,
        "--crs",
        "EPSG:32632",
        "--center",
        "500000,5200000",
        "--scale",
        "25000",
    ]);

    let added = carto(&[
        "art",
        "add",
        p,
        "scale-bar",
        "--page",
        "1",
        "--frame",
        &main,
        "--at",
        "300mm,470mm",
        "--length",
        "50mm",
        "--name",
        "Scale",
    ]);
    assert!(
        added[0].contains(" scale_bar “Scale” at 300,470 mm frame "),
        "{added:?}"
    );
    assert!(
        added[0].contains("metric 4 segments alternating length ≤50 mm"),
        "{added:?}"
    );
    assert_eq!(
        added[1],
        "scale bar 0–1 km at 39.98 mm, projected k=0.9996, measured at frame centre"
    );
    let bar = id_of(&added[0]);

    // The frame's scale changes; the bar follows.
    carto(&["art", "set", p, &main, "--scale", "50000"]);
    let got = carto(&["art", "get", p, &bar]);
    assert_eq!(
        got[1],
        "scale bar 0–2 km at 39.98 mm, projected k=0.9996, measured at frame centre"
    );
    let json: serde_json::Value =
        serde_json::from_str(&carto(&["art", "get", p, &bar, "--json"])[0]).unwrap();
    assert_eq!(json["ground_length_m"], 2000.0);
    assert!((json["length_pt"].as_f64().unwrap() / (72.0 / 25.4) - 40.0).abs() < 0.1);

    // The world locator: its scale varies.
    let world = carto(&[
        "art",
        "add",
        p,
        "scale-bar",
        "--page",
        "1",
        "--frame",
        &locator,
        "--at",
        "150mm,480mm",
        "--units",
        "imperial",
        "--style",
        "ticks",
        "--segments",
        "2",
    ]);
    assert!(
        world[1].ends_with(", scale varies; measured at centre"),
        "{world:?}"
    );
    assert!(world[1].contains(" mi at "), "{world:?}");

    // Its own options: one more step.
    let set = carto(&[
        "art",
        "set",
        p,
        &bar,
        "--segments",
        "2",
        "--no-note",
        "--font-size",
        "9pt",
    ]);
    assert!(set[0].starts_with("scale bar changed "), "{set:?}");
    assert!(
        set[0].contains("2 segments") && set[0].ends_with("9 pt no note fill #000000 stroke none"),
        "{set:?}"
    );

    // The page exports with the bar drawn: the screenshot stand-in.
    let png = dir.path().join("poster.png");
    let wrote = carto(&[
        "page",
        "export",
        p,
        "--page",
        "1",
        "--out",
        path(&png),
        "--dpi",
        "300",
    ]);
    assert!(wrote[0].starts_with("wrote "), "{wrote:?}");
    assert!(png.exists());

    // Removing the frame needs a choice; with one it is one step.
    let refused = run(&["art", "remove", p, &main]);
    assert!(!refused.status.success());
    let message = String::from_utf8_lossy(&refused.stderr);
    assert!(
        message.contains("retarget") && message.contains("“Scale”"),
        "{message}"
    );
    carto(&["art", "remove", p, &main, "--retarget", &locator]);
    let got = carto(&["art", "get", p, &bar]);
    assert!(got[1].contains("scale varies"), "{got:?}");
}

#[test]
fn page_lifecycle_reopens_a_duplicate_with_its_own_frame_and_bar() {
    use serde_json::Value;
    let dir = tempfile::tempdir().unwrap();
    let package = dir.path().join("Field atlas.bcarto");
    let p = path(&package);
    let json = |args: &[&str]| serde_json::from_str::<Value>(&carto(args).join("\n")).unwrap();
    carto(&["new", p, "--name", "Atlas"]);
    let original = json(&[
        "page", "add", p, "--size", "A2", "--name", "State", "--json",
    ]);
    let frame = id_of(
        &carto(&[
            "art",
            "add",
            p,
            "frame",
            "--page",
            "1",
            "--size",
            "200mm,100mm",
            "--center",
            "0,0",
            "--scale",
            "250000",
            "--name",
            "Main map",
        ])[0],
    );
    carto(&[
        "art",
        "add",
        p,
        "scale-bar",
        "--page",
        "1",
        "--frame",
        &frame,
        "--at",
        "12mm,14mm",
        "--name",
        "Distance",
    ]);
    let copy = json(&["page", "duplicate", p, "1", "--name", "Region", "--json"]);
    assert_ne!(original["id"], copy["id"]);
    let items = json(&["art", "list", p, "--page", "2", "--json"]);
    let rows = items.as_array().unwrap();
    let map = rows
        .iter()
        .find(|r| r["node"]["name"] == "Main map")
        .unwrap();
    let bar = rows
        .iter()
        .find(|r| r["node"]["name"] == "Distance")
        .unwrap();
    let get = json(&[
        "art",
        "get",
        p,
        bar["node"]["id"].as_str().unwrap(),
        "--json",
    ]);
    assert_eq!(get["frame_id"], map["node"]["id"]);
    assert_ne!(get["frame_id"], frame);
    carto(&["page", "move", p, "2", "--to", "1"]);
    let report = json(&["page", "dependencies", p, "2"]);
    assert_eq!(report["page"], original["id"]);
    carto(&["page", "remove", p, "2"]);
    let pages = json(&["page", "list", p, "--json"]);
    assert_eq!(pages.as_array().unwrap().len(), 1);
    assert_eq!(pages[0]["id"], copy["id"]);
}
