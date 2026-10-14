//! Eval tasks and fixtures (#498): checking a task against this manifest
//! and generating a fixture package from its recipe.

use super::prelude::*;

pub(super) const ROWS: &[Capability] = &[
    Capability {
        id: "agent.eval_task.check",
        version: 1,
        domain: Domain::Agent,
        kind: Kind::Inspect,
        summary: "Check an eval task (evals/tasks/*.yaml as JSON) against this manifest and the file system: its schema version, fixture recipe, input checksums, operation ids (assertions use implemented inspections only), arguments, pointers, image references, approval scopes and budgets (carto eval validate). It reads no document state, so it runs the same on any open package.",
        arguments: &[
            arg(
                "task",
                ValueType::Json {
                    schema: "eval-task.schema.json",
                },
                Unit::None,
                "The task document.",
            ),
            opt(
                "root",
                ValueType::Path,
                Unit::None,
                "The repository root the task's paths resolve against; the current directory when left out.",
            ),
        ],
        result: ValueType::Object {
            doc: "ValidationReport: problems, each with path (a JSON pointer into the task), code and message; empty when the task is valid.",
        },
        availability: Availability::Implemented,
        effect: Effect::Inspect,
        prerequisites: &[],
        cancellable: false,
        undoable: false,
        owner: "#498",
        tests: &[
            "eval_task_check_matches_direct_validation",
            "unknown_pending_and_action_ids_are_actionable",
            "wrong_schema_version_is_refused",
            "missing_fixture_inputs_and_checksums_are_reported",
        ],
        bindings: Bindings {
            session: &["validate_task", "parse_task"],
            ffi: &[],
            cli: &["eval validate"],
            native: &[],
        },
    },
    Capability {
        id: "agent.eval_fixture.run",
        version: 1,
        domain: Domain::Agent,
        kind: Kind::Action,
        summary: "Generate an eval fixture package from its recipe (evals/fixtures/*.fixture.yaml as JSON) in a new session, replacing a package at out, and report the reproducible project hash (carto eval fixture). The open document is not changed.",
        arguments: &[
            arg(
                "recipe",
                ValueType::Json {
                    schema: "eval-fixture.schema.json",
                },
                Unit::None,
                "The fixture recipe.",
            ),
            arg(
                "out",
                ValueType::Path,
                Unit::None,
                "The package directory to write; an existing package there is replaced, any other existing path refused.",
            ),
            opt(
                "root",
                ValueType::Path,
                Unit::None,
                "The repository root the recipe's imports resolve against; the current directory when left out.",
            ),
        ],
        result: ValueType::Object {
            doc: "FixtureReceipt: package (the path written), project_sha256 (the hash a recipe records), revision (after the last step) and steps (how many ran).",
        },
        availability: Availability::Implemented,
        effect: Effect::FileOverwrite,
        prerequisites: &[Prerequisite::FileWrite],
        cancellable: false,
        undoable: false,
        owner: "#498",
        tests: &[
            "eval_fixture_run_reads_every_argument_and_writes_the_package",
            "generate_fixture_is_reproducible_and_opens",
            "fixture_recipes_are_validated",
            "project_hash_ignores_identity_and_fresh_ids_only",
        ],
        bindings: Bindings {
            session: &[
                "generate_fixture",
                "fixture_project_sha256",
                "validate_fixture_recipe",
                "parse_fixture_recipe",
            ],
            ffi: &[],
            cli: &["eval fixture"],
            native: &[],
        },
    },
];
