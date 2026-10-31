//! #859 through the real binary: `carto art add locator` adds a locator for
//! the page's map frame in one undo step, `carto art override` lists and
//! changes how a layer shows in one frame only, and `carto page export`
//! gives the main frame's pixels byte-identical before and after the
//! locator and its override (the locator is cropped out). Synthetic data
//! (owner decision D-3); skips when DuckDB's spatial extension is missing.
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

const PEAKS: &str = r#"{"type":"FeatureCollection","features":[
  {"type":"Feature","properties":{"name":"Alpha"},"geometry":{"type":"Point","coordinates":[11.0,47.0]}},
  {"type":"Feature","properties":{"name":"Beta"},"geometry":{"type":"Point","coordinates":[11.01,47.005]}}]}"#;
const LAKES: &str = r#"{"type":"FeatureCollection","features":[
  {"type":"Feature","properties":{"name":"Lake"},"geometry":{"type":"Polygon","coordinates":
    [[[10.99,46.99],[11.01,46.99],[11.01,47.01],[10.99,46.99]]]}}]}"#;

/// The RGB of the box `[x0, y0, x1, y1]` (pixels) cut from a PNG.
fn crop(file: &Path, b: [u32; 4]) -> Vec<u8> {
    let decoder = png::Decoder::new(std::io::BufReader::new(std::fs::File::open(file).unwrap()));
    let mut reader = decoder.read_info().unwrap();
    let mut buf = vec![0; reader.output_buffer_size().unwrap()];
    let info = reader.next_frame(&mut buf).unwrap();
    let bpp = info.color_type.samples();
    let mut out = Vec::new();
    for y in b[1]..b[3] {
        let row = (y * info.width) as usize * bpp;
        out.extend_from_slice(&buf[row + b[0] as usize * bpp..row + b[2] as usize * bpp]);
    }
    out
}

#[test]
fn a_frame_is_overridden_and_a_locator_added_from_the_cli() {
    if carto_data::Database::open_in_memory().is_err() {
        eprintln!(
            "skipped a_frame_is_overridden_and_a_locator_added_from_the_cli: spatial extension unavailable"
        );
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let package = dir.path().join("o.bcarto");
    let p = path(&package);
    carto(&["new", p, "--crs", "EPSG:32632"]);
    for (name, json) in [("peaks", PEAKS), ("lakes", LAKES)] {
        let file = dir.path().join(format!("{name}.geojson"));
        std::fs::write(&file, json).unwrap();
        carto(&["add", p, path(&file)]);
    }
    let tree = carto(&["capability", "invoke", p, "layer.tree.list"]);
    let tree: serde_json::Value = serde_json::from_str(&tree[0]).unwrap();
    let id_of = |name: &str| {
        tree["result"]
            .as_array()
            .unwrap()
            .iter()
            .find(|l| l["name"] == name)
            .unwrap()["id"]
            .as_str()
            .unwrap()
            .to_string()
    };
    let peaks = id_of("peaks");
    carto(&[
        "style",
        "set",
        p,
        &peaks,
        "--json",
        r##"{"rules": [{"name": "peak", "symbol": {"layers": [
          {"type": "marker", "shape": "triangle", "size": 6, "fill": "#5d4037"},
          {"type": "label", "text": {"sql": "name"}, "size": 9}]}}]}"##,
    ]);
    carto(&["page", "add", p, "--size", "A4", "--margins", "10mm"]);

    // No frame yet: the locator is refused, naming Add Map Frame.
    let refused = run(&["art", "add", p, "locator", "--page", "1"]);
    assert!(!refused.status.success());
    let err = String::from_utf8_lossy(&refused.stderr);
    assert!(err.contains("Add Map Frame"), "{err}");

    let added = carto(&[
        "art",
        "add",
        p,
        "frame",
        "--page",
        "1",
        "--at",
        "10mm,40mm",
        "--size",
        "120mm,90mm",
        "--center",
        "652049.037,5207105.327",
        "--scale",
        "25000",
        "--name",
        "Main",
    ]);
    let main = added[0].split_whitespace().nth(2).unwrap().to_string();
    let export = |name: &str| {
        let out = dir.path().join(name);
        carto(&[
            "page",
            "export",
            p,
            "--page",
            "1",
            "--dpi",
            "72",
            "-o",
            path(&out),
        ]);
        out
    };
    // The main frame's box in 72 dpi pixels, grown by 2.
    let mm = |v: f64| (v * 72.0 / 25.4).round() as u32;
    let main_box = [mm(10.0) - 2, mm(40.0) - 2, mm(130.0) + 2, mm(130.0) + 2];
    let before = crop(&export("before.png"), main_box);

    // The locator: one step, named Locator, its overrides listed.
    let locator_line = carto(&["art", "add", p, "locator", "--page", "1"]);
    assert!(
        locator_line[0].starts_with("added 1.2 "),
        "{locator_line:?}"
    );
    assert!(locator_line[0].contains("“Locator”"), "{locator_line:?}");
    assert!(
        locator_line[0].contains("scale 1:250000"),
        "{locator_line:?}"
    );
    let locator = locator_line[0]
        .split_whitespace()
        .nth(2)
        .unwrap()
        .to_string();
    let list = carto(&["art", "override", p, &locator]);
    assert_eq!(list.len(), 2, "{list:?}");
    let peaks_line = list.iter().find(|l| l.contains("“peaks”")).unwrap();
    assert!(
        peaks_line.ends_with("vector hidden labels off override visible=false labels=false"),
        "{peaks_line}"
    );
    let lakes_line = list.iter().find(|l| l.contains("“lakes”")).unwrap();
    assert!(lakes_line.ends_with("vector shown"), "{lakes_line}");
    let get = carto(&["art", "get", p, &locator]);
    assert_eq!(
        get.last().unwrap(),
        "overrides hidden “peaks”; labels off “peaks”"
    );
    // The main frame has none: no overrides line.
    assert!(
        !carto(&["art", "get", p, &main])
            .iter()
            .any(|l| l.starts_with("overrides"))
    );

    // Show the peaks in the locator, by name; labels stay off.
    let set = carto(&[
        "art",
        "override",
        p,
        &locator,
        "--layer",
        "peaks",
        "--visible",
        "true",
    ]);
    assert_eq!(set[0], "override set");
    assert!(
        set[1].ends_with("vector shown labels off override labels=false"),
        "{set:?}"
    );
    let same = carto(&[
        "art",
        "override",
        p,
        &locator,
        "--layer",
        "peaks",
        "--visible",
        "true",
    ]);
    assert_eq!(same[0], "unchanged");
    // Clear it by id: the peaks are back to the shared layers.
    let cleared = carto(&["art", "override", p, &locator, "--layer", &peaks, "--clear"]);
    assert_eq!(cleared[0], "override set");
    assert!(
        cleared[1].ends_with("vector shown labels on"),
        "{cleared:?}"
    );

    // The main frame's pixels did not move.
    let after = crop(&export("after.png"), main_box);
    assert_eq!(before, after, "the main frame is byte-identical");

    // JSON output and bad input.
    let json: serde_json::Value =
        serde_json::from_str(&carto(&["art", "override", p, &locator, "--json"])[0]).unwrap();
    assert_eq!(json["name"], "Locator");
    assert_eq!(json["layers"].as_array().unwrap().len(), 2);
    let bad = run(&[
        "art",
        "override",
        p,
        &locator,
        "--layer",
        "nope",
        "--visible",
        "false",
    ]);
    assert!(!bad.status.success());
    assert!(String::from_utf8_lossy(&bad.stderr).contains("no layer has the id or name"));
    let lonely = run(&["art", "override", p, &locator, "--visible", "false"]);
    assert!(!lonely.status.success(), "--visible needs --layer");
}
