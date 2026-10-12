# #32 fixed-scale export qualification — predeclared recipe

Prepared **without a build, render, GUI action or performance measurement**. The
fixture inventory and tiny independent arithmetic self-tests pass; no export
acceptance result exists yet. Root controls the next functional execution window.

## Execute after clearance

```sh
python3 /tmp/m2-32-final-export/verify.py
python3 /tmp/m2-32-final-export/verify.py --self-test
python3 /tmp/m2-32-final-export/verify.py --execute /tmp/m2-32-final-export/run-01 --assessment-pair
```

The final command invokes the immutable accepted CLI, creates APFS clones, edits
only their stored scale with the typed command, and refuses an existing output
directory. The original package is never written. It executes four 100k exports
(one donor-grid reference and three physical products), optionally two controlled
25k/500k comparison exports, then analyses them. Logs, commands/exit codes, exact
documents and complete source/package/output hash inventories are retained. A
failure raises an error; logs and failed measurements are preserved, with no
automatic tolerance adjustment. No timings are interpreted as performance.

The default invocation only verifies the predeclared original fixture hashes.
`--analyze RUN_DIRECTORY` repeats analysis without invoking the CLI. Python's
standard library suffices; it validates PNG CRCs and decodes PNG filters itself.

## Fixed inputs and physical meaning

Input: `/tmp/m2-downstream-native/scaleblend.bcarto`, terrain
`c90d7e7e-d31e-4f25-8cab-db4eda18f056`. Its genuine stored Swiss graph has Bilateral
15m/range30m/truncation3 and Perona–Malik60m/gradient0.8, each feeding Mark45°/z1,
then ScaleBlend with anchors25k/500k and ShadeToColor. The current stored500k is
changed to **100k**, giving the interior coarse weight `ln(4)/ln(20)` =
0.46275642631951835. This is a test of both branches, not just an anchor endpoint.
The source, six-node graph, grid, preprocessing and actual managed bytes must
remain unchanged; no manual durable JSON edit is used.

Processing grid: EPSG2056, origin `(2608296.6749807,1114587.39397941)`,
129×131 cells,30m. Test bbox:
`2608731.6749807,1111122.39397941,2611731.6749807,1114122.39397941`.
The3000m square on a30×30mm page is physically1:100000. At150/300/600DPI, rounded
dimensions are177²/354²/709². Independent X/Y world-file pitches are checked from
the unchanged exact bbox and **actual** dimensions, not nominal2×/4× factors.

The extra donor reference has exact full processing-grid extent,129×131 pixels,
same processing/map CRS and84.66666666666667DPI. Its physical page is38.7×39.3mm,
also1:100000. Pixel centres coincide with the original lattice. A world-file
check at1e-9m detects aspect expansion or misalignment before it is used as a
reference. All four exports share stored100k and the graph/source/grid. This
reference measures a fixed graph's color field; it is **not an independent
implementation of Bilateral, Perona–Malik or Mark**. Those retain their accepted
analytical/actual-Metal tests and unchanged1e-4 node tolerance.

## Independent, frozen numerical bound

All three physical outputs magnify30m processing samples, including150DPI's
16.9491525m pixels. Production therefore uses **bilinear values at output pixel
centres**, not area integration. The oracle independently places donor samples
at cell centres and reconstructs their four nonnegative bilinear weights from
literal world coordinates. It does not call production layout/warp/resampling.

For PNG channel code `c`, let `L(c)` be the standard inverse sRGB transfer and

```
q(c) = max(L(c)-L(max(c-2,0)), L(min(c+2,255))-L(c))
epsilon = 2 * 1e-4 + 1e-7
```

The fixed ±2 straight RGBA8-code allowance covers the retained image's8-bit
conversion and export/compositor quantization, matching the existing physical
export oracle's independent literal controls. It applies to **both** donor and
output encoding; `epsilon` separately preserves the accepted per-backend node
precision gate and arithmetic slack. No bound is estimated from measured
cross-DPI error. Codes affect the sRGB interval width as required by the transfer
function, not by an adaptive threshold.

For each output pixel with donor weights `w_i`, accept only

```
abs(L(output) - sum(w_i * L(donor_i)))
  <= q(output) + sum(w_i * q(donor_i)) + epsilon.
```

The universal bound is below0.036 linear units; actual per-pixel intervals are
reported. **Every output pixel and every referenced donor must be exactly opaque
and grayscale.** Unsupported partial/nodata donors fail this scoped oracle;
they are never removed or renormalized. The predeclared bbox leaves14.5 cells
from top/left, beyond the coarse10-iteration diffusion+Horn support. This run
does not replace the separate nodata/partial-alpha integration tests.

For actual physical-footprint comparison, the higher-DPI pixels are integrated
as piecewise constants over each150DPI pixel's exact world rectangle. Overlap
weights account for177/354/**709** and sum to one. Let `u_j` be those overlaps,
`w_j` each fine centre's donor weights, and `w_c` the coarse centre's weights.
Define donor coefficients `d_i = sum_j(u_j*w_ji) - w_ci`. The independent
centre-sampling bias is `B = sum_i(d_i*L(donor_i))`; accept only

```
abs(sum_j(u_j*L(fine_j)) - L(coarse) - B)
  <= sum_i(abs(d_i)*q(donor_i))
     + sum_j(u_j*q(fine_j)) + q(coarse) + epsilon
     + 1e-4 * sum_i(abs(d_i)).
```

The final term covers the reference field's independent possible backend error;
the fine/coarse pair is already included in `epsilon`. Its worst-case combined
backend contribution is4e-4, without changing the1e-4 per-field gate.

This is a bounded comparison, **not a demand that bilinear centre samples equal
area means**. The script separately integrates the continuous cellwise bilinear
surface exactly using separable triangular basis integrals. It reports coarse
and fine centre-vs-physical-area bias, raw max/RMSE difference, residual max/RMSE,
bound utilization and every failed pixel count. Point checks also report rim,
interior and256-pixel strip/tile-boundary buckets. All-pixel failure is decisive;
an average cannot hide a seam. `--self-test` uses literal affine/bilinear surfaces
and odd-size overlap cases, not production images.

This bound necessarily permits encoding uncertainty; it is not proof of bitwise
float invariance. It must not be relabelled as the1e-4 CPU/Metal algorithm gate,
or the old synthetic max.01/RMSE.003 sampling-only gate.

## Named ridge/valley assessment

The optional25k/500k pair keeps the same709² sampling and3000m view so differences
reflect stored generalization scale. Both inspection images have physical100k
layout; they are explicitly **controlled comparisons, not matched-scale25k or
500k printed maps**. Matched physical products would use120mm and6mm pages over
this same AOI, which is a different comparison.

Before interpreting this pair, populate `landform-controls.json` from independent
topography or the pinned DEM/contours, not from locations selected because the
generalized output looks good. Use two crest lines and one drainage/valley axis
inside the bbox, each with a stable control ID, verified name (or explicitly
descriptive local label if no name is established), EPSG2056 points and reference
provenance. Do not invent toponyms from the fixture's “Mattertal” title. The source
metadata's geographical name alone does not establish a particular visible peak.

On identically sized paired images, root's engineering assessment records for
each named control: retained crest/valley location and continuity, adjacent major
flank relationship, expected reduced fine texture at500k, and any displaced,
lost or falsely joined form. Inspect the same controls at100k across all three
DPIs at equal physical size; low-DPI pixelation is expected, scale-dependent
filter-radius or blend changes are not. Record screenshot/image paths and
specific observations, including ambiguities. Shade minima/maxima alone are
not an elevation ridge/thalweg detector, so the script does not invent a
geometric location statistic from brightness.

Existing native25k/500k observation already establishes broader forms versus
local detail. This pair and control sheet make preservation assessment explicit;
they do not replace #40's two-cartographer/Eduard review, under-five-minute
walkthrough, or final human quality signoff. None is marked passed by the script.

## Source review and remaining gates

Reviewed current merged export seams: CLI `main.rs` export/page flags;
`carto-session/src/map_export/layout.rs` physical-aspect-before-rounding;
`terrain_render/warp.rs` whole-pixel area/magnification choice and absolute
origin+offset; `carto-terrain/src/color_sampling.rs` cell-centred bilinear and
missing-support semantics. Data independently confirmed the three key guards:
same-grid reference, explicit centre/area bias, and both encoding bounds with
mandatory opaque support. No production change was made.

Still pending: execute script in root's approved slot, inspect all failures,
populate named controls, retain and assess paired artifacts. CLI Auto may use CPU
fallback; stderr is retained, with no new actual-GPU or performance claim. Root
owns native interaction and issue closure. #40 human reviews remain separate.
