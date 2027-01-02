# Working on the owner's development Mac

How to build, test and run local CI on the owner's Mac, and what went wrong there. AGENTS.md has
the rules; this file has the facts of one machine.

Everything in this section describes one machine (M4 Max, 16 cores, 64 GB, macOS 27.3.1) as
it was on 2027-01-02. Check each point before relying on it elsewhere.

**Git goes over HTTPS.** SSH to GitHub fails on this Mac, and `origin` is an SSH remote.
Set this before any fetch, push or `scripts/local-ci.sh`:

```sh
export GIT_CONFIG_COUNT=2 \
  GIT_CONFIG_KEY_0='url.https://github.com/.insteadOf' GIT_CONFIG_VALUE_0='git@github.com:' \
  GIT_CONFIG_KEY_1='credential.helper' GIT_CONFIG_VALUE_1='!gh auth git-credential'
```

**Local tests need the audited PROJ 9.8.1.** Homebrew here has PROJ 9.9.0, while the engine's
bounded grid path accepts only the audited 9.8.1 (ADR 0009). With Homebrew's PROJ,
`carto-data` `measurement::tests::us_survey_feet_multipart_holes_and_zm_have_independent_units`
fails with `bounded projection grid execution currently requires audited PROJ 9.8.1`. Hosted
CI does not have the problem: `.github/actions/native-dependencies` pins the 9.8.1 bottle.

A private copy of that bottle is at `.claude/cache/proj981/9.8.1` in the main checkout
(git-ignored, 797 MB; it exists only on this Mac). Three things make local runs use it:

- `source .claude/cache/proj981/ci-env.sh` before `scripts/local-ci.sh`. It sets
  `PKG_CONFIG_PATH`, `BASH_ENV`, `TEST_RUNNER_DYLD_LIBRARY_PATH`, `CARTO_REQUIRE_GPU=1`,
  `CARGO_INCREMENTAL=0` and the HTTPS settings above. `BASH_ENV` points at a one-line file
  that exports `DYLD_LIBRARY_PATH`, because macOS removes `DYLD_*` variables whenever a
  protected binary (`/bin/sh`, `nice`, `env`) starts, and every local CI step is a new bash.
- The main checkout's git-ignored `.cargo/config.toml` has
  `[env] DYLD_LIBRARY_PATH = ".../.claude/cache/proj981/9.8.1/lib"`. Cargo applies it to the
  test binaries of every worktree under the main checkout, so a plain `cargo test` in a
  worktree uses 9.8.1 without further setup.
- `xcodebuild test` reads neither. Set `TEST_RUNNER_DYLD_LIBRARY_PATH` to the same `lib`
  folder (sourcing `ci-env.sh` does it) before trusting an app-test failure.

To rebuild the copy on another machine, extract the bottle that
`.github/actions/native-dependencies/action.yml` names and set `prefix=` in its
`lib/pkgconfig/proj.pc` to where it was extracted.

**Running a local CI train.** From the main checkout:

```sh
source .claude/cache/proj981/ci-env.sh
export CARTO_LOCAL_CI_QUIET_WAIT=2400
caffeinate -i scripts/local-ci.sh <pr> [<pr>...] 2>&1 | tee <log>
```

The run ends with `LOCAL CI PASSED <merge> base <base> heads <…>` and
`LOCAL CI tree <tree>; prs …`. Merge the pull requests by hand in that order with
`gh pr merge <pr> --merge --delete-branch --match-head-commit <head>`, then confirm that
`git rev-parse origin/main^{tree}` equals the receipt's tree. A receipt is void if main or
any head moved during the run; the runner checks this itself before it prints one.

**Worktrees and disk.** `.claude/worktrees` and `.claude/cache` are ordinary folders on the
internal disk; `/Volumes/Samsung2T` is not mounted. One engine target folder grows to 20–50 GB
and the persistent local CI target to about 95 GB. Check `df -h .` before starting a build.
Deleting `engine/target` and `app/build` in a worktree nobody is building in is always safe; in
`.claude/worktrees/localci` delete `engine/target/debug/incremental` freely and the whole target
only between runs.

**Local model.** The profile `qwen3-4b-pair` (Qwen3 4B text and Qwen3-VL 4B vision, 5.0 GB)
is installed and selected, through the app's own Models window, in
`~/Library/Application Support/Better Cartography/Models`, which every build of the app on
this Mac shares.

**Running a second copy of the app.** macOS treats two builds with one bundle identifier as
the same app. To drive a second build beside one that is already open, copy the `.app`, give
the copy a distinct `CFBundleIdentifier` and re-sign it ad hoc.

**Evidence that is not in git.** `.claude/cache/handoff-2026-12-31/` and
`.claude/cache/recovery-2027-01-02/` in the main checkout hold review reports, CI logs, and
patches recovered from interrupted work. Nothing there is needed to continue.

## Hazards learned on 2027-01-02

- **A busy Mac fails timed tests.** With another test suite running in Docker, two trains failed on
  tests that waited only 3 to 5 s. `RUST_TEST_THREADS=8 CARTO_APP_CHECKS_SERIAL=1` skips nothing and
  passed. Check `ps -Ao pcpu,comm -r` before blaming the code.
- **GitHub can call a clean merge conflicted** after a long stack lands, because it gives up on many
  merge bases. If `git merge-tree --write-tree origin/main <head>` is clean, merge main into the
  branch, push plainly, and check that the merged tree is the tested one.

## Hazards learned on 2026-12-31

- **A label can void a running train.** Adding `approved` to an `issue-*` pull request gives
  it a hosted Mac slot, and the owner's queue timer merges it when the gate is green. If that
  happens while a local train is running, main moves and the train's receipt is void. Label
  after the train has merged.
- **A pull request whose changed paths are all CI-ignored merges on the label alone.** There
  is no gate to wait for, so finish the review before labelling a docs-only pull request.
- **Conflicting alone, clean in a train.** Simulate a whole train with
  `git merge-tree --write-tree` before repairing branches one by one; the Catalog v2 branches
  needed no repair.
- **Load breaks timing.** Four concurrent builders put the one-minute load above 80 on 16
  cores. Local CI waits for a quiet machine before its benchmark budgets
  (`CARTO_LOCAL_CI_QUIET_WAIT`) and retries a failed budget once. On 2026-12-31 the scene
  budget failed once under load (first frame 3.25 s against a 3 s ceiling) and passed on the
  retry, after the other builders were moved to background priority (`taskpolicy -b -p <pid>`)
  for the two minutes of measurement.
- **Do not clear a build folder on a process check alone.** A cleanup removed `engine/target`
  and `app/build` from a worktree whose `xcodebuild` did not show the path in `ps`, and the
  test run died with disk I/O errors. Ask whoever owns the worktree.
- **Generated files merge silently wrong.** Two skill branches merged the generated Rust
  skill-id array to the wrong length with no conflict marker
  (`engine/crates/carto-session/src/eval/skill_catalog.rs`, written by
  `scripts/skill_catalog.py`). Rerun the generator after every merge in the skill chain.
- **Closing keywords close needs-human issues.** A commit that says "Closes #N" closes the issue
  when it reaches main. Check each commit message in a stack before it merges.
- **Every `page.*` and `art.*` capability row needs its conformance entry**
  (`capabilities/adapters/context_page_tests.rs` and the M5 table in `carto-testkit`).
- **Two types with one name collide in the schema.** `schemars` names a second type
  `PublishProfile2` without an error, and a `$ref` then points at the wrong one. Give each type
  its own name with `#[schemars(rename = "…")]`. Two branches that each passed alone failed
  together this way on 2027-01-02.
