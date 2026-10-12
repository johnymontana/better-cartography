# 0012. Immutable georeferenced terrain strokes

Status: proposed; source implementation in progress, qualification pending
Date: 2026-10-12

## Context

Issue #317 extends PLAN §4.2 with local shade correction and painted masks. Edits
must survive zoom, save, source refresh and cache deletion without modifying the
DEM or the physical input of contours/class polygons. A display-sized bitmap or
one brush stamp per pointer event cannot meet that contract.

## Decision

Terrain document version 3 separates `source_managed_files` from the complete
`managed_files` package inventory, and adds a bounded retouch registry. Versions
1–2 migrate their entire old inventory to the physical role. Their files remain
unchanged. Version 3 fields cannot be hidden inside a version 1–2 document.
Physical derived-vector lineage and elevation preparation consume only the
physical inventory. Package/history snapshots retain the complete union.

Each artwork layer names an exact `ProcessingGrid`, a stable ID, Shade or Mask,
an enabled flag, and an optional content-addressed manifest. Empty artwork has
no files. The manifest orders immutable binary stroke chunks; records contain
version, brush mode, radius in metres, hardness/strength in [0,1], and signed
absolute edit-grid coordinates in units of 1/1024 cell. Quantization rounds half
ties away from zero. Consecutive duplicates and exact collinear intermediate
points are removed; corners, reversals and order are retained. This is the
durable source. Raster tiles are disposable caches.

For each cell, sixteen fixed subcell centres lie at odd eighths in each axis.
At each centre, coverage uses the minimum distance to the continuous polyline
(a disk for a one-point stroke). Distances at or beyond radius have zero weight;
inside hardness × radius weight is one. The transition is `1-smoothstep(t)`.
The sixteen weights are averaged and multiplied by strength once per stroke,
not once per segment or pointer event. All arithmetic is deterministic CPU f64
until the output f32 conversion. Segment endpoints have canonical orientation.

Shade artwork stores affine coefficients D,B, initially zero. Lighten updates
`D += w*(1-D); B += w*(1-B)`. Darken updates `D += w*(1-D); B *= 1-w`.
Erase-shade multiplies both by `1-w`. Output is `(1-D)*shade+B`, preserving shade
validity and filled provenance. The invariant is `0 ≤ B ≤ D ≤ 1`. A painted mask
starts at zero; paint updates `m += w*(1-m)`, erase `m *= 1-w`. Mask cells are
valid throughout the fixed processing grid, including DEM nodata, and never
claim filled-elevation provenance. Outside-grid support is invalid/zero.

`RetouchShadeV1` consumes scalar shade; `PaintedMaskV1` provides a mask. Disabling
artwork gives exact shade passthrough or valid zero mask while retaining all
assets. Reset is an undoable replacement by empty artwork. Temporary comparison
bypasses artwork without editing the project. Source-bound artwork cannot be
silently copied into an ordinary reusable preset; applying a preset retains
the document's artwork registry and leases.

## Bounds and publication

Version 1 admits at most 64 artwork layers per document, 4096 strokes and 262144
points per artwork, 8192 points per stroke, a 4 MiB manifest, and 16 MiB total
encoded artwork. Coordinates are bounded to ±2^50 ticks. Buffers and retained
metadata require admission before allocation. The worker has an explicit
distance-test work limit; it fails rather than changing resolution, spacing or
coverage. It polls cancellation while reading, normalizing and rasterizing.
The initial allowance is 256 million subcell-to-segment distance tests. A whole
export shares one counter across all terrain layers, output tiles and retries;
opening another resource reader does not reset it. Cached results incur no
distance work when they do not replay strokes. Single-window/canvas APIs keep
their independently bounded call allowance.

Preparation verifies content hashes, the complete ordered manifest, and every
stroke's claimed bounds before those bounds may skip I/O during rendering.
Execution verifies each read chunk again. Creative revisions enter only the
cache keys of their consuming nodes. Existing elevation and unrelated branch
identities remain independent of brush edits.

A gesture carries session instance, edit token, artwork ID and a monotonically
checked request sequence. Captured display-coordinate paths are converted on a
worker using the existing display transform, then frozen to the edit grid.
Every asynchronous prefix replaces the previous transient prefix. A private
asset pool owns prepared files until successful short publication. Stale, locked,
canceled, closed or superseded work cannot publish. One successful stroke is one
`ApplyTerrainEdit` command. An unprepared stroke refuses synchronous Save/Close
preflight; it never blocks the main actor waiting for a worker. Cancel restores
the durable document without a command.

Canvas and immutable captures use the existing executor and warp with an
additional prepared artwork provider. They do not add a renderer or a second
native-process memory allowance. Effective captures retain private preview
assets; durable export captures retain only committed assets and ignore
transient comparisons. The published immutable export owns those resources
after Undo, reset, layer removal or document closure. Its own cancellation
control governs subsequent reads. PNG, GeoTIFF and SVG use the same retained
worker and resource-aware warp with the shared job work counter.

## Refresh and qualification

Compatible source replacement keeps the exact edit grid and artwork bytes.
Changing CRS, origin, resolution or dimensions requires explicit #318 review;
there is no implicit reproject, resize, deletion or bake into elevation.
The native adapter must display fixed-grid brush controls and register pending
stroke lifetime with the document's existing edit preflight.

Required gates remain: independent literal brush equations; full/reversed tiled
and zoom-independent pixels; hash/index/cancellation/budget failures; one-stroke
Undo/Redo and Save As/reopen after source deletion; physical-derived identity
unchanged; two real export DPIs through #315; and native corrections, Cancel,
lock, close and save behavior. No numerical, GPU, native or performance pass is
claimed by this source-only ADR.
