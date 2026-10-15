# Selectable system-local model profile

The shipped catalog previously contained only the MLX pair. The first-run system
button recorded setup.system without selecting a profile, leaving the MLX default
candidate. An explicit text-only `apple-system-local` profile now uses the existing
ModelManagement/ProfileStore path before setup success. OS availability controls
selectability. No model download, fallback or qualified-default claim is added.

Each explicit profile, System or no-model choice advances a main-actor generation.
Older installations may finish but cannot select or record setup after a newer
choice. Already issued writes settle before the newest choice writes its result;
older refresh responses cannot replace it. Missing catalog/failed selection leaves
setup unanswered and reports the actual error. The skipped-model status does not
assert that no weights exist, because an issued installation may still finish.

Native Models selection/deletion acquires the shared preparation hold, stops every
open Chat through its cached Core document control, awaits actual model-management
completion, and releases its exact hold. Maps remain open. The hold grants no tool
authority. The Models window explains that active replies stop on profile changes.

The actual controller, ModelManagement/ProfileStore, Runner and Engine binding are
covered by native transition cases with an explicitly labelled SDK fake. Success
and unknown-profile failure revoke the old binding, reject a later otherwise
allowed opacity call, preserve the map and release the hold. The tests wait for
actual provider entry rather than assuming an early streaming text fragment.

## Validation

- Offline catalog regeneration/check, Swift parsing and diff guards passed.
- The actual ModelManagerModel and actual tests compiled in the lightweight
  Foundation/Observation harness: 21 tests passed. The final corrected log is
  `/tmp/bcarto-596-model-state-neutral-skip-permitted.log`; source hashes are in
  `/private/tmp/bcarto-596-native-model-state/source-receipt.json`.
- Combined source `ebf15c1d1873eb049b6e63961461163a9a5ad60d` passed all 219 native
  app tests in 32 suites (11.915 s), `xcodebuild` exit 0, in
  `/tmp/bcarto-m3-preview-combined-xcode-4.log`. This includes the actual native
  model transition cases and the final queued-Undo admission regression.
- The preceding combined run passed all 425 CartoAgent tests. Subsequent changes
  were native app code/tests and documentation; the final exact merge train still
  gates both packages. Live Hub interruption remains an opt-in skipped test.
- Engine tree `095d46a323c52f1c9dfb1c4dc8d53b9e565732ec` has GPU-required Rust
  qualification. The consumed generated Swift SHA-256 is `82cf72bcda95f1ef19ad5733d88d9f28a6cd6cd35a70ba958655d05b2ddbf059`;
  archive SHA-256 is `3a9caea0daf0431272cdbcab24d5562d6116395f588856bf14c0cfbc9b9d0e8f`.

Earlier attempts are retained: Xcode1 failed on an incorrect test API name;
Xcode2 had six issues in four Chat fixtures/timing assumptions while all 425
CartoAgent tests passed. Corrected native runs passed 218 then 219 tests. The
lightweight transition rerun initially failed one outdated wording assertion and
was corrected before its successful final run. None is recorded as a passing gate.

## Real local-model app session

[Machine-readable session](596-preview-real-model-session.json) indexes 18 actual
FoundationModels-started runs, a separate pre-inference Stop, exact build hashes,
profile, OS model assets, project snapshots, operation keys and stored outcomes.
The owned models/conversations QA stores contain no fake profile or provider. The
app identity remains Better Cartography / `com.bettercartography.app`. This Mac is
an Apple M3 Max with 64 GiB, macOS 27.0.1 (26A434).

The first request without a chosen profile refused before inference. Choosing
Apple's on-device profile in the actual Models picker persisted `profile.json`.
The real model then listed layers, set river stroke to #1d4ed8/2 pt, changed lake
opacity, renamed a layer, fitted the view and hid/showed a layer. These have actual
Core outcomes/revisions, distinct from generated explanations.

Manual lake opacity 0.8 interleaved with an Agent opacity 0.6 edit; canvas Undo
reversed manual 0.8→0.6 then Agent 0.6→1, and Redo restored 0.6→0.8. Actual Save,
quit/relaunch and reopen retained the map and conversation. Another manual edit
while a new request was preparing committed revision 5; that run inspected the
current revision 5. This GUI observation is separate from deterministic Core
publication/admission tests; it does not claim a GUI hook inside Rust preparation.

Actual provider run `7f4baea5-37b2-47c9-9dc9-f70eb09be07f` was stopped after three
inspection results: stored state cancelled, revision 12→12, and no late edit. A
separate immediate Stop retired the request before inference. Fresh subsequent
requests hid/showed the layer at revisions 13/14. Terrain hillshading was reported
unavailable with no mutation. The invalid 200% opacity proposal produced the real
`/opacity: 2 is greater than the maximum of 1` error, retained revision 5 and a
failed run; the next valid 50% request succeeded at revision 6.

Map B kept its original style/identity while A changed. A later B rename/opacity
edit left A unchanged. Save As made copy `c46f505f-41ae-4d1e-9b48-5b48eba98b61`,
parent A, revision 15, cleared old Chat authority, and placed a fresh inspection
only in the copy's store. The rendered copy header was correct; stale/truncated
CUA accessibility text was checked against screenshots and package/SQLite data
before concluding a defect. No speculative header patch was made.

An owned terrain package was inspected by the actual local model while manual
pan/scroll committed revisions 16/17. Fit committed revision 18. The rendered
inspector showed final relief rendering; closing that terrain window returned to
a responsive vector document. This is a scheduling coexistence/close smoke, not
a new terrain Final-completion, latency, stress or hardware qualification.

M3.1 [#682](https://github.com/johnymontana/better-cartography/issues/682) retains
observed semantic quality limits: one long explanation request ended with a
model-authored task paraphrase in finish and no substantive answer; a compound
list-and-rename request only listed, while a direct follow-up rename succeeded.
The underlying outcomes remain visible. Use direct requests for the preview.
Full Agent, MLX/default/corpus/vision/stress qualification remain in M3.1;
actual 16 GiB qualification is **UNMET** (#509/#511).

## User check

Open Better Cartography, choose Models → Apple's on-device model if available,
open an owned map, and open its Chat toolbar button. Try “List the layers”, then
“Set [exact layer name] opacity to 60 percent” or a simple fill/stroke change.
Compare the Engine result with the canvas. Click the canvas before document
Undo/Redo; a focused text editor uses normal text Undo. Save/reopen from File.
Use Stop during a request, then send a fresh direct request. Unavailable OS model
prerequisites remain visible; there is no automatic provider switch.
