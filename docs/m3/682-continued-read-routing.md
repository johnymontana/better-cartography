# #682 continued-read routing candidate

This bounded candidate follows restored allowed-mode baseline
`1215368479f2b68d16432dc9daa63ec6acfc6859`, whose app tree equals the separately
measured `655b9e8f7c54419758f2c4ffa7833a2b34714421` baseline. The guided-mode and
pre-plan effect-withholding experiments remain retired with their actual failures
preserved. This change does not reinstate withholding or alter the goal plan.

## Observed request and bounded cause

The actual cycle 19 and 20 request **“List their names again using the current
map.”** received the five controls plus `layer_blend_list` and `view_extent_get`.
`layer_tree_list` was absent. The models could inspect it to reach a later window,
but instead used another read and historical names. Correct-looking historical
names do not establish the requested current layer read.

Source reproduction against the committed capability manifest explains that
window: blend-list scores two matches (`list`, `names`), extent-get scores two
(`current`, `map`), and layer-tree-list scores one (`list`). Existing substring
matching requires both words to have at least five characters, so `names` does
not match `name`. Merely adding plural matching still leaves asset/document
metadata ahead of the layer tree. No lexical rule or classifier is added here.

## Presentation fallback and limits

Only a new user-authored start with retained history, no explicit caller phase
and no phase/operation reference detected by the existing router can receive
the fallback. From this conversation-bound runner's completed, quiescent
`lastSummary`, select at most two distinct recent successful substantive direct
inspection operation IDs. Latest outcomes for repeated keys win. Revalidate rows
against the **new run's scoped catalog**; control/schema/registry operations,
wrappers, failed outcomes, unavailable rows and actions do not qualify.

The new context stores only these operation IDs, frozen for that run. Current
requested IDs, literal operation references and existing routing hints rank
before them; fuzzy summary scores follow. The newest eligible read can supply
the existing previous-phase fallback when the current text names no phase.
Explicit caller phases and actual phase-control requests retain precedence.
The router reuses its existing vocabulary/reference/hint detection, factored
before its default phase is added.

No previous result values, target arguments, keys, approvals or completion
evidence are copied into the fallback. It does not invoke a read or grant
permission. Every new run and clarified goal epoch still needs its own actual
current read; the shared substantive-inspection predicate is factored without
relaxing read-answer admission. Expected revisions, locks, constraints, scope,
plan normalization, grounded effect arguments, idempotency, Stop, effect
settlement and final verification are unchanged. Production remains local,
default/allowed generation with the same 4096 context and 512 output reserve.

The native backend reuses the runner for the same conversation and document
incarnation, as does the headless continued-conversation path. New runners,
other chats/documents and reopened/restored runners have no in-memory summary
to seed this fallback. No routing state is persisted or recovered from prose.
Failed/cancelled/interrupted prior summaries deliberately do not seed hints in
this first experiment. A previously completed wrong answer can still seed the
wrong read operation; this is not semantic referent resolution or answer
correctness. A current unrelated read cannot qualify the requested layer read
in task evaluation even if the unchanged run completion guard accepts it.

## Source verification and pending execution

`ContinuedReadRoutingTests` uses production AgentRunner and actual SDK requests
with scripted output and a real Engine. Its cases cover:

- Fresh listing followed by the exact continued request, with a distinct actual
  layer-tree read in each run and no changes/effects.
- Historical read/text without a new read failing completion; current read
  evidence from before an actual clarification also cannot satisfy the new epoch.
- Stable fallback presentation across an outer completion recovery.
- No fallback with absent history, a new runner, another chat or another document.
- Explicit extent/style request windows matching the same fresh current request,
  with exact extent assertions; caller phases and pending phase controls winning.
- Two-ID/deduplication bounds, latest-key failure precedence, unsuccessful and
  control/schema/action/wrapper exclusions, and new-scope filtering.

These fixtures use a roomy input window to isolate mechanisms; output remains
512. They do not run an actual System or MLX model or establish production token
fit, latency, supported-task success, physical Stop latency or native acceptance.
Existing `GoalEvidenceTests`, `CompoundGoalEngineTests`,
`CompoundGoalRecoveryTests`, `ActualModelInputAdmissionTests`, `PhaseRouterTests`,
`PhaseSwitchPromiseTests`, `AgentContinuationTests` and `GuidedToolModeTests`
remain relevant regression suites. At the initial source handoff, only source
review and `git diff --check` had run; no passing result was inferred from test
source. Subsequent focused execution and its limits are recorded below.

The first focused execution at source `607787aa747d95931c88d24592b782ed045a3936`
compiled and ran 66 tests in eight suites, with one failing style-routing
expectation (81.855 seconds). Its retained receipt is
`/private/tmp/m31-682-cycle21-focused-attempt01/receipt.json`. The test expected
`style_simple_get` first for “Read style_simple_get.”, but the actual first tool
was `layer_style_set`. This is the existing #682 phase-order gap: the word
`style` hints `layer.style.set`, adding document-data alongside style-labels;
enum ordering chooses document-data first, where the literal style read is not
a candidate. This candidate does not fix or qualify that behavior.

The corrected test compares the complete actual SDK tool-definition window of
the continued explicit request with an independent fresh request for that same
goal and catalog. It retains the exact extent expectations and records the known
`layer_style_set` style outcome. Both fixtures perform no current read and must
fail completion; they establish routing precedence only. The failed attempt
remains recorded. The corrected source still needs compilation and execution;
no broader passing or actual-model result is inferred here.

First compare unchanged fresh and continued prompts with the pinned baseline.
Record every request, enabled tools, actual requested reads, requested/achieved
state, full input headroom, available output usage, latency and physical
settlement. Then repeat after manual rename and across relevant phase orderings.
Direct rename, compound edits and preservation remain separate unsatisfied
functional targets; this candidate addresses a demonstrated read-reachability
dependency only. Refusal, wrong answers and missing requested reads remain task
failures. Full corpus, three >=95% runs and actual 16 GB requirements are intact.

## Design references and concrete native check

Relevant design requirements are baseline v0.2, SH-03/SH-06 at
[`22210969de10183873343c42f7314fa442f64aed`](https://github.com/johnymontana/better-cartography/blob/22210969de10183873343c42f7314fa442f64aed/docs/design/reviews/699-shell-review.md)
and COLLAB-002/004/006 at
[`776db5a9103bcd3ba92658ca899d9c6c1b81c788`](https://github.com/johnymontana/better-cartography/blob/776db5a9103bcd3ba92658ca899d9c6c1b81c788/docs/design/reviews/700-collaboration-review.md).
There is no identified design conflict or new shell interaction. #507/#508,
#726/#727, document drafts, Undo and native permissions retain their contracts;
the design CI exception does not cover this implementation.

On an identified build and owned QA map under bounded production Chat:

1. Start a fresh chat with Tetons Lakes and Waterways. With the pinned installed
   local model, send the exact fresh-list prompt, then the exact continued prompt
   above. Check enabled tools and actual read receipts for both requests. A view
   extent or blend-mode read alone does not pass the second request.
2. Manually rename one layer using native controls. Repeat the continued prompt
   and compare its actual read/answer with the current list. Keep the manual edit.
3. Make an explicit extent or style inspection request. Verify its relevant tool
   takes precedence over prior layer reads and confirm no extra edit is performed.
4. Repeat in a new chat and another document, then save/close/reopen the original.
   Verify document-bound context/history and drafts, no replay, and the documented
   absence of restored in-memory routing hints. Check ordinary canvas Undo/Redo
   for the manual rename separately from Chat text Undo.
5. Press explicit Stop during the actual continued generation, wait for physical
   settlement, and inspect committed/pending/unknown outcomes. No late effect or
   model sentence may establish cancellation or erase a manual edit.

Normal review, exact-current-main full CI, actual-model comparisons and native
verification remain required; this source candidate closes no M3.1 acceptance gate.
