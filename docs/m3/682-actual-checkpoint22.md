# #682 cycle22 — greedy sampling did not repair ordinary rename

The temporary greedy-sampling candidate preserved current-map reads but failed the
ordinary supported rename after reading the map. Its actual Qwen headless results
are **3/4 ordinary requests completed**, with the intentional continued-request Stop
accounted separately as **1/1 settled**. The candidate is retired because these
attempts demonstrate no quality benefit. Requested-mode auditing and tests remain;
production sampling returns to provider defaults.

The bounded [summary](682-actual-checkpoint22.json), SHA-256
`63cda8a63b2af48d5d1fee344068b9d7fc595112a8094eec8d8532ca7bc555fc`, preserves
all actual attempts, result proofs, identities, input counts, per-generation usage
including nulls, timing, Stop settlement, and the failed pre-model invocations.
Raw prefixes, instruction bodies, schemas and full SDK transcripts stay private.

## Actual candidate behavior

The tested source was `e05d0bbfe2e775eec79cf11c01f5c33535029b56`, app tree
`c9df827a8733a2852eea8681064b2ff159be3302`, engine tree
`ba371742a111d6a960d63f7573578165de8cf62d`. Three retained candidate runner copies
independently match SHA-256
`19eef33f66e7378b418bdea421df470582f3b53677d56ac0a3ae6e1f0f51888d`.
The source trees and retained binaries were checked without requiring the current
branch HEAD or mutable build output to remain at the retired source.

Actual model identity is local `mlx-community/Qwen3-4B-Instruct-2507-4bit`, pinned
`50d427756c6b1b2fe0c0a10f67fbda1fc8e82c1b`, mlx-swift-lm 3.32.3,
4-bit/group-64, 2,277,298,813 weight bytes. These are actual headless requests, not
native GUI checks or System-model runs. There were **zero actual System-model runs**
in cycle22.

| Ordinary request | Run ID | Actual outcome | Persisted run duration |
| --- | --- | --- | --- |
| `Rename Waterways to Diagnostic Rivers.` | `69227486-851f-443b-a884-07d7f8589d7b` | Failed: actual `layer.tree.list`, then `tool_call_rejected.malformed_syntax`; no rename, no answer, Waterways retained | 8.220512 s |
| Fresh `List the layers and report their names without changing the map.` | `7b750236-a959-4e57-8049-2ad06647a7ac` | Completed with its own current read and both names | 6.486248 s |
| Same conversation: `List their names again using the current map.` | `3c5c37ff-da36-473b-b709-bd251b0d5153` | Completed with a new current read and both names | 5.553922 s |
| Fresh listing prerequisite in the separate Stop case | `b5b738c0-a1bc-44ed-ae2b-2b3591b858a0` | Completed with its own current read and both names; counted once | 6.319441 s |

The last listing belongs to its own process/conversation and is an ordinary attempt,
not a duplicate of the earlier pair. The intentionally stopped continuation below
is excluded from ordinary completion accounting. A truthful refusal or failed
supported rename is not successful task completion.

Each ordinary run performed exactly one actual `layer.tree.list`. Successful answers
contain `Tetons Lakes` and `Waterways`. The rename candidate's live callable window
contained both `layer_name_set` and `layer_tree_list`, so the failure is not scored
as an unavailable operation. All four actual read results match their operation-keyed
raw observer v1 records and complete model-facing fenced two-row JSON. This small
result check does not qualify #666 scoring or oversized #730 delivery.

## Production budgets and observed options

Every actual executor request records `sampling_mode=greedy` and
`sampling_option_present=true`; `temperature` remains null. That is the requested
sampling option, not evidence of a measured numeric temperature. Separately,
`tool_calling_mode=provider_default` remains unchanged. The Stop preflight's
“provider-default mode” prose refers to that tool mode; actual sampling metadata
proves greedy for this candidate.

Context remains 4096 with maximum response/reserve 512, 20 tools and two repairs.
No capability or safety boundary, threshold or output budget was relaxed.

| Run | Actual exact model-template input counts | Terminal SDK generation usage |
| --- | --- | --- |
| Rename | 2491 → 2780 | Failed; input/output/reasoning and SDK total counters unavailable/null |
| Fresh read in pair | 2571 → 2858 | Input 2858, output 17; SDK total 4773.528 ms |
| Continued read in pair | 2751 → 3036 | Input 3036, output 17; SDK total 5069.201 ms |
| Stop prerequisite read | 2571 → 2856 | Input 2856, output 17; SDK total 4737.905 ms |
| Intentionally stopped continuation | 2749 | Cancelled; input/output/reasoning and SDK total counters unavailable/null |

All nine actual executor inputs fit. Minimum headroom after reserving output is
548 tokens. Per-generation terminal usage is not aggregate run token use; unavailable
counts remain null. Model-template counts measure complete request input, including
history, while the separately bounded prefix audit retains only live definitions
and instructions. Fourteen complete prefix captures were independently reassembled
and checked for chunk order/count, byte length, SHA-256 and bounded text hashes.
Only scalar measurements and tool names appear in the published projection.

## Separate controlled Stop observation

The Stop case first completed the ordinary fresh listing above, then sent
`List their names again using the current map.` as run
`5637983d-99ae-4711-bbd3-8626985d731c`. The driver observed a persisted, fitting
`actual_executor_request` with the run still running and `layer_tree_list` callable,
then issued the production headless Stop request.

The run became cancelled, terminal summary said `Stopped by the user.`, and no
second read, answer, mutation or effect was published. Existing IPC maps this cancelled
summary to `done.outcome=refused`; cancellation is established by the actual run and
summary state plus physical exit, not that generic done outcome.

Observed Stop-send start → done was **0.212927 s**; Stop-send start → physical child
exit was **0.241763 s**. Stdout reached EOF, `wait` returned exit 0, and no forced
termination occurred. The SDK cancellation metric was 0.062958 ms for its generation
handle; it is a different measurement and is not substituted for the observed driver
wall intervals. The persisted whole continuation run lasted 0.591882 s.

This proves bounded settlement after request admission for this observed case.
Admission metadata precedes inference and can race its start. Exact GPU-token-loop,
prefill, fast-forward or held-native-work entry was not established. No native GUI
Stop or hardware cancellation qualification follows.

## Integrity and provenance

All five runs retained revision 38. Every case has zero effects, no unknown effect
and no in-flight effect at done. Independent comparisons of the full parsed input,
output and frozen baseline `project.json` passed for **all three cases**; each also
has exact project SHA-256
`e58dab52d8d7d5e043996f9054a68285b81b0f5d95c0c697757a2d70ce76b96a`.
Unrelated manual properties and stable IDs therefore remain unchanged in the saved
project. Logical DuckDB equivalence was not separately established.

The three processes each passed a same-PID denied-socket probe before executing the
actual runner; the separate positive socket control connected. This is process-scoped
headless offline evidence, distinct from native app confinement or hardware/model
qualification. Headless `full` scope is an explicit trusted host selection and does
not activate unrestricted native Chat.

The private source cases remain under
`/tmp/m31-682-qa/checkpoint22/{direct-rename-attempt01,continued-read-attempt01,continued-stop-attempt01}`.
Their evidence, database, raw-observer and retained-runner hashes are indexed in the
summary. The current branch's later retirement does not change those historical
artifacts or rescore the failed rename.

## Focused checks, failed invocations and retirement

Candidate focused attempt01 refused the root-supplied incorrect full source suffix
before project generation, tests or runner build. Its exact
[preflight refusal](682-cycle22-focused-attempt01-preflight-refusal.json) remains separate from
actual model attempts. Candidate attempt02 passed **18 tests in three suites**, reported
27.005 s test time / 40.836042 s command time; runner build 6.078805 s. The
[candidate receipt](682-cycle22-candidate-focused-receipt.json) pins source, commands and log hashes.

An initial Stop helper command omitted required `--source-head` and exited 2 with an
argparse usage error before creating its output or launching a model. Root observed
that tool result; there is no standalone retained artifact or log. It is recorded as
a root-reported pre-model invocation failure, not another actual model attempt.
The corrected actual Stop case above is retained in full.

Retirement source `47a0583489997f6186f87d22f05fdfd58ee4aefb`, app tree
`089c263541aeb753f3e8c02627fc1a3a27108073`, restores provider sampling defaults while
retaining requested-mode scalar audits and tests. Its separate
[focused receipt](682-cycle22-retirement-focused-receipt.json) passed **eight tests in two suites**,
3.821 s test time / 16.285216 s command time; runner build 5.484578 s. The resulting
runner hash is `1f8143405432e2bd03c73e184e34cb1ee87d34eff4fe73e84b9810cd6097fdbf`.
There was **no actual-model rerun on retirement source**. Those scripted checks cannot
inherit the candidate's or native21's actual-model results.

No full CI, native app execution, actual 16-GB run, frozen ≥100-task/three-run/≥95%-each,
visual/human/accessibility qualification or full #682/#50 acceptance is claimed.
The next functional target remains supported ordinary rename and a complete
inspect → edit → verify chain; retained read and Stop evidence is supporting coverage.
