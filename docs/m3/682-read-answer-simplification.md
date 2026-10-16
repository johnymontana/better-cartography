# #682 ordinary read/answer candidate

The original candidate follows the actual checkpoint10 read failure. Its later
checkpoint11 focused retry passes99 tests in14 suites, but the actual Qwen read
still fails: **0/3 tasks achieved** across checkpoints09–11. A real terminal SDK
response answered after the read, then requiring a finish call spent the remaining
context. [Checkpoint11](682-actual-read-checkpoint11.md) preserves that failure.
The natural-response correction later passes the fresh-read slice in
[checkpoint12](682-actual-read-checkpoint12.md), while continuation and rename
remain failed. The next instruction/metadata candidate is source-only and unrun.
The first focused run compiled
and executed 99 tests but failed two fixture expectations in the same-UUID
reopen case: the existing engine deliberately advances its revision on replacement.
The failed receipt/log remain at `/private/tmp/m31-682-cycle11-focused-attempt01`
(log SHA-256 `cc26835308aa4d27c951de9a4d5bb5f137ad4aff76e45976eff029dc13d61af9`).
The corrected fixture expects that established revision behavior and separately
uses actual `DocumentLifecycleControl.invalidate()` to retire a binding while
keeping the same document ID and revision. This correction changes no product gate.
[Checkpoint10 evidence](682-actual-read-checkpoint10.md) preserves the real names
reaching the model intact, redundant same-phase calls, exact budget refusal,
startup failure and all preceding failed compilation receipts.

An ordinary observation may return plain text after a substantive successful
current-revision read from this actual run/user-goal epoch. Only an actual
successful SDK result can supply it: the existing handle's `turnStart` must place
the last typed transcript entry in this generation, and that entry must be a
nonempty text response. A tool-output ending, empty response, inherited history,
pre-read prose or failed/partial generation cannot qualify. JSON-looking response
text is not parsed as a finish declaration or authority. It needs no model plan,
phase switch, finish or witnesses just to answer. A nonempty actual finish summary
can still qualify through the existing route. Metadata/schema
discovery alone, old/trusted/foreign reads, an empty finish or earlier prose cannot
qualify. Every effective model invocation in that epoch must be an inspection;
even a denied mutation or inner `capability.registry.run` effect prevents this
route. Unknown/nested wrappers fail closed. The actual read receipts stay distinct
from the model's answer. For plain responses, `completion`, `finishSummary` and
`goalEvidence` remain nil; existing `agent.response` persistence retains the text.
A previously rejected finish cannot be promoted during a later natural answer.

The guard checks latest factual results per key, pending input/approval,
unresolved failures/validation, in-flight work, jobs/reconciliation and Stop. It
rechecks the facts and final revision during closure. A real binding check reads
revision then the original binding's document ID in the pre-close action slot;
same-UUID reopening retires that binding and interrupts completion. Host close
also retires the binding without requiring a revision change.
This is the originating-binding validation barrier, not an atomic incarnation
check through terminal persistence: after internal self-closure the binding is
retired and cannot supply a later liveness check. No new lifecycle protocol is
introduced.

An actual user Stop can supersede internal `.closed` while the monitor remains
owned during finalization. Admission stays revoked and recorded read/effect/job
facts remain untouched. Tests cover direct closed-to-user precedence with real
engine receipts and public SDK Stop after a read/visible response. They do not
hold the public runner inside finalization to qualify that exact race timing.

`switch_phase` becomes a no-op for an already-active phase only when no plan is
submitted and no explicitly cited manifest operation/tool is missing from the
actual immutable window. It reuses the existing literal routing match; it does
not interpret user intent. Initial missing-tool inspection, explicit missing
names, cross-phase changes and plan submission retain their existing routes.
Definitions remain fixed within each SDK session.

All mutation plan, grounding, exact-argument, scope, policy, revision, permission,
lock, Stop and fresh final-state verification gates remain. Defaults stay at
4096 context tokens, 512 reserved/maximum response tokens, five controls and two
domain tools. Source tests add actual SDK read/answer, metadata/no-answer/pre-read
prose negatives, denied inner effects, real manual edits and same-UUID reopening,
Stop and missing-tool reachability. Mechanism fixtures remain explicitly roomy;
actual default-profile request fit and functional success require later measured
execution. Neither a successful read nor this guard proves answer correctness or
that the model covered the user's intent. #682 remains open.

Checkpoint12's continuation reused history without reading; the source-only
instruction correction now distinguishes facts inspected for this request from
earlier conversation data and directs inspection of a missing read tool. Shorter
same-phase output retains its operation key, current tool facts and routing guard.
It changes no host ranking, schema, permission or deterministic completion guard.

Terminal generation metrics use existing private `tool.result` metadata with no
capability or operation key. They retain nullable SDK input/output/reasoning counts,
handle ID/status, reported SDK duration/first-visible time and separately labeled
observed monotonic elapsed/cancellation latency. They contain no content and are
not performed tools, effect witnesses or verified sums over internal requests.
Failed/cancelled handles have unavailable usage; a pre-handle refusal has no metrics
row. An expected SDK turn boundary can report a failed handle while the run later
completes; it is not a task/model failure count. Earlier unavailable usage cannot
be reconstructed. Actual terminal/partial transcript adoption precedes this write,
so a diagnostic storage error cannot discard already-recorded tool history.

## Design baseline and integration

The clean candidate `8060a1231cba8bde13a4cc991259d3bcb94c7cb3` was preserved
on `codex/682-before-design-integration-8060a123` before rebasing onto main
`53e036144a91db120dba10add3801f994f047d5e`. All 33 ongoing commits were
retained; the resulting application and engine source trees were unchanged.
The consolidated [design baseline v0.2](../design/baseline.md) and package
registry describe accepted direction separately from prototype/native evidence.

This bounded implementation uses the following pinned requirements:

- `docs/design/reviews/700-collaboration-review.md` at
  `776db5a9103bcd3ba92658ca899d9c6c1b81c788`: COLLAB-002 for originating
  document/incarnation and current context, COLLAB-004 for Stop and factual
  retained effects, COLLAB-006 for actual history without restored authority.
- `docs/design/reviews/699-shell-review.md` at
  `22210969de10183873343c42f7314fa442f64aed`: SH-03 and SH-06 for truthful
  completion/cancellation and document-bound recovery. SH-04 and COLLAB-007
  preserve editor versus document Undo; no responder or keyboard change is made.

No new permission prompt, proposal UI or shell layout is introduced. The #507
versus #726 Escape discrepancy is reconciled in their live issue contracts:
Escape dismisses the relevant editor/transient and retains command-bar state;
agent Stop remains explicit. No Escape interaction is implemented here.
#507/#508 keep their existing keyboard/proposal ownership.
#726/#727 and later catalog, processing and vector capabilities stay separate.
The design-only CI exception does not cover this implementation. The preceding
test/model receipts remain evidence for their named older sources; current-main
implementation CI and fresh native validation are still required.

Concrete native follow-up after the candidate builds:

1. In an owned map, submit the ordinary layer-list request, then continue with a
   supported rename and current-read verification. Compare actual receipts and
   displayed answers; an unanswered read remains an unsuccessful task.
2. Repeat with a manual edit during inference, and with close/reopen or a
   same-UUID replacement. Preserve the manual value and original document owner;
   an obsolete run must not complete against replacement context.
3. Request Stop after a read and during preparation/finalization. Check actual
   terminal and pending-effect states. Retain any earlier committed change;
   neither a model sentence nor the prototype proves cancellation or rollback.
4. Keep an unsent Chat draft while changing focus, exercise text Undo separately
   from canvas-focused document Undo/Redo, then save/close/reopen. Verify actual
   history without automatic execution. These are pending candidate checks;
   the earlier native10 slice qualifies only its recorded build.
