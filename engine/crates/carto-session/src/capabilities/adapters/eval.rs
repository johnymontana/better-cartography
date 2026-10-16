//! `agent.eval_*` (#498): eval task checks and fixture generation, over
//! `crate::eval`.

use std::path::PathBuf;

use carto_core::eval::{EvalTask, FixtureRecipe};

use crate::capabilities::registry::{Arguments, Handler, Reply, result_json};
use crate::eval::{generate_fixture, validate_task, validate_task_references};
use crate::invoke::Outcome;
use crate::{Session, SessionError};

/// The `root` argument, or the current directory.
fn root(args: &mut Arguments) -> Result<PathBuf, SessionError> {
    match args.opt::<PathBuf>("root")? {
        Some(root) => Ok(root),
        None => std::env::current_dir()
            .map_err(|e| SessionError::Other(format!("the current directory: {e}"))),
    }
}

fn check(_: &mut Session, args: &mut Arguments) -> Result<Reply, SessionError> {
    let task: EvalTask = args.get("task")?;
    let root = root(args)?;
    let recipe: Option<FixtureRecipe> = args.opt("recipe")?;
    let mut report = validate_task(&task, &root);
    if let Some(recipe) = &recipe {
        report
            .problems
            .extend(validate_task_references(&task, recipe).problems);
    }
    let summary = if report.is_ok() {
        format!("Task {} is valid", task.id)
    } else {
        format!("Task {}: {} problem(s)", task.id, report.problems.len())
    };
    Ok(Reply::value(result_json(&report)?, summary))
}

/// Writes a package and never touches the open document, whose revision
/// therefore stays put: the reply is an explicit `success`, which `dispatch`
/// would otherwise report as `unchanged`.
fn run(session: &mut Session, args: &mut Arguments) -> Result<Reply, SessionError> {
    let recipe: FixtureRecipe = args.get("recipe")?;
    let out: PathBuf = args.get("out")?;
    let root = root(args)?;
    let receipt = generate_fixture(&recipe, &root, &out)?;
    let summary = format!(
        "Wrote {} (project_sha256 {})",
        receipt.package, receipt.project_sha256
    );
    Ok(Reply::Outcome(Outcome::Success {
        revision: session.revision(),
        result: result_json(&receipt)?,
        summary,
    }))
}

pub(super) const HANDLERS: &[(&str, Handler)] = &[
    ("agent.eval_fixture.run", run),
    ("agent.eval_task.check", check),
];

#[cfg(test)]
mod tests {
    use serde_json::{Value, json};

    use crate::Session;
    use crate::capabilities::conformance::{self, assert_inspect_matches};
    use crate::capabilities::registry::result_json;
    use crate::eval::{fixture_project_sha256, validate_task};
    use crate::invoke::{InvokeRequest, Outcome};

    fn task(fixture: &str) -> Value {
        json!({
            "schema_version": 1,
            "id": "001-check",
            "title": "Check",
            "domain": "layer",
            "fixture": fixture,
            "turns": [{"turn": "prompt", "text": "List the layers."}],
            "expected": {"outcome": "completed", "assertions": [
                {"assert": "engine", "operation_id": "layer.tree.list", "pointer": "",
                 "expect": {"count": {"count": 1}}},
                {"assert": "engine", "operation_id": "terrain.source_conflict.list",
                 "arguments": {"layer_id": "0b6f1c3e-6f4e-4c55-9d43-2a1c7b1f8e10",
                               "feature_ids": [0]},
                 "pointer": "", "expect": {"exists": {"exists": true}}}
            ]},
            "budgets": {"wall_seconds": 60, "tool_calls": 5},
            "provenance": {"established_by": "conformance", "reference": "layer_tree_list_matches_session"}
        })
    }

    #[test]
    fn eval_task_check_matches_direct_validation() {
        let (mut s, dir, _) = conformance::session_with_layer();
        std::fs::create_dir_all(dir.path().join("evals/fixtures")).unwrap();
        std::fs::write(dir.path().join("evals/fixtures/empty.fixture.yaml"), "").unwrap();
        for fixture in ["empty", "absent"] {
            let doc = task(fixture);
            let parsed = serde_json::from_value(doc.clone()).unwrap();
            let direct = result_json(&validate_task(&parsed, dir.path())).unwrap();
            assert!(!direct["problems"].as_array().unwrap().is_empty());
            // The recipe has no named import, and the task no reference, so
            // it adds no problem.
            let recipe = json!({
                "schema_version": 1, "id": "empty", "package": "fixtures/empty.bcarto",
                "steps": [{"op": "new", "name": "Empty"}], "project_sha256": "0".repeat(64)
            });
            let args = json!({"task": doc, "root": dir.path(), "recipe": recipe});
            assert_inspect_matches(&mut s, "agent.eval_task.check", args.clone(), direct);
            conformance::assert_reads_every_argument(&mut s, "agent.eval_task.check", args);
        }
        // The unavailable later-milestone inspection is reported with its owner.
        let args = json!({"task": task("empty"), "root": dir.path()});
        let Outcome::Success { result, .. } =
            s.invoke(InvokeRequest::new("agent.eval_task.check", args))
        else {
            panic!("the check did not succeed");
        };
        assert_eq!(result["problems"][0]["code"], "operation_unavailable");
        assert_eq!(
            result["problems"][0]["path"],
            "/expected/assertions/1/operation_id"
        );
        assert!(
            result["problems"][0]["message"]
                .as_str()
                .unwrap()
                .contains("#477")
        );
        // A document that is no task never reaches the handler.
        let mut bad = task("empty");
        bad["expected"]["assertions"][0] = json!({"assert": "code", "source": "true"});
        let outcome = s.invoke(InvokeRequest::new(
            "agent.eval_task.check",
            json!({"task": bad}),
        ));
        assert!(
            matches!(outcome, Outcome::ValidationError { .. }),
            "{}",
            outcome.to_json()
        );
    }

    #[test]
    fn eval_task_check_reads_the_optional_recipe() {
        let (mut s, dir, _) = conformance::session_with_layer();
        std::fs::create_dir_all(dir.path().join("evals/fixtures")).unwrap();
        std::fs::write(dir.path().join("evals/fixtures/empty.fixture.yaml"), "").unwrap();
        let mut doc = task("empty");
        doc["expected"]["assertions"] = json!([
            {"assert": "engine", "operation_id": "document.revision.get",
             "arguments": {"layer_id": "$layer:Countries"},
             "pointer": "", "expect": {"exists": {"exists": true}}}
        ]);
        let recipe = |name: &str| {
            json!({
                "schema_version": 1,
                "id": "empty",
                "package": "fixtures/empty.bcarto",
                "steps": [
                    {"op": "new", "name": "Empty"},
                    {"op": "import", "path": "testdata/x.geojson", "name": name}
                ],
                "project_sha256": "0".repeat(64)
            })
        };
        // Without a recipe the reference is only checked for its form and
        // place, and the placeholder satisfies the layer_id pattern.
        let args = json!({"task": doc, "root": dir.path()});
        let parsed = serde_json::from_value(doc.clone()).unwrap();
        let direct = result_json(&validate_task(&parsed, dir.path())).unwrap();
        assert_eq!(direct["problems"], json!([]));
        assert_inspect_matches(&mut s, "agent.eval_task.check", args, direct);
        // With one, a name no import step has is unresolved.
        let args = json!({"task": doc, "root": dir.path(), "recipe": recipe("Rivers")});
        conformance::assert_reads_every_argument(&mut s, "agent.eval_task.check", args.clone());
        let Outcome::Success { result, .. } =
            s.invoke(InvokeRequest::new("agent.eval_task.check", args))
        else {
            panic!("the check did not succeed");
        };
        assert_eq!(result["problems"][0]["code"], "unresolved_reference");
        assert_eq!(
            result["problems"][0]["path"],
            "/expected/assertions/0/arguments/layer_id"
        );
        let args = json!({"task": doc, "root": dir.path(), "recipe": recipe("Countries")});
        let Outcome::Success { result, .. } =
            s.invoke(InvokeRequest::new("agent.eval_task.check", args))
        else {
            panic!("the check did not succeed");
        };
        assert_eq!(result["problems"], json!([]));
    }

    #[test]
    fn eval_fixture_run_reads_every_argument_and_writes_the_package() {
        let mut s = Session::new("Open document");
        let root = tempfile::tempdir().unwrap();
        let out = tempfile::tempdir().unwrap();
        let package = out.path().join("empty.bcarto");
        let recipe = json!({
            "schema_version": 1,
            "id": "empty",
            "package": "fixtures/empty.bcarto",
            "steps": [{"op": "new", "name": "Empty", "crs": "EPSG:3857"}],
            "project_sha256": "0".repeat(64)
        });
        let args = json!({"recipe": recipe, "out": package, "root": root.path()});
        conformance::assert_reads_every_argument(&mut s, "agent.eval_fixture.run", args.clone());
        let outcome = conformance::invoke_approved(
            &mut s,
            InvokeRequest::new("agent.eval_fixture.run", args),
        );
        let Outcome::Success {
            revision, result, ..
        } = outcome
        else {
            panic!("{}", outcome.to_json());
        };
        assert_eq!(revision, 0, "the open document is not changed");
        assert_eq!(s.revision(), 0);
        assert_eq!(
            result["project_sha256"],
            fixture_project_sha256(&package).unwrap()
        );
        assert_eq!(result["steps"], 1);
        let opened = Session::open_package(&package).unwrap();
        assert_eq!(opened.project().name, "Empty");
        assert_eq!(opened.crs(), "EPSG:3857");
        // A path that is not a package is refused, not replaced.
        let refused = conformance::invoke_approved(
            &mut s,
            InvokeRequest::new(
                "agent.eval_fixture.run",
                json!({"recipe": recipe, "out": out.path()}),
            ),
        );
        assert!(
            matches!(refused, Outcome::Failed { ref message } if message.contains("not a package")),
            "{}",
            refused.to_json()
        );
    }
}
