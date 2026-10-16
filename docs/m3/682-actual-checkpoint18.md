# #682 cycle 18: guided syntax does not establish task success

The [bounded archive](682-actual-checkpoint18.json) records every attempted turn
at source `70fbb2b0e4e062ab0c948e5d31e03281fab71345`, app tree
`2f10895431bdbcba7aee91e442fb0f547ea83393`, and the unchanged paired engine tree.
The focused build passes 46 tests in 5 suites in 61.261 seconds; the enclosing
focused command takes 76.264 seconds and the fresh runner build 6.296 seconds.
These mechanism tests do not establish actual-model quality or current-main CI.

The actual candidate selects the pinned SDK's required guided tool mode for MLX.
All three ordinary requested turns fail under the unchanged Qwen model, fixture,
prompts, 4096-token context and 512-token response cap/reserve:

| Request | Achieved behavior | Result | Run latency |
|---|---|---|---|
| Rename Waterways to Diagnostic Rivers | Two actual layer reads; attempted rename denied because no goal plan was admitted; recovery eventually requires 3859 input tokens where 3584 are available. | Failed, 0/1 | 23.955 s |
| Fresh listing | Actual current layer read, but no requested names reach the user; the run fails. | Failed, 0/1 | 46.343 s |
| List their names again using the current map | Reads the view extent and blend modes, then returns “1”. No current-run layer-name read occurs. The runner marks it completed; the requested-task oracle correctly rejects it. | Failed, 0/1 | 15.651 s |

The last headless `done` for the two-turn case is completed. That cannot hide
either failed request. The wrong completed answer demonstrates why #666/#48
must prove the requested read and answer, separately from a successful SDK handle,
an unrelated current inspection, or a terminal status. Syntactically valid calls
provide no evidence that the requested task succeeded.

Direct comparison of the **full parsed saved project JSON** against the frozen
baseline passes for both ordinary process cases and the separate Stop case.
All retain revision 38 and project SHA-256
`e58dab52d8d7d5e043996f9054a68285b81b0f5d95c0c697757a2d70ce76b96a`.
The rename leaves one failed effect-ledger entry for the denied attempt; it
commits no rename. This is not an all-package byte or filesystem comparison.

The archive retains model identities, actual input counts, tool calls/results,
new retained SDK tool-output names, per-handle metrics, source/build hashes and
private-evidence hashes. All SDK token usage for these attempts is unavailable
and remains `null`; it is not zero and is not a run aggregate. Actual input
admission measurements are recorded separately. Original prefixes, transcripts,
rejected model buffers and private local filesystem paths remain outside the
published archive. Each actual runner retains same-PID network-denial evidence.
The host-selected headless full scope does not activate unrestricted native scope.

The [pinned SDK source audit](682-guided-tool-candidate.md) establishes that
required guided sampling is greedy. Its conservative closing reserve can apply
from token zero at the unchanged 512-token maximum. These are source facts;
the actual attempts do not establish that closing bias caused their failures.
No SDK patch, parser repair or output-budget increase was used. Automatic
required-mode selection will be retired after preserving this experiment.

The separate actual controlled Stop probe passes **1/1**, excluded from ordinary
task counts. It waits for a persisted fitting `actual_executor_request` while
the run is still running, then sends protocol Stop without waiting for prompt
`turn_ready`. Stop to observed `done` is 0.237468 seconds; Stop to observed child
exit is 0.265542 seconds. The persisted run and terminal summary are cancelled,
with no effects, no in-flight/unknown result, stdout EOF, exit code zero and no
forced cleanup. The current headless adapter maps that cancelled summary to
`done.outcome=refused`; this is not a supported-task success. The trigger proves
actual-request admission observation, not entry into the GPU token loop,
prefill, fast-forward or held native work. It does not qualify current native
Chat Stop behavior.

Cycles 12–18 now record fresh reads **7/9**, all follow-ups **1/7**, and rename
**0/8**. Follow-ups after a successful initial read remain **0/5**: the only
successful follow-up followed a failed first request in cycle 17, and this
cycle's initial read also failed. Earlier cycles 09–11 fresh failures **0/3**
and the separate debugger-assisted rename failure remain unrescored. No
compound/style or manual-property edit task was attempted on this candidate.

No acceptance dependency is retired and no newly working native behavior is
claimed. Next bounded target: audit and measure a smaller pre-plan tool window
with normal allowed/default generation, retaining literal plan admission,
requested-read evidence, permissions, revision/lock checks, Stop and effect
verification. The full qualification remains at least 100 tasks, three actual
runs and at least 95% on each; actual 16 GB evidence, normal current-main CI,
review and native integration requirements remain unmet.
