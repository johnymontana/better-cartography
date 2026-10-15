# 0013. Revocable agent commit and native issuance admission

Status: accepted
Date: 2026-10-14

## Context

M3 #44 and #329 require Stop to prevent an uncommitted agent mutation even when
the call already holds `Engine.session` for SQL, schema validation or command
preparation. A Swift check or a cancellation call queued behind that lock cannot
provide this guarantee. Native picker callbacks may arrive after Stop, document
replacement or a manual edit. Stable UUID/revision pairs do not identify a session
incarnation, and identical approval payload hashes do not identify a run.

ADR 0012 keeps policy, schema validation and domain behavior in Rust, prohibits
turn-long transactions, and excludes host authorization plumbing from model tools.
Native package writes also retain ADR 0003's immutable snapshot and actual
NSDocument callback ownership; an issued write cannot be undone by a cancellation
acknowledgement.

## Decision

The trusted host creates an opaque `AgentRunControl` bound to the exact engine
session incarnation and document identity. It is absent from model arguments,
JSON schemas, transcripts and the capability manifest. Runtime forwarding passes
it explicitly for each invoke, approved replay, trusted request and native pending
entry. Stop revokes its small commit-admission mutex without acquiring
`Engine.session`. Reload, Save As, replacement and destruction invalidate prior
controls. Approvals retain private weak run ownership so delayed cleanup cannot
revoke a newer identical request or transfer an old grant.

The same control owns each #556 trusted constraint/context lease. The existing
schema, exact-request binding, provenance and fresh actual user-event watermark
rules prepare a private candidate policy state outside admission. Final admission
publishes that candidate and weak run ownership together. Stop refuses both the
lease and any unpublished event-watermark advancement. Runtime leases require
their originating controlled replay; generic invocation or grant cannot transfer
them. The opaque control supplies the trusted runner context scope without
replacing the independent native UI synchronizer's scope. Cleanup removes only
the old run's unused leases, including after Stop.

Preparation, Command.apply/revert, SQL, native I/O, callbacks and displaced-owner
destruction occur outside admission. History acquires the final permit only to
publish prepared state, revision, undo/history and committed-event metadata.
History prepares caller-sized labels, operation identifiers, change-sets, next
layer-revision metadata and destination vector capacity before admission. Its
final section moves that metadata and returns the displaced map for later Drop.
Stop before publication compensates the applied commands and restores Undo/Redo
stacks without a commit. Failed compensation reports actual integrity effects and
revision. Prepared database/DataLink pointer publication uses that same final
section, returning displaced owners for destruction afterward. Unused publication
closures release their pre-acquired metadata slots before compensation.

Jobs publish new identity and run ownership together before observer delivery;
their queued-to-running transition also checks the run guard. Journal delivery,
admission hooks and cancellation callbacks never hold the permit. An explicit
registration-aborted host callback releases the exact provisional resource
reservation after the locks are released, without inventing a terminal job.
Cancellation delivery uses a worker prepared before inference, while actual job
completion remains authoritative.
Explicit run cleanup uses `AgentRunControl.cancel_job` to select only a captured
owned registry/job identity, without `Engine.session` or a current-registry
fallback. An old control cannot cancel a colliding identity in a replacement
registry. Terminal cancellation keeps the ordinary registry's actual return state.
Caller-sized job strings and observer/journal event copies are prepared while the
registry table is serialized, before acquiring admission. The final section moves
the prepared records/events into reserved containers and changes bounded state.

Native effects prepare an opaque one-use issuance proof off MainActor, bound to
the normalized request, document incarnation, actual revision and host subeffect
key. MainActor claims only small run/clock locks immediately before AppKit
issuance. The typed operation/subeffect ownership key is hashed off the gate;
publication hashes only a fixed 32-byte digest, regardless of caller key size.
The authoritative clock advances at final History publication, including
Undo/Redo and external changes; commandless state publication advances its
generation without inventing a project revision. Delayed observers cannot revive
an old proof. Claim is the issuance linearization point. Actual engine New/Open/
Revert and similar effects still revalidate the issued incarnation and expected
revision under engine serialization before mutation, preserving a manual edit
that committed after claim. Issued NSDocument callbacks retain their actual result
or unknown-effect evidence after Stop.

The FFI and Session completeness inventories enumerate each host-only control,
forwarding and proof method explicitly with its reason. These endpoints cannot
be offered as model tools: authorization and cancellation ownership are host
runtime mechanisms, while ordinary operations keep their ADR 0012 rows.

## Alternatives considered

- Swift prechecks or cancellation through `Engine.session` arrive too late for
  calls already preparing inside Rust.
- Ambient per-document control lets later runs or model requests borrow authority
  and cannot distinguish same-UUID replacement.
- Holding cancellation admission through apply, compensation or AppKit makes Stop
  wait on SQL, native callbacks or filesystem I/O.
- Treating cancellation acknowledgement as rollback invents clean outcomes for
  failed compensation and already-issued external writes.

## Consequences

Native and headless clients share the same run guard and domain publication path.
The runner must install a revocable preparation/binding before asynchronous work
and atomically reject pending steer/model-switch transitions invalidated by Stop.
Native entries keep the originating binding; UI state contains no authority.
External adapters require staged publication or explicit owned issuance and actual
completion evidence (#579). Native change observers must preserve immutable
document/incarnation attribution and register each agent undo step once (#504).
These integration and native acceptance gates remain required; this decision
does not itself close #44 or #329.
