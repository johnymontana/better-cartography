//! #1569. Exercise package inspection before open, including lossless
//! upgrades from an unstamped package and refusal before any CLI write.
use serde_json::Value;
use std::{fs, process::Command};

#[test]
fn package_check_reports_integrity_and_preserves_unknown_fields_on_edit() {
    let dir = tempfile::tempdir().unwrap();
    let package = dir.path().join("Place.bcarto");
    let file = dir.path().join("place.geojson");
    fs::write(&file, r#"{"type":"FeatureCollection","features":[{"type":"Feature","properties":{"name":"Place"},"geometry":{"type":"Point","coordinates":[-110,44]}}]}"#).unwrap();
    let path = package.to_str().unwrap();
    let run = |args: &[&str]| {
        Command::new(env!("CARGO_BIN_EXE_carto"))
            .env("CARTO_JOB_JOURNAL_DIR", "")
            .args(args)
            .output()
            .unwrap()
    };
    let ok = |args: &[&str]| {
        let output = run(args);
        assert!(
            output.status.success(),
            "{args:?}: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        output.stdout
    };
    let check =
        || -> Value { serde_json::from_slice(&ok(&["package", "check", path, "--json"])).unwrap() };
    ok(&["new", path]);
    ok(&["add", path, file.to_str().unwrap()]);
    assert_eq!(check()["stamp"], "consistent");

    let project = package.join("project.json");
    let manifest = package.join("manifest.json");
    let database = package.join("data.duckdb");
    carto_testkit::unstamp_fixture(&package);
    let raw = r#"{"counter":123456789012345678901234567890,"child":[1.2300,null]}"#;
    let legacy =
        fs::read_to_string(&project)
            .unwrap()
            .replacen('{', &format!(r#"{{"x_future":{raw},"#), 1);
    fs::write(&project, &legacy).unwrap();
    assert_eq!(check()["stamp"], "absent");
    assert_eq!(check()["unknown_keys"], serde_json::json!(["x_future"]));
    let model: Value = serde_json::from_str(&legacy).unwrap();
    let layer = model["layers"][0]["id"].as_str().unwrap();
    ok(&["layer", path, layer, "--opacity", "0.5"]);
    let edited = fs::read_to_string(&project).unwrap();
    assert!(edited.contains(raw));
    assert_eq!(check()["unknown_keys"], serde_json::json!(["x_future"]));
    assert_eq!(
        serde_json::from_str::<Value>(&edited).unwrap()["layers"][0]["opacity"],
        0.5
    );
    assert_eq!(check()["stamp"], "consistent");

    fs::OpenOptions::new()
        .write(true)
        .open(&database)
        .unwrap()
        .set_len(4096)
        .unwrap();
    let before = fs::read(&manifest).unwrap();
    assert_eq!(check()["stamp"], "torn");
    let rejected = run(&["layer", path, layer, "--opacity", "0.75"]);
    assert!(!rejected.status.success());
    assert!(String::from_utf8_lossy(&rejected.stderr).contains("PackageTorn"));
    assert_eq!(fs::read(&manifest).unwrap(), before);
    assert_eq!(fs::read_to_string(&project).unwrap(), edited);
    assert_eq!(fs::metadata(&database).unwrap().len(), 4096);

    let mut future: Value = serde_json::from_slice(&before).unwrap();
    future["schema_version"] = 99.into();
    fs::write(&manifest, future.to_string()).unwrap();
    let newer = check();
    assert_eq!(newer["status"], "needs_newer");
    assert_eq!(newer["stamp"], "torn");
    assert_eq!(newer["unknown_keys"], serde_json::json!(["x_future"]));
    assert_eq!(newer["schema_version"], 99);
    assert_eq!(newer["reader_version"], carto_core::SCHEMA_VERSION);
}
