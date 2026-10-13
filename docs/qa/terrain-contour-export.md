# Bounded labelled-contour export (#488)

Draft engineering record, October 12, 2026. The candidate corrects application
allocation accounting for ordinary two-dimensional line features and their labels.
It keeps the existing 32 MiB row allowance, separate 32 MiB scene-expansion
allowance, shared 64 MiB scene reservation, per-value limits and 32-symbol limit.
It does not simplify the declared inputs, remove features/labels, change terrain
math or introduce a second renderer. The combined candidate has passed 27 focused
cases, followed by three added label-lifetime regressions. The final Release CLI
replay exported both unchanged Alps/Somme recipes, and their actual pixels passed
a scoped engineering visual inspection. Pre-PR formatting, strict Clippy and the
required-GPU/fixture workspace suite passed (1,311 tests, 8 ignored). Native review
of the corrected app and exact-current-base CI remain pending at this checkpoint.

## Failure and retained checkpoints

The separate final Alps/Somme visual maps add visible derived contours and labels on both index
and intermediate rules to copies of the qualification maps. Their export is 160 × 100 mm at
300 DPI (1890 × 1181), with the existing index/intermediate style. These are not
the four terrain-only timed workloads.

The original `501f43962bac9fad6746940e0a83cd4078d4608c` Alps export refused the
row/IR budget. The matching positive regression failed with the original estimator.
Rows were parsed once, but their encoded bytes were multiplied by symbol count
in the row allowance even though each symbol's paths/labels also had independent
scene-expansion admission.

The first fixed-64 candidate removed that duplication and passed five focused
regressions after fixture-only corrections. It exported the exact Alps recipe;
ordinary placement suppressed 14 of 38 label requests and reported that warning.
The exact Somme recipe still refused. A private SELECT audit found 2,187 rows,
20,281 generalized vertices, 682,238 GeoJSON bytes and 7,634 text bytes. The
remaining cumulative row estimate was 45,131,584 bytes; the generic plain-stroke
estimate alone was another 34,268,160 bytes in its separate allowance. Neither
estimate was a measurement of actual process RSS or proof of physical exhaustion.
A later source audit also identified polygon-style clipping overcharge applied to
polygon-free label lines. These failures remain evidence; they are not relabelled
as successful visual or performance runs.

The combined row/stroke/clipping replay then exported Alps but still refused
Somme at the label allowance. A temporary diagnostic build identified request
1,673 (feature 1,578, text `10.0`): 33,542,932 bytes already admitted plus 66,048
bytes for label positions exceeded 33,554,432. Placement had not yet started;
57 candidates had been accumulated. Diagnostic code was restored before the
production corrections and no diagnostic output is accepted as a final export.

Final production Replay05 exported both maps with the frozen style applied to
**both index and intermediate rules**. Ordinary placement warned that 14 of 38
Alps labels and 9 of 41 Somme labels found no room; these are retained placement
warnings, not silent admission omissions. Alps PNG/PGW/PRJ were byte-identical to
the earlier fixed-row success. Replay03's five one-code RGB differences (unchanged
alpha/sidecars) remain recorded; an elevated same-binary Replay04 control restored
exact earlier bytes. No tolerance was changed and no causal GPU/backend claim is
inferred from that control. Replay05 also reports the existing canonical CPU
preparation warning for sensitive transfer/classification; this is not an all-GPU
export claim. Original, working and benchmark package inventories were unchanged
by export. Root inspected the whole pages and unscaled 600 × 600 central crops:
index/intermediate strokes and haloed numeric labels were visible/readable, with
no obvious seam or unintended fringe in the inspected pixels. The slightly stepped
Somme coverage edge and white outside margins remain visible. This is engineering
visual sanity, not human aesthetic approval, survey accuracy or performance evidence.
RGB-on-white PNGs do not establish alpha; the synthetic mask is not a real coastline.

The [compact evidence bundle](terrain-contour-export-evidence/README.md) contains
source/attempt/review receipts, both final PNGs with world/CRS sidecars, unscaled
inspection crops and a hash manifest. The local controlled raw archive is
`.claude/evidence/m2-488/source-34b33ab55047`: 224 files / 11,661,902 bytes, APFS-cloned
and hash-verified in an initial inventory plus terminal-results and early-setup appendices. Originals
under `/tmp` are retained; the gitignored archive is local, not a public/permanent
storage promise. Binaries, source DEM/assets and private DuckDB copies are excluded.
Failed estimator, fixture/setup, disk-guard, compilation/lint and earlier replay
attempts remain identified separately from the final success.

## Allocation and semantic contract

**Rows.** The [data admission helper](../../engine/crates/carto-data/src/db/export_rows.rs)
keeps raw strings, slot data and final parsed geometry charged cumulatively,
including previous rules. Only a single row's parser/conversion workspace uses a
high-water reservation. Its complete original 64 × encoded-byte allowance is
reserved before a non-retaining serde counting visitor runs; an additional typed
DOM/Position envelope is reserved before ordinary geometry parsing. The visitor
recognizes only the canonical type-first, two-key 2D LineString/MultiLineString
form emitted by `ST_AsGeoJSON`. Unknown, malformed, coordinate-first, extra-key,
duplicate-key, 3D and long-number forms retain the original generic 64× allowance.
The existing renderer's serde/geojson conversion still produces all actual
coordinates; the counting visitor changes no geometry values.

StyledRow, slot and ReadFeature backing buffers are admitted before growth,
including old/new allocations. Raw-string charges are never refunded during
conversion, so simultaneous unread rows, consumed iterator backing and accumulated
features remain covered. Clip-repair SQL uses one admitted String, with direct
integer formatting; replacement geometry is admitted before copying while all
original rows remain charged. Cancellation/budget failures cannot become a
successful fallback or publish a partial scene. The retained generic policy is
not a new proof of total allocator, DuckDB or process memory.

**Plain strokes.** The [export geometry path](../../engine/crates/carto-render/src/scene/export_geometry.rs)
recognizes only solid line strokes with no fill/marker/hatch, smoothing, offset,
arrows, dash, gradient or pattern. It admits a retained PathCmd buffer and one
reusable projected-part buffer from checked point counts. Item capacity grows
geometrically and includes old/new storage. The shared ordinary builder preserves
finite-point filtering, viewport transform, part order, stroke and feature identity.
Complex styles retain their conservative admission. Ordinary canvas line building
also uses the extracted helper and therefore needs parity/golden checks; it is
not source-identical merely because the intended equations are unchanged.

**Label clipping.** Polygon-free line labels use an admitted
[Liang–Barsky/run walk](../../engine/crates/carto-labels/src/geom.rs), shared with
ordinary clipping. Across S source segments, the walk emits at most 2S endpoints and S runs;
backing storage is admitted before each geometric growth. Degenerate endpoints,
run order, longest-run selection and repeat/point placement remain unchanged.
Polygon clipping and candidate/obstacle/placement allowances retain their existing
coefficients. Ordinary clipping shares the extracted walk and requires literal-run
and candidate parity tests. This correction cannot justify silently dropping labels.

**Label lifetimes.** Candidate subpaths now pre-count only strict interior vertices
plus their two interpolated endpoints, using the same predicate as the shared
subpath builder. The 192-byte admission coefficient remains unchanged; a short
label no longer charges the entire source contour for every candidate. Candidate
alternatives retain geometry rather than text/font copies. The existing initial
measurement charge remains, while each actually selected label receives the
unchanged output/shaping charge before any output IR mutation. Candidate order,
request/rule order, placement and suppression semantics are unchanged. Cancellation
and a true selected-output refusal still fail before publishing a partial group.

## Validation and remaining gates

- Data tests cover very short coordinates/many empty parts, generic exclusions,
  actual DuckDB output order, pre-copy limits/cancellation, repaired geometry with
  extreme feature IDs, multiple retained rules and true cumulative-limit refusal.
  The initial new data run passed seven tests; its eighth had a WKT parameter
  binding setup error. The literal-SQL setup correction preserves the WKT and
  expected counts; the failed receipt remains retained. The corrected data run
  passed all eight tests. Across row, geometry, clipping, label and immutable-export
  checks, 27 focused cases passed on that source checkpoint. After the final
  label-lifetime correction, three new tests passed; the four changed filters
  passed 6 bounded, 1 subpoint, 6 export-label and 5 immutable-export cases.
  These overlapping filter counts are not a new full-workspace total.
- Ordinary/export IR equality covers plain line/multiline parts, feature IDs,
  widths/caps/joins, many small features and genuine expansion exhaustion.
  Heavy styles must continue exercising the generic refusal path.
- Literal clipping/candidate tests cover boundary crossings, repeated/degenerate
  points, non-finite segments, many runs, cancellation and polygon admission.
- Actual immutable-export tests require labelled-contour output, independent row
  and expansion refusal, oversize values, symbol cap, cancellation, no partial
  output and unchanged project/history/leases. Focused successes do not substitute
  for the declared output visual inspection. Both unchanged Alps/Somme recipes
  subsequently exported successfully in Replay05.
- Formatting passed. Strict Clippy initially reported the equivalent unsigned
  `points % 64 == 0` spelling; changing it to `points.is_multiple_of(64)` preserves
  the cancellation cadence. That one-line correction followed the Replay05 build
  and is retained separately. Strict Clippy then passed; the final required-GPU
  workspace suite passed 1,311 tests with 8 existing ignored and zero failures.
  The four fetched Natural Earth fixtures were present with verified hashes; the
  final formatting check passed too. These are pre-PR checks, not exact CI.
- Exact-current-base local CI and corrected-app native verification remain for
  the PR. Their later receipts are recorded there and in the qualification closeout,
  without relabelling the pre-PR runtime or changing this measured recipe.

For the exact replay, use copies of the original visual packages and the frozen
style SHA-256 `b8849c4192c37e8e3372cb005399e4a0329635046ecf9b6e6b5be961ed05a881`.
Export both maps at the existing page/DPI, retain PNG/world/CRS files, check package
and source inventories, then inspect the declared terrain/contour/label rendering.
The operator records native results on the candidate; build success alone is not
native acceptance.

## Relationship to #320 measurements

All 88 preview, 44 Final export, three increasing-extent memory and 18 original
cancellation attempts keep the original `501f439` runtime identity and raw results.
The four timed maps contain one terrain layer and, for Swiss compositions, one
hidden polygon mask; they have no visible contour or label layer. The memory
fixture likewise hides its mask. Their ordinary terrain/provider/warp/math,
request reporting, FFI and Swift sources are not modified by #488, and hidden mask
preparation does not use this styled-vector row path.

This is a dependency/impact observation, not a claim that a newly linked binary
has identical performance. #488 changes ordinary line/clipping helpers and bounded
vector export. Their parity, real labelled-map replay and current-base CI must be
shown separately. No old timing is rewritten or counted as a new run, no p95 miss
is waived here, and the existing three latency misses still require owner
resolution. The encoding refusal is resolved by functional Replay05 and its scoped output
inspection. Corrected-app native verification and exact CI remain separate PR gates.
