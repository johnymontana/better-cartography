# M1 — status and handoff

M1 is "Styling, labels, export v1" (`PLAN.md` §5). This page is the state of play for whoever
picks the work up next. GitHub issues in milestone *M1 Styling, labels, export v1* are the source
of truth; this page explains how they fit together. Updated 2026-10-11.

## Where M1 stands

68 of M1's 93 issues are closed. Everything the M1 acceptance epic (#28) needs from
the engine and the app is merged:

- **Style inspector** (#14), with a SQL expression field with completion and validation (#162),
  a label editor (#163), presets, swatches and ramps (#27), and the editing API behind it (#161).
- **Export**: the export sheet (#24), PNG/GeoTIFF/JPEG at any DPI in tiles with georeferencing
  (#23, #164), any extent (#165), SVG text outlines (#100), and exports that no longer hold the
  engine lock (#172).
- **Symbols**: marker shapes, rotation and placement (#206), SVG markers from package assets
  (#207), gradients (#208), stroke offset, arrows, caps and joins, and smoothing (#210).
- **Data**: generalization per scale (#11), the attribute-table engine (#202), the field
  calculator commands (#203), raster layers with a colorizer (#212) and their import and inspector
  in the app (#213), the CRS catalog and projection picker (#26, #201), and manual label
  overrides in the engine (#21).
- Many fixes for prime meridians, grads, datums, invalid geometry, import types, style SQL safety
  and the merge-gate tooling.

## What is left

Work top to bottom. An issue labelled `agent-ready` is fully specified, and everything it
depends on is merged.

| Area | Issues | Notes |
|------|--------|-------|
| Small bugs and chores | #258, #256, #255, #253, #250, #249, #248, #247, #245, #244, #243 | Mostly independent. #243 (Copy as SVG on the main thread) follows #172's job pattern. |
| Attribute table in the app | #204, then #205 | The engine side (#202, #203) is merged. |
| Label overrides on the canvas | #200 | The engine side (#21) is merged. |
| Hatch and pattern fills | #209 | Its dependencies, #207 and #208, are merged. |
| Remote rasters and tiles | #214, then #215, then #216, then #217 | They build on #212/#213. #18 is their umbrella. |
| Umbrellas | #13, #16, #17, #18 | Close each when its slices are done. #211 (knockout) moved to M5. |
| Needs a person | #114, #28 | See below. |

### Checks only a person can do

- **#114:** judge the 1:10 m canvas at 60 fps by eye, on a real trackpad, in a release build.
- **#28 (M1 acceptance):** build the reference world map from the style presets, export it as SVG
  (`carto export … --illustrator`, or File › Export…), open it in Illustrator 2026, and check
  that each layer is one group, the text is editable and the colours are right. #28's comments
  hold the full checklist.

### In-app checks still owed

The app features below were merged after their engine tests and local CI passed. Nobody has
driven them in the running app yet; each PR's description lists the exact steps to check.
#166, #167 and #199 were checked in the app before merging.

#224 export sheet · #228 export without the engine lock · #229 SQL expression field ·
#230 JPEG and 16-bit TIFF in the sheet · #233 export extent · #236 generalization toggle ·
#238 gradients · #239 markers · #240 stroke options · #251 projection picker ·
#252 label editor · #254 Import Symbol and SVG markers · #259 raster inspector

File anything that fails as a bug in M1.

## CI and merging (read this before merging anything)

- **The GitHub Actions budget is exhausted** (since 2026-10-10). Every CI run fails within
  seconds with "The job was not started because an Actions budget is preventing further use".
  Until it is raised, merges are gated on `scripts/local-ci.sh <pr>` (see AGENTS.md). Once
  hosted CI runs again, go back to waiting for its checks.
- **Merge one PR at a time.** Run local CI on the merge commit with the current `origin/main`.
  Before merging, check that neither `origin/main` nor the PR head has moved since that run;
  if either has, run it again. A green run from before another merge proves nothing: #185 and
  #188 each passed alone and broke `main` together (fixed by #190).
- **Conflict hotspots:**
  - `CHANGELOG.md`: keep both sides, each under its own `###` section.
  - `engine/README.md` sections: keep both, in reading order.
  - `carto-render/tests/golden.rs`: the length of `SCENES` must equal its number of entries.
  - `schemas/*.schema.json`: regenerate with `make schemas`; never merge them by hand.
  - `app/project.yml` source lists.
  - The re-export and import lists in `carto-session` and `carto-cli`.

  Most PRs this round needed a rebase; when two features meet in the same function, resolve
  for both and add a test (see the comments on #225, #233, #234, #237 and #240 for examples).

## History

`docs/m0-kickoff.md` records M0 and the earlier M1 rounds. The `CHANGELOG.md` [Unreleased]
section lists every change by issue.
