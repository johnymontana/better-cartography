# #682 cycle 19: default generation baseline and requested-read gap

The [bounded archive](682-actual-checkpoint19.json) pins source
`655b9e8f7c54419758f2c4ffa7833a2b34714421`, app tree
`4f92042532ab9c6da01ca81ac166fdedd17123d9`, and the unchanged paired engine.
This source retires automatic MLX required-mode selection after the failed
[cycle 18 experiment](682-actual-checkpoint18.md). Both actual providers use
their normal default tool generation. Eight focused tests in two suites pass
in 3.846 seconds; the enclosing focused command takes 21.026 seconds and the
fresh runner build 6.388 seconds. This is not current-main full CI or model
qualification.

Actual Qwen results are **1/3 requested turns**, with the unchanged owned
fixture, ordinary prompts, 4096-token context and 512-token output cap/reserve:

| Request | Achieved behavior | Result | Run latency |
|---|---|---|---|
| Rename Waterways to Diagnostic Rivers | Actual current layer read, then malformed model tool syntax. Inputs 2491/2779 fit. No rename occurs. | Failed, 0/1 | 8.228 s |
| Fresh listing | Actual current layer read and both layer names reported. Inputs 2571/2856 fit. | Passed, 1/1 | 6.414 s |
| List their names again using the current map | Reads only the view extent in this run, then repeats the correct names. Inputs 2701/2904 fit. The requested current layer read did not occur. | Failed, 0/1 | 5.541 s |

The continuation is marked completed and its text is correct for this unchanged
fixture. It still fails the requested-current-read oracle. A model answer using
historical layer names plus an unrelated current view read cannot prove that
the requested layer inspection occurred. The two-turn case remains failed;
last-run `done=completed` does not override the per-turn evidence requirement.
This remains a #666/#48 completion and evaluation dependency.

A separate **Apple System local rename fails 0/1** in 21.288 seconds. It calls
the capability registry twice and describes `layer.name.set`, then asks the
user for Waterways' layer ID rather than inspecting the map and renaming it.
Actual request counts 2113/2243/2366/3311/3502 all fit. The two registry-list
result envelopes are truncated at their persistence bound; the archive retains
their 228258-byte counts and hashes, and leaves undecoded outcomes `null`.
The calls and schema description do not establish a current layer-name read.

The ordinary harness sends `finish` while that System run awaits clarification.
The adapter dismisses the pending question and stores a cancelled run with
`done.outcome=clarification`. This is not an explicit active-generation Stop
test, despite the terminal message saying “Stopped by the user.” The archive
retains the protocol request types, and no Stop success is counted here.
System and Qwen identities and results remain separately accounted.

Direct comparison of all three **full parsed saved project JSON** files with
the frozen baseline passes. They retain revision 38, no effect-ledger entries,
and project SHA-256
`e58dab52d8d7d5e043996f9054a68285b81b0f5d95c0c697757a2d70ce76b96a`.
These are full project-JSON comparisons, not all-package byte comparisons.
Actual same-PID network-denial evidence remains qualified for each runner.
Headless full scope remains an explicit trusted host choice and does not
activate unrestricted native scope.

The archive preserves every actual input count and per-handle SDK usage report.
The two Qwen read handles report terminal SDK results of 2856 input/17 output
and 2904 input/17 output respectively. Those reports do not include all internal
requests and are not run totals. Failed Qwen rename and System handle usage
remain unavailable `null`, never zero. Full prefixes, transcripts, rejected model
buffers and private filesystem paths remain outside the published archive.

Qwen cycles 12–19 now record fresh reads **8/10**, all follow-ups **1/8**, rename
**0/9**, and follow-ups after a successful initial read **0/6**. The sole successful
follow-up followed a failed initial request in cycle 17. Earlier fresh failures
in cycles 09–11 remain **0/3**, unrescored; the debugger-assisted rename failure
remains separate. This cycle's System rename **0/1** is not added to Qwen counts.

One fresh listing works in this measured baseline run; repeatable everyday
success and newly working native behavior are not established. No acceptance
dependency is retired. The next bounded functional target is a smaller pre-plan
tool window under normal generation, with literal plan admission, requested
current-read evidence, permissions, revision/lock checks, cancellation and effect
verification retained. Normal review/current-main CI, native integration,
at least 100 tasks with three actual runs at least 95% each, and actual 16 GB
qualification remain required.
