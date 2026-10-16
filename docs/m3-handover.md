> **2026-10-15:** Beta 0.5 (`docs/beta-0.5.md`) is the active milestone and its process rules
> override the loop conventions below: no loop-filed issues (triage #731), one
> reviewer, no evidence documents, unattended merging (#732).
>
> Current checkpoint (2026-10-14): the pause handover below is historical. M3 is now
> the owner-approved Interactive Agent Preview. The implementation/app evidence is
> [the preview closeout](m3/685-preview-closeout.md), with [user steps](releases/m3-preview.md).
> Full Agent requirements and retained drafts continue in [M3.1](m3.1-status.md).
> The previously reserved rulings/downloads/Tetons baseline are approved; actual 16 GiB
> qualification remains UNMET. Preserve the app name/bundle identity.

# M3 Agent v1 — handover (2026-10-14)

> **Current owner-approved scope — 2026-10-14:** M3 is the Interactive Agent Preview
> under [#670](https://github.com/johnymontana/better-cartography/issues/670).
> Full-agent requirements and [#50](https://github.com/johnymontana/better-cartography/issues/50)
> are retained in [M3.1 milestone14](https://github.com/johnymontana/better-cartography/milestone/14).
> Read [the current scope/mapping](m3/671-interactive-preview-scope.md),
> [M3.1 retained gates](m3.1-status.md) and the latest dated M3 status checkpoint first.
> The original paused handover below is historical; later merged receipts and approved
> constraints/context/resource/revert/download/Tetons rulings supersede its pending list.
> Actual 16 GB qualification remains unmet. Keep Better Cartography's app identity unchanged.


State of the autonomous implementation loop when it was paused, written for the next
coding agent. Read `AGENTS.md`, `docs/m3-readiness-review.md` (architecture decisions
§3), `docs/m3-status.md` (evidence index) and epic #50 first. GitHub issues are the
source of truth; this file records how the loop ran and exactly where it stopped.

## Where main is

Rounds 1–7 ran 2026-10-13/14 (one Workflow run per round, `scripts/roadmap/m3-round.js`).
Twenty-six M3 issues are closed; the milestone had 30 open issues at the pause, most of
them follow-ups filed by reviewers. Every merge was gated by `scripts/local-ci.sh` on
the exact merge commit or train, with the receipt (`LOCAL CI PASSED … tree …`) posted
as the last orchestrator comment on each PR and main's tree checked against it.

Delivered and on main: capability manifest + ADR 0012 (#321), document identity /
revisions / change events (#496), CartoAgent package with local-only providers (#41),
model store and catalog (#42), Models window + offline bundle recipe (#503, PR #600 if
merged, see below), conversation store (#324), job registry + cross-process journal
(#497 part, #538, #563), capability registry `invoke` + first implemented rows (#43),
policy service and SQL bounds (#322), host context / constraints (#323 part), eval task
schema and fixtures (#498, #553, #545), Foundation Models tool bridge (#502 part, #564),
resource coordinator (#325 part, #565), engine change-sets (#44 part), Terrain v1
adapters (#328, PR #601 if merged), Tetons fixture pack (#500), local CI runner with
trains / concurrency / app-job skip / nextest / quiet-wait / retry (#526, #542, #528,
#543, #568, #573).

## Open pull requests at the pause

| PR | Issue | State | What is needed |
|---|---|---|---|
| #601 | #328 Terrain v1 adapters | approved; train with #600 and #594 fails on #619 | resolve #619, rerun `scripts/local-ci.sh 594 600 601`, merge |
| #600 | #503 Models window + bundle | approved; same train | same |
| #594 | #545 eval layer references | approved; same train; its body has no `Closes` line | merge, then close #545 by hand with the merge sha |
| #598 | #327 style/label adapters | one must-fix open: problems from `VectorStyle::validate` are reported at `/style`, not at the field's JSON pointer (ADR 0012 validation contract). Head 4e81777 is the reviewed state; a fix pass was stopped before pushing | fix, re-review (reading review, correctness lens), local CI, merge |
| #597 | #505 data/table/tile adapters | one must-fix open: the `data.join.apply` change-set step path is `/columns/{a,b}` but the #505 contract says `/columns`. Head 88129e1; fix pass stopped before pushing | same |

Both #598 and #597 conflict with each other only through the capability manifest and
ADR 0012 amendment blocks; merge one, rebase the other (keep both ADR blocks).

Before merging #601, #598 and #597, decide the auto-close question the round-7 review
raised: #601 says `Closes #328` but Task 4 and two acceptance bullets (export settings,
scripted agent-tool sequence) are unmet (#610 tracks them); #598 says `Closes #327` with
Task 4 and Acceptance 3 unticked (#602, #603); #597 closes #505 although Task 3 is only
partly met (#605). Either rewrite the references to `Part of #N` (procedure below) or
reopen the issue after the merge with the items unticked and the `blocked` label.

The #594/#600/#601 train fails, concurrent and serial, only in the Swift test
`ManifestFixtureTests.theFallbackListIsPinned` under `xcodebuild test`, while the same
merged tree passes it under `swift test` (#619 has the details). The three PRs are
approved but unmerged; the next step is to find which manifest file the Xcode-hosted
test reads, fix the lookup (or the pin), and rerun the train.
Round-7 follow-ups filed by the reviewers: #606–#617.

## Issues held open on purpose (label `blocked`)

The delivered part is on main and the remaining items are owned by follow-ups; the
picker skips them, and dependents treat them as satisfied:

- #44 change-sets: app half #504, external effects #579, hardening #578.
- #323 host context: compaction/reopen items #554; approval question #556.
- #325 coordinator: owner ruling on the terrain-render hook (comment on #325), thermal
  #562, measurements #509; render-hold rule #592.
- #497 jobs: cross-process cancel is refused, not delivered (#563 wording fixed; #590).
- #502 tool bridge: DynamicProfile/session wiring is a #329 task (#564 note), model rows
  re-owning #559.
- #541 download resume: measured Hugging Face runs #576 (needs owner permission for a
  ~4.5 GB fetch).

## Decisions and checks only the owner can do (label `needs-human`)

- #556: do user-stated constraints and runner host context need approval under #322's
  policy gate.
- #325: may the coordinator hold or re-prioritise terrain renders.
- #595: does `data.column.set` become a change-set step.
- #500 (closed): confirm AOI/CRS, GNIS/NHD substitution, licence record, USGS fetch
  (last comment on #500).
- #576: permission for the 4.5 GB Hugging Face resume measurement.
- GUI click-through checks for #496 (PR #514 body) and #324 (PR #536 body, step 8a):
  the Claude desktop app process lacks Accessibility/Screen Recording permission, so
  System Events timed out; run them from Ghostty (which has the permission) or grant it
  to the Claude app. The #41 probe and #42 network-denied probes passed (comments on
  #41 and #42, 2026-10-14).
- #509 (16 GB hardware measurements), #511 (three real-model runs), #46 and #47
  cartographer/vision review, and #50 acceptance.

## What is ready next (dependencies closed or `blocked`)

Engine lane: #326 documents/layers/view adapters, #506 export adapters, #501 proposal
staging, then #330. Swift lane: #504 undo mirroring, #329 execution state machine, then
#330/#45/#507/#508, #47. Evaluation lane: #46 skills, #174 fixture validator, #331
headless runner, #510 critical suites, #48 corpus. Follow-ups with no blocker: #512,
#521, #522, #523, #527, #537, #540, #551, #552, #554, #555, #559, #562, #566, #577,
#578, #579, #582, #588–#592, #596, #599, #602–#613. #49 is last (fan-in of seven).

## How the loop ran (reproduce or continue)

- One round = `Workflow` on `scripts/roadmap/m3-round.js` with `issues: "auto"`: a
  Fable planner picks ready issues (open, M3, not `needs-human`/`in-progress`/`blocked`/
  epic, dependencies closed or `blocked`, no open PR); one Fable planner per issue writes
  code-level guidance and a shared `contracts` block; Opus implements in its own worktree
  and opens a PR (`Closes #N`, ticks tasks, comments, labels `in-progress`); an Opus
  correctness review and a Sonnet acceptance review; up to two Opus fix passes.
- Branch rules the implementers follow (also in `AGENTS.md`): changelog entry in
  `changelog.d/<issue>-<slug>.md`, evidence in `docs/m3/<issue>-<slug>.md`; never edit
  `CHANGELOG.md` or `docs/m3-status.md` on a branch (fold at merge/close-out); seed the
  build cache with `python3 scripts/worktree-cache.py seed "$PWD"`; remove build outputs
  when done.
- Merging (orchestrator, outside the script): simulate the train order with sequential
  `git merge` in a scratch worktree; `scripts/local-ci.sh A B C` for the ones that chain
  cleanly; post the receipt on each PR; merge in order through the REST API
  (`gh api -X PUT repos/…/pulls/N/merge -f merge_method=merge`; `gh pr merge` once stuck
  in "merge in progress" after a 502); `git pull --ff-only` and check
  `git rev-parse HEAD^{tree}` equals the receipt's tree; rebase the conflicting PRs
  (usually only adjacent ADR 0012 blocks or `Package.swift`, keep both sides) and run
  them next. If a PR would auto-close an issue whose items are unmet, rewrite
  `Closes #N` to `Part of #N` in the commits (`git filter-branch --msg-filter`, sed
  without `\b`) and the body before CI, or reopen the issue with the items unticked and
  label it `blocked`.
- After each round a Sonnet bookkeeping agent files one issue per unaddressed
  `should_fix` finding (journal under the session's `subagents/workflows/<run>/`), and a
  docs agent updates `docs/m3-status.md` (last done for rounds 2–4 in #569; rounds 5–7
  still need a close-out row each: #575, #580, #581, #593, #583–#587, #594, #600, #601).

## Hazards learned

- Tests with fixed waits fail under build load (nextest runs 1,500 tests in parallel
  while implementers compile): widened in #580, #581, #584, #593; remaining #582. The
  runner retries once (`--retries 1`) and waits for a quiet machine before benchmark
  budgets (#543).
- Disk: the persistent `.claude/worktrees/localci/engine/target` grows ~2 GB per run
  (stale hashed test binaries, `debug/incremental`); prune and republish the snapshot
  (`python3 scripts/worktree-cache.py publish .claude/worktrees/localci`). Hourly local
  Time Machine snapshots held ~100 GB of deleted build dirs once
  (`tmutil thinlocalsnapshots / 80000000000 4`). The disk hit 0.5 GB during round 6.
- Killing a queued `local-ci.sh` leaves its cargo children building in the shared CI
  worktree; wait for them before starting another run.
- Never edit `scripts/local-ci.sh` in the main checkout while a run is active.
- A Swift test can pass under `swift test` and fail under `xcodebuild test` on the same
  tree (#619, the manifest fixture test); compare what each host loads before blaming
  the code.
- Hosted CI is still unavailable (Actions budget); local CI is the only gate.
