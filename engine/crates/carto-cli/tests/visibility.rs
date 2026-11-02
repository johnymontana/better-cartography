//! Separate CLI invocations reopen the persisted declaration and its revision.
use serde_json::{Value, json};
use std::process::Command;

#[test]
fn cli_visibility_preserves_newer_settings_on_stale_apply() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("atlas.bcarto");
    let package = path.to_str().unwrap();
    let run = |args: &[&str]| {
        Command::new(env!("CARGO_BIN_EXE_carto"))
            .args(args)
            .output()
            .unwrap()
    };
    assert!(run(&["new", package]).status.success());
    let inspect = || {
        let output = run(&["visibility", "show", package]);
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        serde_json::from_slice::<Value>(&output.stdout).unwrap()
    };
    let initial = inspect();
    assert_eq!(initial["saved"], false);
    let rev = initial["document_revision"].as_u64().unwrap().to_string();
    let assumptions = json!({"observer_height_m": 5, "target_height_m": 0,
        "max_distance_m": 20_000, "curvature_coefficient": 0.8})
    .to_string();
    let apply = || {
        run(&[
            "visibility",
            "set",
            package,
            "--expected-revision",
            &rev,
            "--assumptions",
            &assumptions,
        ])
    };
    let first = apply();
    assert!(
        first.status.success(),
        "{}",
        String::from_utf8_lossy(&first.stderr)
    );
    let saved = inspect();
    assert_eq!(saved["settings"]["max_distance_m"], 20_000.0);
    assert_eq!(
        saved["settings"]["analysis_id"],
        initial["settings"]["analysis_id"]
    );
    assert!(!apply().status.success());
    assert_eq!(inspect(), saved);
}
