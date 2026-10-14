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

Pending compilation and runtime checks. Added core callback regression traverses
16,384 samples, verifies exact scalar parity and one physical host scratch lease,
retains accounting through logical cancellation, and checks larger-support budget
failure still precedes host allocation. Canvas regression sends 16,384 unrelated
capacity events without native queries/redraw, then checks own epoch, meaningful
external epoch and superseded receipt. Actual native Tetons relief/refusal result
is still pending. This issue remains open until exact merge CI/native receipt.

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
