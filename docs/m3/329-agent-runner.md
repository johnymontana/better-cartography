# #329 — shared agent runner core

## Status

Implementation core for review; #329 remains open. The shared runtime exists in
`CartoAgent`, but the engine-owned late-commit acceptance gate is not implemented
by this Swift admission gate. #44 must provide short prepare/commit revalidation
and cancellation admission before #329 can claim that an edit storm or Stop
cannot cause a late commit. Consuming chat/command-bar/headless adapters remain
#45/#507/#331; native lifecycle continuations are #629.

## Runtime contract

- One `AgentRunner` per explicit document/conversation, one `ToolBridge` per run.
  Catalog construction runs on dedicated GCD workers with Stop admission installed
  first; async start/resume does not block cooperative cancellation/document actors.
  Chat, command bar and headless clients consume `AgentRunEvent`/subscribe streams.
  Model text, SDK proposals, key correlation, actual engine answers, job records
  and final summaries are different typed events. Named stages carry known
  document revision context; no invented percentage or hidden reasoning is emitted.
- Each model turn uses an actual `LanguageModelSession.DynamicProfile`, through
  the additive `GenerationRequest.profile`, on the production SessionRunner used
  by system, MLX and protocol fakes. Tools come from `nextTurnTools` and the
  selected phase; `beginTurn` resynchronizes the current revision.
- SDK call ids correlate to exact operation keys carried in trusted output headers,
  never transcript/execution ordinal position. The SDK onToolOutput hook runs
  before transcript append on this toolchain; paused turns retain the actual
  callback call/output pair and remove unanswered proposals of that interrupted
  turn. A question, approval, phase switch or finish ends inference immediately.
- Defaults are 20 model tool proposals, 2 repairs per operation, 3 native visual
  critiques, 120 seconds of active inference/compute, and a 256 MiB KV declaration.
  Limits are optional per-profile configuration and emitted at run start. Limits
  persist through phase/repair turns and exclude user waits and model installation.
  The explicit context ceiling is 4096 tokens with 512 reserved for output; a
  provider-declared smaller window wins. Context handoff uses the loaded tokenizer
  when provided, otherwise reports approximate counting. Tool schemas still rely
  on the provider's authoritative context-limit check; descriptions are counted in
  the preflight overhead, and a provider refusal fails truthfully.
- Models and KV reservations use the process-wide coordinator. Provider identity
  is checked against the explicit selected profile and recorded after acquisition;
  an unacquired provider is never mislabeled as an actual runtime. Visual critique
  is a native read-only boundary operation with no engine tools/transaction.
- `stop` synchronously revokes new admissions and cancels inference, without waiting
  for the runner actor. Calls already inside the engine remain in-flight until the
  real answer. Already verified effects remain in the partial summary and evidence.
  No transaction is held during inference, approvals, questions or UI pickers.
- The removable `EngineJobBridge` subscription queues callbacks off the engine lock.
  `job_started` waits for a terminal registry record before completing; published
  outputs on a failed/cancelled job become unknown effects requiring inspection.
  Stale sequence callbacks and other runs/documents cannot retarget the run. Stop
  requests native job cancellation; an unfinished effect remains explicitly in-flight.
  Ended monitors stay subscribed until their actual terminal job evidence arrives.
- Engine refusals and validation failures are actual evidence. Repairs are bounded
  before normalization as well as before dispatch. External/import/job effects are
  protected against blind repeats, including generic registry wrappers. A failed
  mutation that advances revision is treated conservatively as unknown; reads stay
  available, and subsequent commits require inspection. Recoverable failures clear
  only after a verified success for the same request; historical outcomes remain.
- `approve` reuses the staged exact arguments, revision and operation key through
  Rust's grant/invokeRequest path. The local approval UUID is separate from the
  engine's SHA256 binding. Stop/decline/closure revoke pending approvals. Persisting
  prepared evidence is required before dispatch; persistence failure prevents a call
  or marks an answered run failed without hiding its verified effects.
- Recovery consumes reconciled ConversationStore records, requires explicit resume,
  and refuses unknown/prepared effects until inspected. Goal correction and model
  selection quiesce the old run before creating a new operation-key lease. Resuming
  an old goal/model handoff records no fresh user-prompt authority. Compaction restates
  the saved goal and active constraints as facts, never as new authorization.

## Trusted native adapters

`dispatchTrusted(operationID:arguments:authorize:)` hands an immutable
`NativeCapabilityRequest` (document/revision/key/exact JSON) only to a native closure.
For #556, the closure calls the real `authorizeHostContextRequest` or
`authorizeUserConstraintRequest` host-only API, returning its exact receipt JSON;
the runner consumes that approval id directly. The core retains no ambient or
cached host-context scope. Reopening/reverting even the same UUID invalidates the
old engine session's scopes/leases; native clients must refresh their private scope
or stop after replacement, preserving the original prepared revision/key. Opaque scope ids and proof state
never enter model tools, prompts or stored events. The host remains responsible for
proving an actual fresh user constraint event. A single event cannot be silently
reminted after its revision changed; multi-constraint batching is #508.

`resumeHostInput(handler:)` resumes a native picker/package flow with its original
immutable staged request, document and expected revision/key. UI gathers its
one-use decision outside the serial engine slot; the handler performs only the
short authorized effect and returns the real typed outcome. #629 owns asynchronous
AppKit completion, file authorization and immediate native revision/key validation.
Plain `answer(text:)` is clarification, not an assertion that a picker effect ran.

`resumeHostInputAsync(handler:)` uses a short serial admission, awaits the actual
native callback outside the engine action slot, then reconciles evidence in that
slot under the original immutable key. Its tracked task includes reconciliation:
Stop/close quiescence waits for an already issued callback rather than publishing
a final result first. Native output reaches the next model turn through the same
bounded `OutcomeRepresentation` with untrusted result data and its operation key;
no synthetic SDK call id or new user authorization is created.

`AgentRunHost.revokeNativePermissions()` is a synchronous host-local hook, called
from Stop, goal/model replacement and every run finish/runner close after admission
revocation. Its default is empty for hosts
without native permissions. #629's router must revoke unconsumed permissions and
unclaimed effect handles, including further batch actions, while preserving actual
already-issued AppKit callback results. This hook must not wait on UI or acquire
the engine. Picker/unsaved-work decisions are gathered before native admission.

## Validation recorded so far

On the actual host/toolchain, against main `0c50f64a` plus both reviewed #625 commits:

- Fresh `make bindings` packaged the actual Engine lease APIs.
- `cargo fmt --all --check` and clippy with `-D warnings` passed.
- GPU-required workspace tests: 1697 passed, 8 ignored, 1705 total.
- 23 focused runner tests passed in 6.158 seconds. These include real SDK
  DynamicProfile execution over protocol fake providers, actual Engine host-context
  exact-lease dispatch, truthful failures/stop/approval/recovery, terminal jobs,
  stale callbacks/two documents, model switch, visual limit/coordinator release and
  compaction. Scripted outcomes are state-machine evidence, not model qualification.
- A full Swift suite exposed expected output-format assertions (updated to assert
  exact keys) and the existing critical-pressure test recorder timeout under load.
  The latter passes alone in 0.068 seconds. The same five pressure assertions also
  reproduce with all new runner tests excluded (290 existing tests). Immutable Rust
  metadata repeatedly rebuilds; #636 owns its production cache. No timers/assertions
  were weakened. The release Engine package matching local CI passes all 316 Swift
  tests in 48 suites (26.272 seconds), including the 26 final runner regressions.
  Full hostless Xcode scheme passes: 156 app tests (5.577 seconds) and 316 agent
  tests (71.469 seconds), TEST SUCCEEDED. These checks ran before rebasing the core
  onto verified main d8cd931; the final exact-merge local-CI gate remains required.
- After rebasing to current main d8cd931, the simultaneous Swift package run passed
  all 26 then-current runner tests but still failed two existing admission pressure
  assertions. The earlier release-package success does not qualify this later tree;
  #636 remains a required production responsiveness correction, with no weakened
  assertions. The exact-merge local-CI/Xcode gate must verify the integrated result.
- Startup review found the first manifest read preceded the monitor's admission
  installation. Preparation now installs a revocable token before document/revision
  preflight; the monitor initializer performs no host work. GCD loads the first
  manifest after monitor installation, and ToolBridge reuses that immutable text.
  Stop during a blocked first manifest read persists one cancelled terminal summary
  without a model load, inference, capability invocation or claimed effect. The
  gated regression fails on the previous implementation: it completed, ran two fake
  inference turns and invoked `layer.tree.list` despite Stop. The corrected 27-test
  runner suite passes. The current-main hostless Xcode scheme also passes all 156
  app tests and 317 agent tests (79.820 seconds for the agent suite), TEST SUCCEEDED.
  A second review tightened observable Stop: while that first read remains gated,
  the public stage is immediately `cancelling` and exactly one cancelling event is
  published from the monitor's known revision without another host read. The test
  consumes that event before releasing metadata; the prior startup correction fails
  the extended public-stage assertion. All 27 corrected runner tests pass again.
  Scripted inference is state-machine evidence only.
- No new native chat/command-bar UI is added here. GUI checks of consuming clients
  are required when #45/#507/#331/#629 wire the shared runtime. The package tests are
  not evidence of a GUI click-through or real local-model/hardware qualification.

After rebasing onto verified CI11 main 3485c85, actual release engine bindings were
repackaged. All **29 runner regressions pass** (17.573 seconds), including async
native admission outside the action slot, exact bound callback/result prompting,
and Stop during an issued callback with committed evidence and no resumed inference.
The native effects here are protocol fakes; #629 owns actual AppKit integration.
A final cleanup review extended the same native-permission revocation to goal/model
replacement and normal/error finish paths. The goal-change regression confirms the
old pending native request ends before the replacement run, and completion/model
switch assertions retain the host hook. All **30 focused runner tests pass**
(18.357 seconds). The final full current-main Xcode scheme passes **156 app tests**
and **342 agent tests** (86.245 seconds for the agent suite), **TEST SUCCEEDED**.

## Acceptance still required

Subsequent static source now retains a Stop generation across goal/model handoff
and atomically compares it while installing a fresh preparation admission. Public
explicit start captures its generation before entering the actor. Two drafted
gated native-callback regressions cover Stop while steer/model-switch awaits the
old issued callback, with no replacement inference/commit and a later explicit
start still permitted. Terminal summaries expose the actual distinct SDK tool-call
budget counter, rather than inferring it from completion count. These corrections
await their focused/full Swift verification with the current bindings.

The local-only guard now scans Runner, with no installer/network exceptions.

The next static integration requires `AgentRunHost.beginRun(documentID:)` and
retains its private `AgentRunBinding` before metadata/inference. Engine bindings
use actual #44 control APIs; NativeHostRouter binds the actual #579 scoped wrapper.
Monitor Stop revokes Rust commit admission first; pending factories transfer the
already-stopped preparation state to late returned controls. Approval, replay,
trusted mint and owned-job cancellation use that same binding. No current-run
lookup or document-global revocation supplies authority.

`dispatchTrusted` now takes value-only `TrustedRequestSource.hostContext` or
`.userConstraint(userEventID:)`; the private binding mints the exact receipt.
Constraint attestation must match the latest actual prompt/answer recorded by this
run. Automatic model/resume continuation creates no fresh user event. Clients may
read `currentUserEventID`, but models receive neither binding nor mint methods.

Cancelled generations with nil SDK transcripts retain at most 16 durable effect
facts in the next request's instructions, without arguments, operation keys,
approval IDs or user-event authority. Existing unknown/prepared effects still
block a new run. Shared terminal-transcript continuation and ResourceRefusal
formatting from #45 are promoted here; the native client will consume them.
Factory Stop, latest-user-event, and actual-commit/nil-transcript regressions are
drafted. This source is **not yet compiled** against final #44/#579 bindings;
CI13 holds heavy builds. Required focused/full checks remain pending.

Headless clients can read `AgentRunSummary.completion: CompletionKind?`, preserving
the actual SDK finish declaration (`done`, `blocked`, `refused`) without treating
it as verified map success. Actual failed outcomes still end the run as failed,
even when the declaration says done. `AgentRunEvent.Value.generationStarted`
forwards only the provider/SDK stream's actual `.started` event, including visual
critique; loading/provider selection/request construction do not invent it.
Three declaration/failed-evidence regressions are drafted, awaiting checks.

The #44 engine cancellation/revision commit guard, edit-storm/late-commit integration
regressions, actual renderer interruption, and native/headless client wiring must be
completed before #329 closes. Swift admission and job cancellation are insufficient
proof for an engine call already entered. Owner-approved implementation will finish
these gates; they have not been waived or relabeled as complete.

## Owner-approved interactive preview integration

The owner selected M3 Interactive Agent Preview, with full-agent/headless
qualification retained for M3.1. The runner accepts immutable
`capabilityScope: AgentCapabilityScope = .full`; the native preview selects
`.interactivePreview`. That same host data is supplied once to
`AgentRunHost.beginRun(documentID:capabilityScope:)`, which mints the actual #672
engine control using its allowed IDs and constrained-mutation rule. No model
argument, transcript or recovery record chooses a scope or a control.

The private originating binding filters normal/approved calls, registry discovery
and excluded descriptions. Monitor metadata is filtered on the dedicated worker
before ToolBridge construction. Hidden registry/change-set wrappers cannot escape.
Trusted host-context synchronization mints an exact private run-owned lease; only
its one-use authorized replay bypasses the model-facing scope. Actual Rust still
checks document incarnation, policy, Stop, immutable scope and live constraints.

When no explicit initial phase is supplied, the existing shared PhaseRouter selects
it from the goal after the real bridge is prepared. An explicit phase override is
preserved. This exposes simple style tools for a stroke/style goal on the first SDK
turn without a second UI routing implementation.

Current scope/controlled-factory delta has static Swift syntax and diff checks only.
The shared scope's pure tests, three actual-bound mask tests and first-turn routing
test await #672/#579 regenerated bindings and the full Swift/Xcode checks. Earlier
receipt counts above do not qualify this combined preview source. #504 native
state/dirty/Undo acceptance and actual local-model native click-through remain
required for the interactive preview.
