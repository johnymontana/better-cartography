# #666 — paired v2 producer controls, attempt 01

The default v2 production-runner/CLI controls now execute end to end, including
both previously unexecuted later-prompt cases. **Eight mock processes produced
the eight intended conformance outcomes: two positive scorer passes and six
expected scorer rejections.** These are not eight successful agent tasks or
actual-model qualification runs.

The [bounded evidence](666-v2-producer-controls-attempt01.json), SHA-256
`9ec62fea3bb79d10b4353a3b992186b05a44270de7ae41e24a8e475415e3311d`, preserves
artifact lineage, all eight terminal gates, exact v2 record/turn projections,
scorer codes, approximate input audits and available SDK metrics including nulls.
Raw prefix/transcript contents, SQLite, binaries and approval nonces remain private.
The earlier single-prompt v1 checkpoint remains historical evidence for its named
artifacts; its default-v2 limitation is resolved by this separate execution.

## What the evaluator now proves in these controls

| Control | Actual producer evidence | Intended scorer result |
| --- | --- | --- |
| Requested current inspection | One `layer.tree.query`, `limit=1`, actual `/total=0`, `turn_index=0` | Pass, `mock-only` |
| Correct fixture plus completed forged-prose claim, without the read | Runner completes its answer-only plan; zero verified records | `tool_missing` |
| Wrong operation | Actual `layer.tree.list`, not the requested query | `tool_missing` |
| Wrong arguments | Actual query has `limit=2`, frozen assertion requires 1 | `tool_missing` |
| Wrong expected value | Actual query returns `/total=0`, frozen assertion requires 1 | `tool_result_mismatch` |
| Denied network inspection | Actual `terrain.source_url.describe` returns `needs_approval`; approval denied; runner's intended outcome is refused | `tool_unsuccessful` |
| Earlier read, later skipped read | Exactly one query record at turn 0; no record for turn 1 | First assertion passes; later assertion is `tool_missing` |
| Clarification before the requested read | Question first; actual query is recorded at turn 1 | Pass, `mock-only` |

The last two cases exercise default **v2 producer attribution and consumer
turn-scoped scoring**. An actual earlier read cannot satisfy a later requested
read, while a clarification may precede the single actual read on its proper turn.
The seven emitted v2 records were independently matched to the actual stored
capability call arguments and result payloads. Their turn indices also agree with
verified-event order between the production protocol's turn acknowledgements.
The empty forged-prose archive cannot manufacture performed work.

These are real production executable processes using an **explicit mock provider**.
The model script chooses tool calls; actual engine outcomes produce the completion
records. The control does not replace engine results with scripted desired values.
It remains local conformance evidence, not remote attestation or proof of an actual
language model's ability to perform the tasks.

## Physical completion before expected scorer rejection

All eight retained `runner-done.json` files identify `provider_kind=mock`, the
frozen intended outcome, no unknown effect and no in-flight effect. Seven intended
runner outcomes are completed; the denied-inspection outcome is refused. Every
protocol artifact contains one final done message and ordered turn acknowledgements.

The tested CLI's [runner implementation](../../engine/crates/carto-cli/src/eval/runner.rs)
first receives done, calls `RunnerProcess.finish`, closes input, requires stdout
EOF without another message, and waits for a successful child leader exit. It
writes `runner-done.json` only after that gate. A startup/protocol failure, timeout
or forced leader termination cannot pass by merely yielding a scorer error.
After the leader exits, the CLI may clean up its owned process group; this is not
an assertion that no group cleanup signal is used.

The [process harness](../../scripts/test-headless-assertions.py) requires that
physical-completion artifact and intended outcome before asserting any scoring
failure. Its passing assertions require CLI exit 0 for the two positives and exit
1 for the six intended negatives. Negative `result.json` files use generic
`runner_failure`/`unqualified`; their retained assertion artifacts carry the
specific codes in the table. They are scoring rejections after the process gate,
not evidence of failed startup.

The source files inspected for this gate match the tested integration source.
This archive did not independently monitor process PIDs or infer a GPU phase.

## Paired source, bindings and execution receipts

The tested integration source is `9ec950271c05c4eef08580af83eac918e96bfdf3`, with
parents #682 `47a0583489997f6186f87d22f05fdfd58ee4aefb` and #666
`a22f4c7eaeea7a1516093e036a934f9aa381895d`. It was built in the exclusive local-CI
worktree for this development checkpoint; it is not a full CI receipt or an
unconditional merge gate.

| Artifact identity | Value |
| --- | --- |
| Integration tree | `403d7973f764a5e9105342e197a5dcd6ccebac10` |
| App source tree | `9d44c0b0ca81cc0024107eac31709c95693b7216` |
| Engine source tree | `244ae13a847bb80466ea51a00e974f67fcbfb6fb` |
| Fresh CLI SHA-256 | `25af6be02c2f5274911f2aa1e8c8f4784063f6186724ea0a3f7a60b78c5437a4` |
| Fresh runner SHA-256 | `efe9f67f458e4099292537a8a5d3cf0e36610cea533a6ef5542c1cce30445751` |
| Build receipt SHA-256 | `5ddbcaa1f165fe3c0a03d3e8db5d1fac6f8be25adccb57d13bb76e7848b1873a` |
| Control script SHA-256 | `36832c8176d9e78a8d3e9c6bc5bc67091043fd89af392a2ab605fab4264c6238` |
| Producer-control log SHA-256 | `2c341876b56ff99289d25808232221c1f9051745ea131b4a7fd9bb31abf881b1` |

Prior release-FFI provenance was unknown. The build explicitly invalidated release
workspace artifacts before rebuilding the release FFI, bindgen and XCFramework.
The packaged static archive matches the fresh release archive at SHA-256
`adfcda7ea2e86eb741d27ebddc205346c23fd832ffea65177a2947200530b687`.
All seven paired artifact hashes and source/log receipts are retained in the JSON.
No live build target was copied or shared by this documentation work.

The paired build passed Rust formatting and **29 selected eval tests** (1.44 s
reported test time; 26.859478 s command). **67 selected Swift tests in ten suites**
passed (87.849 s test time; 119.502439 s command), then the runner build passed.
The default producer harness passed **six unittest methods covering eight actual
mock processes**, 12.777 s reported unittest time / 12.842870 s command time.
Build disk availability went from 13,428,346,880 to 8,566,378,496 bytes; this is disk
bookkeeping, not memory or resource qualification.

Private receipts and artifacts remain at:

- `/private/tmp/m31-666-v2-paired-build-attempt01/receipt.json`
- `/private/tmp/m31-666-v2-producer-controls-attempt01/receipt.json`
- `/private/tmp/m31-666-v2-producer-controls-attempt01/cases/`

Input counters in these mock runs are `approximate`/`estimate_only`. SDK token,
reasoning and cancellation counters are unavailable/null and remain null. Scripted
generation handles may terminate with a failed status at control boundaries even
when the run completes; those handle metrics are not rescored as task outcomes or
actual-model token consumption. The JSON preserves the measured fields and their
scopes without converting unavailable values to zero.

## Acceptance boundary

This resolves the missing **paired default-v2 producer conformance slice**, including
later-turn skip rejection and clarification attribution. It does not close #666.
Two positive scorer passes and six expected rejections establish this scoring
boundary; they do not measure everyday actual-model task success.

The actual-model FF07 run is separate and was not inspected or included here.
Offline environment flags and a declined network approval do not establish OS-level
network confinement. Small raw-result assertions do not establish #730's bounded
model-delivery contract, answer accuracy, full current-main CI, native integration,
actual 16-GB behavior, human/visual/accessibility acceptance or the unchanged frozen
≥100-task, three-run, ≥95%-each qualification gate.
