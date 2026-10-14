# #44 Revocable engine commit admission

Work in progress, based on verified main `3485c85e99f126e2657312883f503b86a9429230`.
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
- New registered jobs attach to the run. Either Stop sees the job or attachment
  notices Stop and cancels the newly created ticket. The token acknowledges commit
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

On original core guard head `3157b78f`, with immutable cache seeding and
`CARGO_INCREMENTAL=0` (the subsequent revision-clock additions remain untested
during the CI12 build hold):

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

- Session/FFI source is **not yet compiled or tested**. Its regressions cover old
  controls after same-UUID reload/Save As/foreign engine, bounded control lifetime,
  commandless state refusal, identical replacement approval bindings, actual shared
  grant publication, old-cleanup/new-stage/new-replay ownership overlap, real gated
  registration/cancel callbacks, and FFI Stop storms while Rust owns Engine.session.
- Subsequent clock/native-proof regressions are drafted, including actual held
  manual application before publication, both claim/publication orders before
  observer delivery, final mutation rejection, same-UUID replacement, one-use
  claims, scope mismatch and commandless state invalidation. They are untested.
- Full workspace fmt/Clippy/GPU-required tests, generated bindings and exact-train
  local CI remain required after the current CI12 benchmark hold.
- #329 must acquire and use the actual control through its per-run host binding.
  UUID-only forwarding in the published core does not satisfy this gate.
- #579 must deliver staged external effects and prepared imports, replacing their
  temporary controlled-runtime refusals.
- #504 must stamp immutable event document identity/epoch, mirror Agent commits
  into NSUndoManager/state/dirty tracking, and perform the native blue/red/green
  acceptance. Native child adapters must register undo exactly once.
- No real-model, GUI, device-size or performance qualification is claimed here.
