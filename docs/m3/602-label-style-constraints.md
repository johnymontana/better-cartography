# #602 Automated label and style constraints — source checkpoint

Canonical issue #602 consolidates #599. This is the conservative engineering
contract selected for implementation/review in the M3.1 session, not owner or
cartographer acceptance. Base: `309747ffff55a3fb44821b1ade03ee5d45ea2989`.

Capability/CLI invocation and change-set preparation, commit and selective revert
use the same label/style preparers with explicit capability intent. Direct native
manual setters and chronological Undo remain available. History origin and the
presence of an agent control never determine this intent. Exact no-ops remain
no-ops. Commit re-prepares every step, so newly added, changed, expired or revoked
constraints are evaluated at the current revision even though storing constraints
does not increment that revision. A refusal leaves the candidate prepared and
publishes no commands or history step.

`denied`, `reason_code: policy.constraint`, retains `scope` as the operation ID.
The optional `diagnostic` is bounded to 768 Unicode scalars and identifies the
constraint/layer and a fixed cause, with an explicit inspect/revise/rebind/revoke
remedy. It carries no authority. Ordinary approvals or scoped permissions cannot
bypass domain validation; trusted-user constraint changes keep #556's existing
exact-request authorization. No new approval or override mechanism exists.
Old denied JSON remains valid and serializes without a diagnostic when absent.

Live preserve-manual-label rules protect existing overrides. A whole-document
rule covers all layers; a named group covers descendants. Regional preservation
protects an override when its transformed feature bounds may intersect the region
or either old/proposed explicit position lies inside it. Bounds intersection is
deliberately conservative; it can protect more than an exact geometry test. If
membership is unverifiable it remains protected. Creating an absent override is
allowed under preservation alone. Style changes keep separate override storage.

Live restrict-region rules refuse layer-wide style changes. Feature-wide label
changes require the complete transformed feature bounds and every old/proposed
explicit position inside every applicable region. This constrains feature-wide
effects without inventing a representative anchor, automatic placement footprint,
partial regional style, or a canvas frame. Boundary contact is inclusive, with no
tolerance expansion. Positions are transformed from the layer CRS through the
existing helper. Geometry retains the existing local project-table read gate.
A strict data seam
requires original geometry to equal its projection-domain-clipped form, transforms
the original through the existing SQL transform, and checks every original/mapped
XY coordinate with the existing WKB reader. Null/empty/invalid geometry, clipping
changes, failed/nonfinite parts, more than 65,536 points, WKB over 4 MiB or nesting
over 32 levels are unprovable. These are conservative proof bounds, not new render
limits. The existing visible-feature extent API remains unchanged. An
unknown feature, unavailable local source or failed transform refuses. It does
not open linked files or acquire tiles. Bulk clear validates every override before
constructing one command, so no subset can disappear on refusal.

`view.feature.query` remains an explicit bounded inspection: constraints do not
clip its results, and grant no imported-data or other read authority. Query probes,
ordering, bounds and result shape remain unchanged. Existing Boolean edit results
are retained. Change-set `/labels/<feature_id>`, `/labels` and `/style` records
remain the affected-ID and before/after diff surface for #330.

The engine captures `ConstraintRecord.region_crs` from the actual project on region
creation or explicit region/scope rebind. Caller-supplied metadata on add is ignored.
Unrelated wording, active or expiry updates never rebind coordinates. Historical
records deserialize without this optional field and remain unverified; restore
does not silently bless them. Missing or mismatched metadata refuses relevant
automated writes until an explicitly authorized rebind/revoke. No automatic region
transformation occurs after a map CRS change. Stale scoped IDs never turn into an
empty whole-document scope; an exact ID restored by Undo is protected again.

Source tests draft direct/shared change-set parity for all three label rows,
commit-time revalidation, agent selective revert, manual edits and Undo, exact
no-ops, global/scoped/group/stale/expired/inactive rules, region geometry/old/new
positions, atomic bulk refusal, unmodified feature queries, layer-wide style
refusal, ordinary scoped permission, historical CRS and explicit rebind. A real
projection-domain-crossing fixture ensures a valid visible remainder never proves
whole-feature scope. Data proof drafts cover valid, null/empty/invalid/oversized
geometry and nonfinite WKB coordinates. Swift
drafts preserve legacy denied decoding and render the optional diagnostic.

Validation is pending: this checkpoint is uncompiled and untested. Formatting is
source-only; canonical schema regeneration, focused checks, strict Clippy, required
GPU/terrain workspace tests, paired bindings/app checks, independent review and
exact-current-main CI require a coordinated runtime window. No model behavior,
native functionality, hardware or milestone acceptance is claimed.

#554 still owns preserving/replaying context through same-document replacement and
File > Revert; this patch does not fix or qualify it. In-session Undo retains the
existing constraint records. The preview guard remains fail-closed for live
constraints, and #691 still owns full native Chat activation. Other constraint
kinds and non-label/style capability semantics are unchanged.
