# 0017. Resolve orthographic terrain before display-list presentation

Status: accepted for the development preview

Date: 2026-12-31

## Context

An authored scene can be inspected before a page exists. A user picking
through a steep, overlapping ridge needs the original elevation of the visible
surface. The canvas uses Skia on Metal. Inspection and command-line clients
must also work without a GPU.

## Decision

Compile a bounded height lattice into a preview image. Keep a deterministic
CPU reference that projects each vertex in double precision relative to the
camera target. Use one NW–SE diagonal per grid cell. Discard cells touching
a gap. At each pixel centre keep the nearest signed depth and its primitive
ID, using the smaller ID for a tie. A pick inverts the same projection and
vertical scale. The depth and ID arrays live with that preview and never
become persistent feature identifiers.

On the development Mac, use Metal compute for interactive visibility,
depth and colour. Split the camera matrix into high and low coefficients.
Retain projected residuals and compensate edge products when rasterizing.
Build a compact index of face IDs for each 16 × 16 pixel tile, in input
order. Count every face test over the whole clipped tile. Refuse excessive
overlap, invalid buffers and ill-conditioned depth. Release transient
buffers after completion, retaining only the pipelines between requests.

Reuse the existing `ImageItem` in ADR 0002. The compiler keeps its physical
pick data upstream. The display list holds straight RGBA8 with a retained
preview allocation owner. The offscreen Metal path submits that list, waits
for completion and compares readback with the resolved pixels. This checks
presentation only. Separate tests compare geometry and picks to the CPU.
On device or precision failure, discard both colour and picks and resolve
the entire frame on CPU with a visible warning. Cancellation invalidates
the request even if the last GPU fence is still draining. The main map
renderer keeps its own context and caches.

## Alternatives considered

- Extending the IR with 3D triangles would require every writer to define
  depth, visibility, color and fallback semantics before it could replay a
  scene. No document currently exchanges those triangles.
- GPU-only picking would require an extra synchronous readback per query and
  would tie the interpretation of a pick to the active graphics device.

## Consequences

This first path is bounded to 257 samples per axis, 2,048 pixels per image
side, 2,097,152 pixels total and 64 Mi candidate pixel tests. Memory admission
includes the visibility solution and readback. Split the retained frame
from temporary storage so the previous frame can remain interactive.
The displayed budget is for the frame and solver. The one-shot Skia cache
(4 MiB) and submission are charged separately. See [ADR 0018](0018-paired-scene-probes.md)
for the CPU publication reference and its sampling limits.
