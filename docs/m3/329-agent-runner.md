# #329 Shared agent runner

## Current status

The shared runner is compiled and verified against the actual #669/#672/#579
engine control and native staging source. #637 is stacked on #675 so its review
diff is Runner-only. #329 remains open: the owner selected M3 Interactive Agent
Preview; native Chat and automatic dirty/Undo/save integration remain #45/#504.
Full-agent capability, command-bar/headless and qualification gates are M3.1.

## Runtime and authority

One `AgentRunner` belongs to an explicit document and conversation. Every run
retains one private `AgentRunBinding`, minted through required
`AgentRunHost.beginRun(documentID:capabilityScope:)`. Engine and native-router
factories use actual opaque Rust controls bound to document UUID and replacement
incarnation. No model argument, saved transcript or current-window lookup can
select a control. Normal calls, exact approval replay, trusted leases and owned
job cancellation use that same originating binding.

Preparation installs revocable admission before the first host read/factory.
Manifest/schema work runs on dedicated GCD workers. Stop revokes Rust commit
admission synchronously, without waiting for the runner actor or Engine.session.
A late returned factory control inherits Stop; a persistence failure after mint
revokes it before returning. Public Stop generation follows goal/model handoff
through the actual callback wait and atomic preparation installation, preventing
a stopped transition from automatically starting another run. Already issued
native effects retain their actual callback result and original operation key.

Each generation uses the production `LanguageModelSession.DynamicProfile`.
SDK proposals, actual generation start, text, key correlation, verified engine
outcomes and summaries are distinct events. `generationStarted` forwards only the
actual provider/SDK `.started` event. `AgentRunSummary.toolCalls` counts actual
distinct SDK proposals. Its optional `completion` preserves the SDK finish
statement without treating it as verified success. Failed engine outcomes still
produce a failed result even when the model declares `done`.

Limits are 20 tool proposals, two repairs per operation, three visual critiques,
120 active compute seconds and a 256 MiB KV declaration by default. User waits,
installation and clarification do not consume active compute. Phase switches and
repairs retain the same budgets and operation keys. Providers and reservations
use the process-wide coordinator; the acquired identity must equal the captured
profile. No installer, download or cloud fallback enters inference. Runner is
included in the local-only guard without exceptions.

SDK call IDs correlate to exact operation keys in trusted output headers, rather
than transcript positions. Actual tool results are persisted before continuing.
A question/approval/phase switch/finish ends the current model turn. A failed
mutation that advances revision is retained as unknown evidence; blind external
retries and repeated prepared/unknown effects refuse until inspection.

`dispatchTrusted` accepts value-only `TrustedRequestSource.hostContext` or
`.userConstraint(userEventID:)`. The private binding mints and consumes an exact
run-owned receipt. A constraint source must equal the latest actual prompt/answer
recorded for this run. Automatic resume/model output/compaction creates no fresh
user authority; multi-constraint turn batching remains M3.1/#508.

`resumeHostInputAsync` performs serial Stop/run/document admission, awaits the
actual native callback outside the action slot, then records its actual outcome
under the original key. The tracked task includes reconciliation. Native pending
permissions revoke immediately on Stop/replacement; already issued AppKit
callbacks remain authoritative. Plain `answer` is a clarification, not a claim
that a native effect executed.

## Preview boundary and durable facts

The native preview selects immutable `.interactivePreview`; `.full` is the
explicit default for other clients. The selected IDs and coarse constraint rule
reach the actual #672 control once. Normal/approved calls, discovery and target
descriptions retain that boundary. Registry/change-set wrappers are excluded from
the preview. Exact source-only host-context synchronization carries a private
one-use receipt; ordinary model invocation of host.context.set remains excluded.
Actual Rust separately enforces UUID/incarnation, policy, Stop and live constraints.

The existing PhaseRouter selects the initial phase from the goal unless a client
supplies an explicit override. A revised goal uses the same router with its prior
phase, exposing simple style tools for a stroke/thinner correction while preserving
that phase for vague revisions. There is no UI-specific lexicon.

Before every run mint, bounded SQL existence checks cover the entire
UUID-bound document store, including other conversations. Prepared/unknown effects
or inspection flags block a new mint until real outcome reconciliation/manual
inspection. An unreadable store refuses preparation. Active durable constraint
facts narrow the preview to selected actual manifest rows of kind `inspect`, even
when reopening has an empty live engine constraint list. New Chat cannot skip
those facts. No text parsing, automatic restoration or authorization occurs.
`capabilityScopeSelected(name:retainedConstraints:)` reports the installed scope
for presentation only. Live engine constraints still enforce #672 at dispatch.
Native import of parent history must stop the current Chat before adding facts;
its next mint re-derives this rule.

Terminal continuation retains at most 16 durable tool/effect facts if cancellation
has no SDK transcript. These contain capability/status/revisions and inspection
requirements, without arguments, paths, operation keys, approvals or user-event
proof. Known results are context, never restored execution authority.

## Job evidence

Registry callbacks enter an ordered relay outside engine locks. A job start waits
for its real terminal record. Stale sequences and foreign operation keys refuse.
Close-generated `unknownEffect` is not an irrevocable known result: only newer
Completed/Failed/Cancelled evidence with the exact original job/key may reconcile
it. Known terminals cannot be replaced or revived by later progress.

UI observers detach immediately on close. The Runner evidence subscriber remains
until actual physical settlement or explicit Runner closure. Native callbacks
are delivered before their physical handle drops; settlement proof is queued on
the same relay inbox, so cleanup cannot overtake an already queued callback. An
empty proof can retire a genuinely unknown outcome but never invents success.
Actual failed/cancelled jobs with published output retain inspection requirements.

## Actual verification

Tested source `17c8c20d13a1a5fd1d1431e8290c8502706e4315`, tree
`b420173593679f94f897ab692a87f17249d28833`, is a source-equivalent ancestry cleanup
of the tested `d3b38714` stack. It is based on final #579 `9d55adbf`; the engine tree
is `e24be6a4cca1bd75f2547dfe1ecb429e7d403714`.

Only the immutable generated package from #579 `88cf1b74` was cloned into the
verification checkout. Every hash matched `/tmp/m3-579-bindings-provenance.json`:
static library SHA-256
`2f08fa2ddeccfdeccf83b0b860bb7b949e32ed9d8472d4e908dd3c45b7e9a85b`,
generated Swift SHA-256
`a0223d5213143e8c21e4cc817831a74a723f158a6c936589f21b60d54488fe36`.
The integrated engine passed formatting, strict workspace Clippy and 1,861
GPU-required workspace tests plus one subprocess test in #579.

The focused review follow-up passed 13 tests in 5.395 seconds
(`/tmp/m3-637-controlled-followup.log`): actual factory/persistence revocation,
exact callback reconciliation and observer lifetime, document-wide facts,
real changed-CRS partial continuation and both gated Stop/transition races.

The full CartoAgent package compiled and ran 415 tests. All Runner tests passed;
six existing pressure/admission assertions failed during a shared 13-second
package scheduling stall (`/tmp/m3-637-controlled-full-swift.log`). No timers or
assertions were weakened. The mandatory full hostless Xcode scheme subsequently
passed all **165 native + 415 CartoAgent tests**, one opt-in interrupted-download
skip, **TEST SUCCEEDED** (`/tmp/m3-637-controlled-xcode.log`). This verifies the
actual controlled source and ABI; the exact current-main local-CI merge train is
still required.

Scripted providers prove SDK/state-machine behavior only. #45/#504 native GUI,
actual local-model and resource acceptance remain required for the preview. These
checks do not qualify Full Agent14, headless hardware/evals or deferred terrain/
external capability scope.
