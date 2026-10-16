# #682 cycle 20: effect-window experiment and continued routing evidence

The [bounded archive](682-actual-checkpoint20.json) pins source
`777de09668721734b013acc315887cf8f8f7e9dd`, app tree
`e78306da651ef16c1f6a7757d0bf815b94ccdf08`, and the unchanged paired engine.
This candidate withholds callable effect tools until plan admission while using
normal provider-default generation. Eighty-five mechanism tests in 11 suites
pass in 89.104 seconds; the enclosing focused command takes 110.612 seconds
and the fresh runner build 6.473 seconds. These are not actual-model quality,
current-main full CI or native acceptance results.

Actual Qwen results remain **1/3 requested turns**, using the unchanged owned
fixture, ordinary prompts, 4096-token context and 512-token output cap/reserve:

| Request | Achieved behavior | Result | Run latency |
|---|---|---|---|
| Rename Waterways to Diagnostic Rivers | Inspects two schemas, for document info and layer listing; no actual map read occurs. A failed `switch_phase` ends the run. Inputs 2454/2714 fit. | Failed, 0/1 | 9.279 s |
| Fresh listing | Extra schema inspection, then actual layer read and both names reported. Inputs 2581/2715/3002 fit. | Passed, 1/1 | 9.048 s |
| List their names again using the current map | Reads only view extent, repeats prior names and is marked completed. Inputs 2847/3049 fit. No requested current layer read occurs. | Failed, 0/1 | 5.636 s |

The separate **Apple System local rename fails 0/1** in 5.431 seconds. Discovery
uses invalid domain `layer/name`, which returns `validation_error` at `/domain`,
then asks why the rename tool is unavailable. Inputs 2043/2174 fit. It neither
inspects the layer identity nor renames it. The ordinary harness sends `finish`
while awaiting that question, so the adapter stores a cancelled run with
`done.outcome=clarification`. No active-generation Stop success is inferred
from the cancelled state or its terminal message.

The candidate establishes no actual task-success benefit over the
[normal default baseline in cycle 19](682-actual-checkpoint19.md): Qwen remains
1/3 and System rename 0/1, while the fresh Qwen listing adds a schema inspection.
The production selection will be retired after preserving this negative
experiment and its committed history. The next bounded routing experiment
should compare with app baseline `655b9e8f7c54419758f2c4ffa7833a2b34714421`;
no functional or acceptance gate is retired by this result.

The actual continued-request tool-window evidence identifies a concrete routing
problem in **both cycles 19 and 20**. Their complete retained live-prefix chunks
were independently reassembled, their byte counts and SHA-256 values checked,
and their tool names compared with the private analysis. Both requests offer:

- `discover_capabilities`, `inspect`, `switch_phase`, `ask_user`, `finish`
- `layer_blend_list`, `view_extent_get`

The callable window omits `layer_tree_list`. Controls remain available, so this
does not prove every possible routing recovery is impossible. It does show
that the requested read was absent from the actual continued request's callable
window, and the measured run used only view extent before answering from prior
names. The archive publishes only this allowlisted tool-name/scalar projection
and verified hashes. The bounded live-prefix audit does not retain full user
history or prove complete model delivery of arbitrary results. No full prefix
or transcript is published.

Direct comparison of all **four full parsed saved project JSON** files with
the frozen baseline passes. They retain revision 38, no effect-ledger entries,
and project SHA-256
`e58dab52d8d7d5e043996f9054a68285b81b0f5d95c0c697757a2d70ce76b96a`.
This includes both ordinary Qwen process cases, the System case and the separate
Stop case. These are not all-package byte or filesystem comparisons. Actual
same-PID network-denial evidence remains qualified for each runner; trusted
headless full scope does not activate unrestricted native scope.

The separate actual controlled Stop probe passes **1/1**, excluded from ordinary
task counts. It waits for a persisted fitting `actual_executor_request` while
the run remains running, then sends explicit protocol Stop. Stop to observed
`done` is **0.198351 seconds**; Stop to observed child exit is **0.225804 seconds**.
The actual run and terminal summary are cancelled, no effects or in-flight/unknown
result remain, stdout reaches EOF, the child exits zero and no forced cleanup
occurs. The coarse v1 `done.outcome=refused` is not ordinary task success.
This proves Stop after request-admission observation, not precise entry into
GPU generation, prefill, fast-forward or held native work. Current native Chat
Stop remains a separate integration requirement.

All actual input counts and per-handle SDK metrics remain recorded. The two
Qwen read handles report terminal SDK results of 3002 input/17 output and
3049 input/17 output. These are not aggregates across internal model requests
or run totals. Rename, System and cancelled-handle usage remain unavailable
`null`, never zero. The Stop handle's own cancellation metric is separate from
host-observed Stop-to-done and physical-exit latency.

Qwen cycles 12–20 now record fresh reads **9/11**, all follow-ups **1/9**, rename
**0/10**, and follow-ups after a successful initial read **0/7**. The sole
successful follow-up followed a failed initial request in cycle 17. System
rename across cycles 19–20 remains **0/2**, separate from Qwen. Earlier fresh
failures in cycles 09–11 remain **0/3**, unrescored, and the debugger-assisted
rename failure remains separate.

No newly working native behavior or acceptance dependency is claimed. The next
bounded target is a generic continued-conversation routing-eligibility correction,
currently under source audit and not implemented by these measurements. Preserve
literal plan admission, requested current-read evidence, explicit permissions,
revision/lock checks, cancellation and effect verification. Normal review and
current-main full CI, native integration, at least 100 tasks with three actual
runs at least 95% each, and actual 16 GB qualification remain required.
