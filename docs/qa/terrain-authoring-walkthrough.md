# Terrain v1 authoring walkthrough — #36

**2026-10-12: first human attempt interrupted; acceptance remains pending.** This is
the fixed task for [#36](https://github.com/johnymontana/better-cartography/issues/36),
not a claim that a cartographer has completed it. Attempt 01 stopped at the Lake
step with elapsed time unreported. Its original card and interrupted state are
retained. A clarified revision 2 card is prepared for a new attempt after validation;
the complete replay and new human result remain pending. Do not operate the app,
change the package, build or render while the participant is working.

Use the portable [action card](terrain-authoring-starter/ACTION-CARD.txt) and
[starter preparation recipe](terrain-authoring-starter/README.md). Replace
`<attempt directory>` in the participant's copy with the actual absolute path
before timing. Archive the exact card revision separately for each attempt;
never replace attempt 01's original card with revision 2. Setup, data availability,
building the helper and explaining the
task are recorded separately from the human attempt.

## Starting state and timed task

The starter contains one hidden **Lake mask** vector layer: the supplied synthetic
lake with an island. It has no terrain, terrain presets or hidden finished relief.
Its map CRS is EPSG:2056, rotation is zero and its view is
`[2608116.6749807, 1110477.39397941, 2612346.6749807, 1114767.39397941]`.
Keep that view. The original 512 × 512 Mattertal DEM is EPSG:4326 with metre
heights; the native import fits its full source extent to the processing grid.

The six card steps are: import managed terrain at EPSG:2056/30 m/1:25,000; apply
`swiss-generalization-v1-25000` and set fine Mark altitude 35°; add a curve with
midpoint (0.5, 0.6); add the selected lake mask with 60 m feather; add the continuous
default tint and relief strength 1; compare Original/Current, save **My Alps** as a
map preset, Save As, close and reopen Current Final with the preset present.
Each Compose step explicitly selects the preceding shade output. Choosing an
earlier shade can bypass the curve or lake, so those selections are part
of the card. Swiss Mark has no single azimuth; no fictional control is required.

One actual cartographer, including the qualified owner, starts a continuous clock
at **File → Import Terrain**. Stop only when the reopened **Current Final** and
saved preset are confirmed. Include preparation/render waits, mistakes, saving and
reopening. Passing requires **strictly less than 300 seconds**. Retain incomplete,
interrupted, longer or assisted attempts; never silently restart. Record prior
familiarity/rehearsal, interruptions/live help and the participant's own feedback
using the [blank receipt](terrain-authoring-starter/attempt-template.json).

Contours and class polygons are linked from the selected terrain inspector;
**File → Export** opens supported export. They are outside this timed task. No
JSON, terminal, external editing, retouch, refresh, second reviewer or Eduard
comparison is added to it. #476 integrity, #320 qualification and #40's broader
visual/native acceptance remain separate.

## Executed rehearsal and limits

The October 12 **untimed agent rehearsal** used a separate starter copy. Import,
the full 12-node Swiss/light/curve/lake/tint composition, saved preset, native
Save As and close/reopen completed. Reopened Current reported **Final relief
ready**, and **My Alps** appeared under **Saved in this map**. The saved graph and
preset matched exactly; the starting view and managed asset hashes were retained.
At that handoff, the human starter still matched its original byte inventory.

The actual native fitted grid was **368 × 528**, 30 m cells, EPSG:2056, origin
**[2604720, 1120560]**. This is neither the older 129 × 131 cropped QA processing
grid nor another application's fitted grid. Retain the source DEM unchanged and
let native import produce the grid; do not edit the package to force dimensions.

Two deviations remain visible in the record:

- The floating editor occluded the map during Original comparison. Bringing the
  main document forward returned comparison to Current. This rehearsal therefore
  does **not** prove a visible Original map comparison. The card says to move the
  editor aside and reselect Original if save/autosave ends comparison.
- The agent initially used Cmd-Shift-S, which invoked Duplicate. That duplicate
  was retained; Save As subsequently succeeded through the actual File menu.
  The human card names **File → Save As**, not that shortcut.

No rehearsal duration is substituted for a human result. Filesystem/process
caches were warm. The app was uninstrumented **Swift Debug / Rust Release**,
source `60692c9fda0a9c0b156c1a1554282d23cdde1d07`, with accepted #471 behavior;
the app/engine production source matches main through #482 apart from later test
registration/test-only changes. The launcher SHA-256 was
`3680ccb9b0c24eb0f1b25260e3c44385b8d6afaa42c62edb656cdadfe7cc62f5`,
and debug dylib SHA-256
`57d1e96303d69827ee5df2b21e62e61234d9198aff369e59ee6c533c8382868a`.
The machine was an Apple M3 Max MacBook Pro with 64 GB RAM, macOS 27.0.1/26A434;
the recorded backing image was 2240 × 1368. This is no Release performance claim.

The durable [rehearsal and human handoff
record](https://github.com/johnymontana/better-cartography/issues/36#issuecomment-6131029970)
links the original local receipts. Fresh attempts must freeze their own source,
products, machine/display/cache state, inputs and package inventory. Do not copy
these historical identities into a later result without verification.

## Interrupted human attempt and clarified retry

Attempt 01 was reported incomplete at step 4: the Lake **Relief shade** menu
offered nodes 3, 4 and 5, without **7. Tone curve**. Elapsed time and prior exact
task familiarity were not reported. The original card, screenshot/report and
interrupted package snapshot are retained; a disk snapshot may lag unsaved edits.
This is not a successful timed result, and no user-error cause is inferred.

A separate root-operated check on the current app successfully added Tone curve,
set Point 2 Output to 0.6 with Return, and found row 7 in the subsequent Lake
picker. That narrow reproduction does not explain the interrupted state or count
as a complete replay/human pass. Complete replay of the clarified flow and a new
human attempt remain pending.

Revision 2 separates opening Compose, selecting inputs, clicking **Add adjustment**,
waiting for the popover to close and confirming row 7 before editing its point.
The Lake step stops if row 7 is absent and returns to verify the curve addition;
it does not silently use shade 5. Tint explicitly selects shade 10 after confirming
the Lake addition. The task, parameters and continuous <300-second threshold are
unchanged. Any retry is a fresh attempt 02 with its own starter, exact card hash,
product/replay receipt, elapsed time and disclosed familiarity/help.

The original attempt-01 card SHA-256 remains
`f7ef64d4ac451d899a82bd506c0c09e18d1d2476a9d7379734dfc2a6dd57225e`.
Do not rewrite its card or result when preparing the next handoff.

## Reuse accepted checks; run only missing or changed paths

The [editor native matrix](https://github.com/johnymontana/better-cartography/issues/36#issuecomment-6123843989)
records numeric/slider gestures, typed graph edits, locks, cancel/retry, preset
operations and history. Immediate Save/Quit without Return and error refocus have
[separate executed evidence](https://github.com/johnymontana/better-cartography/issues/36#issuecomment-6123316592).
Accepted #471 adds actual focused typing through autosave and valid Tab/Shift-Tab;
#466 covers canceled native-field callbacks. These do not infer the human task.

The [RGB edit, Undo/Redo and reopen
record](https://github.com/johnymontana/better-cartography/issues/314#issuecomment-6130509050)
and [#482 numerical closeout](https://github.com/johnymontana/better-cartography/pull/482#issuecomment-6130751589)
complete tint's own criteria. Accepted #315 provides native Current-state export,
saved-state/CLI parity, physical DPI and format evidence. No screenshot-to-export
pixel equality is claimed at differing output sizes. Missing vector dependencies
and stored nonzero rotation have [native negative
checks](https://github.com/johnymontana/better-cartography/issues/36#issuecomment-6124146897);
the missing linked-source path/recovery gap now belongs to #476, superseding that
historical comment's #318 ownership.

Human timing/feedback and the visible Original comparison are pending. The older
declared keyboard matrix also names arrow nudges, for which no executed receipt
was located in the consolidation; locate that evidence or make one bounded probe
after the human attempt, outside its clock. Later app changes may require a narrow
#471 autosave/invalid-cancel smoke, not an automatic repeat of every older check.
Do not mark #36/#40 complete from this documentation.
