# #659 native terrain callback amplification

The accepted CI12 Tetons native canvas remained “Rendering final relief” for
more than six minutes on an Apple M3 Max with 64 GiB. The retained process sample
at 2026-10-14 15:19:53 establishes per-cell host callback amplification; it does
not establish a repeated scheduler retry loop. The terrain worker was inside
`render_with_limits → WindowReader.read → execute_window_with_masks →
NativeElevationProvider.unfilled`. Of its 437 sampled working stacks, 243 passed
through the cubic sampler's scratch reservation and 101 through the corresponding
host grant release. Every elevation sample allocated axis-weight vectors,
crossed UniFFI for reserve/release, and sent capacity wakes to idle canvases.

`FootprintCubicSampler` now reuses guarded physical axis-weight vectors within a
source window. The same support calculation, cancellation, contributor/axis
caps, weights, normalization and donor reads are used by the standalone adapter.
Larger support drops dead scratch before admitting replacement. Different
cancellation/budget identities cannot borrow a previous owner's storage. Vector
storage drops before its native/host reservation; cancellation does not pretend
the buffers have already been freed. The original 512 MiB native bound and
selected profile/quality remain unchanged.

The canvas records its actual typed refusal and skips native receipt/epoch
queries on capacity wakes while unblocked. A blocked canvas still validates the
current Rust receipt before using an external recovery; a newer frame/session
clears the local presentation. The engine/coordinator retain resource authority.

The CLI fixture recipe now invokes the existing `view.extent.set_to_data`
capability and records the stored view/outcome. No package JSON is rewritten;
exports retain their explicit `--extent all` and fixed processing grid.

## Verification

Targeted Rust verification passes **8 core resource tests and 12 real GDAL
provider tests** with GPU required and `CARGO_INCREMENTAL=0`. The actual provider
analytical-plane regression issues **8 host reserve callbacks for 1,024 samples**;
a negative control restoring the old per-cell adapter issues **1,031 callbacks**
and fails exactly that regression. Restoring the safe implementation passes all
12 provider tests. Independently expected heights/validity, scope/job isolation,
16,384-sample scalar parity and live accounting through logical cancellation
are checked. Larger-support budget failure still precedes host allocation.

**3 native canvas tests** pass against the complete frozen accepted CI12
CartoEngine package (tested merge `d035b258f6571b54daca828ed33a10fb33f92d86`, tree
`5f9444c335d87ae4d9f9d83ea25f8f506888b4ff`). The new regression sends 16,384
unrelated capacity events without native queries/redraw, then checks own epoch,
external epoch and superseded receipt. These presentation checks do not claim
that the new Rust sampler is already linked into a running app. Local-only,
deployment, diff, Rust format and recipe shell guards pass; all **12 Tetons
offline Python tests** pass.

Logs: `/private/tmp/carto-659-terrain-targeted-2.log`,
`/private/tmp/carto-659-provider-negative.log`,
`/private/tmp/carto-659-provider-restored.log`, and
`/private/tmp/carto-659-canvas-targeted-4.log`. Initial explicit-policy/Swift
assertion-macro fixture construction and incomplete package staging failed
before tests; those failures are not counted as verification passes.

Mandatory strict workspace Clippy/format and GPU-required workspace checks now
pass: **1,756 top-level tests**, six retained ignored tests and two ignored
doctests. The isolated FFI child passes and is not double-counted. The pinned
Tetons capability sequence and full CLI recipe golden actually ran and passed.
Debug engine packaging/kernel verification and a fresh app build pass.

Using that fresh engine, all **164 native tests** pass. The full **343 Agent
tests** run has one existing failure at
`ResourceCoordinatorRaceTests.aStaleHoldDoesNotWedgeLaterOnes`: its five-second
observation deadline races the production five-second reconciliation timer.
[#662](https://github.com/johnymontana/better-cartography/issues/662) owns that
fixture correction; this is not presented as a full Swift pass.

Frozen native QA app: `/private/tmp/bcarto-659-native-qa/Better Cartography.app`;
source `7aa1aba12a67d6aa75f69ed73d9c11c03105323a`, tree
`f751d5f356d40ce38b5fc8a661518e9016d7cfc8`. Original app name and
`com.bettercartography.app` ID are verified, as is its strict deep signature.
Debug dylib SHA-256:
`ed65c115f822ccd111fdc2fa37b4121771798a95a68da1791e3e6cee91638bb9`;
fresh static engine:
`23a8b3649e5e8c7ece88c1579363905a961f35d20658155ff1d20c08c0a6802b`.
Full local receipt is `/private/tmp/bcarto-659-native-qa/build-receipt.json`.
The known approved fixture was independently cloned to the same QA directory,
then fitted via the shared CLI capability (revision 11); its stored view is
(497196, 4807986)–(543264, 4869234), not the blank world view.

Full logs additionally include `/private/tmp/carto-659-clippy.log`,
`/private/tmp/carto-659-workspace.log`, `/private/tmp/carto-659-bindings.log`,
`/private/tmp/carto-659-app-build.log`, and
`/private/tmp/carto-659-swift-full.log`. The original failed full-Agent receipt is retained; the separate #662 correction
passes 27 focused and the full 163-native/343-Agent suites. Integration of both
branches still needs exact merge CI. No speculative failed-request eligibility
policy changed.

## Actual native computer-use receipt

The root agent tested the frozen fresh app above on the actual **M3 Max, 64 GiB**,
preserving **Better Cartography/com.bettercartography.app** identity. Only the
existing approved DEBUG profile fixture key and ad-hoc signing were used in QA
copies. The before/after debug dylib digest is identical; the full structured
receipt is [`659-native-observations.json`](659-native-observations.json).

The owned fitted Tetons map showed vectors and white terrain at the 33,986 ms
observation. At 132,076 ms, its actual screenshot showed gray relief/vector
layers and **Final relief ready**. This is an observed upper bound; exact
completion time was not measured. Some combined accessibility caption text
remained stale while the screenshot showed Final; no cause is inferred. Pan,
explicit Zoom to Fit, native window zoom/restore retained compatible Final
pixels with truthful “showing previous Final” rendering text. Undoing only the
QA fit/pan returned the title clean; closing the owned map reduced its process
CPU to 0.3%. Restored unknown documents were untouched.

A separate owned Natural Earth vector fixture showed the typed Preview paused
banner and Retry under the refused profile; explicit Retry stayed refused.
Opening the same package in a recovery-profile process drew the vector map and
removed the banner. This is separate-process recovery, not automatic in-process
profile recovery. Model selection was unchanged and no inference occurred.

Native functional acceptance passes with those limits. The real-core/provider
regressions supply physical-lifetime proof; the GUI alone does not measure
reservation release. Exact merge CI remains pending. Actual-model, human
cartographic, formal latency/memory and **physical 16 GiB** qualification remain
unmet by this receipt.

## Native steps

Root owns computer-use driving. Preserve **Better Cartography** app name and
`com.bettercartography.app` bundle ID. Use only the owned Tetons QA fixture and
known vector fixture; do not edit restored user documents.

1. Launch the built Debug app with the existing isolated `memory-higher`
   resource-profile fixture (20 GiB declared; native terrain ledger 512 MiB).
2. File > Open the freshly generated `tetons.bcarto`. Its stored view should
   already frame the data. Select Relief and record final state, elapsed time,
   displayed/available quality, diagnostics and process CPU/footprint.
3. Explicitly Zoom to Fit again. Confirm final relief or a truthful bounded
   actionable refusal, preserving the selected Final quality and actual profile.
4. Pan/resize/zoom while working; confirm last compatible pixels remain and Stop/
   cancellation do not release worker/GPU physical ownership early.
5. Repeat the accepted vector forced-refusal > Retry > profile recovery check.
   Record actual callbacks/results; do not infer native success from CLI pixels.

The physical 16 GiB and real-model/human qualification gates remain unmet here.
