use carto_data::placed_image::test_images::quadrants;
use serde_json::{Value, json};
use std::process::Command;
fn run(args: &[&str]) -> Value {
    let output = Command::new(env!("CARGO_BIN_EXE_carto"))
        .args(args)
        .env("CARTO_JOB_JOURNAL_DIR", "")
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{args:?}: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    serde_json::from_slice(&output.stdout).unwrap()
}

#[test]
fn portable_image_cli_uses_only_explicit_file_authority() {
    let tmp = tempfile::tempdir().unwrap();
    let map = tmp.path().join("working.bcarto");
    let copy = tmp.path().join("offline.bcarto");
    let file = tmp.path().join("hills.png");
    let mut session = carto_session::Session::new("Link test");
    let page = session
        .add_page(serde_json::from_value(json!({"size_pt":[200,150]})).unwrap())
        .unwrap()
        .id
        .to_string();
    session.save_package(&map).unwrap();
    let path = map.to_str().unwrap();
    let pixels = quadrants("PNG", 8, 4, &[]);
    std::fs::write(&file, &pixels).unwrap();
    let add = run(&[
        "asset",
        "link",
        "add",
        path,
        &page,
        file.to_str().unwrap(),
        "--portability",
        "permitted",
    ]);
    let grant = add["node"]["kind"]["link"]["bookmark"].as_str().unwrap();
    let working = std::fs::read(map.join("project.json")).unwrap();
    assert_eq!(
        run(&["asset", "link", "list", path])["links"][0]["status"],
        "unverified"
    );
    let mapping = format!("{grant}={}", file.display());
    assert_eq!(
        run(&["asset", "link", "list", path, "--source", &mapping])["links"][0]["status"],
        "available"
    );
    run(&[
        "asset",
        "portable",
        path,
        copy.to_str().unwrap(),
        "--source",
        &mapping,
    ]);
    assert_eq!(std::fs::read(map.join("project.json")).unwrap(), working);
    std::fs::remove_file(file).unwrap();
    assert_eq!(
        run(&["asset", "link", "list", path, "--source", &mapping])["links"][0]["status"],
        "missing"
    );
    assert_eq!(
        run(&["asset", "link", "list", copy.to_str().unwrap()])["links"],
        json!([])
    );
    assert_eq!(
        std::fs::read(copy.join("assets/hills.png")).unwrap(),
        pixels
    );
}
