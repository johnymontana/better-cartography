# Ground-unit generalization references (#32)

This directory records repeatable algorithm settings and validation gates. The
foundation-era native procedure below is retained for repeatability; completed
evidence is linked separately. Automated algorithm checks do not constitute human
cartographic quality acceptance. The six authoritative, embedded JSON presets are in
`engine/crates/carto-session/src/terrain/presets/`. A future change to their
published defaults must use a new versioned preset identity/revision.

Actual downstream canvas and physical-DPI evidence is recorded in
[final-export/README.md](final-export/README.md). It combines accepted #35 zoom
and persistence checks, genuine Swiss ScaleBlend 150/300/600-DPI exports, and a
DEM-backed 25k/500k engineering comparison. A typed CLI fixture recipe removes
dependence on retained native QA packages. The native steps below are the earlier
foundation protocol; current results and their exact tested builds are in that
report. This does not complete #40's v1 workflow/visual-sanity gates, #479's
two-cartographer/Eduard review or #320 qualification.

## Discrete definitions

BilateralV1 applies Gaussian spatial and height-similarity weights, following the
scalar construction in Tomasi and Manduchi, *Bilateral Filtering for Gray and
Color Images* (ICCV 1998), equations 5–6 and §2.1. Elevation metres replace image
intensity; the two sigmas therefore have different physical meanings.
[Author-hosted primary paper](https://users.soe.ucsc.edu/~manduchi/Papers/ICCV98.pdf).

The application-specific finite definition is:

```
r = ceil(truncate_sigma * spatial_sigma_m / cell_m), 1 <= r <= 64
w(dx,dy) = exp(-0.5 * ((dx*cell_m/spatial_sigma_m)^2
                    + (dy*cell_m/spatial_sigma_m)^2
                    + ((z_neighbor-z_center)/range_sigma_m)^2))
out = z_center + sum(w * (z_neighbor-z_center)) / sum(w)
```

Support is the complete `(2r+1)` square, traversed by increasing row then column.
A zero/underflowed weight does not remove its declared validity/provenance
contribution. The centred sum preserves exact constant fields and avoids
repeatedly adding a large absolute elevation. CPU accumulates in f64; Metal uses
compensated f32 sums and has explicit sample/parameter admission limits.

PeronaMalikV1 uses the reciprocal-conductivity four-neighbour scheme discussed in
Perona and Malik, *Scale-space and edge detection using anisotropic diffusion*
(1990), §V, equations 7–10. It is an edge-preserving diffusion method, not a claim
of an unspecified curvature estimator. The paper's discrete maximum-principle
argument assumes nonnegative conductivities and a time step at most 1/4.
[Primary record](https://authors.library.caltech.edu/records/1p8h5-5x870),
[author-hosted paper](https://people.eecs.berkeley.edu/~malik/papers/MP-aniso.pdf).

Our finite terrain adaptation is:

```
t_cells = 0.5 * (diffusion_sigma_m / cell_m)^2
N = ceil(t_cells / 0.2), 1 <= N <= 256
lambda = t_cells / N                 # 0 < lambda <= 0.2
q = ((z_neighbor-z_center)/cell_m) / gradient_threshold
flux = (z_neighbor-z_center) / (1 + q*q)
z_next = z_center + lambda * sum(flux_N, flux_E, flux_S, flux_W)
```

`gradient_threshold` is dimensionless metres/metre. The persisted diffusion
length determines physical time; iteration count is resolved from the processing
grid. Each Jacobi pass reads the previous complete stage and writes a separately
leased buffer, rounding stage output to f32. Each output needs its N-step
Manhattan dependency region; the planner conservatively requests an N-cell square
halo. This is not the paper's adiabatic boundary treatment: missing support or
leaving the true processing domain makes output invalid. Tile edges are never
boundaries. Support, budgets and cancellation never change iteration count.

All filters preserve zero/negative valid heights, propagate filled provenance,
and write derived elevation only. Original DEM, physical-source metadata and
analytical contour branches are unchanged. A processing grid too fine for the
explicit radius/iteration caps is rejected; parameters are never silently
reduced to fit a budget.

GaussianV1 uses the shared Gaussian V1 utility merged in #33: ground-unit sigma,
radius `ceil(sigma_m/cell_m*truncate_sigma)` capped at 256 cells, normalized f64
one-dimensional weights and finite separable square support. Horizontal then
vertical passes each round their derived elevation to f32; centred accumulation
preserves signed DC exactly. It uses the same strict support policy while keeping
elevation values separate from shade blur/unsharp clamping semantics.

## Scale and starter presets

ScaleBlendShadeV1 combines two independently shaded branches with
`w = clamp(log(scale/anchor_low)/log(anchor_high/anchor_low),0,1)` and weights
`[1-w,w]`. Endpoints exactly select a single branch; zero-weight branches remain
typed/validated references but do not contribute a mask or filled provenance.
Stored map scale is required; it is not inferred from processing resolution,
viewport zoom, or export DPI. Nearby anchors use `ln_1p` for representable ratios.

| Family | Fine elevation | Coarse elevation | Illumination |
|---|---|---|---|
| Classic v1 | Gaussian 15 m, truncation 3 | Gaussian 120 m, truncation 3 | Horn 315°/45°, z-factor 1 |
| Swiss-inspired v1 | Bilateral 15 m spatial/30 m range, truncation 3 | Perona–Malik 60 m/gradient 0.8 | Mark 45°, z-factor 1 |

Both families use anchors 1:25k and 1:500k, with stored-scale presets 1:25k, 1:100k
and 1:500k. The two branches are identical across each family's three presets;
only the stored map scale changes. These are editable starting points, not an
official Swiss cartographic style or a promise of universal ridge preservation.
At 10 m cells, the Swiss coarse branch resolves 90 iterations. Finer than about 5.93 m
would exceed 256 steps and must use an admitted processing grid or explicit new
settings. Print sampling may be finer than this fixed terrain processing grid.

## Declared validation gates

`generalization_quality.rs` independently checks closed-form bilateral and
one-step diffusion impulses, symmetric ridge position within 0.5 processing cell,
source immutability, strict holes/filled provenance, exact CPU partition/cache/
reverse-order output, and exact same-Metal full/tiled output. On the tested
Earth-height synthetic fixtures, elevation CPU/Metal absolute error must be
at most 0.002 m; downstream normalized shade must be within 1e-4. These are separate
units and gates, not a universal bound for arbitrary extreme samples or graphs.

The fixed-scale DPI experiment generates actual 150/300/600 dpi shade arrays from
the same physical processing result, then independently resamples all three onto
the common terrain grid. Predeclared shade gates are maximum 0.01 and RMSE 0.003;
this sampling-only gate is distinct from backend numerical parity. No filter,
scale weight or physical parameter changes with DPI. It does not claim integration
with the map export UI, which remains #315.

The native-provider test `carto-data/tests/terrain_generalization.rs` uses the
checksum-pinned Mattertal and Somme fixtures at a fixed 30 m processing resolution.
Its filter-only outputs and all Mattertal preset graphs require actual Metal.
Coastal preset graphs also exercise explicit Auto fallback: smoothing sea-level
zeroes can produce tiny nonzero heights outside the physical Horn kernel's existing
Metal precision admission. RequireMetal must refuse that domain; Auto reports the
CPU fallback without changing filter settings. Window-dependent backend selection
is checked against the same 1e-4 shade gate and exact masks, while bit-exact Metal
full/tiled comparisons remain restricted to admitted same-backend paths.

To regenerate small images and complete source/grid/pipeline records, set
`CARTO_GENERALIZATION_OUTPUT_DIR=/tmp/generalization-comparisons` when running the
native-provider test with `CARTO_REQUIRE_GPU=1 CARTO_REQUIRE_TERRAIN_FIXTURES=1`.
The records identify CPU rendering, linear-to-sRGB display transfer and transparent
invalid pixels. A larger support creates a wider transparent true-domain rim;
the images do not infer data outside the fixture. Existing fixture hashes,
licenses and source attribution remain in `../sources.json`.

## Native authoring verification (after a tested app is available)

1. Copy a saved prepared Mattertal terrain package to a disposable QA path. Use
   `carto terrain presets` to inspect the six frozen records, then
   `carto terrain project <copy> preset-builtin <layer-id> swiss-generalization-v1-25000`.
2. Open that copy with the tested native app. In Terrain Settings confirm the
   explicit map scale is 25,000, save the current pipeline as a named project
   preset, and save the document. The new bilateral, Perona–Malik and scale-blend
   variants must survive the typed native adapter; no canvas preview is claimed.
3. Use the existing map-scale control to set 500,000. Undo and Redo that change,
   then Save As to another QA package and reopen it. Compare pipeline parameters,
   IDs, original source metadata/managed hashes and map scale to the saved JSON.
4. Apply the saved project preset and verify source/assets remain unchanged;
   Undo restores the previous pipeline/settings in one history step. Repeat the
   shared CLI application with `classic-generalization-v1-500000` to cover elevation Gaussian.

These are pending native checks, not results. The CLI read-only `terrain run`
accepts `--pipeline <pipeline.json> --map-scale <denominator>`; prepare/grid options
remain required and must match the comparison record. Source-relative radii and
anchors must remain byte-identical between different output sampling densities.
