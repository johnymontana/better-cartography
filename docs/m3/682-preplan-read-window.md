# Retired after actual-model comparison

The production presentation experiment described below was retired after cycle20 showed no requested-task improvement over the isolated allowed baseline. Its source commit, focused test receipt and every actual failure remain in history and [cycle20 evidence](682-actual-checkpoint20.md). The current app restores the allowed baseline presentation; this document records the experiment, not active behavior or acceptance.

# #682 pre-plan read window candidate

This is a bounded experiment after the separately committed allowed-mode baseline
`655b9e8f7c54419758f2c4ffa7833a2b34714421`. Both selected MLX and System profiles
keep default generation mode, plain-text observation guidance, the unchanged
4096 context / 512 output reserve and the existing complete compact goal plan.
The guided experiment at `70fbb2b0e4e062ab0c948e5d31e03281fab71345` and every
actual attempt remain separate evidence; no attempt is rescored here.

## Single presentation change

Before runner plan admission, domain slots contain only literal manifest
`kind: inspect` rows, excluding the generic `capability.registry.run` gateway.
Eligibility is applied before ranking and limiting, so hidden effects cannot
consume slots needed for current reads. The existing controls and complete
host-scoped catalog remain available. `inspect` still describes effect schemas
and actual availability, but explains the plan prerequisite without automatically
switching windows or promising that a withheld effect is callable.

`ToolBridge`, `InspectTool` and `SwitchPhaseTool` use the same eligibility rule.
Phase-only switches list the actual eligible next window. Same-phase requests
for a withheld effect do not create a repeated transition. A plan-bearing switch
describes a conditional post-admission window; the current SDK window remains
immutable, and only successful runner admission restores ordinary ranked tools
in the next outer generation. Schema inspection or a proposed plan grants no
authority. An unavailable operation is not made available by this presentation.

The plan format, normalization, grounding, canonical arguments, complete-plan
validation, effect reservations, engine authorization, current revision/locks,
constraints, Stop, idempotency and final verification are unchanged. There is no
task-intent classifier, extra plan tool, parser repair, budget increase or SDK
change. No shell interaction or unrestricted native scope is activated.

## Meaningful limits and pending checks

Withholding an effect does not ensure the model submits a complete plan. A
model can still omit an edit and answer after a read. The retained observation
guard establishes actual current-read evidence, not semantic answer correctness
or coverage of user intent. That remains a task failure even if the run is labelled
completed. Compare requested and achieved state, not syntax, fewer denials or
the model's completion claim.

`PrePlanToolWindowTests` covers eligibility before slot limits, all pre-plan
windows, repeated effect/wrapper schema inspection without transitions, truthful
phase promises, conditional plan presentation, immutable scoped exclusions and
the retained direct/wrapped controlled-dispatch plan guard and bounded recovery.
The suite uses the shared conversation-lifetime fixture. The existing compact
rename case in `CompoundGoalEngineTests` exercises production admission through
actual read, edit, verification and finish with unrelated manual properties
preserved. These are scripted mechanisms, not actual-model or native acceptance.

Changed routing/SDK fixture suites are `GoalControlArgumentsTests`,
`CompoundGoalRecoveryTests`, `PhaseRouterTests`, `PhaseSwitchPromiseTests` and
`FakeProviderRoutingTests`. General post-admission routing and engine-approval
fixtures explicitly select frozen presentation; separate tests characterize the
pre-plan window. Withheld SDK-call failures are distinguished from the unchanged
monitor's pre-effect refusals. `GuidedToolModeTests` retains the baseline default
mode assertions and standalone required-mode capability preflight.

Only source review and `git diff --check` were performed while preparing this
checkpoint. Compilation, all listed suites, actual model comparisons, native
checks and exact-current-main full CI remain pending. The independent child
review attempt was unavailable because the agent thread limit was reached; root
source review remains separate from test execution.

First compare unchanged direct rename and fresh/continued listing against the
pinned allowed baseline. Record every attempt, plan admission, actual requested
reads, requested/achieved state, complete input counts/headroom, available output
usage, calls, latency and physical settlement. If ordinary tasks improve, repeat
inspect/edit/verify, compound appearance changes and width-only preservation.
Retain Stop, newer manual revision, locks, permissions, unavailable-operation and
false-completion negatives. A refusal is not successful supported work.

## Design and concrete native verification

Use design baseline v0.2 and its precedence rules. Relevant pinned requirements
remain SH-03/SH-06 at
[`22210969de10183873343c42f7314fa442f64aed`](https://github.com/johnymontana/better-cartography/blob/22210969de10183873343c42f7314fa442f64aed/docs/design/reviews/699-shell-review.md)
and COLLAB-002/004/006 at
[`776db5a9103bcd3ba92658ca899d9c6c1b81c788`](https://github.com/johnymontana/better-cartography/blob/776db5a9103bcd3ba92658ca899d9c6c1b81c788/docs/design/reviews/700-collaboration-review.md).
No identified interaction conflict is silently resolved here; #507/#508 and
#726/#727 retain their separate contracts. Prototypes establish no native or
model-quality acceptance, and the design CI exception does not apply.

On an identified candidate build and owned document in bounded production Chat:

1. List both layer names, then ask for their current names in the same chat;
   inspect actual requested-read receipts and compare the answer with the map.
2. Rename Waterways, verify the current name, then focus the canvas and Undo/Redo.
   Save, close and reopen; verify map state and factual history without replay.
3. Change a manual appearance property, request a different property edit, and
   verify the manual value survives. A newer relevant revision must prevent stale
   work from completing; selection/window changes cannot retarget a pending run.
4. Press explicit Stop during actual generation, wait for physical settlement,
   and inspect committed, pending and unknown effects. Verify no late edit or
   accepted completion; preserve already committed edits and report them honestly.
5. Verify missing permissions and excluded operations remain unavailable through
   their controlled paths, and closing the originating document invalidates its
   pending effects while preserving drafts and the other document's context.

The actual 16 GB, full frozen corpus, three >=95% runs, human/native qualification
and all remaining M3.1 gates are unchanged and unmet by this source checkpoint.
