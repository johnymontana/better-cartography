# Exported shoreline alignment (#313)

`carto-session/src/map_export/shoreline_tests.rs` exercises the actual immutable
map-export capture, preparation, publication, tiled IR rendering and PNG encoding
path. It creates its small managed GeoTIFF and vector table locally; no download
or application interaction is needed.

The declared fixture is EPSG:2056, with a fixed 1 m processing grid and flat valid
elevation. Relative to `(2600000.125, 1200000.375)` metres, the lake rectangle is
`[40,20]–[360,180]` and its square island hole is `[170,70]–[230,130]`. These literal
edges lie on processing-cell boundaries. A hidden vector layer is an explicit
mask dependency; its `keep` filter excludes a second full-extent polygon.

The fixed export extent starts 0.137 m east and 0.281 m north of that origin and
is exactly 400 × 200 m. A 100 × 50 mm page produces 591 × 295, 1181 × 591 and
2362 × 1181 pixels at 150, 300 and 600 DPI. The independently rounded X/Y output
spacings and fractional viewport phase exercise odd/even pixel placement. Source,
processing grid, graph, stored scale 1:4000 and Final quality remain fixed across
all three exports.

The graph clamps a valid shade to zero, flattens it through the vector mask, then
converts shade to opaque neutral color. Thus decoded **linear** color is directly
mask coverage: outside and island are black, lake is white. Two cases run
separately: hard mask, and symmetric Gaussian feather with sigma 8 m / support
24 m. Opaque black/white plateau assertions reject empty output, lost filters,
filled holes or alpha masquerading as coverage.

The oracle decodes standard sRGB independently, interpolates each linear 50%
crossing between adjacent output pixel centres, and compares it to the literal
world edge. Three horizontal transects at y=96/100/104 m and three vertical ones
at x=196/200/204 m stay more than 24 m from corners. All eight edges are checked
on three transects at each DPI in each case: **144 crossing measurements**. Each
absolute displacement is divided by its actual X or Y pixel spacing. The
predeclared maximum is **one output pixel**, without a tolerance fitted to the
observed output. Tests print per-edge maxima for the retained validation log.

The first focused run on the merged export baseline `a98be4e6` passed both tests,
with all 144 crossings and the unchanged one-pixel limit:

| DPI | Hard-mask maximum (output pixels) | Feather-centre maximum (output pixels) |
|---|---:|---:|
| 150 | 0.018481 | 0.066146 |
| 300 | 0.006264 | 0.167234 |
| 600 | 0.011478 | 0.183958 |

These are numerical alignment results, not performance measurements or a native
GUI check. Full current-base PR validation remains a separate gate.

This checks exported shoreline position on the declared grid-aligned fixture.
It does not claim arbitrary subcell vector precision or bound feather width:
the feather's 50% centre is deliberately distinct from its 10–90% transition
width. The existing physical-DPI test covers that width and translucent alpha;
the canvas two-CRS tests and native QGIS record cover their separate alignment
paths. Human cartographic review (#40) and performance qualification (#320) stay
separate.

Run from `engine/` with the workspace feature union:

```sh
CARGO_BUILD_JOBS=2 CARTO_REQUIRE_GPU=1 CARTO_REQUIRE_TERRAIN_FIXTURES=1 \
  cargo test --workspace --lib map_export::shoreline_tests -- --nocapture
```
