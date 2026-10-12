# Independent shading oracles (#31)

The analytical tests in `shading_quality.rs` generate elevation samples from
physical planes in east/north metres. They do not call the production derivative
or shader to construct expected elevations. A plane's known upward normal is
normalized and dotted with an independently constructed light direction; this
checks azimuth orientation, elevation, exaggeration and shadow clipping.

The Mark reference is the four-light, squared-sine weighting described by
[USGS Open-File Report 92-422](https://pubs.usgs.gov/publication/ofr92422).
MarkV1 uses 225°, 270°, 315° and north and clips each directional illumination
before weighting. It is an explicit adaptation: aspect comes from the same Horn
surface and altitude defaults to 45°, whereas the paper used generalized aspect
and 30° lighting (its ARC recipe also used exaggeration 5). Flat terrain has
undefined aspect and receives the direct illumination value. The tests retain literal
independently calculated values as well as rotated-plane comparisons: for
`z = 0.5 east - 0.5 north`, 45° altitude and unit exaggeration, Mark is
0.7216878364870322; equal weighting is 0.823749909102998. They are distinct
algorithms. Historical generalized-aspect preprocessing is not introduced here.

[Official gdaldem documentation](https://gdal.org/en/stable/programs/gdaldem.html)
provides the orientation and missing-edge reference. Diagnostics must use the
same prepared metre grid, Horn differences, explicit scale/exaggeration and
light parameters. Omit `-compute_edges` for strict support; omit `-zero_for_flat`
when checking undefined flat aspect. A byte hillshade reference has quantization
and is not evidence for floating-point CPU/Metal parity.

The following tolerances implement issue #31's default 1e-4 CPU/GPU parity
gate. The angular gate was tightened from the initial 1e-3 draft to match that
requirement before publication:

- Pure exact-plane derivatives/cardinal bearings: 1e-10 degrees or tighter;
  normal-dot lighting and literal Mark arithmetic: 1e-12.
- Rotated analytical planes account for their admitted Float32 elevation
  samples with a 1e-7 normalized shade tolerance.
- CPU full/tiled/reverse/cache comparisons and actual Metal full/tiled
  comparisons: identical valid/filled masks and bit-identical values for valid
  samples within the same backend.
- Actual Metal versus CPU: exact masks, at most 1e-4 normalized shade error,
  and at most 1e-4 degree error for the ordinary-gradient test surface.
  Aspect uses circular distance across north. These fixtures do not establish
  a universal bearing bound at arbitrarily small gradients.
- Subnormal elevation is outside V1 Metal admission: RequireMetal must fail;
  Auto must return the defined CPU result and report the fallback, without
  turning nonflat aspect into a flat/missing cell.

Missing-neighbor tests cover each of the nine stencil positions, finite invalid
payloads, zero/negative valid heights, the outer boundary, synthesized-support
provenance and the distinct legacy substitution behavior. Combine tests use an
analytical 0.65 weighted result, repeated references, invalid positive-weight
branches, zero-weight exclusions and a positive weight too small for Float32
so mask semantics cannot be decided by rounded GPU weights.

Tests print actual Metal comparison counts and maxima when executed. No run or
GPU/real-data acceptance is implied by this reference-method note. The separate
Alps and non-Alpine fixture runs remain required; mathematical tests and GDAL
references do not replace native composition or cartographer review.

## Pinned native diagnostic

`testdata/terrain/shading-reference/generate.py` generates a 17×13 Float32
EPSG:2056 metre grid at 10-metre spacing: an analytical ridge, a constant patch,
negative valid elevation and a three-cell nodata hole. It then invokes **GDAL
3.13.1** with explicit Horn, scale=1, z=1, altitude=45°, classic azimuth=315°,
and strict support (no `-compute_edges` or `-zero_for_flat`). No source download
is used. Run from any directory with this pinned GDAL on PATH:

```sh
python3 testdata/terrain/shading-reference/generate.py
```

The committed `reference.json` records every exact command, GDAL version,
Float32 input bytes/VRT SHA-256, four uncompressed TIFF output SHA-256 hashes,
and all native decoded output samples. Temporary binary artifacts are removed;
the recipe recreates them. The fixture is repository-authored under Apache-2.0.
The commands were actually executed on 2026-10-11; Rust acceptance requires its
separate test run, never merely successful fixture generation.

The offline test verifies the input hash and compares classic hillshade, slope
and aspect masks/values against this committed native output. Byte hillshade is decoded as
`(sample − 1) / 254`, with zero reserved for nodata, using a separate one-byte
quantization tolerance of `1/254 + 1e-7`. Slope/aspect retain the 1e-4-degree gate
and circular bearing comparison. This diagnostic does not relax the independent
1e-4 floating-point shade comparison and does not compare unlike edge policies.


### GDAL multidirectional is a distinct angular diagnostic

The original [USGS report PDF](https://pubs.usgs.gov/of/1992/of92-422/of92-422.pdf)
was inspected directly; SHA-256:
`bcb344cd1ed0b0f0c4c2519a3bbd29f0169a4fc12a26cb3d0fad97bbf4d1156f`.
Pages 1–2 specify four `sin²(aspect − azimuth)` weights normalized by 2, and
page 2 supplies the ARC GRID recipe. Aspect follows the downhill compass
convention, clockwise from grid north, also documented by
[Esri's aspect method](https://help.arcgis.com/en/arcgisdesktop/10.0/help/00q9/00q900000023000000.htm).

The inspected [GDAL 3.13.1 source](https://github.com/OSGeo/gdal/blob/v3.13.1/apps/gdaldem_lib.cpp#L1164)
uses a different angular convention in its multidirectional algebra. For physical
east/north derivatives `p,q`, its gradient variables are `x=-8p, y=8q`, and its
270° weight is `x²/(x²+y²)`. In downhill compass aspect this equals
`cos²(aspect−270°)`, not the declared MarkV1 `sin²(aspect−270°)`; the other
three weights have the same complementary relationship. Therefore the stored
`outputs.mark` record names the **GDAL command output**, not a MarkV1 oracle.

The test independently derives Horn gradients from the literal fixture samples,
uses geometric normal/light products and **cos²** weights, and checks that
against GDAL's bytes under the separate quantization gate. It checks matching
strict masks and deliberately asserts the algorithm difference at sample 18:
MarkV1 is `0.7072267532348633`, while GDAL writes byte 237 (decoded
`0.9291338582677166`). The paper-derived sin² analytical tests and all floating
CPU/Metal parity gates remain unchanged. No GDAL/MarkV1 value parity is claimed.
