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

## Regression coverage

Drafted tests cover Stop before/after each owned checkpoint; existing-key replay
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

## Verification

This document currently records an implementation draft. No #579 Rust/AppKit
acceptance or exact merge CI receipt is claimed yet. `cargo fmt --all --check`,
source parsing, the local-only guard and deployment target checks have passed on
intermediate drafts. Mandatory strict Clippy, GPU-required workspace tests,
schema/manifest regeneration, fresh bindings, full Xcode tests, exact local-CI
train and running-app checks remain pending the coordinated build window.

The #44 foundation has separate evidence in `44-agent-commit-control.md`; its
results do not qualify this branch’s added staging/native paths.

## Native verification steps

After #637/#45 integration with fresh bindings, open two maps with the same name.
Use each document’s actual agent panel to select/import a small vector file and
symbol. Check that only the captured target changes, one Undo restores the vector
import, and repeating its operation key returns the original recorded outcome.
Use Save and Save As through the pending native permission, then reopen the actual
packages and compare their written UUID/revision with the receipts. Stop while a
picker is open and while a native save callback is held: the former issues no
write, the latter reports the actual callback and stops remaining batch work.
Close or replace the target before a late writer capture/New/Open/Revert dispatch;
confirm no closed/reopened document is retargeted. Inspect the real job record for
an unknown native callback; repeat its exact key and confirm no second write.
Native verification must record the actual build/hardware and observed results;
these steps are not a claim that the checks have run.
