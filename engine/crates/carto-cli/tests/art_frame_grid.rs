//! #872 through the real binary: `carto art grid` sets a 30° graticule on
//! an Equal Earth world frame of an A2 page as one undo step, lists what it
//! draws, styles it, adds a projected grid in another CRS, refuses a bad
//! interval without a change and clears the grids; `carto page export`
//! draws the graticule into the PNG in its colour. No data is imported
//! (a frame's grids draw without map data), so nothing is fetched.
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

/// How many pixels of a PNG are `rgb`.
fn count(file: &Path, rgb: [u8; 3]) -> usize {
    let decoder = png::Decoder::new(std::io::BufReader::new(std::fs::File::open(file).unwrap()));
    let mut reader = decoder.read_info().unwrap();
    let mut buf = vec![0; reader.output_buffer_size().unwrap()];
    let info = reader.next_frame(&mut buf).unwrap();
    let bpp = info.color_type.samples();
    buf[..info.buffer_size()]
        .chunks(bpp)
        .filter(|p| p[..3] == rgb)
        .count()
}

#[test]
fn a_frame_grid_is_set_listed_and_exported_from_the_cli() {
    let dir = tempfile::tempdir().unwrap();
    let package = dir.path().join("g.bcarto");
    let p = path(&package);
    carto(&["new", p, "--crs", "EPSG:8857"]);
    carto(&["page", "add", p, "--size", "A2", "--landscape"]);
    let added = carto(&[
        "art",
        "add",
        p,
        "frame",
        "--page",
        "1",
        "--center",
        "0,0",
        "--scale",
        "100000000",
    ]);
    let frame = added[0].split_whitespace().nth(2).unwrap().to_string();
    assert_eq!(carto(&["art", "grid", p, &frame]), ["no grids"]);

    let set = carto(&[
        "art",
        "grid",
        p,
        &frame,
        "--graticule",
        "30",
        "--stroke",
        "#ff00aa",
        "--width",
        "1pt",
    ]);
    assert_eq!(
        set,
        [
            "grids set",
            "grid 1 graticule every 30° 20 lines stroke #ff00aa 1 pt"
        ]
    );
    // The same again is no step.
    let again = carto(&[
        "art",
        "grid",
        p,
        &frame,
        "--graticule",
        "30",
        "--stroke",
        "#ff00aa",
        "--width",
        "1pt",
    ]);
    assert_eq!(again[0], "unchanged");

    let png = dir.path().join("g.png");
    carto(&[
        "page",
        "export",
        p,
        "--page",
        "1",
        "--dpi",
        "150",
        "-o",
        path(&png),
    ]);
    assert!(
        count(&png, [0xff, 0x00, 0xaa]) > 1000,
        "the graticule is drawn"
    );

    // A projected grid in another CRS joins it; an interval of 1 m over
    // the world is refused, changing nothing.
    let both = carto(&[
        "art",
        "grid",
        p,
        &frame,
        "--projected",
        "auto",
        "--grid-crs",
        "EPSG:3857",
    ]);
    assert_eq!(both.len(), 3, "{both:?}");
    assert!(
        both[2].starts_with("grid 2 projected crs EPSG:3857 every ") && both[2].contains("(auto)"),
        "{both:?}"
    );
    let refused = run(&[
        "art",
        "grid",
        p,
        &frame,
        "--projected",
        "1",
        "--grid-crs",
        "EPSG:3857",
    ]);
    assert!(!refused.status.success());
    let stderr = String::from_utf8_lossy(&refused.stderr);
    assert!(stderr.contains("a grid draws at most 1000"), "{stderr}");
    let json: serde_json::Value =
        serde_json::from_str(&carto(&["art", "grid", p, &frame, "--json"])[0]).unwrap();
    assert_eq!(json["grids"].as_array().unwrap().len(), 2);
    assert_eq!(json["grids"][0]["resolved_interval"], 30.0);
    assert_eq!(json["crs"], "EPSG:8857");

    let labels = r##"{"sides":["top","bottom"],"format":"decimal_degrees","precision":1,"inside":true,"offset_pt":3,"font":{"family":"Helvetica","size_pt":9},"color":"#303030"}"##;
    let set = carto(&[
        "art",
        "grid",
        p,
        &frame,
        "--graticule",
        "30",
        "--labels",
        labels,
    ]);
    assert!(
        set.iter()
            .any(|line| line.contains(" placed, ") && line.contains(" suppressed"))
    );
    let reopened: serde_json::Value =
        serde_json::from_str(&carto(&["art", "grid", p, &frame, "--json"])[0]).unwrap();
    assert_eq!(reopened["grids"][0]["labels"]["precision"], 1);
    assert!(reopened["grids"][0]["placed_labels"].is_u64());
    assert_eq!(reopened["grids"][1], json["grids"][1]);
    let clear = carto(&["art", "grid", p, &frame, "--graticule", "30", "--no-labels"]);
    assert!(clear.iter().all(|line| !line.contains("edge labels")));

    assert_eq!(
        carto(&["art", "grid", p, &frame, "--clear"]),
        ["grids set", "no grids"]
    );
    let plain = dir.path().join("plain.png");
    carto(&["page", "export", p, "--page", "1", "-o", path(&plain)]);
    assert_eq!(count(&plain, [0xff, 0x00, 0xaa]), 0);
    // --stroke needs a grid to style.
    assert!(
        !run(&["art", "grid", p, &frame, "--stroke", "#000000"])
            .status
            .success()
    );
}
