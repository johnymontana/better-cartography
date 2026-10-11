# Terrain regression fixtures

This is the reusable test foundation for M2 (#310), independent of production
terrain schema/kernel versions. It does not implement DEM import, filtering,
hillshade, contours, a GPU runner, or ML training. The primary oracles are
mathematical surfaces and explicit validity/georeferencing assertions in
`carto_testkit::terrain`.

## Offline synthetic suite

```sh
(cd engine && cargo test -p carto-testkit terrain)
python3 -m unittest discover -s scripts/tests -p test_terrain_fixtures.py -v
```

Both commands work without a GPU, downloaded data or network. The Rust tests also
run in `cargo test --workspace`; the Python tests run in the existing CI helper
test discovery. There are no external-data skips in this self-test suite.

`fixture(FixtureId)` generates a 17×13 row-major source. `raw` has the declared
band encoding and nodata sentinel; `metres` is the independently evaluated
physical surface, with separate `valid` bits. Invalid physical values are NaN,
but their numeric payload is never compared. Finite negative and zero heights
are valid. Expected metres are evaluated before raw unit/scale encoding, rather
than obtained by the conversion under test.

Each fixture records CRS, six-term pixel-corner affine, units, band scale/offset,
vertical reference, and provenance. Unless noted otherwise, the synthetic CRS
is EPSG:2056, cells are 10 m square north-up, and the top-left corner is
(2,599,915, 1,200,065). Surface coordinates below are offsets in east/north metres
from (2,600,000, 1,200,000); sample centres add half a pixel in both affine axes.
These surfaces use a synthetic local vertical zero, with no implied geodetic
vertical transformation. They are generated from fixed equations, with no
randomness or IO; cross-platform numerical checks must state tolerances.

| Stable fixture ID | Surface / special contract | Primary uses |
|---|---|---|
| `flat` | z=100 m | zero gradient, flat-plane shading |
| `inclined-nw` | z=100+0.5x−0.5y | plane facing light at 315° |
| `inclined-se` | z=100−0.5x+0.5y | plane facing away from light at 315° |
| `cone` | z=100+max(80−hypot(x,y),0) | radial detail, peak preservation |
| `ridge` | z=100+max(60−abs(x),0) | sharp ridge preservation |
| `bowl` | z=0.01(x²+y²) | closed contour levels, smoothing |
| `saddle` | z=0.01(x²−y²) | contour saddle ambiguity |
| `coastline` | z=0.25x | negative/zero/positive values, no sea clamping |
| `nodata-hole` | z=100+0.5x−0.25y; columns 6–9, rows 4–7 invalid | internal validity/filling policy |
| `all-nodata` | every cell invalid | empty-result handling |
| `sharp-step` | z=−100 when x<0, otherwise 900 | cubic overshoot and range excursions |
| `nodata-stripe` | same step; column 8 invalid | nodata-edge interpolation without clamping |
| `non-square-pixels` | z=100+0.5x−0.25y; 10×20 m cells, corner y=1,200,130 | spacing assumptions |
| `rotated-pixels` | same plane; affine basis (8,6),(6,−8) | rotated affine / pixel centres |
| `feet` | same plane encoded in international feet (0.3048 m) | unit conversion |
| `scale-offset` | same plane; raw scale 0.5, offset −20 m | band encoding order |
| `mosaic-left`, `mosaic-right`, `mosaic-full` | 8×7 + 8×7 cells; z=20+0.5x+0.25y relative to mosaic corner | full/tiled seam equivalence |

Use `adjacent_mosaic()` for the last three records. It starts at
(2,600,000, 1,200,000), with the common boundary 80 m east of that corner.

## Downstream issue use

- **#29 import:** feet, scale-offset, non-square/rotated pixels, coastline,
  nodata-hole/all-nodata and adjacent mosaics establish units, validity and grid
  alignment; both real windows exercise genuine geographic source metadata.
- **#30 executor:** every synthetic fixture supports full/tiled and CPU/Metal
  comparisons, with nodata and irregular dimensions stressing halos and edges.
- **#31 shading / #312 illumination:** flat and inclined planes supply closed-form
  normals and light values; cone, ridge, bowl and saddle exercise changing relief.
- **#32 generalization:** cone/ridge/bowl/saddle and sharp-step/nodata-stripe expose
  preservation, smoothing and interpolation excursions; both real windows add
  Alps versus non-Alpine behavior without changing expected physical units.
- **#33 tone/blend / #314 tint:** flat/inclined ranges and coastline establish
  consistent scalar handling, including valid negative/zero elevations.
- **#34 contours / #316 classes:** plane, bowl, saddle and adjacent mosaics provide
  analytical level sets, closed-ring and seam assertions; nodata-hole/all-nodata
  exercise missing-region handling.
- **#35 scene, #36 inspector, #40 integrated acceptance**, plus #313 masks,
  #315 export, #317 retouch, #318 refresh and #320 qualification: real Alps/coast
  windows and georeferenced synthetic mosaics provide repeatable user workflows,
  save/reopen and alignment inputs. These fixtures do not replace native or human
  acceptance evidence.
- **Optional #37–#39 / #319 research:** synthetic surfaces can check preprocessing
  and metadata plumbing if that track is elected. These two real recipes are not
  a training corpus, licensed manual relief targets or blind-review approval.

## Harness contracts and independent expectations

- `window` returns invalid halo cells outside the source. It never chooses a
  clamping, mirroring, filling or edge-derivative policy for the algorithm.
  `stitch` requires complete, exactly-once coverage of nonoverlapping interiors.
- `compare` reports interior, tile seams and outer edges separately. Outer cells
  take precedence; seam radius 1 covers both pixels adjacent to an internal
  boundary. It reports validity mismatches, compared/invalid counts, maximum
  absolute/relative error and RMSE. A pair passes when
  `abs(a-b) <= absolute + relative * max(abs(a),abs(b))`. CPU/GPU checks use the
  same helper and must choose tolerances appropriate to physical/output units.
  All-nodata equality is valid, but `compared=0` is not numerical parity evidence.
- `same_grid` independently checks all six affine terms and the expected CRS.
  It intentionally requires the same canonical CRS string, not loose aliases.
- `plane_shade` computes `max(0, n·l)` for the unit normal to `z=ax+by+c`.
  Light azimuth is clockwise from grid north and altitude above the horizon.
  For 315°/45°, flat, NW-facing and SE-facing values are respectively
  0.7071067811865476, 0.9855985596534887 and 0.1691019787257627. Compare interior
  cells; this equation does not specify kernel edge padding or multidirectional
  shading weights. Only display shade is clamped; physical elevation is not.
- `contours_on_surface` checks vertices against a supplied analytical level set,
  with finite/nondegenerate segments. `paired_seam_endpoints` requires exactly
  the expected crossing count and a unique same-level/position partner departing
  on the opposite side. It rejects same-side duplicate fragments, gaps, branches
  and seam-tangent/ambiguous departures. It is for open fragments at a vertical
  seam; rings crossing that seam need a different oracle.
- `closed_rings` checks ring count, finite vertices, closure and three distinct
  vertices. It does **not** prove non-self-intersection, winding, containment or
  general topological equivalence. Downstream contour tests must add those
  assertions when their acceptance requires them.

Self-tests inject numerical seam/outer/interior errors, changed validity,
feet-as-metres and scale/offset mistakes, missing/duplicate tiles, half-pixel and
CRS shifts, moved contour crossings, same-side duplicates and open rings. An
algorithm cannot pass by subtracting NaNs, hiding a local defect in a global
average, or silently repairing the output before checking it.

## Opt-in real DEM windows

[sources.json](sources.json) pins two genuine open Copernicus GLO-30 **DSM**
sources from the public AWS 2021 release. Buildings and vegetation are included;
these are not bare-earth DTMs and are not evidence that an ML training source is
approved. Heights are metres relative to EGM2008, preserved without a vertical
transformation. Zero remains valid; the source declares no nodata sentinel.

| ID | Pixel-edge AOI, west/south/east/north degrees | Source bytes / extracted cells | Reference grid |
|---|---|---|---|
| `alps-mattertal` | 7.4998611111, 46.0940277778, 7.6420833333, 46.2362500000 | 41,776,750 / 512×512 | EPSG:2056, 30 m |
| `coast-somme` | 1.4997916667, 50.1079166667, 1.7131250000, 50.2501388889 | 14,742,990 / 512×512 | EPSG:32631, 30 m |

The manifest records exact URLs, source dimensions/affines, source and cropped
SHA-256/byte sizes, integer source windows, target extent/dimensions, release,
license review date/basis and attribution. Acquisition is capped at 50 MiB per
source (about 54 MiB total). It fetches each small complete source once, verifies
its hash, then extracts a 512×512 window **without resampling**. Generated data
and references go under ignored `testdata/downloads/terrain/`.

```sh
# List metadata only. No network.
python3 testdata/terrain/fetch.py
# Explicit network opt-in; needs GDAL 3.13.1 for byte-pinned cropping.
python3 testdata/terrain/fetch.py --fetch all
# Required acceptance preflight: missing/changed inputs FAIL, never skip.
python3 testdata/terrain/fetch.py --verify all
# Optional offline diagnostic references; GDAL 3.13.1 and PROJ 9.8.1.
python3 testdata/terrain/fetch.py --references all
```

Use IDs instead of `all` for a bounded single-region run, or `--root PATH` for
another ignored/local directory. Existing mismatched files fail rather than
being replaced; inspect/remove them explicitly before retrying. Interrupted,
oversized or checksum-mismatched downloads never publish a source. References
also refuse to overwrite an existing reference directory.

The public sources require no account/token. The [AWS registry](https://registry.opendata.aws/copernicus-dem/)
identifies the release; [Copernicus product documentation](https://dataspace.copernicus.eu/explore-data/data-collections/copernicus-contributing-missions/collections-description/COP-DEM)
and the [GLO-30 Public license](https://documentation.dataspace.copernicus.eu/APIs/SentinelHub/Data/DEM/resources/license/License-COPDEM-30.pdf)
provide the provenance/licensing basis. Preserve the following attribution with
source/adapted products and review any additional distribution/training use:

> produced using Copernicus WorldDEM-30 © DLR e.V. 2010-2014 and © Airbus Defence and Space GmbH 2014-2018 provided under COPERNICUS by the European Union and ESA; all rights reserved

No restricted swisstopo demonstration ZIP is used. Synthetic fixtures are the
project contributors' Apache-2.0 test code; no external data bytes are committed.

## Reference semantics and acceptance evidence

The executable recipe captures complete commands, GDAL build/PROJ runtime
versions, georeferencing metadata and output hashes in `reference.json`. It uses
fixed target extent/dimensions, Float32 metres, cubic `gdalwarp`, `-et 0`,
`-ovr NONE`, 64 MiB warp memory, one worker, disabled PROJ network and NaN output
nodata. The source crop uses `gdal_translate -srcwin`, without resampling.
Hillshade diagnostics use Horn, one 315°/45° light, z/scale 1, default invalid
edges; contour diagnostics use 100 m intervals, zero offset and an elevation
attribute. No multidirectional weighting, filling or normalization is inferred.

GDAL warp and RasterIO/`gdal_translate` cubic have different nodata-edge semantics;
do not use one as the oracle for the other. Even exact transforms can have
chunk-dependent scale behavior; a GDAL diagnostic image is not a tiled-kernel
parity assertion. See official [gdalwarp](https://gdal.org/en/stable/programs/gdalwarp.html)
and [gdal_translate](https://gdal.org/en/stable/programs/gdal_translate.html) references.
The analytical equations above are primary; GDAL references only supplement
checks whose algorithms, edges, light conventions, grids and validity match.
Do not update fixture hashes to make a changed dependency silently pass.

Routine CI runs the small offline self-tests. Each required M2 algorithm's
acceptance run must first pass `--verify all`, then run its own real-window tests
and GPU parity with `CARTO_REQUIRE_GPU=1` on a Metal-capable Mac. A missing fixture,
missing device or printed skip cannot count as that required acceptance result.
Record the algorithm command/commit, fixture IDs/hashes, device, tolerances and
separate interior/seam/outer counts. This issue provides the harness and inputs;
feature-specific GPU, performance, cartographer/Eduard and QGIS acceptance
remain with their M2 issues.
