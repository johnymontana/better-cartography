# Footprint-cubic acceptance evidence

`footprint_quality.rs` is an independent analytical check of
`FootprintCubicV1`, not a GDAL-generated image comparison. It exercises source
reductions 1, 1.5, 2, 4, 8 and 32 at 0° and 45° footprint rotation. Planes, signed
constants and the literal half-pixel weights `[-1,9,9,-1]/16` provide numerical
oracles. Window/halo/reverse-order parity checks absolute-address determinism.

The policy widens the separable Catmull–Rom kernel by the mapped footprint's
source-axis extent. This deliberately trades some rotated detail for suppression
of frequencies above the destination sampling rate. It is not a brick-wall
low-pass or an area-integrating sampler. The tests sweep 16 phases and five
stripe directions (0°, 30°, 45°, 60°, 90°), plus alternating checkerboards. They
record alias amplitude, DC error, a low-frequency ridge's contrast/error, step
overshoot, impulse peak and the first valid center beyond a missing half-plane.
Signed cubic lobes can overshoot; silently clipping output would change the
versioned algorithm and fail the literal-step oracle.

The preselected bounds are: exact DC; less than 4% amplitude error for a ridge
with a ten-output-pixel period; axis-aligned out-of-band stripe amplitude below
0.4 at reduction 1.5 and 0.12 at reductions ≥2; the broader directional sweep below
0.25 at reductions ≥2; checker amplitude below 0.12 at reductions ≥2; step range
within [-0.1, 1.1]. These are bounded numerical regression criteria, not a claim of
cartographer approval or exact ideal low-pass reconstruction. Real mountain
windows, terrain styling and the two-reviewer visual gate remain separate.

Missing support is conservative: the containing source pixel and every nonzero
kernel contributor must be valid. Exactly zero-weight neighbors do not poison an
aligned center. Widened support therefore expands missing edges; the matrix makes
that cost visible rather than interpreting missing values as zero elevation.

Run with a coordinated CPU slot:

```sh
cd engine
CARTO_TERRAIN_QUALITY_REPORT=/tmp/m2-29-sampler-quality.tsv \
  cargo test -p carto-terrain --test footprint_quality -- --nocapture
```

The first expanded run passed all eight tests unchanged. Across this matrix,
DC error was zero; low-frequency ridge contrast was 0.991980–1.000000 and the
largest ridge error was 1.480576 metres for a 100-metre wave amplitude. At
reductions ≥2 the largest directional stripe amplitude was 0.042806 and checker
amplitude 0.000004342. The largest measured step overshoot was 0.070313.
At reduction 32, the first valid center beside a missing half-plane was 63.5
source pixels for an unrotated footprint and 90.5 for 45° rotation, making the
conservative support expansion explicit. These are numerical measurements;
they are not runtime-performance or visual-acceptance results.

The optional environment variable writes the measured TSV; without it the same
matrix appears in test output. Native provider tests live in
`carto-data/tests/terrain_*.rs`: those additionally cover raw typed nodata,
scale/units, source identities, native blocks, HTTP cancellation, actual
64/127/256/513 partitions and packed terrain acquisition. Native coarse grids
also apply the independent DC/alias bound at reductions 2, 4, 8 and 32; this
checks the full source-to-grid path, separately from the pure sampler. Tiled
Float32 fixtures compare cold and warm reads under fixed 2 MiB and 4 MiB budgets,
including a larger output allocation after warming several native blocks.
Optional caches must evict before a request that fits cold can fail for memory.
The pinned Alps tile
recipe has its own independent PNG/RGB decoder under `testdata/terrain`; absence
of its optional fetched files is a skip, not evidence that the fixture passed.
