# Beta 0.5 — controlled tester build

> **Superseded as a build, 2027-01-02.** The signed tester build this document planned was not
> published under this number. The first signed release will be
> [0.6.0-beta.1](releases/0.6.0-beta.1.md); [releasing.md](releasing.md) says how it is made.
> Milestone 15 still groups tester feedback.
>
> **Amended 2026-10-16 (owner):** Beta 0.5 is a **feedback milestone**, not an execution gate.
> It groups tester feedback and the release epic #733; it does not block M3.1 or any later
> milestone. Findings arrive on #731; the owner moves fix-now items into the active milestone
> and leaves the rest here as the record. The process rules below are now the standing rules
> for every milestone; [AGENTS.md](../AGENTS.md#process-rules-standing-since-2026-10-16) is
> canonical. Rule 1's pick order is replaced: pick from the earliest open milestone in
> **M3.1 → M4 → M5 → M5.1 → M3.5 → M5.5 → M6 → M7** (M5.1 Studio production added
> 2026-10-25), with #318 moved into M4. The rest of this document is the original
> definition, kept as history.

Owner decision, 2026-10-15. Target: **2026-10-29**.
GitHub: [milestone Beta 0.5](https://github.com/johnymontana/better-cartography/milestone/15),
acceptance epic #733, triage issue #731, merge queue #732.

## Why

Seven days in, the repository has 145 merged pull requests, 287k lines of Rust and Swift and
about 2,650 tests. Implementation throughput is not the constraint. The backlog is: 469 issues
filed against 225 closed; 51 open in M3.1 with 408 unticked tasks, 28 of them filed by reviewers
or by source audits of earlier pull requests. Each merged feature has spawned two to four new
gate issues, so the milestone cannot converge. The plan's M6 beta also needs 50 external
testers, 14 days of observation, ten real customers in M5 and a 16 GB Mac the owner does not
have. It is unreachable in two weeks by construction.

Beta 0.5 is the controlled beta artifact that M6 #78 expressly permits. It puts a signed,
installable build in the hands of a small group of invited testers, collects real-workflow
feedback and stops the M3.1 backlog from gating every release. It does not replace M6's broad
beta, the 1.0 gates or any retained qualification. Those stay where they are, unchanged.

## What a tester can do

The tester journey. Every step must work in the shipped build for someone other than the author.

1. **Install.** Download the DMG and open it on an Apple silicon Mac running macOS 27. The app
   is Developer ID signed and notarized; no Gatekeeper override (#73).
2. **First run.** A Welcome window offers a bundled sample project; opening it shows a styled
   map with labels and terrain (#76).
3. **Import.** Add a GeoJSON or another GDAL vector file, choose a projection, see it on the
   canvas.
4. **Style.** Edit rules and constant or SQL properties in the inspector.
5. **Labels.** Automatic placement; move or hide one label; the edit survives Save.
6. **Terrain v1.** Import a DEM; relief, contours and derived vectors as M2 accepted them.
7. **Export.** PNG, TIFF and SVG of the current map.
8. **Agent.** Open Chat with the on-device model. Ask for a style, label, view, terrain
   inspection or export. The agent reaches every v1 operation that has a controlled dispatch
   path (#691) and says plainly when one is unavailable. Undo/Redo, Stop, Save, close and
   reopen behave.
9. **Files.** Save, close, reopen; copy the package in Finder and open both (#537). No data
   loss and no Save hang (#293).

## In scope

| Issue | Slice for Beta 0.5 |
|---|---|
| #691 | Switch production Chat from the preview scope to `.full` for implemented v1 operations behind a host setting; verify journey step 8 in the built app. Nothing else from its dependency list. |
| #682 | Bound discovery calls on unavailable requests; compound requests complete each supported part or say which did not; the finish summary names what changed. Measured real-model trials stay post-beta. |
| #73 | Developer ID signing, hardened runtime, notarization, DMG. The owner supplies the Apple Developer credentials. |
| #76 | Welcome window, bundled sample project, first export. Model download stays optional. |
| #293 | Save hang: reproduce or rule out. A save blocker cannot ship to testers. |
| #537 | A Finder-copied package gets its own identity on open. |
| #732 | Unattended merging of approved pull requests whose hosted CI passed. |
| #733 | Definition, tester list, screenshots, owner acceptance. |
| #731 | The one place findings go. |

A defect found while dogfooding that blocks a journey step is fixed in Beta 0.5 without a new
issue when it is small; otherwise the owner files one from the triage issue.

In-flight pull requests #722, #723, #724, #725 and #729 are reviewed and merged if green,
whatever milestone their issue is in. No new M3.1 work starts after them.

## Out of scope

Explicitly not Beta 0.5, not blocking it, and not waived for later milestones:

- M3.1 qualification and gates: 16 GB hardware #509, three-run corpus #511, the ≥100-task
  corpus #48, integrity suites #510, skills and visual human review #46 and #47, App Intents #49.
- M3.1 agent features: proposals and variants #501, #330 and #508; command bar #507;
  model-domain rows #559; cross-process CLI cancel #683; SQL Stop off the mutex #728; terrain
  job audit #720 and #721; bounded delivery #730; native host adapters #629; lineage #610;
  constraints #554 and #602; conversation and privacy #540; policy hygiene #555.
- M3.1 test and documentation follow-ups: #522, #552, #566, #577, #582, #590, #608 and the
  remaining chores.
- M3.5 Terrain v2, M4 providers and catalog, M5 layout and type, M5.5 workflows.
- M6 machinery: Sparkle #398, entitlements and trial #395, crash diagnostics #74, release
  automation #397, the 50-tester programme #77, accessibility qualification #402.

## Acceptance

- [ ] A notarized DMG installs on a clean Mac with no Gatekeeper override.
- [ ] Someone other than the author completes the tester journey on the bundled sample and on
      the Tetons sample; screenshots are attached to #733.
- [ ] Chat reaches every implemented v1 operation with a controlled dispatch path; unavailable
      operations are reported as unavailable, never faked.
- [ ] No known reproducible data loss, save blocker or wrong required export. Known limitations
      are listed in the release notes.
- [ ] Five to ten invited testers have the build; their feedback lands in GitHub through the
      triage issue.

Acceptance is the owner's. Hardware or human qualification that cannot be done is recorded as
not done. It does not block the build.

## Process rules (standing since 2026-10-16; canonical in AGENTS.md)

Originally these overrode AGENTS.md while the beta was open; AGENTS.md now carries them for every milestone.

1. **Pick order** *(replaced 2026-10-16)*. Pick from the earliest open milestone in
   M3.1 → M4 → M5 → M5.1 → M3.5 → M5.5 → M6 → M7. Beta 0.5 groups feedback and is not picked from
   unless the owner moves an issue into the active milestone. `needs-human` marks an owner
   step inside an issue, not an exclusion.
2. **No new issues from the loop.** Implementers and reviewers do not file issues. A finding
   outside the pull request is fixed in it when that takes under half an hour; otherwise it is
   one comment on #731: area, one sentence, pull request number, file and line. The
   owner triages weekly.
3. **One reviewer.** One correctness review per pull request. Only `must_fix` blocks.
   `should_fix` and `nit` are fixed in place by the implementer or posted to the triage issue;
   they never become issues or gates.
4. **No evidence documents.** No per-issue file under `docs/m3/` or anywhere else. The pull
   request body carries what changed, the verification commands and their results, and the
   click path for the app check. `changelog.d/<issue>-<slug>.md` stays.
5. **Issues are user-visible slices.** "A tester can …", the click path, a screenshot or GIF
   as acceptance. Engine, FFI and Swift wiring live in the same issue so a review cannot split
   off a native follow-up. An issue body fits on one screen.
6. **Merging.** The `approved` label starts `ci.yml` after review. The Linux guard runs first,
   then Engine and, for app-affecting changes, App run in parallel on GitHub-hosted Macs.
   `ci-fast.yml` provides independent Linux feedback. `scripts/merge-queue.sh` (#732) merges
   approved pull requests once the gate passes or when all changed paths are ignored
   (see AGENTS.md, *Build and test*, including the exceptions under `docs/`). The queue marks
   failures `ci-failed` with the reason. Fix, push and remove the label. `scripts/local-ci.sh`
   is the fallback if hosted runs are unavailable or a batch needs testing together.
7. **Known gaps are release notes.** A behaviour that is wrong but not on the tester journey
   goes into the release notes' known-limitations list, not into a blocking issue.
8. **Truthfulness rules stay.** Local-only inference, no mocked evidence presented as
   qualification, no faked success in Chat. These are not ceremony.

## Owner actions

Only the owner can do these. The loop records them as pending until they are done.

- Apple Developer ID certificate and notarization credentials for #73.
- Keep `scripts/merge-queue.sh` running on a timer.
- Invite five to ten testers; keep the list in #733.
- A 16 GB Apple silicon Mac for #509, later. Not a beta gate.
- Triage #731 weekly.

## Schedule

| Days | Dates | Work |
|---|---|---|
| 1–2 | Oct 15–16 | This definition merged; prompts patched; merge queue running; Apple credentials requested; in-flight pull requests merged. |
| 3–8 | Oct 17–22 | #691 full scope, #682 bounded, #73 signing, #76 Welcome and sample, #293, #537. |
| 9–11 | Oct 23–25 | Dogfood two or three real maps end to end; fix journey blockers. |
| 12–14 | Oct 26–29 | Notarized DMG, release notes with known limitations, testers invited. |
