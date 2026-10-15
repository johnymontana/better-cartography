# #692 — generated finish answers in Chat and durable history

## Native preflight failure, 2026-10-15

The 25-run M3.1 native preflight included 20 Foundation Models runs and five MLX
runs on Apple M3 Max / 64 GiB, macOS 27.0.1 (26A434). Release 0.3.0 (3) used source
main `5169e9786e9fc5894e7238b43f3af2c89ccb712b`, build source
`940232163c5c45764d82c2aa8a2235756b032cbb`, executable SHA-256
`80771d7e1fd87c24ad3e6c558c6eaf75f9dc9fe1d1ce7066219cc744a76c1247`.
The selected installed model was `mlx-community/Qwen3-4B-Instruct-2507-4bit`,
revision `50d427756c6b1b2fe0c0a10f67fbda1fc8e82c1b`, mlx-swift-lm 3.32.3.

Compact, sanitized observations relevant to this issue:

| Run | Actual tools/result | Missing generated answer |
|---|---|---|
| `481a7efb-b346-4c52-aa97-0fd07ed89047` | `layer.tree.list`, successful `layer.name.set`, revision 24 → 25 | “Listed the layers: Tetons Lakes and Waterways. Renamed 'Waterways' to 'MLX Rivers'.” |
| `7c43e5b7-0cae-4288-b907-800506c269f8` | `layer.tree.list`, revision 27 → 27 | “The selected layer is MLX Rivers. Its current stroke color is #1D4ED8, stroke width is 2 points, and opacity is 60 percent.” |

Both answers appeared only in `finish.summary`; native Chat showed the proposed
finish and generic Run status, and stored `agent.response` was empty. Reopening
did not reveal the answer. Other Foundation Models runs used finish-only answers,
so the correction belongs in the shared runner rather than an individual provider.
The read-only model answer's stroke values were not verified by that run's tree
inspection; displaying it as generated text does not establish those values.

Separate preflight run `680d8999` applied only opacity while its model finish
claimed all three requested edits. That semantic completion defect remains #682.
This change does not interpret prose as proof of successful effects or complete
subgoals, and does not broaden the #672 host-selected preview scope.

## Contract and implementation

- The shared runner carries a successful `done` finish answer in the explicitly
  model-authored `AgentRunSummary.finishSummary`. Verified tool completions and
  terminal status remain separate. Failed, cancelled, interrupted, blocked and
  refused outcomes cannot publish a successful finish answer.
- The store records the answer as `agent.response` with `source: finish.summary`
  in the same transaction as terminal state/transcript. Ordinary visible prose is
  recorded once even when a finish/ask-user boundary ends the SDK stream with an
  error. Accepted partial/recovery prose before Stop remains available.
- Empty summaries are omitted. Deduplication compares exact text after whitespace
  normalization within the same run; distinct wording, case and punctuation are
  preserved. A distinct paraphrase remains separate Generated text, preserving
  useful information without guessing semantic equivalence.
- Chat labels the answer Generated text. History uses the same label. Duplicate
  terminal events and stale text cannot revive an ended turn; actual late engine
  evidence may still be shown. Stop rejects later provider text.

## Verification

Focused Xcode checks used Xcode 27.0 (27A266a), macOS SDK 27.0, Debug, and this
branch's changes over base `5169e9786e9fc5894e7238b43f3af2c89ccb712b`.
The generated engine package was copied only from the idle accepted local-CI
checkout at `ce41f76a`; no live target/build directory was copied or shared.
Its engine source tree exactly matched this branch/current main:
`095d46a323c52f1c9dfb1c4dc8d53b9e565732ec`. Every copied generated file matched
the source file's hash, including the accepted receipt's pinned Swift
`82cf72bcda95f1ef19ad5733d88d9f28a6cd6cd35a70ba958655d05b2ddbf059` and static
library `9ee615e13a07d35c3231c06ebf44244e9d2f4d072cd0ebb1d17b84c24cd21bcd`.
`Package.swift` was unchanged. Final exact-merge CI must rebuild the engine.

| Focused check | Result |
|---|---|
| `BetterCartographyTests/AgentChatModelTests` | 20 tests passed, including original-turn/history generated labels, repeated terminal events, Stop and document isolation. |
| `CartoAgentTests/AgentRunnerTests` | 43 tests passed, including typed failed-finish precedence and retained verified outcomes after Stop. |
| `CartoAgentTests/AgentFinishSummaryTests` and `FinishSummaryStoreTests` | 9 tests passed after correcting a scripted fixture to use tools actually exposed by its phase. SDK finish-only/reopen, prose+summary, empty/dedup/paraphrase behavior, unsuccessful tools, blocked/refused status and atomic transaction rollback passed. |
| `git diff --check`, local-only and deployment-target guards | Passed. |

The Stop test uses an explicit test-provider cancellation acknowledgement and
release gate: accepted prose precedes Stop, then the provider deliberately emits
late prose and returns a successful result. Neither late text nor successful
completion is accepted; the original prose persists and the run remains cancelled.
It does not depend on a timing threshold or the SDK's text-coalescing schedule.

Local logs: `/tmp/m31-692-focused-tests.log` (initial combined run; only the newly
scripted cross-tool fixture failed; Chat, existing runner and store suites passed),
SHA-256 `0ced685c82af25d1301eb8729403d712626cdc6acb406e5c9a549c9cd9de498a`;
`/tmp/m31-692-focused-repair-tests.log` (`TEST SUCCEEDED`, 9 tests in two suites,
5.077 seconds), SHA-256
`a6f1a94276a906efbe4682e5fe7db4d30e8e31a2dd4e61dae28732b046b1f1c2`.

These scripted-provider tests establish runner/store/presentation behavior, not
actual-model quality. Exact-merge CI remains pending. No actual 16 GiB
qualification, vision inference, full corpus qualification or full M3.1
acceptance is claimed.

## Corrected actual-model native verification, 2026-10-15

Computer-use checks used this branch's clean implementation commit
`7c067f18d6ab88ddd4cef511ae65a4b694685120`, Debug, ad-hoc signed. Executable
SHA-256: `1308c0d4b25f212f1d8a5ea11a8cf33161f99ba26e08f3ac3458b30a1479d817`.
The engine tree and accepted generated bindings/library hashes above matched.
The selected actual provider was the installed Qwen text model/revision/runtime
named in the preflight, on the same M3 Max / 64 GiB / macOS 27.0.1 machine.

Six new production-provider runs were retained: four completed, one failed and
one cancelled. Those terminal states do not establish semantic completion of
arbitrary goals. Sanitized event/effect/control-call evidence is committed in
`692-native-evidence.json`; its consistent raw SQLite backup stays local at
`/tmp/m31-qa/evidence/692-native-conversation.sqlite` (SHA-256
`53e97261a5f29eda392cf49ce9add9faa357e5e277353cd8d8aad596e30ac1fd`).

- `f3dd9376` listed layers and renamed MLX Rivers to QA692 Rivers, revision
  31 → 32. Its ordinary generated answer appeared beside the actual engine
  results; the actual rename was visible in the layer tree.
- `26157291` inspected the tree at revision 32 and displayed an ordinary answer
  that reported opacity while acknowledging that the tree did not provide stroke
  details. This does not qualify complete inspection or #682 fact reuse.
- `57d9ebb6` requested opacity 75% on the manually locked layer at revision 33.
  The engine refused `prerequisite.unlocked`, the run remained failed, and its
  ordinary generated refusal prose did not turn that failure into success.
- `4efbb2eb` was stopped during a requested long explanation, revision 33 → 33.
  The UI showed Stopped, with no late successful answer or map effect. No visible
  prose arrived before Stop, so native retention of partial prose was not
  exercised; the deterministic cancellation gate above covers that mechanism.
- `839a5211` was an explicit finish-only request in a retained conversation, but
  the model answered using ordinary prose and no control call. It is retained as
  a non-reproduction, not counted as a finish-summary-path check.
- In a clean conversation, `e42841b6` discovered capabilities, listed the tree,
  set opacity to 65% (revision 34 → 35) and actually called `finish` with
  `outcome: done` and summary “The opacity of the QA692 Rivers layer has been
  successfully set to 65 percent.” It emitted no separate ordinary response.
  Chat visibly showed that answer once under Generated text; its durable
  `agent.response` payload was exactly `{"source":"finish.summary"}`.

The finish-only answer appeared once after Save/close/reopen, with the map still
at revision 35 and 65% opacity, and no repeated tool/effect. Ordinary generated
answers also survived a complete app quit/relaunch and package reopen. The second
owned document `067394e9` remained at revision 0 and showed only its own prior
conversation, with none of the new QA692 answers. The tested app was then quit.
History's absent restored lifecycle markers remain #540, and the compound-goal
quality cases remain #682. This is a targeted native mechanism regression, not
corpus, latency, hardware or full-agent qualification.

## Native verification handoff

Use the exact reviewed build in an owned copy of the Tetons fixture; record its
source commit, executable/engine hashes and selected installed model/runtime.

1. Open Models, select the installed Qwen text profile named above, then open Chat
   and start a new conversation.
2. Send `List the layers, then rename Waterways to QA692 Rivers.` Verify the actual
   `layer.name.set` Engine result and the changed layer tree. If the answer is only
   in `finish.summary`, verify that its wording now appears under Generated text.
3. Select that river layer and send `What layer is selected, and what are its
   current stroke color, stroke width, and opacity? Do not change anything.` Verify
   a visible generated answer, capture actual tools and revision, and keep model
   statements separate from facts the tools actually inspected.
4. Open Conversation History, return to Chat, close/reopen the owned package, then
   quit/relaunch and select the conversation. Verify each recorded answer appears
   once as Generated text and no mutation is replayed.
5. Lock the layer in its inspector and request an opacity edit. Verify the actual
   refusal/failed status; no model finish may replace it with successful status.
6. Request a long explanation. Once visible prose appears, click Stop. Verify
   stopped status, retained partial prose and no late successful completion. Reopen
   history and confirm no duplicate finish answer or extra edit.
7. Open a separate blank document with a new Chat and verify that none of the first
   document's generated answers or late callbacks appears there.
