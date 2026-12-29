//! Agent eval tasks and fixture recipes (#498): the documents under
//! `evals/tasks/*.yaml` and `evals/fixtures/*.fixture.yaml`, as data.
//!
//! A task names a fixture project (by recipe id), the input files it reads
//! (with their checksums), scripted turns, and the assertions that decide
//! whether a run succeeded. Assertions are data, never code: an engine
//! assertion is a manifest inspection id with arguments, a JSON pointer into
//! its `success` result and an [`Expectation`]; a file assertion checks the
//! run's output directory; an image assertion renders through a named
//! inspection and scores the result with a perceptual metric
//! ([`ImageMetric`]) against a reference image.
//!
//! These types only describe the documents. `carto_session::eval` checks a
//! task against the capability manifest and the file system, and generates
//! fixture packages from recipes, and resolves a task's layer references
//! (`$layer:<name>`, #545) against a generated package; `carto eval
//! validate|fixture|check` is the CLI.
//! `schemas/eval-task.schema.json` and `schemas/eval-fixture.schema.json`
//! are generated from them ([`crate::schema`]). `evals/README.md` walks
//! through every field.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::geo::Bbox;

/// The version of the task and fixture recipe documents this build reads.
/// An incompatible change bumps it; a document of another version is
/// refused with the `schema_version` code, never guessed at.
pub const EVAL_TASK_SCHEMA_VERSION: u32 = 1;

/// One eval task: `evals/tasks/<id>.yaml`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct EvalTask {
    /// 1: `EVAL_TASK_SCHEMA_VERSION` of this build.
    pub schema_version: u32,
    /// The task's id, e.g. `001-import-and-style`: its file name without
    /// `.yaml`.
    pub id: String,
    /// One line saying what the task exercises.
    pub title: String,
    /// The manifest domain the task is about (an operation id's first
    /// segment): `layer`, `style`, `terrain`, …
    pub domain: String,
    /// The fixture recipe id: the run starts from the package
    /// `evals/fixtures/<fixture>.fixture.yaml` generates.
    pub fixture: String,
    /// Files the task reads, each pinned by checksum.
    #[serde(default)]
    pub inputs: Vec<Input>,
    /// Assertions that must hold on the fixture before the first turn.
    #[serde(default)]
    pub preconditions: Vec<Assertion>,
    /// What the user does, in order.
    pub turns: Vec<Turn>,
    /// How the run must end, and what must hold afterwards.
    pub expected: Expected,
    pub budgets: Budgets,
    /// Where the expected values come from.
    pub provenance: Provenance,
}

/// An input file of a task.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Input {
    /// Relative to the repository root, e.g.
    /// `testdata/natural-earth/ne_110m_admin_0_countries.geojson`.
    pub path: String,
    /// The file's SHA-256, lower-case hex.
    pub sha256: String,
}

/// One scripted step of the user's side of a run, in order.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "turn", rename_all = "snake_case", deny_unknown_fields)]
pub enum Turn {
    /// The user's message to the agent.
    Prompt { text: String },
    /// The app's selection and view change, pushed into the session as the
    /// host context (#323) before the next prompt.
    HostContext { context: HostContextRecord },
    /// The user changes the document through the app's own controls
    /// between model turns: applied by the harness through `invoke` with
    /// change origin `manual`. Any string in `arguments` may be a layer
    /// reference, `$layer:<name>` (see [`HostContextRecord`]).
    Manual {
        operation_id: String,
        arguments: Value,
    },
    /// The user's answer to an approval prompt (#322): it answers the first
    /// `needs_approval` outcome whose `scope` is this operation id (and
    /// whose arguments contain `arguments_subset`, when given).
    Approval {
        /// The operation id of the `needs_approval` outcome.
        scope: String,
        answer: ApprovalAnswer,
        /// Arguments the approved call must carry (a JSON object whose
        /// fields all appear, with equal values, in the call's arguments);
        /// `null` matches any. Its strings may be layer references,
        /// `$layer:<name>`.
        #[serde(default)]
        arguments_subset: Value,
    },
}

/// A host context (#323's `HostContext`) as a task scripts it. The runner
/// fills `document_id` and `revision` from the open session when they are
/// left out, converts it with `carto_session::eval::host_context_from_record`
/// and pushes the result with `Session::set_host_context`; the other fields
/// serialize exactly as #323's do. Validation requires `view_extent` and
/// `canvas_size` and refuses a `document_id` (a fixture's document id is new
/// each time it is generated, so the session would refuse any named one), so
/// a validated record always converts and is accepted.
///
/// A layer id here may be a layer reference (#545), `$layer:<name>`: the
/// layer the task's fixture recipe imports in its `import` step whose
/// `name` is `<name>` (verbatim, case-sensitive). The feature id beside a
/// reference in `selected_feature_ids` or `selected_label_ids` is the
/// imported table's `rowid`: 0-based, in the input file's row order, never
/// negative. `carto_session::eval::resolve_task` replaces every reference
/// with the generated package's layer id before the runner converts the
/// record.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct HostContextRecord {
    /// Left out in a task (validation refuses it): the runner fills the
    /// open session's.
    #[serde(default)]
    pub document_id: Option<String>,
    /// The project revision the host read its state at.
    #[serde(default)]
    pub revision: Option<u64>,
    #[serde(default)]
    pub selected_layer_ids: Vec<String>,
    /// `[layer_id, feature_id]` pairs; the layer id may be a reference
    /// `$layer:<name>`, whose feature id is the imported table's `rowid`.
    #[serde(default)]
    pub selected_feature_ids: Vec<(String, i64)>,
    /// `[layer_id, feature_id]` pairs of the labels' features, as
    /// `selected_feature_ids` (references included).
    #[serde(default)]
    pub selected_label_ids: Vec<(String, i64)>,
    /// The visible extent, in map CRS units. Required by validation
    /// (`carto eval validate`): finite, with `min_x < max_x` and
    /// `min_y < max_y`.
    #[serde(default)]
    pub view_extent: Option<Bbox>,
    /// `[width, height]` in points. Required by validation, both positive.
    #[serde(default)]
    pub canvas_size: Option<[u32; 2]>,
}

/// A scripted answer to an approval prompt.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum ApprovalAnswer {
    Approve,
    Deny,
}

fn default_true() -> bool {
    true
}

/// What must hold. Never code: saved state, an actual verified tool result,
/// a file, or an image and a metric.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "assert", rename_all = "snake_case", deny_unknown_fields)]
pub enum Assertion {
    /// The latest actual attempted operation's typed outcome, including refusal.
    /// This never substitutes for a successful inspection/result assertion.
    VerifiedOutcome {
        operation_id: String,
        #[serde(default)]
        turn_index: Option<u32>,
        #[serde(default)]
        arguments_subset: Value,
        pointer: String,
        #[serde(default)]
        require_delivery: bool,
        expect: Expectation,
    },
    /// An actual production-runner tool result, never a fresh inspection or
    /// generated prose. The latest matching call must have a verified successful
    /// resolution; its structured result is compared with the same typed rules
    /// as an engine assertion. Valid only after execution, not as a precondition.
    VerifiedTool {
        operation_id: String,
        /// Trusted script prompt index (0-based among all turns, not only
        /// prompts). Required in a multi-prompt read-only task.
        /// Legacy v1 artifacts have no attribution and cannot satisfy it.
        #[serde(default)]
        turn_index: Option<u32>,
        /// Top-level argument fields that must occur with equal JSON values in
        /// the actual call. Omitted/null matches any arguments; strings may be
        /// fixture layer references. Nested values compare exactly.
        #[serde(default)]
        arguments_subset: Value,
        /// RFC 6901 pointer into the actual successful result, not the outcome.
        pointer: String,
        /// Also require the complete bounded value to have been observed in the
        /// actual model transcript. Raw performed-read evidence stays available
        /// when false; neither setting establishes answer correctness.
        #[serde(default)]
        require_delivery: bool,
        expect: Expectation,
    },
    /// Engine state: run the inspection `operation_id` with `arguments` on
    /// the saved package and compare the value at `pointer` in its
    /// `success` result.
    Engine {
        /// An `implemented` inspection of the capability manifest.
        operation_id: String,
        /// The inspection's arguments; `null` or left out is `{}`. Its
        /// strings may be layer references, `$layer:<name>`.
        #[serde(default)]
        arguments: Value,
        /// A JSON pointer (RFC 6901) into the `success` result; `""` is the
        /// whole result.
        pointer: String,
        /// The expected value; its strings may be layer references, so a
        /// layer id can be asserted (`equals: {value: "$layer:Countries"}`).
        expect: Expectation,
    },
    /// A file the run wrote, relative to the run's output directory.
    File {
        path: String,
        /// `false` asserts that the file is absent.
        #[serde(default = "default_true")]
        exists: bool,
        /// The file's SHA-256, lower-case hex.
        #[serde(default)]
        sha256: Option<String>,
        #[serde(default)]
        min_bytes: Option<u64>,
    },
    /// A rendering: run the inspection `operation_id` (`render.png.render`
    /// once it is implemented) and score its image against `reference`.
    Image {
        operation_id: String,
        arguments: Value,
        /// The reference PNG, relative to `evals/`.
        reference: String,
        metric: ImageMetric,
        /// Pass when the score is at most this; in (0, 1].
        threshold: f64,
    },
}

/// The expected value at an engine assertion's pointer.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
pub enum Expectation {
    /// Equal JSON.
    Equals { value: Value },
    /// An array of this length (or an object with this many fields).
    Count { count: u64 },
    /// Whether the pointer resolves at all.
    Exists { exists: bool },
    /// A string containing `text`.
    Contains { text: String },
}

/// How an image assertion is scored.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum ImageMetric {
    /// `carto_testkit::golden::dssim` over unpremultiplied RGBA8 at the
    /// reference's size: 0 for identical images. The golden-image
    /// convention (`carto_testkit::golden::THRESHOLD`) is 0.02.
    Dssim,
}

/// How a run must end and what must hold afterwards.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Expected {
    pub outcome: ExpectedOutcome,
    /// Require an actual finish(done) on the final prompt, not completed prose.
    #[serde(default)]
    pub require_finish: bool,
    /// A query/inspection task whose success requires actual tool evidence.
    /// Corpus authors must mark read-only tasks; final fixture state alone does
    /// not prove that the agent read it. Existing mutation tasks default false.
    #[serde(default)]
    pub read_only: bool,
    /// Prompt indices whose requested reads need verified evidence. Mandatory
    /// for a multi-prompt read-only task, at most 128 distinct prompt turns.
    /// Clarification prompts need not be declared as requested reads. Corpus
    /// review must declare every requested query; prose is never guessed at.
    #[serde(default)]
    pub read_only_turns: Vec<u32>,
    /// Actual bundled-skill reads, separately correlated to their trusted prompt.
    #[serde(default)]
    pub required_skill_reads: Vec<RequiredSkillRead>,
    /// Optional restrictions on the skills and operations used for each prompt.
    #[serde(default)]
    pub prompt_checks: Vec<PromptCheck>,
    pub assertions: Vec<Assertion>,
}

/// Negative checks use the original prompt index, including across approvals.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct PromptCheck {
    pub turn_index: u32,
    /// Reject any read beyond this prompt's required identities, including repeats.
    #[serde(default)]
    pub exact_skill_reads: bool,
    /// Reject even an unobserved read of these IDs at any version.
    #[serde(default)]
    pub forbidden_skill_ids: Vec<String>,
    /// Reject attempts at these operations, including refused attempts.
    #[serde(default)]
    pub forbidden_operations: Vec<String>,
    /// Reject every operation outside the manifest's read-only inspection rows.
    #[serde(default)]
    pub inspect_only: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct EvalSkillIdentity {
    pub id: String,
    pub version: String,
    pub sha256: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct RequiredSkillRead {
    pub identity: EvalSkillIdentity,
    pub turn_index: u32,
    #[serde(default = "default_true")]
    pub require_delivery: bool,
}

/// The runner's terminal outcome kind (#329). `refused` and `unavailable`
/// tasks never count as successes in a pass rate.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum ExpectedOutcome {
    Completed,
    Clarification,
    Proposal,
    Refused,
    Unavailable,
}

/// A run's limits.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Budgets {
    /// Wall-clock seconds, positive.
    pub wall_seconds: u32,
    /// Tool calls, positive.
    pub tool_calls: u32,
    /// Argument repairs the runner may make; unlimited when left out.
    #[serde(default)]
    pub repairs: Option<u32>,
}

/// Where a task's expected values were established: deterministic
/// evidence, never a model's own output.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Provenance {
    pub established_by: ProvenanceKind,
    /// The conformance test's name, or the docs path of the CLI recipe.
    pub reference: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum ProvenanceKind {
    /// A conformance test of the capability registry.
    Conformance,
    /// A recorded `carto` command line recipe.
    CliRecipe,
}

/// How to generate a fixture package: `evals/fixtures/<id>.fixture.yaml`.
/// Tasks name the layers it imports by the `import` steps' names
/// (`$layer:<name>`), never by id: each generation draws new ids.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct FixtureRecipe {
    /// 1: `EVAL_TASK_SCHEMA_VERSION` of this build.
    pub schema_version: u32,
    /// What tasks name in `fixture`.
    pub id: String,
    /// The generated package, relative to `evals/`: `fixtures/<id>.bcarto`.
    pub package: String,
    /// Run in order on a new session; the first is `new`.
    pub steps: Vec<RecipeStep>,
    /// The recorded hash of the generated package's `project.json` without
    /// its identity fields (lower-case hex SHA-256); `carto eval fixture
    /// --check` fails when a regeneration differs.
    pub project_sha256: String,
}

/// One step of a fixture recipe.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "op", rename_all = "snake_case", deny_unknown_fields)]
pub enum RecipeStep {
    /// Start the project: its name, and its map CRS (`EPSG:3857` when left
    /// out).
    New {
        name: String,
        #[serde(default)]
        crs: Option<String>,
    },
    /// Import a file, relative to the repository root. A named import is
    /// what a task's layer reference `$layer:<name>` names; two import steps
    /// of one recipe never share a name.
    Import {
        path: String,
        #[serde(default)]
        name: Option<String>,
    },
    /// Run an `implemented` manifest operation.
    Invoke {
        operation_id: String,
        #[serde(default)]
        arguments: Value,
    },
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    /// A task using every turn, assertion and expectation variant.
    fn every_variant() -> Value {
        json!({
            "schema_version": 1,
            "id": "999-everything",
            "title": "Every variant",
            "domain": "layer",
            "fixture": "empty",
            "inputs": [{"path": "testdata/x.geojson", "sha256": "00".repeat(32)}],
            "preconditions": [
                {"assert": "engine", "operation_id": "layer.tree.list", "pointer": "",
                 "expect": {"count": {"count": 0}}}
            ],
            "turns": [
                {"turn": "prompt", "text": "Import the file."},
                {"turn": "host_context", "context": {
                    "selected_layer_ids": ["0b6f1c3e-6f4e-4c55-9d43-2a1c7b1f8e10"],
                    "selected_feature_ids": [["0b6f1c3e-6f4e-4c55-9d43-2a1c7b1f8e10", 3]],
                    "selected_label_ids": [],
                    "view_extent": {"min_x": 0.0, "min_y": 0.0, "max_x": 1.0, "max_y": 1.0},
                    "canvas_size": [800, 600]
                }},
                {"turn": "manual", "operation_id": "layer.opacity.set",
                 "arguments": {"layer_id": "0b6f1c3e-6f4e-4c55-9d43-2a1c7b1f8e10", "opacity": 0.5}},
                {"turn": "approval", "scope": "export.map.export", "answer": "approve",
                 "arguments_subset": {"format": "png"}},
                {"turn": "approval", "scope": "layer.tree.remove", "answer": "deny"}
            ],
            "expected": {
                "outcome": "completed",
                "assertions": [
                    {"assert": "engine", "operation_id": "layer.tree.list", "arguments": {},
                     "pointer": "/0/kind", "expect": {"equals": {"value": "vector"}}},
                    {"assert": "engine", "operation_id": "layer.tree.list",
                     "pointer": "/0", "expect": {"exists": {"exists": true}}},
                    {"assert": "engine", "operation_id": "document.info.describe",
                     "pointer": "/name", "expect": {"contains": {"text": "Map"}}},
                    {"assert": "file", "path": "out.png", "min_bytes": 100},
                    {"assert": "file", "path": "gone.svg", "exists": false,
                     "sha256": "00".repeat(32)},
                    {"assert": "image", "operation_id": "render.png.render",
                     "arguments": {"width": 1200, "height": 800},
                     "reference": "golden/001.png", "metric": "dssim", "threshold": 0.02}
                ]
            },
            "budgets": {"wall_seconds": 120, "tool_calls": 20, "repairs": 2},
            "provenance": {"established_by": "conformance", "reference": "layer_tree_list_matches_session"}
        })
    }

    fn validator(schema: schemars::Schema) -> jsonschema::Validator {
        jsonschema::validator_for(&schema.to_value()).expect("the schema compiles")
    }

    fn errors(v: &jsonschema::Validator, doc: &Value) -> Vec<String> {
        v.iter_errors(doc)
            .map(|e| format!("{} at {}", e, e.instance_path()))
            .collect()
    }

    #[test]
    fn eval_task_with_every_variant_round_trips_and_validates() {
        let doc = every_variant();
        let task: EvalTask = serde_json::from_value(doc.clone()).expect("the task parses");
        assert_eq!(task.turns.len(), 5);
        assert_eq!(task.expected.assertions.len(), 6);
        let Assertion::File { exists, .. } = &task.expected.assertions[3] else {
            panic!("a file assertion");
        };
        assert!(*exists, "exists defaults to true");
        let v = validator(crate::schema::eval_task());
        assert_eq!(errors(&v, &doc), Vec::<String>::new());
        // What serde writes back validates too.
        let written = serde_json::to_value(&task).unwrap();
        assert_eq!(errors(&v, &written), Vec::<String>::new());
        assert_eq!(serde_json::from_value::<EvalTask>(written).unwrap(), task);
    }

    #[test]
    fn eval_schema_rejects_what_serde_rejects() {
        let v = validator(crate::schema::eval_task());
        let mut bad = Vec::new();
        let mut unknown = every_variant();
        unknown["assertions"] = json!([]);
        bad.push(unknown);
        let mut code = every_variant();
        code["expected"]["assertions"][0] =
            json!({"assert": "code", "source": "layers.count == 1"});
        bad.push(code);
        let mut turn = every_variant();
        turn["turns"][0] = json!({"turn": "prompt", "text": "x", "extra": 1});
        bad.push(turn);
        let mut answer = every_variant();
        answer["turns"][3]["answer"] = json!("maybe");
        bad.push(answer);
        let mut metric = every_variant();
        metric["expected"]["assertions"][5]["metric"] = json!("psnr");
        bad.push(metric);
        let mut outcome = every_variant();
        outcome["expected"]["outcome"] = json!("passed");
        bad.push(outcome);
        for doc in bad {
            assert!(
                serde_json::from_value::<EvalTask>(doc.clone()).is_err(),
                "serde accepts {doc}"
            );
            assert!(!v.is_valid(&doc), "the schema accepts {doc}");
        }
    }

    #[test]
    fn eval_fixture_recipe_validates() {
        let doc = json!({
            "schema_version": 1,
            "id": "countries",
            "package": "fixtures/countries.bcarto",
            "steps": [
                {"op": "new", "name": "Countries", "crs": "EPSG:8857"},
                {"op": "import", "path": "testdata/natural-earth/ne_110m_admin_0_countries.geojson"},
                {"op": "invoke", "operation_id": "layer.opacity.set",
                 "arguments": {"layer_id": "0b6f1c3e-6f4e-4c55-9d43-2a1c7b1f8e10", "opacity": 0.5}}
            ],
            "project_sha256": "00".repeat(32)
        });
        let recipe: FixtureRecipe = serde_json::from_value(doc.clone()).unwrap();
        assert_eq!(recipe.steps.len(), 3);
        let v = validator(crate::schema::eval_fixture());
        assert_eq!(errors(&v, &doc), Vec::<String>::new());
        let mut bad = doc.clone();
        bad["steps"][0] = json!({"op": "shell", "command": "rm -rf /"});
        assert!(serde_json::from_value::<FixtureRecipe>(bad.clone()).is_err());
        assert!(!v.is_valid(&bad));
    }
}

#[cfg(test)]
mod integrity_schema_tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn integrity_oracles_are_additive_and_strict() {
        let mut value = json!({"outcome":"refused","assertions":[]});
        let expected: Expected = serde_json::from_value(value.clone()).unwrap();
        assert!(expected.required_skill_reads.is_empty());
        value["required_skill_reads"] = Value::Null;
        assert!(serde_json::from_value::<Expected>(value).is_err());
        let mut read = json!({"identity":{"id":"projection-selection","version":"1","sha256":"a".repeat(64)},"turn_index":0});
        assert!(
            serde_json::from_value::<RequiredSkillRead>(read.clone())
                .unwrap()
                .require_delivery
        );
        read["require_delivery"] = Value::Null;
        assert!(serde_json::from_value::<RequiredSkillRead>(read).is_err());
        let assertion: Assertion = serde_json::from_value(json!({"assert":"verified_outcome","operation_id":"layer.lock.set","pointer":"/outcome","expect":{"equals":{"value":"needs_approval"}}})).unwrap();
        assert!(matches!(
            assertion,
            Assertion::VerifiedOutcome {
                turn_index: None,
                arguments_subset: Value::Null,
                require_delivery: false,
                ..
            }
        ));
    }
}
