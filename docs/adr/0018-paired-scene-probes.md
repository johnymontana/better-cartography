# 0018. Keep model and page experiments on one reviewed terrain grid

Status: owner chose revision for development. Production selection remains open.

Date: 2026-12-31

## Context

A single shoreline edit must update a relightable model and a guidebook
plate without moving the camera or retessellating the ground. A 12 × 8 inch
plate at 300 ppi already exceeds a preview's pixel limit. A camera's visible
rectangle is insufficient to describe the geometry included in a model.

## Proposed decision

Keep one immutable, clipped grid for the two private products. Use the
[orthographic depth reference](0017-scene-preview-projection.md) for the
plate. Carry projected coordinates and camera parameters in double precision.
Subtract the horizontal grid centre before rounding positions to float32 for
glTF. Store the inverse origin privately. One model unit is one metre, with
X east, Y up and Z south. Leave model heights at 1×. Apply the reviewed
height factor and pivot to the proof camera alone. Refuse conversion error
above 1 cm. This limit covers numeric conversion only. Vertical datum,
projection scale distortion and the source survey retain their own uncertainty.

Keep the same NW–SE diagonal in both products. Omit cells touching a gap,
pack only referenced vertices, and place UVs at texel centres. Use one
replaceable unshaded base color with water baked into it. Never export the
source table, path, database, field names, private receipt or an editable
shoreline in the model. The complete reviewed clip, including areas outside
the camera, must be explicitly cleared. Refuse unknown rights and unsupported
required layers.

Project into a single virtual film. Use global pixel centres for coverage,
depth ties and inverse picks. Translate only integer storage offsets. Encode
one 256-row band at a time in 900-column tiles. Tile-local reprojection
changed the winning triangle on a shared edge in an odd-sized plate.
Per-pixel comparisons cover that failure including invalid cells, oblique
angles and the final partial band.

The host chooses a fresh destination. The build owns job and process memory
reservations through staging. The encoder receives no destination or session.
Reserve 112 MiB for the pair plus the separate receipt and surface reservations.
Keep encoded buffers in memory at this scale. A sibling staging directory
owns the only candidate files. Its lease supports interruption cleanup.
Recheck cancellation, revision, layer fingerprints, approvals and source
generations before admitting a single exclusive publish. Stop after admission
cannot revoke that effect. Never edit a prior delivery or a Blender file.

## Feasibility and limits

The pinned [Tetons fixture](../qa/tetons-fixture/README.md) exercised a
169 × 232 grid at 240 m spacing. A simulated 170 m buffer on Jenny Lake
changed 26 mask texels. The standalone Linux CPU experiment gave the same
model topology, positions and UVs, changed 7,689 pixels of the 3,600 × 2,400
plate and kept its coverage fixed. Alternate 823 × 239 tiling reproduced
both files exactly. Blender 4.3.2 measured a 1,200 m control in both passes.
The 12,675 CPU inverse controls were within 0.25 px. They do not establish
agreement with a GPU or an independent ground survey.

The complete two-pass kernel and file I/O took 2.76–3.06 s over three warm
runs on a shared AMD EPYC 9V74 VM. Peak process RSS was 16.15 MiB. These
figures exclude Studio, dataset preparation, journal work and Blender.
The experiment sampled every eighth source cell, using a fixture-specific
color ramp and the reference shader. The integrated worker uses the approved
scene colors. Up to 257 samples per axis can prove registration but cannot
establish publication detail. The private PNG contains no type, leaders or
print profile. The GLB contains no camera or editable vector objects.

## Native comparison

The 2026-12-31 development trial used an Apple M4 Max with 64 GiB,
macOS 27.3.1, Xcode 27.3, GDAL 3.13.3 and the audited PROJ 9.8.1.
The Studio reference used the bundled Relief and Lakes, Alpine with baked
shading, and Guide west at 270° heading, 25° depression and 59 km width.
The camera targeted (520185, 4838715, 3005) m with a 3005 m pivot.
One static operation covering the inverse clip and its one-cell margin
keeps overlapping regional projection grids reproducible. A missing
required grid still blocks the mask.

The original and a newly verified local fork produced identical model
and proof bytes. Moving vertex 46 of Jenny Lake (GNIS 01590084) to
(−110.72066°, 43.765085°) was a synthetic edit. It changed four composite
texels and 604 proof pixels. Camera, alpha, indices, positions and UVs
stayed fixed. The previous approval failed. Only a verified local polygon
fork may be baked after explicit review of both source and edits. An old
fork without an origin binding, a catalog source, or a copy that has
incorporated refresh decisions needs separate review. Content digests
detect inconsistent inputs. They cannot establish legal ownership.

Blender 5.3.1 imported 38,639 vertices and 76,482 triangles at 1×.
Five horizontal intervals measured exactly 1,200 m. The first hit matched
all 211 sampled proof rays within 0.032 m and maximum registration error
was 0.000235 px after accounting for the 2× proof. The material responded
to a rotated Sun. Replacing only its composite color preserved the mesh,
UVs, camera and light. Normals came from the winding. The model still
needs a separate water channel and a publication-resolution surface.

The independent Metal experiment reads the delivered GLB and casts
double-precision reference rays, including 16 controls with more than
one depth. Both tile sizes picked the correct face at all 211 controls.
Fixed-function rasterization differed from the CPU on three silhouette
pixels and by up to 0.1121 m in depth. Keep this failed comparison
visible. The compute variant splits the camera coefficients into high
and low parts, evaluates edges relative to global pixel centres and
retains the first face at equal depth. With both tile sizes it matched
all 8,640,000 coverage decisions, with less than 0.002 m depth error and
0.00014 px vertex error. This tests geometry and visibility only.
Preview presentation, final shading and end-to-end GPU publication are
separate workloads.

In a standalone 1920 × 1080 orbit, the compute trial reused the pipelines
and scene buffers. It rebuilt conservative CPU bins and waited for the
last GPU fence on every frame. The first frame took 197 ms including
loading the probe. Over 30 s the wall p50/p95 was 5.18/5.97 ms and GPU
p50/p95 was 2.36/2.94 ms. Explicit buffers peaked at 19,922,944 bytes.
All 576 independent rays at four cardinal headings matched the winning
face or background. These times exclude shading, anchors, UI, inference
and presentation. They cannot qualify Studio frame time.

Studio's 960 × 640 debug preview on this host took 1.512 s median and
1.534 s p95 for ten warm reads plus renders. A sequential 30 s orbit
over the loaded surface returned 198 frames at 152 ms median and 158 ms
p95, above the proposed 33 ms goal. This measures model requests through
image creation. It excludes input latency, compositing and display refresh.
The original, fork and revision took 2.797–2.808 s each to prepare.
The peak per-job reservation was 122,746,716 bytes. The test process
reached 845 MiB sampled RSS, including two documents and preview work.
Stopping during mesh and proof preparation returned the worker within
2 ms in each trial and left no destination. A 64 MiB job limit refused
writer admission, released the surface and permitted a smaller retry.
These checks do not simulate machine-wide exhaustion.

The revised Studio debug build uses Metal compute for the preview. One
initial run fell back to the CPU for all 72 HD frames. The old frame
pinned transient memory and the offscreen context requested a full map
cache. The revised grants separate temporary work and limit that context
to a single-use cache. The Swift bridge copies a contiguous byte sequence.

In a repeat on the same M4 Max, all 1,943 standard and 1,041 HD requests
used Metal during two 30 s orbits. The 960 × 640 p50/p95 was 15.39/17.56 ms.
At 1920 × 1080 with four enabled Towns markers it was 28.77/31.50 ms,
including image creation and a centre pick. The renderer alone measured
21.20/23.64 ms at HD. The ten warm reads plus standard renders measured
1.377/1.429 s. The app sampled up to 859 MiB RSS. HD frame and solver
admission reached 125,092,608 bytes before separate presentation grants.
These are sequential requests through the Studio model without an
inference workload. They exclude compositing and display latency. The ordinary viewport
still requests 960 × 640. Both versions of the model and proof matched
the previous CPU publication bytes. A separate hidden map draw exhausted
its admission during a proof, prompting a guard on hidden canvases.

After that fix the same 30 s runs used Metal for all 1,990 standard
requests (14.99/16.34 ms) and 1,054 HD requests (28.42/30.19 ms).
The HD renderer alone took 20.83/22.38 ms. Ten warm reads and renders
measured 1.459/1.576 s. Sampled app RSS reached 923 MiB. The hidden map
failure did not recur. Returning to the map restored its vector layers.
The original and both revised test pairs matched all six previous files
byte for byte. All 604 changed proof pixels still matched the four changed
texture samples on visible faces. This supports proceeding to bounded
model geometry and linked terrain frames on this Mac. Large mosaics,
full native presentation and inference contention remain separate checks.

Reproduce the private journey with `scripts/studio-ui-smoke.sh --measure-scenes`
after preparing the sample and bindings with the audited runtime.
Use the resulting Before and After folders with
[`scene-metal`](../../scripts/scene-metal/main.swift) and the
[Blender check](../../scripts/check-scene-probe-blender.py).
Keep projects, output folders and the recipient file private.

## Consequences and reconsideration

**Owner decision on 2026-12-31 — revise.** Develop the preview with Metal
compute and retain the CPU reference. Keep the fixed-function path out of
production until it meets the same depth and coverage checks. Retain the
banded double-precision CPU plate as the publication reference. Allow
3–5 engineering days for a
streaming writer feasibility trial at publication detail. These estimates
exclude the production formats, print qualification and practitioner study.

Keep the 112 MiB reservation and private staging for this bounded pair.
For large pages, measure source windows and stream bands to a job-owned
spool. Charge temporary disk space before writing, preserve one exclusive
commit, and retire GPU resources after the last fence. Require recovery
after interruption and repeat the pressure, stale-input and Stop tests.

**Scope update on 2026-12-31.** The owner selected this M4 Max as the
sole validation machine for the scenes milestone. Omit the planned M2
Air 16 GB and 24 GB runs. Neither was tested. These results apply to this
host alone. Keep cold and warm measurements, four-anchor HD navigation,
inference contention, native presentation, peak memory, disk and recovery
in the quality plan. Release qualification outside this milestone is unchanged.
