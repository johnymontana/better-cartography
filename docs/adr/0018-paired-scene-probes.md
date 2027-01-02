# 0018. Keep model and page experiments on one reviewed terrain grid

Status: proposed for development. Revise before a production decision.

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

## Consequences and reconsideration

Retain the CPU implementation as the reference. Defer production selection.
The other candidate is native GPU visibility and tiled shading with the
same coordinates, masks and tie rules. Compare both on named supported Macs
with low-angle overlapping ridges, independent landmarks, missing terrain,
two tilings, GPU loss, memory pressure and Stop at each stage. Check peak
RSS, disk and GPU use, cancellation latency, registration and occlusion.
Repeat after editing the actual shoreline in Studio. Check interrupted
publication and stale data. Require an owner decision on those results.

Budget an additional 3–5 engineering days for the native comparison and
failure matrix, plus 2–3 days for independent recipient and registration
checks assuming working hosts and inputs. Reestimate after measurement.
A full-scale writer will need a measured disk spool or streaming encoder
and bounded source windows. Neither the large-format budget nor the format
contract follows from this trial. A failed comparison keeps the affected
path deferred.
