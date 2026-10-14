# #629 Native document and host adapters

This stage completes the three shared package lifecycle rows left after #628 and
adds a typed app host for fourteen model-requestable #326 native rows. It preserves
`host-only` in the Rust manifest: ordinary standalone engine/CLI invocation of a
native row still reports unavailable. Four producer-only rows (canvas render,
published package location, terrain authoring permission and terrain close) remain
native UI synchronization paths, excluded from model-request dispatch. A request
cannot assert an OS write capability or a published package location.

## Shared engine behavior

`document.package.open`, `document.project.open_blank` and `document.package.save`
use the existing bounded, atomic package I/O implementation. Paths are absolute and
local. Policy and expected-revision validation precede dispatch. Failed candidate
loading preserves the old document. Replacement retires the old job registry only
when no queued/running/cancelling job remains, atomically closing registration so a
late prepared export cannot register in the retired registry. A failed initial
candidate package write restores the unchanged old registry's admission. Jobs are
never treated as finished merely because closing would mark them `unknown_effect`.
Registry quiescence is a logical job boundary, not proof that a cancelled GPU
command reached its fence. Terrain controller lineage prevents obsolete publication;
#639 retains resource grants through the actual worker/GPU/cache lifetime. Replacement
does not revoke those retained grants or claim instantaneous GPU teardown.

Replacement retains native scene/job hooks, job journal configuration and caller
origin; history, prepared edits, old authorization and old jobs do not carry over.
Reopening the same identity advances its revision. The old journal releases its
file lock before the replacement opens that identity's journal. `Engine.new_project`
now throws on busy replacement; callers observe refusal instead of silently losing
work. A specified initial CRS uses the ordinary CRS command, matching the CLI's
new-project setup, and can be undone in the fresh session until a reload.

`Engine.invoke_agent_for_document` and `invoke_agent_request_for_document` check
the immutable runner document UUID, set Agent origin, invoke and queue
committed events under one engine lock, then restore the previous origin before
releasing it. A same-revision replacement cannot redirect an action or stage its
approval in another document. Native preparation and native selection publication
use the same atomic UUID/revision boundary. No model argument selects an origin. Reversible project mutations
still use the existing command/Undo implementation.

## Native boundary

`Session.prepare_native_host_request_for_document` shares Rust registry/schema and policy
validation, resolves one `capability.registry.run` wrapper, validates both revision
checks and produces a private native preparation receipt. It executes no native
operation and grants no consent. Selection preparation pins one current explicit
layer (or asks), validates actual rowids and bounds tool feature selection at 500
IDs. It does not substitute a later host selection for the prepared one.

`NativeHostRouter` is bound to one document UUID. Its private pending entries bind
original arguments, expected revision and operation key; a completed retry returns
the actual old result, and a different payload with the same key is denied. The
receipt and opaque native permission are not model arguments, Codable authority,
transcript state or an ambient scope. Capacity is 256 per router; it refuses new
entries at that limit, rather than evicting old keys and permitting duplicate
external effects. Close invalidates new calls. A new document incarnation needs a
new router.

`MapDocument.nativeAgentHost()` exposes the explicit `DocumentNativeHostAdapter`.
It selects no key window or active document. Native file/save panels return actual
local URLs; unsaved-work confirmation happens before admission. The native client
then supplies the opaque permission through #329's immutable run/document/key
continuation. `NativeHostRouter` supplies the `AgentRunHost` methods plus
`revokeNativePermissions`; the integration conformance belongs with #329's runner
protocol. Native and metadata invokers can compose around this bound host.

The asynchronous bridge separates short admission, actual AppKit action and actual
completion. `NativeHostEffectHandle.beginEffect()` is claimed on MainActor immediately
before each issued action. Stop revokes queued claims and later batch actions. A picker callback cannot
reauthorize its old stopped request; a preparation that crosses Stop cannot mint
a late native pending entry. An
issued NSDocument write remains in flight until its real callback; Stop cannot turn
an actual save into Cancel or undo its external file. A save-then-close flow keeps a
document open after a new edit/identity change or Stop, while reporting the actual
completed save. No engine/router lock spans the AppKit await. #329 reconciles the
actual outcome through its serial evidence slot using the original operation key,
without retargeting or a blind retry.

Save and Save As use NSDocument's existing atomic/background writer. Native
save ownership remains held until the actual callback and excludes an overlapping
save from borrowing its binding. The actual background writer uses the frozen
UUID/revision when capturing its snapshot, so a replacement or edit before capture
refuses the write instead of saving a different document. After capture, immutable
metadata and file leases retain the original written contents through later edits.
 The callback
returns its immutable written UUID/revision receipt, distinct from the later live
engine state. `written_revision` is decimal text in the native result so every u64
remains exact; the ordinary outcome revision remains a typed u64 and uses the
originating document's live revision while it remains bound, or its written
revision after replacement. A late callback cannot borrow a replacement
document's revision. Import
children retain exact picker-selected paths and stable per-file keys, ordinary
policy approval and Agent origin. Partial import results identify every actual
outcome and preserve earlier effects. Copy SVG rechecks target/revision before
pasteboard publication. View/picker absence is a real failure, not success from a
void responder-chain selector.

## Verification and remaining gates

Checks passed on this branch on the MacBook Pro M3 Max, macOS 27.0.1 (26A434),
Xcode 27 (27A266a):

- `cargo fmt --all --check` and strict workspace/all-target Clippy.
- `CARGO_INCREMENTAL=0 CARTO_REQUIRE_GPU=1 cargo test --workspace`: 1,728 passed,
  zero failures, six ignored engine tests and two ignored doctests. This includes
  atomic same-revision/different-UUID replacement, actual bound save snapshots,
  job retirement/late registration, lifecycle/policy, selection rowids and static
  Session/FFI/CLI/native manifest coverage. Loopback fixture tests ran with the
  necessary local sandbox permission.
- Core and capability schema regeneration/checks; deployment-target and local-only
  guards. `Host/` is included in every local-only directory inventory with the same
  network/download/installer restrictions; no inference exception was added.
- Fresh debug XCFramework/UniFFI bindings, `xcodegen generate`, and full Xcode app
  and agent suites: 161 app tests plus 322 agent tests declared, one opt-in skipped,
  zero failures. The final receipt is `Test-BetterCartography-2026.10.14_13-51-52--0600.xcresult`.
  Native tests exercise actual NSDocument first save/Save As/write receipt and
  explicit same-named documents; router tests cover one-use permissions, exact
  replay, UInt64 bounds, Stop during preparation/open picker/before issuance/between
  batch claims, and real late callback evidence after edit/close/replacement.

The hostless test target compiles the app's actual native dependencies. Its explicit
empty `INFOPLIST_FILE` prevents XcodeGen recursively inferring the app's plist and
NSApplication principal class; the generated test bundle stays `BNDL` without app
principal/document declarations. The actual app plist and entry point are unchanged.

Exact-current-main local CI remains required before merge. #329 bound host conformance
and async continuation integration, #44 shared prepare/commit/Stop guard, and the
running-app computer-use checks remain open. No real-model/hardware/human acceptance
is inferred from deterministic tests. #326 and #629 must remain open until those
acceptance gates have actual evidence.

## Running-app check steps

Use the exact accepted app build and the native agent client supplied by #329/#45.
The developer must be idle before driving the GUI.

1. Create two maps with the same display name. In the first map's agent client,
   request Import Data. Choose the small square fixture. Verify only that map gets
   the layer, one Undo entry and an honest imported-file result. Repeat the same
   operation key through the deterministic harness: no second layer/picker.
2. Save the first map to a chosen `.bcarto`, then Save As to another location.
   Verify the written receipt, saved file and adopted UUID agree; the second map
   remains unchanged. Reopen both packages and compare contents/parent identity.
3. Cancel a picker/save decision. Verify no file/commit and a cancelled outcome.
   Prepare a destination request, edit the map before continuing, and verify stale
   refusal with no write. Attempt a different destination for the same exact
   package-save request: it must be denied.
4. Prepare a native permission, then close or replace its document. Completing it
   must not affect a front window or a different same-named map. A fresh run after
   replacement receives a new bound router.
5. Start an actual background save, then Stop the run. It remains in flight until
   its real callback and records the actual written receipt. Stop before issuance
   prevents the write. Edit/close while the callback is pending and verify evidence
   retains the written identity/revision; save-then-close keeps newer edits open.
6. Toggle the three view controls and open Projection through the target host.
   Verify target windows only. Select a layer/feature explicitly; stale/missing
   rowids ask/refuse without guessing. Copy SVG and verify actual pasteboard data.
7. With a queued/running export, try a document replacement. It must refuse without
   dropping the old registry/reservation or writing an optional candidate package.
   Finish/cancel the job to quiescence, then retry and verify hooks/Undo/revision.

Record exact app/engine heads, build receipts and hardware for these checks. The
manual native steps above are handoff instructions, not a claimed pass.

## Integration with admission and native resource scheduling

The round-12 integration retains the checked `Session.replace_document` boundary
alongside the registry admission snapshot and native frame accounting from #592
and #639. A rejected replacement preserves the previous frame refusal receipt;
a successful replacement clears it. The added FFI regression holds a running
job, verifies that both document identity and refusal receipt survive rejection,
then completes the job and verifies a quiescent replacement clears the receipt.
The two existing replacement tests now check the returned `Result` explicitly.
Peer review caught shared JSON replacement routes bypassing the legacy native
replacement helper. Frame invalidation and the registry mirror now update at the
common locked engine boundary when the actual registry instance changes. Six
invocation routes are covered for rejected and successful blank replacement,
with late old-frame completion rejected; a separate same-UUID package reopen
regression prevents document identity alone from hiding an incarnation change.

The hostless test target compiles the actual native source dependencies,
including the resource status view, while excluding the application entry point
and application Info.plist. All three capability-discovery exclusion inventories
retain both branches' host-only and admission-only APIs. Exact integrated CI and
native checks remain required; this paragraph makes no new pass claim.
