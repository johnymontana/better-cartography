//! `carto capability list|describe|invoke` through the real binary (#43).
use std::io::Write;
use std::process::{Command, Output, Stdio};

fn carto(args: &[&str], stdin: Option<&str>) -> Output {
    let mut child = Command::new(env!("CARGO_BIN_EXE_carto"))
        .args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let mut input = child.stdin.take().unwrap();
    if let Some(text) = stdin {
        input.write_all(text.as_bytes()).unwrap();
    }
    drop(input);
    child.wait_with_output().unwrap()
}

fn lines(output: &Output) -> Vec<serde_json::Value> {
    String::from_utf8(output.stdout.clone())
        .unwrap()
        .lines()
        .map(|l| serde_json::from_str(l).unwrap_or_else(|e| panic!("{l}: {e}")))
        .collect()
}

fn ok(output: &Output) -> &Output {
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    output
}

#[test]
fn capability_list_describe_and_invoke_round_trip() {
    let dir = tempfile::tempdir().unwrap();
    let package = dir.path().join("Registry.bcarto");
    let package = package.to_str().unwrap();
    ok(&carto(&["new", package, "--name", "Registry"], None));

    // list: text lines, and the manifest JSON filtered by state.
    let text = ok(&carto(
        &["capability", "list", "--domain", "document"],
        None,
    ))
    .stdout
    .clone();
    let text = String::from_utf8(text).unwrap();
    assert!(
        text.lines()
            .any(|l| l.starts_with("document.info.describe\timplemented\t")),
        "{text}"
    );
    assert!(text.lines().all(|l| l.starts_with("document.")), "{text}");
    let listed = carto(
        &["capability", "list", "--json", "--state", "implemented"],
        None,
    );
    let doc: serde_json::Value = serde_json::from_slice(&ok(&listed).stdout).unwrap();
    let ids: Vec<&str> = doc["operations"]
        .as_array()
        .unwrap()
        .iter()
        .map(|op| op["id"].as_str().unwrap())
        .collect();
    assert!(ids.contains(&"layer.tree.list"), "{ids:?}");
    assert!(ids.contains(&"capability.registry.run"), "{ids:?}");

    // describe: the row and its schema.
    let described = carto(
        &["capability", "describe", "layer.opacity.set", "--json"],
        None,
    );
    let described: serde_json::Value = serde_json::from_slice(&ok(&described).stdout).unwrap();
    assert_eq!(described["capability"]["id"], "layer.opacity.set");
    assert_eq!(
        described["argument_schema"]["properties"]["opacity"]["maximum"],
        1
    );
    let text = ok(&carto(
        &["capability", "describe", "layer.opacity.set"],
        None,
    ))
    .stdout
    .clone();
    assert!(
        String::from_utf8(text)
            .unwrap()
            .contains("argument opacity number unit fraction required")
    );
    assert!(
        !carto(&["capability", "describe", "no.such.get"], None)
            .status
            .success()
    );

    // invoke: one outcome line.
    let info = ok(&carto(
        &[
            "--events",
            "capability",
            "invoke",
            package,
            "document.info.describe",
        ],
        None,
    ))
    .clone();
    let out = lines(&info);
    assert_eq!(out.len(), 1, "an inspection prints no events: {out:?}");
    assert_eq!(out[0]["outcome"], "success");
    assert_eq!(out[0]["revision"], 0);
    assert_eq!(out[0]["result"]["name"], "Registry");

    // Arguments from stdin.
    let revision = ok(&carto(
        &[
            "capability",
            "invoke",
            package,
            "document.revision.check",
            "--args",
            "-",
        ],
        Some(r#"{"expected_revision": 0}"#),
    ))
    .clone();
    assert_eq!(lines(&revision)[0]["result"], serde_json::Value::Null);

    // A stale expected revision: exit 1 and the outcome.
    let stale = carto(
        &[
            "capability",
            "invoke",
            package,
            "document.info.describe",
            "--expected-revision",
            "7",
        ],
        None,
    );
    assert_eq!(stale.status.code(), Some(1));
    assert_eq!(
        lines(&stale)[0],
        serde_json::json!({"outcome": "stale_revision", "expected": 7, "actual": 0})
    );

    // Arguments that are not JSON, or not the row's: validation errors.
    let invalid = carto(
        &[
            "capability",
            "invoke",
            package,
            "document.revision.get",
            "--args",
            "{",
        ],
        None,
    );
    assert_eq!(invalid.status.code(), Some(1));
    assert_eq!(lines(&invalid)[0]["errors"][0]["code"], "invalid_json");
    let unknown = carto(
        &[
            "capability",
            "invoke",
            package,
            "document.revision.get",
            "--args",
            r#"{"layer": "x"}"#,
        ],
        None,
    );
    assert_eq!(unknown.status.code(), Some(1));
    assert_eq!(lines(&unknown)[0]["errors"][0]["path"], "/layer");

    // A pending row is reported, never run.
    let pending = carto(
        &[
            "capability",
            "invoke",
            package,
            "layer.opacity.set",
            "--args",
            r#"{"layer_id": "0b6f1c3e-6f4e-4c55-9d43-2a1c7b1f8e10", "opacity": 0.5}"#,
        ],
        None,
    );
    assert_eq!(pending.status.code(), Some(1));
    assert_eq!(lines(&pending)[0]["state"], "pending-adapter");
}
