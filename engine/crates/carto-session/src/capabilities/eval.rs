//! Eval tasks and fixtures (#498): checking a task against this manifest
//! and generating a fixture package from its recipe.

use super::prelude::*;

pub(super) const ROWS: &[Capability] = &[
    Capability {
        id: "agent.eval_task.check",
        version: 1,
        domain: Domain::Agent,
        kind: Kind::Inspect,
        summary: "Check an eval task (evals/tasks/*.yaml as JSON) against this manifest and the file system: its schema version, fixture recipe, input checksums, operation ids (assertions use implemented inspections only), arguments, pointers, image references, approval scopes, budgets and the form and place of its layer references ($layer:<name>), and, given its fixture recipe, that each reference names exactly one of the recipe's import steps (carto eval validate; carto eval check also resolves them against a generated package). It reads no document state, so it runs the same on any open package.",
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
            opt(
                "recipe",
                ValueType::Json {
                    schema: "eval-fixture.schema.json",
                },
                Unit::None,
                "The task's fixture recipe; when given, the problems also say which layer references name no import step of it (unresolved_reference) or several (ambiguous_reference).",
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
            "unknown_unavailable_and_action_ids_are_actionable",
            "wrong_schema_version_is_refused",
            "missing_fixture_inputs_and_checksums_are_reported",
            "eval_task_check_reads_the_optional_recipe",
            "layer_references_are_found_at_their_pointers",
            "references_validate_against_the_recipe",
            "resolve_task_substitutes_ids_and_checks_rowids",
            "eval_check_resolves_the_countries_task",
        ],
        bindings: Bindings {
            session: &[
                "validate_task",
                "parse_task",
                "validate_task_references",
                "resolve_task",
                "task_references",
                "layer_ref",
            ],
            ffi: &[],
            cli: &["eval validate", "eval check"],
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
            doc: "FixtureReceipt: fixture_id, actual document_id and imports (step_index, explicit name, actual layer_id), package (the path written), project_sha256 (the hash a recipe records), revision (after the last step) and steps (how many ran). Layer references use captured import IDs, never display-name matching.",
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
            "empty_recipe_hash_and_receipt_are_pinned",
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
