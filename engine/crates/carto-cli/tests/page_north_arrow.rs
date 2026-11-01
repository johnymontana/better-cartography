//! #865's acceptance through the real binary on a synthetic A2 page (D-3:
//! the arrow measures the frame, not the data): a 1:25 000 frame in
//! EPSG:32632 at 500000,5200000 (its central meridian, 9° E) gets an arrow
//! whose convergence is 0 ±0.05°, and an arrow referenced at 11° E 47° N
//! (ADR 0015's E12) reports +1.463° ±0.05°. Switching it to grid north turns
//! only the arrow; removing the frame needs a choice; the page exports.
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

fn json(p: &str, id: &str) -> serde_json::Value {
    serde_json::from_str(&carto(&["art", "get", p, id, "--json"])[0]).unwrap()
}

#[test]
fn a_north_arrow_is_added_read_and_switched_to_grid_from_the_cli() {
    let dir = tempfile::tempdir().unwrap();
    let package = dir.path().join("arrows.bcarto");
    let p = path(&package);
    carto(&["new", p, "--name", "Arrows", "--crs", "EPSG:8857"]);
    carto(&["page", "add", p, "--size", "A2", "--margins", "15mm"]);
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
        "300mm,450mm",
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

    // At the frame's centre, on the central meridian: no convergence.
    let added = carto(&[
        "art",
        "add",
        p,
        "north-arrow",
        "--page",
        "1",
        "--frame",
        &main,
        "--at",
        "340mm,30mm",
        "--name",
        "North",
    ]);
    assert!(
        added[0].contains(" north_arrow “North” at 340,30 mm frame ")
            && added[0].contains(" true north at centre arrow size 15 mm font “Helvetica” 10 pt"),
        "{added:?}"
    );
    assert!(
        added[1].starts_with("north arrow true north at 0°, convergence 0° at 9° E 46.95"),
        "{added:?}"
    );
    let centre = id_of(&added[0]);
    let gamma = json(p, &centre)["convergence_deg"].as_f64().unwrap();
    assert!(gamma.abs() < 0.05, "{gamma}");

    // At 11° E 47° N: ADR 0015's E12.
    let added = carto(&[
        "art",
        "add",
        p,
        "north-arrow",
        "--page",
        "1",
        "--frame",
        &main,
        "--at",
        "340mm,70mm",
        "--reference",
        "11,47@EPSG:4326",
        "--style",
        "split",
        "--size",
        "20mm",
        "--name",
        "E12",
    ]);
    assert_eq!(
        added[1],
        "north arrow true north at −1.463°, convergence +1.463° at 11° E 47° N \
         (652049.037, 5207105.327 in EPSG:32632), grid north 0°, true north −1.463°"
    );
    let arrow = id_of(&added[0]);
    let got = carto(&["art", "get", p, &arrow]);
    assert_eq!(got[1], added[1]);
    let before = json(p, &arrow);
    let gamma = before["convergence_deg"].as_f64().unwrap();
    assert!((gamma - 1.463).abs() < 0.05, "{gamma}");

    // True → grid: one step, only the arrow's mode and its drawn angle.
    let set = carto(&["art", "set", p, &arrow, "--mode", "grid"]);
    assert!(set[0].starts_with("north arrow changed "), "{set:?}");
    assert!(
        set[0].contains(" grid north at 11,47 EPSG:4326 "),
        "{set:?}"
    );
    let after = json(p, &arrow);
    assert_eq!(after["drawn_deg"], 0.0);
    let mut expected = before.clone();
    expected["node"]["kind"]["mode"] = "grid".into();
    expected["mode"] = "grid".into();
    expected["drawn_deg"] = 0.0.into();
    assert_eq!(after, expected);
    assert_eq!(
        json(p, &centre)["drawn_deg"],
        0.0,
        "the other arrow is as it was"
    );

    // Its frame and label through art set.
    let set = carto(&[
        "art",
        "set",
        p,
        &arrow,
        "--frame",
        &locator,
        "--font-size",
        "8pt",
        "--arrow-size",
        "25mm",
    ]);
    assert!(
        set[0].contains(&format!("frame {locator} grid north"))
            && set[0].contains("size 25 mm font “Helvetica” 8 pt"),
        "{set:?}"
    );
    // A north-arrow option on another kind is refused.
    assert!(
        !run(&["art", "set", p, &main, "--mode", "grid"])
            .status
            .success()
    );

    // The page exports with the arrows drawn: the screenshot stand-in.
    let png = dir.path().join("arrows.png");
    let wrote = carto(&["page", "export", p, "--page", "1", "--out", path(&png)]);
    assert!(wrote[0].starts_with("wrote "), "{wrote:?}");
    assert!(png.exists());

    // Removing the frame needs a choice; with one it is one step.
    let refused = run(&["art", "remove", p, &main]);
    assert!(!refused.status.success());
    let message = String::from_utf8_lossy(&refused.stderr);
    assert!(
        message.contains("retarget") && message.contains("north arrow “North”"),
        "{message}"
    );
    carto(&["art", "remove", p, &main, "--retarget", &locator]);
    assert_eq!(json(p, &centre)["frame_id"], locator.as_str());
}
