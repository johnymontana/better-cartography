# 0017. Resolve orthographic terrain before display-list presentation

Status: proposed

Date: 2026-12-31

## Context

An authored scene can be inspected before a page exists. A user picking
through a steep, overlapping ridge needs the original elevation of the visible
surface. The canvas uses Skia on Metal. Inspection and command-line clients
must also work without a GPU.

## Decision

Compile a bounded height lattice into a preview image using a deterministic
CPU reference. Project each vertex once in double precision, relative to the
camera target. Use one NW–SE diagonal per grid cell. Discard cells touching
a gap. At each pixel centre keep the nearest signed depth and its primitive
ID, using the smaller ID for a tie. A pick inverts the same projection and
vertical scale. The depth and ID arrays live with that preview and never
become persistent feature identifiers.

Reuse the existing `ImageItem` in ADR 0002. The compiler keeps its physical
pick data upstream. The display list holds straight RGBA8 with a retained
preview allocation owner. The offscreen Metal path submits that list, waits
for completion and compares readback with the CPU reference. Return the
reference with an explicit warning if Metal is unavailable or the comparison
fails. The main map renderer keeps its own context and caches.

## Alternatives considered

- Extending the IR with 3D triangles would require every writer to define
  depth, visibility, color and fallback semantics before it could replay a
  scene. No document currently exchanges those triangles.
- GPU-only picking would require an extra synchronous readback per query and
  would tie the interpretation of a pick to the active graphics device.

## Consequences

This first path is bounded to 257 samples per axis, 2,048 pixels per image
side, 2,097,152 pixels total and 64 Mi candidate pixel tests. Memory admission
includes the visibility solution and readback. Late requests can be discarded
after the GPU fence. The CPU resolves geometry, while Metal handles image
presentation. A future GPU geometry pass must pass the same visibility and
projection fixtures. Final publication requires its own sampling and quality
contract.
