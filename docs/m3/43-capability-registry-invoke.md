# #43 Typed capability registry (engine): evidence

Branch `issue-43-capability-registry-invoke`, from `origin/main` 230feb2. Rust only; no
Swift (#502 builds tools from the manifest and forwards to `Engine.invoke`).

## What shipped

- `carto-session/src/invoke.rs`: `InvokeRequest` (+ `from_json`), `Outcome` (12 variants,
  JSON tagged by `outcome`), `ValidationProblem {path, code, message}`,
  `Session::invoke`. Order: row → availability → argument validation → `// #322 policy
  gate` (`registry::policy_gate`, `None` today) → `database` prerequisite →
  `check_revision(expected_revision)` → handler → outcome mapping (`unchanged` derived for
  action rows that leave the revision; `StaleRevision`, `LayerNotFound` → `missing_target`
  at the argument holding the id, `Locked`/`NoDatabase`/`NotVectorLayer`/`NotRasterLayer`
  → `denied prerequisite.*`, `Cancelled` → `cancelled`, anything else → `failed`). Change
  events are not copied into outcomes; they keep flowing through `take_change_events`, the
  FFI observer and `carto --events`.
- `capabilities/registry.rs`: `Handler`, `Reply`, `Arguments` (typed getters, records
  every name read), `handlers()`/`handler()` (sorted table; a repeated id panics at
  first use via `build_table`), `argument_schema` (draft 2020-12, `additionalProperties:
  false`, `x-unit`, unit bounds, patterns for colours/UUIDs/URLs, embedded `json` schemas
  under `$defs` as `<file>.<Name>`), `validate_arguments` (jsonschema, cached validators,
  codes), `listing`, `describe`, `policy_gate`, and the "Adding an operation" procedure in
  the module docs.
- `capabilities/adapters/{document,layer,meta}.rs`: handlers for the nine rows flipped to
  `implemented`: `capability.registry.list|describe|run`, `capability.engine.describe`,
  `document.identity.get`, `document.revision.get`, `document.info.describe`,
  `document.revision.check`, `layer.tree.list` (owner moved #326 → #43).
  `document.changes.observe` stays pending, owner #43 → #323.
- `capabilities/fake.rs` (test only): eight fake rows/handlers covering every value type
  and unit, a real reversible edit (`set_crs`), missing targets, `needs_input`,
  `needs_approval`, `cancelled`, `job_started`/`job_progress`, a database prerequisite.
- `capabilities/conformance.rs` (test only): `assert_inspect_matches`,
  `assert_reads_every_argument`, `assert_implemented_rows_have_handlers`,
  `session_with_layer`.
- `carto-ffi/src/capability.rs`: `Engine.capabilities_json`, `Engine.describe_capability`,
  `Engine.invoke` (outcome JSON; invalid JSON is a `validation_error`, `Err` only on a
  poisoned lock).
- `carto-cli/src/capability.rs`: `carto capability list [--json] [--domain] [--state]`,
  `describe <id> [--json]`, `[--events] capability invoke <package> <id> [--args JSON|-]
  [--expected-revision N]` (one outcome line; saved only after a committing success; exit
  0 for success/unchanged, 1 otherwise).
- `jsonschema` promoted to a normal dependency of carto-session; the test
  `no_row_claims_an_agent_path_before_invoke_exists` deleted; `schemas/capabilities.json`
  regenerated; ADR 0012 dated amendment (2026-10-13, #43).

Matrix after this PR (183 operations): implemented 9, pending-adapter 149, host-only 18,
unavailable 7. Pending by owner: #323 2, #324 3, #326 33, #327 19, #328 50, #41 1, #42 6,
#497 2, #505 23, #506 10.

## Verification (this branch, M3 Max, macOS 27.0.1, Xcode 27.0)

From `engine/`:

- `cargo fmt --all --check` — clean.
- `cargo clippy --workspace --all-targets -- -D warnings` — clean.
- `cargo test --workspace` — exit 0, 1397 passed, 0 failed (67 test binaries).
- `cargo test -p carto-session -p carto-ffi -p carto-cli -- capabilit` — all pass,
  including `ffi_exports_have_capability_rows`, `cli_subcommands_have_capability_rows`,
  `session_methods_have_rows`, `cited_tests_and_schemas_exist`,
  `capability_list_describe_and_invoke_round_trip`.
- `cargo test -p carto-session invoke` / `registry` — 8 + 8 pass.
- `cargo run -p carto-session --example capabilities -- --check` — up to date;
  `cargo run -p carto-core --example schemas -- --check` — up to date.
- CLI: `carto new /tmp/c43.bcarto`; `carto --events capability invoke /tmp/c43.bcarto
  document.info.describe` → one `{"outcome":"success","revision":0,…}` line, exit 0;
  `carto capability invoke /tmp/c43.bcarto layer.tree.list --expected-revision 7` →
  `{"outcome":"stale_revision","expected":7,"actual":0}`, exit 1; `carto capability
  describe layer.opacity.set --json` prints the row and schema.
- Smoke: `new /tmp/s43.bcarto --name Demo --crs EPSG:8857`, `add` Natural Earth 110m
  countries, `render --out /tmp/s43.png` (checked visually: Equal Earth world map),
  `export -o /tmp/s43.svg`, `capability invoke … layer.tree.list` lists the layer by id.
- From the repository root: `make bindings`, `make app` → `** BUILD SUCCEEDED **`
  (the three new exports compile in the generated Swift bindings without a caller),
  `make app-test` → `** TEST SUCCEEDED **`.

Not run here: `scripts/local-ci.sh <pr>` (the orchestrator gates merges on it; hosted CI
is budget-blocked).

## Acceptance mapping

- Schema round-trip / invalid type / unit / nonfinite / missing target:
  `argument_schemas_compile_and_accept_examples`, `units_and_integers_are_enforced`,
  `nonfinite_and_malformed_json_are_validation_errors`,
  `missing_targets_point_at_the_argument`, `outcomes_serialize_as_adr_0012_shows`.
  Duplicate names cannot misdirect: `duplicate_handler_ids_are_rejected`,
  `tool_names_are_unique` (existing).
- Routing across phases and explicit unavailability:
  `routing_discovers_and_invokes_across_phases` (data, style, terrain, export, document,
  layer: list → describe → run), `unavailable_and_pending_rows_report_their_state` (every
  non-implemented manifest row).
- Conformance scaffolding: `implemented_rows_have_handlers_and_handlers_have_rows`,
  `assert_reads_every_argument`, `assert_inspect_matches`, used by the nine rows' tests.
  100 % implemented coverage is #50's gate.

## Deferred

- In-app check of `Engine.invoke`/`capabilities_json`/`describe_capability`: no Swift
  caller exists until #502; there are no GUI steps for this PR.
- DynamicProfile phases and control tools (#502); policy rules (#322); job wrapping and
  `idempotency_key` use (#497); host context (#323); domain adapters (#326/#327/#328,
  #505/#506).
- Hosted CI (Actions budget exhausted): gate on `scripts/local-ci.sh <pr>`.
- Real-model routing/qualification (#502/#48).

## Contract deviations

- `carto capability invoke` saves only after a `success` that changed the revision (an
  inspection's success does not rewrite the package); still "saved only on success".
- `missing_required` paths are `/<field>` (the field's would-be location), not `""`.
- `Outcome` also has `is_ok()`, `name()`, `to_json()` and `Outcome::validation`;
  `InvokeRequest::new(id, args)`; `registry::{listing, describe, result_json,
  state_name}` and the `fake` module is `pub(crate)` (tests use it across modules).
- `capability.registry.list` gained the optional `domain` enum argument (additive).

## Review fixes (round 1)

- Integer arguments (findings 1, 5): jsonschema (draft 2020-12) counts `1.0`/`1e2` as
  integers and serde does not decode them as `u64`, so they ended in `failed`.
  `validate_in` now rewrites an integral float in an `integer`/`feature_id` argument (and
  in arrays of them) to the integer it is. A new unit `revision` (non-negative,
  `minimum: 0`) is on every `expected_revision` argument (`document.revision.check`,
  `capability.registry.run`, three terrain preset rows), so `-1` is a `range` problem. Any
  other given value the schema accepts but the handler's type cannot hold (`1e30` or `-5`
  for a `u64`) is recorded by `Arguments::opt` and reported by `dispatch` as a
  `validation_error` at `/<name>` (`range` for a number, `type` otherwise), not `failed`.
  A handler that requires an argument its row makes optional is still `failed`, because
  that is a bug. Tests: `units_and_integers_are_enforced` (1.0, 1e2, 800.0, -1, -1.0, -5,
  1.5), `integer_arguments_decode_or_are_validation_errors` (through `invoke` and `run`),
  and the CLI round trip (`0.0` → success, `-1` → range).
- `idempotency_key` (findings 2, 7): `Arguments::idempotency_key()` carries the request's
  key to the handler (set by `dispatch`). `capability.registry.run` forwards it to the
  inner request. Test: `idempotency_key_reaches_the_handler_through_run`. The FFI/CLI path
  for the key (`Engine.invoke` signature) remains #535. `run`'s two revision checks are
  documented on the handler: the outer `expected_revision` is checked before `run`, the
  argument by the inner dispatch, both against the same revision.
- `carto capability invoke` (finding 3): a failure to open or save the package is now one
  `{"outcome":"failed","message":"opening package: …"}` / `"saving package: …"` line, exit
  1. Test: `invoke_failures_are_still_one_outcome_line` (open). The save branch gets a test
  with the first committing action row (#326/#327).
- Skill references (finding 4): `skill_and_eval_tool_references_resolve` scans
  `skills/*.md` and `evals/**/*.yaml` for backticked snake_case tool names and resolves
  them against `id.replace('.', '_')`. The known-stale names (`read_skill`,
  `describe_layer`, `get_warnings`, `suggest_crs`, `set_projection`, `render_preview`) are
  in `STALE_SKILL_TOOLS`, each pointing at #46. That list only shrinks: the test fails
  when a listed name is no longer cited.
- Task 3 (finding 6): the bounded-discovery half of the task (DynamicProfile presenting
  6–10 tools, discover/switch/inspect/control reachable) is #502's. Paginated inspection
  of tables (`limit`/`offset` rows) is #505's. Paginated layer-tree inspection goes with
  the layer adapters (#326). This is recorded in issue #43 next to the unticked task. The
  registry listing stays unpaginated and can be filtered by `domain`
  (`carto capability list --state` also filters by state).

Verification for this round (from `engine/`): `cargo fmt --all --check`, `cargo clippy
--workspace --all-targets -- -D warnings` clean; `cargo test --workspace` exit 0 (67 test
binaries, 0 failed); `cargo run -p carto-session --example capabilities` regenerated
`schemas/capabilities.json`/`capabilities.schema.json` (the new unit);
`cargo run -p carto-core --example schemas -- --check` up to date. CLI smoke: `new`/`add`
110m countries/`render` (checked visually: Equal Earth world map)/`export`;
`capability invoke … document.revision.check --args '{"expected_revision": 1.0}'` →
`stale_revision expected 1` (not `failed`), `-1` → `validation_error range`, exit 1.
