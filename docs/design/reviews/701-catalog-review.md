# Catalog discovery and acquisition — review v0.1

Design ID: CAT · Date: 2026-10-15 · Design issue: #701 under #698

Design status: **Draft for review.** Implementation status: **Interactive fixture only.** Reviewer: founder. The founder accepted the shell and collaboration prototypes as a basis for continuing design; detailed catalog decisions still require review. No production app or milestone changes are included.

## User goal and boundaries

A cartographer asks for suitable data for a chosen place, compares credible sources, chooses detail and coverage, and acquires an editable working copy with source identity and usage evidence intact. The assistant accelerates discovery and preparation while the user controls geographic scope, source choice and publication. Manual catalog controls and agent actions use the same typed operations.

This is a future M4 design. It does not expose catalog acquisition through the bounded M3 preview, imply that every provider works today, or change execution order. Source refresh and offline maintenance are specified here as source-inspector handoffs; their full interactive demonstrations remain future design work. No live service or license research was performed: every dataset and estimate in the prototype is explicitly fictional.

## Baseline and references

Current main inspected: `309747ffff55a3fb44821b1ade03ee5d45ea2989`. Read live issues #51, #52, #57, #336, #338, #359, #360 and #362; reviewed the M4 provider inventory. Shell direction is PR #705; shared collaboration contract is PR #707; foundation/workflow template is PR #704. Those proposals remain separate drafts.

- [Interactive prototype](../../../design/catalog-v0.1/prototype.html): download and open locally.
- [Annotated scenario board](../../../design/catalog-v0.1/scenarios.png).
- [Prototype instructions and limitations](../../../design/catalog-v0.1/README.md).

## Preconditions and fixture

One document begins with a legend and protected manual labels, no acquired layers, revision 0. Two fictional descriptors represent an elevation raster and trail vectors. The map background and selected valley are schematic. Area names are not geographic coordinates. “10 m,” 24 MB and 64 MB are fixture values, not measured provider promises; vector estimates and observation dates are explicitly unknown. No real CRS, provider credentials or actual license is asserted.

Production requires a stable document incarnation/revision, a valid explicit AOI with CRS/axis order, provider capabilities and usage evidence, applicable authorization, disk/resource admission and source identity. The local model must be available only for conversational assistance; manual catalog actions remain available without it. Offline operation can inspect cached descriptors and existing assets but cannot pretend to query a remote provider.

## Screen and interaction sequence

### CAT-01 — Discover and compare

Explorer switches from Layers to Catalog without losing document selection. Search field and filters cover role/type, region, resolution or scale, date/version, access and storage mode. Results distinguish cached descriptors from newly fetched metadata, showing checked time/freshness. A service search that transmits location follows the existing scoped network authorization policy before sending it; opening Catalog alone performs no hidden request.

Each card shows provider/product identity, data type, coverage suitability, native resolution or source scale, observation date versus release/version, usage status, credential requirement and live/cache/snapshot capability. Unknown metadata is labeled unknown, not omitted or converted to a reassuring default. Suitability for a map scale is an explained recommendation, not a guarantee of source accuracy. Ranking should state relevant reasons and never imply the highest resolution is always best.

Source detail includes coverage preview, schema/geometry or raster bands, horizontal and vertical CRS/datum/units, nodata/void semantics, exact asset/version identity when available, usage-evidence URL and checked date, required credit, known restrictions and unresolved questions. Compare up to three candidates in a temporary detail surface using the same fields; no acquisition starts by selecting or comparing a card. The prototype switches between two descriptors; side-by-side comparison and complete provider metadata remain specified, not implemented.

### CAT-02 — Choose the area and detail

Offer Current view, Selected polygon, Typed bounds and Geocoder result. Capture Current view as an explicit snapshot; panning later does not silently change the acquisition. A selected polygon is bound to stable identity and geometry revision. Typed bounds display CRS and axis order; canonical geographic inputs are longitude/latitude. Geocoding has its own provider, ambiguity and permission boundary (#56).

Show requested area separately from available coverage. Explicitly choose intersection, containment or clipped working copy; do not label a query envelope as exact polygon clipping. Account for antimeridian splitting/reassembly, projected-query envelopes and unsupported polar extents. Invalid or unsupported regions block preparation with a remedy. No coverage is a valid empty result, not a transfer failure and not permission to import an empty layer.

Native resolution and requested output resolution are separate fields. Resampling cannot create source detail. Elevation requests show vertical metadata and processing halo needs; imagery requests show selected bands/time/composite options only if supported. Requested versus delivered extent/detail remain visible after completion. The prototype has three named schematic areas and one fixed clip policy; it does not validate geometry.

### CAT-03 — Review a prepared plan

A prepared AcquisitionPlan shows source/version/role, immutable AOI/options, proposed layer/group names, materialization and clip policy, request destinations and transmitted fields, credentials by opaque reference, expected outputs, byte/disk/request estimates with known/unknown status, usage restrictions and missing recipe roles. Separate download size, decompressed size and temporary/working disk; unknown values remain unknown with a reason and resource cap where supported. No fabricated completion time.

Recommend a clipped, editable working copy while retaining pinned acquired source assets and transformation lineage. This does not require downloading an entire global source: retain the exact authorized acquired subset and resolved original request. Live service layers and disposable caches remain read-only as appropriate; explicit materialization creates editable persistent features with honest identity/generalization limits.

The user can revise source/area/detail before starting. A changed material effect invalidates the old authorization and prepared plan. Reuse valid prior scoped authorization in production; do not require duplicate permission just because a new UI card appears. The prototype deliberately begins without prior authorization and uses a separate Allow/Start sequence to make the boundary reviewable. In production, an explicit Acquire action may both authorize the fully disclosed plan and start it where policy allows.

Usage restrictions are source-specific. Unknown/restricted conditions do not become unrestricted through a generic “I agree” button. Block actions that lack the required evidence, explain the missing information and offer another source or evidence review. This is bounded rule-driven preflight, not an automated legal opinion. Paid use, service purchase and account creation need their own explicit authorization.

### CAT-04 — Acquire, validate and publish

The job panel shows actual stages: planned, awaiting input, downloading, verifying, decoding, prepared, committing, completed/partial/canceled/failed. It distinguishes measurable bytes/items from indeterminate work. The assistant summarizes actual job events; generated prose cannot establish successful acquisition or completeness.

Prepare assets and outputs outside the live document. No document History transaction spans network or decode waits. Validate pinned identity, integrity, CRS, schema, page/tile/asset completeness, usage and revision/locks before a short commit. A local computed checksum is not proof of matching a published trusted digest; show the distinction in technical details.

Default recipe publication is grouped and atomic. The recommended production default is to commit automatically once an explicitly authorized unchanged plan has validated successfully; a second routine confirmation is unnecessary. A changed plan, partial result or conflict requires review. The prototype's “Add prepared layer” exposes the commit boundary for testing and is a review control, not a mandatory extra production approval.

Cancellation immediately stops scheduling and prevents later commits under the shared job contract. In-flight blocking I/O and pending cleanup are reported; do not imply that already transmitted data can be recalled. Keep or remove resumable temporary assets under a stated storage policy; never make disposable cache the only copy of a document asset. The fixture cancellation is synchronous and models no real I/O latency.

### CAT-05 — Partial results, retry and stale context

A partial result identifies completed and missing areas/assets, validity and failure reason. Default is no publication. Offer Keep completed subset only when the subset is independently valid and its limited coverage is explicit. Publish it as a deliberate incomplete snapshot; never claim full offline readiness or silently fill missing geography. Retry missing work uses the same job identity/idempotency rules where valid; no duplicate layers or silently changed source release.

After an AOI/source/options change, obsolete work cannot publish. Offer cancel/discard, preserve reusable verified assets where allowed, and prepare a new scoped plan. A document change requires engine revalidation: unrelated manual edits remain; relevant conflicts require user review. The prototype conservatively requires a fresh plan after any document revision. Its UI state changes are not a substitute for cancelling or rebinding real background jobs.

Resume transfers only with matching asset identity/range support. Changed ETag/version or missing support requires a safe restart. Unknown external effect status is reconciled before retry. Expired credentials route to native connection management; secrets never appear in model context, chat, source URLs, logs or portable projects.

### CAT-06 — Inspect, maintain and work offline

After import, Layers selects the new group/working copy and Source Inspector exposes pinned version, resolved assets/request, requested/delivered area and detail, transformations, source feature identity scope, retrieval/usage-evidence dates, credit and completeness. Assistant reports what was actually added and any limitations. Ordinary Undo removes the import coherently while asset retention follows undo/shared-reference requirements; it does not promise to reverse network effects.

Source Inspector actions: Inspect provenance, Copy attribution, Inspect portability, Prepare offline, Relink and Preview refresh. Each advertises capability and prerequisites. Visited tiles or cached descriptors are not offline coverage. Offline readiness requires exact asset coverage, project-owned pinning, necessary projection resources and cold reopen/recompute/export with networking denied and disposable caches removed. Outside prepared coverage remains unavailable.

Refresh is bounded to the pinned source/product: compare old/new versions, coverage/schema/CRS and dependent edits before applying. Stable layer IDs remain distinct from provider feature IDs. Unknown identity, split/merge, schema changes or incompatible manual overrides become reviewable conflicts; never match by name or row order alone. Keep old snapshot is always available when refresh cannot preserve intent. Save/reopen retains source evidence and unresolved decisions without restarting mutations.

## State matrix

| State | Visible behavior and next step |
|---|---|
| Empty search | No matching sources; adjust filters/search; no fabricated recommendation |
| Loading | Real metadata request status; cancel; preserve current selection |
| Ready/selected | Compare metadata, choose area/options, prepare plan |
| Mixed recipe | List each source/role and missing coverage/roles; no blanket completeness badge |
| Locked target | Inspect remains possible; publication validates locks/constraints, no implicit unlock |
| Invalid AOI/options | Inline units/CRS/coverage explanation; correct before prepare |
| Unsupported provider/capability | Explain exact unavailable operation and alternatives; no hidden fallback |
| Model unavailable | Manual catalog stays usable; model management separate from data requests |
| Offline | Cached descriptors labeled stale/unchecked; existing prepared assets remain usable |
| Missing/expired credentials | Secure connection-manager route; no secret entry into chat |
| Unknown/restricted usage | Source-specific blocker/remedy; generic acknowledgment cannot bypass |
| Permission denied | No request; keep current document; revise or abandon |
| Queued/throttled | Actual reason, Retry-After where known, cancel; no invented progress |
| Downloading/verifying/decoding | Actual phase/progress; staged assets only; cancel available per contract |
| Stopping | Prevent commits, show pending I/O/cleanup until accounted for |
| Prepared | Validated output; revalidate document before short publication |
| Partial | Explicit limited coverage; keep valid subset, retry missing or discard |
| Failed | Error and effect accounting; preserve document; bounded validated retry |
| Canceled | No late publication; explain reusable temporary assets and transmitted effects |
| Stale | Old plan cannot publish; reprepare/revalidate without losing manual edits |
| Complete | Exact pinned snapshot and coverage; provenance, Undo and maintenance actions |

## Accessibility, persistence and permissions

Keyboard flow is Search → results → detail → area/options → plan → job/result. Native accessible names include provider, coverage suitability and disabled reasons; headings and status announcements are concise. An explicit Review moves focus to plan heading; background completion announces without stealing focus. Closing a panel restores its invoker; document selection survives Catalog/Layers switching. Typed bounds and layer-selection equivalents avoid requiring a polygon drag. No new shortcut is assigned until #507's collision audit.

At compact widths, source detail and plan replace the utility content with a clear Back action; selection, filters and draft options survive. Progress/Cancel remain reachable from the shell status area. Increased contrast, system text preferences, reduced motion, VoiceOver and native focus require platform evidence; the HTML's mobile stacking is a review accommodation.

Persist confirmed plans/job/snapshot identities and evidence via shared contracts. Reopening never blindly replays a document commit. Restore safe transfers only under job-service policy with identity/authorization validity checked; asking the model to resume is not permission. Source evidence and required credits survive Save As, derivation, refresh and portable export. Credential references remain opaque, secrets stay in secure storage. No raw credential field exists in this prototype.

## Acceptance IDs and existing owners

| ID | Given / When / Then | Engineering owner |
|---|---|---|
| CAT-01A | Two source candidates → compare → resolution/date/usage unknowns remain explicit | #51/#52 |
| CAT-02A | Polygon/AOI changes after plan → start/publish → stale request cannot commit | #51/#336/#52 |
| CAT-02B | Invalid/dateline/no-coverage area → prepare → validate/split or explain unsupported; no bogus output | #51 + provider adapter |
| CAT-03A | Known/unknown estimates and usage → review → disclose accurately; missing evidence cannot be acknowledged away | #51/#57/#338 |
| CAT-03B | External request or credentials → authorization/setup → exact scoped effects; no secrets returned to model | #338/#362 |
| CAT-04A | Valid planned job → validate/commit → coherent import with source snapshot and provenance | #336/#359/#57 |
| CAT-04B | Cancel at each stage/retry → settle → no late/duplicate commit | #336/#335 |
| CAT-05A | Partial recipe → finish → no automatic publication; explicit valid subset stays incomplete | #336/#52/#359 |
| CAT-05B | Manual edit during acquisition → commit → retain unrelated edit or report conflict | #336/#52 |
| CAT-06A | Imported snapshot → Undo/Save As/reopen → correct assets, history and evidence | #359/#57 |
| CAT-06B | Prepared offline coverage → remove cache/network → required assets work; outside region unavailable | #359/#363 |
| CAT-06C | Source refresh → preview changes → preserve compatible edits and surface identity/schema conflicts | #360/#52 |
| CAT-07A | Same plan through UI/CLI/agent → run → equivalent durable output and provenance | #362/#58 |
| CAT-07B | Keyboard/VoiceOver and compact window → complete workflow → no focus/selection loss | #52, coordinated with #507 |

Native evidence must identify actual build, provider/fixture, hardware and tested limits. #363 owns bounded benchmarks; this design promises neither universal coverage nor a five-minute arbitrary-country download.

## Provider ownership and retained limitations

| Family | Existing issue(s) | What the design must not hide |
|---|---|---|
| Natural Earth | #339 | Source scale and pinned version; not high-detail local coverage |
| Overture | #340 | Release pinning and identity scope |
| OSM Overpass / extracts | #341/#342 | Request/extent limits, complete geometry, extract date and usage evidence |
| Administrative boundaries / Census | #343/#344 | Product-specific identity, date and license conditions |
| HydroSHEDS / HydroRIVERS | #345 | Distinct products and hydrographic resolution/coverage |
| GBIF | #346 | Paging completeness, dataset-level provenance and occurrence semantics |
| STAC imagery | #347 | Asset/band/time choice, reproducible composite and provider auth |
| WMS/WMTS | #348 | Rendered imagery/cache differs from editable vector data; axis order/storage rights |
| WFS / OGC Features | #349 | Pagination, query limits and snapshot completeness |
| ArcGIS FeatureServer | #350 | Transfer limits, authentication and stable snapshot semantics |
| PostGIS | #351 | Read-only consistent local snapshot, private endpoints and secure credentials |
| AWS Terrain Tiles | #352 | Bounded Terrarium acquisition and delivered detail |
| Copernicus DEM | #353 | Specific product resolution/version and metadata |
| USGS 3DEP | #354 | Discovery coverage, asset metadata and datum |
| swissALTI3D | #355 | Product/STAC coverage, detail and usage evidence |
| OpenTopography | #356 | Credentials, quotas and request limits |
| GEBCO | #357 | Versioned bathymetry/elevation semantics |
| SRTM | #358 | Explicit product and void semantics |
| Geocoding | #56 | Provider choice, ambiguity and separate location request |

#53/#54/#55 index delivery families; #361 owns versioned basemap recipes. #335 supplies deterministic provider/fault fixtures. This mapping is ownership, not certification that the providers are implemented or currently usable. Verify official provider terms and metadata during adapter implementation and live qualification.

## Decisions and review evidence

Recommended defaults: retain pinned acquired source plus clipped working copy; freeze AOI at preparation; expose unknown estimates; stage grouped results atomically; publish unchanged authorized plans without redundant confirmation; require explicit keep-completed for partials; preserve unrelated manual edits through engine validation; use scoped prior authorization where valid. Founder owns detailed UX acceptance; #51/#336/#338 own contract feasibility; #52 owns native presentation. Approval should name this spec revision/commit before implementation treats it as authoritative.

Executed DOM assertions pass for source selection, acquisition/provenance/Undo, stale area and document rejection, retained manual legend edits, partial explicit publication, cancellation/retry, failure/denial, offline/credential/usage blocks, no coverage, unknown estimates and empty search. Scenario board rendered and visually inspected. No browser screenshot, native accessibility/focus, actual provider, model, engine, geographic validation, performance or full repository CI claim. The review prototype is not a new provider adapter. Full refresh/offline, three-source comparison, geometry entry and native evidence remain outstanding; #701 stays open.
