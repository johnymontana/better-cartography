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
