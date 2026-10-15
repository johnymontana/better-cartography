# #579 External staging, native checkpoints and unknown outcomes

## Contract

A document change-set has `rollback_scope: "document-only"`. Its compensated
Commands, project revision, Undo entry, and data publication form one document
commit. Published package/database/asset/export files and downloads are separate
external checkpoints. Undo or selective revert never promises to erase those
files. The engine still rejects external-output rows inside a project-only
change-set rather than opening a History transaction across rendering, I/O, a
picker, or inference. An agent performs that stage through the shared job API with
its stable operation key; job records carry the operation ID, key, outputs,
actual state, and recovery directory. Model installation stays outside inference
and outside this engine transaction contract.

A repeat key inspects the original job before reading or preparing its input.
Completed work is returned from recorded evidence. Failed, cancelling, or
`unknown_effect` work is surfaced for inspection; it is never silently run again.
Changing a key is a new explicit operation, not an automatic recovery strategy.
An unknown native checkpoint also survives through the existing cross-process
journal. Its normalized original request, source UUID/revision and actual native
destination are retained; a different request with the same key is denied.

## Implementation

- Vector/file imports prepare an owned private DuckDB candidate. The first unused
  deterministic table stem preserves the initial import recipe; collisions use
  `_2`, `_3`, etc., preserving existing layer data and Undo/Redo.
- Joins, including mixed data change-sets, prepare one private database and staged
  DataLink. The History publication callback swaps the prepared database, shared
  DataLink and data revision before recording the project revision/Undo/event in
  the same short permit. SQL, connection creation, callbacks, and displaced-owner
  destruction occur outside that permit. Existing column backups and selective
  restores follow the actual shared DataLink through later imports and Save As.
- Standalone database import, saved assets and package saves prepare full private
  outputs and claim an owned issued checkpoint. Unsaved assets move their already
  prepared owner into memory; no large clone or destructor runs under admission.
- Legacy raster/SVG and unified map exports share the staged publisher. All image,
  linked SVG image, world and projection files are prepared privately. Job queue
  publication and run ownership are atomic before observers see the identity.
- File publishers serialize with one process-wide lock outside engine/commit
  locks. They pin authorized parent identity/canonical alias and publish with
  directory-FD-relative exclusive renames or atomic exchanges. Directory creation
  uses `mkdirat` and refuses traversal/symlink descendants. A nested streamed
  fingerprint detects same-length package changes. The actual displaced owner
  is verified after exchange; mismatch or uncertain durability retains recovery
  and reports unknown instead of deleting the only backup.
- A failed rename records any already-created public parents as actual external
  outputs. It does not report a clean cancel or delete directories another actor
  might be using. A failed private candidate cleanup preserves its recovery path
  and diagnostic without publishing candidate SQL tables into the live database.
- `NativeHostRouter.bindAgentRun` creates a private per-run invoker. Each pending
  request retains it; UI receives only a one-use decision permission. Child
  imports and approvals use that exact invoker off MainActor, and the next child
  revision is the previous child’s actual success revision. Stop in one run does
  not revoke another run’s permissions or cancel jobs in a replacement registry.
- Before each native effect, an opaque proof is prepared off MainActor. Its final
  claim uses only the tiny control/clock/atomic ownership gates. New/Open/Revert
  revalidate UUID, incarnation, revision and one-use application under the actual
  engine lock, through the existing document handlers. Native close advances the
  host epoch so a late replacement or writer capture cannot borrow a closed or
  reopened document. Its cached opaque lifecycle token never acquires the engine
  session on Close, including when no agent adapter was initialized. Terrain
  cleanup runs off MainActor against that captured token and cannot affect an
  equal-UUID replacement. Context preparation and native writer snapshots also
  recheck the epoch at their final owner publication; refusal formatting and old
  owners are handled after releasing the gate.
- Native saves register/admit/start an exact run-owned job off MainActor before
  final issuance. Their proof remains in the actual nonisolated writer until it
  captures an epoch-bound immutable package snapshot. The real NSDocument
  callback reconciles the job off MainActor. An already retained snapshot may
  finish after Stop/close; this does not claim the external write was undone.
  Missing or mismatched writer receipts remain unknown with raw callback evidence.
- Captured registry receipts seal new registration and held-job start immediately
  on Close, then retain the original observer, journal and physical handle ownership
  through actual completion. Logical `unknown_effect` never proves worker teardown.
  The actual closed save callback can reconcile its original known result without
  updating a replacement registry. Old same-registry cleanup cannot clear a newer
  attachment or count its jobs. Quiescent retired registries are pruned off the
  identity mirror rather than retained through every document replacement.
- Ordinary native Save also captures its source epoch. An already prepared output
  can finish after Close, but a late writer capture or Save As identity adoption
  cannot revive the closed source, old controls, or old job admission. Successful
  Save As publishes prepared identity/history/ledger owners together before the
  displaced owners are destroyed.

## Enabled preview scope

The owner-approved M3 Interactive Agent Preview uses the immutable host-selected
scope from #672, consumed by #637/#45. The preview exposes inspection and selected
reversible style/view operations; it excludes staged file/native/external automation
rows. These exclusions are enforced by shared Session dispatch, including nested
registry calls, policy staging, discovery and actual change-set child steps. Live
constraints refuse preview mutations. A catalog filter alone is insufficient.

This foundation does not count full-capability parity, broad external automation,
corpus/human/model/hardware qualification or #509's actual 16 GB acceptance as
passed. Those requirements remain under M3.1/#50. Native manual imports, Undo,
Save, Save As and Close retain their production behavior. The picker import's
existing explicit Undo registration remains until #504 installs the actual Agent
event owner; #504 then removes that exact compatibility callback to prevent a
duplicate native Undo unit.

## Regression coverage

Automated tests cover Stop before/after each owned checkpoint; existing-key replay
without source reads; legacy and unified export cancellation preserving old
outputs and companions; same-UUID replacement; native manual edits after claim;
one-use failed native application; close rejecting late snapshots/replacement
while retained output survives; persisted native unknown replay after restart;
scoped picker/child Stop; a large unsaved asset held before publication; join/data
snapshot compensation across later DB swaps; data redo destruction after a
failed transaction; deterministic table-name collisions; private cleanup failure;
same-length nested package edits; proof-to-exchange races; directory parent alias
changes, including after the last path check; and actual parent-creation effects
when final rename fails.
Captured-registry tests additionally cover pending admission, held starts, original
journal/observer completion after Close, same-registry owner replacement, logical
terminal records with live physical handles, bounded repeated equal-UUID reloads,
and real terrain cancellation through the captured lifecycle. Native bridge tests
gate snapshot delivery while verifying immediate Close and process-wide retention
of issued work. The late Save As adoption and full-clock context checks each have
a deliberate disabled-guard negative control.

## Verification

On source `d9aef3dd` (the later `88cf1b74` changes only Swift close handling), the
engine tree `e24be6a4cca1bd75f2547dfe1ecb429e7d403714` passes:

- `cargo fmt --all --check`, strict workspace/all-target Clippy, and
  `CARGO_INCREMENTAL=0 CARTO_REQUIRE_GPU=1 cargo test --workspace`: **1,861
  top-level tests plus one isolated child test**, zero failures/eight existing
  ignored tests (`/tmp/m3-579-clippy.log`, `/tmp/m3-579-workspace.log`). Loopback
  fixture binding requires the authorized unsandboxed test run.
- Six focused #672 Session/FFI scope tests pass (`/tmp/m3-579-scope.log`).
  Actual change-set wrappers cannot imply permission for excluded child steps.
- Three disabled-guard negative controls fail their named real assertion and pass
  when restored: cached Close acknowledgement while Engine.session is held;
  same-revision manual context change after native claim; and late Save As identity
  adoption after captured Close (`/tmp/m3-579-negative-controls.log`).
- Schema/manifest regeneration, local-only inference guard and equal 27.0 deployment
  target checks pass. No generated package or build artifact is committed.

Fresh actual Debug bindings were generated from clean source `88cf1b74`; provenance
is `/tmp/m3-579-bindings-provenance.json`. The static library SHA-256 is
`2f08fa2ddeccfdeccf83b0b860bb7b949e32ed9d8472d4e908dd3c45b7e9a85b`,
the generated Swift SHA-256 is
`a0223d5213143e8c21e4cc817831a74a723f158a6c936589f21b60d54488fe36`,
and the generated header SHA-256 is
`9d3536d3cd69b40c1fa6d3cf95e5fbaf46816e023ad7ad0f39225322db469948`.
The package includes actual scoped controls, native effect/checkpoint proofs,
captured lifecycle and registration receipts; these are not substitute test APIs.

The full hostless Xcode scheme passes **165 native tests and 355 CartoAgent tests**
with one opt-in interrupted-download test skipped (`/tmp/m3-579-xcode.log`). It
uses the actual fresh package above. Final Swift fixes place the native save
preparation closure on both handle factories, preserve the existing picker dirty/
Undo assertion, and use exact captured-registry physical evidence before removing
admission counts. Close never releases a held job. The genuine live-owner count
regression and scheduling bounds remain unchanged.

Exact-current-main local-CI and running-app checks remain pending. This branch is
based on accepted `25c0d7e8`; the dependency train must include #669 and #672's
qualified shared scope source before #637/#45 consume the production methods.

The #44 foundation has separate evidence in `44-agent-commit-control.md`; its
results do not qualify this branch’s added staging/native paths.

## Native verification steps

With fresh bindings, open two maps with the same name. Manually import a small
vector into one document; check that it becomes dirty, only that document changes,
Undo removes the layer, and Redo restores it. Save, reopen, Save As, and compare
the actual document contents/identity. Close each document while a terrain request
or pending native decision exists; Close should acknowledge promptly and a late
callback must not edit the other or reopened document.

After #637/#45 integration, exercise the actual preview Chat on the imported map:
inspect layers, change an enabled style/view property, Stop, Undo and Redo, then
save/reopen. Verify that excluded external automation is unavailable. Record the
actual build/hardware and observed results; these steps are not a claim that the
checks have run. The broader native picker/batch/save checkpoint automation tests
remain retained for M3.1 UI consumption and are covered here by automated scoped
adapter, actual writer, journal and cancellation regressions.

## Foundation train alignment

Before the exact current-main train, #676 (`c80015e3`) was merged into this branch.
Its overlapping run-state allocation/native-save export and change-set ledger fixture
were resolved to the already-qualified #579 source: the engine and app trees are
byte-identical to `9d55adbf`. The scope evidence takes #676's fuller integrated
receipts. This ancestry/documents alignment adds no implementation or native
qualification; the exact train remains required before merge.
