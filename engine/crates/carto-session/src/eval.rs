//! Eval tasks and fixtures (#498, readiness review §3.7): checking a task
//! against the capability manifest and the file system, and generating a
//! fixture package from its recipe, reproducibly.
//!
//! `carto eval` (Rust) owns the schema, the fixtures and the assertions; the
//! headless runner (#331) owns inference only. The documents are
//! `carto_core::eval`'s types; this module never reads YAML (the CLI parses
//! it into JSON first). Paths in a task are relative to `root`, the
//! repository root: inputs and recipe imports directly, fixture recipes
//! and image references under `evals/`.
//!
//! The rules a task must meet, each reported as an [`EvalProblem`] with a
//! JSON pointer into the task and a stable code:
//!
//! - `schema_version`: the document is not [`EVAL_TASK_SCHEMA_VERSION`];
//! - `schema`: the document does not match `eval-task.schema.json` (or a
//!   field is empty, or the domain is no manifest domain);
//! - `unknown_operation`, `not_inspection`, `operation_unavailable`: an
//!   assertion or precondition names an id the manifest does not have, an
//!   action, or a row that is not `implemented` (the message names the
//!   owning issue or the milestone);
//! - `invalid_arguments`: the arguments do not validate against the row;
//! - `pointer`: not an RFC 6901 JSON pointer;
//! - `fixture_missing`: no recipe `evals/fixtures/<fixture>.fixture.yaml`;
//! - `fixture_hash`: a recipe's recorded hash is not a SHA-256;
//! - `input_missing`, `input_checksum`: an input file is absent or differs;
//! - `reference_missing`, `threshold`: an image assertion's reference is
//!   absent, or its threshold is outside (0, 1];
//! - `approval_scope`: an approval turn names no operation, or one that
//!   needs no approval (an inspection);
//! - `budget`: a budget is zero.

use std::path::{Path, PathBuf};

use carto_core::eval::{
    Assertion, EVAL_TASK_SCHEMA_VERSION, EvalTask, FixtureRecipe, RecipeStep, Turn,
};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
use sha2::{Digest, Sha256};

use crate::capabilities::{self, Availability, Capability, Effect, Kind, registry};
use crate::invoke::{InvokeRequest, Outcome};
use crate::{ChangeOrigin, Session, SessionError};

/// Every problem found in one task or recipe; empty when it is valid.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct ValidationReport {
    pub problems: Vec<EvalProblem>,
}

impl ValidationReport {
    pub fn is_ok(&self) -> bool {
        self.problems.is_empty()
    }

    fn push(&mut self, path: impl Into<String>, code: &str, message: impl Into<String>) {
        self.problems.push(EvalProblem {
            path: path.into(),
            code: code.into(),
            message: message.into(),
        });
    }
}

/// One problem of a task or recipe.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct EvalProblem {
    /// A JSON pointer into the document, e.g.
    /// `/expected/assertions/0/operation_id`.
    pub path: String,
    /// One of the codes of the module documentation.
    pub code: String,
    pub message: String,
}

/// What [`generate_fixture`] wrote.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FixtureReceipt {
    /// The package directory.
    pub package: String,
    /// [`fixture_project_sha256`] of it.
    pub project_sha256: String,
    /// The project revision after the last step.
    pub revision: u64,
    /// How many steps ran.
    pub steps: u32,
}

const LIST_IMPLEMENTED: &str = "carto capability list --state implemented";

/// `evals/fixtures/<id>.fixture.yaml` under `root`.
fn recipe_path(root: &Path, id: &str) -> PathBuf {
    root.join("evals")
        .join("fixtures")
        .join(format!("{id}.fixture.yaml"))
}

fn is_sha256(s: &str) -> bool {
    s.len() == 64
        && s.bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

/// A recipe or task id: lowercase letters, digits and `-`, as file names.
fn is_slug(s: &str) -> bool {
    !s.is_empty()
        && s.bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
}

/// Relative, without `..`: a path that stays under its root.
fn is_contained(path: &str) -> bool {
    let p = Path::new(path);
    !path.is_empty()
        && p.is_relative()
        && p.components()
            .all(|c| matches!(c, std::path::Component::Normal(_)))
}

fn hex_sha256(bytes: &[u8]) -> String {
    let digest = Sha256::digest(bytes);
    digest.iter().map(|b| format!("{b:02x}")).collect()
}

/// RFC 6901: empty, or `/`-separated segments where `~` is only `~0`/`~1`.
fn is_json_pointer(p: &str) -> bool {
    if p.is_empty() {
        return true;
    }
    let Some(rest) = p.strip_prefix('/') else {
        return false;
    };
    let bytes = rest.as_bytes();
    bytes
        .iter()
        .enumerate()
        .all(|(i, b)| *b != b'~' || matches!(bytes.get(i + 1), Some(b'0') | Some(b'1')))
}

/// Checks that `id` names a row; returns it.
fn known_row(id: &str, at: &str, report: &mut ValidationReport) -> Option<&'static Capability> {
    let row = capabilities::find(id);
    if row.is_none() {
        report.push(
            at,
            "unknown_operation",
            format!(
                "no operation has the id {id:?}; `{LIST_IMPLEMENTED}` lists the ones a task can use"
            ),
        );
    }
    row
}

/// Checks that `row` is `implemented`.
fn implemented(row: &Capability, at: &str, report: &mut ValidationReport) -> bool {
    let id = row.id;
    let message = match row.availability {
        Availability::Implemented => return true,
        Availability::PendingAdapter { owner } => format!(
            "{id} is pending-adapter: its agent adapter is owed by {owner}; a task can use \
             implemented operations only (`{LIST_IMPLEMENTED}`)"
        ),
        Availability::HostOnly => format!(
            "{id} is host-only: it needs an AppKit flow, which no task can script; \
             `{LIST_IMPLEMENTED}` lists the ones a task can use"
        ),
        Availability::Unavailable { milestone } => format!(
            "{id} is unavailable in this build; it ships in {milestone} \
             (`{LIST_IMPLEMENTED}` lists the ones a task can use)"
        ),
    };
    report.push(at, "operation_unavailable", message);
    false
}

/// Validates `arguments` (`null` is `{}`) against `row`.
fn arguments_valid(
    row: &'static Capability,
    arguments: &Value,
    at: &str,
    report: &mut ValidationReport,
) {
    let arguments = if arguments.is_null() {
        json!({})
    } else {
        arguments.clone()
    };
    if let Err(problems) = registry::validate_arguments(row, &arguments) {
        for p in problems {
            report.push(
                format!("{at}{}", p.path),
                "invalid_arguments",
                format!("{} ({}): {}", row.id, p.code, p.message),
            );
        }
    }
}

/// An inspection an assertion runs: known, an inspection, implemented, and
/// its arguments valid.
fn check_inspection(id: &str, arguments: &Value, at: &str, report: &mut ValidationReport) {
    let id_at = format!("{at}/operation_id");
    let Some(row) = known_row(id, &id_at, report) else {
        return;
    };
    if row.kind != Kind::Inspect {
        report.push(
            &id_at,
            "not_inspection",
            format!(
                "{id} is an action, not an inspection: an assertion only reads state; \
                 `{LIST_IMPLEMENTED}` lists the inspections"
            ),
        );
        return;
    }
    if implemented(row, &id_at, report) {
        arguments_valid(row, arguments, &format!("{at}/arguments"), report);
    }
}

fn check_assertion(a: &Assertion, at: &str, root: &Path, report: &mut ValidationReport) {
    match a {
        Assertion::Engine {
            operation_id,
            arguments,
            pointer,
            ..
        } => {
            check_inspection(operation_id, arguments, at, report);
            if !is_json_pointer(pointer) {
                report.push(
                    format!("{at}/pointer"),
                    "pointer",
                    format!("{pointer:?} is not a JSON pointer: \"\" or /segment/… with ~0 and ~1 escapes"),
                );
            }
        }
        Assertion::File { path, sha256, .. } => {
            if !is_contained(path) {
                report.push(
                    format!("{at}/path"),
                    "schema",
                    format!("{path:?} is not a relative path inside the run's output directory"),
                );
            }
            if let Some(s) = sha256
                && !is_sha256(s)
            {
                report.push(
                    format!("{at}/sha256"),
                    "schema",
                    "not a lower-case hex SHA-256 (64 characters)",
                );
            }
        }
        Assertion::Image {
            operation_id,
            arguments,
            reference,
            threshold,
            ..
        } => {
            check_inspection(operation_id, arguments, at, report);
            let file = root.join("evals").join(reference);
            if !is_contained(reference) || !file.is_file() {
                report.push(
                    format!("{at}/reference"),
                    "reference_missing",
                    format!("no reference image evals/{reference}"),
                );
            }
            if !(*threshold > 0.0 && *threshold <= 1.0) {
                report.push(
                    format!("{at}/threshold"),
                    "threshold",
                    format!("{threshold} is outside (0, 1]; the golden-image convention is 0.02"),
                );
            }
        }
    }
}

fn check_turn(turn: &Turn, at: &str, report: &mut ValidationReport) {
    match turn {
        Turn::Prompt { text } => {
            if text.trim().is_empty() {
                report.push(format!("{at}/text"), "schema", "an empty prompt");
            }
        }
        Turn::HostContext { context } => {
            if context.canvas_size.is_some_and(|[w, h]| w == 0 || h == 0) {
                report.push(
                    format!("{at}/context/canvas_size"),
                    "schema",
                    "a canvas of zero width or height",
                );
            }
        }
        Turn::Manual {
            operation_id,
            arguments,
        } => {
            let id_at = format!("{at}/operation_id");
            if let Some(row) = known_row(operation_id, &id_at, report)
                && implemented(row, &id_at, report)
            {
                arguments_valid(row, arguments, &format!("{at}/arguments"), report);
            }
        }
        Turn::Approval {
            scope,
            arguments_subset,
            ..
        } => {
            match capabilities::find(scope) {
                None => report.push(
                    format!("{at}/scope"),
                    "approval_scope",
                    format!(
                        "no operation has the id {scope:?}; an approval answers the \
                         needs_approval outcome of an operation id"
                    ),
                ),
                Some(row) if row.effect == Effect::Inspect => report.push(
                    format!("{at}/scope"),
                    "approval_scope",
                    format!("{scope} is an inspection, which never needs approval"),
                ),
                Some(_) => {}
            }
            if !(arguments_subset.is_null() || arguments_subset.is_object()) {
                report.push(
                    format!("{at}/arguments_subset"),
                    "schema",
                    "arguments_subset is a JSON object of arguments, or left out",
                );
            }
        }
    }
}

fn check_version(version: u32, report: &mut ValidationReport) {
    if version != EVAL_TASK_SCHEMA_VERSION {
        report.push(
            "/schema_version",
            "schema_version",
            format!(
                "schema_version {version} is not supported: this build reads version \
                 {EVAL_TASK_SCHEMA_VERSION} (evals/README.md)"
            ),
        );
    }
}

/// Every problem of `task`, with paths resolved against `root` (the
/// repository root): the version, the fixture recipe, inputs and their
/// checksums, every operation id (`implemented` inspections for assertions
/// and preconditions), arguments, pointers, image references and
/// thresholds, approval scopes and budgets. The open document plays no
/// part.
pub fn validate_task(task: &EvalTask, root: &Path) -> ValidationReport {
    let mut report = ValidationReport::default();
    check_version(task.schema_version, &mut report);
    if !is_slug(&task.id) {
        report.push(
            "/id",
            "schema",
            "an id is lowercase letters, digits and -, as its file name",
        );
    }
    if task.title.trim().is_empty() {
        report.push("/title", "schema", "an empty title");
    }
    if !capabilities::manifest()
        .iter()
        .any(|r| r.domain.name() == task.domain)
    {
        report.push(
            "/domain",
            "schema",
            format!(
                "{:?} is no manifest domain (an operation id's first segment)",
                task.domain
            ),
        );
    }
    if !is_slug(&task.fixture) || !recipe_path(root, &task.fixture).is_file() {
        report.push(
            "/fixture",
            "fixture_missing",
            format!(
                "no fixture recipe evals/fixtures/{}.fixture.yaml: fixture names a recipe id \
                 such as empty, and `carto eval fixture <id>` generates its package",
                task.fixture
            ),
        );
    }
    for (i, input) in task.inputs.iter().enumerate() {
        let at = format!("/inputs/{i}");
        if !is_sha256(&input.sha256) {
            report.push(
                format!("{at}/sha256"),
                "schema",
                "not a lower-case hex SHA-256 (64 characters)",
            );
        }
        let file = root.join(&input.path);
        if !is_contained(&input.path) || !file.is_file() {
            report.push(
                format!("{at}/path"),
                "input_missing",
                format!(
                    "no input file {} (testdata/fetch.sh fetches the shared fixtures)",
                    input.path
                ),
            );
            continue;
        }
        match std::fs::read(&file) {
            Ok(bytes) => {
                let actual = hex_sha256(&bytes);
                if is_sha256(&input.sha256) && actual != input.sha256 {
                    report.push(
                        format!("{at}/sha256"),
                        "input_checksum",
                        format!(
                            "{} has SHA-256 {actual}, not the recorded {}: the file changed",
                            input.path, input.sha256
                        ),
                    );
                }
            }
            Err(e) => report.push(
                format!("{at}/path"),
                "input_missing",
                format!("{}: {e}", input.path),
            ),
        }
    }
    for (i, a) in task.preconditions.iter().enumerate() {
        check_assertion(a, &format!("/preconditions/{i}"), root, &mut report);
    }
    if task.turns.is_empty() {
        report.push("/turns", "schema", "a task has at least one turn");
    }
    for (i, turn) in task.turns.iter().enumerate() {
        check_turn(turn, &format!("/turns/{i}"), &mut report);
    }
    for (i, a) in task.expected.assertions.iter().enumerate() {
        check_assertion(a, &format!("/expected/assertions/{i}"), root, &mut report);
    }
    if task.budgets.wall_seconds == 0 {
        report.push("/budgets/wall_seconds", "budget", "a budget is positive");
    }
    if task.budgets.tool_calls == 0 {
        report.push("/budgets/tool_calls", "budget", "a budget is positive");
    }
    if task.provenance.reference.trim().is_empty() {
        report.push(
            "/provenance/reference",
            "schema",
            "name the conformance test or the CLI recipe the expected values come from",
        );
    }
    report
}

/// Every problem of `recipe`: the version, its id and package path, the
/// recorded hash's form, a first `new` step (and no other), import files
/// under `root`, and `invoke` steps naming `implemented` rows with valid
/// arguments.
pub fn validate_fixture_recipe(recipe: &FixtureRecipe, root: &Path) -> ValidationReport {
    let mut report = ValidationReport::default();
    check_version(recipe.schema_version, &mut report);
    if !is_slug(&recipe.id) {
        report.push(
            "/id",
            "schema",
            "an id is lowercase letters, digits and -, as its file name",
        );
    }
    let package = format!("fixtures/{}.bcarto", recipe.id);
    if recipe.package != package {
        report.push(
            "/package",
            "schema",
            format!("the package of recipe {} is {package}", recipe.id),
        );
    }
    if !is_sha256(&recipe.project_sha256) {
        report.push(
            "/project_sha256",
            "fixture_hash",
            "not a lower-case hex SHA-256: record what `carto eval fixture` prints",
        );
    }
    if !matches!(recipe.steps.first(), Some(RecipeStep::New { .. })) {
        report.push("/steps/0", "schema", "the first step is new");
    }
    for (i, step) in recipe.steps.iter().enumerate() {
        let at = format!("/steps/{i}");
        match step {
            RecipeStep::New { name, .. } => {
                if i > 0 {
                    report.push(&at, "schema", "only the first step is new");
                }
                if name.trim().is_empty() {
                    report.push(format!("{at}/name"), "schema", "an empty project name");
                }
            }
            RecipeStep::Import { path, .. } => {
                if !is_contained(path) || !root.join(path).is_file() {
                    report.push(
                        format!("{at}/path"),
                        "input_missing",
                        format!(
                            "no file {path} under the repository root \
                             (testdata/fetch.sh fetches the shared fixtures)"
                        ),
                    );
                }
            }
            RecipeStep::Invoke {
                operation_id,
                arguments,
            } => {
                let id_at = format!("{at}/operation_id");
                if let Some(row) = known_row(operation_id, &id_at, &mut report)
                    && implemented(row, &id_at, &mut report)
                {
                    arguments_valid(row, arguments, &format!("{at}/arguments"), &mut report);
                }
            }
        }
    }
    report
}

/// Problems of a document that does not match `schema` (or does not
/// decode), each at its JSON pointer.
fn schema_problems<T: serde::de::DeserializeOwned>(
    doc: &Value,
    schema: schemars::Schema,
) -> Result<T, ValidationReport> {
    let mut report = ValidationReport::default();
    if let Some(version) = doc.get("schema_version").and_then(Value::as_u64)
        && version != u64::from(EVAL_TASK_SCHEMA_VERSION)
    {
        // Another version's fields are not this one's: say only that.
        check_version(u32::try_from(version).unwrap_or(u32::MAX), &mut report);
        return Err(report);
    }
    match jsonschema::validator_for(&schema.to_value()) {
        Ok(validator) => {
            for e in validator.iter_errors(doc) {
                report.push(e.instance_path().to_string(), "schema", e.to_string());
            }
        }
        Err(e) => report.push("", "schema", format!("the schema does not compile: {e}")),
    }
    if !report.is_ok() {
        return Err(report);
    }
    serde_json::from_value(doc.clone()).map_err(|e| {
        report.push("", "schema", e.to_string());
        report
    })
}

/// A task document as JSON (the CLI's YAML, parsed) decoded, or its
/// problems: `schema_version` for another version, `schema` (at each
/// value's pointer) where it does not match `eval-task.schema.json`.
pub fn parse_task(doc: &Value) -> Result<EvalTask, ValidationReport> {
    schema_problems(doc, carto_core::schema::eval_task())
}

/// A fixture recipe as JSON decoded, or its problems, as [`parse_task`].
pub fn parse_fixture_recipe(doc: &Value) -> Result<FixtureRecipe, ValidationReport> {
    schema_problems(doc, carto_core::schema::eval_fixture())
}

/// Generates the package of `recipe` at `out`: a new session (change
/// origin `cli`) with the recipe's name and CRS, each import (resolved
/// against `root`) and each `invoke` step in order, then saved. An `invoke`
/// step that ends in anything but `success` or `unchanged` fails the
/// generation. An existing package at `out` is replaced; any other
/// existing path is refused. The recipe is validated first.
pub fn generate_fixture(
    recipe: &FixtureRecipe,
    root: &Path,
    out: &Path,
) -> Result<FixtureReceipt, SessionError> {
    let report = validate_fixture_recipe(recipe, root);
    // The recorded hash may be a placeholder while a recipe is written.
    let blocking: Vec<String> = report
        .problems
        .iter()
        .filter(|p| p.code != "fixture_hash")
        .map(|p| format!("{} {} {}", p.path, p.code, p.message))
        .collect();
    if !blocking.is_empty() {
        return Err(SessionError::Other(format!(
            "fixture recipe {}: {}",
            recipe.id,
            blocking.join("; ")
        )));
    }
    let Some(RecipeStep::New { name, crs }) = recipe.steps.first() else {
        return Err(SessionError::Other("the first step is new".into()));
    };
    let mut session = Session::new(name.clone());
    session.set_change_origin(ChangeOrigin::Cli);
    // An inner failure is the generation's, not the calling row's: never
    // reported as the caller's stale revision or missing prerequisite.
    let step_error = |i: usize, e: SessionError| SessionError::Other(format!("step {i}: {e}"));
    if let Some(crs) = crs {
        session.set_crs(crs).map_err(|e| step_error(0, e))?;
    }
    for (i, step) in recipe.steps.iter().enumerate().skip(1) {
        match step {
            RecipeStep::New { .. } => {
                return Err(SessionError::Other(format!(
                    "step {i}: only the first step is new"
                )));
            }
            RecipeStep::Import { path, name } => {
                session
                    .import_file(&root.join(path), name.as_deref())
                    .map_err(|e| step_error(i, e))?;
            }
            RecipeStep::Invoke {
                operation_id,
                arguments,
            } => {
                let arguments = if arguments.is_null() {
                    json!({})
                } else {
                    arguments.clone()
                };
                match session.invoke(InvokeRequest::new(operation_id.clone(), arguments)) {
                    Outcome::Success { .. } | Outcome::Unchanged { .. } => {}
                    other => {
                        return Err(SessionError::Other(format!(
                            "step {i} ({operation_id}): {}",
                            other.to_json()
                        )));
                    }
                }
            }
        }
    }
    session.take_change_events();
    if out.exists() {
        if !out.join("project.json").is_file() {
            return Err(SessionError::Other(format!(
                "{} exists and is not a package; refusing to replace it",
                out.display()
            )));
        }
        std::fs::remove_dir_all(out).map_err(|error| SessionError::Write {
            path: out.to_path_buf(),
            error,
        })?;
    }
    session
        .save_package(out)
        .map_err(|e| SessionError::Other(format!("saving {}: {e}", out.display())))?;
    Ok(FixtureReceipt {
        package: out.display().to_string(),
        project_sha256: fixture_project_sha256(out)?,
        revision: session.revision(),
        steps: u32::try_from(recipe.steps.len()).unwrap_or(u32::MAX),
    })
}

fn is_uuid(s: &str) -> bool {
    let b = s.as_bytes();
    b.len() == 36
        && b.iter().enumerate().all(|(i, c)| match i {
            8 | 13 | 18 | 23 => *c == b'-',
            _ => c.is_ascii_hexdigit(),
        })
}

/// Replaces every UUID (a string value or an object key) by `uuid-<n>`, in
/// order of first appearance: the ids a generation draws afresh.
fn renumber_uuids(value: &mut Value, seen: &mut Vec<String>) {
    let number = |s: &str, seen: &mut Vec<String>| {
        let n = match seen.iter().position(|x| x == s) {
            Some(n) => n,
            None => {
                seen.push(s.to_string());
                seen.len() - 1
            }
        };
        format!("uuid-{}", n + 1)
    };
    match value {
        Value::String(s) if is_uuid(s) => *s = number(s, seen),
        Value::Array(items) => items.iter_mut().for_each(|v| renumber_uuids(v, seen)),
        Value::Object(map) => {
            let old = std::mem::take(map);
            let mut renamed = Map::new();
            for (k, mut v) in old {
                let k = if is_uuid(&k) { number(&k, seen) } else { k };
                renumber_uuids(&mut v, seen);
                renamed.insert(k, v);
            }
            *map = renamed;
        }
        _ => {}
    }
}

/// The reproducible hash of a fixture package: SHA-256 (lower-case hex) of
/// its `project.json`, parsed, without `document_id` and
/// `parent_document_id`, with every other UUID (layer ids, which each
/// generation draws afresh) renumbered `uuid-1`, `uuid-2`, … in order of
/// appearance, and written as compact JSON in document order. The database
/// is never hashed: DuckDB's file bytes are not reproducible.
pub fn fixture_project_sha256(package: &Path) -> Result<String, SessionError> {
    let path = package.join("project.json");
    let text = std::fs::read_to_string(&path)
        .map_err(|e| SessionError::Other(format!("{}: {e}", path.display())))?;
    let mut doc: Value = serde_json::from_str(&text)?;
    if let Value::Object(map) = &mut doc {
        map.shift_remove("document_id");
        map.shift_remove("parent_document_id");
    }
    renumber_uuids(&mut doc, &mut Vec::new());
    Ok(hex_sha256(serde_json::to_string(&doc)?.as_bytes()))
}

#[cfg(test)]
mod tests {
    use carto_core::eval::{
        ApprovalAnswer, Budgets, Expectation, Expected, ExpectedOutcome, Input, Provenance,
        ProvenanceKind,
    };

    use super::*;

    /// A repository root with an `empty` recipe and one input file.
    fn root() -> (tempfile::TempDir, String) {
        let dir = tempfile::tempdir().unwrap();
        let fixtures = dir.path().join("evals/fixtures");
        std::fs::create_dir_all(&fixtures).unwrap();
        std::fs::write(fixtures.join("empty.fixture.yaml"), "id: empty\n").unwrap();
        std::fs::create_dir_all(dir.path().join("testdata")).unwrap();
        std::fs::write(dir.path().join("testdata/in.txt"), b"hello").unwrap();
        let sha = hex_sha256(b"hello");
        (dir, sha)
    }

    fn task(sha: &str) -> EvalTask {
        EvalTask {
            schema_version: 1,
            id: "001-test".into(),
            title: "A test".into(),
            domain: "layer".into(),
            fixture: "empty".into(),
            inputs: vec![Input {
                path: "testdata/in.txt".into(),
                sha256: sha.into(),
            }],
            preconditions: vec![],
            turns: vec![Turn::Prompt {
                text: "Import the file.".into(),
            }],
            expected: Expected {
                outcome: ExpectedOutcome::Completed,
                assertions: vec![engine("layer.tree.list", "/0/kind")],
            },
            budgets: Budgets {
                wall_seconds: 120,
                tool_calls: 20,
                repairs: None,
            },
            provenance: Provenance {
                established_by: ProvenanceKind::Conformance,
                reference: "layer_tree_list_matches_session".into(),
            },
        }
    }

    fn engine(id: &str, pointer: &str) -> Assertion {
        Assertion::Engine {
            operation_id: id.into(),
            arguments: Value::Null,
            pointer: pointer.into(),
            expect: Expectation::Equals {
                value: json!("vector"),
            },
        }
    }

    fn codes(report: &ValidationReport) -> Vec<(&str, &str)> {
        report
            .problems
            .iter()
            .map(|p| (p.path.as_str(), p.code.as_str()))
            .collect()
    }

    #[test]
    fn a_valid_task_has_no_problems() {
        let (dir, sha) = root();
        let report = validate_task(&task(&sha), dir.path());
        assert!(report.is_ok(), "{report:?}");
    }

    #[test]
    fn unknown_pending_and_action_ids_are_actionable() {
        let (dir, sha) = root();
        let mut t = task(&sha);
        t.expected.assertions = vec![
            engine("layer.tree.lst", ""),
            engine("style.simple.get", ""),
            engine("layer.opacity.set", ""),
        ];
        t.preconditions = vec![engine("render.png.render", "")];
        let report = validate_task(&t, dir.path());
        assert_eq!(
            codes(&report),
            [
                ("/preconditions/0/operation_id", "operation_unavailable"),
                ("/expected/assertions/0/operation_id", "unknown_operation"),
                (
                    "/expected/assertions/1/operation_id",
                    "operation_unavailable"
                ),
                ("/expected/assertions/2/operation_id", "not_inspection"),
            ]
        );
        let m = |i: usize| report.problems[i].message.as_str();
        assert!(m(0).contains("#506"), "{}", m(0));
        assert!(m(1).contains("carto capability list"), "{}", m(1));
        assert!(m(2).contains("#327"), "{}", m(2));
        assert!(m(2).contains(LIST_IMPLEMENTED), "{}", m(2));
        assert!(m(3).contains("not an inspection"), "{}", m(3));
    }

    #[test]
    fn wrong_schema_version_is_refused() {
        let (dir, sha) = root();
        let mut t = task(&sha);
        t.schema_version = 2;
        let report = validate_task(&t, dir.path());
        assert_eq!(codes(&report), [("/schema_version", "schema_version")]);
        assert!(report.problems[0].message.contains("version 1"));
        // As JSON, another version is reported before its fields are.
        let mut doc = serde_json::to_value(task(&sha)).unwrap();
        doc["schema_version"] = json!(2);
        doc["new_field_of_v2"] = json!(true);
        let report = parse_task(&doc).unwrap_err();
        assert_eq!(codes(&report), [("/schema_version", "schema_version")]);
        // And a field this version does not have is a schema problem.
        doc["schema_version"] = json!(1);
        let report = parse_task(&doc).unwrap_err();
        assert_eq!(report.problems[0].code, "schema");
        doc.as_object_mut().unwrap().remove("new_field_of_v2");
        assert_eq!(parse_task(&doc).unwrap(), task(&sha));
    }

    #[test]
    fn missing_fixture_inputs_and_checksums_are_reported() {
        let (dir, sha) = root();
        let mut t = task(&sha);
        t.fixture = "countries".into();
        t.inputs.push(Input {
            path: "testdata/absent.geojson".into(),
            sha256: sha.clone(),
        });
        t.inputs[0].sha256 = "0".repeat(64);
        let report = validate_task(&t, dir.path());
        assert_eq!(
            codes(&report),
            [
                ("/fixture", "fixture_missing"),
                ("/inputs/0/sha256", "input_checksum"),
                ("/inputs/1/path", "input_missing"),
            ]
        );
        assert!(
            report.problems[0]
                .message
                .contains("countries.fixture.yaml")
        );
        assert!(report.problems[1].message.contains(&sha));
        // The old path form is no recipe id.
        t.fixture = "fixtures/empty.bcarto".into();
        assert_eq!(
            codes(&validate_task(&t, dir.path()))[0],
            ("/fixture", "fixture_missing")
        );
    }

    #[test]
    fn arguments_pointers_images_approvals_and_budgets_are_checked() {
        let (dir, sha) = root();
        let mut t = task(&sha);
        t.expected.assertions = vec![
            Assertion::Engine {
                operation_id: "document.revision.get".into(),
                arguments: json!({"layer_id": "Rivers"}),
                pointer: "kind".into(),
                expect: Expectation::Count { count: 1 },
            },
            Assertion::Image {
                operation_id: "layer.tree.list".into(),
                arguments: json!({}),
                reference: "golden/001.png".into(),
                metric: carto_core::eval::ImageMetric::Dssim,
                threshold: 0.0,
            },
            Assertion::Engine {
                operation_id: "layer.tree.list".into(),
                arguments: json!({}),
                pointer: "/a~2b".into(),
                expect: Expectation::Exists { exists: true },
            },
        ];
        t.turns = vec![
            Turn::Approval {
                scope: "layer.tree.list".into(),
                answer: ApprovalAnswer::Approve,
                arguments_subset: Value::Null,
            },
            Turn::Approval {
                scope: "layer.tree.drop".into(),
                answer: ApprovalAnswer::Deny,
                arguments_subset: json!([1]),
            },
            Turn::Manual {
                operation_id: "layer.opacity.set".into(),
                arguments: json!({}),
            },
        ];
        t.budgets.tool_calls = 0;
        let report = validate_task(&t, dir.path());
        assert_eq!(
            codes(&report),
            [
                ("/turns/0/scope", "approval_scope"),
                ("/turns/1/scope", "approval_scope"),
                ("/turns/1/arguments_subset", "schema"),
                ("/turns/2/operation_id", "operation_unavailable"),
                (
                    "/expected/assertions/0/arguments/layer_id",
                    "invalid_arguments"
                ),
                ("/expected/assertions/0/pointer", "pointer"),
                ("/expected/assertions/1/reference", "reference_missing"),
                ("/expected/assertions/1/threshold", "threshold"),
                ("/expected/assertions/2/pointer", "pointer"),
                ("/budgets/tool_calls", "budget"),
            ]
        );
        assert!(is_json_pointer("/a~0b/~1/0"));
    }

    fn recipe(steps: Vec<RecipeStep>) -> FixtureRecipe {
        FixtureRecipe {
            schema_version: 1,
            id: "square".into(),
            package: "fixtures/square.bcarto".into(),
            steps,
            project_sha256: "0".repeat(64),
        }
    }

    #[test]
    fn fixture_recipes_are_validated() {
        let (dir, _) = root();
        let r = recipe(vec![
            RecipeStep::Import {
                path: "testdata/absent.geojson".into(),
                name: None,
            },
            RecipeStep::Invoke {
                operation_id: "style.simple.set".into(),
                arguments: Value::Null,
            },
        ]);
        let mut r = FixtureRecipe {
            package: "fixtures/other.bcarto".into(),
            project_sha256: "abc".into(),
            ..r
        };
        r.schema_version = 3;
        let report = validate_fixture_recipe(&r, dir.path());
        assert_eq!(
            codes(&report),
            [
                ("/schema_version", "schema_version"),
                ("/package", "schema"),
                ("/project_sha256", "fixture_hash"),
                ("/steps/0", "schema"),
                ("/steps/0/path", "input_missing"),
                ("/steps/1/operation_id", "operation_unavailable"),
            ]
        );
        let err = generate_fixture(&r, dir.path(), &dir.path().join("x.bcarto")).unwrap_err();
        assert!(err.to_string().contains("schema_version"), "{err}");
    }

    fn square_recipe(dir: &Path) -> FixtureRecipe {
        std::fs::write(
            dir.join("testdata/square.geojson"),
            r#"{"type":"FeatureCollection","features":[{"type":"Feature","properties":{"name":"a"},
            "geometry":{"type":"Polygon","coordinates":[[[0,0],[1,0],[1,1],[0,1],[0,0]]]}}]}"#,
        )
        .unwrap();
        recipe(vec![
            RecipeStep::New {
                name: "Square".into(),
                crs: Some("EPSG:8857".into()),
            },
            RecipeStep::Import {
                path: "testdata/square.geojson".into(),
                name: Some("Square".into()),
            },
            RecipeStep::Invoke {
                operation_id: "layer.tree.list".into(),
                arguments: Value::Null,
            },
        ])
    }

    #[test]
    fn generate_fixture_is_reproducible_and_opens() {
        let (dir, _) = root();
        let r = square_recipe(dir.path());
        assert!(
            validate_fixture_recipe(&r, dir.path())
                .problems
                .iter()
                .all(|p| p.code == "fixture_hash")
        );
        let a = tempfile::tempdir().unwrap();
        let b = tempfile::tempdir().unwrap();
        let first = generate_fixture(&r, dir.path(), &a.path().join("square.bcarto")).unwrap();
        let second = generate_fixture(&r, dir.path(), &b.path().join("square.bcarto")).unwrap();
        assert_eq!(first.project_sha256, second.project_sha256);
        assert!(is_sha256(&first.project_sha256));
        assert_eq!((first.steps, first.revision), (3, 2));
        // The packages differ in identity, not in what the hash covers.
        let one = Session::open_package(Path::new(&first.package)).unwrap();
        let two = Session::open_package(Path::new(&second.package)).unwrap();
        assert_ne!(one.document_id(), two.document_id());
        assert_ne!(one.list_layers()[0].id, two.list_layers()[0].id);
        assert_eq!(one.list_layers().len(), 1);
        assert_eq!(one.crs(), "EPSG:8857");
        // Regenerating over a package replaces it; another directory is
        // never replaced.
        let again = generate_fixture(&r, dir.path(), Path::new(&first.package)).unwrap();
        assert_eq!(again.project_sha256, first.project_sha256);
        let err = generate_fixture(&r, dir.path(), dir.path()).unwrap_err();
        assert!(err.to_string().contains("not a package"), "{err}");
        // A failing invoke step fails the generation.
        let mut failing = r.clone();
        failing.steps[2] = RecipeStep::Invoke {
            operation_id: "document.revision.check".into(),
            arguments: json!({"expected_revision": 0}),
        };
        let err = generate_fixture(&failing, dir.path(), &a.path().join("f.bcarto")).unwrap_err();
        assert!(err.to_string().contains("stale_revision"), "{err}");
    }

    #[test]
    fn project_hash_ignores_identity_and_fresh_ids_only() {
        let dir = tempfile::tempdir().unwrap();
        let write = |doc: Value| {
            std::fs::write(dir.path().join("project.json"), doc.to_string()).unwrap();
            fixture_project_sha256(dir.path()).unwrap()
        };
        let a = write(
            json!({"document_id": "13601627-6f71-44da-bfc2-7146f8490d92",
            "name": "x", "layers": [{"id": "859fff77-5348-4b2d-9730-298d52dca797"}]}),
        );
        let b = write(
            json!({"document_id": "23601627-6f71-44da-bfc2-7146f8490d92",
            "parent_document_id": "33601627-6f71-44da-bfc2-7146f8490d92",
            "name": "x", "layers": [{"id": "959fff77-5348-4b2d-9730-298d52dca797"}]}),
        );
        assert_eq!(a, b);
        let c =
            write(json!({"name": "y", "layers": [{"id": "959fff77-5348-4b2d-9730-298d52dca797"}]}));
        assert_ne!(a, c);
        assert_eq!(
            hex_sha256(br#"{"name":"x","layers":[{"id":"uuid-1"}]}"#),
            a,
            "compact JSON in document order"
        );
    }
}
