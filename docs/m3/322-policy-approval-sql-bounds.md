# #322 Tool authorization, SQL capability boundaries and untrusted-content isolation

Branch `issue-322-policy-approval-sql-bounds`, from `origin/main` 1c928cb (#43 merged).
ADR 0012 gains the dated block "Amended 2026-10-13 (#322)" under "Effect classes".

## What shipped

- **Policy service** `carto_session::policy` (`engine/crates/carto-session/src/policy.rs`),
  enforced at the one gate in `Session::dispatch` (`invoke.rs`), after argument validation
  and before the `Database` prerequisite and `check_revision`. The `registry::policy_gate`
  stub is gone; no policy lives in adapters, Swift or the CLI.
  - `rule_for(row)` by manifest columns: `inspect`, `host_mediated`, `reversible_edit` run
    as asked; `PROTECTION_ROWS` (`layer.lock.set`, `host.terrain_authoring.set`) →
    `policy.protection_change`; `download` or `Prerequisite::Network` → `policy.download`;
    `staged_destructive_edit` → `policy.staged_destructive_edit`; `file_overwrite` →
    `policy.file_overwrite`; `settings_change` → allowed for cancel/retry/toggle or the
    selection, else `policy.settings_change`; other `UserConsent` rows →
    `policy.user_consent`. `capability.registry.run` is gated by the row it dispatches.
  - `ApprovalBinding::{of, id}`: 64-hex SHA-256 of operation id, `canonical_json`
    arguments, sorted `targets_of` (layer/feature/node/preset ids, paths, URLs) and the
    expected revision. A grant is also bound to `Session::revision()` at grant time.
  - `Approvals` in session memory only (pending ≤ 32 FIFO, granted, scopes);
    `Session::{policy_check, pending_approvals, grant_approval, revoke_approval,
    grant_scope, revoke_scopes}`; `Decision`, `PendingApproval`, `ScopeGrant`,
    `PolicyError`; consumed on `success`/`unchanged`/`job_started`, kept after
    `failed`/`cancelled` at the same revision. Any presented `approval_id`, on any row,
    must match a grant (`policy.approval_unknown|approval_mismatch|approval_stale`).
  - `Provenance`, `Untrusted<T>` (`{"untrusted": true, "provenance": {...}, "content": …}`,
    deserialising `untrusted: false` is refused) and `policy::untrusted`.
- **Request and dispatch**: `InvokeRequest.approval_id` (`#[serde(default)]`),
  `InvokeRequest::from_request_json`, `Arguments::approval_id()`, forwarded by
  `capability.registry.run`; `invoke::resolve` shares lookup/availability/validation between
  `dispatch` and `policy_check`.
- **Rows**: `capability.policy.check` (inspect, "preview this", result the `Decision`;
  handler `capabilities/adapters/policy.rs`); `layer.lock.set` implemented (owner #326 →
  #322, handler in `adapters/layer.rs`, conformance test). Five new fake rows in
  `capabilities/fake.rs` (`agent.fake_remove.remove`, `agent.fake_export.run`,
  `agent.fake_download.add`, `agent.fake_setting.set`, `agent.fake_lock.set`), and
  `agent.fake_approval.set` now succeeds once approved. `schemas/capabilities.json`
  regenerated (implemented 9 → 11).
- **FFI** (`carto-ffi/src/capability.rs`, appended; `Engine.invoke` untouched for #535):
  `invoke_request`, `pending_approvals_json`, `grant_approval`, `revoke_approval`,
  `grant_scope_json`. The four approval exports and the five `Session` approval methods are
  in the `EXCLUDED` lists ("authorization is granted by the host from the user's own act; an
  agent never calls it"); `Engine.invoke_request` is cited by `capability.registry.run`.
- **CLI**: `carto capability check <package> <id> [--args] [--expected-revision]` prints the
  `Decision`; `carto capability invoke … --approval <id>` stages the call through
  `policy_check`, grants it only when the typed id is the staged one, then runs it.
- **SQL boundary** (`carto-data/src/db.rs`): `one_select(parser, sql, params, tables)` is the
  one guard for `query_json`, `query_styled`, `check_style_sql`, `check_column_expr`,
  `query_table`, `check_filter` and `check_select`. One `json_serialize_sql` round trip (now
  also on the refusal path), the tree parsed once in Rust: exactly one `SELECT`, parameter
  count from `PARAMETER` nodes, no `TABLE_FUNCTION` outside `READ_TABLE_FUNCTIONS` (`range`,
  `generate_series`, `unnest`, `duckdb_tables`, `duckdb_columns`, `duckdb_indexes`, each
  commented), no `BASE_TABLE` outside the caller's tables or the CTEs in scope (catalog
  must be empty, schema empty or `main`; `SHOW_REF` names too). `CompiledQuery.tables`
  carries the source and generalized table. Node names pinned by
  `one_select_ast_nodes_are_pinned`. `enable_external_access(false)` stays on the parser and
  counter databases only, documented as global and one-way.

## Policy for hosts (one implementation, no second policy)

- **Local file grants**: a `file_overwrite` row's destination is its `Path` argument and
  part of the approval id; the sheet shows `destination`. Pickers stay `host_mediated`.
- **Destination changes**: a different path or URL is a different target and a different
  id; the old grant answers `policy.approval_mismatch`, so the user is asked again.
- **Large downloads**: `estimated_bytes` (from `Unit::Bytes` arguments) is shown with the
  approval; a `ScopeGrant.max_bytes` bounds what a scope lets run without asking.
- **Background App Intents (#49)**: they reach rows through `invoke` and the same gate. A
  background intent has no approval sheet and cannot grant, so any call needing approval
  ends in `needs_approval` and is completed by the user in the foreground app.
- **Structured results**: `denied` (`policy.*`, `prerequisite.*`), `needs_input` and
  `needs_approval` are `Outcome`s through `Engine.invoke`/`invoke_request` and the CLI; the
  orchestrator (#329) and UI (#45/#504) read them; reason codes are local and auditable;
  no inference is involved in any decision.

## Verification

Run on the M3 Max dev machine (macOS 27.0.1, Xcode 27.0), rebased on `origin/main` a0771af
(#533 and #543 merged):

- From `engine/`: `cargo fmt --all --check` (clean); `cargo clippy --workspace
  --all-targets -- -D warnings` (clean); `cargo test --workspace` (exit 0, every test
  binary ok); `cargo test -p carto-session policy` (13 passed);
  `cargo test -p carto-data one_select` (3 passed: `one_select_ast_nodes_are_pinned`,
  `one_select_refuses_external_reads_and_other_tables`,
  `one_select_guards_every_user_sql_caller`); `cargo run -p carto-session --example
  capabilities -- --check` and `cargo run -p carto-core --example schemas -- --check`
  (up to date).
- `make bench-scene-ab BASE=a0771af` (the rebased base; 1c928cb's successor on main): all
  four ok, build_scene 110m +3.4 %, render_rgba −0.3 %, build_scene 1M lines +1.4 %, first
  frame 1M points −0.5 % (tolerance +10 %).
- CLI smoke: `carto new /tmp/p322.bcarto --name Demo --crs EPSG:8857`, `carto add`
  Natural Earth 110m countries; `carto capability check … layer.lock.set --args
  '{"layer_id":…,"locked":true}'` → `needs_approval`, `policy.protection_change`, a 64-hex
  id; `invoke` without `--approval` → the same `needs_approval` (exit 1, nothing saved);
  `--approval 0000` → `needs_approval` again (exit 1); `--approval <id>` → `success`,
  revision 3, and `layer.tree.list` reads `locked: true` from the saved package;
  `carto sql --db …/data.duckdb "SELECT * FROM read_csv('/etc/passwd')"` → refused ("SQL can
  only read the layer's own tables: it reads the table function read_csv()"), `FROM
  '/etc/passwd'` refused, `INSTALL httpfs` refused, `SELECT count(*) … FROM
  ne_110m_admin_0_countries` → 177; `carto render` and `carto export` wrote the PNG (looked
  at: Equal Earth world, as before) and SVG.
- From the root: `make bindings` (exit 0), `make app` (`BUILD SUCCEEDED`; the generated Swift
  has `invokeRequest`, `pendingApprovalsJson`, `grantApproval`, `revokeApproval`,
  `grantScopeJson`), `make app-test` (`TEST SUCCEEDED`).
- Not run here: `scripts/local-ci.sh` (the orchestrator runs it before merging).

## Deferred (not done here, by design)

- The in-app approval sheet and OS consent: #504/#45. No Swift caller of the new exports yet;
  no GUI steps in this PR.
- Scope grants from the user's typed request: #329/#45 (here: tests and the FFI/CLI only).
- Real-model behaviour against malicious skill or attribute text: #510/#511 (here:
  deterministic engine tests only).
- Wrapping tool results / skills / attributes in `Untrusted` at their producers: #502, #46,
  #323 (the types are here).
- `UserConsent` on `layer.lock.set`/`host.terrain_authoring.set` and the reserved rows: #519.
- `docs/m3-status.md` dated section: folded in by the orchestrator at merge (branches do not
  edit it).

## Deviations from the round's contract

- **A `SELECT` the serializer cannot write is now refused** (`UNINSPECTABLE`), where #187 let
  it through: it would bypass the table check (`SELECT * FROM read_csv('/etc/passwd') PIVOT
  (… IN (CAST(1 + 1 AS INTEGER)))` binds the file on the project connection). Only a `PIVOT`
  with an expression in its `IN` list is known to hit this; the two #187 tests now pin the
  refusal.
- `READ_TABLE_FUNCTIONS` also lists `unnest`, `duckdb_tables` and `duckdb_columns` (catalog
  and list reads, used by existing generalization tests through `query_json`).
- `query_json` tests that read `ST_Read_Meta` now read through a test-only unguarded helper:
  `ST_Read_Meta` opens files and is refused for user SQL.
- A presented `approval_id` is checked on every row, including rows that need none, so a
  forged id is always `policy.approval_unknown` rather than silently ignored.
- `capability.policy.check` stages a call that needs approval (as `Session::policy_check`
  does), so the host can show it; it never runs it.
