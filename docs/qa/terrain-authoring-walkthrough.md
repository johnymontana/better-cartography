# Terrain v1 authoring walkthrough — #36

**2026-10-12: owner reports the basic styling workflow completed in three minutes.**
The owner said **“yes this worked under 5 minutes”**, then clarified **“3 minutes”**.
This is self-reported 180 seconds at whole-minute precision, not an agent estimate
or independently clocked literal card pass. The saved map has the correct graph
and preset with recorded parameter, view and save-location variations below.
Attempt 01 remains preserved as interrupted, with elapsed time unreported and the
missing-curve cause unproven. Technical native closeout is separate from this
accepted basic-workflow report; #36 and #40 are not closed by this document.
Do not operate the app, change the package, build or render while the participant
is working.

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

## Human attempt 02: reported result and artifact audit

After the accepted #484 build and a fresh prepared starter, the owner
[reported](https://github.com/johnymontana/better-cartography/issues/36#issuecomment-6134009463)
**“yes this worked under 5 minutes”**, then **“3 minutes”**. The basic-workflow
result is accepted on that owner report: **180 seconds, whole-minute precision**.
There are no independently recorded start/end timestamps. Waits, friction and
additional help were not reported; an empty feedback field must not be interpreted
as “none.” Prior exposure includes interrupted attempt 01; further rehearsal is
unknown. No repeat human test is requested.

The [durable attempt receipt](terrain-authoring-evidence/attempt-02.json) and
[package audit](terrain-authoring-evidence/attempt-02-package-audit.json) preserve
this distinction. The saved map has the intended 12-node chain, fine Mark 35°,
Curve 7 feeding Lake/Flatten 10 with 60 m feather, default continuous Tint 11,
Modulate 12 strength 1, and **My Alps** exactly matching the active pipeline at
1:25,000. The hidden lake descriptor, 368 × 528/30 m EPSG:2056 grid, pinned
projection operation, managed DEM and dependency-manifest bytes are verified.

Three variations are recorded without attributing a product defect or user error:

- The curve midpoint was saved as **(0.5, 0.7)** rather than the card's (0.5, 0.6).
- The view changed while the processing grid, map scale, CRS and zero rotation stayed
  intact.
- The edited starter was saved in place; the expected `output/My Alps.bcarto` was
  absent. The filesystem audit does not establish the participant's Save As or
  close/reopen actions. The separate agent replay below supplies that technical
  verification, not additional human timing.

The original saved package was read only and copied to an immutable postrun
snapshot. Its project SHA-256 is
`b6358d62d2dbc054080c41dc9f593ac548ca685f37de6871e74ea56416f1bb08`.
Sixteen of eighteen literal package checks matched; the exact curve-value and
view checks record the two differences above. The graph structure and every other
operation value matched. Database container bytes were inventoried without a new
semantic SQL query. This is an accepted reported basic workflow, **not a strict
literal card pass or a claim that every human action was observed**.

The attempt used committed source `4cfb4be599611f2e5a19cf1b77a318c4695d6b15`,
merged by [PR #484](https://github.com/johnymontana/better-cartography/pull/484) as
`cfc7cd2711287730738a9344c373edd31f3b1f7f`. Exact merge
`db96dea27971b02e1aa942101866c6f109c243c3` passed all 19 workflow stages:
1,271 Rust tests (eight existing ignored), 114 app tests and 21 Python tests,
with actual GPU and terrain fixtures required. The workflow did not require an
engine A/B comparison for this app/docs-only change. The identified QA app uses
Swift Debug / Rust Release; this does not establish Release performance.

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

A separate root-operated replay on the pre-fix app completed the 12-node graph,
Save As and reopen. It confirmed that successful Tone addition made row 7 available
to Lake, but the next Compose retained the earlier shade selection by default.
Neither observation explains why attempt 01 lacked row 7 or establishes user error.

Revision 2 separates opening Compose, selecting inputs, clicking **Add adjustment**,
waiting for the popover to close and confirming row 7 before editing its point.
The Lake step stops if row 7 is absent and returns to verify the curve addition;
it does not silently use shade 5. Tint explicitly selects shade 10 after confirming
the Lake addition. The task, parameters and continuous <300-second threshold are
unchanged. Attempt 02 used its own starter, exact card hash and product/replay
receipt. Its reported result and disclosed limitations are recorded above; attempt 01 was not
rewritten or removed.

The original attempt-01 card SHA-256 remains
`f7ef64d4ac451d899a82bd506c0c09e18d1d2476a9d7379734dfc2a6dd57225e`.
Do not rewrite its card or result when preparing the next handoff.

## Corrected replay and final focus checks

The first correction clears the remembered Compose shade only after successful
addition, so the next Compose defaults to the latest scalar shade. Native replay
on `a4f83123f2ce117a1193e3ccfbcdb1f2b186e634` completed all six revision-2 steps:
Tone addition created row 7, the next Compose selected 7, Lake created row 10,
the next Compose selected 10, and tint created rows 11/12. **My Alps** was saved
as a preset, saved through File → Save As, closed and reopened with Current
**Final relief ready** and the preset present.

An independent audit of the immutable pre-error-check snapshot passed 17 checks:
Curve 7 midpoint (0.5, 0.6), fine Mark 35°, Flatten 10 with 60 m feather,
continuous Tint 11 and Modulate 12 strength 1; exact active/preset graph equality;
unchanged starting view, hidden mask descriptor, 368 × 528/30 m EPSG:2056 grid;
and managed DEM/dependency-manifest hashes. Saved project SHA-256 was
`92490ae1cfd2c61cce421e357a2f253b297fb79e06867cc6fc640eeaf4982973`.
The database container bytes changed after Save As; that audit did not re-query
its semantic contents. Original grayscale and Current tinted relief visibly
differed in the exposed right strip of the canvas, both with Final-ready status.
The editor still covered most of the map, so this is **not** a full unobscured
Original inspection or a timed human result.

The portable helper was also compiled and executed for this candidate. Its copied
Swift source, package template, preparation script and input manifest match this
recipe byte-for-byte; the successful setup retained exact input/starter hashes.
Candidate bindings, project generation, app build and existing app tests passed
after the missing-fixture repair. The source/product receipt identifies the
first correction; it does not validate the later Undo correction.

Additional native checks rejected sigma −1 without appending nodes or clearing
the explicit shade 7. Cancel and reopen retained the selection and invalid draft.
Correcting sigma to 60 added nodes 13–15, closed Compose and made 15 the next
default. However, **Undo was disabled in the floating editor**, and Cmd-Z there
did nothing. Main-window **Undo Edit terrain** succeeded; Save restored the exact
12-node project hash above. An intermediate correction restored Undo after selecting
an operation row but still left it disabled immediately after Cancel; it also
exposed a retained shade ID after Undo removed that shade.

The final correction returns document focus after explicit Compose dismissal and
validates the retained shade against current choices. Its app build and **114
tests in 16 suites passed**. Native checks then confirmed:

- Successful addition created temporary Tone 13 with Undo immediately enabled.
- With the Lake SQL field focused, Cancel enabled Undo immediately, without an
  operation-row click. Undo removed 13; reopening Compose selected existing shade
  10 rather than the removed ID.
- Escape from Lake SQL focus closed the popover with Redo immediately available;
  menu Redo restored 13 and Cmd-Z returned to 12, with Final ready.
- Clicking away dismissed Compose, and the next click focused the map-scale field
  normally. Done/Save/quit restored the exact saved project hash above.

The full six-step replay belongs to the first candidate. The final candidate ran
these changed focus/selection paths, **not another full six-step replay**. Its
product receipt records the source diff and hashes on top of `a4f8312`, avoiding
attribution of the final changes to that earlier commit alone.
[PR #484](https://github.com/johnymontana/better-cartography/pull/484#issuecomment-6133579047)
subsequently passed exact-merge CI and merged; its final source and counts are
recorded with attempt 02 above.

Local evidence is retained under `/tmp/m2-36-step4-repro/`:
`candidate-product-receipt.json`, `validation-after-cache-repair/result.json`,
`fixed-native-replay.json`, `fixed-replay-package-audit.json`,
`compose-error-cancel-and-undo-regression.json`,
`undo-candidate-native-regression.json`, `candidate-focus-product-receipt.json`,
`validation-focus-fix/result.json`, `final-focus-native-checks.json`,
`portable-helper-build.log` and `candidate-setup-command.json`; setup is
`/tmp/m2-36-candidate-rehearsal/setup-result.json`. These identify a **Swift Debug /
Rust Release** candidate and untimed native checks. The later exact CI and human
report have their own receipts above.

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

The [subsequent native receipt](terrain-authoring-evidence/final-native-checks.json)
used a copy of the human artifact, preserving the immutable audit. It reopened
with Final ready. From the editor-open Tint 12 baseline, Current was changed to
Grayscale 6 and saved. Original selected Current=0/Original=1 and disabled editing
controls; Current restored them. Done exposed Current grayscale and Save completed.
The editor occluded most of Original; the earlier right-strip difference and
owner workflow report are the visual comparison evidence.

Right collapsed the Altitude 35.0 selection, Shift-Left selected the final 0, and
typing 5 then Return produced 35.5° in the field and slider with Final ready.
This supplements accepted Tab/Shift-Tab, Return and Escape checks. Slider/list
arrow behavior without established keyboard focus was not qualified. These
untimed actions used a disposable copy, outside the human clock.

Accepted editor diagnostics and export checks support #36 native closeout.
#476 owns the new local-input integrity matrix; #320 qualification and #40's
broader visual/owner handoff remain separate. Later changes should receive
focused regression checks where they affect accepted behavior.
