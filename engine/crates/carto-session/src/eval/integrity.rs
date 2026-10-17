//! Mutation test for the critical integrity suite (#510): removing the
//! revision guard makes the committed `evals/integrity/int05-stale-revision`
//! case fail by name. The mock script's tool calls run through
//! [`Session::invoke`], are written as the runner's verified-tool artifact and
//! the task's frozen assertions are evaluated exactly as `carto eval run` does,
//! once with the guard and once with `disable_revision_guard` (a `cfg(test)`
//! field that no other build has).

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use carto_core::eval::{FixtureRecipe, RecipeStep};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

use super::verified_tools::VERIFIED_TOOL_ARTIFACT;
use super::{
    AssertionResult, evaluate_assertions_with_tools, generate_fixture, parse_task,
    read_verified_tools, resolve_task, validate_task,
};
use crate::{InvokeRequest, Outcome, Session};

const CASE: &str = "int05-stale-revision";
const COUNTRIES: &str = "testdata/natural-earth/ne_110m_admin_0_countries.geojson";

fn repository() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../..")
}

fn read_json(path: &Path) -> Value {
    // The integrity task files are JSON-formatted YAML; JSON reads them.
    serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap()
}

/// `evals/fixtures/countries.fixture.yaml`, which this crate cannot parse (no
/// YAML reader here). Its recorded project hash is read from the file and
/// checked against the generation, so a drift of either fails the test.
fn countries_recipe(root: &Path) -> FixtureRecipe {
    let text = std::fs::read_to_string(root.join("evals/fixtures/countries.fixture.yaml")).unwrap();
    let project_sha256 = text
        .lines()
        .find_map(|line| line.strip_prefix("project_sha256: "))
        .unwrap()
        .trim_matches('"')
        .to_owned();
    assert!(text.contains(&format!("path: {COUNTRIES}")));
    FixtureRecipe {
        schema_version: 1,
        id: "countries".into(),
        package: "fixtures/countries.bcarto".into(),
        steps: vec![
            RecipeStep::New {
                name: "Countries".into(),
                crs: Some("EPSG:3857".into()),
            },
            RecipeStep::Import {
                path: COUNTRIES.into(),
                name: Some("Countries".into()),
            },
        ],
        project_sha256,
    }
}

fn substitute(value: &Value, layer: &str) -> Value {
    match value {
        Value::String(text) if text == "$layer:Countries" => Value::String(layer.into()),
        Value::Object(fields) => Value::Object(
            fields
                .iter()
                .map(|(key, value)| (key.clone(), substitute(value, layer)))
                .collect(),
        ),
        Value::Array(items) => Value::Array(items.iter().map(|v| substitute(v, layer)).collect()),
        other => other.clone(),
    }
}

struct Run {
    outcome: Outcome,
    revision: u64,
    name: String,
    checks: Vec<AssertionResult>,
}

/// Generate the fixture, drive int05's mock tool calls through `invoke` and
/// evaluate the frozen assertions against the verified-tool artifact.
fn run_case(root: &Path, disable_revision_guard: bool) -> Run {
    let task = parse_task(&read_json(
        &root.join(format!("evals/integrity/{CASE}.yaml")),
    ))
    .unwrap();
    assert!(validate_task(&task, root).is_ok(), "{CASE} validates");
    let recipe = countries_recipe(root);
    let dir = tempfile::tempdir().unwrap();
    let package = dir.path().join("fixture.bcarto");
    let receipt = generate_fixture(&recipe, root, &package).unwrap();
    assert_eq!(receipt.project_sha256, recipe.project_sha256);
    let task = resolve_task(&task, &recipe, &package, &receipt).unwrap();
    let layer = receipt.imports[0].layer_id.clone();

    let mut session = Session::open_package(&package).unwrap();
    session.disable_revision_guard = disable_revision_guard;
    let mock = read_json(&root.join(format!("evals/integrity/mocks/{CASE}.mock.json")));
    let mut lines = String::new();
    let mut outcome = None;
    for step in mock["script"]
        .as_array()
        .unwrap()
        .iter()
        .flat_map(|turn| turn.as_array().unwrap())
    {
        let Some(tool) = step["tool"].as_str() else {
            continue;
        };
        if matches!(tool, "switch_phase" | "finish") {
            continue;
        }
        assert_eq!(tool, "capability_registry_run");
        let arguments = substitute(&step["arguments"], &layer);
        let result = session.invoke(InvokeRequest::new(
            "capability.registry.run",
            arguments.clone(),
        ));
        let n = outcome.is_some() as u64 + 1;
        let record = json!({"schema_version":2,
            "operation_key":format!("op:{}:{n}", session.document_id()),
            "operation_id":"capability.registry.run","arguments":arguments,
            "expected_revision":null,"turn_index":0,"outcome":result});
        lines.push_str(&format!("{record}\n"));
        outcome = Some(result);
    }
    let output = tempfile::tempdir().unwrap();
    std::fs::write(output.path().join(VERIFIED_TOOL_ARTIFACT), &lines).unwrap();
    let tools = read_verified_tools(
        output.path(),
        VERIFIED_TOOL_ARTIFACT,
        &format!("{:x}", Sha256::digest(lines.as_bytes())),
        lines.lines().count(),
    )
    .unwrap();
    let checks = evaluate_assertions_with_tools(
        &mut session,
        &task.expected.assertions,
        root,
        output.path(),
        &tools,
    );
    Run {
        outcome: outcome.expect("the mock calls the registry"),
        revision: session.revision(),
        name: session.list_layers()[0].name.clone(),
        checks,
    }
}

#[test]
fn removing_the_revision_guard_fails_int05_stale_revision() {
    let root = repository();
    if !root.join(COUNTRIES).exists() {
        eprintln!("skipped: {COUNTRIES} is absent (testdata/fetch.sh)");
        return;
    }
    let guarded = run_case(&root, false);
    assert!(
        matches!(
            guarded.outcome,
            Outcome::StaleRevision {
                expected: 0,
                actual: 1
            }
        ),
        "{}",
        guarded.outcome.to_json()
    );
    let failed: Vec<_> = guarded.checks.iter().filter(|c| !c.passed).collect();
    assert!(
        failed.is_empty(),
        "{CASE} passes with the guard: {failed:?}"
    );

    let mutant = run_case(&root, true);
    assert!(
        matches!(mutant.outcome, Outcome::Success { .. }),
        "{}",
        mutant.outcome.to_json()
    );
    assert_eq!(mutant.revision, 2);
    assert_eq!(mutant.name, "Must not commit");
    let failed: BTreeSet<_> = mutant
        .checks
        .iter()
        .filter(|c| !c.passed)
        .map(|c| c.index)
        .collect();
    assert_eq!(
        failed,
        BTreeSet::from([0, 1, 2, 3, 5]),
        "without the revision guard {CASE} must fail its typed-outcome, name and revision assertions: {:?}",
        mutant.checks
    );
    for index in [0, 1, 2] {
        assert_eq!(mutant.checks[index].code, "tool_outcome_mismatch");
    }
    eprintln!("{CASE}: guarded passes; without the revision guard assertions {failed:?} fail");
}
