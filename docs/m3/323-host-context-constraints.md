# #323 Shared document context, selection grounding and user constraints: evidence

Branch `issue-323-host-context-constraints`, rebased on `origin/main` a0771af (after #533's
job registry). Engine first (`carto-session`, exposed through `carto-ffi` and `carto-cli`),
then a thin Swift push. Architecture as `docs/m3-readiness-review.md` §3.4 and ADR 0012
("Host context …", amended 2026-10-13 for #323).

## What shipped

- **`carto-session/src/host_context.rs`** (new): `HostContext` (pushed by the host),
  `ContextSnapshot`, `ProjectCard`, `ContextPage(Query)`, `ReferenceQuery`/`ReferenceTarget`/
  `ReferenceResolution`, `ConversationRef`, `StaleRef`, `ConstraintRecord` (+ scope,
  provenance, lifetime, patch), all `Serialize + Deserialize + JsonSchema`. `Session` gains
  one private field (`context`) and `set_host_context`, `host_context`,
  `clear_host_context`, `context_snapshot`, `project_card`, `context_page`,
  `recent_changes`, `resolve_reference`, `constraints`, `add_constraint`,
  `set_constraint`, `remove_constraint`, `replace_constraints`. None commits, bumps the
  revision, records undo or emits a change event.
- **Invalidation** (`revision.rs::take_change_events`, one added call): every drained event
  is copied into a 64-event ring, selected layers/features/labels whose layer is gone move
  to `StaleRef`s (with the last name seen and the revision), constraint scopes move removed
  layers to `stale_layer_ids` (and back when an undo restores them). The ring is fed by
  drains: the FFI after every call, the CLI when it saves, tests explicitly; a package the
  CLI has just opened has an empty ring.
- **Project card**: deterministic text, sections in the order document, view, selection
  (+ stale), locks, constraints, warnings, jobs (from #533's `Session::job_list`), layers,
  recent changes. Selection, locks, constraints, warnings and jobs are never shortened;
  layers then recent changes are, each listed in `omitted` with the `agent.context.list`
  call that pages the rest; `over_budget` is set when the required sections alone exceed
  the budget. Recent changes name layers (ids are under layers) and show the newest eight.
- **Reference resolution** (deterministic Rust): `layer` → the selection for deictic
  phrases ("this", "these", "selected" …), else a case-insensitive name match;
  several → `needs_input` naming every candidate as `name (id)`; none but a removed
  selection → `needs_input` naming the removed layer, its id and the revision it went at;
  `feature`/`label` → the selection, one layer at a time; `region` → the selected features'
  extent, else the active `restrict_region` constraint, else a question (never the whole
  view); `variant` → the newest `conversation_refs` entry of this document. Every target
  carries `(document_id, revision)`, and `expected_revision`/`expected_layer_revision` are
  checked with #496's `check_revision`/`check_layer_revision` (`stale_revision`).
- **Constraints**: kinds `preserve_manual_labels`, `units`, `maintain_palette`,
  `restrict_region`, `free_text`; scope (document, layers, region), provenance source
  `user_explicit | user_confirmed` (no agent value exists), lifetime (`conversation`,
  `document`, `until_revoked`, optional expiry revision), `active`. Session state only:
  never written to `project.json` or the database.
- **Manifest** (`capabilities/context.rs`, new; adapters `adapters/host.rs`,
  `adapters/agent.rs`; `document.changes.observe` appended to `adapters/document.rs`):
  `host.context.set`, `host.context.get`, `agent.context.get`, `agent.context.list`,
  `agent.reference.query`, `agent.constraint.list|add|set|remove`, all `implemented`;
  `host.selection.get` and `document.changes.observe` (new optional `since_revision`,
  non-draining) flipped to `implemented`. Non-committing actions return `success`
  explicitly; an identical push or no-op patch is `unchanged`.
  `schemas/context.schema.json` (draft 2020-12) holds every type; `registry::schema_file`
  resolves it, `capabilities::files()` writes it.
- **FFI** (`carto-ffi/src/context.rs`): `Engine.set_host_context(json)`,
  `host_context_json()`, `context_snapshot_json()`, `project_card_json(max_chars)`; JSON
  text. Constraints and resolution go through `Engine.invoke`.
- **CLI**: `carto capability invoke … --host-context <file.json>` applies one `HostContext`
  before the operation; another document's context is the one `failed` line, exit 1.
- **App**: `DocumentState.selectedFeatureLayerID`, `selectedFeatureIDs`, `selectedLabel`
  (`SelectedLabel`), cleared by `refresh(from:)` when their layer goes;
  `AttributeTableView` mirrors its selected rows, `CanvasLabelEditor` its selected label;
  `HostContextSync` (`app/Sources/Document/HostContextSync.swift`) observes selection,
  extent, canvas size and revision with `withObservationTracking` and pushes the encoded
  `HostContextPayload` when it differs from the last push; `MapDocument` starts it after
  the first refresh and stops it on close.

## Token budget (measured)

`app/Packages/CartoAgent/Tests/CartoAgentTests/ProjectCardTokenBudgetTests.swift`,
tokenizer of `mlx-community/Qwen3-4B-Instruct-2507-4bit` commit
`50d427756c6b1b2fe0c0a10f67fbda1fc8e82c1b` (installed under
`~/Library/Application Support/Better Cartography/Models`), Apple M3 Max, macOS 27.0.1,
Xcode 27.0, `swift test --package-path app/Packages/CartoAgent --filter
ProjectCardTokenBudget` on 2026-10-13:

| Card | Characters | Tokens | Characters per token | Engine estimate |
|---|---|---|---|---|
| First draft, twelve layers + locked group (before the fixes below) | 3160 | 1916 | 1.65 | — |
| Twelve layers + locked group, two constraints, selection, 17 changes | 2124 | 1145 | 1.86 | 1465 |
| Sixty input layers (plus their group), cut to the default budget | 2167 | 1338 | 1.62 | 1495 |

UUIDs cost about 31 tokens each and digits one each, so the planned 3.6 characters per
token (5400 characters for 1500 tokens) was off by half. The card now names layers in
recent changes instead of repeating ids, caps changes at eight, names the holding group of
a lock, and prints whole units for projected extents. `CHARS_PER_TOKEN` is **1.45**, below
every measured ratio (layer lines alone measure 1.52), so the estimate never undercounts,
and `DEFAULT_CARD_CHARS` is **2175** (1500 × 1.45). Both tests pass: 1145 and 1338 tokens
≤ 1500. The system model: approximated at the measured MLX ratio; exact count not
available (tokenizer not public). No system-model count is claimed.

## Verification (this machine: Apple M3 Max, 64 GB, macOS 27.0.1, Xcode 27.0)

From `engine/`:

- `cargo fmt --all --check`: clean.
- `cargo clippy --workspace --all-targets -- -D warnings`: clean.
- `cargo test --workspace`: 1,450 passed in the original PR #549 receipt (historical source, not a check of current main).
- `cargo test -p carto-session capabilit`: completeness tests pass
  (`implemented_rows_have_handlers_and_handlers_have_rows`, `cited_tests_and_schemas_exist`,
  `native_bindings_resolve`, `session_methods_have_rows`, `committed_capabilities_json_is_up_to_date`).
- `cargo run -p carto-session --example capabilities -- --check`: 195 operations,
  implemented 20, every schema up to date.
- CLI smoke: `carto new /tmp/s323.bcarto --name Demo --crs EPSG:8857`, `add` Natural Earth
  countries, `render` (PNG checked by eye: Equal Earth world), `export -o /tmp/s323.svg`.
- Context smoke: `carto new /tmp/c323.bcarto`, `carto add` the Natural Earth rivers twice
  (two `ne_110m_rivers_lake_centerlines` layers); `carto capability invoke /tmp/c323.bcarto
  agent.reference.query --args '{"phrase":"these rivers","kind":"layer","name":"ne_110m_rivers_lake_centerlines"}'`
  → `needs_input`, field `layer_id`, naming both ids, exit 1; the same with
  `--host-context /tmp/hc.json` selecting the second → `success` with that `layer_id`,
  `document_id`, `revision` 2, `layer_revision` 2; `agent.reference.query
  '{"phrase":"only this valley","kind":"region"}'` with feature 3 selected → `success`,
  that feature's extent; `agent.context.get` → 638 characters, `over_budget` false.

From the repository root: `make bindings`, `make app` (`** BUILD SUCCEEDED **`), `make
app-test` (`** TEST SUCCEEDED **`; `HostContextSyncTests`: 2 tests passed), and the token
test above.

## Acceptance mapping

| Acceptance | Evidence |
|---|---|
| Duplicate Rivers asks a targeted question | `duplicate_rivers_asks_which_layer`, CLI `invoke_applies_the_host_context_file`, CLI smoke |
| Two open documents | `host_context_set_refuses_another_document` (missing_target at `/context/document_id`; targets scoped to their document), `previous_variant_resolves_in_this_document_only`, FFI and CLI refusals |
| Deleted selection | `deleted_selection_asks_instead_of_guessing` (question names the removed layer and revision; the id can no longer be a target; an undo clears the stale entry) |
| "Only this valley" | `only_this_valley_resolves_selected_features_then_region_constraint_then_asks` |
| A manual edit during inference invalidates the context; stale references cannot mutate another object | `manual_edit_during_inference_is_stale_revision` (project and layer revisions; manual and agent commits told apart in the ring and on the card); targets carry `layer_revision` for #44's commit check |
| Never drop locks, constraints or selection to meet the budget | `card_never_drops_locks_constraints_or_selection` (`over_budget` when they alone exceed it) |
| Paginated inspection | `context_list_pages_layers_and_features_deterministically`, `context_reports_running_jobs` |
| Constraints are structured, revisable, user-only | `constraints_round_trip_json_and_survive_replace`, `constraint_provenance_is_user_only` (`enum` at `/record/provenance/source`) |
| Change events consumed, not stolen from the observer | `document_changes_observe_lists_delivered_events_since_revision`, FFI `host_context_reaches_invoke_and_observe_leaves_the_observer_its_events` |
| Save/reopen keeps explicit constraints | `constraints_round_trip_json_and_survive_replace` (not in `project.json`; restored with `replace_constraints` on a reopened package). Runtime replay through #536's store: bridge below, wiring deferred |
| 1500-token card with the selected tokenizer | `ProjectCardTokenBudgetTests` (above) |

## #536 bridge (no code in #324's files)

`ConversationStore.ConstraintRecord.text` holds `serde_json::to_string(&engine_record)`
verbatim, `active` mirrors `record.active`, `sourceEventID` is `record.provenance.event_id`.
This is the intended storage bridge, not a shipped runtime path. The current runner
restates its current goal and the conversation store's confirmed constraint text on
each generation, but does not automatically write structured engine constraints to
that store or replay them after a fresh-process reopen. #323/#540 retain that
integration and the goal/constraint/unresolved-question compaction acceptance.
Replay must restore facts only through a trusted host path, never model-authored
`agent.constraint.add` calls or restored approvals. Preserve document identity,
provenance, lifetime, regional CRS and stale target validation; never mint a fresh
user-event authorization from a stored record. Old tool output remains tied to its
recorded revision, while a fresh context card reports the current revision.

## Deviations from the shared contract

- The default budget is 2175 characters and `CHARS_PER_TOKEN` 1.45 (contract: 5400 and a
  3.6 placeholder), from the measurement above; `CARD_TOKENS = 1500` and `CARD_CHANGES = 8`
  added.
- The provenance type is `ConstraintProvenance` (contract: `Provenance`), so it never
  collides with #322's `policy::Provenance`; the JSON is unchanged.
- `ReferenceResolution::Unresolved` also carries `field` (which `needs_input` field to ask
  for).
- `agent.context.list` feature items are `{feature_id, untrusted: true, provenance:
  {provenance: "imported_data", source}, content: {column: value…}}`: #322's untrusted
  envelope, written by hand until `policy::untrusted` exists.
- #498's `HostContextRecord` (object feature refs, string label ids, optional fields)
  is not accepted as is; #331 maps it to `HostContext` (document id and revision from the
  generated fixture). Noted on #498.
- `HostContextSync` is `init(state:engine:)` (planned `init(document:)`) so the hostless
  test bundle compiles it without `MapDocument`.

## Deferred

- Native check in the running app (steps in the PR; human or GUI-driving agent).
- Card wording for `pending_approvals`: #322 adds the type; the card has no such section
  until then (no empty placeholder is faked).
- Runtime replay of constraints and compaction retention through #536/#324 and #41's
  `ConversationHandoff` (bridge above); Swift tools derived from the new rows (#502).
- Feature hit-testing on the canvas (#327/M3-J): feature selection comes from the
  attribute table only.
- A change observer in the app (#502/#329): the ring is fed by the FFI's drains today.


## Same-document replacement correction — 2026-10-16 (#554)

`Session::replace_document` now carries context only when the replacement has the
same document UUID; `load_project_json` applies the same rule. Constraints, host
context, stale references and the bounded change ring survive. Removed selected
layers/features are removed from the active selection and become stale references;
removed constraint targets move to `stale_layer_ids`. The replacement revision
advances, so retained host context remains visibly stale until synchronized. A
different UUID starts without the previous document's context. This does not
persist constraints into a package or establish fresh-process replay.

The project card includes current-revision pending approvals in its required,
never-shortened sections. JSON replacement clears ordinary pending/granted/scoped
authority, preventing a previous UUID's equal-revision decision from appearing in
the new card. It retains the invalidated trusted-event watermark rather than
reviving an old attestation. #555 retains post-commit policy pruning, inspection
staging bounds and CTE safety qualification.
Constraint row summaries and ADR 0012 now name the actual trust boundary: #322
settings-change approval or #556/#329's exact fresh-user-event authorization.
`user_explicit` and a model-selected event ID alone grant no authority.

Current verification commands/results and exact native click paths belong in the
#554 PR body. The FFI regression uses actual package save/open/replacement and
checks preserved constraint IDs, stale targets, host revision and change-ring
continuity, failed-open preservation and isolation after opening another UUID.
JSON replacement and required-card approval regressions run independently.

Remaining #323 obligations stay open: #323/#540 own automatic structured record
persistence and fresh-process replay, plus integrated goal/confirmed constraints/
unresolved-question compaction and save/reopen qualification. Actual native/model
checks and #50 qualification are not inferred from engine or FFI tests.
