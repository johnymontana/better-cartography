# M3 Interactive Agent Preview release preparation

Owner request: create a release based on completed preview main
`3c6207cfce90740d2fe599309cd5156db704cdb1`. Prepare internal prerelease
`v0.3.0-m3`, app0.3.0/build3, using the established private ad-hoc/unnotarized
preview process. The app name and bundle identity remain unchanged.

The source change is version metadata and release/install documentation only.
[The implementation qualification](685-preview-closeout.md) remains exact evidence
for the inherited feature source. This document does not claim that a new Release
binary or ZIP has been qualified before the packaging checks run.

Build optimized arm64 with `scripts/build-preview.sh`; package with explicit
`--version 0.3.0-m3 --readme docs/releases/m3-preview.md`. The generated build/release
manifests identify exact source, executable, runtime, toolchain, pins, archive and
checksums. Actual package/native validation and final tag/publication receipts are
recorded on #687. No model weights are included. M3.1 Full Agent #50 and actual
16 GB qualification #509/#511 remain open/unmet; #682/#683 retain observed limits.
