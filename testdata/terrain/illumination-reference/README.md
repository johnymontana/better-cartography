# Local illumination and sky-view reference (#312)

These version-1 pipeline JSON files store candidate comparison settings, not
visual or performance approval. `classic.json` is the unchanged Horn/Lambert
baseline. `local.json` uses the named local quadratic-curvature approximation:
90 m radius, 0.001/m curvature confidence scale, 315° azimuth, 45° altitude,
z-factor 1, +30° maximum turn and strength 1. This is not a reproduction of
Brassel's algorithm. `sky.json` stores a 300 m horizon radius and separate
Preview (8 directions, 60 m spacing) and Final (32 directions, 30 m spacing)
schedules. Both qualities integrate the vertical solid angle analytically;
there is no unstated elevation-angle sample count or DPI-dependent radius.
The final radial sample is exactly the stored radius.

`carto-data/tests/terrain_illumination.rs` consumes the exact local and sky JSONs
on these checksum-pinned source windows from `sources.json`:

| Source | SHA-256 | Processing CRS | Grid center (east, north), m |
| --- | --- | --- | --- |
| Mattertal | `0ee8f04da39053d213332b5f4762e4ac319069af7690c790e768f7d03c94a27e` | EPSG:2056 | 2610231.6749807, 1112622.39397941 |
| Somme | `543227ec9bfdd0706d1162f3c7c6b462399cc57434be57f14d2b14c10e8c5e24` | EPSG:32631 | 400516.64057758, 5559449.833407 |

The fixed grid is 97×91 cells at 30 m. Each node is tested in both qualities,
with whole-window and reversed 31/64/127-cell partitions. CPU partitions must
match exactly. GPU partitions must match exactly where both executions used
Metal; a whole-window numerical refusal may coexist with an admitted smaller
window, so a mixed-producer comparison retains the fixed 1e-4 tolerance.
Validity and filled provenance must match exactly, including strict global
edges. There is no void filling in these recipes. Inputs must remain unchanged
and every job memory lease must be released.

The Mattertal recipes require actual Metal, with no fallback. Somme may contain
very small finite elevations that exceed the existing native physical-height or
integer-conditioning domain. Its test accepts only named numerical admission
reasons, requires an explicit RequireMetal refusal, and verifies that Auto
reports that same reason and returns the exact CPU result. Allocation, provider,
command, cancellation or unknown failures are not accepted as a precision limit.
Such a fallback is reported as CPU coverage, never counted as GPU parity.
The synthetic actual-device suite separately covers admitted flat/coastal-like
surfaces and independent plane/ridge/annulus equations. CPU/GPU agreement on a
real DEM is a parity check rather than an independent numerical oracle.

```sh
python3 testdata/terrain/fetch.py --verify all
cd engine
CARGO_BUILD_JOBS=2 CARTO_REQUIRE_GPU=1 CARTO_REQUIRE_TERRAIN_FIXTURES=1 \
  cargo test --workspace --test terrain_illumination -- --nocapture
```

The test logs actual producer counts, explicit fallback reasons, exact settings,
source hashes, tracked peak terrain bytes, and maximum CPU/Metal error with
separate interior/seam/outer-edge counts. This does not measure whole-process
RSS or runtime budgets. Missing fixtures/device may skip in routine environments;
the two required flags make either omission fail acceptance.

Set `CARTO_ILLUMINATION_OUTPUT_DIR=/tmp/illumination-comparisons` for the same
required test run to write the baseline and both quality outputs as small CPU
comparison PNGs. Each file is visibly named `preview` or `final`, with a JSON
record containing its exact grid/pipeline, input and output hashes, quality,
backend, display transfer and actual parity/fallback evidence. Invalid pixels
are transparent black. This option is not a golden-image oracle and does not
satisfy native preview labeling or Final-only export acceptance.

The first integrated run on `89320a3` passed both pinned tests with actual Metal
for every Local/Sky × Preview/Final case: each case covered 18 whole/partition
windows, with zero CPU fallbacks. Mattertal's largest normalized error was
2.3841858e-7 (Local); Somme's was 1.7881393e-7 (Local). Sky errors were at most
5.9604645e-8 and 1.1920929e-7 respectively. The fixed gate stayed 1e-4. Tracked
terrain allocation peaks were at most 978,220 bytes for this small fixed window;
this is not whole-process RSS or a large-window performance result. Ten CPU
comparison PNGs and matching JSON records were generated and inspected for
nonblank output and intentional strict-support rims. No cartographic quality
approval follows from that inspection.

[Retained integrated evidence](../local-illumination/README.md) records the ten
comparison images/settings, actual Final schedule discriminator, native Preview
observations and exact build provenance. Those downstream observations remain
separate from this numerical fixture; the report records the accepted preview
correction and each run's actual CPU/Metal backend. Radius/ray timing is
limited to the accepted small-fixture foundation measurements. The governing
numerical and resource contract is in ADR 0009's local illumination section.
