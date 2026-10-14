//! `carto --events` and `carto describe` through the real binary (#496).
use std::path::Path;
use std::process::Command;

fn carto(args: &[&str]) -> Vec<String> {
    let output = Command::new(env!("CARGO_BIN_EXE_carto"))
        .env("CARTO_JOB_JOURNAL_DIR", "")
        .args(args)
        .output()
        .unwrap();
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

fn json(line: &str) -> serde_json::Value {
    serde_json::from_str(line).unwrap_or_else(|e| panic!("{line}: {e}"))
}

fn path(p: &Path) -> &str {
    p.to_str().unwrap()
}

#[test]
fn events_print_each_commit_before_the_saved_line_and_describe_reports_revisions() {
    let dir = tempfile::tempdir().unwrap();
    let package = dir.path().join("Events.bcarto");
    let square = dir.path().join("square.geojson");
    std::fs::write(
        &square,
        r#"{"type":"FeatureCollection","features":[{"type":"Feature","properties":{"name":"a"},
        "geometry":{"type":"Polygon","coordinates":[[[0,0],[1,0],[1,1],[0,1],[0,0]]]}}]}"#,
    )
    .unwrap();

    // `new` with a CRS commits once: the event, then the saved line.
    let lines = carto(&[
        "--events",
        "new",
        path(&package),
        "--name",
        "Events",
        "--crs",
        "EPSG:4326",
    ]);
    assert_eq!(lines.len(), 2, "{lines:?}");
    let event = json(&lines[0]);
    assert_eq!(event["revision"], 1);
    assert_eq!(event["origin"], "cli");
    assert_eq!(event["kind"], "apply");
    assert_eq!(event["label"], "Change projection");
    assert!(lines[1].starts_with("created "), "{lines:?}");

    // The flag after the subcommand works too; an import is one commit.
    let lines = carto(&[
        "add",
        path(&package),
        path(&square),
        "--name",
        "Square",
        "--events",
    ]);
    assert_eq!(lines.len(), 2, "{lines:?}");
    let event = json(&lines[0]);
    assert_eq!(event["revision"], 2);
    assert_eq!(event["origin"], "cli");
    let id = lines[1].rsplit("id=").next().unwrap().to_owned();
    assert!(lines[1].starts_with("added layer “Square”"), "{lines:?}");
    let layers = event["layers"].as_array().unwrap();
    assert!(layers.iter().any(|l| l["id"] == id && l["revision"] == 2));

    // Without the flag nothing but the command's own line; a no-op
    // commits nothing either way.
    assert_eq!(
        carto(&["crs", path(&package), "EPSG:8857"]),
        ["changed the map CRS to EPSG:8857"]
    );
    assert_eq!(
        carto(&["--events", "crs", path(&package), "EPSG:8857"]),
        ["the map CRS is already EPSG:8857"]
    );

    // Layer revisions are not saved: a reopened document's layers report
    // the revision it was opened at.
    let card = carto(&["describe", path(&package)]);
    let document_id = card[0].strip_prefix("document_id ").unwrap().to_owned();
    assert_eq!(
        card[1..],
        [
            "parent_document_id -".to_string(),
            "revision 3".into(),
            "schema_version 5".into(),
            "name Events".into(),
            "crs EPSG:8857".into(),
            format!("layer {id} revision 3 Square"),
        ]
    );
    let info = carto(&["describe", path(&package), "--json"]);
    assert_eq!(info.len(), 1);
    let info = json(&info[0]);
    assert_eq!(info["document_id"], document_id);
    assert_eq!(info["parent_document_id"], serde_json::Value::Null);
    assert_eq!(info["revision"], 3);
    assert_eq!(info["schema_version"], 5);
    assert_eq!(info["layers"][0]["id"], id);
    assert_eq!(info["layers"][0]["revision"], 3);

    // Describing a layer is unchanged: its columns, then its row count.
    let layer = carto(&["describe", path(&package), &id]);
    assert!(
        layer.iter().any(|l| l.starts_with("1 row in ")),
        "{layer:?}"
    );
}
