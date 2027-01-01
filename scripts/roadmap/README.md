# Roadmap scripts

| Script | Purpose |
|---|---|
| `m3-round.js` | Runs one round of the implementation loop: plan, implement, review and fix a batch of issues. Used for M3 and M3.1. |
| `m4-round.js` | The M4 successor of `m3-round.js`: implements each issue in a persistent worktree it keeps for the fix rounds, reviews on disk, and with `mergeGate: "hosted"` (the default) labels approved pull requests itself. The M5 scheduler runs it once per slice. |
| `m5-scheduler.js` | Pipelined M5 driver: keeps several slices in flight and repairs refused pull requests (below). |
| `m5-schedule.json` | The M5 slice table the scheduler reads (number, round, lane, dependencies, parents, pointers). |
| `generate_issues.py` | Created the labels, milestones and issues from `PLAN.md` (October 2026). Idempotent (it matches by title and skips existing items); not part of normal work. `python3 scripts/roadmap/generate_issues.py [--repo owner/name] [--dry-run]` |

Process rules, the milestone sequence and the design references are in `AGENTS.md`; this file
covers only how to run the loop.

## Running a round

This section describes `m3-round.js`; `m4-round.js` takes the same arguments (its `milestone`
defaults to `M4 Data acquisition`) plus `mergeGate` (`"hosted"` or `"local"`), `fablePlan`
(issue numbers whose planner runs on Fable), `planModel` and `maxReviewRounds` (default 2).

`m3-round.js` is a script for the Claude Code `Workflow` tool, not a Node program. From a
Claude Code session in an up-to-date `main` checkout, with `gh` authenticated:

```
Workflow({ scriptPath: "scripts/roadmap/m3-round.js",
           args: { repoDir: "<absolute path to the main checkout>",
                   repo: "johnymontana/better-cartography",
                   today: "YYYY-MM-DD", round: N, issues: "auto" } })
```

| Argument | Meaning |
|---|---|
| `repoDir` | Absolute path of the main checkout. Agents read it; they work in their own worktrees. |
| `repo` | `johnymontana/better-cartography` |
| `today` | Date used in comments and changelog entries. |
| `round` | A label for agent names and logs. Any unused number works; rounds 1–15 are recorded in `docs/m3-status.md`. |
| `issues` | `"auto"` lets a planner pick ready issues; `[{number, hints}]` fixes the batch and passes hints to the planner. |
| `batch` | How many issues the planner picks with `"auto"` (default 6). |
| `milestone` | Milestone to pick from (default `M3.1 - Full Agent`). |
| `triage` | Triage issue for out-of-scope findings (default `731`). |
| `reviewers` | `"both"` adds the acceptance reviewer; by default only the correctness reviewer runs. |

### What a round does

1. **Plan.** With `"auto"`, a planner picks ready issues. Then one planner per issue writes
   code-level guidance and the contracts that parallel issues share.
2. **Implement.** One agent per issue works in its own git worktree, runs the quality gates and
   opens a pull request.
3. **Review.** A correctness reviewer reads the pull request (plus an acceptance reviewer with
   `reviewers: "both"`). Only `must_fix` findings block.
4. **Fix.** Must-fix findings get up to two fix attempts, with a review after each.

The round returns one record per issue: PR number, whether it was approved, a summary,
deferred items, decisions, open must-fix and should-fix findings, and the native check steps.
**The script never labels or merges anything.**

### Which issues are ready

The planner treats an issue as ready when:
- it is open and in the chosen milestone;
- it is not labelled `in-progress`, `blocked` or `type:epic`;
- every issue under its `## Depends on` heading is closed, or is open but labelled `blocked`;
- no open pull request references it.

It does not require `agent-ready`. Dependencies decide the order, so keep the *Depends on*
sections accurate: dated notes elsewhere in an issue body do not count. Pass `issues`
explicitly to choose the batch yourself.

## After a round

- Once correctness review has no must-fix findings, add `approved` if needed. This starts
  the `ci.yml` gate on standard GitHub-hosted runners. `ci-fast.yml` gives independent Linux
  feedback when pull requests open, reopen or receive pushes, and on pushes to main.
  `scripts/merge-queue.sh` checks the `ci.yml` pull request run on the current head.
  Changes limited to ignored paths merge without a run (see AGENTS.md, *Build and test*,
  for the three tested inputs under `docs/`).
- The queue admits up to three reviewed slices targeting main to hosted Mac CI and
  reserves a separate slot for tooling. After updating the workflow, update the
  checkout running the queue timer as well. A Guard marked **Defer Mac jobs** needs
  a full rerun, which the timer requests when a slot opens for that exact head.
  Run `python3 scripts/ci_window.py list` to inspect slots. On a configured Mac,
  `python3 scripts/ci_window.py train` tests the first eligible slice batch together
  in queue order. See AGENTS.md for receipt and merge checks.
- The queue merges approved slices oldest first. A newer green slice (`issue-*` branch)
  waits for the oldest slice's CI result or up to ninety minutes while that slice is
  labelled `ci-failed` and being repaired. Tooling and documentation pull requests
  neither wait nor hold.
- The queue marks a failed gate `ci-failed` with the reason. If the pull request still
  merges cleanly, re-run the failed jobs once (`gh run rerun <run> --failed`) and remove
  `ci-failed` after starting the retry. The queue skips a labelled pull request. If the
  retry fails or the branch conflicts, repair it, push, and remove the label. Unrelated
  labels leave the gate running.
- When repairing an approved pull request, merge `origin/main` into the branch and push
  plainly. Never rebase or force-push it. Only a loop's own fix round on its unapproved
  branch rebases and pushes with `--force-with-lease`.
- `scripts/local-ci.sh <pr> [<pr>...]` is the fallback when hosted runs cannot start, or the
  way to test a batch together as a train before it merges: merge the train in order by hand
  and check main's tree against the receipt.
- Out-of-scope findings go as one line on the triage issue. Nobody files issues from a
  branch, and there are no per-issue evidence documents.
- UI pull requests name the native concept board (`design/native-v0.2/boards/`) and carry an
  app screenshot or click path. The owner checks the running app from that click path; agents
  do not drive the GUI while the Mac is in use.

## Moving to the next milestone

The execution sequence and exact milestone titles are:

1. `M3.1 - Full Agent` (implemented; acceptance #50 open)
2. `M4 Data acquisition` (implemented; acceptance #58 open)
3. `M5 Illustration and layout` (active, driven by `m5-scheduler.js`)
4. `M5.1 - Studio production`
5. `M3.5 - Terrain v2`
6. `M5.5 - Cartographic production and spatial data workflows`

`m5-scheduler.js` hard-codes the M5 milestone and the slicing plan, and the `m4-round.js`
prompts name M4 and the catalog design review. Review and update both before the first
round of the next milestone.

## Without the Workflow tool

Another coding agent can run the same phases by hand. The prompt functions in `m3-round.js`
(`pickPrompt`, `planPrompt`, `implementPrompt`, `reviewPrompt`, `fixPrompt`) are the
specification of each role.

## m5-scheduler.js (2026-10-27)

Pipelined driver for M5: keeps up to `totalSlots` slices in flight (`appSlots` of them
may build the app), launching a slice the moment every issue under its *Depends on* is
merged and a slot of its lane type is free. Each slice runs `m4-round.js` as a child
workflow (implement in a persistent worktree, review on disk, fix, label `approved`).
`scripts/merge-queue.sh` merges it once the gate passes. `m5-schedule.json` is the slice
table (number, round, lane, deps) generated from the slicing plan; `done` is refreshed
from GitHub every tick. Pass `inFlightNow` for slices whose loops are already running
outside the scheduler, and `maxRound` to stop early. Measured in round 2: serial rounds
land about 0.46 slices/hour; pipelining is expected to land about 0.85.

Since 2026-10-30 the worktrees and the build-cache snapshot live on an external 2 TB volume
(`.claude/worktrees` and `.claude/cache` are symlinks to `/Volumes/Samsung2T/better-cartography/`),
so disk no longer bounds parallelism; CPU and memory do. Each tick the scheduler measures free
space on the worktrees volume (`diskFloorGb`, default 30), the 5-minute load average
(`loadCeiling`, default 24 on 16 cores) and free memory (`memFloorPct`, default 12) and launches
nothing while any is out of bounds. Ready slices launch most-blocking first (the number of open
slices a slice transitively unblocks), then by round. A control file
(`controlFile`, default `.claude/plans/m5-control.json`, `{"totalSlots": 8, "appSlots": 4,
"paused": false, "loadCeiling": 48}`) is read every tick, so the slot counts and the load ceiling
can be changed and launches paused without restarting the workflow. The `totalSlots`/`appSlots`
arguments set the initial values. Removing the file keeps the last values read. A missing
load or memory probe never holds launches or loses a tick. At most `maxLaunchesPerTick`
(default 2) slices start per tick, so the load average can catch up after the slot count is
raised. Implementers measure free disk with `df -h .` from their worktree, not `df -h /`.

The state probe attributes pull requests to issues only through GitHub's
`closingIssuesReferences` or an `issue-N-` branch name, never by searching for `#N` in text
(a colour such as `#888` in a code sample once spawned a phantom repair). A finished loop whose
pull request is still open stays in flight *parked*: it holds no slot, the slice cannot be
relaunched, and the merge releases it; a pull request closed without merging frees the slice.
For a failed gate on a pull request that still merges cleanly, the scheduler re-runs the
failed jobs once (`maxReruns`, default 1) and clears `ci-failed`. If the retry fails, the
queue restores the label and the scheduler starts a repair.
A repair merges main into the pull request branch, then the heads of every older approved,
non-draft, not `ci-failed` slice pull request (`issue-*` branches) in number order: the train.
The queue merges oldest first, so once they land this branch already carries their
registration lines and usually merges with no further repair or CI run; if an older branch is
repaired again and resolves the shared lists differently, this one conflicts once more and
gets one more repair. A `ci-failed` pull request is never carried, since it may be genuinely
red or abandoned, and forms its own train when its repair runs; if it lands later, the newer
pull request conflicts once more and spends one of its repairs. If an older pull request is
closed or loses approval after being carried, its content still reaches main through the newer
one, whose PR comment names every merged branch. The repair then pushes plainly; it never
rebases or force-pushes an approved pull request, and the permission classifier refuses
force-pushes there. It runs for a refused pull request whose loop is not running in this
scheduler (a finished, external or never-launched loop), for a conflicting one only once it is
approved. A running loop instead updates its own not-yet-approved branch in its fix round:
it rebases onto `origin/main` and pushes with `--force-with-lease` (`m4-round.js`), which is
safe because nobody else has merged that head. A repair unblocks the merge stage, the serial part
of the pipeline, so it waits for neither an implementer slot nor the load ceiling (eight
implementers keep load above it for hours); it obeys the disk and memory floors and the pause,
and at most `maxConcurrentRepairs` (default 1) repairs build at once, over the slot count. The first repair of a pull request runs light gates (format, clippy, schema
and capability checks, the tests of the crates the merge touched) and lets the hosted CI run
the rest; a repair after a red run reruns every gate. After
`maxRepairs` (default 2) attempts on one pull request the scheduler logs that it needs a human.
To limit local contention, `worktree-cache.py seed` writes a gitignored `.cargo/config.toml`
capping cargo at 6 jobs per worktree (`CARTO_WORKTREE_CARGO_JOBS`). The implementer, fix and
repair prompts run builds under `nice -n 10`.
When a slice merges, the scheduler removes its worktree with a small agent: `scripts/merge-queue.sh`
also tries, but it runs from launchd, which macOS keeps off the removable volume the worktrees
live on, so its attempt fails and is logged (it checks registration with `git worktree list`,
since a directory test is false there too). Park and release decisions are skipped on a tick whose
state probe failed, and a parked slice is released only after its pull request has been absent
for two consecutive successful ticks.
