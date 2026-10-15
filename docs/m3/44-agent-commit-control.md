# #44 Revocable engine commit admission

Foundation rebased onto verified CI13 main `25c0d7e8a14665f10e7f7b4fd5aa21913c6d556a`.
This supplements the prepared change-set implementation in
`44-agent-changesets.md`. It does not close #44 or #329.

## Problem and boundary

A Swift precheck cannot stop a domain call that has already entered Rust and holds
`Engine.session` while validating a style, running SQL or preparing metadata. A
cancel operation that also needs that mutex arrives after the edit has committed.
The run must instead own a revocable admission object independent of that mutex.

The native-only object is bound to the actual document UUID and session replacement
epoch. It is absent from InvokeRequest, argument schemas and the manifest. Reload,
Save As, session replacement and destruction invalidate old controls; another engine
with an identical project UUID cannot use one.

## Implemented draft

- `carto_core::command::CommitControl` owns the small cancellation/publication mutex.
  Preparation, Command.apply, Command.revert, metadata, SQL, native I/O, callbacks and
  displaced backup-owner destruction happen outside it. Only the final in-memory
  publication of revision, history and committed-event metadata holds its permit.
- History checks before application and at final publication. When Stop won before
  commit, it compensates the uncommitted command/group without a revision, undo step
  or event. Failed compensation records the actual integrity revision/evidence and
  returns an error. It does not invent a clean cancellation.
- Undo/Redo compensate the commands actually traversed, restoring the transaction to
  its original stack on clean cancellation. A failed compensation preserves actual
  effects through the established integrity path.
- `History.transaction_for_with_publication` lets a prepared importer move its
  database/DataLink pointers in the same final permit that records its real project
  commands, revision and event. Source import/copy, style/extent work, try_clone and
  slot acquisition precede this call. Publication moves only prepared pointers and
  returns displaced owners; empty command groups refuse without calling it. Release
  a pre-acquired DataLink slot guard after pointer moves inside publication, so redo
  backup cleanup can lock the link after permit release. Destroy old DB owners later.
- `Session.invoke_agent_controlled` validates the UUID/epoch under serialization and
  installs/restores a guard for one invocation, including nested registry dispatch.
  A late read/no-op is cancelled; already published edits/state and actual job
  identities keep their real result.
- Context/constraints build their replacement state before a bounded swap. Prepared
  change-set insertion returns an evicted snapshot owner for destruction outside
  the permit. A cancelled commit is recorded cancelled; a cancelled compensation
  retains the actual committed change-set for a later explicit revert.
- Approval staging and grant publish bounded prepared memory. Controlled grant
  validates the same run epoch atomically; an equal-revision replacement with an
  identical pending binding cannot inherit an old run's authorization. Private
  weak run ownership accompanies pending/granted metadata without changing JSON.
  A newer run's identical payload/revision needs its own decision; an older run's
  deferred cleanup cannot revoke it. Successful replay consumes ownership.
- New registered jobs publish queue identity and run ownership together before
  observer delivery, after admission and metadata slots are acquired. Stop during
  admission publishes no job. A required registration-aborted host callback releases
  the exact provisional bridge reservation after the locks are released, without a
  synthetic terminal event. JobHandle also guards queued-to-running and polls the
  run while held, so delayed cancellation delivery cannot start work after Stop.
  The token acknowledges commit
  revocation before asynchronous journal/observer cancellation. The worker is
  created during run preparation, which fails if creation fails; Stop queues one
  bounded batch and never creates a thread or waits for delivery. Existing retry jobs
  keep their actual identity. Controls are bounded at 64 live objects per session;
  dropped ones are weakly pruned, and owned job links are bounded at 256 per control.
- The controlled runtime explicitly refuses unaudited action paths. File/vector/
  standalone database/assets/joins need #579 staging; presentation/settings and
  render-control paths need their own #44 admission. Native/CLI implementations
  remain usable through their existing declared contracts. These refusals are
  temporary integration work, not completion of the M3 coverage gate.
- Native issuance is prepared off MainActor as an opaque one-use proof of the
  normalized request, document incarnation, revision and host subeffect key.
  `claim()` uses only the run gate and a tiny authoritative revision clock, with
  no Engine.session lock. History advances the clock at final Apply/Undo/Redo/
  external publication; short state publications advance its generation without
  inventing a project revision. Observer delays cannot make an old proof current.
  Actual engine New/Open/Revert effects still call `validate_native_effect` under
  serialization before mutation. A manual commit after claim is preserved. Save
  retains its bound snapshot and actual callback contract; claim linearizes
  issuance and never holds a mutex through AppKit or filesystem I/O.

## Host API

The FFI object is `AgentRunControl`:

```swift
let control = try engine.beginAgentRun(documentId: capturedDocumentID)
control.stop() // no Engine.session lock
control.isStopped()
control.documentId()
try engine.invokeAgentControlled(control: control, operationId: id,
    argumentsJson: arguments, expectedRevision: revision, idempotencyKey: key)
try engine.invokeAgentRequestControlled(control: control, requestJson: exactRequest)
try engine.grantAgentApproval(control: control, approvalId: pendingID)
engine.revokeAgentApproval(control: control, approvalId: unusedID)
engine.revokeAgentApprovals(control: control) // deferred cleanup, exact owner only
try engine.prepareNativeHostRequestControlled(control: control, requestJson: request)
let proof = try engine.prepareNativeEffect(control: control,
    requestJson: request, effectKey: hostSubeffectKey) // off MainActor
proof.claim() // typed issued/stopped/replaced/stale/state-changed/already-issued
```

These are declared Rust/UniFFI signatures; regenerated Swift bindings and their
integration checks are still pending. The per-run invocation binding must keep the
object private, pass it explicitly for model calls/replays/trusted requests, and
revoke it before waiting for an action slot. A shared ambient router control is not
permitted. Native pending entries retain the originating binding; their effect
handles forward controlled child imports and approvals. UI state never holds this
authority. Already-issued NSDocument saves keep #629's actual callback semantics.
`NativeHostRunInvoker` declares the private Swift invocation/preparation/approval
surface; its concrete Engine binding retains the control and queues cleanup after
immediate Stop. Its `prepareEffect` returns a `NativeHostEffectClaim`. These
declarations still need integration with final #629 source and regenerated
bindings; they are not a generated-binding receipt.

Crate-private staged adapters can capture `active_agent_run`, validate with
`check_agent_control`, and record only owned issued memory through
`claim_agent_external_effect`. Actual external I/O occurs afterward and its real
completion remains authoritative.

## Verification completed

Final foundation source `caeaec08e7dab1545f54f192aec617a2d48401ce` on that
accepted main passed:

- `cargo fmt --all --check`, strict workspace/all-target Clippy, and GPU-required
  `cargo test --workspace`: **1,790 top-level tests plus one isolated FFI child**,
  zero failures/eight existing ignored tests
  (`/tmp/m3-44-accepted-main-clippy.log`,
  `/tmp/m3-44-accepted-main-workspace.log`). A first sandboxed run could not bind
  the localhost tile-fixture servers; the full unsandboxed run passed unchanged.
- Actual Debug engine packaging and generated Swift verification of
  `AgentRunControl.cancelJob`, both controlled #556 mint methods, `beginAgentRun`
  and required `registrationAborted`
  (`/tmp/m3-44-accepted-main-bindings.log`). No generated artifact is committed.
- Full hostless Xcode scheme: **164 native tests and 345 CartoAgent tests pass**,
  with one opt-in interrupted-download test skipped
  (`/tmp/m3-44-accepted-main-xcode.log`). The original app/bundle identity is kept.
- The full Swift package runner compiled the same actual bindings but failed ten
  existing admission/pressure wall-clock checks while unrelated synchronous engine
  and schema fixtures stalled suites together for roughly twelve seconds
  (`/tmp/m3-44-accepted-main-swift.log`). Isolating the two affected admission suites
  passes all **21 tests in 2.199 seconds**, unchanged
  (`/tmp/m3-44-accepted-main-swift-admission.log`); the full Xcode result also passes
  them. This package-run scheduling result is retained, without relaxing timers.

Earlier foundation receipts below establish the progression and negative control;
their older test counts are not the current accepted-main totals.

On tested foundation `2a7c778a`, after rebasing onto CI12, with immutable cache seeding,
`CARGO_INCREMENTAL=0`, and `CARTO_REQUIRE_GPU=1` for engine checks:

- Full workspace `cargo test --workspace` passes: **1,777 top-level tests plus
  one isolated child test**, zero failures, eight existing ignored tests
  (`/tmp/m3-44-workspace-tests.log`). Earlier aggregate 1,778 included that child.
- Strict workspace Clippy and formatting pass (`/tmp/m3-44-workspace-clippy.log`).
- Core passes **172 tests** (`/tmp/m3-44-core-clock-full.log`). This includes
  authoritative Apply/Undo/Redo/external clocks before event drain and actual
  compensation/backup cleanup acquiring an unused publisher's released slot.
- **16 focused Session/FFI regressions** pass (`/tmp/m3-44-session-ffi-focused.log`):
  old controls after same-UUID reload/Save As/foreign engine, bounded controls,
  actual short-state/grant refusal, old-cleanup/new-stage/new-replay overlap,
  held admission/registration/cancel delivery, no unpublished job/reservation,
  Stop storms already inside Rust, native claim/manual publication orders before
  observer delivery, final mutation rejection, one-use/scope checks, commandless
  invalidation and omitted native revision/registry-wrapper freezing.
- Completeness inventories pass **26 tests**, with exact host-only exclusions
  explained in ADR0013 (`/tmp/m3-44-ffi-inventory.log`,
  `/tmp/m3-44-session-inventory.log`). No manifest/schema row or pin changed.

Original core guard head `3157b78f` also established the following negative
control, retained because the final admission behavior is unchanged:

- Core formatting is clean; strict `cargo clippy -p carto-core --all-targets --
  -D warnings` passes (`/tmp/m3-44-core-clippy.log`).
- `cargo test -p carto-core` passes **170 tests, zero failures/ignored**, seven
  binaries including doctests (`/tmp/m3-44-core-full.log`).
- Seven focused cancellation/publication tests pass. They gate an actual command
  after application, issue 32 concurrent Stop calls before releasing it, exercise
  single/group compensation, failed compensation, both Undo/Redo stack directions,
  reentrant Stop from discarded redo backup Drop, prepared DB pointer refusal and
  empty-publication refusal (`/tmp/m3-44-core-tests.log`).
- Negative control: disabling final admission makes the actual gated Stop-storm
  test fail on its expected-cancelled assertion, exit 101. It does not merely fail
  to compile (`/tmp/m3-44-core-negative-control.log`). Restored source passes all
  seven focused tests (`/tmp/m3-44-core-restored.log`).

## Required next checks and integration

- The subsequent source correction prepares registration/start job events before
  admission, including caller-sized strings. A drafted pointer-identity regression
  verifies publication moves the existing record/event buffers; the gated aborted
  admission regression now carries large metadata. Both pass in the final foundation.
- Controlled #556 constraint/context mint wrappers now prepare the same policy
  rules off the gate and publish exact weak run ownership with the candidate
  lease/event watermark. Generic invocation/grant cannot transfer runtime leases;
  stopped-run cleanup preserves later leases and independent native UI scopes.
  Four Session and one public FFI regressions are drafted for actual event rules,
  final-mint Stop, overlapping runs, and same-UUID reload/Save As. These changes
  pass in the subsequent workspace receipt: **1,783 top-level tests plus one
  isolated child**, zero failures/eight ignored
  (`/tmp/m3-44-trusted-jobs-workspace.log`). Strict workspace Clippy passes
  (`/tmp/m3-44-trusted-jobs-clippy.log`). No events are synthesized.
- Final metadata audit also prepares History labels, operation IDs, change-sets,
  layer-revision map and vector growth before admission, returning displaced map
  owners afterward. A core regression proves existing buffer/node identity for
  megabyte strings and 4,096 changed layers; all **173 core tests** pass
  (`/tmp/m3-44-prepared-core-tests.log`). Native ownership now hashes a typed pair
  off the gate and inserts only its fixed 32-byte digest, avoiding caller-sized
  hashing and newline ambiguity. Final workspace Clippy passes
  (`/tmp/m3-44-prepared-clippy.log`). Final workspace repeat at `b483885` passes
  **1,785 top-level tests plus one isolated child**, zero failures/eight ignored
  (`/tmp/m3-44-final-workspace.log`). Actual Debug bindings package successfully
  from that source (`/tmp/m3-44-bindings.log`), with both controlled trusted mint
  methods and required `registrationAborted` callback verified in generated Swift.
- A subsequent scoped-cancellation correction adds `AgentRunControl.cancel_job`
  and its FFI/private Swift forwarding. It selects only a captured owned registry,
  without current-session routing. The actual same-UUID reload/colliding replacement
  job-ID regression passes (`/tmp/m3-44-owned-cancel-tests.log`); terminal/unknown
  outcomes remain actual. Final mandatory Rust gates, actual generated bindings
  and the complete Xcode suite for this endpoint pass as recorded above.
- Independent review found one remaining change-set publication allocation:
  inserting a prepared ledger record could grow the entries/retry-key map and
  clone an evicted ID under admission. The correction prepares capacity and that
  retained key before admission, moves the prepared key/entry at publication,
  and returns the displaced snapshot for later destruction. The exact retained
  ID now has the declared 128-character bound, including whitespace; previously
  only its trimmed form was counted. Three new regressions cover container/key
  ownership across retry-map growth, public padded-ID refusal, and gated Stop
  after preparation preserving records, retry keys, revision and events.
  Reading review and formatting pass. These new tests await the current #579
  exclusive build window; the preceding totals are for `caeaec08`, not this delta.
- Exact-train local CI remains required before merging. Both Swift
  admission-abort/FIFO/late-wrong-registry regressions pass in the full Xcode suite.
- #329 must acquire and use the actual control through its per-run host binding.
  UUID-only forwarding in the published core does not satisfy this gate.
- #579 must deliver staged external effects and prepared imports, replacing their
  temporary controlled-runtime refusals.
- #504 must stamp immutable event document identity/epoch, mirror Agent commits
  into NSUndoManager/state/dirty tracking, and perform the native blue/red/green
  acceptance. Native child adapters must register undo exactly once.
- No real-model, GUI, device-size or performance qualification is claimed here.
