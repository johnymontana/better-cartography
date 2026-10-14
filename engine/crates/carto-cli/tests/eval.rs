//! `carto eval validate|fixture` through the real binary (#498).
use std::path::PathBuf;
use std::process::{Command, Output};

fn repo() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../..")
}

fn carto(args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_carto"))
        .env("CARTO_JOB_JOURNAL_DIR", "")
        .args(args)
        .current_dir(repo().join("engine"))
        .output()
        .unwrap()
}

fn text(output: &Output) -> String {
    format!(
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    )
}

/// The committed recipes regenerate to their recorded hashes.
#[test]
fn eval_fixture_check_matches_the_recorded_hashes() {
    let out = carto(&["eval", "fixture", "--check"]);
    assert!(out.status.success(), "{}", text(&out));
    assert!(
        text(&out).contains("ok empty project_sha256 "),
        "{}",
        text(&out)
    );
    // Into a directory of the caller's choosing, with the same hash.
    let dir = tempfile::tempdir().unwrap();
    let out = carto(&[
        "eval",
        "fixture",
        "empty",
        "--out",
        dir.path().to_str().unwrap(),
    ]);
    assert!(out.status.success(), "{}", text(&out));
    assert!(dir.path().join("empty.bcarto/project.json").is_file());
    let recipe = std::fs::read_to_string(repo().join("evals/fixtures/empty.fixture.yaml")).unwrap();
    let printed = text(&out);
    let hash = printed
        .split("project_sha256 ")
        .nth(1)
        .and_then(|rest| rest.split_whitespace().next())
        .unwrap();
    assert!(recipe.contains(hash), "{printed}");
    // An unknown recipe id is an error.
    let out = carto(&["eval", "fixture", "no-such-recipe"]);
    assert!(!out.status.success());
}

/// Every committed task and recipe validates (`001` reads the fetched
/// Natural Earth file, so this skips without it, as fixture tests do).
#[test]
fn eval_validate_accepts_the_committed_tasks() {
    if !repo()
        .join("testdata/natural-earth/ne_110m_admin_0_countries.geojson")
        .is_file()
    {
        eprintln!("skipped: testdata/natural-earth is not fetched (testdata/fetch.sh)");
        return;
    }
    let out = carto(&["eval", "validate"]);
    assert!(out.status.success(), "{}", text(&out));
    let printed = text(&out);
    assert!(
        printed.contains("ok evals/tasks/001-import-and-style.yaml"),
        "{printed}"
    );
    assert!(
        printed.contains("ok evals/fixtures/empty.fixture.yaml"),
        "{printed}"
    );
}

/// A task in a temporary directory, checked against the repository root.
fn validate_task(yaml: &str, json: bool) -> Output {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("900-check.yaml");
    std::fs::write(&path, yaml).unwrap();
    let root = repo();
    let mut args = vec![
        "eval",
        "validate",
        path.to_str().unwrap(),
        "--root",
        root.to_str().unwrap(),
    ];
    if json {
        args.push("--json");
    }
    carto(&args)
}

const TASK: &str = r#"schema_version: 1
id: 900-check
title: Check
domain: layer
fixture: empty
turns:
  - turn: prompt
    text: List the layers.
expected:
  outcome: completed
  assertions:
    - assert: engine
      operation_id: OPERATION
      pointer: ""
      expect:
        count:
          count: 1
budgets:
  wall_seconds: 60
  tool_calls: 5
provenance:
  established_by: conformance
  reference: layer_tree_list_matches_session
"#;

#[test]
fn eval_validate_reports_actionable_problems() {
    let ok = validate_task(&TASK.replace("OPERATION", "layer.tree.list"), false);
    assert!(ok.status.success(), "{}", text(&ok));

    // An unknown id: exit 1, and the line says where to look.
    let out = validate_task(&TASK.replace("OPERATION", "layer.tree.lst"), false);
    assert_eq!(out.status.code(), Some(1), "{}", text(&out));
    let printed = text(&out);
    assert!(
        printed.contains("900-check.yaml:/expected/assertions/0/operation_id unknown_operation"),
        "{printed}"
    );
    assert!(printed.contains("carto capability list"), "{printed}");

    // A pending id names the issue that owes its adapter.
    let out = validate_task(&TASK.replace("OPERATION", "style.simple.get"), true);
    assert_eq!(out.status.code(), Some(1), "{}", text(&out));
    let stdout = String::from_utf8(out.stdout.clone()).unwrap();
    let report: serde_json::Value = serde_json::from_str(&stdout).unwrap();
    let problem = &report[0]["problems"][0];
    assert_eq!(problem["code"], "operation_unavailable");
    assert!(
        problem["message"].as_str().unwrap().contains("#327"),
        "{problem}"
    );

    // A wrong schema version, and a missing fixture recipe.
    let out = validate_task(
        &TASK
            .replace("OPERATION", "layer.tree.list")
            .replace("schema_version: 1", "schema_version: 2"),
        false,
    );
    assert_eq!(out.status.code(), Some(1));
    assert!(
        text(&out).contains("/schema_version schema_version"),
        "{}",
        text(&out)
    );
    let out = validate_task(
        &TASK
            .replace("OPERATION", "layer.tree.list")
            .replace("fixture: empty", "fixture: fixtures/empty.bcarto"),
        false,
    );
    assert_eq!(out.status.code(), Some(1));
    assert!(
        text(&out).contains("/fixture fixture_missing"),
        "{}",
        text(&out)
    );

    // Arbitrary assertion code is no assertion.
    let out = validate_task(
        &TASK.replace(
            "    - assert: engine\n      operation_id: OPERATION",
            "    - assert: code\n      operation_id: layers.count == 1",
        ),
        false,
    );
    assert_eq!(out.status.code(), Some(1));
    assert!(text(&out).contains(" schema "), "{}", text(&out));
}
