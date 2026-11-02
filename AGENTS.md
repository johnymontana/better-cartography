# Working in this repository

Read this before changing anything. It applies to humans and coding agents alike.

## Process rules (standing since 2026-10-16)

Introduced for Beta 0.5 on 2026-10-15 and kept by the owner on 2026-10-16 as the normal process
for every milestone. They override anything below that conflicts:

- Pick from the earliest open milestone in the execution sequence under *What this is*. Beta 0.5 is a
  feedback milestone and never gates or blocks another milestone.
- Do not file issues from a branch. Fix a small out-of-scope defect in the pull request;
  otherwise post one line on the triage issue #731. The owner triages weekly.
- One correctness review per pull request; only must-fix findings block.
- No per-issue evidence documents. The pull request body carries what changed, the
  verification commands and results, and the app click path.
- Issues are user-visible slices: "A tester can …", a click path and a screenshot as
  acceptance, with engine, FFI and Swift wiring in the same issue. An issue body fits on one
  screen.
- Hosted CI is the merge gate. It runs when a reviewed pull request gets the `approved`
  label; `scripts/merge-queue.sh` (#732) merges approved pull requests whose checks are green.
  Pull requests that change only `docs/`, `changelog.d/`, `website/` or root Markdown files
  get no run and merge without one. `scripts/local-ci.sh` is the fallback, not a requirement.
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
the issues it depends on. Pick issues labelled `agent-ready` in the earliest open milestone in
the execution sequence below, not by GitHub milestone number.
Each milestone has a status record (`docs/m1-status.md` to `docs/m5-status.md`, with
`docs/m3.1-status.md`): what it delivered, what remains, retained limitations and the merge
policy of its time. Read `docs/m1-status.md` and the active milestone's record,
`docs/m5-status.md`, first. The execution sequence, revised by the owner on 2026-10-16, is
**M3.1 Full Agent → M4 Data acquisition → M5 Illustration and layout → M5.1 Studio production →
M3.5 Terrain v2 → M5.5 → M6 → M7**. M5 was re-sliced on 2026-10-25 into 79 "A tester can …"
issues (#837–#915, label `m5-slice`); the original M5 issues are their parents, labelled `type:epic`,
and the loop picks slices only. The plan and the owner's decisions D-1 to D-8 are recorded on #68.
Milestone 18, "Map 1 - Fire tower viewshed reference map" (27 open issues on 2026-11-01),
exists; the owner has not placed it in the sequence.
M5 is being implemented now: on 2026-11-01, 47 of the 79 slices were merged
(`docs/m5-status.md`). M2 Terrain v1
([#40](https://github.com/johnymontana/better-cartography/issues/40)) and the M3 Interactive
Agent Preview ([#670](https://github.com/johnymontana/better-cartography/issues/670)) are done.
M3.1 and M4 are implemented; only their owner acceptance epics remain open, both
`needs-human`: [#50](https://github.com/johnymontana/better-cartography/issues/50) in
[M3.1, milestone 14](https://github.com/johnymontana/better-cartography/milestone/14) and
[#58](https://github.com/johnymontana/better-cartography/issues/58) in
[M4, milestone 5](https://github.com/johnymontana/better-cartography/milestone/5). Their
release qualification moved to M6: #509 and #511 for the agent, #363 for acquisition.
Milestone 12 (Terrain v2, [#479](https://github.com/johnymontana/better-cartography/issues/479))
now follows M5, except #318 (source refresh, relink and offline preparation), which moved into
M4 because M4's source refresh #360 builds on it. Milestone 10 (optional neural research)
stays deferred.

#317/#477/#478/#479 are retained pre-1.0 requirements scheduled after M5; #318 is in M4.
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
apply; a scope move or this documentation handoff does not authorize code or release work.

## Product design and UX references

For user-facing work, start with [native concept v0.2](design/native-v0.2/README.md) (the adopted design basis and its annotated boards), [the native adoption plan](docs/design/reviews/698-native-adoption-plan.md) and [the consolidated design baseline](docs/design/baseline.md)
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
scene build and cold-frame budgets), on pull requests that change `engine/` or `vendor/`
the scene regression gate (`scripts/bench-scene-ab.sh`: the PR's base and the PR interleaved
turn by turn on the same runner; fails at more than 10 % slower; needs `jq`), two CLI smoke
renders and a CLI smoke export on Natural Earth, then builds the app. `xcodebuild` prints
harmless CoreSimulator noise on this toolchain; ignore it. The app links MLX, whose Metal
shaders need Xcode's Metal toolchain: `xcodebuild -downloadComponent MetalToolchain` once per
Xcode install.
Hosted CI runs on every push to main and on a pull request's `labeled` and `synchronize`
events: adding the `approved` label starts the real run, and a push to an approved pull
request runs it again (other labels start a run whose jobs skip; see below). A Linux guard job (deployment targets, local-only guard, `cargo fmt`) runs first and
the App job is skipped when no app-affecting path changed. The two macOS jobs run side by
side on self-hosted runners on the owner's Mac, two of each since 2026-10-31. Jobs go by
label: either `carto-engine` runner takes an engine (or guard) job, either `carto-app` runner
an app job.

| Runners | Directory | Started by |
|---|---|---|
| `m3max-engine`, `m3max-app` (since 2026-10-24) | `~/actions-runner/{engine,app}` | launchd services |
| `m3max-engine2`, `m3max-app2` (since 2026-10-31) | `~/actions-runner/{engine2,app2}`, `_work` on `/Volumes/Samsung2T` | a terminal: `cd ~/actions-runner/<r> && nohup ./run.sh >> run.log 2>&1 &` |

launchd jobs cannot reach the removable volume, so the second two run from a terminal and
does not survive a reboot or logout; restart it by hand. Each runner keeps its build
directories under its tool cache, so runs are incremental and cost nothing; at job start CI
prunes stale workspace artifact sets, incremental directories and test, binary and example
executables with `scripts/prune-incremental.py <target> --keep 1`, which keeps dependency
artifacts warm. The repository variables `CI_GUARD_RUNNER`, `CI_ENGINE_RUNNER` and
`CI_APP_RUNNER` choose the runners (the guard job shares the engine label); delete them to
fall back to GitHub's images, where a run bills about three dollars and an exhausted budget
refuses even the Linux guard job. A self-hosted runner is one build slot on the Mac (about
35 GB at peak).

`.github/workflows/ci.yml` runs on the `labeled` and `synchronize` pull-request events and
sets `concurrency: ci-${{ github.ref }}` with `cancel-in-progress: true`. Adding any label
to a pull request (`ci-failed`, `in-progress`, …) therefore starts a new run, whose jobs skip
unless the label is `approved`, and that run cancels the pull request's run in progress; the
merge queue then labels the pull request `ci-failed`. Add labels only when no run is in
progress on that pull request. Removing a label and commenting start no run.

Under load the hosted jobs flake a few times a day: a SIGSEGV in the `carto_session` test
binary (runs 41313095471 on #984 and 41357060162 attempt 3 on #988, 2026-11-01), temp-dir
fixtures vanishing (`Could not open GDAL dataset …/T/.tmp…`, main run 41355179831 attempt
2), timing budgets, and 10–20 s `eventually` deadlines in the app tests
(`NativeAgentChatTests` now allows 40 s, #968). All of those passed on re-run. Before any
repair, re-run the failed jobs once (`gh run rerun <run> --failed`) and remove the
`ci-failed` label, since the merge queue skips a labelled pull request; the M5 scheduler
does both itself when the pull request still merges cleanly.

`scripts/local-ci.sh <pr> [<pr>...]` builds the merge commit GitHub would test and runs every
`run:` step of `ci.yml` from it in a persistent worktree (`.claude/worktrees/localci`). It is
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
  (`cd <main checkout> && git worktree add …`), not from inside another worktree. Since
  2026-10-30 `.claude/worktrees` and `.claude/cache` in the main checkout are symlinks to
  `/Volumes/Samsung2T/better-cartography/{worktrees,cache}` on an external drive, and
  `.claude/settings.local.json` lists both under `permissions.additionalDirectories` so
  agents can write there. Check free space where the worktree lives (`df -h .` from it), not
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
  (`CARTO_WORKTREE_CARGO_JOBS`); run long builds under `nice -n 10` so the CI runners on the
  same Mac win the CPU. Delete `engine/target` and `app/build` from the worktree when you are
  done.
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
  must-fix finding, so the owner is not needed for routine merges. That label starts hosted CI on it
  (`.github/workflows/ci.yml`: a Linux guard job, then the Engine and App jobs on macOS,
  the App job only when an app-affecting path changed), and `scripts/merge-queue.sh`
  (#732), run on a timer, merges it once the checks are green. Pull requests that change
  only `docs/`, `changelog.d/`, `website/` or root Markdown files get no run and merge
  without one. The queue merges oldest first and holds newer slice pull requests (`issue-*`
  branches) while the oldest approved slice's CI is pending or it is being repaired
  (`scripts/roadmap/README.md`). A failed run labels the pull request `ci-failed` with the
  reason; if it looks like a load flake, re-run the failed jobs once and remove the label
  (see Build and test), otherwise fix, push, and remove the label. Adding a label while a run is in progress
  cancels that run (see Build and test). Hosted CI tests each pull request against main as it was
  when the run started; the run on main after the merge, which also carries the scene
  regression gate, catches what two merges in a row break together. `scripts/local-ci.sh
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
  (`deps/triplets/arm64-osx-release.cmake`) all target 27.0, and both CI jobs run on macOS 27
  (the self-hosted runners, or the `xcode-27` image when the runner variables are deleted).
  Keep the five equal and raise them together; `scripts/check-deployment-target.sh` (run by CI and `make test`) fails if they differ.
- The `gdal` crate is pinned to a git revision until a crates.io release supports GDAL 3.13.
- `skia-bindings` is vendored in `vendor/` with a build-script patch that keeps Skia's
  hidden `std::exception` typeinfo from breaking DuckDB's error handling (#95); a `skia-safe`
  upgrade must re-vendor and re-apply it (`vendor/skia-bindings/PATCH.md`).
- DuckDB spatial types geometry columns as `GEOMETRY('EPSG:4326')`; read the CRS from the type.
  Only DuckDB's `v1.5.0` storage format keeps that type in a file, so every database file is
  written in it (`carto_data::STORAGE_VERSION`, #186). A package from before keeps plain
  `GEOMETRY` columns; its layers' CRS is still in `project.json`, which is what rendering uses.
- The GitHub Actions budget ran out on 2026-10-10 after two days of running both macOS jobs
  on every push; the owner restored it on 2026-10-15 with the `approved`-label trigger,
  the Linux guard job and the paths filter in place. If hosted runs fail in seconds without
  starting, the budget is exhausted again: gate merges on `scripts/local-ci.sh` until it is
  raised. Since 2026-10-24 the macOS jobs run on the owner's self-hosted runners and spend no
  budget at all.
- The agent runs local models only (ADR 0004, amendment of 2026-10-13): no cloud provider,
  Private Cloud Compute or download in its inference path. `scripts/check-agent-local-only.sh`
  (CI and `make test`) enforces it; only `app/Packages/CartoAgent/Sources/CartoAgent/Install`
  may import HuggingFace.
- `NSDocument` writes packages atomically, so the database works on a per-document copy and is
  exported into the package on save (ADR 0003).
