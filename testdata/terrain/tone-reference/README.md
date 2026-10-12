# Tone and composition fixture (#33)

`pipeline.json` is a durable, editable version-1 graph. It combines independent
Horn and Mark shades, applies elevation-based aerial perspective, a piecewise
linear curve, levels, clamp, blur and unsharp, then composites explicit color
branches with Overlay. It contains parameters and references, never cached pixels.
The numerical equations and parameter domains are in
[ADR 0009](../../../docs/adr/0009-versioned-terrain-contracts.md).

The source-independent test uses this exact JSON on a 73×61 analytical mountain
surface with a NaN hole and filled provenance. It verifies serialization, original
source bits, CPU full/reverse 11/23-cell tiles, warm-cache output, and Auto CPU/Metal
full/reverse 17-cell tiles. Amplifying transfers require CPU ancestor preparation;
the final admitted kernel can still run on Metal. `nonamplifying-pipeline.json`
uses bounded-gain curves/levels, zero unsharp amount and Normal blending from
explicit shade-to-color inputs to test complete RequireMetal graphs. Direct
native tests cover nonzero unsharp and all four blend modes on canonical inputs,
including partially transparent colors,
invalid inputs, invalid masks, transparent valid coverage, alpha-zero, filled
contributors, narrow curve intervals and a persisted 0.2 level endpoint with
gamma 10. Independent literals cover the transfer/blend equations and a 3×3
Gaussian impulse; CPU/GPU agreement alone is not the numerical oracle.

```sh
cd engine
CARTO_REQUIRE_GPU=1 cargo test -p carto-terrain --lib
CARTO_REQUIRE_GPU=1 cargo test -p carto-terrain --test tone_quality
```

The native-provider integration additionally runs both graphs on the pinned
Mattertal and Somme windows at 30 m, with 129×131 output cells. It compares
CPU/Metal color to an absolute tolerance of 1e-4, exact validity/filled masks,
and exact same-backend full/tiled output for reverse 31/64/127-cell partitions. The log
separates interior, seam and outer-edge counts/errors. Bounds include strict
global-edge/nodata support; missing top relief preserves valid lower color.

```sh
python3 testdata/terrain/fetch.py --verify all
cd engine
CARTO_REQUIRE_GPU=1 CARTO_REQUIRE_TERRAIN_FIXTURES=1 \
  cargo test --workspace --test terrain_tone -- --nocapture
```

Routine CI may skip absent downloaded fixtures; required local acceptance uses
both environment flags and the checksum preflight above. A skip cannot establish
acceptance. Source hashes and provenance remain those in `sources.json` one
directory up. This checks float color from the engine; canvas/export rendering
and the two-cartographer comparison remain later M2 gates.
