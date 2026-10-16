# #602 Automated label and style constraints — source checkpoint

Canonical issue #602 consolidates #599. This is the conservative engineering
contract selected for implementation/review in the M3.1 session, not owner or
cartographer acceptance. Initial source base: `309747ffff55a3fb44821b1ade03ee5d45ea2989`;
rebased onto accepted `b8010812e2c3680884c518378902b9b0b9d91082` for the
independent-review correction below. The original source checkpoints were
uncompiled/untested; root's subsequent focused development receipts are recorded
below, with no full-CI or acceptance claim.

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

Independent source review of `d63ef058` found a P1: quoting a source name does not
stop DuckDB replacement scans, and a project view can reopen external readers.
The correction first proves an actual noninternal, nontemporary `main` base table
in the original project catalog using parameterized immutable system metadata.
Only returned, individually quoted catalog/schema/table identifiers enter the
geometry query. The host captures the catalog name and OID when opening the
database and preserves them through clones/read captures; `USE`, search paths or
a detached/reused alias cannot rebind that identity. Additional noninternal
catalogs conservatively make this proof unavailable, before table enumeration can
invoke a foreign catalog's metadata reader. This is a constraint-proof limit, not
a change to ordinary native inspection or rendering.

Target-only, qualified `pragma_table_info` metadata rejects generated/default
expressions on the geometry or an explicit `rowid` column without evaluating
them. Stored imported geometry and implicit row IDs remain the supported proof
path. Whole-database `duckdb_columns` is deliberately avoided because its pinned
implementation can bind unrelated views. System-qualified spatial calls use the
same shared domain/transform SQL construction with explicit function binding;
there is no function-name replacement through quoted identifiers or CRS literals.
Native callers keep the existing default function spelling and algorithms.

Pinned-source support was read from `libduckdb-sys-1.10506.0/duckdb.tar.gz`, SHA-256
`05c43055c3c76c630957e787b160925f9212f33265f4e7dbbc413bdf655b5ddf`:
`catalog.cpp` special-cases the system catalog; `bind_create.cpp` rejects user
macro creation there; `extension_loader.cpp` installs spatial functions there;
`duckdb_tables.cpp` emits actual `TABLE_ENTRY` entries; `pragma_table_info.cpp`
reads target table column definitions. These source observations are not a runtime
qualification of the SQL syntax or API compatibility.

New test drafts cover local Parquet replacement names, loopback remote names,
external-reader views, immutable system metadata and spatial calls despite hostile
macros/search paths, an unrelated view with a missing source, generated/default
columns, and catalog identity through clone/capture/detach/reattach. Data tests
record actual query logs and require refusal before any source geometry SELECT;
session tests require `policy.constraint` on direct invoke and change-set begin,
no loopback connection, unchanged file bytes/mtime, project/revision/overrides,
Undo/Redo and change-set history, and no change events. These were source drafts at
`637851a8`; root's later focused results are recorded below.
The five incoming output/inspection/transport denied constructors now explicitly
use absent diagnostics, preserving their existing JSON.

Root development attempt03 tested head
`bf5a676c936981cd6ba0f55c147a938b1b4af0f7`, merge
`6b1e2d2221786e802504525365086e6ec63b9395`, tree
`5886e806024301847c7915523169f73bdae8f92b` against base `b8010812`.
Root retained its native-refusal initializer correction `dab364f3` and canonical
schemas `bf5a676c`. The receipt inherits passing format, strict workspace Clippy
and canonical schema checks from attempt02. `strict_feature_bounds` passed all
five data tests; the workspace `constraint` filter passed 18 of 19 session tests
and failed the projection-domain-crossing fixture at line746 before reaching its
denial assertion. Both GPU and terrain-fixture requirements were set. This was
development-focused validation, not full CI.

Original failure evidence remains unchanged:

- `/tmp/m31-dev602-20261015-attempt03/receipt.json`, SHA-256
  `5263036e9994c669073f9d58666189ab44e93b78c7f81d8c470f927743982e26`.
- `/tmp/m31-dev602-20261015-attempt03/constraints.log`, SHA-256
  `08aefac9dbf26cc6b56bdf074c80a05093165f9f1b2f32b4863d66836364538a`.
- `/tmp/m31-dev602-20261015-attempt03/strict-feature-proof.log`, SHA-256
  `7d4f0b14def6b6104dc632202aecc23d0d82c573936711d88de4ff7a054ee84f`.

The failure came from a fixture identity assumption: it updated the imported,
R-tree-indexed geometry then queried old implicit rowid0. The pinned DuckDB
`table_catalog_entry.cpp:323–334` implements an indexed-column update as
delete+insert; that implicit identity need not survive. The test now selects and
asserts the actual sole post-update row, proves its complete valid source bounds
are `[0,80]–[0,89]` in EPSG:4326, and uses that exact ID for the override, visible
extent and denial. The same multipoint, R-tree, map CRS, region and production
code remain. It still requires a nonempty visible clipped remainder wholly inside
the allowed bounds; it cannot pass by treating an absent remainder as acceptable.
Both live constraint kinds must still deny, preserving project, revision,
overrides, Undo/Redo, change-set history and change events. This test-only correction
is source-formatted but has not been compiled or rerun.

Required full GPU/terrain workspace tests, paired bindings/app checks, independent
review and exact-current-main CI remain pending through a coordinated runtime
window. No model behavior, native functionality, hardware or milestone acceptance
is claimed.

#554 still owns preserving/replaying context through same-document replacement and
File > Revert; this patch does not fix or qualify it. In-session Undo retains the
existing constraint records. The preview guard remains fail-closed for live
constraints, and #691 still owns full native Chat activation. Other constraint
kinds and non-label/style capability semantics are unchanged.
# Development validation — 2026-10-15

The later [development receipt](602-development-check01.json) supersedes the
source-only status of the historical checkpoints below. Source `9decff37`,
based on accepted main `b8010812`, passed formatting, strict all-target workspace
Clippy, both canonical schema checks, the constraint filter, label adapters and
style adapters. The constraint filter includes the five strict whole-feature
data proofs and all 19 session constraint checks. The retained actual failed
attempts distinguish the missing diagnostic initializer, the interrupted
crate-only native rebuild, and the stale indexed-row fixture from this pass.

The fixture correction changes no production enforcement. Independent review
confirmed that it resolves the actual sole post-UPDATE ID, proves complete source
bounds and a nonempty clipped visible remainder, then asserts both constraint
refusals and unchanged project/history. These checks are engineering evidence;
Swift diagnostic integration, paired running-app behavior, full exact-current-main
CI and full-agent acceptance remain pending.
