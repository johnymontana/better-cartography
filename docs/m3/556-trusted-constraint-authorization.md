# #556 Trusted user constraints and runner context authorization

Owner ruling: trusted `user_explicit` requests need no second approval, and production
runner context sync uses a trusted session scope. GitHub records the ruling in
[#556](https://github.com/johnymontana/better-cartography/issues/556#issuecomment-6171467435).
The amendment to ADR 0012 specifies the host trust boundary and exact request leases.

All authorization behavior lives in `carto-session::policy`; FFI only parses and forwards.
No model-callable authorization operation was added, and `rule_for` still stages an
ordinary model-authored constraint or host-context request. Source and event-id fields
are data until a trusted host attests a fresh durable user turn.

The host-only APIs are:

| Rust / FFI | Swift generated name | Result JSON |
|---|---|---|
| `authorize_user_constraint_request(request_json: String, user_event_id: i64)` | `authorizeUserConstraintRequest(requestJson:userEventId:)` | `{approval_id, operation_id, document_id, revision, user_event_id}` |
| `grant_host_context_scope()` | `grantHostContextScope()` | `{scope_id, document_id}` |
| `authorize_host_context_request(scope_id: String, request_json: String)` | `authorizeHostContextRequest(scopeId:requestJson:)` | same authorization receipt; `user_event_id` is null |
| `revoke_host_context_scope()` | `revokeHostContextScope()` | boolean |

`request_json` is the existing `InvokeRequest` wire object: `operation_id`, `arguments`,
optional `expected_revision` and `idempotency_key`. Authorize the original request before
adding `approval_id`. Attach the returned approval id to the unchanged object and call
`Engine.invoke_request`. The grant compares canonical normalized arguments and also
binds the unchanged key, document UUID and current revision. It runs once, is revocable,
and expires on revision/document changes. An explicit constraint add requires the same
positive host-attested event id and `user_explicit`; proposed constraints still need
ordinary approval. The same exact user-event request cannot mint another authorization.

The runner scope must remain in private trusted host state. It only permits minting an
exact host-built context request; it grants no ambient privilege to a model's tool call.
It survives revision changes in its document/session so a fresh host snapshot can be
synchronized, but every individual lease expires on revision changes. Detach revokes
outstanding sync leases. A changed/replaced document requires a new scope. A runner scope
cannot authorize constraints, file operations, downloads or protection changes.

#329/#331 implement the production call sites. They must take event ids from fresh actual
user events in the conversation store, never generated content, imported attributes,
compaction/reopen summaries or restored preference facts. No lease or scope is persisted.
Current native UI wiring does not yet exercise these calls; this issue supplies and tests
the shared engine/FFI contract and does not claim #329 or real-model qualification.

Prepared tests cover both claimed sources, a mismatched event, a changed payload/key,
replay, the one-use host path for add/set/remove, same-revision replacement by another
document, revision expiry, ordinary model context calls while the runner scope exists,
forged scope IDs, wrong-row scope use, revocation and scope invalidation on identity change.
An FFI regression exercises the same public request/receipt protocol.

Verification is pending the orchestrator's benchmark hold; no successful build/test
result is claimed yet. This evidence file replaces modifying #322's historical evidence
in accordance with the repository's per-issue evidence convention.
