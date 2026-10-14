> Source-only checkpoint for M3.1 Full Agent. The owner deferred #506 from the
> M3 Interactive Agent Preview on 2026-10-14. This branch is uncompiled and
> unqualified, with no cache seed/build/test or release claim. It starts from
> accepted main `25c0d7e8a14665f10e7f7b4fd5aa21913c6d556a` and requires the
> stable #44 control source and final #579 integration before qualification.

# #506 read-only render adapters

Draft, based on accepted main `27ba40f`. Validation is pending the current exact CI train and the #44/#579 integration.

## Scope

The three read-only rows `render.png.render`, `render.svg.render` and `render.warnings.list` use the shared engine. CPU previews capture the exact immutable document/data snapshot without registering a job, then use the existing terrain-aware export IR, Final terrain sampler, strip compositor and SVG writer. File export and SVG preview share one terrain-fragment helper. No file or companion is published, no project command is applied, and no synthetic export completion is recorded.

Requested dimensions are explicit, 1–1024 per side. Responses over 8 MiB are refused with a recovery message; full exports retain their own existing size/work limits. SVG options are a closed schema for precision 0–6, px/pt/mm size attributes, Illustrator naming and outlined text. Embedded relief retains the requested Final quality. The optional GPU backend is available only in builds containing the existing offscreen Metal path and never falls back silently to CPU.

Native snapshot, input/IR, working/encoding and output allowances use the installed resource coordinator through the existing RAII ledger. Output retains its allocation grant until the transport copy is finished. Receiver-owned strings/bytes after the bridge returns are outside that native owner. Refusal never changes selected models, profile or output dimensions.

Live vector-tile input remains explicitly refused by the shared immutable export builder, with its existing fixed-snapshot recovery message; no preview is reported successful after silently dropping that layer. External export adapters are not promoted by this draft.

## Planned regression evidence

- Real GDAL terrain fixture: PNG preview pixels match the existing Final map export; preview capture creates no files/jobs/history and output ownership holds its grant until drop.
- Shared streamed SVG contains embedded terrain images and no linked companions.
- Conformance reads every argument, preserves document/revision/Undo/events, and returns actual scene warnings.
- Native typed wrappers and JSON invoke share exact PNG/SVG results.
- Dimensions, finite/aspect bounds, nested SVG options, stale requests, output growth, cancellation and native/host memory refusals are exercised.

No tests or build results are claimed yet. Source formatting and static diff checks are the only checks performed while local CI holds the build window.

## Remaining #506 acceptance

External PNG/JPEG/TIFF/GeoTIFF/SVG adapters, every export parameter family, staged atomic publication, actual artifact receipts, all cancellation/publication boundaries and idempotent destination retry remain pending the #579 owned effect contract. The #44 native cancellation-token integration is required before the preview Stop gate is qualified. Actual running-app agent output checks, CLI/native pixel and georeferencing matrices, and any physical-memory/model/human qualification remain open. This branch must use `Part of #506` until those acceptance items are covered.
