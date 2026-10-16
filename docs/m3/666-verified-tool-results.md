# #666 verified tool-result assertions

Initial source checkpoint on #694 foundation `0cf08646`; historical source-only
limits below remain attached to their checkpoints. The latest focused development
and explicit-mock scoring evidence is recorded at the end of this document. No
actual-model quality, full CI or actual16GB qualification is established here.
#509 remains UNMET. The production Runner/inference loop is unchanged by #666.

## Task and scoring contract

The additive task assertion is `assert: verified_tool`, with operation ID, optional
top-level exact-JSON argument subset, optional trusted script prompt index, structured
result pointer and the existing Equals/Count/Exists/Contains comparison. A tool
assertion can never be a fixture precondition. Fixture layer references resolve in
argument subsets and expected values through the existing shared resolver.

The shared reader alone constructs `VerifiedTools`; a model-authored JSON value or
record vector cannot be passed to the evaluator. The CLI supplies the actual checked
archive. No expected query is executed, no generated prose is accepted as evidence,
and no operation ID is rewritten to hide wrapper/native provenance. The latest
matching attempted key wins; only that key's latest consistent successful resolution
can provide a result. Matching earlier success cannot hide a later failed attempt.
Contradictory terminal answers fail conservatively. An unchanged outcome has no
structured result and cannot satisfy a result assertion.

`expected.read_only` requires an actual inspection assertion. Multi-prompt read-only
tasks explicitly declare `expected.read_only_turns`, at most 128 distinct actual
prompt indices, and each requested-read turn needs attributed inspection evidence.
Clarification prompts need not be declared as reads. Every tool assertion in such a
task needs an explicit prompt index. #48 corpus/human review must declare all requested
reads; no attempt is made to infer intent from model or user prose. The annotation
grants no permission and does not replace final-state preservation assertions.

## Archive provenance and versioning

The writer emits schema version 2. `turn_index` comes from trusted IPC script context
at the actual verified event, never model arguments. The operation key's embedded run
UUID must match the actual runner event. Repeated approval/native resolutions retain
the originating prompt; a new key after an answer binds the answer's prompt. The CLI
checks each index against the resolved script's actual prompt turns. Version 1 remains
readable as unscoped historical evidence; it cannot satisfy a turn-specific assertion.
A v1 record with v2 fields, missing v2 attribution or unknown version is rejected.

Async jobs preserve the original `job_started` outcome and gain a separate typed
`job` record from the authoritative terminal runner summary. Actual job ID and exact
original operation key must agree; native job operation names are retained without
assuming they equal the manifest row. Completion requires a known completed registry
result. Unresolved, failed, cancelled, unknown and conflicting job evidence fails.
Foreign keys, colliding IDs or changed original arguments/revision/turn/operation fail
the shared reader. All intermediate tool records remain intact. A conflicting later
job state is not assumed to be an authorized reconciliation without sequence proof.

The private fixed-path file remains mode 0600 under a mode 0700 directory; no-follow
regular-file checks, receipt SHA-256/count, 32 MiB total, 16 MiB line and 20,000 records
remain unchanged. Public diagnostics contain no table values, prompts or generated
answers. The explicitly selected local executable is trusted host input, not remote
attestation; checksum correctness cannot authenticate arbitrary caller-selected code.

## Review and planned checks

Source regressions cover typed comparisons without a database/query execution,
missing/wrong operations/arguments/results, latest attempts, approval/native pending
resolution, denial/stale/unavailable/failure/cancellation, unknown or failed jobs,
foreign keys, colliding job IDs, changed call provenance and legacy/v2 turn rules.
Task validation covers mandatory read evidence, explicit requested-read turns,
clarification-positive attribution, references and invalid preconditions.

The separate `scripts/test-headless-assertions.py` exercises the actual CLI and
production executable with explicit fake-provider scripts: actual requested read,
finish-only/model-claim missing read, wrong operation/arguments/result, declined
network inspection, earlier read/later skipped request, and clarification then read.
Its frozen plan/witness arguments and actual observed-key tokens coordinate with
#682's control-tool fixture contract. It never changes the inference loop. The
existing #331 Stop, malformed IPC, EOF, process isolation and SIGTERM tests remain
required and are not edited by this issue.

Build caches have not been seeded. Compilation, canonical schema generation,
focused Rust/Swift/process checks, strict workspace checks and exact-current-main
serial local CI remain pending a coordinated build window. #694 must land and this
branch rebase cleanly before a distinct #666 PR opens. Source-only formatting and
static checks do not establish runtime acceptance or model qualification.

## Structured-control source integration checkpoint

This branch remains based on accepted main
`b8010812e2c3680884c518378902b9b0b9d91082`. The following source-only fixture
integration was checked against the reviewed #682 candidate `72dfe559`; that
candidate has not been merged or rebased into this branch. #694 is already present
in the accepted base, superseding the historical foundation prerequisite above.

`scripts/test-headless-assertions.py` now supplies the actual typed `goal_plan`
object and `witnesses` array. Requested read-only facts use `kind: inspection`,
with the same literal checks, operations, arguments, expected values and actual
prompt attribution. They are not project-effect verification steps and claim no
`verifies` relationship. All existing CLI positive/negative comparisons, private
artifact checks and qualification assertions remain intact, including declined
approval, missing later-turn reads and clarification before the requested read.

Review found that the earlier `__RUN_KEY_n__` witness placeholders had no decoder:
the mock configuration previously forwarded them as literal strings. A narrow
explicit-mock-only mapping now uses #682's existing `toolCallWithArguments` fixture
step. Only `finish.witnesses[*].operation_key` accepts exact canonical tokens
`__RUN_KEY_1__` through `__RUN_KEY_10000__`. Only that field is replaced; summary,
SQL, paths, expected values, tool names and every other literal remain unchanged.
The ordinary read sequence is plan key 1/read key 2/finish key 3. Clarification's
actual `ask_user` consumes key 1, then the actual user answer starts a new goal
epoch in that run, followed by plan key 2/read key 3/finish key 4.

`HeadlessMockWitnesses` pairs actual SDK ToolOutput carriers with an exact prior
call ID, or a unique unanswered same-name call when SDK output IDs differ. It
extracts one canonical operation key from a bounded receipt header: the first
control line, or the domain outcome/operation prefix before the first result
marker/untrusted fence. It never searches model response/reasoning/prompt text or
an embedded document result for keys. Only the latest actual receipt's run UUID
may supply the requested ordinal; old-run fallback, missing/malformed tokens,
ambiguous receipts and malformed/oversized headers fail the fixture explicitly.
The production runner still checks the actual active run/goal epoch and admitted
plan, and the independent verified archive remains the evaluator's sole result
authority. Copying a receipt key does not invent a successful tool result.

Unexecuted `HeadlessMockWitnessTests` controls cover the production domain receipt
formatter, control receipts, latest-run selection, missing old-run ordinals,
model-prose/untrusted-result rejection, malformed/duplicate/bounded receipts,
unpaired/ambiguous output IDs and unchanged non-witness literals. The new mock
mapping depends on #682's `FakeTurn.Step.toolCallWithArguments`; compilation and
actual CLI process checks require #682 integration first. No runner, provider,
inference, comparison, archive or authorization implementation is replaced.

The broader #682 fixture migration remains separate: the effect-only script in
`evals/smoke/headless-reproject.mock.json`, `scripts/test-headless-runner.py` and
`HeadlessRuntimeTests.productionRuntimeAndNativeRouterProduceTheSameActualEdit`
still need complete structured effect/verification/finish sequences. The Stop
process cases must retain their actual pre-effect cancellation boundary after
plan admission, while malformed IPC, EOF, SIGTERM and process isolation assertions
remain required. This #666 checkpoint does not edit those fixtures or claim they
pass under the new runner.

Python AST parsing of the modified process script and `git diff --check` passed;
the script was not imported or executed. No test, executable, tokenizer/processor,
GUI or model process was run. Canonical
Rust schema generation, strict Rust/Swift checks, the new fixture controls, all
actual headless processes and exact-current-main serial CI remain pending.

## Six single-prompt scoring controls and artifact retention

Source-only follow-up preserves `b9d893f6dcc9b98d18248fae2493983c6434b73a`
under local ref `backup/666-scoring-smoke-b9d893f6`. The only executable source
changed is `scripts/test-headless-assertions.py`; no runner, provider, control
tool, archive writer, assertion schema or mock-transport implementation changes.
Coordination with #682 confirmed its existing v1 runner, structured plan/witness
and observed-key fixture contract remains unchanged at `4ae095a1`; its separate
pending diagnostic sidecar does not change this script or protocol.

`--single-prompt-scoring` selects exactly six production-runner/explicit-mock
controls: actual requested read; valid completed answer-only plan plus forged
prose claiming a read; wrong operation; wrong arguments; wrong expected value;
and an actual read attempt whose Network approval is denied. Every negative
requires an actual `runner-done.json`, the intended assertion diagnostic and
retained native completion records. Startup/protocol failures cannot supply a
passing negative. The answer-only case specifically requires runner completion
and zero actual reads. These are scorer mechanisms, not actual-model quality.

The selected tasks have one prompt (the denied case also answers an approval).
Their assertions omit `turn_index` and `read_only_turns`, accepting actual v1 or
v2 unscoped archives already supported by the evaluator. Native archives are
never rewritten. All original cases and comparisons remain; default selection
still runs `AssertionProcessTests`, with its v2 attribution requirements and
multi-prompt/clarification cases. This narrow compatibility mode cannot establish
continued-history read attribution.

`--artifacts-dir` retains all inputs, configuration, raw CLI logs, native runner
archives, saved packages and scoring receipts in a new private directory. An
existing path is refused. The six-case mode always retains artifacts, including
without that option (it prints its generated path). Unexpected harness failures
or incomplete work also retain their repro directory; ordinary successful default
runs keep their previous cleanup behavior. Directory mode is 0700, and directly
written configuration, task and log files are 0600. Raw failed records and native
results are preserved rather than replaced by a synthetic success.

After a coordinated runtime allocation and building the required #666 evaluator
and compatible #682 runner, the exact command from this worktree is:

```sh
python3 scripts/test-headless-assertions.py \
  --root /Users/lyonwj/github/johnymontana/better-cartography/.claude/worktrees/codex-666-verified-tool-results \
  --carto /Users/lyonwj/github/johnymontana/better-cartography/.claude/worktrees/codex-666-verified-tool-results/engine/target/debug/carto \
  --runner /Users/lyonwj/github/johnymontana/better-cartography/.claude/worktrees/codex-682-compound-goals/app/build/Build/Products/Debug/carto-agent-runner \
  --single-prompt-scoring \
  --artifacts-dir /tmp/m31-666-single-prompt-scoring-attempt01 -v
```

The artifact path must be fresh for each attempt. Use the exact paired executable
locations actually built/hashed by the runtime owner if they differ; do not build
or copy a live artifact to satisfy the example paths. Omit
`--single-prompt-scoring` to run the unchanged original v2 suite with the same
retention option. Single-prompt legacy compatibility is not an assertion that a
stale/unbuilt evaluator supports #666.

Only `git diff --check` was run for this source-only follow-up. Python syntax
execution/import, tests, compilers, model inference, GUI, generators, GitHub and
CI were not run. Six controls passing would establish only scorer behavior under
an explicit mock. #730 delivered-result/final-answer evidence, actual #682 task
success, >=100 tasks, three >=95% runs, integrity/native/human and actual16GB
qualification remain separate and unchanged.

## Focused development and six actual-process controls

The archived [development summary](666-dev-read-scoring-receipts.json) preserves
four attempts with exact original receipt/log hashes. Only attempt04 passed:
tested head `0f128ce360de4a7f6a4d8eee3a15025d12430d03`, base `b8010812`, merge
`99a6e318629e7455c6bb798f963e034600ada41e`, tree
`e9d090a25093fb66d70e6f264000f57176f53d56`. Formatting, strict workspace/all-target
Clippy and CLI build passed. Session `eval::` executed29 passing tests; CLI
`eval::` executed6 passing tests, with zero failures/ignores. Filtered zero-test
integration binaries do not add test passes. GPU/terrain requirement flags were
set, but this focused run is not the full required workspace/CI qualification.
Canonical generation was not requested by this development receipt.

Attempts01/02/03 remain failures: schema lookup compile error, test-only Clippy
clone warning, then test formatting respectively. Root repairs were `2edfe447`,
`96f8de3a` and `0f128ce3`. The first two attempts reached formatting and failed
Clippy; the third stopped at formatting. None reached the focused test/build
steps, so those steps are not retroactively counted as passing.

The [actual-process scoring summary](666-single-prompt-scoring-receipt.json)
records six explicit-mock controls meeting their expected outcomes in8.366s
(unittest's inner timer8.313s). This means **one positive task result and five
expected assertion rejections**, not six task successes or local-model quality:

| Control | Actual runner / records | Expected scorer result |
|---|---|---|
| Requested layer.tree.query read | Completed; one actual successful read and matched operation key | pass, mock-only |
| Valid answer-only plan + forged read prose | Completed; zero actual read records | tool_missing |
| Wrong operation | Completed; actual different inspection | tool_missing |
| Wrong arguments | Completed; actual query with different arguments | tool_missing |
| Wrong expected value | Completed; actual result differs from frozen expectation | tool_result_mismatch |
| Denied read | Refused; actual unsuccessful inspection attempt | tool_unsuccessful |

The exact CLI SHA-256 is
`aa3c064868cd0e6991f0e65e2fb4611723e628efcd358676f7534a6b57ffe6be`.
The retained #682 runner was built from `d7fff439e6eeaae5f3f3e82332e50862e0e0f2ec`,
app tree `6a2fb70da86771179f185cc21409ecf12282b8d5`, engine tree
`ba371742a111d6a960d63f7573578165de8cf62d`; its SHA-256 is
`ff97377c95b5edf4adbad275c1dc369e79e1b4526d7cbc52cdea4681621b48b7`.
It is the unchanged compatible v1 single-prompt runner, not the later #682
source simplification under construction. Actual archives here are v1 unscoped
records; none was rewritten into v2. The positive assertion names its actual
key; the answer-only negative has no record from which a key could be invented.

Original private artifacts remain under
`/private/tmp/m31-666-scoring-attempt01` and development attempts under
`/tmp/m31-dev666-20261015-attempt01` through `attempt04`. The committed summaries
include receipt/preflight/harness and individual raw artifact hashes; executable,
SQLite, prompts and full transcripts are not committed. This archival follow-up
only read/hash/serialized existing records and checked its diff; it ran no test,
build, model, GUI, generator, push or GitHub operation.

Independent source review checked a tentative terminal job/result discrepancy
against actual producer contracts and withdrew it: callback DTOs and stored
Job JSON may legitimately have different envelopes. No blanket equality fix or
unrun mismatch test is claimed. No demonstrated actionable finding remained from
that source review; its source-only limits do not replace runtime integration.

Still pending: all eight default v2/turn-attribution process controls, current
Swift/archive/job integration, required full checks and exact-current-main CI.
Actual #682 local-model read delivery and overall task/answer quality are separate
evidence, not inferred from these mock controls; #730 remains the delivery/answer
qualification owner. Full corpus, three actual >=95% runs, integrity/native/human
and actual16GB gates remain unchanged and unmet where separately recorded.

## Design-baseline integration — 2026-10-15

The clean published checkpoint `e0457a3e80530786c6111266f6dbb44dd74f360b` is
preserved by `codex/666-before-design-integration-e0457a3e`; this branch was rebased
without conflicts onto `53e036144a91db120dba10add3801f994f047d5e`.
The `app/`, `engine/` and `evals/` tree IDs are identical before and after the
rebase. The [consolidated baseline v0.2](../design/baseline.md), DB-07/DB-12, and
registry-pinned
[shell v0.1](https://github.com/johnymontana/better-cartography/blob/22210969de10183873343c42f7314fa442f64aed/docs/design/reviews/699-shell-review.md),
SH-03/SH-06, require factual results and preserved document context. The pinned
[collaboration v0.1](https://github.com/johnymontana/better-cartography/blob/776db5a9103bcd3ba92658ca899d9c6c1b81c788/docs/design/reviews/700-collaboration-review.md),
COLLAB-004/006, requires actual effect/history records and truthful partial,
canceled and unknown outcomes. The verified-read archive remains evidence of
actual engine results; it does not establish what reached the model or whether
the answer was correct. #730 retains that separate delivery/answer boundary.
No scorer or protocol behavior changed, and no design/issue-contract conflict
was found in this bounded source review.

The focused development receipt and six explicit-mock controls above remain
historical evidence for the exact b8010812-based merge, evaluator and retained
#682 runner they name. Rebasing does not turn them into current-main CI, actual
model quality, v2 continued-turn evidence or native acceptance. This integration
ran no tests, builds, model or GUI actions. The
[native readiness review](../design/reviews/698-native-readiness.md) expressly
separates source/fixture evidence from running-app proof. Current-main full CI,
the default v2 process controls and applicable actual-model/native qualification
remain pending. The one-time design-PR CI exception does not apply here; #50's
full corpus, three >=95% runs and actual16GB gates remain unchanged.

## Require physical completion for every scorer control

The default v2 controls previously checked scorer rejections without explicitly
requiring the runner's intended terminal outcome. Their shared `run_case` now
requires the same `runner-done.json` evidence as the six single-prompt controls:
provider `mock`, the task's declared outcome and false in-flight/unknown flags,
before reading scoring artifacts. The existing return tuple, eight default
controls/six methods, v2 attribution, assertions and outcomes are unchanged.

Source inspection at `650d7c6a` confirms the CLI writes `runner-done.json` only
after `done`, stdout EOF and successful child exit. Startup/protocol/timeout or
unsuccessful-exit paths may retain `partial.json`, which is not accepted here.
HeadlessRuntime separately waits for physical bridge settlement before saving
and publishing `done`. This shared gate requires actual completion for expected
scorer negatives; missing/malformed receipts or wrong states fail the harness.

Pending integration recipe: root chooses a clean #682 checkpoint and this #666
branch for a temporary QA merge, preserving both issue branches. The source-only
comparison at #682 `0805150747b01c32249a91b9166c73e5798e0c48` and #666
`650d7c6ae38db8a352a55965b2a80fcb945e1524` over `39d1cc83` found no textual
conflicts; recheck updated heads. Retain #682's structured plan/witness fixture
migration and diagnostics with #666's v2 archive/turn attribution. Seed through
`worktree-cache.py`, build paired engine bindings, CLI and CartoAgentRunner,
then run focused Rust `eval::` and Swift archive/witness/runtime/goal-plan tests.
Run `test-headless-assertions.py` with explicit QA `--root`, `--carto`, original
built `--runner` and fresh private `--artifacts-dir`, without
`--single-prompt-scoring`. Expected: two valid-read passes and six expected
rejections, not eight model-task successes. Retain Stop/EOF/SIGTERM checks and
normal current-main full CI before merge; a v1-only runner cannot qualify v2.

Only source review and `git diff --check` were performed. Syntax execution,
builds, tests and all eight default v2 controls remain unexecuted here. No model,
GUI, integration checkout, push or GitHub operation occurred. Runtime, delivery,
corpus, native/human and actual 16 GB qualification remain separate and pending.

## Shared completion gate exercised — scoring attempt02

Root executed the six unscoped compatibility controls using the exact
[shared harness change](https://github.com/johnymontana/better-cartography/commit/22130743d66ceb90a2aba336782940f59097d4be),
script SHA-256 `36832c8176d9e78a8d3e9c6bc5bc67091043fd89af392a2ab605fab4264c6238`.
The [bounded archive](666-single-prompt-scoring-attempt02.json) retains the original
receipt/preflight/log hashes and each case's terminal flags, actual record keys
and raw-artifact hashes. The receipt is SHA-256
`a733932691498c8d66341bd720dfe2551cffdc41cdc587e28e4afdc29cd9ac37`;
private originals remain under `/private/tmp/m31-666-scoring-attempt02`.

All **6/6 expected controls** passed in 8.4667 s: one actual-read positive and five
intended scorer rejections (missing read, wrong operation, wrong arguments,
wrong expected value and denied read). The first five runners completed; the
denied-read runner refused. Every case supplied actual `runner-done.json` after
EOF/successful child exit, with its intended outcome and false in-flight/unknown
flags checked by the new shared gate. The answer-only negative retained zero
actual read records. This is scorer mechanism evidence, not six successful model
tasks or actual-model inference.

The frozen CLI remains `aa3c0648…`, originally compiled at `0f128ce3` and tested
on merge `99a6e318`/tree `e9d090a2`; the #666 engine tree is unchanged at
`244ae13a847bb80466ea51a00e974f67fcbfb6fb`. No new CLI build at 22130743 is claimed.
The separate production runner was built at
`adcedd464f2d016b34dd66e7fa6bb08c20750e61`, SHA-256
`7f9beda371bc7c19400f1d2d22744ea13685d0737b2b28d6e3351f48d85fecbe`.
All actual tool archives are legacy v1 and remain unmodified. Postflight records
confirm the runner and harness were unchanged during this run.

The default eight v2/turn-attribution controls have **never been run** in this
workstream. The temporary merged v2 producer/evaluator QA recipe above, normal
current-main full CI, #730 delivery/answer qualification and all actual-model,
corpus, native/human and actual 16 GB gates remain pending. This archival follow-up
only read, hashed and projected existing evidence and checked its diff; it ran
no new harness, model, build, test, GUI, push or GitHub operation.
