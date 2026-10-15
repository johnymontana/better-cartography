# #672 Immutable interactive-preview dispatch scope

Stacked on the #44 foundation, including reviewed ledger correction `c1c1472d`.
The owner selected M3 Interactive Agent Preview; full-agent capability and
constraint enforcement remains M3.1. This branch adds the engine boundary for
the actual client-selected subset without changing the full manifest/schema.

## Contract

`Engine.beginAgentRunScoped(documentId:allowedOperationIds:refuseConstrainedMutations:)`
creates the same opaque, document/incarnation-bound revocable control. Allowed
IDs are selected by trusted Swift `AgentCapabilityScope` data once, before a run,
and resolve to immutable production registry rows. They are not model arguments,
saved authority, or a new manifest operation. `beginAgentRun` retains full mode.

Shared Session dispatch checks every direct and normalized nested call before
policy staging or a handler. Policy preview and native preparation use the same
checks. Actual registry list/describe respect the bound IDs. Approval grant and
replay preserve the originating scope; a prepared change-set or native child
cannot borrow a later full control. Final controlled domain publication can use
`check_agent_scope_for_control` to check its retained original control again.

When the host's preview rule is selected, a mutation is unavailable while any
actual `ConstraintRecord.is_live(currentRevision)` is true. Inactive and expired
constraints do not trigger this refusal. Reads remain usable. The typed state is
`preview-active-constraints`, owned by #602/M3.1; excluded operations report
`outside-interactive-preview`. Native manual edits/Undo/Save remain independent.

The sole source-specific exception is an exact current #556 host-context lease
minted by this opaque run's host method. The shared policy service verifies its
run ownership, document/revision/epoch, request binding, key and one-use lifetime.
A generic approval, native UI scope, another run, altered request or consumed
receipt cannot borrow it. The model-facing preview still omits host.context.set.

No schema/manifest row, outcome enum or deployment target changes. No native or
model qualification is claimed by this branch.

## Verification state

Implemented during the external-effects lane's exclusive build window. Formatting
and diff checks pass. Six Session and one actual FFI regression are added for
direct/nested/prepared/discovery boundaries, live/expired/inactive constraints,
approval replay/native preparation, exact trusted-context exception, Stop and
same-UUID replacement, including a permitted change-set wrapper containing an
excluded child step. The six actual Session regressions pass on the integrated
#579 source, zero failures in 0.15 seconds (`/tmp/m3-579-scope.log`). Its tested
scope module is byte-identical to this branch (SHA-256
`42e65fa28c5e2f8d7814c5216afa8068f80960b718ffe15b9d8c18741cb4cd53`).
The integrated #579 source at `9d55adbf` (engine tree
`e24be6a4cca1bd75f2547dfe1ecb429e7d403714`) also passed strict workspace Clippy,
formatting and 1,861 GPU-required workspace tests plus one subprocess test, with
no failures. Those include the actual FFI scope regression. Debug bindings were
generated from implementation-identical engine source at `88cf1b74`; their
provenance is `/tmp/m3-579-bindings-provenance.json`. The static library SHA-256 is
`2f08fa2ddeccfdeccf83b0b860bb7b949e32ed9d8472d4e908dd3c45b7e9a85b`;
the generated Swift SHA-256 is
`a0223d5213143e8c21e4cc817831a74a723f158a6c936589f21b60d54488fe36`.
Its full hostless Xcode run passed 165 native and 355 CartoAgent tests, with one
opt-in interrupted-download test skipped (`/tmp/m3-579-xcode.log`).

These are integrated receipts, not a separate build of this narrower branch.
The exact current-main merge train remains required. The actual #637 Runner and
#45 native preview consuming this endpoint are still being verified; a Swift
catalog filter alone does not satisfy their acceptance.
