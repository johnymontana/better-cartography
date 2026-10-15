# #682 compact control presentation candidate

This is source-only work after checkpoint05. It has not been compiled, exercised
through the SDK, counted with the installed tokenizer, or prepared by the actual
processor. It establishes no default-budget fit or model-quality acceptance.
The retained checkpoint05 ordinary inputs remain **4380 read / 3963 rename** against
the unchanged **3584** input allowance (4096 context / 512 output reserve). The
earlier actual-Qwen ordinary failures remain failures.

## Immutable presentation, unchanged evidence

Before each outer generation, the runner selects one `GoalPlanPresentation` from
its current run-local admitted plan and actual user-goal epoch. `ToolBridge`
copies only `SwitchPhaseTool`, storing its callable schema in the value captured
by that generation's `DynamicProfile`. Before admission it presents the full
typed optional `goal_plan`; after admission it presents only `phase` and `reason`.
The same five control names, at most five ranked domain tools, and all domain
selection behavior remain. No property consults mutable plan state to change a
schema during SDK-internal requests. A real user clarification clears the plan
and increments its epoch through the existing runner path, allowing the next
outer session to present the full schema again.

The public pinned SDK separates `Tool.parameters` from its argument type's
`init(GeneratedContent)`. The manual switch argument decoder preserves raw
property presence, so a supplied frozen `goal_plan` (including null or malformed
data) is refused before changing phase or proposing a plan. Before admission,
explicit null retains the former optional transport behavior and means no plan,
with routing identical to omission. This compatibility applies only after the
frozen raw-presence guard; malformed non-null objects are refused without routing
or proposing a plan. The FoundationModels internal dispatcher is closed: actual SDK tests
must prove it neither silently strips the extra property nor bypasses that
decoder. Direct DTO round trips cannot establish this behavior.

The runner's frozen `BoundGoalPlan`, actual-key effect reservations, exact
effective arguments, canonical schema/normalizer checks, typed ID grounding and
earlier-step bindings, final-revision verification, restricted receipts, epoch,
policy/scope/revision/lock/constraint and Stop checks remain authoritative. The
presentation state grants nothing and cannot change the admitted plan. Model
interpretations can still omit or misunderstand user intent; this candidate
adds no semantic parser or semantic-completion guarantee.

`GoalInstructions` centralizes the actual production prefix for measurement and
removes duplicated examples/prose. Short schema guides keep the typed limits,
literal arguments/results, operation IDs, target provenance, and witness fields.
No production context window, output reserve, tool count, result limit, routing
rank, permission, or plan/effect/verification bound is enlarged or relaxed.

## Admission diagnostic

`InputContextBudgetRefusal` captures reported token count/estimate, named counting
method, context ceiling and reserved output from the actual admission result.
Estimated or private-framing methods remain labeled estimates. The runner
retains this typed fact across SDK error wrapping so its terminal explanation
does not become an opaque provider code. It makes no claim of no effects: prior
actual outcomes and receipts stay in the run summary/store. Measurement failure
and Stop retain their existing separate paths.

## Required next checkpoint

Unexecuted source assertions cover frozen raw null/malformed plans through the
actual SDK callable, pre-admission omission/null routing equivalence and malformed
object refusal without plans/effects, unchanged phase/proposal state, fixed first/internal request
schemas, a preserved two-read batch, and full-schema restoration after an actual
user clarification. Existing validation repair, Stop, no-forward-on-second-request,
literal-null and engine/effect tests remain required.

New owned populated-engine projections capture actual SDK initial read, read
result/plan, admitted-plan edit, post-edit verification, and finish requests.
The rename scenario then starts an explicit next user run with the actual
terminal tool/plan/effect history. Every captured request records its complete
bounded fixture transcript, actual enabled schemas/options, component counts,
whole token-ID hash, model/config/tokenizer hashes, and unchanged 4096/512 fit.
Optional installed-processor parity uses the actual complete request at every
stage, without a model forward pass. These are scripted SDK/engine mechanisms;
they are not generated local-model turns or hardware/quality qualification.

A separate deterministic admission provider deliberately reports an over-budget
SDK continuation after a real engine rename. Its assertions inspect the actual
renamed layer and incremented revision, one dispatched edit, absence of a final
verification read, retained success evidence, and a factual incomplete diagnostic.
The synthetic counter is never recorded as an actual model measurement.

Independent source review and a root-scheduled compile/schema/counter/processor
window must precede any inference. If initial or continued requests still do not
fit, preserve those failures and review a further bounded presentation change;
do not silently raise budgets or drop effect/evidence checks. #682 remains open.
