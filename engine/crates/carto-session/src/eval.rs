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
//!   field is empty, or the domain is no manifest domain, or a
//!   `host_context` turn leaves out `view_extent` or `canvas_size`, names
//!   an extent that is not finite with `min < max` on both axes, or a
//!   canvas of zero width or height, or names a `document_id`, which no
//!   generated fixture can match: a validated turn always converts with
//!   [`host_context_from_record`] and the session then accepts it);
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
//! - `approval_scope`: an approval turn's scope is not a row whose call can
//!   end in `needs_approval`: one that is `implemented` and that the policy
//!   stages ([`policy::rule_for`] is [`Rule::Approve`], the single source;
//!   `carto capability check <package> <id>` previews it). An unknown id,
//!   a pending, host-only or unavailable row, a row the policy allows, and
//!   `capability.registry.run` (staged as the row it dispatches) are each
//!   reported, naming the row;
//! - `budget`: a budget is zero;
//! - `layer_ref`: a layer reference (`$layer:<name>`, [`LAYER_REF_PREFIX`])
//!   names no layer (`$layer:` alone), stands where no layer id does (a
//!   title, a prompt, an input path: [`task_references`] lists the allowed
//!   places), or pairs with a negative feature id;
//! - `unresolved_reference`: a reference names no `import` step of the
//!   task's fixture recipe ([`validate_task_references`]), or, against a
//!   generated package ([`resolve_task`]), no layer, or a feature id that no
//!   row of the layer has;
//! - `ambiguous_reference`: a reference names several import steps or
//!   import bindings; in a recipe ([`validate_fixture_recipe`]), two import steps
//!   share a name.
//!
//! # Layer references (#545)
//!
//! A fixture's layer ids are new each time it is generated, so a task names
//! a layer its recipe imports by the import step's `name`: the string
//! `$layer:<name>`, verbatim and case-sensitive, wherever a layer id
//! stands (a host context's selection, a manual turn's or an assertion's
//! arguments, an approval's `arguments_subset`, an assertion's expected
//! value). A feature or label id paired with a reference is the imported
//! table's `rowid`: 0-based, in the input file's row order. The runner
//! (#331) calls [`generate_fixture`], then [`resolve_task`] with its actual
//! import receipt and package. References follow the imported layer's ID,
//! even after a rename; an invoke-created layer or a matching display name
//! cannot replace it. The runner never parses a reference itself.

use std::path::{Path, PathBuf};

mod assertions;
pub use assertions::{AssertionResult, evaluate_assertions, evaluate_assertions_with_tools};
#[cfg(test)]
mod integrity;
mod skill_reads;
pub use skill_reads::evaluate_skill_reads;
mod verified_tools;
pub use verified_tools::{VerifiedToolJob, VerifiedToolRecord, VerifiedTools, read_verified_tools};

use carto_core::eval::{
    Assertion, EVAL_TASK_SCHEMA_VERSION, EvalTask, FixtureRecipe, HostContextRecord, RecipeStep,
    Turn,
};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
use sha2::{Digest, Sha256};

use crate::capabilities::{self, Availability, Capability, Kind, registry};
use crate::invoke::{InvokeRequest, Outcome};
use crate::policy::{self, Rule};
use crate::{ChangeOrigin, HostContext, Session, SessionError, TableQuery, package_io};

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
    /// The recipe that generated this package.
    pub fixture_id: String,
    /// The actual generated document, binding import IDs to one generation.
    pub document_id: String,
    /// The actual layer each import step created, before later invoke steps.
    pub imports: Vec<FixtureImport>,
    /// The package directory.
    pub package: String,
    /// [`fixture_project_sha256`] of it.
    pub project_sha256: String,
    /// The project revision after the last step.
    pub revision: u64,
    /// How many steps ran.
    pub steps: u32,
}

/// Import provenance captured from the actual shared import result.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FixtureImport {
    /// Zero-based index in the fixture recipe's steps.
    pub step_index: u32,
    /// The import step's explicit name; unnamed imports cannot be referenced.
    pub name: Option<String>,
    pub layer_id: String,
}

/// The bundled product skills a task may require a read of (#46, #510).
pub(crate) const BUNDLED_SKILL_IDS: [&str; 4] = [
    "projection-selection",
    "style-labels",
    "export",
    "catalog-plans",
];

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

/// Validates `arguments` (`null` is `{}`) against `row`. In a task
/// (`references`), every layer reference among them stands for
/// [`PLACEHOLDER_LAYER_ID`] first, so a `layer_id` argument's UUID pattern
/// holds; what the reference names is [`validate_task_references`]'s
/// concern.
fn arguments_valid(
    row: &'static Capability,
    arguments: &Value,
    at: &str,
    references: bool,
    report: &mut ValidationReport,
) {
    let mut arguments = if arguments.is_null() {
        json!({})
    } else {
        arguments.clone()
    };
    if references {
        map_strings(&mut arguments, &mut String::new(), &mut |_, s| {
            layer_ref(s).map(|_| PLACEHOLDER_LAYER_ID.to_string())
        });
    }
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
        arguments_valid(row, arguments, &format!("{at}/arguments"), true, report);
    }
}

fn check_assertion(a: &Assertion, at: &str, root: &Path, report: &mut ValidationReport) {
    match a {
        Assertion::VerifiedTool {
            operation_id,
            arguments_subset,
            pointer,
            ..
        }
        | Assertion::VerifiedOutcome {
            operation_id,
            arguments_subset,
            pointer,
            ..
        } => {
            let row = known_row(operation_id, &format!("{at}/operation_id"), report);
            if matches!(a, Assertion::VerifiedOutcome { .. })
                && let Some(row) = row
            {
                implemented(row, &format!("{at}/operation_id"), report);
            }
            if !arguments_subset.is_null() && !arguments_subset.is_object() {
                report.push(
                    format!("{at}/arguments_subset"),
                    "invalid_arguments",
                    "an argument subset is an object or null",
                );
            }
            if let (Some(row), Some(_)) = (row, arguments_subset.as_object()) {
                let mut schema = registry::argument_schema(row);
                // A top-level subset can omit required arguments, but supplied
                // fields retain their actual type/schema and nested requirements.
                if let Some(object) = schema.as_object_mut() {
                    object.remove("required");
                }
                let mut arguments = arguments_subset.clone();
                map_strings(&mut arguments, &mut String::new(), &mut |_, value| {
                    layer_ref(value).map(|_| PLACEHOLDER_LAYER_ID.to_owned())
                });
                match jsonschema::validator_for(&schema) {
                    Ok(validator) if validator.is_valid(&arguments) => {}
                    _ => report.push(
                        format!("{at}/arguments_subset"),
                        "invalid_arguments",
                        "supplied argument subset fields must match the operation schema",
                    ),
                }
            }
            if !is_json_pointer(pointer) {
                report.push(
                    format!("{at}/pointer"),
                    "pointer",
                    "a result pointer must use RFC 6901 syntax",
                );
            }
        }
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

/// Checks that a host context record converts to a [`HostContext`]: it
/// names a finite, non-degenerate visible extent and a canvas size of
/// positive width and height. `at` is the record's pointer (`…/context`).
fn check_host_context_record(context: &HostContextRecord, at: &str, report: &mut ValidationReport) {
    match &context.view_extent {
        None => report.push(
            format!("{at}/view_extent"),
            "schema",
            "a host context names the visible extent",
        ),
        Some(b) => {
            let finite = [b.min_x, b.min_y, b.max_x, b.max_y]
                .iter()
                .all(|v| v.is_finite());
            if !(finite && b.min_x < b.max_x && b.min_y < b.max_y) {
                report.push(
                    format!("{at}/view_extent"),
                    "schema",
                    "an extent has min_x < max_x and min_y < max_y, finite",
                );
            }
        }
    }
    match context.canvas_size {
        None => report.push(
            format!("{at}/canvas_size"),
            "schema",
            "a host context names the canvas size [width, height] in points",
        ),
        Some([w, h]) if w == 0 || h == 0 => report.push(
            format!("{at}/canvas_size"),
            "schema",
            "a canvas of zero width or height",
        ),
        Some(_) => {}
    }
}

/// The [`HostContext`] a task's `host_context` turn pushes. `document_id`
/// and `revision` are the open session's, used only where the record
/// leaves them out. A record [`validate_task`] accepts always converts, and
/// [`Session::set_host_context`] then accepts the result for that session:
/// validation refuses a record that names a `document_id` (a fixture's is
/// new each generation), while a record's own `revision` is kept. The
/// problems are those of the turn's `context`, at pointers relative to it.
/// The #331 runner's turn is
/// `host_context_from_record(&ctx, &session.document_id().to_string(), session.revision())`
/// then [`Session::set_host_context`].
pub fn host_context_from_record(
    record: &HostContextRecord,
    document_id: &str,
    revision: u64,
) -> Result<HostContext, ValidationReport> {
    let mut report = ValidationReport::default();
    check_host_context_record(record, "", &mut report);
    let (true, Some(view_extent), Some([width, height])) =
        (report.is_ok(), record.view_extent, record.canvas_size)
    else {
        return Err(report);
    };
    Ok(HostContext {
        document_id: record
            .document_id
            .clone()
            .unwrap_or_else(|| document_id.to_string()),
        revision: record.revision.unwrap_or(revision),
        selected_layer_ids: record.selected_layer_ids.clone(),
        selected_feature_ids: record.selected_feature_ids.clone(),
        selected_label_ids: record.selected_label_ids.clone(),
        selected_art_ids: Vec::new(),
        active_page_id: None,
        selected_text_range: None,
        view_extent,
        canvas_size: (width, height),
    })
}

/// Checks that an approval turn's `scope` names a row whose call can end in
/// `needs_approval`: `implemented`, and staged by the policy
/// ([`policy::rule_for`] is [`Rule::Approve`]), the one source of which rows
/// need approval.
fn check_approval_scope(scope: &str, at: &str, report: &mut ValidationReport) {
    let Some(row) = capabilities::find(scope) else {
        report.push(
            at,
            "approval_scope",
            format!(
                "no operation has the id {scope:?}; an approval answers the \
                 needs_approval outcome of an operation id"
            ),
        );
        return;
    };
    let id = row.id;
    let never = "cannot be invoked, so no needs_approval outcome can name it";
    let message = match row.availability {
        Availability::Implemented => match policy::rule_for(row) {
            Rule::Approve { .. } => return,
            Rule::Allow if id == "capability.registry.run" => format!(
                "{id} runs without approval by its own row, and the policy stages the row \
                 it dispatches: name the row it dispatches"
            ),
            Rule::Allow => format!(
                "{id} is {} and runs without approval; an approval turn names a row the \
                 policy stages: `carto capability check <package> {id}` previews the decision",
                effect_name(row)
            ),
        },
        Availability::PendingAdapter { owner } => {
            format!("{id} is pending-adapter: its agent adapter is owed by {owner}; it {never}")
        }
        Availability::HostOnly => {
            format!("{id} is host-only: it needs an AppKit flow, so it {never} in a task")
        }
        Availability::Unavailable { milestone } => {
            format!("{id} is unavailable in this build (it ships in {milestone}); it {never}")
        }
    };
    report.push(at, "approval_scope", message);
}

/// A row's effect as the manifest spells it (`reversible_edit`, …).
fn effect_name(row: &Capability) -> String {
    serde_json::to_value(row.effect)
        .ok()
        .and_then(|v| v.as_str().map(str::to_string))
        .unwrap_or_else(|| format!("{:?}", row.effect))
}

fn check_turn(turn: &Turn, at: &str, report: &mut ValidationReport) {
    match turn {
        Turn::Prompt { text } => {
            if text.trim().is_empty() {
                report.push(format!("{at}/text"), "schema", "an empty prompt");
            }
        }
        Turn::HostContext { context } => {
            check_host_context_record(context, &format!("{at}/context"), report);
            // A fixture's document id is new each time it is generated, so
            // no id a task names can match the session it runs in, and
            // `Session::set_host_context` would refuse the converted
            // context. The runner fills the open session's id instead.
            if context.document_id.is_some() {
                report.push(
                    format!("{at}/context/document_id"),
                    "schema",
                    "a task leaves document_id out: a fixture's document id is new each \
                     time it is generated, so the runner fills the open session's",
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
                arguments_valid(row, arguments, &format!("{at}/arguments"), true, report);
            }
        }
        Turn::Approval {
            scope,
            arguments_subset,
            ..
        } => {
            check_approval_scope(scope, &format!("{at}/scope"), report);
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
/// thresholds, approval scopes, budgets, and the form and place of every
/// layer reference (`layer_ref`; what a reference names is
/// [`validate_task_references`]'s, against the recipe). The open document
/// plays no part.
pub fn validate_task(task: &EvalTask, root: &Path) -> ValidationReport {
    let mut report = ValidationReport::default();
    check_version(task.schema_version, &mut report);
    if task.expected.require_finish
        && task.expected.outcome != carto_core::eval::ExpectedOutcome::Completed
    {
        report.push(
            "/expected/require_finish",
            "schema",
            "require_finish is valid only for completed tasks",
        );
    }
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
        if matches!(
            a,
            Assertion::VerifiedTool { .. } | Assertion::VerifiedOutcome { .. }
        ) {
            report.push(
                format!("/preconditions/{i}"),
                "tool_precondition",
                "verified tools exist only after execution; preconditions inspect the fixture",
            );
        }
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
    if task.expected.read_only
        && !task.expected.assertions.iter().any(|assertion| {
            matches!(assertion, Assertion::VerifiedTool { operation_id, .. }
            if capabilities::find(operation_id).is_some_and(|row| row.kind == Kind::Inspect))
        })
    {
        report.push(
            "/expected/assertions",
            "verified_read_required",
            "a read-only task must assert an actual verified inspection result",
        );
    }
    let prompts: Vec<_> = task
        .turns
        .iter()
        .enumerate()
        .filter_map(|(index, turn)| matches!(turn, Turn::Prompt { .. }).then_some(index))
        .collect();
    for (index, assertion) in task.expected.assertions.iter().enumerate() {
        if let Assertion::VerifiedTool {
            turn_index: Some(turn),
            ..
        }
        | Assertion::VerifiedOutcome {
            turn_index: Some(turn),
            ..
        } = assertion
            && !prompts.contains(&(*turn as usize))
        {
            report.push(
                format!("/expected/assertions/{index}/turn_index"),
                "tool_turn",
                "tool evidence must name a scripted prompt turn",
            );
        }
    }
    let mut skill_requirements = std::collections::BTreeSet::new();
    if task.expected.required_skill_reads.len() > 128 {
        report.push(
            "/expected/required_skill_reads",
            "skill_read_invalid",
            "at most 128 skill reads may be required",
        );
    }
    for (index, read) in task.expected.required_skill_reads.iter().enumerate() {
        let identity = &read.identity;
        let valid_id = BUNDLED_SKILL_IDS.contains(&identity.id.as_str());
        let valid_version = !identity.version.is_empty()
            && !identity.version.starts_with('0')
            && identity.version.bytes().all(|byte| byte.is_ascii_digit());
        if !valid_id
            || !valid_version
            || !is_sha256(&identity.sha256)
            || !prompts.contains(&(read.turn_index as usize))
            || !skill_requirements.insert((
                &identity.id,
                &identity.version,
                &identity.sha256,
                read.turn_index,
            ))
        {
            report.push(
                format!("/expected/required_skill_reads/{index}"),
                "skill_read_invalid",
                "skill identity, originating prompt and unique requirement must be valid",
            );
        }
    }
    skill_reads::validate_checks(task, &mut report);
    let declared = &task.expected.read_only_turns;
    if declared.len() > 128
        || declared
            .iter()
            .collect::<std::collections::BTreeSet<_>>()
            .len()
            != declared.len()
    {
        report.push(
            "/expected/read_only_turns",
            "tool_turn",
            "declare at most 128 distinct requested-read prompt turns",
        );
    }
    if !declared.is_empty() && !task.expected.read_only {
        report.push(
            "/expected/read_only_turns",
            "tool_turn",
            "requested-read turns require read_only: true",
        );
    }
    for (index, turn) in declared.iter().enumerate() {
        if !prompts.contains(&(*turn as usize)) {
            report.push(
                format!("/expected/read_only_turns/{index}"),
                "tool_turn",
                "a requested read must name a scripted prompt turn",
            );
        }
        if !task.expected.assertions.iter().any(|assertion| matches!(assertion,
            Assertion::VerifiedTool { operation_id, turn_index: Some(actual), .. }
            if actual == turn && capabilities::find(operation_id).is_some_and(|row| row.kind == Kind::Inspect))) {
            report.push("/expected/assertions", "verified_turn_required", format!("requested-read prompt turn {turn} requires explicitly attributed verified inspection evidence"));
        }
    }
    if task.expected.read_only && prompts.len() > 1 {
        if declared.is_empty() {
            report.push("/expected/read_only_turns", "verified_turn_required", "declare the prompt turns requesting reads; clarification prompts are not assumed to request a read");
        }
        for (index, assertion) in task.expected.assertions.iter().enumerate() {
            if matches!(
                assertion,
                Assertion::VerifiedTool {
                    turn_index: None,
                    ..
                }
            ) {
                report.push(
                    format!("/expected/assertions/{index}/turn_index"),
                    "tool_turn",
                    "multi-prompt read-only evidence requires an explicit prompt turn",
                );
            }
        }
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
        .problems
        .extend(reference_form_problems(task).problems);
    report
}

/// Every problem of `recipe`: the version, its id and package path, the
/// recorded hash's form, a first `new` step (and no other), import files
/// under `root`, `invoke` steps naming `implemented` rows with valid
/// arguments, and import step names that are unique (`ambiguous_reference`
/// at the later step's `/steps/<i>/name`), so a task's `$layer:<name>`
/// names one step.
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
    let mut import_names: Vec<&str> = Vec::new();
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
            RecipeStep::Import { path, name } => {
                if let Some(name) = name {
                    if import_names.contains(&name.as_str()) {
                        report.push(
                            format!("{at}/name"),
                            "ambiguous_reference",
                            format!(
                                "another import step is named {name:?}: a task's \
                                 {LAYER_REF_PREFIX}{name} must name one layer, so give each \
                                 import its own name"
                            ),
                        );
                    }
                    import_names.push(name);
                }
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
                    arguments_valid(
                        row,
                        arguments,
                        &format!("{at}/arguments"),
                        false,
                        &mut report,
                    );
                }
            }
        }
    }
    report
}

/// What starts a layer reference: `$layer:<name>` names the layer the
/// fixture recipe's `import` step called `<name>` (#545).
pub const LAYER_REF_PREFIX: &str = "$layer:";

/// What static validation substitutes for a layer reference before it checks
/// arguments against a manifest row, so a `layer_id`'s UUID pattern holds.
/// Never written to a package and never what a resolved task holds.
pub const PLACEHOLDER_LAYER_ID: &str = "00000000-0000-4000-8000-000000000000";

/// The name a layer reference names (`Some("")` for `$layer:` alone, which
/// validation reports), or `None` for any other string.
pub fn layer_ref(s: &str) -> Option<&str> {
    s.strip_prefix(LAYER_REF_PREFIX)
}

/// One layer reference of a task, at a place a layer id may stand.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Reference {
    /// The JSON pointer of the reference string in the task.
    pub path: String,
    /// The import step name it names.
    pub name: String,
}

/// `key` as one RFC 6901 pointer segment.
fn pointer_segment(key: &str) -> String {
    key.replace('~', "~0").replace('/', "~1")
}

/// Calls `f(pointer, string)` for every string value under `value`, in
/// document order; `at` is `value`'s own pointer.
fn walk_strings(value: &Value, at: &mut String, f: &mut dyn FnMut(&str, &str)) {
    let len = at.len();
    match value {
        Value::String(s) => f(at, s),
        Value::Array(items) => {
            for (i, item) in items.iter().enumerate() {
                at.push_str(&format!("/{i}"));
                walk_strings(item, at, f);
                at.truncate(len);
            }
        }
        Value::Object(map) => {
            for (k, v) in map {
                at.push('/');
                at.push_str(&pointer_segment(k));
                walk_strings(v, at, f);
                at.truncate(len);
            }
        }
        _ => {}
    }
}

/// Replaces every string value under `value` for which `f(pointer, string)`
/// returns a new one.
fn map_strings(
    value: &mut Value,
    at: &mut String,
    f: &mut dyn FnMut(&str, &str) -> Option<String>,
) {
    let len = at.len();
    match value {
        Value::String(s) => {
            if let Some(new) = f(at, s) {
                *s = new;
            }
        }
        Value::Array(items) => {
            for (i, item) in items.iter_mut().enumerate() {
                at.push_str(&format!("/{i}"));
                map_strings(item, at, f);
                at.truncate(len);
            }
        }
        Value::Object(map) => {
            for (k, v) in map.iter_mut() {
                at.push('/');
                at.push_str(&pointer_segment(k));
                map_strings(v, at, f);
                at.truncate(len);
            }
        }
        _ => {}
    }
}

fn is_index(s: &str) -> bool {
    !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit())
}

/// Whether a layer reference may stand at `pointer` of a task: wherever a
/// layer id does. A host context's selected layers, the layer of a
/// selected feature or label pair, and any string of a manual turn's
/// arguments, an approval's `arguments_subset`, or an assertion's (or
/// precondition's) arguments and expected value.
fn reference_allowed(pointer: &str) -> bool {
    let segments: Vec<&str> = pointer.split('/').skip(1).collect();
    match segments.as_slice() {
        ["turns", i, "context", "selected_layer_ids", j] => is_index(i) && is_index(j),
        [
            "turns",
            i,
            "context",
            "selected_feature_ids" | "selected_label_ids",
            j,
            "0",
        ] => is_index(i) && is_index(j),
        ["turns", i, "arguments" | "arguments_subset", ..] => is_index(i),
        [
            "preconditions",
            i,
            "arguments" | "arguments_subset" | "expect",
            ..,
        ] => is_index(i),
        [
            "expected",
            "assertions",
            i,
            "arguments" | "arguments_subset" | "expect",
            ..,
        ] => is_index(i),
        _ => false,
    }
}

/// `task` as JSON, as its schema describes it.
fn task_json(task: &EvalTask) -> Value {
    // A task's types serialize infallibly: strings, numbers and JSON.
    serde_json::to_value(task).unwrap_or(Value::Null)
}

/// Every layer reference of `task` that stands where a layer id may, in
/// document order. A reference anywhere else is a `layer_ref` problem of
/// [`validate_task`] and is never resolved.
pub fn task_references(task: &EvalTask) -> Vec<Reference> {
    let mut found = Vec::new();
    walk_strings(&task_json(task), &mut String::new(), &mut |at, s| {
        if let Some(name) = layer_ref(s)
            && reference_allowed(at)
        {
            found.push(Reference {
                path: at.to_string(),
                name: name.to_string(),
            });
        }
    });
    found
}

/// The selected feature and label pairs of every host context turn, each
/// with its pointer.
fn selected_pairs(task: &EvalTask) -> Vec<(String, &str, i64)> {
    let mut pairs = Vec::new();
    for (i, turn) in task.turns.iter().enumerate() {
        let Turn::HostContext { context } = turn else {
            continue;
        };
        for (field, list) in [
            ("selected_feature_ids", &context.selected_feature_ids),
            ("selected_label_ids", &context.selected_label_ids),
        ] {
            for (j, (layer, id)) in list.iter().enumerate() {
                pairs.push((
                    format!("/turns/{i}/context/{field}/{j}"),
                    layer.as_str(),
                    *id,
                ));
            }
        }
    }
    pairs
}

/// The `layer_ref` problems of `task`: a reference without a name, one
/// where no layer id stands, and a reference paired with a negative
/// feature id.
fn reference_form_problems(task: &EvalTask) -> ValidationReport {
    let mut report = ValidationReport::default();
    walk_strings(&task_json(task), &mut String::new(), &mut |at, s| {
        let Some(name) = layer_ref(s) else {
            return;
        };
        if !reference_allowed(at) {
            report.push(
                at,
                "layer_ref",
                format!(
                    "{s:?} is a layer reference where no layer id stands: a reference may \
                     name a selected layer, a selected feature's or label's layer, or stand \
                     in a manual turn's or an assertion's arguments, an approval's \
                     arguments_subset or an assertion's expected value"
                ),
            );
        } else if name.is_empty() {
            report.push(
                at,
                "layer_ref",
                format!(
                    "{LAYER_REF_PREFIX} names no layer: write {LAYER_REF_PREFIX}<name> with \
                     the name of an import step of the fixture recipe"
                ),
            );
        }
    });
    for (at, layer, id) in selected_pairs(task) {
        if layer_ref(layer).is_some() && id < 0 {
            report.push(
                format!("{at}/1"),
                "layer_ref",
                format!(
                    "feature id {id} beside {layer:?}: a referenced layer's feature id is its \
                     table rowid, 0 for the input file's first feature, never negative"
                ),
            );
        }
    }
    report
}

/// The names of `recipe`'s named import steps, in order.
fn import_names(recipe: &FixtureRecipe) -> Vec<&str> {
    recipe
        .steps
        .iter()
        .filter_map(|step| match step {
            RecipeStep::Import { name: Some(n), .. } => Some(n.as_str()),
            _ => None,
        })
        .collect()
}

fn listed(names: &[&str]) -> String {
    if names.is_empty() {
        "it has no named import step".into()
    } else {
        let quoted: Vec<String> = names.iter().map(|n| format!("{n:?}")).collect();
        format!("its import steps are named {}", quoted.join(", "))
    }
}

/// Every reference of `task` that names no `import` step of `recipe`
/// (`unresolved_reference`; the message lists the recipe's import names),
/// or several (`ambiguous_reference`). Static: no package is read. A
/// reference without a name is [`validate_task`]'s `layer_ref`, not
/// reported here.
pub fn validate_task_references(task: &EvalTask, recipe: &FixtureRecipe) -> ValidationReport {
    let mut report = ValidationReport::default();
    let names = import_names(recipe);
    for r in task_references(task) {
        if r.name.is_empty() {
            continue;
        }
        match names.iter().filter(|n| **n == r.name).count() {
            0 => report.push(
                &r.path,
                "unresolved_reference",
                format!(
                    "{LAYER_REF_PREFIX}{} names no import step of fixture recipe {}: {} \
                     (names are verbatim and case-sensitive; an unnamed import cannot be \
                     referenced)",
                    r.name,
                    recipe.id,
                    listed(&names)
                ),
            ),
            1 => {}
            n => report.push(
                &r.path,
                "ambiguous_reference",
                format!(
                    "{LAYER_REF_PREFIX}{} names {n} import steps of fixture recipe {}: give \
                     each import its own name",
                    r.name, recipe.id
                ),
            ),
        }
    }
    report
}

/// `task` with every layer reference replaced by the actual import result
/// captured in `receipt` when [`generate_fixture`] wrote `package` from
/// `recipe`, and every feature or label id paired with a reference checked
/// to be a `rowid` of that layer's table. The problems are
/// [`validate_task`]'s `layer_ref` ones, [`validate_task_references`]', and
/// against the package `unresolved_reference` (wrong generation, missing
/// import binding, removed imported layer or absent rowid) and
/// `ambiguous_reference` (several import bindings), each at the
/// task's pointer. Pure: the package is opened as a document is (a working
/// copy of its database, ADR 0003), nothing is committed or saved and no
/// change event is emitted. A task without references is returned as it
/// is, the package unread.
pub fn resolve_task(
    task: &EvalTask,
    recipe: &FixtureRecipe,
    package: &Path,
    receipt: &FixtureReceipt,
) -> Result<EvalTask, ValidationReport> {
    let mut report = reference_form_problems(task);
    report
        .problems
        .extend(validate_task_references(task, recipe).problems);
    if !report.is_ok() {
        return Err(report);
    }
    let references = task_references(task);
    if references.is_empty() {
        return Ok(task.clone());
    }
    let session = Session::open_package(package).map_err(|e| {
        let mut report = ValidationReport::default();
        report.push(
            "/fixture",
            "fixture_missing",
            format!(
                "cannot open the generated package {}: {e} (`carto eval fixture {}` \
                 generates it)",
                package.display(),
                recipe.id
            ),
        );
        report
    })?;
    if receipt.fixture_id != recipe.id || receipt.document_id != session.document_id().to_string() {
        for r in &references {
            report.push(
                &r.path,
                "unresolved_reference",
                "the import receipt belongs to another fixture or document generation",
            );
        }
        return Err(report);
    }
    let layers = session.list_layers();
    let mut ids: Vec<(String, String)> = Vec::new();
    for r in &references {
        let matching: Vec<&FixtureImport> = receipt
            .imports
            .iter()
            .filter(|import| {
                import.name.as_deref() == Some(r.name.as_str())
                    && matches!(recipe.steps.get(import.step_index as usize),
                        Some(RecipeStep::Import { name: Some(name), .. }) if name == &r.name)
            })
            .collect();
        match matching.as_slice() {
            [import] if layers.iter().any(|layer| layer.id == import.layer_id) => {
                ids.push((r.name.clone(), import.layer_id.clone()));
            }
            [] | [_] => report.push(
                &r.path,
                "unresolved_reference",
                format!(
                    "fixture {} has no surviving layer from its named import {:?}; \
                     a matching display name cannot replace that import's actual layer",
                    recipe.id, r.name
                ),
            ),
            several => report.push(
                &r.path,
                "ambiguous_reference",
                format!(
                    "the receipt of fixture {} has {} import bindings named {:?}",
                    recipe.id,
                    several.len(),
                    r.name
                ),
            ),
        }
    }
    let id_of = |name: &str| {
        ids.iter()
            .find(|(n, _)| n == name)
            .map(|(_, id)| id.clone())
    };
    for (at, layer, fid) in selected_pairs(task) {
        let Some(id) = layer_ref(layer).and_then(id_of) else {
            continue;
        };
        let query = TableQuery {
            limit: 1,
            filter: Some(format!("rowid = {fid}")),
            ..Default::default()
        };
        let problem = match session.query_table(&id, &query) {
            Ok(page) if page.total == 1 => continue,
            Ok(_) => format!("{layer} has no feature with rowid {fid} (rowids count from 0)"),
            Err(e) => format!("cannot read the features of {layer}: {e}"),
        };
        report.push(format!("{at}/1"), "unresolved_reference", problem);
    }
    if !report.is_ok() {
        return Err(report);
    }
    let mut doc = task_json(task);
    map_strings(&mut doc, &mut String::new(), &mut |at, s| {
        let name = layer_ref(s)?;
        if reference_allowed(at) {
            id_of(name)
        } else {
            None
        }
    });
    serde_json::from_value(doc).map_err(|e| {
        let mut report = ValidationReport::default();
        report.push("", "schema", e.to_string());
        report
    })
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
/// generation. The package is written into a `.carto-fixture-*` staging
/// directory beside `out`, then swapped in whole (`renameatx_np`
/// `RENAME_SWAP` over an existing package, a rename otherwise), so a failed
/// generation leaves an existing package at `out` byte-for-byte unchanged
/// and no staging directory behind. Any other existing path is refused.
/// A missing parent directory of `out` is created. The recipe is validated
/// first.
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
    let mut imports = Vec::new();
    for (i, step) in recipe.steps.iter().enumerate().skip(1) {
        match step {
            RecipeStep::New { .. } => {
                return Err(SessionError::Other(format!(
                    "step {i}: only the first step is new"
                )));
            }
            RecipeStep::Import { path, name } => {
                let layer = session
                    .import_file(&root.join(path), name.as_deref())
                    .map_err(|e| step_error(i, e))?;
                imports.push(FixtureImport {
                    step_index: u32::try_from(i).unwrap_or(u32::MAX),
                    name: name.clone(),
                    layer_id: layer.id,
                });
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
    let replace = out.exists();
    if replace && !out.join("project.json").is_file() {
        return Err(SessionError::Other(format!(
            "{} exists and is not a package; refusing to replace it",
            out.display()
        )));
    }
    let write = |error| SessionError::Write {
        path: out.to_path_buf(),
        error,
    };
    let absolute = std::path::absolute(out).map_err(write)?;
    let (Some(parent), Some(file_name)) = (absolute.parent(), absolute.file_name()) else {
        return Err(SessionError::Other(format!(
            "{} names no package directory",
            out.display()
        )));
    };
    // A missing parent is created, as `Session::save_package` does.
    std::fs::create_dir_all(parent).map_err(write)?;
    // The new package is written beside `out` and swapped in whole, so a
    // failed generation leaves the old one as it was. The staging directory
    // (with the old package, after a swap) is removed when it drops.
    let staging = tempfile::Builder::new()
        .prefix(".carto-fixture-")
        .tempdir_in(parent)
        .map_err(write)?;
    let candidate = staging.path().join(file_name);
    session
        .save_package(&candidate)
        .map_err(|e| SessionError::Other(format!("saving {}: {e}", out.display())))?;
    fault::check(fault::Stage::Saved)?;
    if replace {
        fault::check(fault::Stage::Swap)?;
        package_io::exchange(&candidate, &absolute)?;
    } else {
        std::fs::rename(&candidate, &absolute).map_err(write)?;
    }
    let revision = session.revision();
    let document_id = session.document_id().to_string();
    drop(session);
    // Removes the old package; `out` is already the new one, so a failure
    // to clean up is no failure of the generation.
    drop(staging);
    Ok(FixtureReceipt {
        fixture_id: recipe.id.clone(),
        document_id,
        imports,
        package: out.display().to_string(),
        project_sha256: fixture_project_sha256(out)?,
        revision,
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

/// A test-only seam that fails fixture generation once the staging
/// directory holds a complete package, a point no input reaches on demand.
/// The fault is thread-local, so parallel tests do not see each other's.
mod fault {
    use crate::SessionError;

    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub(super) enum Stage {
        /// The new package is saved in the staging directory.
        Saved,
        /// The new package is about to be swapped with the existing one.
        Swap,
    }

    #[cfg(test)]
    thread_local! {
        pub(super) static AT: std::cell::Cell<Option<Stage>> =
            const { std::cell::Cell::new(None) };
    }

    #[cfg(test)]
    pub(super) fn check(stage: Stage) -> Result<(), SessionError> {
        if AT.with(|at| at.get()) == Some(stage) {
            return Err(SessionError::Other(format!("injected fault at {stage:?}")));
        }
        Ok(())
    }

    #[cfg(not(test))]
    #[inline(always)]
    pub(super) fn check(_: Stage) -> Result<(), SessionError> {
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use carto_core::eval::{
        ApprovalAnswer, Budgets, Expectation, Expected, ExpectedOutcome, Input, Provenance,
        ProvenanceKind,
    };

    use super::*;
    use crate::Bbox;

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
                require_finish: false,
                outcome: ExpectedOutcome::Completed,
                read_only: false,
                read_only_turns: vec![],
                required_skill_reads: vec![],
                prompt_checks: vec![],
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
    fn read_only_tasks_require_attributed_actual_inspection_evidence() {
        let (dir, sha) = root();
        let mut task = task(&sha);
        task.expected.read_only = true;
        assert!(
            codes(&validate_task(&task, dir.path()))
                .contains(&("/expected/assertions", "verified_read_required"))
        );
        let assertion = |turn_index| Assertion::VerifiedTool {
            operation_id: "layer.tree.list".into(),
            turn_index,
            arguments_subset: json!({}),
            require_delivery: false,
            pointer: "".into(),
            expect: Expectation::Count { count: 0 },
        };
        task.expected.assertions = vec![assertion(None)];
        assert!(validate_task(&task, dir.path()).is_ok());
        task.turns.push(Turn::Prompt {
            text: "Read the layers again.".into(),
        });
        let report = validate_task(&task, dir.path());
        assert!(
            report
                .problems
                .iter()
                .any(|problem| problem.code == "verified_turn_required")
        );
        assert!(
            report
                .problems
                .iter()
                .any(|problem| problem.code == "tool_turn")
        );
        task.expected.assertions = vec![assertion(Some(0)), assertion(Some(1))];
        task.expected.read_only_turns = vec![0, 1];
        assert!(validate_task(&task, dir.path()).is_ok());
        // The first prompt can be a clarification; the task explicitly says
        // the answer prompt is the one that requests an actual read.
        task.expected.read_only_turns = vec![1];
        task.expected.assertions = vec![assertion(Some(1))];
        assert!(validate_task(&task, dir.path()).is_ok());
        task.preconditions = vec![assertion(Some(0))];
        assert!(
            validate_task(&task, dir.path())
                .problems
                .iter()
                .any(|problem| problem.code == "tool_precondition")
        );
        task.preconditions.clear();
        task.expected.assertions = vec![Assertion::VerifiedTool {
            arguments_subset: json!(["wrong"]),
            require_delivery: false,
            operation_id: "layer.tree.list".into(),
            turn_index: Some(100),
            pointer: "bad~pointer".into(),
            expect: Expectation::Count { count: 0 },
        }];
        let report = validate_task(&task, dir.path());
        for code in [
            "invalid_arguments",
            "pointer",
            "tool_turn",
            "verified_turn_required",
        ] {
            assert!(
                report.problems.iter().any(|problem| problem.code == code),
                "{code}: {report:?}"
            );
        }
    }

    #[test]
    fn verified_tool_subsets_and_expectations_resolve_fixture_layer_references() {
        let (dir, sha) = root();
        let mut task = task(&sha);
        task.expected.assertions = vec![Assertion::VerifiedTool {
            operation_id: "layer.style.get".into(),
            turn_index: Some(0),
            arguments_subset: json!({"layer_id":"$layer:Countries"}),
            require_delivery: false,
            pointer: "/0/id".into(),
            expect: Expectation::Equals {
                value: json!("$layer:Countries"),
            },
        }];
        let references = task_references(&task);
        assert_eq!(references.len(), 2);
        assert_eq!(
            references[0].path,
            "/expected/assertions/0/arguments_subset/layer_id"
        );
        assert_eq!(
            references[1].path,
            "/expected/assertions/0/expect/equals/value"
        );
        assert!(
            !validate_task(&task, dir.path())
                .problems
                .iter()
                .any(|problem| problem.code == "layer_ref")
        );
    }

    #[test]
    fn unknown_pending_and_action_ids_are_actionable() {
        let (dir, sha) = root();
        let mut t = task(&sha);
        t.expected.assertions = vec![
            engine("layer.tree.lst", ""),
            engine("agent.history.list", ""),
            engine("layer.opacity.set", ""),
        ];
        // #318 implemented the last unavailable inspection
        // (terrain.source_conflict.list); a pending-adapter inspection is
        // unavailable the same way.
        t.preconditions = vec![engine("agent.history.list", "")];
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
        assert!(m(0).contains("#404"), "{}", m(0));
        assert!(m(1).contains("carto capability list"), "{}", m(1));
        assert!(m(2).contains("#404"), "{}", m(2));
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
            // Staged by the policy: valid.
            Turn::Approval {
                scope: "layer.lock.set".into(),
                answer: ApprovalAnswer::Approve,
                arguments_subset: json!({"locked": true}),
            },
            // Reversible edits run without an approval turn.
            Turn::Approval {
                scope: "layer.opacity.set".into(),
                answer: ApprovalAnswer::Approve,
                arguments_subset: Value::Null,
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
                ("/turns/2/arguments/layer_id", "invalid_arguments"),
                ("/turns/2/arguments/opacity", "invalid_arguments"),
                ("/turns/4/scope", "approval_scope"),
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
                operation_id: "layer.opacity.set".into(),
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
                ("/steps/1/arguments/layer_id", "invalid_arguments"),
                ("/steps/1/arguments/opacity", "invalid_arguments"),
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

    fn one_turn(sha: &str, turn: Turn) -> EvalTask {
        let mut t = task(sha);
        t.turns = vec![turn];
        t
    }

    fn approval(scope: &str) -> Turn {
        Turn::Approval {
            scope: scope.into(),
            answer: ApprovalAnswer::Approve,
            arguments_subset: Value::Null,
        }
    }

    #[test]
    fn approval_scopes_follow_the_policy() {
        let (dir, sha) = root();
        let check = |scope: &str| validate_task(&one_turn(&sha, approval(scope)), dir.path());
        for scope in [
            "layer.lock.set",
            "agent.eval_fixture.run",
            "layer.tree.remove",
            "document.package.open",
        ] {
            let report = check(scope);
            assert!(report.is_ok(), "{scope}: {report:?}");
        }
        for (scope, says) in [
            ("agent.history.export", "pending-adapter"),
            ("layer.opacity.set", "runs without approval"),
            ("host.document.open", "host-only"),
            ("capability.registry.run", "name the row it dispatches"),
            ("layer.tree.list", "runs without approval"),
        ] {
            let report = check(scope);
            assert_eq!(
                codes(&report),
                [("/turns/0/scope", "approval_scope")],
                "{scope}"
            );
            let message = &report.problems[0].message;
            assert!(message.contains(scope), "{message}");
            assert!(message.contains(says), "{scope}: {message}");
        }
        assert!(
            check("layer.tree.list").problems[0]
                .message
                .contains("is inspect")
        );
        // The policy is the single source: every row validates as a scope
        // exactly when it is implemented and the policy stages it.
        for row in capabilities::manifest() {
            let staged = matches!(row.availability, Availability::Implemented)
                && matches!(policy::rule_for(row), Rule::Approve { .. });
            let report = check(row.id);
            assert_eq!(report.is_ok(), staged, "{}: {report:?}", row.id);
            if !staged {
                assert_eq!(codes(&report), [("/turns/0/scope", "approval_scope")]);
                assert!(report.problems[0].message.contains(row.id));
            }
        }
    }

    fn host_record(view_extent: Option<Bbox>, canvas_size: Option<[u32; 2]>) -> HostContextRecord {
        HostContextRecord {
            document_id: None,
            revision: None,
            selected_layer_ids: vec!["layer-a".into()],
            selected_feature_ids: vec![("layer-a".into(), 7)],
            selected_label_ids: vec![("layer-a".into(), 9)],
            view_extent,
            canvas_size,
        }
    }

    #[test]
    fn a_validated_host_context_turn_converts() {
        let (dir, sha) = root();
        let extent = Bbox::new(-10.0, -5.0, 10.0, 5.0);
        let record = host_record(Some(extent), Some([800, 600]));
        let turn = Turn::HostContext {
            context: record.clone(),
        };
        assert!(validate_task(&one_turn(&sha, turn), dir.path()).is_ok());
        let mut session = Session::new("x");
        let document_id = session.document_id().to_string();
        let hc = host_context_from_record(&record, &document_id, session.revision()).unwrap();
        let mut expected = serde_json::to_value(&record).unwrap();
        expected["document_id"] = json!(document_id);
        expected["revision"] = json!(session.revision());
        assert_eq!(serde_json::to_value(&hc).unwrap(), expected);
        session.set_host_context(hc.clone()).unwrap();
        // Accepted as the session's own; the selection names no layer of
        // this empty project, so the session drops it as stale.
        let pushed = session.host_context().unwrap();
        assert_eq!(
            (&pushed.document_id, pushed.view_extent, pushed.canvas_size),
            (&document_id, extent, (800, 600))
        );
        // A record that names its own revision validates, keeps it, and the
        // session accepts it (the host's read revision is not checked).
        let revised = HostContextRecord {
            revision: Some(41),
            ..record.clone()
        };
        let turn = Turn::HostContext {
            context: revised.clone(),
        };
        assert!(validate_task(&one_turn(&sha, turn), dir.path()).is_ok());
        let hc = host_context_from_record(&revised, &document_id, session.revision()).unwrap();
        assert_eq!(hc.revision, 41);
        session.set_host_context(hc).unwrap();
        assert_eq!(session.host_context().unwrap().revision, 41);
        // A record that names a document id can match no generated fixture,
        // so validation refuses it rather than let the session refuse it at
        // run time. The pure conversion still keeps the record's id, which
        // the session then refuses as another document's.
        let named = HostContextRecord {
            document_id: Some("other".into()),
            ..revised.clone()
        };
        let turn = Turn::HostContext {
            context: named.clone(),
        };
        let report = validate_task(&one_turn(&sha, turn), dir.path());
        assert_eq!(codes(&report), [("/turns/0/context/document_id", "schema")]);
        let hc = host_context_from_record(&named, &document_id, session.revision()).unwrap();
        assert_eq!((hc.document_id.as_str(), hc.revision), ("other", 41));
        assert!(session.set_host_context(hc).is_err());

        // A missing or degenerate extent, or a missing canvas, is refused
        // by validation and by the conversion alike.
        let degenerate = Bbox {
            max_x: extent.min_x,
            ..extent
        };
        let infinite = Bbox {
            max_y: f64::INFINITY,
            ..extent
        };
        let nan = Bbox {
            min_x: f64::NAN,
            ..extent
        };
        for (record, path) in [
            (host_record(None, Some([800, 600])), "view_extent"),
            (
                host_record(Some(degenerate), Some([800, 600])),
                "view_extent",
            ),
            (host_record(Some(infinite), Some([800, 600])), "view_extent"),
            (host_record(Some(nan), Some([800, 600])), "view_extent"),
            (host_record(Some(extent), None), "canvas_size"),
            (host_record(Some(extent), Some([0, 600])), "canvas_size"),
        ] {
            let turn = Turn::HostContext {
                context: record.clone(),
            };
            let report = validate_task(&one_turn(&sha, turn), dir.path());
            let at = format!("/turns/0/context/{path}");
            assert_eq!(codes(&report), [(at.as_str(), "schema")], "{record:?}");
            let report = host_context_from_record(&record, "doc", 0).unwrap_err();
            let at = format!("/{path}");
            assert_eq!(codes(&report), [(at.as_str(), "schema")], "{record:?}");
        }
    }

    fn staging_dirs(dir: &Path) -> Vec<String> {
        std::fs::read_dir(dir)
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .filter(|n| n.starts_with(".carto-fixture-"))
            .collect()
    }

    /// Every file under `dir`, by relative path, with its bytes.
    fn tree_bytes(dir: &Path) -> Vec<(PathBuf, Vec<u8>)> {
        fn walk(base: &Path, dir: &Path, into: &mut Vec<(PathBuf, Vec<u8>)>) {
            for entry in std::fs::read_dir(dir).unwrap() {
                let path = entry.unwrap().path();
                if path.is_dir() {
                    walk(base, &path, into);
                } else {
                    let rel = path.strip_prefix(base).unwrap().to_path_buf();
                    into.push((rel, std::fs::read(&path).unwrap()));
                }
            }
        }
        let mut files = Vec::new();
        walk(dir, dir, &mut files);
        files.sort();
        files
    }

    /// Runs `f` with the fixture fault seam set to `stage` on this thread.
    fn with_fault<T>(stage: fault::Stage, f: impl FnOnce() -> T) -> T {
        fault::AT.with(|at| at.set(Some(stage)));
        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(f));
        fault::AT.with(|at| at.set(None));
        result.unwrap_or_else(|p| std::panic::resume_unwind(p))
    }

    #[test]
    fn a_failure_after_staging_keeps_the_existing_package() {
        let (dir, _) = root();
        let r = square_recipe(dir.path());
        let parent = tempfile::tempdir().unwrap();
        let out = parent.path().join("square.bcarto");
        generate_fixture(&r, dir.path(), &out).unwrap();
        let before = tree_bytes(&out);
        assert!(before.iter().any(|(p, _)| p == Path::new("project.json")));
        let mut other = r.clone();
        other.steps[0] = RecipeStep::New {
            name: "Other".into(),
            crs: Some("EPSG:8857".into()),
        };

        // A complete new package sits in the staging directory when each
        // fault fires: after the save, and just before the swap.
        for stage in [fault::Stage::Saved, fault::Stage::Swap] {
            let err = with_fault(stage, || generate_fixture(&other, dir.path(), &out)).unwrap_err();
            assert!(err.to_string().contains("injected fault"), "{err}");
            assert_eq!(tree_bytes(&out), before, "{stage:?}");
            assert!(staging_dirs(parent.path()).is_empty(), "{stage:?}");
            assert_eq!(Session::open_package(&out).unwrap().list_layers().len(), 1);
        }
        // Without a fault the same recipe replaces the package whole.
        generate_fixture(&other, dir.path(), &out).unwrap();
        assert_ne!(tree_bytes(&out), before);
        assert!(staging_dirs(parent.path()).is_empty());

        // A real `Session::save_package` failure inside the staging
        // directory: a package name too long for the file system (the
        // staging directory itself is created, the save's final rename
        // fails with ENAMETOOLONG).
        let long = parent.path().join(format!("{}.bcarto", "a".repeat(250)));
        let err = generate_fixture(&r, dir.path(), &long).unwrap_err();
        assert!(err.to_string().contains("saving"), "{err}");
        assert!(staging_dirs(parent.path()).is_empty());
        let names: Vec<_> = std::fs::read_dir(parent.path())
            .unwrap()
            .map(|e| e.unwrap().file_name())
            .collect();
        assert_eq!(names, [std::ffi::OsString::from("square.bcarto")]);
    }

    #[test]
    fn generate_fixture_creates_a_missing_parent() {
        let (dir, _) = root();
        let r = square_recipe(dir.path());
        let parent = tempfile::tempdir().unwrap();
        let out = parent.path().join("new/deeper/square.bcarto");
        let receipt = generate_fixture(&r, dir.path(), &out).unwrap();
        assert!(out.join("project.json").is_file());
        assert_eq!(
            receipt.project_sha256,
            fixture_project_sha256(&out).unwrap()
        );
        assert!(staging_dirs(&parent.path().join("new/deeper")).is_empty());
    }

    #[test]
    fn a_failed_generation_before_staging_keeps_the_existing_package() {
        use std::os::unix::fs::PermissionsExt;
        let (dir, _) = root();
        let r = square_recipe(dir.path());
        let parent = tempfile::tempdir().unwrap();
        let out = parent.path().join("square.bcarto");
        generate_fixture(&r, dir.path(), &out).unwrap();
        let project = std::fs::read(out.join("project.json")).unwrap();
        assert!(staging_dirs(parent.path()).is_empty());

        // (a) A failing step over an existing package.
        let mut failing = r.clone();
        failing.steps[2] = RecipeStep::Invoke {
            operation_id: "document.revision.check".into(),
            arguments: json!({"expected_revision": 0}),
        };
        let err = generate_fixture(&failing, dir.path(), &out).unwrap_err();
        assert!(err.to_string().contains("stale_revision"), "{err}");
        assert_eq!(std::fs::read(out.join("project.json")).unwrap(), project);
        assert!(staging_dirs(parent.path()).is_empty());

        // (b) No staging directory can be made beside the package (a
        // read-only directory): the old `remove_dir_all` would have emptied
        // `out` here. Root writes anyway, so the case needs a user.
        if unsafe { libc::geteuid() } != 0 {
            let mut other = r.clone();
            other.steps[0] = RecipeStep::New {
                name: "Other".into(),
                crs: Some("EPSG:8857".into()),
            };
            let set = |mode| {
                std::fs::set_permissions(parent.path(), std::fs::Permissions::from_mode(mode))
                    .unwrap()
            };
            set(0o555);
            let result = generate_fixture(&other, dir.path(), &out);
            set(0o755);
            assert!(result.is_err(), "{result:?}");
            assert_eq!(std::fs::read(out.join("project.json")).unwrap(), project);
            let reopened = Session::open_package(&out).unwrap();
            assert_eq!(reopened.list_layers().len(), 1);
            assert!(staging_dirs(parent.path()).is_empty());
            // Writable again, the same recipe replaces it whole.
            generate_fixture(&other, dir.path(), &out).unwrap();
            assert_ne!(std::fs::read(out.join("project.json")).unwrap(), project);
            assert!(staging_dirs(parent.path()).is_empty());
        }

        // (c) A parent that is a regular file.
        let file = parent.path().join("plain");
        std::fs::write(&file, b"x").unwrap();
        let inside = file.join("square.bcarto");
        assert!(generate_fixture(&r, dir.path(), &inside).is_err());
        assert_eq!(std::fs::read(&file).unwrap(), b"x");
        assert!(staging_dirs(parent.path()).is_empty());
    }

    const SQUARE: &str = "$layer:Square";

    /// A task naming `$layer:Square` at every place a reference may stand.
    fn referencing_task(sha: &str, feature: i64) -> EvalTask {
        let mut t = task(sha);
        t.fixture = "square".into();
        t.preconditions = vec![Assertion::Engine {
            operation_id: "document.revision.get".into(),
            arguments: json!({"layer_id": SQUARE}),
            pointer: "".into(),
            expect: Expectation::Exists { exists: true },
        }];
        t.turns = vec![
            Turn::HostContext {
                context: HostContextRecord {
                    document_id: None,
                    revision: None,
                    selected_layer_ids: vec![SQUARE.into()],
                    selected_feature_ids: vec![(SQUARE.into(), feature)],
                    selected_label_ids: vec![(SQUARE.into(), 0)],
                    view_extent: Some(Bbox::new(-1.0, -1.0, 2.0, 2.0)),
                    canvas_size: Some([800, 600]),
                },
            },
            Turn::Approval {
                scope: "layer.lock.set".into(),
                answer: ApprovalAnswer::Approve,
                arguments_subset: json!({"layer_id": SQUARE, "locked": true}),
            },
        ];
        t.expected.assertions = vec![Assertion::Engine {
            operation_id: "layer.tree.list".into(),
            arguments: json!({}),
            pointer: "/0/id".into(),
            expect: Expectation::Equals {
                value: json!(SQUARE),
            },
        }];
        t
    }

    #[test]
    fn layer_references_are_found_at_their_pointers() {
        let (_dir, sha) = root();
        let mut t = referencing_task(&sha, 0);
        t.turns.push(Turn::Manual {
            operation_id: "layer.opacity.set".into(),
            arguments: json!({"layer_id": SQUARE, "nested": [{"a/b": SQUARE}]}),
        });
        // Not a place a layer id stands: reported, never listed.
        t.title = SQUARE.into();
        let paths: Vec<(String, String)> = task_references(&t)
            .into_iter()
            .map(|r| (r.path, r.name))
            .collect();
        let expected = [
            "/preconditions/0/arguments/layer_id",
            "/turns/0/context/selected_layer_ids/0",
            "/turns/0/context/selected_feature_ids/0/0",
            "/turns/0/context/selected_label_ids/0/0",
            "/turns/1/arguments_subset/layer_id",
            "/turns/2/arguments/layer_id",
            "/turns/2/arguments/nested/0/a~1b",
            "/expected/assertions/0/expect/equals/value",
        ];
        assert_eq!(
            paths,
            expected
                .iter()
                .map(|p| (p.to_string(), "Square".to_string()))
                .collect::<Vec<_>>()
        );
        let report = reference_form_problems(&t);
        assert_eq!(codes(&report), [("/title", "layer_ref")]);
        for p in expected {
            assert!(reference_allowed(p), "{p}");
        }
        for p in [
            "/title",
            "/turns/0/text",
            "/turns/0/context/selected_feature_ids/0/1",
            "/turns/0/context/document_id",
            "/turns/x/arguments",
            "/inputs/0/path",
            "/provenance/reference",
            "/expected/assertions/0/pointer",
        ] {
            assert!(!reference_allowed(p), "{p}");
        }
        assert_eq!(layer_ref("$layer:A b"), Some("A b"));
        assert_eq!(layer_ref("$layer:"), Some(""));
        assert_eq!(layer_ref("layer:A"), None);
    }

    #[test]
    fn references_validate_against_the_recipe() {
        let (dir, sha) = root();
        std::fs::write(dir.path().join("evals/fixtures/square.fixture.yaml"), "").unwrap();
        let r = square_recipe(dir.path());
        // The placeholder lets the manifest's UUID pattern pass: no
        // invalid_arguments for `$layer:Square` as a layer_id.
        let t = referencing_task(&sha, 0);
        let report = validate_task(&t, dir.path());
        assert!(report.is_ok(), "{report:?}");
        assert!(validate_task_references(&t, &r).is_ok());
        assert!(is_uuid(PLACEHOLDER_LAYER_ID));
        // A real non-UUID is still refused, at the same path as before.
        let mut bad = t.clone();
        bad.preconditions[0] = Assertion::Engine {
            operation_id: "document.revision.get".into(),
            arguments: json!({"layer_id": "Square"}),
            pointer: "".into(),
            expect: Expectation::Exists { exists: true },
        };
        assert_eq!(
            codes(&validate_task(&bad, dir.path())),
            [("/preconditions/0/arguments/layer_id", "invalid_arguments")]
        );

        // Unresolved (case-sensitive), with the recipe's names listed.
        let mut t = referencing_task(&sha, 0);
        let context = |t: &mut EvalTask| match &mut t.turns[0] {
            Turn::HostContext { context } => context.clone(),
            _ => unreachable!(),
        };
        let set = |t: &mut EvalTask, c: HostContextRecord| {
            t.turns[0] = Turn::HostContext { context: c };
        };
        let mut c = context(&mut t);
        c.selected_layer_ids = vec!["$layer:square".into()];
        set(&mut t, c);
        let report = validate_task_references(&t, &r);
        assert_eq!(
            codes(&report),
            [(
                "/turns/0/context/selected_layer_ids/0",
                "unresolved_reference"
            )]
        );
        assert!(
            report.problems[0].message.contains("\"Square\""),
            "{report:?}"
        );

        // Empty names and negative rowids are layer_ref, from validate_task.
        let mut c = context(&mut t);
        c.selected_layer_ids = vec!["$layer:".into()];
        c.selected_feature_ids = vec![(SQUARE.into(), -1)];
        c.selected_label_ids = vec![("not-a-reference".into(), -1)];
        set(&mut t, c);
        let report = validate_task(&t, dir.path());
        assert_eq!(
            codes(&report),
            [
                ("/turns/0/context/selected_layer_ids/0", "layer_ref"),
                ("/turns/0/context/selected_feature_ids/0/1", "layer_ref"),
            ]
        );
        assert!(validate_task_references(&t, &r).is_ok());

        // Two import steps of one name: the recipe and the reference are
        // both ambiguous.
        let mut twice = r.clone();
        twice.steps.insert(2, r.steps[1].clone());
        let report = validate_fixture_recipe(&twice, dir.path());
        assert_eq!(
            codes(&report)
                .into_iter()
                .filter(|(_, c)| *c != "fixture_hash")
                .collect::<Vec<_>>(),
            [("/steps/2/name", "ambiguous_reference")]
        );
        let t = referencing_task(&sha, 0);
        let report = validate_task_references(&t, &twice);
        assert_eq!(report.problems.len(), task_references(&t).len());
        assert!(
            report
                .problems
                .iter()
                .all(|p| p.code == "ambiguous_reference")
        );
        // An unnamed import cannot be referenced.
        let mut unnamed = r.clone();
        unnamed.steps[1] = RecipeStep::Import {
            path: "testdata/square.geojson".into(),
            name: None,
        };
        let report = validate_task_references(&t, &unnamed);
        assert!(
            report
                .problems
                .iter()
                .all(|p| p.code == "unresolved_reference"
                    && p.message.contains("no named import step")),
            "{report:?}"
        );

        // A manual turn may reference a layer too; newly implemented
        // shared edit rows validate with the same fixture reference.
        let mut t = referencing_task(&sha, 0);
        t.turns = vec![Turn::Manual {
            operation_id: "layer.lock.set".into(),
            arguments: json!({"layer_id": SQUARE, "locked": true}),
        }];
        assert!(validate_task(&t, dir.path()).is_ok());
        t.turns = vec![Turn::Manual {
            operation_id: "layer.opacity.set".into(),
            arguments: json!({"layer_id": SQUARE, "opacity": 0.5}),
        }];
        assert!(validate_task(&t, dir.path()).is_ok());
        assert!(validate_task_references(&t, &r).is_ok());
    }

    #[test]
    fn resolve_task_substitutes_ids_and_checks_rowids() {
        let (dir, sha) = root();
        let r = square_recipe(dir.path());
        let out = tempfile::tempdir().unwrap();
        let package = out.path().join("square.bcarto");
        let receipt = generate_fixture(&r, dir.path(), &package).unwrap();
        let project = std::fs::read(package.join("project.json")).unwrap();
        let id = Session::open_package(&package).unwrap().list_layers()[0]
            .id
            .clone();

        let t = referencing_task(&sha, 0);
        let resolved = resolve_task(&t, &r, &package, &receipt).unwrap();
        assert!(task_references(&resolved).is_empty());
        let doc = serde_json::to_value(&resolved).unwrap();
        for r in task_references(&t) {
            assert_eq!(doc.pointer(&r.path).unwrap(), &json!(id), "{}", r.path);
        }
        // Everything else is as it was.
        let mut back = doc.clone();
        map_strings(&mut back, &mut String::new(), &mut |_, s| {
            (s == id).then(|| SQUARE.to_string())
        });
        assert_eq!(back, serde_json::to_value(&t).unwrap());
        // The resolved host context converts and the session keeps the
        // selection: the layer and its feature exist.
        let Turn::HostContext { context } = &resolved.turns[0] else {
            unreachable!()
        };
        let mut session = Session::open_package(&package).unwrap();
        let hc = host_context_from_record(
            context,
            &session.document_id().to_string(),
            session.revision(),
        )
        .unwrap();
        session.set_host_context(hc).unwrap();
        let kept = session.host_context().unwrap();
        assert_eq!(kept.selected_layer_ids, std::slice::from_ref(&id));
        assert_eq!(kept.selected_feature_ids, [(id.clone(), 0)]);
        // Resolution changed nothing in the package.
        assert_eq!(
            std::fs::read(package.join("project.json")).unwrap(),
            project
        );

        // A rowid the layer has no row of.
        let report = resolve_task(&referencing_task(&sha, 7), &r, &package, &receipt).unwrap_err();
        assert_eq!(
            codes(&report),
            [(
                "/turns/0/context/selected_feature_ids/0/1",
                "unresolved_reference"
            )]
        );
        // Static problems come first, and the package is not read.
        let mut t = referencing_task(&sha, 0);
        t.title = SQUARE.into();
        let report = resolve_task(&t, &r, Path::new("/nonexistent"), &receipt).unwrap_err();
        assert_eq!(codes(&report), [("/title", "layer_ref")]);
        // A task without references needs no package.
        let plain = task(&sha);
        assert_eq!(
            resolve_task(&plain, &r, Path::new("/nonexistent"), &receipt).unwrap(),
            plain
        );

        // A later import with the same display name cannot change the binding.
        let mut session = Session::open_package(&package).unwrap();
        session
            .import_file(&dir.path().join("testdata/square.geojson"), Some("Square"))
            .unwrap();
        let twice = out.path().join("twice.bcarto");
        session.save_package(&twice).unwrap();
        let t = referencing_task(&sha, 0);
        assert_eq!(resolve_task(&t, &r, &twice, &receipt).unwrap(), resolved);
        // A layer created by the actual invoke path, with the old import name,
        // cannot impersonate the imported ID after the original is renamed.
        let mut session = Session::open_package(&package).unwrap();
        session.rename_layer(&id, "Renamed").unwrap();
        let grouped = session.invoke(InvokeRequest::new(
            "layer.tree.group",
            json!({"layer_ids":[id],"name":"Square"}),
        ));
        assert!(matches!(grouped, Outcome::Success { .. }), "{grouped:?}");
        let renamed = out.path().join("renamed.bcarto");
        session.save_package(&renamed).unwrap();
        assert_eq!(resolve_task(&t, &r, &renamed, &receipt).unwrap(), resolved);
        session.remove_layer(&id).unwrap();
        let removed = out.path().join("removed.bcarto");
        session.save_package(&removed).unwrap();
        let report = resolve_task(&t, &r, &removed, &receipt).unwrap_err();
        assert_eq!(
            codes(&report)[0],
            (
                "/preconditions/0/arguments/layer_id",
                "unresolved_reference"
            )
        );
        // A fresh generation has the same normalized project hash, but its
        // different actual document/import IDs cannot reuse an earlier receipt.
        let fresh = out.path().join("fresh.bcarto");
        let fresh_receipt = generate_fixture(&r, dir.path(), &fresh).unwrap();
        assert_eq!(fresh_receipt.project_sha256, receipt.project_sha256);
        assert_ne!(fresh_receipt.document_id, receipt.document_id);
        let report = resolve_task(&t, &r, &fresh, &receipt).unwrap_err();
        assert!(
            report
                .problems
                .iter()
                .all(|p| p.code == "unresolved_reference")
        );
        assert!(resolve_task(&t, &r, &fresh, &fresh_receipt).is_ok());
    }

    #[test]
    fn imported_feature_rowids_keep_input_order_after_package_save_and_reopen() {
        let (dir, _) = root();
        let r = square_recipe(dir.path());
        let names = ["Zulu first", "Alpha second", "Middle third"];
        let features: Vec<Value> = names
            .iter()
            .enumerate()
            .map(|(i, name)| {
                json!({"type":"Feature","properties":{"name":name},
                "geometry":{"type":"Point","coordinates":[i,0]}})
            })
            .collect();
        std::fs::write(
            dir.path().join("testdata/square.geojson"),
            json!({"type":"FeatureCollection","features":features}).to_string(),
        )
        .unwrap();
        let out = tempfile::tempdir().unwrap();
        let package = out.path().join("ordered.bcarto");
        let receipt = generate_fixture(&r, dir.path(), &package).unwrap();
        assert_eq!(receipt.imports.len(), 1);
        assert_eq!(receipt.imports[0].step_index, 1);
        assert_eq!(receipt.imports[0].name.as_deref(), Some("Square"));
        let session = Session::open_package(&package).unwrap();
        let page = session
            .query_table(&receipt.imports[0].layer_id, &TableQuery::default())
            .unwrap();
        assert_eq!(page.total, 3);
        let name_column = page
            .columns
            .iter()
            .position(|column| column.name == "name")
            .unwrap();
        for (rowid, (row, name)) in page.rows.iter().zip(names).enumerate() {
            assert_eq!(row.feature_id, rowid as i64);
            assert_eq!(row.cells[name_column], crate::CellValue::Text(name.into()));
        }
        assert_eq!(page.rows.len(), 3);
    }

    /// Provenance extends the receipt without changing the frozen package hash.
    #[test]
    fn empty_recipe_hash_and_receipt_are_pinned() {
        let (dir, _) = root();
        let empty = FixtureRecipe {
            schema_version: 1,
            id: "empty".into(),
            package: "fixtures/empty.bcarto".into(),
            steps: vec![RecipeStep::New {
                name: "Empty".into(),
                crs: Some("EPSG:3857".into()),
            }],
            project_sha256: "833ef82cac4614f11908386e321a42c3e2a346a0576cd50d30fd3b29fcf59115"
                .into(),
        };
        let out = tempfile::tempdir().unwrap();
        let receipt =
            generate_fixture(&empty, dir.path(), &out.path().join("empty.bcarto")).unwrap();
        assert_eq!(receipt.project_sha256, empty.project_sha256);
        assert_eq!(receipt.steps, 1);
        let doc = serde_json::to_value(&receipt).unwrap();
        let mut keys: Vec<&str> = doc
            .as_object()
            .unwrap()
            .keys()
            .map(String::as_str)
            .collect();
        keys.sort_unstable();
        assert_eq!(
            keys,
            [
                "document_id",
                "fixture_id",
                "imports",
                "package",
                "project_sha256",
                "revision",
                "steps"
            ]
        );
        assert_eq!(receipt.fixture_id, "empty");
        assert!(receipt.imports.is_empty());
    }
    #[test]
    fn prompt_restrictions_require_unambiguous_known_ids_and_prompt_turns() {
        let (dir, sha) = root();
        let mut task = task(&sha);
        task.expected.required_skill_reads = serde_json::from_value(json!([
            {"turn_index":0, "identity":{"id":"export","version":"1","sha256":"a".repeat(64)}}
        ]))
        .unwrap();
        for checks in [
            json!([{"turn_index":0}]),
            json!([{"turn_index":1,"exact_skill_reads":true}]),
            json!([{"turn_index":0,"forbidden_skill_ids":["invented"]}]),
            json!([{"turn_index":0,"forbidden_skill_ids":["export"]}]),
            json!([{"turn_index":0,"forbidden_operations":["export.unknown.run"]}]),
            json!([{"turn_index":0,"forbidden_operations":["layer.name.set","layer.name.set"]}]),
            json!([{"turn_index":0,"inspect_only":true},{"turn_index":0,"exact_skill_reads":true}]),
        ] {
            task.expected.prompt_checks = serde_json::from_value(checks).unwrap();
            assert!(
                validate_task(&task, dir.path())
                    .problems
                    .iter()
                    .any(|p| p.code == "prompt_check_invalid")
            );
        }
        task.expected.prompt_checks = serde_json::from_value(json!([
            {"turn_index":0,"forbidden_skill_ids":["style-labels"],"forbidden_operations":["layer.name.set"]}
        ])).unwrap();
        assert!(validate_task(&task, dir.path()).is_ok());
    }

    #[test]
    fn negative_reads_detect_unobserved_and_extra_receipts_without_fixing_order() {
        let (_, sha) = root();
        let mut task = task(&sha);
        task.turns.push(Turn::Prompt {
            text: "Next".into(),
        });
        let receipt = |index, id: &str| {
            json!({
                "key":format!("op:00000000-0000-4000-8000-000000000001:{index}"),
                "identity":{"id":id,"version":"1","sha256":sha},
                "turn_index":0,"observed_by_model":true,
                "result_delivery":{"status":"complete","native_result_bytes":100,
                    "limit_bytes":8192,"presented_bytes":100,"presented_sha256":sha}
            })
        };
        let first = receipt(1, "export");
        let second = receipt(2, "projection-selection");
        task.expected.required_skill_reads = serde_json::from_value(json!([
            {"turn_index":0, "identity":second["identity"]},
            {"turn_index":0, "identity":first["identity"]}
        ]))
        .unwrap();
        let check = serde_json::from_value(json!({
            "turn_index":0,"exact_skill_reads":true,"forbidden_skill_ids":["catalog-plans"]
        }))
        .unwrap();
        let score = |meta| skill_reads::check_prompt(&task, &check, &meta);
        assert_eq!(score(json!({})), "skill_read_invalid");
        assert_eq!(score(json!({"skill_reads":[]})), "passed");
        assert_eq!(score(json!({"skill_reads":[first,second]})), "passed");
        assert_eq!(
            score(json!({"skill_reads":[first,first]})),
            "skill_read_conflict"
        );
        assert_eq!(
            score(json!({"skill_reads":[first,receipt(3,"export")]})),
            "skill_read_unnecessary"
        );
        let mut forbidden = receipt(4, "catalog-plans");
        forbidden["observed_by_model"] = json!(false);
        assert_eq!(
            score(json!({"skill_reads":[forbidden]})),
            "skill_read_forbidden"
        );
        forbidden["turn_index"] = json!(1);
        assert_eq!(score(json!({"skill_reads":[forbidden]})), "passed");
        forbidden["turn_index"] = json!(2);
        assert_eq!(
            score(json!({"skill_reads":[forbidden]})),
            "skill_read_invalid"
        );
    }

    #[test]
    fn typed_outcome_references_and_skill_requirements_do_not_become_successful_reads() {
        let (dir, sha) = root();
        let mut task = task(&sha);
        task.expected.assertions = vec![Assertion::VerifiedOutcome {
            operation_id: "layer.opacity.set".into(),
            turn_index: Some(0),
            arguments_subset: json!({"layer_id":"$layer:Countries"}),
            require_delivery: false,
            pointer: "/reason_code".into(),
            expect: Expectation::Equals {
                value: json!("prerequisite.unlocked"),
            },
        }];
        assert_eq!(task_references(&task).len(), 1);
        assert!(validate_task(&task, dir.path()).is_ok());
        task.expected.read_only = true;
        assert!(
            validate_task(&task, dir.path())
                .problems
                .iter()
                .any(|p| p.code == "verified_read_required")
        );
        task.expected.read_only = false;
        task.preconditions = task.expected.assertions.clone();
        assert!(
            validate_task(&task, dir.path())
                .problems
                .iter()
                .any(|p| p.code == "tool_precondition")
        );
        task.preconditions.clear();
        let read = carto_core::eval::RequiredSkillRead {
            identity: carto_core::eval::EvalSkillIdentity {
                id: "projection-selection".into(),
                version: "1".into(),
                sha256: "a".repeat(64),
            },
            turn_index: 0,
            require_delivery: true,
        };
        task.expected.required_skill_reads = vec![read.clone()];
        assert!(validate_task(&task, dir.path()).is_ok());
        task.expected.required_skill_reads.push(read);
        assert!(
            validate_task(&task, dir.path())
                .problems
                .iter()
                .any(|p| p.code == "skill_read_invalid")
        );
        task.expected.required_skill_reads[0].turn_index = 99;
        task.expected.required_skill_reads[1].identity.id = "invented-skill".into();
        assert!(
            validate_task(&task, dir.path())
                .problems
                .iter()
                .filter(|p| p.code == "skill_read_invalid")
                .count()
                >= 2
        );
    }
}
