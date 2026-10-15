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

Qualified with the #579 foundation's engine tree
`e24be6a4cca1bd75f2547dfe1ecb429e7d403714`: formatting and strict workspace Clippy
pass, GPU-required workspace tests pass **1,861 top-level plus one isolated child
test**, and all six focused scope tests pass (`/tmp/m3-579-scope.log`). Fresh actual
Debug bindings contain `beginAgentRunScoped`; the full hostless Xcode suite passes
**165 native and 355 CartoAgent tests** using them (`/tmp/m3-579-xcode.log`).

The five Session and one actual FFI regressions cover
direct/nested/prepared/discovery boundaries, live/expired/inactive constraints,
approval replay/native preparation, exact trusted-context exception, Stop and
same-UUID replacement, plus actual allowed-wrapper/excluded-child checks. Exact
local CI and #637/#45 production consumption remain pending; a Swift catalog
filter alone does not satisfy this issue. This does not claim local model, human
or hardware qualification.
