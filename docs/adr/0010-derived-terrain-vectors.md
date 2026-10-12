# 0010. Prepared terrain-derived vectors and immutable generations

Status: accepted
Date: 2026-10-11

## Context

Contours (#34) extend PLAN §4.2 with durable lineage on ordinary vector layers.
Generation can read a large DEM, and assigning feature IDs before global stitching
would make labels depend on tile traversal. Undo, Save As and prepared exports also
need the old geometry to remain usable while a replacement is prepared. #316 will
reuse the lineage and publication boundary; #318 owns changed-source matching.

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

CLI and native UI share `snapshot_contours → prepare → commit_contours`.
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
