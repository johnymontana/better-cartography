//! #1548. Exercise actual package saves, change events and read-only checks across invocations.
use serde_json::{Value, json};
use std::{fs, process::Command};

#[test]
fn publish_profile_persists_and_check_and_refusals_leave_it_untouched() {
    let dir = tempfile::tempdir().unwrap();
    let package = dir.path().join("map.bcarto");
    let doc = package.to_str().unwrap();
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
        String::from_utf8(output.stdout).unwrap()
    };
    let list = || serde_json::from_str::<Value>(&ok(&["publish", "profiles", doc])).unwrap();
    ok(&["new", doc]);
    assert_eq!(list(), json!([]));
    let input = json!({"name":"Field","destination":{"reader_map":{}}}).to_string();
    let output = ok(&[
        "--events", "publish", "profiles", "set", doc, "--json", &input,
    ]);
    let mut lines = output
        .lines()
        .map(|line| serde_json::from_str::<Value>(line).unwrap());
    assert_eq!(lines.next().unwrap()["origin"], "cli");
    let stored = lines.next().unwrap();
    assert!(lines.next().is_none());
    let id = stored["id"].as_str().unwrap();
    let files =
        || ["project.json", "manifest.json"].map(|file| fs::read(package.join(file)).unwrap());
    let before = files();
    assert_eq!(list(), json!([stored]));
    let check = ok(&["publish", "check", doc, "--profile", "Field", "--json"]);
    let report: Value = serde_json::from_str(&check).unwrap();
    assert_eq!(report["profile_id"], id);
    let estimates = report["estimates"].as_array().unwrap();
    assert_eq!(estimates.len(), 8);
    assert!(
        estimates
            .iter()
            .all(|row| row["bytes"].as_u64().unwrap() > 0)
    );
    assert!(
        !run(&["publish", "profiles", "set", doc, "--json", "{"])
            .status
            .success()
    );
    assert!(
        !run(&["publish", "profiles", "remove", doc, "--profile", "missing"])
            .status
            .success()
    );
    assert_eq!(before, files());
    ok(&["publish", "profiles", "remove", doc, "--profile", id]);
    assert_eq!(list(), json!([]));
}
