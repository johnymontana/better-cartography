//! `carto --events export`, `carto job list|cancel` through the real binary
//! (#497).
use std::process::Command;

fn carto(args: &[&str]) -> std::process::Output {
    Command::new(env!("CARGO_BIN_EXE_carto"))
        .args(args)
        .output()
        .unwrap()
}

fn stdout(output: &std::process::Output) -> Vec<String> {
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8(output.stdout.clone())
        .unwrap()
        .lines()
        .map(str::to_owned)
        .collect()
}

#[test]
fn events_export_prints_job_lines_and_job_list_is_per_process() {
    let dir = tempfile::tempdir().unwrap();
    let package = dir.path().join("Jobs.bcarto");
    let square = dir.path().join("square.geojson");
    std::fs::write(
        &square,
        r#"{"type":"FeatureCollection","features":[{"type":"Feature","properties":{},
        "geometry":{"type":"Polygon","coordinates":[[[0,0],[1,0],[1,1],[0,1],[0,0]]]}}]}"#,
    )
    .unwrap();
    let p = package.to_str().unwrap();
    stdout(&carto(&["new", p, "--name", "Jobs"]));
    stdout(&carto(&["add", p, square.to_str().unwrap()]));

    let out = dir.path().join("map.png");
    let lines = stdout(&carto(&[
        "--events",
        "export",
        p,
        "-o",
        out.to_str().unwrap(),
        "--width",
        "64",
        "--height",
        "64",
        "--idempotency-key",
        "op:cli:1",
    ]));
    let events: Vec<serde_json::Value> = lines
        .iter()
        .filter(|l| l.starts_with('{'))
        .map(|l| serde_json::from_str(l).unwrap())
        .collect();
    assert!(events.len() >= 3, "{lines:?}");
    assert_eq!(events[0]["state"], "queued");
    assert_eq!(events[0]["idempotency_key"], "op:cli:1");
    assert_eq!(events[0]["label"], "Export map.png");
    let last = events.last().unwrap();
    assert_eq!(last["state"], "completed");
    assert_eq!(last["outputs"][0]["published"], true);
    assert!(lines.last().unwrap().starts_with("wrote "), "{lines:?}");
    assert!(out.exists());

    // Without --events, only the command's own lines.
    let quiet = stdout(&carto(&["export", p, "-o", out.to_str().unwrap()]));
    assert!(quiet.iter().all(|l| !l.starts_with('{')), "{quiet:?}");

    // Another process has no jobs: the registry is per session.
    assert_eq!(stdout(&carto(&["job", "list", p])), ["no jobs"]);
    assert_eq!(stdout(&carto(&["job", "list", p, "--json"])), ["[]"]);
    let id = last["id"].as_str().unwrap();
    let missing = carto(&["job", "cancel", p, id]);
    assert!(!missing.status.success());
    assert!(
        String::from_utf8_lossy(&missing.stderr).contains("job not found"),
        "{}",
        String::from_utf8_lossy(&missing.stderr)
    );
}
