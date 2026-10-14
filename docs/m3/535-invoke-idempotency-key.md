# #535 Thread the idempotency key through Engine.invoke and carto capability invoke

## What was already on main (#43 round 1, not redone)

- `Arguments::idempotency_key()` / `set_idempotency_key` (`capabilities/registry.rs`), set by
  `Session::dispatch` from `InvokeRequest.idempotency_key` before the policy gate.
- `capability.registry.run` (`capabilities/adapters/meta.rs`) builds the inner request with the
  outer key; test `invoke::tests::idempotency_key_reaches_the_handler_through_run`.

Those cover issue tasks 2 and 3 and acceptance bullet 2. This branch adds the two missing entries.

## What shipped

- `engine/crates/carto-session/src/invoke.rs`: `InvokeRequest::with_idempotency_key(self,
  Option<String>) -> InvokeRequest`, an additive builder. `from_json` keeps its three arguments and
  still yields `idempotency_key: None`. The key is #324's `OperationKey.description`, opaque: never
  parsed, trimmed, length-checked or rejected (`Some("")` is passed as given). New test
  `same_key_twice_is_the_same_job`: the same key dispatched twice to the test-only fake job row
  (`agent.fake_job.run`, which echoes the key as `job_id`) returns the identical
  `job_started` outcome, and so does a third call through `capability.registry.run`; an empty key
  is passed as given; `None` gives `fake::JOB_ID`.
- `engine/crates/carto-ffi/src/capability.rs`: `Engine::invoke(operation_id, arguments_json,
  expected_revision, idempotency_key: Option<String>)`. The key is the last parameter so #322 can
  append approval parameters after it. Generated Swift:
  `invoke(operationId:argumentsJson:expectedRevision:idempotencyKey:)`. No Swift caller exists yet
  (#502). Existing tests pass `None`; new test `idempotency_key_is_accepted_at_the_ffi`: a keyed
  `document.revision.get` returns the same outcome text as the unkeyed one, an empty key too, and
  a keyed `capability.registry.run` succeeds.
- `engine/crates/carto-cli/src/capability.rs`: `carto capability invoke … --idempotency-key KEY`
  (same flag name as #497's `carto export --idempotency-key`). Output and exit status unchanged.
  New test `carto-cli/tests/capability.rs::invoke_accepts_an_idempotency_key`.
- `docs/adr/0012-capability-registry-and-operation-contract.md`: dated "Amended 2026-10-13 (#535)"
  paragraph appended to "Registry ownership and `invoke`" (nothing else touched).

No manifest row, argument, binding or schema changed; `capability.registry.run` keeps its three
arguments, the key is request metadata. `schemas/` is not regenerated and `--check` passes.

## For `docs/m3-status.md` at merge (not edited on this branch)

Append to "Engineering contracts to preserve":

- `Engine.invoke(operation_id, arguments_json, expected_revision, idempotency_key: Option<String>)`
  (Swift `invoke(operationId:argumentsJson:expectedRevision:idempotencyKey:)`) and `carto capability
  invoke … --idempotency-key KEY` carry #324's `OperationKey.description` opaque and unchanged to
  `Arguments::idempotency_key()` and through `capability.registry.run`; #502 passes it on every
  tool call, #497 maps it to `JobRequest.idempotency_key` (#535).

## Verification

From `engine/`:

- `cargo fmt --all --check`: clean.
- `cargo clippy --workspace --all-targets -- -D warnings`: clean.
- `cargo test -p carto-session invoke`: 11 passed (includes `same_key_twice_is_the_same_job`).
- `cargo test -p carto-ffi capability`: 5 passed (includes `idempotency_key_is_accepted_at_the_ffi`).
- `cargo test -p carto-cli --test capability`: 3 passed (includes `invoke_accepts_an_idempotency_key`).
- `cargo run -p carto-session --example capabilities -- --check`: `up to date` for both files.
- `cargo test --workspace`: 1409 passed, 0 failed.
- CLI smoke: `carto new /tmp/c535.bcarto --name Demo --crs EPSG:8857`, `add` Natural Earth
  countries, `carto capability invoke /tmp/c535.bcarto document.info.describe --idempotency-key
  op:cli:1` → one `success` line, exit 0; `render` (1600×1000 PNG, inspected) and `export` SVG.

From the repository root:

- `make bindings`: generated Swift
  `func invoke(operationId: String, argumentsJson: String, expectedRevision: UInt64?, idempotencyKey: String?) throws -> String`.
- `make app`: `** BUILD SUCCEEDED **`. `make app-test`: `** TEST SUCCEEDED **`.

## Deferred

- Acceptance "same `job_id` back through `Engine.invoke`": the fake job row is `cfg(test)` in
  carto-session and `Session::dispatch` / `Registry::with_fakes` are crate-private, so the fake-echo
  round trip lives in carto-session's tests; the FFI and CLI tests show only that the key is
  accepted and the outcome unchanged. No feature flag or production fake row was added. Follow-up:
  when #497 (PR #533) lands its first implemented `kind: job` row, add an FFI test calling it twice
  through `Engine.invoke` with the same key and asserting the same `job_id`, and the matching
  `carto capability invoke --idempotency-key` check.
- No in-app check: there is no Swift caller until #502. `make bindings` / `make app` verify the
  generated signature compiles.

## Contract deviations

None. `docs/m3-status.md` is left to the orchestrator per the shared-file rule; the bullet text is
above.
