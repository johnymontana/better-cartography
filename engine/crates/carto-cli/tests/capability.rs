//! `carto capability list|describe|invoke` through the real binary (#43).
use std::io::Write;
use std::process::{Command, Output, Stdio};

fn carto(args: &[&str], stdin: Option<&str>) -> Output {
    let mut child = Command::new(env!("CARGO_BIN_EXE_carto"))
        .env("CARTO_JOB_JOURNAL_DIR", "")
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
            "agent.history.export",
            "--args",
            r#"{"path": "/tmp/missing.bcarto"}"#,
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

/// The real binary accepts --idempotency-key, including through registry.run.
/// Inspection outcomes ignore the key; capability::request_tests independently
/// checks its exact value on the request the CLI constructs.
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

/// A protection change needs the user's approval (#322): `invoke` prints
/// `needs_approval` (exit 1) and saves nothing; `check` previews the same
/// id; `--approval <id>` runs exactly that call and saves the package.
#[test]
fn approval_runs_exactly_the_staged_call_and_saves() {
    let dir = tempfile::tempdir().unwrap();
    let package = dir.path().join("Policy.bcarto");
    let package = package.to_str().unwrap();
    let square = dir.path().join("square.geojson");
    std::fs::write(
        &square,
        r#"{"type":"FeatureCollection","features":[{"type":"Feature","properties":{},
        "geometry":{"type":"Polygon","coordinates":[[[0,0],[1,0],[1,1],[0,1],[0,0]]]}}]}"#,
    )
    .unwrap();
    ok(&carto(&["new", package, "--name", "Policy"], None));
    ok(&carto(&["add", package, square.to_str().unwrap()], None));
    let tree = ok(&carto(
        &["capability", "invoke", package, "layer.tree.list"],
        None,
    ))
    .clone();
    let layer = lines(&tree)[0]["result"][0]["id"]
        .as_str()
        .unwrap()
        .to_string();
    let locked = |output: &Output| lines(output)[0]["result"][0]["locked"].clone();
    let args = format!(r#"{{"layer_id":"{layer}","locked":true}}"#);

    let check = ok(&carto(
        &[
            "capability",
            "check",
            package,
            "layer.lock.set",
            "--args",
            &args,
        ],
        None,
    ))
    .clone();
    let decision = &lines(&check)[0];
    assert_eq!(decision["decision"], "needs_approval", "{decision}");
    assert_eq!(decision["reason_code"], "policy.protection_change");
    let id = decision["approval_id"].as_str().unwrap().to_string();
    assert_eq!(id.len(), 64);

    let staged = carto(
        &[
            "capability",
            "invoke",
            package,
            "layer.lock.set",
            "--args",
            &args,
        ],
        None,
    );
    assert_eq!(staged.status.code(), Some(1));
    let outcome = &lines(&staged)[0];
    assert_eq!(outcome["outcome"], "needs_approval", "{outcome}");
    assert_eq!(outcome["approval_id"], id.as_str());
    let tree = ok(&carto(
        &["capability", "invoke", package, "layer.tree.list"],
        None,
    ))
    .clone();
    assert_eq!(locked(&tree), false, "nothing was saved");

    // An id for another call approves nothing.
    let other = format!(r#"{{"layer_id":"{layer}","locked":false}}"#);
    let refused = carto(
        &[
            "capability",
            "invoke",
            package,
            "layer.lock.set",
            "--args",
            &other,
            "--approval",
            &id,
        ],
        None,
    );
    assert_eq!(refused.status.code(), Some(1));
    assert_eq!(lines(&refused)[0]["outcome"], "needs_approval");
    assert_ne!(lines(&refused)[0]["approval_id"], id.as_str());

    let approved = ok(&carto(
        &[
            "capability",
            "invoke",
            package,
            "layer.lock.set",
            "--args",
            &args,
            "--approval",
            &id,
        ],
        None,
    ))
    .clone();
    assert_eq!(
        lines(&approved)[0]["outcome"],
        "success",
        "{:?}",
        lines(&approved)
    );
    let tree = ok(&carto(
        &["capability", "invoke", package, "layer.tree.list"],
        None,
    ))
    .clone();
    assert_eq!(locked(&tree), true, "the package was saved");

    // A read is allowed as asked.
    let check = ok(&carto(
        &["capability", "check", package, "layer.tree.list"],
        None,
    ))
    .clone();
    assert_eq!(lines(&check)[0], serde_json::json!({"decision": "allow"}));
    // An unknown operation is its outcome line, exit 1.
    let unknown = carto(&["capability", "check", package, "nope.nope.get"], None);
    assert_eq!(unknown.status.code(), Some(1));
    assert_eq!(lines(&unknown)[0]["outcome"], "validation_error");
}

/// `--host-context` pushes a selection before the operation (#323): the
/// script step #331 uses, and the "duplicate Rivers" fixture on the CLI.
#[test]
fn invoke_applies_the_host_context_file() {
    let dir = tempfile::tempdir().unwrap();
    let package = dir.path().join("Context.bcarto");
    let package = package.to_str().unwrap();
    ok(&carto(&["new", package, "--name", "Context"], None));
    let line = r#"{"type":"FeatureCollection","features":[{"type":"Feature","properties":{},
        "geometry":{"type":"LineString","coordinates":[[0,0],[1,1]]}}]}"#;
    for sub in ["a", "b"] {
        std::fs::create_dir(dir.path().join(sub)).unwrap();
        let rivers = dir.path().join(sub).join("Rivers.geojson");
        std::fs::write(&rivers, line).unwrap();
        ok(&carto(&["add", package, rivers.to_str().unwrap()], None));
    }
    let tree = lines(ok(&carto(
        &["capability", "invoke", package, "layer.tree.list"],
        None,
    )));
    let layers = tree[0]["result"].as_array().unwrap();
    let ids: Vec<String> = layers
        .iter()
        .map(|l| l["id"].as_str().unwrap().to_string())
        .collect();
    assert_eq!(ids.len(), 2);
    assert!(layers.iter().all(|l| l["name"] == "Rivers"), "{layers:?}");
    let info = lines(ok(&carto(
        &["capability", "invoke", package, "document.info.describe"],
        None,
    )));
    let document = info[0]["result"]["document_id"]
        .as_str()
        .unwrap()
        .to_string();
    let revision = info[0]["result"]["revision"].as_u64().unwrap();
    let query = r#"{"phrase":"these rivers","kind":"layer","name":"Rivers"}"#;

    // Both are Rivers: one question naming both.
    let asked = carto(
        &[
            "capability",
            "invoke",
            package,
            "agent.reference.query",
            "--args",
            query,
        ],
        None,
    );
    assert!(!asked.status.success());
    let asked = lines(&asked);
    assert_eq!(asked[0]["outcome"], "needs_input");
    assert_eq!(asked[0]["field"], "layer_id");
    for id in &ids {
        assert!(asked[0]["question"].as_str().unwrap().contains(id.as_str()));
    }

    let context = serde_json::json!({
        "document_id": document,
        "revision": revision,
        "selected_layer_ids": [ids[1]],
        "selected_feature_ids": [],
        "selected_label_ids": [],
        "view_extent": {"min_x": 0.0, "min_y": 0.0, "max_x": 1.0, "max_y": 1.0},
        "canvas_size": [800, 600],
    });
    let file = dir.path().join("hc.json");
    std::fs::write(&file, context.to_string()).unwrap();
    let file = file.to_str().unwrap();
    let selection = lines(ok(&carto(
        &[
            "capability",
            "invoke",
            package,
            "host.selection.get",
            "--host-context",
            file,
        ],
        None,
    )));
    assert_eq!(
        selection[0]["result"]["selected_layer_ids"],
        serde_json::json!([ids[1]])
    );
    for args in [query, r#"{"phrase":"this layer","kind":"layer"}"#] {
        let resolved = lines(ok(&carto(
            &[
                "capability",
                "invoke",
                package,
                "agent.reference.query",
                "--args",
                args,
                "--host-context",
                file,
            ],
            None,
        )));
        assert_eq!(resolved[0]["outcome"], "success");
        assert_eq!(resolved[0]["result"]["layer_id"], ids[1].as_str());
    }
    // The card fits its default budget.
    let card = lines(ok(&carto(
        &[
            "capability",
            "invoke",
            package,
            "agent.context.get",
            "--host-context",
            file,
        ],
        None,
    )));
    assert!(
        card[0]["result"]["chars"].as_u64().unwrap() <= carto_session::DEFAULT_CARD_CHARS as u64
    );

    // Another document's context is the one failed line.
    let mut other = context.clone();
    other["document_id"] = serde_json::json!("00000000-0000-4000-8000-000000000000");
    let other_file = dir.path().join("other.json");
    std::fs::write(&other_file, other.to_string()).unwrap();
    let refused = carto(
        &[
            "capability",
            "invoke",
            package,
            "host.selection.get",
            "--host-context",
            other_file.to_str().unwrap(),
        ],
        None,
    );
    assert!(!refused.status.success());
    let refused = lines(&refused);
    assert_eq!(refused.len(), 1);
    assert_eq!(refused[0]["outcome"], "failed");
    assert!(
        refused[0]["message"]
            .as_str()
            .unwrap()
            .contains("host context is for document")
    );
}

#[test]
fn shared_layer_and_projection_invocations_persist_like_session() {
    let dir = tempfile::tempdir().unwrap();
    let package = dir.path().join("Adapters.bcarto");
    let mut session = carto_session::Session::new("Same names");
    let geojson = r#"{"type":"FeatureCollection","features":[{"type":"Feature","properties":{},"geometry":{"type":"Point","coordinates":[1,2]}}]}"#;
    let mut ids = Vec::new();
    for file in ["a.geojson", "b.geojson"] {
        let path = dir.path().join(file);
        std::fs::write(&path, geojson).unwrap();
        ids.push(session.import_vector(&path, Some("Same")).unwrap().id);
    }
    session.save_package(&package).unwrap();
    let mut direct = carto_session::Session::open_package(&package).unwrap();
    let package = package.to_str().unwrap();
    direct.rename_layer(&ids[0], "Chosen ID").unwrap();
    let args = serde_json::json!({"layer_id":ids[0],"name":"Chosen ID"}).to_string();
    let renamed = lines(ok(&carto(
        &[
            "capability",
            "invoke",
            package,
            "layer.name.set",
            "--args",
            &args,
        ],
        None,
    )));
    assert_eq!(renamed[0]["outcome"], "success");
    direct.set_crs("EPSG:4326").unwrap();
    let projected = lines(ok(&carto(
        &[
            "capability",
            "invoke",
            package,
            "projection.crs.set",
            "--args",
            r#"{"crs":"EPSG:4326"}"#,
        ],
        None,
    )));
    assert_eq!(projected[0]["outcome"], "success");
    let reopened = carto_session::Session::open_package(std::path::Path::new(package)).unwrap();
    assert_eq!(
        reopened.project_json().unwrap(),
        direct.project_json().unwrap()
    );
    assert_eq!(reopened.list_layers()[0].name, "Chosen ID");
    assert_eq!(reopened.list_layers()[1].name, "Same");
    let page = lines(ok(&carto(
        &[
            "capability",
            "invoke",
            package,
            "layer.tree.query",
            "--args",
            r#"{"offset":1,"limit":1}"#,
        ],
        None,
    )));
    assert_eq!(page[0]["result"]["layers"][0]["id"], ids[1]);
    assert_eq!(page[0]["result"]["total"], 2);
    assert!(page[0]["result"]["next_offset"].is_null());
    assert_eq!(page[0]["revision"], reopened.revision());
}

#[test]
fn measurement_record_uses_the_shared_ellipsoid_and_keeps_the_project_unchanged() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("Metric.bcarto");
    let package = path.to_str().unwrap();
    ok(&carto(&["new", package, "--name", "Metric"], None));
    let file = path.join("project.json");
    let original = std::fs::read(&file).unwrap();
    let arguments = r#"{"request":{"source":{"type":"wkt","source_crs":"EPSG:4326","wkt":"LINESTRING(179.5 0,-179.5 0)"}}}"#;
    let outcome = carto(
        &[
            "capability",
            "invoke",
            package,
            "projection.measurement.get",
            "--args",
            arguments,
        ],
        None,
    );
    let out = lines(ok(&outcome));
    let record = &out[0]["result"];
    assert_eq!(record["policy"]["method"], "ellipsoidal");
    assert_eq!(record["dimensions"]["measured_axes"], "XY");
    assert!((record["length_m"].as_f64().unwrap() - 111_319.490_793_274).abs() < 0.001);
    assert_eq!(record["recipe"]["source"]["type"], "wkt");
    assert_eq!(std::fs::read(file).unwrap(), original);
}

#[test]
fn thematic_cli_replays_an_editorial_review_across_package_opens() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("Editorial.bcarto");
    let package = path.to_str().unwrap();
    let source = dir.path().join("rates.geojson");
    let rows = [
        (Some(0), 10),
        (Some(2), 10),
        (Some(4), 10),
        (None, 10),
        (Some(3), 0),
    ];
    let features: Vec<_> = rows
        .into_iter()
        .map(|(n, d)| {
            serde_json::json!({
                "type":"Feature","properties":{"numerator":n,"denominator":d},
                "geometry":{"type":"Point","coordinates":[0,1]}
            })
        })
        .collect();
    std::fs::write(
        &source,
        serde_json::json!({"type":"FeatureCollection","features":features}).to_string(),
    )
    .unwrap();
    let mut s = carto_session::Session::new("Editorial");
    let id = s.import_vector(&source, None).unwrap().id;
    s.save_package(&path).unwrap();
    drop(s);
    let args = serde_json::json!({"layer_id":id,"spec":{
        "value_sql":"numerator","denominator_sql":"denominator","method":"manual","classes":3,
        "breaks":[0.2,0.4],"units":"rate","low":"#afeeee","high":"#234567","null_color":"#999999","invalid_color":"#cccccc"
    }});
    let before = std::fs::read(path.join("project.json")).unwrap();
    let report = &lines(ok(&carto(
        &[
            "capability",
            "invoke",
            package,
            "style.thematic.preview",
            "--args",
            "-",
        ],
        Some(&args.to_string()),
    )))[0]["result"];
    assert_eq!(report["summary"]["counts"], serde_json::json!([1, 1, 1]));
    assert_eq!(report["summary"]["nulls"], 1);
    assert_eq!(report["summary"]["zero_denominators"], 1);
    assert_eq!(std::fs::read(path.join("project.json")).unwrap(), before);
    let args = serde_json::json!({"layer_id":id,"review":report["review"]});
    ok(&carto(
        &[
            "capability",
            "invoke",
            package,
            "style.thematic.apply",
            "--args",
            "-",
        ],
        Some(&args.to_string()),
    ));
    let reopened = carto_session::Session::open_package(&path).unwrap();
    let binding = reopened.thematic_inspect(&id).unwrap().binding.unwrap();
    assert_eq!(
        serde_json::to_value(&binding.classes).unwrap(),
        report["classes"]
    );
    assert_eq!(
        serde_json::to_value(&binding.summary).unwrap(),
        report["summary"]
    );
}

#[test]
fn magnitude_cli_checks_physical_size_without_writing_the_package() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("People.bcarto");
    let source = dir.path().join("values.geojson");
    std::fs::write(&source,r#"{"type":"FeatureCollection","features":[{"type":"Feature","properties":{"n":4},"geometry":{"type":"Point","coordinates":[1,2]}}]}"#).unwrap();
    let mut s = carto_session::Session::new("People");
    let id = s.import_vector(&source, None).unwrap().id;
    let spec = serde_json::from_value(serde_json::json!({
        "value_sql":"n","method":"quantile","classes":1,"units":"people",
        "low":"#abc","high":"#456","null_color":"#999","invalid_color":"#ccc",
        "size":{"reference_value":4,"reference_pt":6,"minimum_pt":1,"maximum_pt":12,"decimals":0}
    }))
    .unwrap();
    let preview = s.thematic_preview(&id, spec).unwrap();
    s.thematic_apply(&id, preview.review).unwrap();
    s.save_package(&path).unwrap();
    drop(s);
    let before = std::fs::read(path.join("project.json")).unwrap();
    let args = serde_json::json!({"layer_id":id,"probe":{"values":[0,1,4,null]}});
    let out = carto(
        &[
            "capability",
            "invoke",
            path.to_str().unwrap(),
            "style.thematic.query_sizes",
            "--args",
            "-",
        ],
        Some(&args.to_string()),
    );
    let result = &lines(ok(&out))[0]["result"]["entries"];
    assert_eq!(result[0]["status"], "omitted");
    assert_eq!(result[1]["diameter_pt"], 6.0);
    assert_eq!(result[2]["diameter_pt"], 12.0);
    assert_eq!(result[3]["status"], "omitted");
    assert_eq!(std::fs::read(path.join("project.json")).unwrap(), before);
}
