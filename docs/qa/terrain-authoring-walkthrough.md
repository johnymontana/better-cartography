# Terrain v1 authoring walkthrough — #36

**2026-10-12: prepared and rehearsed; actual human timing is pending.** This is
the fixed task for [#36](https://github.com/johnymontana/better-cartography/issues/36),
not a claim that a cartographer has completed it. The owner has agreed to perform
the check. The untouched starter is handed off; do not operate their app, change
the package, build or render while they are working.

Use the portable [action card](terrain-authoring-starter/ACTION-CARD.txt) and
[starter preparation recipe](terrain-authoring-starter/README.md). Replace
`<attempt directory>` in the participant's copy with the actual absolute path
before timing. Setup, data availability, building the helper and explaining the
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
Each Compose step explicitly selects the preceding shade output. Accepting a
retained input choice can bypass the curve or lake, so those selections are part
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
The human starter still matched its original byte inventory.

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
