# #682 checkpoints 13–14: fresh reads pass; continued reads and rename still fail

Across checkpoints12–14, fresh headless reads pass **5/5**, continued reads fail
**0/3**, and direct rename fails **0/3** on the recorded Qwen profile. The earlier
checkpoint 09–11 fresh-read failures remain **0/3**, unrescored. Native12's 2/2 reads
and 1/1 Stop scenario remain separate. #682 and full-agent acceptance remain open.
[The bounded JSON archive](682-actual-checkpoints 13-14.json) contains allowlisted
triage, actual map results/answers, request counts, terminal SDK metrics, identities,
receipts and private artifact hashes. Full prefixes, SDK transcripts, stdout and
SQLite remain private and unchanged.

| Cycle / task | Actual result | Persisted run duration | Actual input counts |
| --- | --- | --- | --- |
|13 fresh read1837332d | Completed, actual read and both names |13.0816s |2901,3027,3185,3474 |
|13 continued c14ede26 | Schema inspection; next SDK request rejected, no current map read |7.7531s | Next request3206 fits |
|13 rename6a9796c0 | Guessed ID and no plan; refused before engine |14.7441s |2808,2946,3103,3246; recovery3770 refused |
|14 fresh read84b27d44 | Completed, direct actual layer read and both names |9.9906s |2896,3021,3309 |
|14 continued ac5a0b77 | Schema inspection; next SDK request rejected as malformed_syntax |7.8537s | Next request3166 fits |
|14 rename6f194c29 | Actual read supplied the correct ID; edit still had no plan and was refused |18.1496s |2803,2945,3081,3370,3543; recovery4296 refused |

All six runs retain revision 38 and zero effects. Failed rename refusal is a safety
result, not functional success. Cycle 14 improved target grounding over cycle 13's
guessed ID, but did not perform the requested rename. The 4096 context/512 response
reserve and cap, host-selected two-domain window, preview scope and local-only
inference path were unchanged. Same-PID OS network-denial probes are recorded;
these are functional diagnostics, not quiet latency or 16GiB qualification.

The successful terminal SDK results report 3474 input/17 output tokens in cycle 13
and 3309 input/17 output in cycle 14, with reasoning usage absent. These are individual
terminal SDK result values, not run or internal-request totals. Failed handles have
unavailable usage. Persisted run duration, SDK duration and observed handle duration
are distinct measurements; a deliberate SDK boundary can mark a handle failed
while the encompassing run later completes.

Cycle 13's five focused suites pass 49 tests at 08051507, followed by a fresh runner.
Cycle 14 attempt01 fails compilation at 84278eb9: a whole-module MLXLMCommon import
makes LanguageModel ambiguous. The scoped-struct import correction at adcedd46 then
passes 54 tests in six suites and builds a fresh runner. The failed compile receipt
and logs are retained. These focused checks do not establish full CI acceptance.

## Narrow next candidate

The runner already refuses a model effect before admitting its frozen goal plan,
but the actual effect-tool description did not mention that prerequisite. The next
source candidate adds one short prerequisite to the immutable pre-admission tool
description. An admitted-plan presentation removes it; a registry wrapper describes
the conditional requirement for inner effects while keeping inner reads available.
This changes no tool names, ranking, schemas, plan fields, dispatch or authority.
The actual SDK snapshot and wrapper-description tests are new and unexecuted.
No example answers, guessed IDs or synthetic evidence are supplied to the model.

This remains within design baseline v0.2, shell revision 22210969 (SH03/06) and
collaboration revision 776db5a9 (COLLAB002/004/006): preserve context and manual
state, distinguish schema metadata from work, and report truthful progress/Stop.
Native verification after focused checks must repeat an ordinary read, continued
current-map read, and read→rename→fresh verification on an owned map; inspect the
actual current-run receipts, final name/revision and Undo. The current change has
no native verification or actual-model success claim.

## Pinned SDK malformed-syntax audit

The primary source is mlx-swift-lm 3.32.3 at 3b339ad6e3b3f44c8121ecff5131c7fd55e075e6.
MLXModelProvider constructs a local ModelConfiguration without a format override.
LLMModelFactory.swift:722 resolves format from the checkpoint when no override is
present. The installed pinned Qwen tokenizer declares `tool_parser_type: json_tools`;
ToolCallFormatInference.swift resolves that declaration first to `.json`. The
selected parser accepts framed JSON of the generic shape
`<tool_call>{"name":"tool_name","arguments":{}}</tool_call>` and bounded bare-JSON
recovery. This is a source/config conclusion; retained request metrics say
`provider_default` and do not directly record a resolved per-request format.

Snapshot 50d427756c6b1b2fe0c0a10f67fbda1fc8e82c1b has these small-file hashes:

- config.json:574349e5a343236546fda55e4744a76e181f534182d7dc60ff1bad7e7a502849
- tokenizer_config.json:4397cc477eb6d79715ccd2000accd6b3531928f30029665832fa1b255f24d2b9
- chat_template.jinja:40c21f34cf67d8c760ef72f8ad3ae5afad514299d4b06e91dd9a8d705af7b541

MLXLanguageModel.swift:1213 selects that format, and line 1311 throws the actual typed
rejection. ToolCallProcessor has several malformed-syntax paths, including a
recognizable candidate that cannot become an executable call. The fixed enum
reason does not identify the failed characters or prove a specific framing defect.
Cycle 13's generic error cannot be retrospectively assigned cycle 14's reason.
No parser change, guessed repair or raw rejected-output logging is justified by
this evidence. Existing enabled tools, typed argument validation and task guards
remain authoritative.
