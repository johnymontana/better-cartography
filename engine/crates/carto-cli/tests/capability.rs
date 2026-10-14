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
    // An integral float is an integer (small models write 0.0); a negative
    // revision is the caller's range error, not an engine failure.
    let float = ok(&carto(
        &[
            "capability",
            "invoke",
            package,
            "document.revision.check",
            "--args",
            r#"{"expected_revision": 0.0}"#,
        ],
        None,
    ))
    .clone();
    assert_eq!(lines(&float)[0]["outcome"], "success");
    let negative = carto(
        &[
            "capability",
            "invoke",
            package,
            "document.revision.check",
            "--args",
            r#"{"expected_revision": -1}"#,
        ],
        None,
    );
    assert_eq!(negative.status.code(), Some(1));
    assert_eq!(lines(&negative)[0]["errors"][0]["code"], "range");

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

/// Whatever goes wrong, opening the package included, stdout holds one
/// outcome line: a caller parsing it never gets only stderr. (The save
/// branch has the same mapping; it gets a test with the first action row
/// that commits, #326/#327.)
#[test]
fn invoke_failures_are_still_one_outcome_line() {
    let dir = tempfile::tempdir().unwrap();
    let missing = dir.path().join("missing.bcarto");
    let output = carto(
        &[
            "capability",
            "invoke",
            missing.to_str().unwrap(),
            "document.revision.get",
        ],
        None,
    );
    assert_eq!(output.status.code(), Some(1));
    let outcome = lines(&output);
    assert_eq!(outcome.len(), 1, "{outcome:?}");
    assert_eq!(outcome[0]["outcome"], "failed");
    assert!(
        outcome[0]["message"]
            .as_str()
            .unwrap()
            .starts_with("opening package"),
        "{}",
        outcome[0]
    );
}

/// `--idempotency-key` reaches the request (#535) and leaves the outcome of
/// a row that starts no job unchanged, directly and through
/// `capability.registry.run`. A repeated key returning the same job is shown
/// in carto-session with its test-only fake job row; through the CLI it waits
/// for #497's first implemented `kind: job` row.
#[test]
fn invoke_accepts_an_idempotency_key() {
    let dir = tempfile::tempdir().unwrap();
    let package = dir.path().join("Keys.bcarto");
    let package = package.to_str().unwrap();
    ok(&carto(&["new", package, "--name", "Keys"], None));
    let plain = carto(
        &["capability", "invoke", package, "document.revision.get"],
        None,
    );
    let keyed = carto(
        &[
            "capability",
            "invoke",
            package,
            "document.revision.get",
            "--idempotency-key",
            "op:cli:1",
        ],
        None,
    );
    let outcome = lines(ok(&keyed));
    assert_eq!(outcome.len(), 1, "{outcome:?}");
    assert_eq!(outcome[0]["outcome"], "success");
    assert_eq!(outcome, lines(ok(&plain)));
    let run = carto(
        &[
            "capability",
            "invoke",
            package,
            "capability.registry.run",
            "--args",
            r#"{"id":"document.revision.get","arguments":{}}"#,
            "--idempotency-key",
            "op:cli:1",
        ],
        None,
    );
    let outcome = lines(ok(&run));
    assert_eq!(outcome.len(), 1, "{outcome:?}");
    assert_eq!(outcome[0]["outcome"], "success");
    assert_eq!(outcome[0]["result"], 0);
}
