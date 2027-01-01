# Working in this repository

Read this before changing anything. It applies to humans and coding agents alike.

## Process rules (standing since 2026-10-16)

Introduced for Beta 0.5 on 2026-10-15 and kept by the owner on 2026-10-16 as the normal process
for every milestone. They override anything below that conflicts:

- Follow the execution sequence and the owner direction of 2026-12-31 under *What this is*.
  **M5.2 work may begin now while
  M5 human verification is pending.** Beta 0.5 groups feedback and never blocks another milestone.
- Do not file issues from a branch. Fix a small out-of-scope defect in the pull request;
  otherwise post one line on the triage issue #731. The owner triages weekly.
- One correctness review per pull request; only must-fix findings block.
- No per-issue evidence documents. The pull request body carries what changed, the
  verification commands and results, and the app click path.
- Issues are user-visible slices: "A tester can …", a click path and a screenshot as
  acceptance, with engine, FFI and Swift wiring in the same issue. An issue body fits on one
  screen.
- `.github/workflows/ci.yml` is the merge gate. The `approved` label starts it after review.
  `scripts/merge-queue.sh` (#732) merges approved pull requests once the gate passes or
  when all changed paths are ignored (see *Build and test*).
  `scripts/local-ci.sh` remains an optional fallback.
- Local-only inference and truthful reporting stay mandatory.

## Beta 0.5: tester feedback

Beta 0.5 ([milestone 15](https://github.com/johnymontana/better-cartography/milestone/15),
epic #733, `docs/beta-0.5.md`) is the signed, notarized build for invited testers. Since
2026-10-16 its milestone **groups user feedback**; it is not an execution gate. Tester and
dogfooding findings arrive on triage issue #731 and the owner triages them. A finding to fix
now becomes an issue in the active milestone; the rest stay in Beta 0.5 as the record of
feedback. Do not pick from Beta 0.5 unless the owner moves an issue into the active milestone.
Known gaps go in the release notes.

## What this is

Better Cartography: a Mac-native cartography app. `PLAN.md` is the product and engineering
plan; `docs/adr/` holds the architecture decisions. GitHub milestones M0–M7, their
intermediate milestones and issues track execution. Each issue has Context, Tasks, Acceptance and Pointers sections and names
the issues it depends on. Read `docs/m1-status.md` and `docs/m5-status.md` for the handoff. For the 3D, M5.2,
Studio UI and Catalog v2 work as it stood at the pause of 2026-12-31, read
`docs/handover-2026-12-31.md` first.
Use this execution sequence (owner revision of 2026-12-28) wherever older status records
or scheduler notes differ. GitHub milestone numbers do not determine priority.

**M3.1 Full Agent → M4 Data acquisition → M5 Illustration and layout →
M5.2 Spatial workflow skills → M5.1 Studio production → M3.5 Terrain v2 → M5.5 → M6 → M7**.

Pick `agent-ready` issues with satisfied dependencies from the earliest open milestone.
For [M5.2 Spatial workflow skills](https://github.com/johnymontana/better-cartography/milestone/19),
the pending M3.1, M4 and M5 sign-offs do not block implementation. Pick issues directly
from milestone 19 using the [execution index #1091](https://github.com/johnymontana/better-cartography/issues/1091).
Its 43 original slices (#1092 to #1134) are merged. Remaining as of 2026-12-31: the journeys
#1135 to #1137 (draft pull requests #1214, #1216 and #1217; they need a supported local
model and an independent review), #1107, #1109 and #1112, reopened for cartographer review,
and the 24 skill issues filed on 2026-12-31 (#1461 to #1464 and #1466 to #1485).
Check each issue's explicit dependencies.

**Owner direction of 2026-12-31.** The owner selected four streams to run in parallel. Late
the same day he paused implementation to hand the work to a new coding agent; the
selections stand. The relative order of the other milestones is unchanged.

- [3D cartographic scenes and publishing, milestone 21](https://github.com/johnymontana/better-cartography/milestone/21)
  ([index #1229](https://github.com/johnymontana/better-cartography/issues/1229)) is selected
  for implementation in full. Land the existing slices first (scenes and editing, publishing
  profiles and builds, the authoring gate in #1343, GLB export, terrain frames and
  PNG/SVG/PDF export), then physical relief (#1335, #1336, #1339), then survey,
  photogrammetry, web, recovery and qualification. The owner confirmed this order on
  2026-12-31. P09 #1319 and P10 #1320 close the existing slices, in parallel with physical
  relief; the rest of physical relief (#1337, #1338, #1340) follows #1339 as a second lane
  beside the survey wave. W01 #1329 implements the minimal static bundle itself and does not
  wait for #89. The optional G04 #1304 and G05 #1305 are not scheduled: no agent starts
  them. Slices land as one pull request per
  issue, tested and merged in order as local CI trains. Scene edits must be refused outside
  debug, test or `CARTO_SCENE_AUTHORING=1` builds until #1457 lands: add that check to
  #1443's branch, or as the next pull request if #1443 has already merged. Milestone 21 is
  built now but stays post-1.0: it gates no release and is not a 1.0 commitment. #1267 stays
  open as the owner's gate: it is not marked satisfied, and implementation proceeds while it
  is open. Issues
  labelled `needs-human` stay open for the owner to accept: land their code, but do not
  close them or mark them satisfied. The one exception is #1300, which the owner decided on
  2026-12-31: the merge of #1458 closes it and it is not reopened (see the handover).
  Milestone 21 issues carry no `agent-ready` label; pick
  from index #1229 and each issue's *Needs* list, in the order in `docs/3d-status.md`.
- M5.2 (milestone 19) continues as described above. `docs/m5.2-status.md` has its state,
  the plan for the remaining skills and the owner's choices for them. Its stacks land in
  this order: the skill chain (#1487 to #1498), the journeys (#1214, #1216, #1217), then the
  chain for #1474 to #1485. A pull request whose only open acceptance line needs a person
  merges with `Refs` and leaves its issue open for the evidence.
- Studio UI (milestone 20) is active again. See *Product design and UX references*.
- Catalog v2 (M8, [milestone 16](https://github.com/johnymontana/better-cartography/milestone/16)):
  complete. Its last 25 pull requests merged on 2026-12-31 as one local CI train, and the
  milestone has no open issue.

Implementation in these streams paused late on 2026-12-31 for the handover. An agent that
takes them up does not continue on an earlier thread's instructions. It reads
[the handover](docs/handover-2026-12-31.md) first, then the comments headed
"Handover 2026-12-31" and "Owner decisions" on its stream's index issue (#1229, #1091 or
#1218; the Catalog v2 drain has no index issue). The first was written before the owner's
answers of that night: what it lists as waiting for him is answered in the second, and in
the handover under *Decided by the owner after the pause*. By the owner's decision of 2026-12-31 that agent has the full
loop in milestones 19, 20 and 21: branch, commit, push, open pull requests, one correctness
review, add `approved`, and merge by hand once the hosted gate or a local CI train passes.

**iOS apps (owner direction of 2026-12-31).** Apart from the four streams above, the owner made
[milestone 22](https://github.com/johnymontana/better-cartography/milestone/22) active: a free
Reader for published maps and an iPad authoring app. It is not part of that handover. Read
`docs/ios-status.md` first, then the iOS paragraph under *Product design and UX references*.

M5 remains open for the offline package check (#913) and independent PDF/X-4 validation
(#914). Technical qualification (#390) and then customer and print-shop acceptance (#391)
remain required for #68. See `docs/m5-status.md` for the evidence. The M5 scheduler only
picks `m5-slice` issues from the 2026-10-25 split (#837–#915). The original M5 issues are
their parents, labelled `type:epic`. The plan and the owner's decisions D-1 to D-8 are on #68.

Milestone 18, "Map 1 - Fire tower viewshed reference map" (23 open tasks plus their parent on 2026-12-25),
exists; the owner has not placed it in the sequence.
M2 Terrain v1
([#40](https://github.com/johnymontana/better-cartography/issues/40)) and the M3 Interactive
Agent Preview ([#670](https://github.com/johnymontana/better-cartography/issues/670)) are done.
M3.1 and M4 are implemented; only their owner acceptance epics remain open, both
`needs-human`: [#50](https://github.com/johnymontana/better-cartography/issues/50) in
[M3.1, milestone 14](https://github.com/johnymontana/better-cartography/milestone/14) and
[#58](https://github.com/johnymontana/better-cartography/issues/58) in
[M4, milestone 5](https://github.com/johnymontana/better-cartography/milestone/5). Their
release qualification moved to M6: #509 and #511 for the agent, #363 for acquisition.
Milestone 12 (Terrain v2, [#479](https://github.com/johnymontana/better-cartography/issues/479))
follows M5.1, except #318 (source refresh, relink and offline preparation), which moved into
M4 because M4's source refresh #360 builds on it. Milestone 10 (optional neural research)
stays deferred.

#317/#477/#478/#479 remain pre-1.0 requirements.
M2's local-input integrity #476 and baseline qualification #320 are closed. Older M3 #328/#50
references to required M2 mean revised #40. M3.1 retains complete v1 capability coverage;
M3 preview exposes a bounded host-selected subset, with unsupported operations unavailable.
Enforce the subset in controlled engine dispatch (#672); active constraints with unfinished
enforcement refuse preview mutations while inspection remains available. In M3.1, expose
every implemented v1 capability,
report unavailable v2 operations honestly, and add their coverage through #477 when they
ship. The exact mapping and proposed M3 issue wording are in `docs/m2-status.md`.
The exact current preview and deferral mapping is in `docs/m3/671-interactive-preview-scope.md`
and `docs/m3.1-status.md`. The missing actual 16 GB qualification is unmet; it is now part
of M6 release qualification #511 (with named-hardware resource and latency qualification
#509), not an M3.1 gate (#50 was rewritten on 2026-10-16).
Explicit issue dependencies, current review/CI/native rules and owner authorization still
apply. Permission to begin M5.2 and the owner's selections of 2026-12-31 do not extend to
any other milestone or to releases.

## Product design and UX references

[Studio UI, milestone 20](https://github.com/johnymontana/better-cartography/milestone/20)
is **active by owner request**: authorized on 2026-12-28, paused on 2026-12-30 and resumed
on 2026-12-31. Remaining: #1295 (pull request #1440), #1296 and owner acceptance #1218.
Work through its dependencies independently
of the other milestones, whose relative order is unchanged. It is separate from M5.1 Studio production.
For milestone 20 use [the index #1218](https://github.com/johnymontana/better-cartography/issues/1218),
[Studio v1](design/studio-v1/README.md), the [contract](docs/design/studio.md),
[dependencies](docs/design/studio-roadmap.md) and [route inventory](docs/design/studio-routes.md).
Use the Studio board for the PR comparison and the older domain board where applicable.
Retain the existing behavioral contracts, one-document model and qualification gates.

[iOS apps, milestone 22](https://github.com/johnymontana/better-cartography/milestone/22)
is **active by owner request** of 2026-12-31 and independent of the execution sequence, whose
relative order is unchanged. It covers two apps, both requiring 27.0: the free, universal Better
Cartography Reader (`com.bettercartography.reader`), which opens published maps and does not link
the engine, and Better Cartography for iPad (`com.bettercartography.ipad`), authoring at Mac
parity in phases P1 to P4. Start with [`docs/ios-status.md`](docs/ios-status.md) and
[the index #1500](https://github.com/johnymontana/better-cartography/issues/1500), then pick
`agent-ready` issues of milestone 22 with satisfied dependencies. The three tracks use
`[iOS F nn]` for foundation, `[iOS R nn]` for publish and Reader, and `[iOS P nn]` for iPad
authoring. The references are
[ADR 0019](docs/adr/0019-iphone-reader-and-ipad-authoring.md), the [contract](docs/design/ios.md),
the [published-map format](docs/design/published-map.md) and the
[roadmap](docs/design/ios-roadmap.md), from which the slices are filed. Sources live under `app/`
and are proprietary. The engine-on-iOS build scripts and the iOS host app are on branch
`ios/engine-spike` (draft pull request #1501), which is not merged as it stands: the foundation
slices take its changes piece by piece. `docs/ios-status.md` says what that proof reached; its
results are reported, not yet independently verified. The #420 admission gates
are waived for this milestone (owner, 2026-12-31). Signing, device runs, pricing and App Store
release are the owner's; issues labelled `needs-human` stay open for the owner. For iOS user-facing
work, put a simulator click path and a screenshot in the pull request, and say "simulator only"
where nothing ran on a device. The concept-board rule below applies once `design/ios-v1` exists.
Local-only inference and truthful reporting apply unchanged.

For other user-facing work, start with [native concept v0.2](design/native-v0.2/README.md) (the adopted design basis and its annotated boards), [the native adoption plan](docs/design/reviews/698-native-adoption-plan.md) and [the consolidated design baseline](docs/design/baseline.md)
and [design index](docs/design/README.md). The [package registry](docs/design/package-registry.json)
pins the reviewed specifications, prototypes and requirement IDs. For M3.1, prioritize
the shell and collaboration/recovery packages and the
[native readiness review](docs/design/reviews/698-native-readiness.md); where the readiness review and
the adoption plan differ (layout, compact behaviour, design reference), the adoption plan wins.
For M5, concept boards 18 to 23 (`18-layout` to `23-export`) are the design reference
(decision D-6 on #68); note deviations in each pull request.

Use these references within the current issue scope and owner-directed execution plan.
Accepted design direction is distinct from native qualification; simulated prototypes
do not establish shipped capabilities, model quality or accessibility acceptance.
Preserve document identity, pending drafts, manual edits, Undo, permissions and truthful
progress/Stop outcomes. Cite the relevant design revision and requirement IDs in
implementation PRs, explain deviations, and provide concrete native verification steps.
A pull request that changes user-facing UI also names the native concept board it implements
(`design/native-v0.2/boards/`) and puts a screenshot of the running app beside the matching
concept state (`--demo <state>`) in its body, noting any deviation and whether it was
intended.

Resolve conflicts explicitly rather than silently overriding issue contracts. In particular,
coordinate #507's command-bar Escape behavior with #726's shell dismissal rule.
#726/#727 are separate shell implementation tasks, not implicit additions to an unrelated
M3.1 issue. Catalog, processing and vector designs do not pull later-milestone capabilities
into the current agent scope. The [journey audit](docs/design/reviews/698-complete-journey-audit.md)
records remaining design work and existing owners; it does not change milestone scheduling.

## Layout and ownership

| Path | Language | Notes |
|------|----------|-------|
| `engine/` | Rust 2024 edition | All behaviour lives in `carto-session`; `carto-ffi` and `carto-cli` are thin wrappers. Apache-2.0. |
| `app/` | Swift 6, AppKit + SwiftUI | Generated Xcode project (`xcodegen`), edit `app/project.yml` not the project. Proprietary. |
| `app/iOS/` | Swift 6, UIKit + SwiftUI | Planned (ADR 0019), not on main as of 2026-12-31: the Reader and the iPad authoring app, with their own xcodegen spec, separate from `app/project.yml`. Proprietary, as all of `app/`. |
| `ml/` | Python | Relief-shading model. |
| `skills/`, `evals/` | Markdown, YAML | Agent playbooks and eval tasks. |
| `deps/`, `scripts/` | shell | Native dependency builds and the engine packaging script. |
| `vendor/` | Rust | Patched third-party crates, under their own licenses; see each `PATCH.md`. |

## Build and test

```sh
make test        # cargo test for the engine (needs: brew install gdal pkgconf)
make engine      # cargo build --workspace
make bindings    # engine XCFramework + UniFFI Swift bindings → app/Packages/CartoEngine
make app         # xcodegen generate + xcodebuild (ad-hoc signed) into app/build
make app-test    # the app's unit tests (hostless bundle; does not launch the app)
make run         # build and launch the app
make fixtures    # Natural Earth test data into testdata/natural-earth
make schemas     # regenerate schemas/*.schema.json after changing a carto-core type
make bench-labels   # label placement vs. the baseline saved by make bench-labels-baseline
make bench-scene    # scene build and canvas frame vs. make bench-scene-baseline
make bench-scene-ab # BASE=<commit>: what CI's scene regression gate runs
scripts/local-ci.sh <pr> [<pr>...]  # CI's steps for a pull request, or a train of them, on this Mac (see below)
```

Before opening a PR, from `engine/`: `cargo fmt --all --check`, `cargo clippy --workspace
--all-targets -- -D warnings`, `cargo test --workspace`. CI runs exactly these, then the
benchmark budgets (`cargo bench -p carto-labels --bench place -- --test`, the label
placement budget, and `cargo bench --workspace --bench scene --profile dev -- --test`, the
scene build and cold-frame budgets), two CLI smoke renders and a CLI smoke export on
Natural Earth. For changes to `engine/` or `vendor/`, the scene regression gate runs on
pushes to main and in local CI. `scripts/bench-scene-ab.sh` interleaves the base and the
merge on the same runner and fails at more than 10 % slower (needs `jq`). `xcodebuild` prints
harmless CoreSimulator noise on this toolchain; ignore it. The app links MLX, whose Metal
shaders need Xcode's Metal toolchain: `xcodebuild -downloadComponent MetalToolchain` once per
Xcode install.

Both workflows use standard GitHub-hosted runners. Compute is free for this public
repository. Cache and artifact storage remain limited.

- `.github/workflows/ci-fast.yml` runs script and portable Rust checks on Linux when a pull
  request opens, reopens or receives a push, on pushes to main and by manual dispatch.
  These checks give early feedback. The queue only accepts a `ci.yml` pull request run
  on the current head.
- `.github/workflows/ci.yml` runs when the reviewer or orchestrating agent adds `approved`,
  on subsequent pushes to an approved pull request, on pushes to main and by manual dispatch.
  A merged close event cancels leftover PR work in its own concurrency group. Unrelated
  labels cannot cancel an active gate. `Guard (Linux)` on `ubuntu-latest` checks
  deployment targets, local-only inference and formatting, and decides whether the app is
  affected. For new PR runs, the oldest three approved `issue-*` PRs targeting main and
  one independent tooling PR enter Mac CI. Drafts and `ci-failed` PRs are excluded.
  A successful Guard with the **Defer Mac jobs** step still needs the full gate. Keep the
  timer checkout up to date. `scripts/merge-queue.sh` reruns deferred checks as slots open.
  Main and manual runs are independent. After admission, `Engine (Rust)` and, for app-affecting changes, `App (Xcode)`
  run in parallel on separate `xcode-27` runners. Cold builds have 90 minutes for Engine
  and 120 minutes for App. Manual runs always include App. Only the App job disables
  Rust LTO and uses 16 codegen units for its three release builds. Engine benchmarks
  and distribution builds retain the workspace release profile.
  `.github/actions/native-dependencies` pins the Homebrew bottle for the audited PROJ 9.8.1
  grid implementation (ADR 0009). Check both `pkg-config --modversion proj` and
  `gdalinfo --build` when updating that pin. A Mac whose Homebrew PROJ is newer fails local
  engine tests on the bounded grid path with `requires audited PROJ 9.8.1`;
  `docs/handover-2026-12-31.md` describes the private 9.8.1 copy on the owner's development
  Mac and how local CI is pointed at it.
- A pull request that changes only `app/iOS/`, `scripts/ios/` and optionally CI-ignored paths
  merges on a successful `iOS-only changes` step in Guard, takes no Mac slot and neither holds
  nor waits for Mac slices.
- For pushes and pull requests both workflows ignore `docs/`, `changelog.d/`, `website/`,
  root Markdown files and `.github/workflows/website.yml`. Four test inputs under `docs/`
  trigger both workflows under the usual approval rules. They are
  `docs/design/studio-routes.md`, `docs/m3-status.md`,
  `docs/qa/tetons-fixture/rivers-style.json` and `docs/qa/tetons-fixture/terrain-import.json.in`.
  Keep both filters aligned with `CI_IGNORED` in `scripts/local_ci_plan.py`, which the queue uses.

On 2026-11-01 the previous runners saw a SIGSEGV in the `carto_session` test
binary (runs 41313095471 on #984 and 41357060162 attempt 3 on #988), missing temporary
fixtures (main run 41355179831 attempt 2), timing budget failures and missed 10–20 s
`eventually` deadlines in app tests (`NativeAgentChatTests` now allows 40 s, #968).
All passed on re-run.

For a failed gate on a pull request that still merges cleanly, re-run the failed jobs once
(`gh run rerun <run> --failed`) and remove the `ci-failed` label after starting the retry.
The queue skips a labelled pull request. The M5 scheduler handles this automatically.

On a configured Mac, `python3 scripts/ci_window.py list` shows current slots and
`python3 scripts/ci_window.py train` tests up to three approved main-bound slices in
order. Review the dependencies first. The selector omits PRs still based on parents,
stops at failed or external slices, pins the heads and rechecks approval and main
before issuing a receipt. It never merges. Keep explicitly ordered batches available
for dependencies outside this selection.

`scripts/local-ci.sh <pr> [<pr>...]` builds the merge commit GitHub would test and replays
the applicable `ci.yml` steps in a persistent worktree (`.claude/worktrees/localci`). It is
the fallback when the hosted runners cannot be used, or the way to test a batch of approved
pull requests together before they merge: several form a train, each head is merged in turn
and the steps run once. Merge the train by hand in the receipt's order and check that main's
tree equals its `LOCAL CI tree`. It runs the engine
and app jobs concurrently unless the train changes `engine/` or `vendor/`: those runs are serial
because the scene A/B gate temporarily checks out the base in the shared worktree (#697).
`CARTO_LOCAL_CI_SERIAL=1` forces serial execution for any change. It skips the app job when no
app-affecting path changed (the receipt says so; `CARTO_LOCAL_CI_FULL=1` forces it) and runs the
workspace tests with `cargo nextest` when it is
installed (`CARTO_LOCAL_CI_NEXTEST=0` keeps `cargo test`); `scripts/local_ci_plan.py` holds those
rules. A pull request that changes `ci.yml` changes what it runs, so review such changes before
relying on it.
Metal tests print `skipped <test>: no Metal device` and pass where there is no GPU (some
CI runners); set `CARTO_REQUIRE_GPU=1` (as `make test` does) to make that a failure.

## How work moves

- One issue, one branch, one pull request whose commit says `Closes #N`. Work in a git worktree
  under `.claude/worktrees/` (gitignored); create it from the main checkout
  (`cd <main checkout> && git worktree add …`), not from inside another worktree. Check
  where `.claude/worktrees` and `.claude/cache` in the main checkout live before relying on
  them (`ls -ld .claude/worktrees .claude/cache`). They can be ordinary folders or symlinks
  to `/Volumes/Samsung2T/better-cartography/{worktrees,cache}` on an external drive (the
  setup of 2026-10-30, which also needs both listed under `permissions.additionalDirectories`
  in `.claude/settings.local.json` so agents can write there). On the owner's development
  Mac, as of 2026-12-31, they are ordinary folders on the internal disk and
  `/Volumes/Samsung2T` is not mounted.
  Check free space where the worktree lives (`df -h .` from it), not
  `df -h /`. Documentation-only work
  needs no build-cache seed. When builds are required, seed its build caches:
  `python3 scripts/worktree-cache.py seed <worktree>`. This APFS-clones an immutable snapshot
  published after successful local CI, under `.claude/cache/worktree-build`. Do not copy a
  live build directory or share/symlink a Cargo target between worktrees. If no snapshot is
  available, or a clone fails, the helper explains the cold-build fallback and removes its
  partial copy. Local CI serializes its runs and publishes a fresh snapshot only when both
  jobs finish. Seeding invalidates workspace and vendored Rust artifacts so older source
  mtimes cannot reuse another checkout's code; external dependency caches stay warm. To
  bootstrap manually, stop all builds in the source checkout first, then run
  `python3 scripts/worktree-cache.py publish <source-checkout>`; do not restart its app build
  until publication finishes. A fresh worktree build can take 10 GB or more. Seeding also
  writes a gitignored `.cargo/config.toml` capping cargo at 6 jobs
  (`CARTO_WORKTREE_CARGO_JOBS`). Run long builds under `nice -n 10` to limit contention
  between worktrees. Delete `engine/target` and `app/build` from the worktree when you are done.
- Start from current `origin/main` (`git fetch origin` and rebase onto it). If `git rev-parse
  --is-shallow-repository` prints `true`, run `git fetch --unshallow origin` before rebasing.
  A loop's own fix round on its not-yet-approved branch still rebases onto `origin/main` and
  pushes with `--force-with-lease` (`scripts/roadmap/m4-round.js`); nobody else has merged
  that head. A repair of an approved pull request, by the M5 scheduler's repair child or by
  hand, merges `origin/main` (and, in the scheduler, the heads of older approved slice pull
  requests: the train, `scripts/roadmap/README.md`) into the branch and pushes plainly; it
  never rebases or force-pushes, and the permission classifier refuses force-pushes there.
- A reviewed pull request gets the `approved` label from whoever ran the review loop: since
  2026-10-25 the orchestrating agent adds it itself once the correctness review has no
  must-fix finding, so the owner is not needed for routine merges. The label starts the
  merge gate described above. `scripts/merge-queue.sh` (#732) runs on a timer and merges
  oldest first. It holds newer slices (`issue-*` branches) while the oldest approved
  slice's CI is pending or it is being repaired (`scripts/roadmap/README.md`). As of
  2026-12-31 the owner runs that timer outside the development Mac: an approved pull
  request with a green hosted gate can merge without further action. The queue
  marks a failed gate `ci-failed` with the reason. Follow the retry policy above, then fix
  any persistent failure, push and remove the label. CI tests each pull request against
  main as it was when the run started. The run on main after the merge catches what two
  merges in a row break together. `scripts/local-ci.sh
  <pr> [<pr>...]` is the fallback when the hosted runners cannot be used, or when a batch
  should be tested together as a train before it merges: merge the train in order, then
  check that `main`'s tree equals the `LOCAL CI tree` the receipt printed. Run it again if
  `main` moved after the run. `docs/m1-status.md` lists the files that usually conflict and
  how to resolve them.
- App changes need a check in the running app before or soon after merging. The developer's
  screen may be in use: don't drive the GUI (System Events, synthetic clicks) unless the Mac
  has been idle for a while, and never while someone is typing. Put exact click-by-click steps
  in the pull request so whoever checks can follow them.
- Do not file issues from a branch. Fix a defect outside your issue in the pull request when
  it is small; otherwise post one line on the triage issue #731 (area, one
  sentence, pull request number, file and line). The owner files real issues from there.

## Conventions

- One behaviour, one place: add engine features to `carto-session` (or the crate below it),
  then expose through `carto-ffi` and `carto-cli`. Never put logic in the Swift layer that
  the CLI would also need.
- Every project mutation is a `Command` with `apply`/`revert` (`carto-core::command`) so undo,
  the agent's transactions and the CLI stay consistent.
- Rendering backends consume only the display-list IR (`carto-core::display_list`). Do not
  draw from geometry directly.
- Style properties are constants or SQL evaluated by DuckDB; do not add a second expression
  language.
- Swift: main-actor UI, `nonisolated` for document read/write paths, no force-unwraps outside
  `loadView`. The engine object is `Sendable`; call it from any thread.
- Tests: unit tests next to the code; golden-image tests for rendering (committed PNGs under
  `carto-render/tests/golden/`); keep fixtures small or fetched by `testdata/fetch.sh`, and
  make tests that need fetched fixtures skip and pass when they are absent.
- Every capability row in the `page` or `art` domain (`page.*`, `art.*`) needs an entry in
  `TABLE` in `engine/crates/carto-session/src/capabilities/adapters/context_page_tests.rs`
  (#911): the conformance test fails, naming the missing rows, until it has one. Two slices
  that each add rows can merge green side by side and still turn main red together (#976 and
  #958 did on 2026-11-01), so check the table after merging main.
- Decisions that change §4.2 of the plan get an ADR in `docs/adr/` (template there).
- Commit messages: imperative subject, body explains why; reference the issue (`Closes #N`).
- The changelog entry from a branch goes in a new file `changelog.d/<issue>-<slug>.md`
  (folded into `CHANGELOG.md` at release time), never in a shared one. No per-issue evidence
  documents: the pull request body carries what changed, the verification commands and
  results, and the app click path. `docs/m3-status.md` and `CHANGELOG.md` are edited only
  when merging, so concurrent branches and CI trains do not conflict on them.
- Do not commit anything under `app/build`, generated bindings, model weights or data; see
  `.gitignore`.

## Known constraints

- Minimum macOS is 27 (ADR 0006): the app (`app/project.yml`), the engine
  (`engine/.cargo/config.toml`), its Swift package (`app/Packages/CartoEngine/Package.swift`),
  the agent package (`app/Packages/CartoAgent/Package.swift`) and the static vcpkg dependencies
  (`deps/triplets/arm64-osx-release.cmake`) all target 27.0. Both native CI jobs run on
  macOS 27 (`xcode-27`). Keep the five equal and raise them together.
  `scripts/check-deployment-target.sh` (run by CI and `make test`) fails if they differ.
- Both iOS apps require 27.0 (ADR 0019; ADR 0006, amendment of 2026-12-31): iOS 27.0 and
  iPadOS 27.0, equal to the macOS minimum. The check above covers only macOS until the slice
  that adds the first iOS target extends it. A 27.0 app does not launch on the iOS 26.5
  simulator runtime, the only one on the owner's development Mac on 2026-12-31, which is why
  the engine spike targets 26.0 as a stopgap: install the iOS 27 runtime before reporting a
  simulator check.
- The `gdal` crate is pinned to a git revision until a crates.io release supports GDAL 3.13.
- `skia-bindings` is vendored in `vendor/` with a build-script patch that keeps Skia's
  hidden `std::exception` typeinfo from breaking DuckDB's error handling (#95); a `skia-safe`
  upgrade must re-vendor and re-apply it (`vendor/skia-bindings/PATCH.md`).
- DuckDB spatial types geometry columns as `GEOMETRY('EPSG:4326')`; read the CRS from the type.
  Only DuckDB's `v1.5.0` storage format keeps that type in a file, so every database file is
  written in it (`carto_data::STORAGE_VERSION`, #186). A package from before keeps plain
  `GEOMETRY` columns; its layers' CRS is still in `project.json`, which is what rendering uses.
- The Actions budget outage of 2026-10-10 led to the `approved` trigger, Linux guard
  and path filters on 2026-10-15. For current runner and storage rules see *Build and test*.
- The agent runs local models only (ADR 0004, amendment of 2026-10-13): no cloud provider,
  Private Cloud Compute or download in its inference path. `scripts/check-agent-local-only.sh`
  (CI and `make test`) enforces it; only `app/Packages/CartoAgent/Sources/CartoAgent/Install`
  may import HuggingFace. The local model profile used for assisted checks is
  `qwen3-4b-pair` (owner decision of 2026-12-31). It is installed on the owner's development
  Mac through the app's Models window; agents do not fetch models any other way.
- `NSDocument` writes packages atomically, so the database works on a per-document copy and is
  exported into the package on save (ADR 0003).
