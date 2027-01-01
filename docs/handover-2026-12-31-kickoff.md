# Kickoff prompts for the handover of 2026-12-31

One prompt per stream, to paste into a new coding-agent session started in this repository.
Each prompt only points at the records; [the handover](handover-2026-12-31.md) and the status
documents hold the facts, and GitHub is the source of truth where they differ.

Start one stream, or all three in separate sessions. They are not isolated from one another:

- They share the development Mac's disk (41 GiB free at the handover, enough for one more
  build at a time) and the one local CI worktree.
- A label or a merge in one stream moves main under another stream's local CI train.
- The Studio route inventory binds the 3D slices: #1440 and every 3D slice that adds a menu
  item edit the same inventory and smoke counts.

The handover's sections *Studio UI (milestone 20)* and *Hazards learned on 2026-12-31* have
the detail.

Two things apply to all three. The owner gave the agent that takes over the full loop in
milestones 19, 20 and 21: branch, commit, push, open pull requests, one correctness review,
add `approved`, and merge by hand once the hosted gate or a local CI train passes. That does
not extend to other milestones or to releases. And on the owner's development Mac, git goes
over HTTPS and local tests need the audited PROJ 9.8.1; the handover's section *Working on
the owner's development Mac* has both.

## Studio UI (milestone 20)

```text
You are taking over the Studio UI work (milestone 20) in this repository.

Read, in this order: AGENTS.md; docs/handover-2026-12-31.md (sections "Studio UI (milestone
20)", "Decided by the owner after the pause", "Working on the owner's development Mac" and
"Hazards learned on 2026-12-31"); docs/design/studio-roadmap.md; issue #1218.

Do these in order:
1. Pull request #1440 (issue #1295). Confirm its head is still 789ad9445 and that it still
   merges cleanly with main. Give it one correctness review of the diff; only must-fix
   findings block. Then add the approved label and take it through the full gate (it changes
   app/ and scripts/). When it is on main, list the two acceptance boxes of #1295 that need
   a person on #1218.
2. A small tooling pull request that makes docs/design/studio-routes.md a CI input: both
   workflows' path filters, the exceptions beside CI_IGNORED in scripts/local_ci_plan.py with
   its script test, and the list of docs/ test inputs in AGENTS.md.
3. Issue #1296 (Q06), from main after #1440 has merged: remove the obsolete shell routing.

Done when #1440, the tooling pull request and #1296 are on main and the route, command and
Studio smoke checks pass. Leave #1218 open: it is the owner's acceptance.
Run smoke journeys only in an idle graphical session; do not drive the app's interface while
the owner is using the Mac.
```

## 3D scenes and publishing (milestone 21)

```text
You are taking over the 3D scenes and publishing work (milestone 21) in this repository.

Read, in this order: AGENTS.md; docs/handover-2026-12-31.md (sections "3D scenes and
publishing (milestone 21)", "Catalog v2 drain (milestone 16)", "Studio UI (milestone 20)",
"Decided by the owner after the pause", "Issues that must stay open after their pull
requests merge", "Working on the owner's development Mac" and "Hazards learned on
2026-12-31"); docs/3d-status.md in full; issue #1229.

Do these in order:
1. The scene authoring check the owner decided on (decision 6 in docs/3d-status.md): scene
   edits are refused unless the build is debug, test or sets CARTO_SCENE_AUTHORING=1. About
   20 lines. Put it on branch issue-1269 if pull request #1443 has not merged; otherwise make
   it the next pull request on main. Give it one correctness review before you push it:
   #1443 is labelled approved, so a push restarts its gate and the owner's queue merges it
   once the gate is green.
2. Merge main and the new head of issue-1269 into integration/3d (expect conflicts in
   acquisition.rs and page_export.rs under engine/crates/carto-session/src/). Rerun the engine checks there, then run the app
   half that has never been run on that tree: bindings, app build, hostless tests with the
   release engine, then the Studio and Mac smoke journeys.
3. Restack and land the existing slices as docs/3d-status.md describes under "Landing the
   stack": run the dry-run script first, open the missing pull requests, add the Studio
   route inventory row in every slice that adds a menu item, and merge in order as local CI
   trains, checking main's tree against each receipt.
4. Then finish the print exports P08 #1318, P09 #1319 and P10 #1320 (branches issue-1318 and
   issue-1319 exist and have never been compiled; #1320 is not started) in parallel with
   physical relief (#1335, #1336, #1339), and continue in the wave order of
   docs/3d-status.md.

Done for a first session when integration/3d passes the engine and app checks on current
main and the first train has merged with main's tree equal to its receipt.
Never merge integration/3d itself into a pull request branch. Do not close or mark satisfied
#1267 or any other issue labelled needs-human; reopen #1281 if a merge closes it. #1300 is
decided (go, on this Mac only): it stays open until its code has landed, the merge of #1458
then closes it, and you reopen it only if something closes it earlier. Do not start the
optional G04 #1304 or G05 #1305.
Run smoke journeys only in an idle graphical session; do not drive the app's interface while
the owner is using the Mac.
```

## M5.2 spatial workflow skills (milestone 19)

```text
You are taking over the M5.2 spatial workflow skills work (milestone 19) in this repository.

Read, in this order: AGENTS.md; docs/handover-2026-12-31.md (sections "M5.2 spatial
workflow skills (milestone 19)", "Catalog v2 drain (milestone 16)", "Decided by the owner
after the pause", "Working on the owner's development Mac" and "Hazards learned on
2026-12-31"); docs/m5.2-status.md in full; issue #1091.

Do these in order:
1. Finish the repair of the skill chain (pull requests #1487 to #1498). Put the two smoke
   harness edits that exist only on branch m52-stack-repair-wip onto the branches that own
   them. Merge each branch into the next from issue-1462 upward and check that the top's
   tree equals m52-stack-repair-wip. Then merge main into issue-1462 and each branch into
   the next again. Rerun python3 scripts/skill_catalog.py after every merge. Then run the
   app unit tests with the release engine and the full Mac smoke suite at the top of the
   chain.
2. One correctness review for each pull request in the chain. Commit 8130115b4 on
   issue-1463 changes behaviour (a comparison now goes through the approval card) and has
   had no review; give it particular care. Land the chain in order. A pull request whose
   only open acceptance line needs a person merges with Refs and leaves its issue open.
3. The journeys (#1214, #1216, #1217): merge main in, run each once with the installed
   local model profile qwen3-4b-pair, review, and land them; their issues stay open for the
   human evidence. Commit 1a1a84593 in #1214 says "Closes #1135": reopen #1135 after that
   merge.
4. The twelve unstarted skills (#1474 to #1485) as a new chain on top, built to the owner's
   answers in docs/m5.2-status.md under "Decisions waiting for the owner".

Done for a first session when the skill chain is linear again, its native checks pass and
its pull requests are reviewed and ready to land.
Never merge m52-stack-repair-wip. Do not fetch models; use the one installed through the
app's Models window.
Run smoke journeys only in an idle graphical session; do not drive the app's interface while
the owner is using the Mac.
```
