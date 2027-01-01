# 3D scenes and publishing (milestone 21) — status and remaining work

**2026-12-31 pause.** [Milestone 21](https://github.com/johnymontana/better-cartography/milestone/21),
"3D cartographic scenes and publishing", adds reusable 3D scenes to `.bcarto` projects: a scene
that exists without a page, model export (GLB and an artist kit), linked print views (Terrain
Frames and full-size proofs), survey import and drone photogrammetry, static web delivery and
physical relief. Its execution index is
[#1229](https://github.com/johnymontana/better-cartography/issues/1229). It has 64 issues, all
open. The owner selected the milestone for implementation in full on 2026-12-31 and paused
implementation the same night to hand the work to a different coding agent. The selection
stands. [#1267](https://github.com/johnymontana/better-cartography/issues/1267), the owner's
selection gate, and every issue labelled `needs-human` stay open for the owner: implementation
proceeds while they are open, and no merge or agent action marks them satisfied. The one
exception is #1300: the owner decided it late on 2026-12-31, and it closes when #1458 merges
(decision 7). The next
action is to finish and land the existing stack (*Landing the stack*), because every other
issue builds on it. Read [AGENTS.md](../AGENTS.md) first.
[The handover of 2026-12-31](handover-2026-12-31.md) records the state across all streams.

## State at the pause

Measured late on 2026-12-31, after everything below was written. Where this block and the
text below differ, this block wins.

| | State |
|---|---|
| `integration/3d` | `965f057aa`, on GitHub. Contains main `400cf1343` and the stack up to `issue-1317`. Does not contain `origin/issue-1281` (`ac805a9db`), `origin/issue-1286` (`e8f39ab7c`) or `issue-1318`. |
| Engine checks on `965f057aa` | `cargo fmt --all --check` clean; `cargo clippy --workspace --all-targets -- -D warnings` clean; `cargo test --workspace` with `CARTO_REQUIRE_GPU=1 CARTO_REQUIRE_HTTPFS=1` and PROJ 9.8.1: 125 test binaries, 4462 passed, 0 failed, 19 ignored. Deployment-target and local-only guards pass; `make schemas` is up to date. |
| App checks on `965f057aa` | Not run: no release CLI, bindings, app build, hostless tests or smoke journeys on this tree. |
| The stack | 27 branches, unchanged on 2026-12-31 except that every head is on GitHub. 20 pull requests (#1443 to #1460, #1465, #1486), 7 branches without one. No restack was started. |
| `issue-1318` | `f23f8fca4`, one work-in-progress commit, never compiled. |
| `issue-1319` | `7a869f705`, the render half of P09 on top of `integration/3d`, never compiled. Its parent is the integration branch, so move the commit onto the restacked `issue-1318` before opening a pull request. |
| #1273 | head `2c8fda916`, reviewed, three stale sentences fixed. |
| #1442 | head `e6cdac982`, draft; its Mac walk-through has not been run. |

So `965f057aa` is now known to compile and to pass the engine checks, which the list under
*Not verified* could not say. Nothing is known about `7a869f705` or `f23f8fca4`.

The owner answered the open decisions after this block was written, all but decision 5. His
answers are under *Decisions waiting for the owner* and win over any other section that
calls one open or gives an instruction they replace.

The first step for whoever continues is the scene authoring check the owner chose (decision
6), so that it is on `issue-1269` before the cascade pushes to that branch. Then merge main
and the new head of `issue-1269` into `integration/3d` (precondition 2 of *Landing the stack*),
repeat the engine checks, run the app checks there (none has been run on `integration/3d`), and
then *Landing the stack*.

**Main moved after this was measured.** The 25 Catalog v2 pull requests merged late on
2026-12-31 and main is now `f953faa28`. Where the text below says main is `400cf1343`, read
the new head. `integration/3d` conflicts with it in two files,
`engine/crates/carto-session/src/acquisition.rs` and `page_export.rs`; merge main into
`integration/3d` and repeat the engine checks before the cascade. `issue-1269` (#1443) and
#1273 merge cleanly with the new main. [The handover](handover-2026-12-31.md) has the state
of the other streams.

## The existing stack

The code written for the milestone sits in one chain of 27 branches, each based on the one
below it, from `issue-1269` (based on main) up to `issue-1318`. Twenty have pull requests
(#1443 to #1460, #1465 and #1486). Seven (`issue-1312` to `issue-1318`) have none yet. Only
#1443 is marked ready and labelled `approved`; the other nineteen are drafts. A separate pull
request, #1273, carries the plan documents. Three pieces of code sit outside the chain and are
described below: the Metal form of the refinement (`issue-1281-verify`), the repair commit
965f057aa on `integration/3d`, and the unbuilt render half of P09 (`issue-1319`).

Terms used below:

- **`integration/3d`** is a working branch, checked out in `.claude/worktrees/issue-1300-metal`
  on the development Mac. It was local only until 21:22 MST on 2026-12-31, when it was pushed
  to GitHub at 965f057aa. It merges main and the stack heads and is the only tree in which the
  stack has been built and tested as a whole. It is a tree to copy from, never history to
  merge (see step 8).
- **The refinement** is the adaptive preview refinement for #1281: commits c78e45967 and
  ac805a9db on `issue-1281`. Its form that works with the Metal renderer is on the side branch
  `issue-1281-verify` (082425d18, on GitHub, no pull request), which `integration/3d` merged
  in 673d9759e. No stack branch has that form.
- **The authoring gate** is the check added by #1343 (`scene_edit_blocker` in
  `engine/crates/carto-session/src/terrain_scene.rs`). Scene edits are allowed only in debug or
  test builds, or in builds compiled with `CARTO_SCENE_AUTHORING=1`, and only on a protected
  copy of the project. `CARTO_SCENE_READ_ONLY` withdraws authoring at run time.
- **Schema** is the project schema version written into a `.bcarto` file. Main is at 31.
- **Rows** are capability rows: entries in `schemas/capabilities.json`, the manifest of
  operations the CLI and the assistant can call. `make schemas` regenerates it from the Rust
  registry.
- **A train** is several pull requests tested together by `scripts/local-ci.sh`, which merges
  each head in turn and runs CI's steps once on the result.

| Issue | Code | Branch | Pull request | Base branch | Schema | Rows added | Note |
|---|---|---|---|---|---|---|---|
| #1223 | — | `issue-1223-3d-plan` | #1273 | `main` | — | 0 | Not part of the stack. Plan and design documents: 16 files, 9 of them under `design/`, which CI does not ignore, so it needs the full gate or a local CI run. The others are 6 under `docs/` and one changelog entry. Ready, reviewed and labelled `approved` since late on 2026-12-31; the owner's queue merges it once its hosted gate is green. |
| #1269 | S01 | `issue-1269` | #1443 | `main` | 32 | 3 (`terrain.scene.add`, `.list`, `.rename`) | Ready and labelled `approved`; behind main. Adds View → "3D Scenes" and the "New 3D Scene…" button with no authoring gate. No hosted Mac run on its current head (Linux guard only). |
| #1271 | S02 | `issue-1271` | #1444 | `issue-1269` | — | 1 (`terrain.scene.get_surface`) | Lags its base. |
| #1275 | S03 | `issue-1275` | #1445 | `issue-1271` | — | 1 (`terrain.scene.preview`) | Adds ADR 0017 (scene preview projection). |
| #1277 | S04 | `issue-1277` | #1446 | `issue-1275` | — | 0 | Lags its base. |
| #1278 | S05 | `issue-1278` | #1447 | `issue-1277` | 33 | 8 (`terrain.scene_view.*`) | |
| #1280 | S07 | `issue-1280` | #1448 | `issue-1278` | 34 | 2 (`terrain.scene.get_appearance`, `.set_appearance`) | Lags its base. Sits below #1279 although numbered higher. Conflicts with main in `projection.rs` (rule R1). |
| #1279 | S06 | `issue-1279` | #1449 | `issue-1280` | — | 5 (scene copies, references and removal) | Lags its base. |
| #1281 | S08 | `issue-1281` | #1450 | `issue-1279` | — | 0 | Titled "partial". Lags its base. Commit b52f14e98 carries a closing keyword for #1281, which must stay open. The two refinement commits are reverted here by the restack. |
| #1283 | S09 | `issue-1283` | #1451 | `issue-1281` | 35 | 2 (`terrain.scene.list_features`, `.set_feature`) | GitHub reports a conflict with its base. It becomes mergeable once the refinement is reverted on `issue-1281`. |
| #1286 | S10 | `issue-1286` | #1452 | `issue-1283` | — | 2 (`terrain.scene_feature.*`) | Lags its base. Its head e8f39ab7c was not in `integration/3d`. |
| #1297 | E01 | `issue-1297` | #1453 | `issue-1286` | 36 | 3 (`terrain.scene_profile.*`) | Lags its base. |
| #1298 | E02 | `issue-1298` | #1454 | `issue-1297` | — | 2 (`terrain.scene.check_build`, `.run_test_build`) | Conflicts with main in `acquisition.rs` (rule R1). |
| #1299 | E03 | `issue-1299` | #1455 | `issue-1298` | — | 2 (`terrain.scene_transfer.check`, `.list`) | Lags its base. |
| #1300 | A02 | `issue-1300` | #1456 | `issue-1299` | — | 1 (`terrain.scene.run_guide_probe`) | First of two pull requests for #1300; says "Refs #1300". Lags its base. Adds ADR 0018 (paired scene probes). |
| #1343 | Q01 | `issue-1343` | #1457 | `issue-1300` | — | 3 (`terrain.scene.check_compatibility`, `.export_handoff`, `.save_copy`) | The authoring gate. Its commits say "Refs #1343", so the issue stays open for its remainder (wave 6). Changes `.github/workflows/ci.yml`. |
| #1300 | A02 | `issue-1300-mac-validation` | #1458 | `issue-1343` | — | 0 | Mac validation and the Metal renderer. Commits c9b20311c and c51662e1f carry a closing keyword for #1300, a `needs-human` issue. By the owner's answer to decision 7 this merge closes it and it is not reopened; reopen it only if something closes it earlier. Three restack conflicts (rules R1 and R2). |
| #1301 | G01 | `issue-1301` | #1459 | `issue-1300-mac-validation` | — | 2 (`terrain.scene.check_glb`, `.export_glb`) | One restack conflict, in `scene_surface/build.rs` (rule R2). |
| #1302 | G02 | `issue-1302` | #1460 | `issue-1301` | — | 4 (material export) | The Blender export of the milestone. Its import check needs Blender installed. |
| #1303 | G03 | `issue-1303` | #1465 | `issue-1302` | — | 5 (artist kit) | |
| #1311 | P01 | `issue-1311` | #1486 | `issue-1303` | 37 | 3 (`art.terrain_frame.add`, `.get`, `.set`) | Adds Layout → "Insert Terrain Frame…". Touches `page_export.rs` and `carto-render/src/page/frame.rs`, which the Catalog train also changes. |
| #1312 | P02 | `issue-1312` | none yet | `issue-1311` | — | 1 (`art.terrain_frame.preview_cameras`) | Adds Layout → "Require Features…". |
| #1313 | P03 | `issue-1313` | none yet | `issue-1312` | — | 1 (`art.terrain_frame.check_routes`) | Adds Layout → "Review Routes…". The crop-clipping fix 66578946b from #1283 re-enters here. |
| #1314 | P04 | `issue-1314` | none yet | `issue-1313` | 38 | 2 (`art.terrain_frame.check_labels`, `.set_label`) | Adds Layout → "Label Review…". Both rows failed the conformance citation test. |
| #1315 | P05 | `issue-1315` | none yet | `issue-1314` | 39 | 1 (`art.terrain_frame.set_requirements`) | The last schema number the stack claims. Its row failed the citation test. Touches `page_export.rs` and `page_export/frame_raster.rs`. |
| #1316 | P06 | `issue-1316` | none yet | `issue-1315` | — | 1 (`page.terrain_proof.preview`) | Its row failed the citation test. Touches `page_export.rs`. |
| #1317 | P07 | `issue-1317` | none yet | `issue-1316` | — | 0 in the manifest | The Rust registry defines `page.terrain_proof.export_png`, but `schemas/capabilities.json` on this branch has no row for it. Commit 1856859c5 had no build evidence when the stack was reviewed. |
| #1318 | P08 | `issue-1318` | none yet | `issue-1317` | — | 0 | One commit, f23f8fca4, marked WIP, "Refs #1318", never compiled, not in `integration/3d`. It folds the PNG export into a shared export module. |

Unless a note says otherwise, a pull request in the table is a draft.

Across the stack:

- Schema versions 32 to 39 are claimed. The committed manifests gain 55 rows. Five menu items
  are added: View → "3D Scenes" and the four Layout items named in the table.
- Ten of the 26 links between stacked branches do not contain the tip of their base
  (`issue-1271`, `-1277`, `-1280`, `-1279`, `-1281`, `-1283`, `-1286`, `-1297`, `-1299` and
  `-1300`), and `issue-1269` is behind main. Fixes were pushed to lower branches and never
  merged upward. The stack therefore cannot merge in order as it stands.
- The issues link the plan at `docs/design/3d-scenes/`. Those documents exist only on the
  branch of #1273; main and `integration/3d` do not have them.
- No 3D pull request has passed the hosted Mac gate: at 21:35 MST the Engine and App jobs were
  skipped or absent on the current head of all 20. The 3D renderers have no golden images: the
  stack adds no file under `engine/crates/carto-render/tests/golden`.

Where these facts come from. The stack, the procedure and the briefs below come from a
read-only planning pass that ended at 20:35 MST on 2026-12-31. It measured main at 400cf1343
and `integration/3d` at 382204705. That pass changed nothing and built nothing; what it says
about builds and test results comes from a review of logs made earlier the same day. For this
document the following were read again from the branch heads at 21:06 MST, with read-only git
and gh commands: every branch, base and pull request in the table, the schema constants, the
rows and menu items each level adds, the closing keywords, the lagging links, and the dry run.
A second check between 21:23 and 21:45 MST compared every issue (number, title, state, labels
and *Depends on* line) and every pull request with GitHub, compared the branch heads, schema
constants, capability rows, menu items and named paths with the branches, and repeated the
dry run and the two earlier simulations. This document was corrected where it differed.
Nothing was built or tested.

`integration/3d` moved one commit past the planning pass's measurement at 20:34 MST, to
965f057aa. By its message, that commit gives five rows a conformance test that names them
(the four that failed the citation test and `page.terrain_proof.export_png`) and regenerates
the manifest, which gains that fifth row. Whether its tree builds and passes was not checked.
Two things changed after 21:06 MST: `integration/3d` was pushed to GitHub at 21:22 MST, and
the branch `issue-1319` (7a869f705) was created and pushed at 21:24 MST (see P09 in wave 1).
The state block above is the newer measurement and wins where the two differ.

## Landing the stack

Landing means making every branch contain the one below it and main, testing the result as
one train, and merging the pull requests bottom-up. The goal of the procedure is that the tree
the train tests is exactly the tree of `integration/3d`, which is the tree that was built and
tested. The procedure takes the final integration commit as its input, `I`. It was not ready
to run when it was planned, because `integration/3d` was neither final nor green. Run the
commands in `bash`: the loops rely on word splitting of `$CHAIN`, which zsh does not do.

The procedure assumes that the session running it may push to the stack branches and open,
label and merge pull requests. Confirm that against AGENTS.md and the handover before step 6.
Each pull request also needs its one correctness review before it is labelled `approved`; the
plan does not record which drafts have had one.

### Preconditions (stop if one fails)

1. **`I` is green.** From `engine/`: `cargo fmt --all --check`, `cargo clippy --workspace
   --all-targets -- -D warnings` and `cargo test --workspace`; then the app tests. Why: the
   cascade only rearranges history. It adds no verification of its own.
2. **`I` contains `origin/main` and every stack head.** Missing when planned, and still missing
   at 21:40 MST: `origin/issue-1286` (merges cleanly), `origin/issue-1281` (one conflict) and
   `origin/issue-1318` (merges cleanly as text; it has never been compiled). In the integration
   worktree:

   ```sh
   git merge --no-ff origin/issue-1286
   git merge --no-ff origin/issue-1281      # stops on StudioScenePreview.swift
   git checkout --ours -- app/Sources/Document/StudioScenePreview.swift
   git add -A && git commit --no-edit
   git merge --no-ff origin/issue-1318      # only once #1318 builds
   ```

   Why keep the integration side of `StudioScenePreview.swift`: the refinement is already in
   `I` in its Metal form, merged from `issue-1281-verify`; the pushed `issue-1281` holds the
   older form.
3. **Every repair committed on `I` also exists on the branch that owns the file.** Use
   `git cherry-pick -x <commit>` on a detached checkout of that branch, then a plain push. Why:
   step 8 copies the whole tree of `I` into the top commit, so a repair that exists only on `I`
   would surface in the refinement pull request under the wrong title. One such commit existed
   at 21:40 MST: 965f057aa (five files; its message refers to #1314 to #1317). A trial in a
   scratch object store applied it to `issue-1317` without a textual conflict. It was not
   compiled there. Two of its source files were last changed at lower levels
   (`scene_surface/scene_compare/preflight.rs` at `issue-1315`, `terrain_frame/tests.rs` at
   `issue-1316`), so placing it at `issue-1317` puts those two edits one or two levels above
   their owners.
4. **The dry run is clean** (see *The dry run* below).
5. **Nobody else pushes to a stack branch during the cascade.** Why: each level merges the
   commit that was just pushed for the level below. A concurrent push breaks the chain without
   an error.

### Cascade

6. **Merge upward, level by level, in one dedicated worktree on a detached HEAD, pushing by
   refspec.**

   ```sh
   # bash, from the main checkout; git reaches GitHub over HTTPS on this Mac
   export GIT_CONFIG_COUNT=2 GIT_CONFIG_KEY_0='url.https://github.com/.insteadOf' \
     GIT_CONFIG_VALUE_0='git@github.com:' GIT_CONFIG_KEY_1='credential.helper' \
     GIT_CONFIG_VALUE_1='!gh auth git-credential'
   git fetch origin
   # in a clone without the local branch, use origin/integration/3d
   I=$(git rev-parse integration/3d); M0=$(git rev-parse origin/main)
   OLDTOP=$(git rev-parse origin/issue-1318)
   git merge-base --is-ancestor $M0 $I || exit 1
   git worktree add --detach .claude/worktrees/restack-3d $M0 && cd .claude/worktrees/restack-3d
   CHAIN="issue-1269 issue-1271 issue-1275 issue-1277 issue-1278 issue-1280 issue-1279 \
     issue-1281 issue-1283 issue-1286 issue-1297 issue-1298 issue-1299 issue-1300 issue-1343 \
     issue-1300-mac-validation issue-1301 issue-1302 issue-1303 issue-1311 issue-1312 \
     issue-1313 issue-1314 issue-1315 issue-1316 issue-1317 issue-1318"
   prev=$M0; prevname=main
   level() {
     git checkout -q --detach origin/$1
     git merge-base --is-ancestor $prev HEAD ||
       git merge --no-ff -m "Merge $prevname into $1 for the 3D train" $prev
   }
   finish() {
     if [ $1 = issue-1281 ]; then
       git revert --no-commit ac805a9db c78e45967 &&
         git commit -m "Hold the adaptive refinement for the top of the 3D train" \
           -m "Refs #1281" || return 1
     fi
     git push origin HEAD:refs/heads/$1 && prev=$(git rev-parse HEAD) && prevname=$1
   }
   for b in $CHAIN; do level $b || break; finish $b || break; done
   ```

   Add the commit trailer that the running session's instructions require.

   Why plain merges, and never a rebase or a force-push: AGENTS.md forbids both for the repair
   of an approved pull request, #1443 is approved, and the permission classifier refuses
   force-pushes. A plain merge also keeps every pushed commit, so each pull request keeps its
   reviewed history and its diff against the branch below stays its own work. Why a detached
   HEAD and pushes by refspec: several stack branches are checked out in other worktrees, and
   this leaves those local branches and worktrees untouched.

   Why the two refinement commits are reverted on `issue-1281`: they were written against the
   CPU preview and collide with the Metal renderer, which enters at
   `issue-1300-mac-validation`. Left in place, a simulation that resolved nothing reported
   conflicts at 12 higher levels, 11 of them in
   `engine/crates/carto-session/src/scene_surface.rs`. Reverted here and restored once at the
   top (step 8), conflicts remain at 4 levels, all resolved by rule, and #1451 becomes
   mergeable.
7. **When the loop stops on a conflict at level `b`,** resolve it by the rules below, then
   `git add -A`, `git commit --no-edit`, run `finish $b`, and rerun the loop over the remaining
   levels.

   | Rule | Applies when | Resolution | Where, when planned |
   |---|---|---|---|
   | R1 | The level's copy of the file equals the old top's copy (`git rev-parse origin/$b:P` equals `git rev-parse $OLDTOP:P`), so no later level changes it | `git checkout $I -- P` | `engine/crates/carto-data/src/terrain/projection.rs` at `issue-1280` and again at `issue-1300-mac-validation` (main's #1353 against the stack's change). `engine/crates/carto-session/src/acquisition.rs` at `issue-1298` (stack commit bca99b28f against main's #1353, #1354, #1355 and #1359). |
   | R2 | The Metal renderer meets fixes from lower levels | At `issue-1300-mac-validation`: `git checkout 164e1d718 -- engine/crates/carto-render/src/scene_mesh.rs engine/crates/carto-session/src/scene_surface/preview.rs`. At `issue-1301`: `git checkout 164e1d718 -- engine/crates/carto-session/src/scene_surface/build.rs` | 164e1d718 is the integration checkpoint after #1301. It holds the Metal renderer with the crop clipping of #1283 and the water check of #1298. |
   | R3 | Anything else | A hand merge that keeps only this level's and lower levels' changes | None when planned. After the Catalog train merges, expect `engine/crates/carto-session/src/page_export.rs` at `issue-1311`, `issue-1315` or `issue-1316`. |

   Never use R1 for one of the 23 refinement files: the copy in `I` contains the refinement,
   which must not enter below the top. R3 keeps higher levels' work out of a lower pull request
   so that each diff still shows one issue.

### Top

8. **Restore the refinement in one commit and match the tested tree.**

   ```sh
   git checkout -q --detach origin/issue-1318    # or the highest level that I contains
   git read-tree --reset -u $I
   git commit -m "Restore adaptive preview refinement on the Metal renderer" -m "Refs #1281"
   test "$(git rev-parse HEAD^{tree})" = "$(git rev-parse $I^{tree})" || exit 1
   git diff --stat HEAD~1 HEAD                   # expect only the 23 refinement files
   git push origin HEAD:refs/heads/issue-1281-preview-refinement
   ```

   Any unused branch name works; `issue-1281-refine` and `issue-1281-verify` are taken. Why
   copy the tree of `I` and not merge it: the history of `integration/3d` carries checkpoint
   commits and 8e80a054b, whose message says "Closes #1300". Merging that history into a pull
   request branch would bring the keyword with it. The 23 files:

   ```text
   app/Sources/Document/StudioScenePreview.swift
   app/StudioSmokeTests/StudioSceneSmoke.swift
   app/Tests/StudioSceneTests.swift
   changelog.d/1281-preview-budget.md
   engine/crates/carto-cli/src/scene.rs
   engine/crates/carto-core/src/scene_mesh.rs
   engine/crates/carto-core/src/scene_mesh/light.rs
   engine/crates/carto-core/src/scene_mesh/refinement.rs
   engine/crates/carto-core/src/scene_mesh/refinement/tests.rs
   engine/crates/carto-ffi/src/scene_camera.rs
   engine/crates/carto-ffi/src/scene_preview.rs
   engine/crates/carto-ffi/src/scene_surface.rs
   engine/crates/carto-render/src/scene_mesh.rs
   engine/crates/carto-session/src/capabilities/adapters/terrain_scene.rs
   engine/crates/carto-session/src/capabilities/terrain_scene.rs
   engine/crates/carto-session/src/scene_surface.rs
   engine/crates/carto-session/src/scene_surface/preview.rs
   engine/crates/carto-session/src/scene_surface/refinement.rs
   engine/crates/carto-session/src/scene_surface/route/tests.rs
   engine/crates/carto-session/src/scene_surface/tests.rs
   engine/crates/carto-session/src/scene_surface/visibility/tests.rs
   schemas/capabilities.json
   scripts/studio-ui-smoke.sh
   ```

### Pull requests, test and merge

9. **Open eight pull requests,** each based on the branch below it: `issue-1312` on
   `issue-1311`, `issue-1313` on `issue-1312`, `issue-1314` on `issue-1313`, `issue-1315` on
   `issue-1314`, `issue-1316` on `issue-1315`, `issue-1317` on `issue-1316`, `issue-1318` on
   `issue-1317`, and `issue-1281-preview-refinement` on `issue-1318`. Retitle #1450 as part 1
   of #1281. Each body carries what AGENTS.md requires: what changed, the verification commands
   and results, the click path, and the concept board beside a screenshot.
10. **Verify the chain and the top tree.**

    ```sh
    prev=origin/main
    for b in $CHAIN issue-1281-preview-refinement; do
      git merge-base --is-ancestor $prev origin/$b || echo "BROKEN $b"; prev=origin/$b
    done
    git rev-parse "origin/issue-1281-preview-refinement^{tree}" "$I^{tree}"   # two equal hashes
    ```
11. **Test the whole stack as one train** when the local CI worktree is free:
    `scripts/local-ci.sh 1443 1444 1445 1446 1447 1448 1449 1450 1451 1452 1453 1454 1455 1456
    1457 1458 1459 1460 1465 1486`, followed by the seven new pull requests and the refinement
    pull request. It passes when it prints `LOCAL CI PASSED` and a `LOCAL CI tree` equal to
    `git rev-parse "$I^{tree}"`. Why the trees match: every head contains the heads below it
    and the bottom contains main, so merge k of the train has exactly the tree of head k. If
    `origin/main` is no longer `M0`, merge the new main into `I`, repair, and start again at
    step 1. The cascade is then one real merge at the bottom and 26 quick ones.
12. **Merge by hand in the receipt's order.** Per pull request: `gh pr ready <n>`, then
    `gh pr edit <n> --base main` (not for #1443; unnecessary where GitHub retargets after the
    parent's branch was deleted), then
    `gh pr merge <n> --merge --match-head-commit <head from the receipt>`. Squash merging cannot
    be used for a stacked train. Never merge a higher pull request before a lower one: each head
    contains every lower head, so merging #1486 first would land 20 levels in one merge commit
    and fire every closing keyword at once. Reopen #1281 right after #1450 merges (see
    *Hazards*). #1300 closes with #1458 and is not reopened (decision 7). After the last
    merge, check
    `git fetch origin && test "$(git rev-parse origin/main^{tree})" = "$(git rev-parse $I^{tree})"`.

If #1318 is not green when the rest of `I` is, cut the train at `issue-1317` and land #1318
afterwards as an ordinary pull request against main.

### Where the authoring gate sits

#1457 (`issue-1343`) is the 15th merge of the train, after #1456 and before #1458. #1443
alone adds the "3D Scenes" menu item and the "New 3D Scene…" button and sends edits through
`commit_scene_edit` with no gate. Between the merges of #1443 and #1457, a Release build cut
from main can therefore write schema 32 or later into a user's only copy of a project. After
#1457, a build without `CARTO_SCENE_AUTHORING=1` is read-only for scenes, so a tester build
that should allow authoring must set the variable on purpose. Which of two protections to use
is an owner decision (decision 6). #1443 keeps its `approved` label, and the merge queue
(`scripts/merge-queue.sh`, which AGENTS.md says runs on a timer) merges an approved pull
request once its gate passes, so #1443 can merge alone once its hosted gate is green. Where
the queue runs was not checked.

By the plan, several middle heads do not compile alone; no build checked this. After the
train, reverting a single 3D pull request on main is therefore not safe. The rollback is the
gate (a build without `CARTO_SCENE_AUTHORING`) or the revert of a range.

### What each pull request shows after the restack

- #1443 shows its own 41 files. Diffs against the base stay clean at every level because main
  enters at the bottom.
- #1444 to #1447, #1449, #1452, #1453, #1455, #1456, #1457, #1460, #1465, #1486 and the new
  ones for `issue-1312` to `issue-1317` show their own work plus a merge commit in the list.
- #1448 also shows the `projection.rs` resolution against main, and #1454 the `acquisition.rs`
  resolution.
- #1450 shows only the original bounded-preview work (b52f14e98). The two refinement commits
  and their revert appear in the commit list and cancel out.
- #1451 becomes mergeable. #1458 shows its own work with the crop clipping of #1283 merged
  into the Metal renderer in two files. #1459 keeps the water check in `build.rs`.
- The refinement pull request shows the 23 files, plus anything repaired only on `I`.

### The dry run

[`3d-status/restack-dryrun.sh`](3d-status/restack-dryrun.sh) replays steps 6 and 7 without
touching the repository. Every object goes to a scratch object store (`$RESTACK_SCRATCH`, by
default `${TMPDIR:-/tmp}/restack-dryrun`); no ref, index or worktree changes. Run it from any
checkout of this repository that has the refs:

```sh
bash docs/3d-status/restack-dryrun.sh integration/3d origin/main
```

In a clone without the local branch, pass `origin/integration/3d`. It checks that the
integration commit contains main and every head, merges main into `issue-1269` and each head
upward, reverts the refinement at `issue-1281`, resolves conflicts by rule, and lists every
file in which the top differs from the integration tree, with the stack level that owns it.
It is clean when it prints `precondition: ok` and `files needing a hand merge: 0` and the
differing files are the refinement set only. A run takes about a minute. The chain, the two refinement commits, the checkpoint, the top of the
chain (`origin/issue-1318`) and the base of its three-way helper (`origin/issue-1317`) are
written into the script; edit them when the stack changes. The script resolves the
`issue-1280` conflict with a three-way merge and reaches the same file as rule R1.

What it has shown:

| Run | Inputs | Result |
|---|---|---|
| Planning pass, 20:30 MST | `integration/3d` 382204705, main 400cf1343 | Precondition not met (three heads missing). Mechanics pass: 4 levels with conflicts, 6 conflicted files, all resolved by rule, 0 hand merges, all 27 simulated heads ancestors in order. 48 files differ at the top: 26 that the `issue-1318` commit changes and integration lacks (one of them, `StudioSceneSmoke.swift`, is also a refinement file) and the other 22 refinement files. The simulated `issue-1317` head differs from integration in exactly the 23 refinement files. |
| Planning pass, earlier commit | integration 0ca0b0910, main 3349795b8 (a sibling script, not copied here) | 2 levels with conflicts, 3 files, resolved from the checkpoint. The result merged with main has the same tree as integration. Repeated at 21:38 MST from the saved script with the same result. |
| Repeated for this document, 21:06 and 21:29 MST, with the copy in `docs/3d-status/` | `integration/3d` 965f057aa, main 400cf1343 | Precondition not met (the same three heads). The same 4 levels and 6 files, 0 hand merges, 27 heads in order. 49 files differ at the top. The simulated `issue-1317` head differs from integration in 27 files: the 23 refinement files and four more that only 965f057aa changes, which is precondition 3 at work. |

What it does not show: that any intermediate head compiles, that the final tree is green, or
that the procedure works against the final integration commit, which did not exist when it was
planned. Repeat it after every move of main. The Catalog train (25 approved Catalog v2 pull
requests under test in the single local CI worktree) will add 25 merges. A trial merge against
that train's tree predicted a third conflicted file, `page_export.rs`, which the stack changes
at three levels, so the next run may report hand merges.

## Remaining issues, by wave

File, module and capability names, row counts and file counts given for issues that have no
code yet are the planning pass's estimates, made from the issue pointers and the existing
layout. They were not checked against a build. Schema numbers follow merge order: main is at
31, the stack claims 32 to 39, and the next slice that persists a new record takes 40.

Kinds: **agent** can be implemented by an agent; **person** needs a person before it counts;
**blocked** waits on another issue. "Needs" lists come from the index #1229 and match each
issue's own *Depends on* line.

Rules for every wave. Slices inside a group stack on each other and land as a short train of
two to five pull requests. "In parallel" means the module directories differ and only the
shared registration files overlap (see *Hazards*). At most two 3D build worktrees at once and
one local CI run at a time: a build tree takes 10 GB or more, and the disk is shared with the
other streams. Free space was 73 GiB at 20:35 MST, 53 GiB at 21:06 MST and 37 GiB at 21:41
MST, while the Catalog train was running.

### Wave 0 — now, no builds

The owner starts the long-lead arrangements (see *What only a person can do*), and the plan
documents, already reviewed and labelled `approved`, merge. It sits first because none of it needs a build and the
arrangements gate the last wave.

- **#1223 — plan and design documents** (#1273). Existing. Reviewed and labelled `approved`
  late on 2026-12-31; it merges through the owner's queue once its hosted gate is green. No
  code, schema, rows or menu items. Until then it can still ride first in the 3D train or in
  any local CI batch. Every other milestone issue links the plan at commit 8f3384016;
  the head of #1273 has since moved to 2c8fda916.
- **A01 #1267 — select a bounded first release.** Person. Needs #1223. No code. Acceptance is
  a decision register from a five-day discovery with three independent users and two files.
  The owner's selection of 2026-12-31 is noted on the issue in a handover comment, not as the
  decision register (decision 5). Stays open.

### Wave 1 — land the existing slices

Delivers scenes and editing, publishing profiles and builds, the authoring gate, GLB export
and the artist kit, Terrain Frames and the PNG proof on main, then SVG and PDF export. It is
first because nothing from the milestone can merge before it and every later family needs
#1300 or #1299. Three pieces of work: repair `integration/3d` (one agent, serial), finish P08
in its own worktree stacked on `issue-1317`, then the restack and the train above. The print
tail (P09, P10) stacks on #1318 and can run beside wave 2, because it works in
`carto-render/src/pdf` and `page_export` and wave 2 works in the fabrication modules.

- **S01 to S10, E01 to E03, G01 to G03, P01 to P07** (#1269 to #1286, #1297 to #1299, #1301 to
  #1303, #1311 to #1317). Existing; see the table. Remaining: the repair, pull requests for
  `issue-1312` to `issue-1317`, one correctness review each, the train, and the check in the
  running app that AGENTS.md requires for app changes.
- **S08 #1281 — preview budget.** Existing, partial. #1450 is part 1. The refinement pull
  request at the top of the train completes it. Reopen the issue after #1450 merges. It closes
  when the refinement has merged and its click path has been checked in the running app.
- **A02 #1300 — feasibility probe.** Existing code (#1456, #1458); person for the decision.
  The owner's decision is written on the issue: go, on this Mac only (decision 7). It stays
  open until its code has landed, closes with the merge of #1458 and is not reopened.
  The issue also carries two earlier comments of 2026-12-31; decision 7 summarizes them.
- **Q01 #1343 — protected copy.** Existing in part (#1457, the gate). The issue stays open; its
  remainder is in wave 6.
- **P08 #1318 — self-contained SVG export.** Agent; existing WIP. Needs #1316. Remaining:
  build, tests, a row for SVG export with its `TABLE` entry and citation, `make schemas`, a
  pull request on `issue-1317`. Files: `carto-render/src/svg/plates*`,
  `carto-session/src/terrain_proof/{export,svg_export}*`, `carto-cli/src/page.rs`. No schema
  bump, no menu item. Shares only `context_page_tests.rs` and the schemas with the repair.
- **P09 #1319 — production PDF.** Agent. Needs #1316; stack it on #1318 (shared export
  module). The render half is on the branch `issue-1319` (7a869f705, on GitHub since 21:24
  MST, no pull request): one commit on top of `integration/3d` at 965f057aa, never compiled
  (see *Hazards*). Remaining: session export, `page_export/pdf.rs`, FFI `terrain_proof.rs`, CLI
  `page.rs`, the Studio export sheet, one `page` row with `TABLE` entry and citation. No schema
  bump. About 25 to 30 files. Evidence needs a second PDF reader besides Poppler, and Stop
  during encoding. By the plan and the note in that commit, geographic registration stays with
  #455 and this PDF path adds none. The acceptance text of #1319 still lists "plan-only
  georeferencing on a mixed page" among its checks; say in the pull request how that item was
  handled.
- **P10 #1320 — PDF/X-4 terrain page.** Agent. Needs #1319. Extends the ADR 0016 checks to
  terrain images, local effects and overlays: `carto-render/src/pdf/pdfx.rs`,
  `carto-session/src/print_delivery.rs` and `preflight/`,
  `app/Sources/Layout/PrintPreflightReview.swift`. One or two `page` rows; an ADR 0016
  amendment; no schema bump expected. About 20 to 30 files. The independent callas report
  needs a person; the acceptance text allows flagging it outstanding for P11.

### Wave 2 — physical relief

Delivers a sized fabrication profile, a watertight solid and a 3MF file that two slicers
read. The owner's order puts it straight after the existing slices; B01, B02 and B05 need only
#1300, #1299 and each other, so they can start when the train has landed. One lane, serial,
stacked, one train of three. The 3MF writer can be developed against the #1336 branch while
#1336 is in review. B03, B04 and B06 are not placed in the stated order; the recommendation is
a second lane beside wave 3 (decision 2).

- **B01 #1335 — size a relief, true and exaggerated heights.** Agent. Needs #1300, #1299. A
  fabrication profile record (one horizontal scale, orientation, process limits, base, rim,
  vertical factor) in `carto-core` with a command; derived millimetre sizes; session module,
  FFI, CLI, a Studio panel in the scene workspace. Schema: yes, 40 if first after the train.
  3 to 4 `terrain` rows. About 30 to 35 files. Acceptance is numeric (12 × 8 km at 1:50,000
  is 240 × 160 mm; 220 mm bed warning).
- **B02 #1336 — watertight solid.** Agent. Needs #1335. A new geometry module (`carto-terrain`
  or `carto-core` `scene_mesh`): sample the approved grid at physical tolerance, weld, add
  walls and a planar bottom, check orientation, volume, edge use and self-intersection; a
  defect overlay in the preview. Schema: none if the void policy lives in the B01 profile.
  1 to 2 rows. About 30 files. Acceptance compares against an independent mesh checker: name
  the tool in the pull request.
- **B05 #1339 — 3MF in two slicers.** Agent. Needs #1336. A 3MF package writer (millimetres,
  named objects, build items, transforms) with validation before commit, through the staged
  build of E02 and `carto-session/src/delivery.rs`; single body first. A zip dependency may be
  needed, and `Cargo.lock` is a hot file. No schema bump. 1 to 2 rows. About 25 files.
  Evidence needs two named slicers installed on the Mac, reading the file without auto-repair.
- **B03 #1337 — emboss a trail, cut a groove, tactile key.** Agent. Needs #1336, #1283.
  Project selected lines onto the solid, simplify in millimetres, raise or cut, add markers
  and an external key; recompute thickness and topology. General mesh booleans are the risk;
  embossing in the height grid before solidification avoids them where the geometry allows.
  Schema: yes (emboss settings per feature). 2 to 3 rows. About 35 files. Not beside D04.
- **B04 #1338 — split into numbered parts.** Agent. Needs #1337. Cut on a shared seam grid,
  closed mating walls, optional keyed connectors with calibrated clearance, ids and transforms
  per part. Schema: yes (numbering and placement are saved). 2 rows. About 30 files.
  Acceptance: the 240 mm example split for a 220 mm bed reassembles within 0.1 mm.
- **B06 #1340 — multipart STL kit compared with 3MF.** Agent. Needs #1338, #1339. One checked
  binary STL per part in millimetres, with unit note, transforms, a numbered assembly guide,
  feature key, clearances and checksums; the same split through 3MF; a staged folder write
  that keeps the previous complete kit. No schema bump. 1 to 2 rows. About 25 files. Evidence
  needs both formats in two slicers. Q04 depends on it.

### Wave 3 — survey

Imports existing survey products and inserts a reviewed site into regional terrain. It
follows relief in the owner's order. D01 goes first because every other D issue builds on its
records; then D02 and D03 in parallel (mesh reader and preview against geodesy and
statistics); then D04; then D05.

- **D01 #1306 — import orthomosaic, DSM and ground grid.** Agent. Needs #1286, #1300. A new
  `carto-core` record (`ReconstructionV1` and product records: role, CRS, vertical reference,
  date, hashes, coverage, licence) with commands; session import beside `asset_import.rs` and
  `terrain_source.rs`; `carto-data` raster readers. Schema: yes, the next free number. 4 to 5
  `terrain` rows, FFI, CLI, a Studio import sheet, possibly one menu item. About 40 files.
- **D02 #1307 — inspect an imported textured cliff (OBJ or GLB).** Agent. Needs #1306. A
  bounded OBJ and GLB reader (the stack has a GLB writer only), manifest-checked axes, scale,
  origin, CRS and winding, an isolated preview with overhangs. The preview of ADR 0017 is a
  height grid, so arbitrary triangles need a new render path in `carto-render/src/scene_mesh`
  and probably an ADR amendment. Schema: likely. 2 to 3 rows. About 35 to 40 files.
- **D03 #1308 — check registration against withheld survey points.** Agent. Needs #1306.
  Horizontal and vertical transforms, geoid resources, epoch and units in
  `carto-core/src/geo.rs` and `carto-data`; residual statistics kept apart from reprojection
  pixels. Schema: yes. 2 to 3 rows, FFI, CLI, a Studio review panel. About 30 files. PROJ is
  pinned at 9.8.1 (ADR 0009); geoid grids must be local files, with no download in this path.
- **D04 #1309 — insert a high-detail site into regional terrain.** Agent. Needs #1307, #1308,
  #1283. The largest survey slice: a composite surface with product priority, clip and mask,
  imagery blend, and feature binding to ground, surface or mesh. It works in
  `carto-render/src/terrain_scene.rs`, `feature_pick.rs`, `carto-session/src/scene_surface/`
  and `scene_feature`, the files of the refinement and the Metal path, so it starts only after
  the train has landed. Schema: yes. 2 to 3 rows. About 45 files. Not beside B03.
- **D05 #1310 — compare two flight dates, replace a site reversibly.** Agent. Needs #1309.
  Sibling solutions stay immutable; one command swaps references, and Undo and Redo keep label
  offsets, cameras and product ids. Files: `carto-session/src/revision.rs`, `changeset.rs`, a
  compare view in Studio. Schema: probably none. 2 rows. About 25 files.

### Wave 4 — photogrammetry

Inventories drone photographs and drives one user-installed local photogrammetry worker
through planning, alignment, dense products and recovery. It follows survey because D06 needs
#1310. D06 can be built while the owner qualifies the worker (D07). D08 to D11 are serial:
they share one adapter and the jobs and journal files. If D07 is undecided when D06 merges,
D08 can be built against a fake worker and kept as a draft; otherwise move on to wave 5.

- **D06 #1322 — inventory hundreds of photographs.** Agent. Needs #1310, #1300. Streamed
  hashing and oriented thumbnails with bounded concurrency; a private manifest; exclusion
  flags for blur, duplicates and missing metadata. A new inventory record in `carto-core` and
  a session module beside `asset_import.rs`. Image metadata parsing may need a new dependency
  (licence check; `Cargo.lock` is hot). Schema: yes. 3 to 4 rows. About 35 files. The 480-entry
  fixture is generated, not committed.
- **D07 #1323 — qualify one local photogrammetry worker.** Person. Needs #1322. Install one
  worker (the plan names NodeODM/ODM); document API, version, container setup, the
  redistribution and licence review (#403, open in M6), locality and retention; measure
  capacity on named hosts (500 images, 32 GB RAM plus swap guidance). Output: a reproducible
  setup, a sample request and a capability matrix, or a defer decision.
- **D08 #1324 — plan a private local reconstruction.** Agent; its real-worker acceptance waits
  on D07. Needs #1323, #1298. A versioned adapter to the approved worker on a loopback-only
  endpoint (no redirects, no fallback), probes, typed job states, private staging, a resource
  estimate and explicit transfer consent. Files: `carto-session/src/jobs.rs`, `offline.rs`, a
  new adapter module, `carto-data/src/http.rs`. Test that a non-loopback endpoint is refused.
  Schema: yes. 3 to 4 rows. About 35 files.
- **D09 #1325 — inspect alignment, correct control, retry.** Agent. Needs #1324, #1308. A
  structure-from-motion request with camera priors and masks; sparse poses, connected
  components, match counts and residuals from worker reports; control observations across
  photos; retry from the real restart boundary. Same adapter and jobs files as D08. Schema:
  yes. 3 rows. About 35 files.
- **D10 #1326 — build and inspect dense products.** Agent. Needs #1325, #1307. Recipes mapped
  to the worker's supported stereo and orthorectification settings; dependency tracking and
  product hashes; a bounded preview with holes and confidence; an optional point cloud. Files:
  `terrain_source.rs`, `carto-data`, the D08 adapter. Schema: likely. 3 rows. About 35 files.
- **D11 #1327 — stop, recover after restart, adopt products.** Agent. Needs #1326, #1310.
  Journal ids and private staging across launches (`job_journal.rs`, `job_cancel.rs`), job
  states, status polling after a disconnect, atomic promotion of selected products
  (`package_io`), cleanup per policy. Schema: probably none. 2 to 3 rows. About 35 files.
  Fault-injection tests: Stop at upload, solve and adoption; a crash during staging.

### Wave 5 — web

Delivers a static, self-hosted terrain tour and a mesh viewer. It was blocked at its first
issue: W01's first task reuses the static delivery of #89, which is open in the Post-1.0
milestone with no comments and starts with publisher discovery by a person. The owner
removed the block (decision 4): W01 implements the minimal static bundle contract itself,
#89 later adopts or extends it, and nothing waits on #89. W04
also needs D04. Order: W01, W02, W03, then W04 and W05 in parallel (the mesh viewer against
the static-site verifier).

- **W01 #1329 — author a portable terrain tour.** Agent; no longer blocked on #89 (decision
  4). Needs #1300 and #1299; the issue also lists #89, which the owner's answer replaces. The
  primitives exist in `carto-session` (`pmtiles.rs`, `vector_tiles.rs`, `publication.rs`,
  `delivery.rs`), but there is no MapLibre bundle contract, so W01 writes the minimal one
  first. Then: a tour record
  (start view, limits, stops, approved layers) with commands, a Studio tour editor, CLI.
  Schema: yes. 4 to 5 rows. About 40 files.
- **W02 #1330 — tiled DEM with continuous routes.** Agent. Needs #1329; technically
  independent of #89 but sequenced after W01. One documented MapLibre raster-DEM encoding,
  seam buffering, stable public ids, nodata, a rebuild of all levels from redacted inputs.
  Files: `carto-data/src/raster_pmtiles.rs`, `carto-session/src/pmtiles.rs` and
  `vector_tiles.rs`, `carto-terrain` sampling. No schema bump. 1 to 2 rows. About 25 files.
- **W03 #1331 — self-contained MapLibre viewer.** Agent. Needs #1330. Bundle a pinned local
  MapLibre GL JS and PMTiles reader, styles, fonts, sprites and credits; camera limits;
  picking synchronised with an accessible list; keyboard controls and text equivalents. It
  brings third-party JavaScript into the repository: decide where it lives, pin versions and
  add notices (#403). No schema bump. About 30 files plus assets. Evidence needs a real
  browser run with graphics disabled and an interrupted tile load.
- **W04 #1332 — interactive mesh tour with an overhang.** Agent. Needs #1331, #1309, #1302. A
  bounded GLB (from G02) with a pinned local Three.js viewer, a sanitised feature index, orbit
  constraints, authored cameras, depth-based picking and the shared accessible alternative.
  Schema: possibly (tour mode). 1 to 2 rows. About 30 files plus assets.
- **W05 #1333 — verify and update a versioned static site.** Agent. Needs #1331. Index, hashed
  local assets, manifest, checksums, notices and host instructions; a verifier for base paths,
  media types, CORS, byte ranges, cache policy and unexpected connections. Files:
  `carto-session/src/delivery.rs` and `publication.rs`. Files only, no upload; test with a
  loopback static server. No schema bump. 2 rows. About 25 files.

### Wave 6 — recovery

Shows that one scene rebuilds all four deliveries and that interrupted deliveries recover
without leaking restricted data. It sits late because Q04 is the join point of every family:
it needs #1303, #1320, #1327, #1332, #1333 and #1340 merged. The Q01 remainder and the
groundwork for the Q05 harness under `scripts/` can run in parallel before that.

- **Q01 #1343 — remainder.** Agent. Backup and recovery, interrupted upgrade, absent source,
  expired entitlement, a clean-machine round trip, and the same protection for each new
  product type (reconstruction, tour, fabrication).
- **Q04 #1346 — rebuild four deliveries after a reflight and a shoreline edit.** Agent;
  blocked until the six issues above are merged. A small deterministic cross-destination
  fixture (cliff, ground grid, shoreline, trail, two lookouts, closure) with expected
  dependency sets, tested through the session and CLI: `changeset.rs`, `export_presets.rs`, a
  fixture beside `testdata/tetons`. No schema bump, no rows. About 15 to 20 files.
- **Q05 #1347 — audit distributed bytes, recover interrupted deliveries.** Agent. Needs #1346.
  A repeatable harness under `scripts/` with seeded private content that decodes nested
  packages, textures, PDFs, tile archives, thumbnails and logs, checks requested URLs and
  exercises Stop at every writer stage; fault injection in `job_journal.rs` and `offline.rs`.
  Positive controls must catch contaminated samples. No schema bump. About 15 to 20 files.
  Uses #403.

### Wave 7 — qualification

Q02 and Q03 run in parallel (engine, agent and evals against app accessibility). Both need
only existing slices, so they could start after wave 1 if the owner allows it. Then come the
owner's spikes P11, D12, W06 and B07, then Q06, then the epic. They are last because each
needs a finished family and evidence that an agent cannot produce.

- **Q02 #1344 — the assistant compares views without moving pinned type.** Agent. Needs
  #1314, #1299. Inspect and action schemas for view comparison in
  `carto-session/src/capabilities` and `proposal`, agent tools in `app/Packages/CartoAgent`,
  conformance cases and eval tasks under `evals/`. No schema bump. 2 to 3 rows. About 30 files
  plus eval tasks. Acceptance needs the extended local suite (at least 100 tasks, 95 %
  supported correctness, #404) run with an installed local model, and network-denied evidence.
- **Q03 #1345 — scene edit and delivery with keyboard and VoiceOver.** Agent. Needs #1315,
  #1302. An accessibility audit and fixes across `app/Sources/Document/Studio*.swift` and
  `app/Sources/Layout/Terrain*.swift`: named controls with units, focus return, keyboard
  equivalents, announcements, reduced motion, layouts at 800 × 500 and 900/1,100 points. App
  only; no schema bump, no rows. About 25 files; the checklist grows with each destination.
  Acceptance needs a person running VoiceOver.
- **P11 #1321 — qualify real publication proofs.** Person. Needs #1317, #1318, #1320. No code.
  8 to 12 working authors, counterbalanced tool order, two independent blind reviewers, Tetons
  and a low-relief case, a physical press proof and an independent callas PDF/X-4 preflight.
  Target: at least 25 % lower median paired revision time with no lower quality grade.
- **D12 #1328 — qualify a real 480-photo flight.** Person. Needs #1327, #1302. No code. A
  licensed real flight (320 nadir, 160 oblique) with withheld survey checks, run on named
  machines, and a deliberately broken variant (disconnected groups, blur, datum error). A
  generated inventory cannot count.
- **W06 #1334 — qualify viewers on desktop and mobile browsers.** Person. Needs #1332, #1333.
  No code. Named Safari, Chromium, Firefox, iOS Safari and Android Chrome versions and
  devices; a separate static host; 5 s and 4 MB to first usable view on the named phone at
  10 Mbps and 100 ms RTT; keyboard, screen reader and reduced motion.
- **B07 #1341 — printed coupon.** Person. Needs #1340. No code. A named material, printer,
  orientation and process; tolerances frozen before printing; a coupon measured by hand;
  tactile route-finding with intended readers. Slicer-only evidence cannot pass.
- **Q06 #1348 — signed release review.** Person. Needs #1321, #1328, #1334, #1341, #1343,
  #1344, #1345, #1347. No code. A signed candidate on a clean Mac; hashes, OS, hardware,
  reader versions, measured limits, unsupported profiles, signatories and a launch or defer
  decision per destination; a rehearsal of disabling creation while repair and export keep
  working. Simulated or skipped evidence cannot pass. Points to #393, #396, #397, #398.
- **#1229 — epic.** Person. Owner acceptance after #1348. The index lists only #1223 as its
  dependency; in practice it closes last.
- **G04 #1304 — tabletop USDZ (optional).** Person first: the owner approves a recipient and
  names the tested OS and app. Needs #1303. Then agent work: a USDZ writer beside
  `carto-session/src/scene_glb`, one or two rows, CLI and a Studio export option; no schema
  bump expected; about 20 to 25 files. Acceptance needs a check on the target Apple device.
- **G05 #1305 — OBJ and MTL for a legacy recipient (optional).** Person first: a named
  recipient and importer. Needs #1302. Then agent work: an OBJ/MTL writer beside `scene_glb`,
  a staged folder write that preserves the previous complete folder, one or two rows, CLI and
  a Studio option; no schema bump expected; about 20 files. Evidence: the named importer opens
  the bundle offline from a directory with spaces.

## What only a person can do

Nine issues carry the `needs-human` label: #1229, #1267, #1300, #1321, #1323, #1328, #1334,
#1341 and #1348. G04 and G05 do not carry it but cannot start without a named recipient. The
arrangements marked long lead gate the last wave and take calendar time, so the plan
recommends starting them now.

| What | Issue | What the person supplies | What it gates |
|---|---|---|---|
| Selection record | #1267 A01 | A decision register on the issue (scene, GLB and print against the simplest aligned DEM kit; selected slice, exclusions, accountable owner, budget, schedule), or a statement there that the selection of 2026-12-31 replaces the discovery | Closing #1267. Every S, E, G and P issue formally descends from it. |
| Feasibility decision | #1300 A02 | A written go, revise or defer on the issue after reading ADR 0017, ADR 0018, #1456 and #1458, and whether one M4 Max host without the 16 GB runs is enough. Two comments of 2026-12-31 on the issue bear on both points (decision 7). | Closing #1300. The index treats A02 as the gate before the downstream destinations. |
| #89 decision | #89, for #1329 W01 | Whether W01 may implement the minimal static bundle contract itself, whether #89 is done first, or whether the web wave is deferred | W01 to W06, and through Q04 the recovery and qualification waves |
| Worker install (long lead) | #1323 D07 | One local photogrammetry worker chosen and installed; API, version, container setup and the redistribution and licence review (#403) documented; capacity measured on named hosts; the capability matrix or a defer decision published | Real-worker acceptance of D08 to D11, D12, and Q04 through #1327 |
| Licensed flight (long lead) | #1328 D12 | A licensed real flight of 320 nadir and 160 oblique photographs with withheld survey checks; it and a deliberately broken variant run on named machines; sensitive evidence kept private | #1348 |
| Authors and press proof (long lead) | #1321 P11 | 8 to 12 working authors recruited, two independent blind reviewers, a physical press proof, timed paired revisions on named machines | #1348 |
| Slicers and printer (long lead) | #1339 B05, #1340 B06, #1341 B07 | Two named slicers installed on the Mac (B05, B06). Material, printer, orientation and process chosen, tolerances frozen, a coupon printed and measured, tactile route-finding with intended readers (B07) | Acceptance of B05 and B06; #1348 through B07 |
| Browsers and host (long lead) | #1334 W06 | Named browser versions and devices, a separate static host, first usable view measured on the named phone, keyboard, screen reader and reduced motion checks | #1348 |
| Preflight (long lead) | #1320 P10, #1321 P11 | An independent callas PDF/X-4 preflight report | Evidence for P10 (or an explicit "outstanding" note) and P11. M5's #914 waits on the same tool. |
| Local model | #1344 Q02 | The local model installed (the 4B pair), so the 100-task suite can run | Acceptance of Q02 |
| VoiceOver pass | #1345 Q03 | A real VoiceOver pass | Acceptance of Q03 |
| Blender | #1302 G02 | Blender installed for the import check | Evidence for G02 |
| Second PDF reader | #1319 P09 | A second PDF reader besides Poppler | Evidence for P09 |
| Signed release review | #1348 Q06 | The signed candidate built and tested on a clean Mac; hashes, versions, limits and signatories collected; disabling creation rehearsed; launch or defer decided per destination | #1229 |
| Owner acceptance | #1229 | Acceptance of the epic after #1348 | Closing the milestone |
| Optional exports | #1304 G04, #1305 G05 | A named and approved recipient, with OS and app for G04 and the importer for G05. G04 also needs a check on the target Apple device. | Any work on G04 or G05 |

## Decisions waiting for the owner

Each is a question the planning pass could not put to the owner. None was answered when this
was written, except that #1300 carries two comments that bear on decision 7. #1267 has no
comment.

**The owner answered all but decision 5 in person late on 2026-12-31**, after the handover.
Each answer follows its question below and replaces the recommendation above it. Where any
other section of this document, *Hazards* included, says a decision is open or waits for the
owner, or gives an instruction an answer replaces, the answer here wins. Since this list was
written, #1267 has received a handover note and #1300 a third comment with the decision. He
also decided two things that are not in the list: milestone 21 is built now but
stays post-1.0 and gates no release, and the agent that takes over has the full loop
including merge in this milestone ([the handover](handover-2026-12-31.md) has the wording).

1. **Is physical relief the intended next step after the existing slices?** The owner's order
   was relayed to the planning pass as "Blender export (#1335, #1336, #1339)". Those numbers
   are B01, B02 and B05: relief sizing, the watertight solid and 3MF. Blender and GLB export
   are #1301 to #1303 (G01 to G03), which are already in the stack. The plan follows the issue
   numbers. AGENTS.md on this branch records the same three numbers as physical relief.
   *Recommended:* confirm fabrication. *Blocks:* the start of wave 2.
   **Owner's answer, late on 2026-12-31:** physical relief is next.
2. **Where do B03 #1337, B04 #1338 and B06 #1340 go?** They are not in the stated order, and
   Q04 #1346 needs #1340. *Recommended:* right after #1339, as a second lane beside the survey
   wave. *Alternative:* after web, just before recovery. *Blocks:* Q04, and B07 through #1340.
   **Owner's answer, late on 2026-12-31:** right after #1339, as a second lane beside the survey
   wave.
3. **Where do P09 #1319 and P10 #1320 go?** The order as relayed did not place them. AGENTS.md
   on this branch names PDF export with the existing slices. *Recommended:* the tail of wave
   1, in parallel with fabrication. *Blocks:* P11 and Q04, which need #1320.
   **Owner's answer, late on 2026-12-31:** the tail of wave 1, in parallel with fabrication.
4. **What happens with #89?** It blocks W01 #1329, with it the web wave, and through Q04 the
   recovery and qualification waves. *Recommended:* W01 implements the minimal static bundle
   contract itself. *Alternatives:* #89 is done first, or web is deferred and Q04 is narrowed.
   **Owner's answer, late on 2026-12-31:** W01 implements the minimal static bundle contract
   itself; #89 later adopts or extends it, and nothing waits on #89.
5. **How is the selection recorded on #1267?** The issue still says to pause implementation
   without an affirmative selection, and the index #1229 still asks for a positive selection
   under #420 and forbids automatic queue changes. Both texts predate the direction of
   2026-12-31. Either the decision register is written on #1267, or the owner states there
   that the selection of the full milestone replaces the discovery. The plan recommends
   neither over the other. *Blocks:* closing #1267; the issue stays the owner's either way.
   **Not put to the owner.** What he said earlier still holds: #1267 stays open and is not
   marked satisfied, and implementation proceeds while it is open. How the selection is
   recorded there is still his to write.
6. **Which protection covers the time between #1443 and #1457?** *Option A* (no code): merge
   #1443 to #1457 back to back and cut no build or tag from main in between. It does not cover
   the owner's own merge queue merging #1443 alone. *Option B:* one small commit on
   `issue-1269` that refuses scene edits in `commit_scene_edit` unless the build is debug, test
   or has `CARTO_SCENE_AUTHORING=1`, with the App job variable in `ci.yml` and the matching
   test in `scripts/tests/test_local_ci_plan.py`: about 20 lines and one review. It adds one
   mechanical conflict at `issue-1343` (`terrain_scene.rs`, `ci.yml`,
   `test_local_ci_plan.py`); keep the `issue-1343` side. The plan names no preference; only B
   covers the queue. *Blocks:* merging #1443 safely.
   **Owner's answer, late on 2026-12-31:** option B, on #1443, and the incoming agent writes
   it. #1443 keeps its `approved` label and was open and unmerged when this was written. If
   the owner's queue merges it before the check is on `issue-1269`, make the check the next
   pull request on main (a fallback of this document, not part of his answer).
7. **Is #1300 a go, a revise or a defer, and is one M4 Max enough?** The validation ran on one
   M4 Max host and the 16 GB runs were omitted. The issue carries two comments of 2026-12-31,
   both posted from the owner's account. The first (09:56 MST) is headed "Decision" and reads
   "revise the Studio preview with Metal compute and retain the CPU reference". It says "Keep
   #1300 open" and asks for the release matrix to be repeated on an M2 Air with 16 GB and a
   named 24 GB Mac. The second (11:20 MST) is headed "Recommendation after revision" and reads
   "proceed with bounded GLB geometry and linked Terrain Frames on this Mac". It says the
   owner chose a single validation host and that the other two Macs were excluded by owner
   direction, refers to the owner in the third person, and ends "No release claim". The issue
   is still open and labelled `needs-human`. Whether these comments are the owner's final
   decision, and which statement about the other two Macs stands, is the owner's to say. The
   issue will be reopened after #1458 merges because two commits carry a closing keyword.
   *Blocks:* closing #1300.
   **Owner's answer, late on 2026-12-31:** go, on this Mac only. Proceed with bounded GLB
   geometry and linked Terrain Frames on the M4 Max result; the 16 GB and 24 GB Macs are
   excluded; no release claim is made. The decision is recorded on #1300, which stays open
   and `needs-human` until its code has landed. That is when #1458 merges: its closing
   keywords then close the issue, and it is not reopened. This replaces the sentence above
   about reopening #1300 after #1458; step 12 of *Landing the stack*, wave 1 and *Hazards*
   say the same as this answer. Reopen it only if something closes it earlier.
8. **When do the long-lead arrangements start?** The worker (D07), the licensed flight (D12),
   the authors and press proof (P11), two slicers, a printer and a material (B05, B06, B07),
   browsers, phones and a static host (W06), the local model (Q02) and a callas preflight (P10,
   P11). *Recommended:* now. *Blocks:* the last wave.
   **Owner's answer, late on 2026-12-31:** he starts arranging four groups now: photogrammetry
   (the worker and the licensed flight), print proofing (the authors, the press proof and the
   callas preflight), fabrication (two slicers, a printer and a material) and web review
   (browsers, phones and a static host). None of these was in place at the pause, so each
   final issue stays blocked until its arrangement exists. The local model (Q02) was not part
   of the question; a profile is installed (AGENTS.md, *Known constraints*).
9. **Is G04 #1304 or G05 #1305 wanted?** Each is optional and needs a named, approved
   recipient before any work starts. *Blocks:* only those two issues.
   **Owner's answer, late on 2026-12-31:** neither for now. Both stay open and unscheduled, and
   no agent starts them.

## Hazards

### Rules that apply to every slice

- **Shared registration files.** No two slices are fully disjoint. Every slice adds lines to
  `schemas/capabilities.json`, `schemas/project.schema.json`,
  `engine/crates/carto-session/src/lib.rs`, `capabilities/mod.rs`,
  `capabilities/adapters/mod.rs`, `engine/crates/carto-ffi/src/lib.rs` and
  `engine/crates/carto-cli/src/main.rs`; to `engine/crates/carto-core/src/project.rs` when it
  raises the schema; to `app/Sources/App/MainMenu.swift` when it adds a menu item; and most add
  to `app/StudioSmokeTests/StudioSceneSmoke.swift` and `scripts/studio-ui-smoke.sh`. The slice
  that merges second merges main, runs `make schemas` again and takes the next schema number.
  Never merge the JSON by hand: it is generated, and `committed_capabilities_json_is_up_to_date`
  fails when the committed file differs from the registry.
- **Schema numbers.** A slice takes a number only when it persists a new record, in merge
  order. The stack claims 32 to 39 on top of main's 31. None of the 43 other open pull requests
  raised the schema when planned, none of the 44 open at 21:35 MST does, and the Catalog train
  does not. If another stream lands 32 first, eight migrations across eight levels must be
  renumbered.
- **The conformance table.** Every `page.*` and `art.*` row needs an entry in `TABLE` in
  `engine/crates/carto-session/src/capabilities/adapters/context_page_tests.rs` (#911), and an
  implemented row must cite a test that names it
  (`m5_capability_rows_cite_conformance_tests` in `engine/crates/carto-testkit/src/m5.rs`). Two
  slices that each add rows can pass side by side and fail together on main. Check both after
  merging main.
- **Closing keywords on issues that must stay open.** b52f14e98 says "Closes #1281" and first
  reaches main with #1450. c9b20311c and c51662e1f say "Closes #1300" and first reach main
  with #1458. With plain merges the messages cannot be removed, and every branch above
  contains them. The pull request bodies are clean (#1450 and #1458 have no keyword, #1456
  says "Refs #1300"). Reopen #1281 right after #1450 merges; later merges do not close it
  again, because the commit is then on main. #1300 is different since the owner's answer to
  decision 7: it closes with #1458 and is not reopened. Drafted comment:

  > #1281: Reopening. Commit b52f14e98 in pull request #1450 carries a closing keyword, but
  > that pull request is the first part of this issue (the bounded preview budget). The
  > adaptive refinement lands separately in the last pull request of the 3D train, on top of
  > the Metal renderer. This issue stays open until that pull request is merged and the click
  > path has been checked in the running app.

  No comment is drafted for #1300. The owner's decision (go, on this Mac only) is on the
  issue, and a comment is needed only if something closes it before #1458 is on main: then
  reopen it and say which merge closed it.

- **The Studio route inventory.** The Studio closeout #1440 (`issue-1295`, milestone 20) adds
  `StudioRouteTests`, which requires every menu item to have a row in
  `docs/design/studio-routes.md`. The 3D stack adds five menu items and no rows, on any branch
  or on `integration/3d`. Each side passes alone; together the app tests fail. Whichever lands
  second adds the rows, in the same pull request as the menu item: the file is under `docs/`,
  which CI ignores, so a docs-only edit runs no app test. The test was read, not run.
- **The Studio smoke script.** A trial merge of `integration/3d` (965f057aa) with `issue-1295`
  (789ad9445), made for this document in a scratch object store, conflicts in one file,
  `scripts/studio-ui-smoke.sh`.
- **Hot files shared with the other streams.** Q02 shares the `CartoAgent` tool files with
  M5.2. Q03 and every Studio panel share `MapWindowController.swift`, `StudioWindow.swift` and
  `MainMenu.swift` with milestone 20. `Cargo.lock` and the schema JSON are shared with
  everyone.
- **The gate itself changes.** #1457 adds `CARTO_SCENE_AUTHORING: '1'` to the App job in
  `.github/workflows/ci.yml` and updates `scripts/tests/test_local_ci_plan.py`. That changes
  what the hosted gate and `scripts/local-ci.sh` run. Review it before relying on either.
- **D04 and B03 never at the same time.** Both work in `scene_surface`, `scene_feature` and
  the mesh preview.

### Open problems that are not owner decisions

- **The integration tree was not final or green when planned.** The last full engine run
  recorded by the review had 4,365 passed and 1 failed: the conformance citation test, for
  `art.terrain_frame.check_labels`, `.set_label`, `.set_requirements` and
  `page.terrain_proof.preview`. Commit 965f057aa addresses those rows and the missing manifest
  row; its result was not checked here. Every later wave builds on this tree.
- **`integration/3d` was only in the local clone until 21:22 MST.** It was then pushed to
  GitHub at 965f057aa. A later local commit is not on GitHub until it is pushed again, so
  compare `integration/3d` with `origin/integration/3d` before copying the tree. The
  checkpoint 164e1d718 is also reachable from `origin/issue-1300-metal`.
- **Eight pull requests do not exist yet:** seven for `issue-1312` to `issue-1318` and the
  refinement pull request.
- **Main moves.** The Catalog train adds 25 merges. Predicted conflicts with the stack:
  `projection.rs`, `acquisition.rs` and `carto-session/src/page_export.rs`; 21 paths overlap in
  total. The owner's merge queue can also merge any approved pull request at any time. Each
  move after the 3D train's CI run forces a new integration merge and a new run.
- **One local CI worktree, and a long train.** The 3D train cannot run while the Catalog train
  uses that worktree. A 28-pull-request train is a long run, and one late failure costs a full
  rerun. In its first run the Catalog train failed one `carto-data` test
  (`measurement::tests::us_survey_feet_multipart_holes_and_zm_have_independent_units`); a
  second run was in progress at 20:33 MST and had not finished at 21:42 MST.
- **The P09 render half was never built, and its branch sits on the integration history.**
  Until 21:24 MST it was only a patch file outside version control
  (`.claude/cache/handoff-2026-12-31/tmp/bc1319-pdf/terrain-pdf.patch` in the main checkout on
  the development Mac, 1,177 lines). It is now commit 7a869f705 on `issue-1319`, on GitHub: 8
  files under `engine/crates/carto-render/src/pdf`. The commit's tree equals the patch applied
  to 965f057aa (checked in a scratch index). Its parent is 965f057aa, so the branch contains
  the `integration/3d` history that step 8 says never to merge, and it does not contain
  `issue-1318`. For a pull request the commit has to be moved onto the restacked `issue-1318`;
  a trial merge of the two in a scratch object store has no textual conflict.
- **#1318 rewrites the PNG export into a shared module.** A PNG fix made on the integration
  branch after that point conflicts with it. 965f057aa adds a test in
  `terrain_proof/png_export/tests.rs`, which #1318 also changes; the two merge cleanly as text
  and were not compiled together.
- **New ground that may need ADRs and could stretch a wave:** arbitrary-mesh rendering (D02,
  D04) beyond the height grid of ADR 0017, mesh booleans (B03), vendored JavaScript viewers
  (W03, W04) and offline geoid grids (D03).
- **Hardware and tools only the owner has:** a 16 GB Mac (ADR 0018 used one M4 Max; #509 and
  #511 are unmet), callas pdfToolbox, slicers, a printer, phones and a local model.
- **Issue text lags the direction.** #1229 and #1267 still carry the wording quoted in
  decision 5. AGENTS.md on this branch records the owner's direction; the issue text is the
  owner's to change.

### Not verified

- That any intermediate stack head compiles after the cascade. Only the final tree is meant
  to be tested.
- Whether the repository setting "Auto-close issues with merged linked pull requests" also
  stops closing by commit keyword.
- That `scripts/local-ci.sh` completes a 28-pull-request train of stacked drafts. The script
  was read (called with pull request numbers it merges each head in turn and does not check
  draft state or base); it was not run.
- The figures taken from the review of 2026-12-31: test counts, hosted CI results on earlier
  heads, and that 1856859c5 and f23f8fca4 were never built (the message of f23f8fca4 says so
  of itself).
- Whether any of 965f057aa, 7a869f705 or f23f8fca4 compiles.
- Where the merge queue runs, and whether it is running.
- Anything about the state after 21:45 MST. The state block at the top is the later
  measurement.
