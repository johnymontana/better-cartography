# 0010. Prepared terrain-derived vectors and immutable generations

Status: accepted
Date: 2026-10-11

## Context

Contours (#34) extend PLAN §4.2 with durable lineage on ordinary vector layers.
Generation can read a large DEM, and assigning feature IDs before global stitching
would make labels depend on tile traversal. Undo, Save As and prepared exports also
need the old geometry to remain usable while a replacement is prepared. Physical
class polygons (#316) reuse this lineage and publication boundary; #318 owns
changed-source matching.

## Decision

Project schema **4** adds optional `derived` metadata to `VectorSource::Table`.
Earlier projects migrate without inventing lineage. A derived input records the
ordered prepared sources and revisions, complete processing grid, preprocessing,
managed-file inventory and a navigation-only source-layer ID. Deleting the terrain
layer does not delete the derived layer's input ownership. Generation identity
excludes that navigation ID, backing-table names, viewport, tile size and runtime
budgets. The descriptor retains the exact AOI, versioned product settings,
fingerprint, output content revision and feature count.

### Contour geometry v1

Marching squares operates between sample centres on the original physical elevation
provider. All four cell samples must be valid and not filled; no artistic shade,
retouch, display generalization or implicit void filling enters this computation.
Interval and base use the chosen metres/international-feet unit; output
`elevation_m` is always metres. Index ownership uses Euclidean modulo of the level
index, frequency and offset, including negative elevations.

Exact-level samples belong to the high side. Plateaus emit nothing. For alternating
saddles, the determinant `(NW-h)*(SE-h) - (NE-h)*(SW-h)` chooses the bilinear
connection; zero chooses top/right and bottom/left. Degenerate exact-vertex bridges
are retained until global stitching, then consecutive identical vertices and
zero-length features are removed. Shared edges have absolute integer identities
and one fixed direction/arithmetic, without tolerance-based endpoint matching.
An exactly retraced, unbranched ridge becomes one canonical open chain, preserving
every distinct nonzero segment and the original cell support. A trace with three
or more retraced tips, or a retraced chain with repeated interior vertices, fails
explicitly as an ambiguous branching ridge; choosing a different base elevation
resolves that degeneracy. Signed area is never used to erase a trace, so genuine
figure-eight saddle cycles remain intact.

A bounded external-sort spool joins every tile before feature assignment. Fixed
fan-in, endpoint chunks, disk quotas, per-cell level quotas and per-feature point
quotas fail explicitly; they never truncate output. One completed line is retained
at a time. Cancellation is checked through source reads, sorting/stitching and
SQL work. Native DuckDB index/sort allocations remain part of the database runtime,
not a claim that the terrain ledger caps total process RSS.

Raw lines have canonical direction; rings have canonical start/direction using all
vertices, including repeated critical vertices. The stable feature key hashes the
level index and canonical raw geometry. Geometry signatures hash final geometry.
Optional global Douglas–Peucker v1 simplification uses a ground-metre tolerance:
the raw polyline remains within that distance of the candidate segments. A chord
may traverse only cells that supported the original line; an invalid/non-simple
candidate or one that fails support checks retains the raw geometry. No independent
per-tile smoothing or nodata bridging occurs.

### Physical class polygons v1

`class_polygons` in a version-1 derived descriptor means `horn_class_polygons_v1`:
the shared physical Horn V1 derivatives of original metre elevations on the metric
processing grid, with all nine original finite samples required. Neither filled
support, shading exaggeration nor artistic processing enters classification.
Grid-edge cells without the complete neighborhood remain missing. A requested AOI
selects sample centres and covers their **whole pixel-corner cell footprints**;
the one-cell source halo is outside the AOI when available, so cropping does not
invent a new nodata border.

Classification uses the f64 physical angle before public f32 degree-field rounding.
Slope boundaries start at 0 and end at 90 degrees. Intervals include their lower
boundary and exclude the upper, except the final inclusive 90-degree endpoint.
Aspect is downhill, clockwise from grid north. Ordered starts in [0,360) define
circular ranges; the final one wraps to the first. Exactly flat terrain has its
own valid class with null angle bounds, distinct from missing elevation. There is
no epsilon-based class reassignment. At most 256 numeric ranges are accepted.

The worker writes one fixed-address class value for every AOI cell. Bounded page
caches cover disk-backed class, union/find and visited-edge files. It joins only
four-connected equal classes before assigning feature IDs. Directed cell-side
edges keep the owned class to the left in world coordinates. At a degree-four
vertex belonging to the same component, the right turn follows the excluded
quadrant: a hole touching the exterior at one vertex becomes separate simple
shell and hole cycles, not a self-touching figure-eight. Distinct diagonal
foreground components cannot join because component identity is part of pairing.

Cycle tracing removes exact lattice-collinear points, canonicalizes starts, keeps
world-CCW exteriors/world-CW holes and sorts holes. Integer signed areas must sum
to the exact component cell count before coordinates are converted using absolute
grid-corner addresses. Native validity then gates publication. The stable feature
key hashes class code and canonical WKB; row IDs follow feature-key order. No
tile-boundary snapping or floating endpoint tolerance is involved. The native
`area_m2` attribute is physical cell count times squared grid resolution.

V1 supports raw shared cell boundaries (`simplification: none`) only. It does not
offer independent ring simplification, which could introduce overlaps or gaps.
Memory/disk/cell/edge/ring/point/output quotas fail explicitly without publishing a
partial result. Defaults admit 64 million cells, 8 million exposed edges, 1 million
points and 100,000 rings per component, 4 GiB spool and 1 GiB output. The charged
terrain ledger covers worker buffers; native SQL/index allocations retain the
same database-runtime qualification as contours, not a total-process RSS claim.

Ordinary attributes include `class_id`, `class_kind` (`range`/`flat`),
`class_label`, nullable `lower_deg`/`upper_deg`, `wraps`, `cell_count`, `area_m2`,
`feature_key` and `geometry_signature`. Measurement type, source units, raw nodata
metadata and the versioned original-neighborhood policy remain in the durable
descriptor. The default style supplies class fills; normal polygon labels and
styles use these attributes.

### Publication, IDs and Undo

Preparation owns a separate connection transaction. It reads the complete AOI,
stitches and inserts sorted features, and builds the R-tree while the new table is
invisible to the session. Tables use the reserved `__carto_derived_` prefix. A real
`rowid BIGINT PRIMARY KEY`, assigned in feature-key order, supplies stable IDs to
existing attribute, style, label, selection and geometry queries. DuckDB's pending
pseudo-rowids are unsuitable: the transaction spike returned large temporary IDs.
The same spike showed that indexed tables cannot be renamed without dropping their
dependencies, so generation tables keep immutable names.

The short session commit checks the document/lifecycle, cancellation, writable and
layer locks, source descriptor, destination and database revision before COMMIT.
One Command then switches the layer source pointer or adds the ordinary vector
layer; failed publication discards the candidate. Regeneration preserves the
current name, style, filter and labels. Identical generation fingerprints preserve
feature IDs. A changed fingerprint with manual label overrides is refused with an
explicit review message; #318 must match/review conflicts, not guess.

Undo removes the visible layer/reference, or restores the old source reference;
Redo restores it without rereading the DEM. Indexed generations remain in the
private working database for the document's lifetime, including discarded redo
history, because retained commands and off-lock export snapshots can still refer
to them. There is no eager table/file garbage collector. Saving removes inactive
generation tables **only from the exported database copy**, while retaining all
managed assets referenced by current terrain and derived-vector descriptors.
The live database and history are unchanged. Pending/canceled preparation rolls
back and leaves no published table, layer or history item.

The generated table's data is immutable: field-calculator and join writes are
refused, including through ordinary layer aliases lacking lineage metadata and
case variants of its reserved table name. Ordinary style, filter, opacity, labels and manual label placement remain
editable through the existing vector tools. This preserves frozen geometry and
attribute identities needed by history and future source-refresh review.

### Adapter boundary

CLI and native UI share `snapshot_contours → prepare → commit_contours` and
`snapshot_classes → prepare → commit_classes`, backed by one capture/publication
implementation. Regeneration cannot replace a contour with a different product.
Preparation runs off the engine mutex. The native dialog uses the existing request
registry and cancellation lifecycle; close/cancel discards late results, and native
Undo registration occurs alongside the successful engine commit. AOI controls use
an explicit processing-grid sample rectangle or the entire grid, never the view.

## Consequences and verification

Tests cover analytical ramps, rings/cones, checkerboard saddles, exact-level
vertices shared by four cells, nodata gaps, reversed traversal, canonical ring
rotations, metre/foot conversion and complete attributes/WKB equality across tile
sizes. Publication tests exercise pending invisibility, rollback, actual explicit
IDs and copy/reopen behavior. Session tests cover one-step Undo/Redo, style edits
during work, canceled/stale/foreign preparations, conservative manual-label refusal,
and derived-only managed inputs after source deletion and Save As. Native Alps
index/along-line-label evidence and final exact-base CI are recorded separately;
this ADR does not assert those checks before they run.

Class checks include literal bins/wrap/flatness, the f64-versus-f32 boundary
sentinel, strict original neighborhoods, literal cell-square unions, diagonal
components and corner-touching holes, plus full/tiled native rows, physical units,
pinned Alps partitions and the shared lifecycle. The #316 check and native results
are recorded when run; this contract does not substitute for those gates.
