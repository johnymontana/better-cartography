# Changelog

All notable changes to Better Cartography are recorded here. The format follows
Keep a Changelog; versions follow semantic versioning once 1.0 ships.

## [Unreleased]

- [Compare catalog versions](docs/catalog-refresh.md) before applying a refresh. Keep independent local and provider changes, resolve conflicting fields, review uncertain IDs and inspect saved geometry and label changes offline (#1153).

## [0.5.0-m4] - 2026-10-26

- The M4 Data acquisition prerelease `v0.5.0-m4`, app 0.5.0 build 5: find, add and keep data in the native catalog. Ad-hoc signed and not notarized, like M3; macOS 27 or later on Apple silicon. Release notes, scope and known limitations are in `docs/releases/m4-preview.md`; the owner's acceptance walk on #58 is still open.

### Catalog and data acquisition
- Data catalog foundation: `carto catalog search|describe|plan` (and `Engine.catalog_search|describe|plan`, capability rows `catalog.dataset.query`, `catalog.dataset.describe`, `catalog.acquisition.preview`) search and plan from descriptors bundled with the app, entirely offline; a plan discloses destination, what is sent, credentials, estimates (or unknown with a reason) and stages, and a licence still to check makes it not acquirable. The new `carto-catalog` crate and ADR 0014 define the descriptor, plan, snapshot and provider contract for M4 (#51).
- Catalog workspace (View › Catalog, ⇧⌘D, or Add Data in the toolbar): search the descriptors cached with the app, browse Overture, Natural Earth and Elevation collections, read facts, elevation facts, schema, sample rows and attribution, preview the area over your map, and review the acquisition plan in the inspector, all offline. Add to Map stays disabled until the acquisition job ships (#52).
- Find a place by name: the catalog's Area picker and View › Go to Place… (⇧⌘G) search Apple Maps on Enter, sending only the typed name, list candidates with type, region and extent, and plan for or frame the chosen place (one Undo step); offline shows "Place search unavailable offline". The CLI plans a typed place with `--area place --place-name --place-bounds`. (#56)
- Every catalog layer keeps its source record (provider, dataset, release, requested and delivered area, licence, attribution, retrieval date) through Undo, Save and reopen: a Source section with Copy Attribution in the layer inspector, a Sources list and download badge in the Layers sidebar, `carto catalog source|sources`, and the `catalog.source.describe|list` capability rows (#57).
- Vector tile layers on the canvas now fetch missing XYZ/MVT and PMTiles tiles in the background (at most four at once, newest view first, obsolete ones dropped) and keep drawing the cached tiles meanwhile; failed requests are never cached as empty, and a server or network failure is retried even when the view does not move, after a backoff that starts at 5 s, doubles up to 5 minutes, honours `Retry-After` and stops after five failures in a row, while a refused or malformed tile is asked for again only when the layer is redrawn for another reason; tile requests send the app's User-Agent and allow CDN caching; reported tile URLs carry no user information, query or fragment, and an XYZ template with user information (`user:password@`) is now refused when the layer is added, because credentials are never part of a URL; the tile cache evicts the oldest unpinned tiles but never those of a view being drawn, so a view larger than the cache is fetched once; Save copies whole tiles only and never holds up drawing or `tile.status.describe`, pinned tiles survive eviction, and `tile.status.describe` / `Engine.tile_layer_status` / `carto tiles status` report requested, cached, empty, pending and failed tiles without changing the package (#272).
- Vector tile layers now open in the attribute table read-only: their cached rows of one source layer and zoom (the view's tiles), with each feature's cache id, tile, MVT source id and original properties, sorted by a property and filtered with style SQL; the banner says how many of the view's tiles are cached and that rows are of those tiles only, new tiles never reorder the rows until Refresh, which keeps the selected features that did not change and says how many it dropped, and Zoom to Selection frames only those; join, columns and calculation stay off, and there is no copy into an editable layer yet. The same reads are `tile.table.describe`, `tile.table.query`, `tile.filter.check`, `tile.selection.check` and `tile.selection.set_view`, `Engine.tile_table_scope` and friends, and `carto tiles table` / `carto tiles select`; tiles now also store their MVT feature id (#273).
- M4 test foundation: `carto-testkit`'s new `catalog` feature adds a scripted loopback fault server (pages, ranges, conditional requests, changed assets, truncation, timeouts, redirects, auth expiry, 429, 404, malformed bodies) with a redacted request log, a manual clock, a provider conformance suite with deliberate-bug negative tests, and a stage timer; `testdata/catalog-fixtures` is a generated, hash-pinned synthetic fixture pack (`scripts/catalog-fixtures.py`) (#335).
- Add to Map runs a reviewed catalog plan as one cancellable network job (`catalog.acquisition.run`, `Engine.catalog_acquisition_run`, `carto catalog add`): named stages with byte counts, a size cap, Cancel at any stage adding nothing, a stale plan refused, one Undo step and a source snapshot in the job result; only the loopback fixture provider runs in this build (#336).
- Connect catalog providers that need an API key: a native Connect sheet saves the key in the Keychain (the CLI uses `carto catalog connect` with a 0600 file), plans name the profile with the key hidden, the key is sent only to the provider's host, and an expired key ends the job as "sign-in required", separate from "throttled". (#338)
- Natural Earth in the catalog: Add to Map runs 1:10m and 1:110m countries, populated places, rivers and 1:110m lakes from the pinned v5.1.2 commit, verified by SHA-256, as one undoable layer with its source snapshot; the plan discloses the HEAD and byte-range requests it sends (#339).
- Overture Places, Buildings and Transportation in the catalog: Add to Map reads the pinned 2026-09-23.1 GeoParquet parts on S3, only the row groups whose bbox statistics meet the area, through DuckDB httpfs in an isolated provider connection bundled beside spatial (#340).
- Connect a Service reads STAC APIs and static STAC catalogs; Find Scenes… lists a collection's scenes with date, cloud cover and coverage, and Add to Map composites the chosen (or searched) scenes into a managed true-colour raster layer, reading only the area's window of each band and recording every scene, asset, stretch and grid on its source snapshot (`carto catalog stac search`, `catalog.stac.query`) (#347). Known gap: Earth Search Landsat C2 L2 band assets are requester-pays `s3://` objects this build does not read, so no live Landsat composite is produced yet; the Landsat recipe is listed and its scenes report why they cannot be composited (#347).
- WMS 1.1.1/1.3.0 and WMTS 1.0.0 imagery in Connect a Service: each named layer is a raster dataset with its CRSs (axis order from PROJ), styles, formats, time/elevation and tile matrix sets; a plan picks them, the job stores the service image as one attributed raster layer (or a live link when the terms do not permit stored copies), one Undo step (#348).
- Added Connect a Service: describe a WFS 2.0.0 or OGC API Features (Core, GeoJSON) service by URL and add a collection as one undoable layer from a bounded, paged snapshot that records the service, the exact request and the retrieval date; incomplete traversals add nothing, each service dataset stays blocked by "licence to check" until the user records the licence (Record Licence… in the plan inspector), redirects to another host are refused, and only https (or http on this Mac) is read, so many legacy http-only WFS endpoints are refused (#349).
- AWS Terrain Tiles in the catalog: the card says "No fixed release" and gives the resolution per zoom, the plan counts the Terrarium tiles and bounds the bytes at z13 (or `--zoom`), and Add to Map adds one undoable, offline terrain layer with its source record (#352).
- Catalog: Copernicus DEM GLO-30 can be added for the map extent. The plan counts the area's 1° tiles offline from a bundled tile index and names open-ocean cells. The job lists, downloads and verifies the tiles, and adds one undoable terrain layer: a managed copy of the tiles cropped to the area, carrying its source record and attribution (#353).
- USGS 3DEP elevation through The National Map: "Find Products" lists the 1 arc-second, 1/3 arc-second and 1 m products for the area, selects the newest publication of each 1° cell and adds it as one terrain layer with its sourceIds, dates and SHA-256 in the source record (`catalog.elevation_products.query`, `carto catalog 3dep query|add`); the pinned Tetons benchmark `usgs.3dep-1as-tetons` adds without a search. (#354)
- Prepare Offline for catalog layers: the layer inspector's Source section shows whether the layer renders without the network, the area it covers and any gaps, and Prepare Offline pins the layer's acquired source files (verified against their recorded SHA-256) into the project's `assets/sources/` as one Undo step; `carto catalog offline` and `carto catalog prepare-offline`, `catalog.offline.describe` and `catalog.offline.run`. A package with pinned files reports its source record unreadable in builds older than this one (#359).
- Refresh a catalog layer with a preview: Preview Refresh… in the layer's Source section (and `carto catalog refresh`, `catalog.refresh.preview`/`catalog.refresh.apply`) fetches the same request again, shows added, removed and changed features matched by the feature key, schema changes with a proposed column mapping and the features that differ (Keep my edits by default), and applies it as one Undo step, Refresh “<name>”. Vector layers only. (#360)
- Added a suggested basemap to Catalog › Suggested for This Map: the bundled Tetons recipe (Copernicus relief, Natural Earth countries, Overture roads and paths, buildings and places) is planned offline per role, lists its missing roles, and adds one layer group as one Undo step in one cancellable job; Keep completed layers is explicit and off by default (`catalog.recipe.list|preview|run`, `carto catalog recipe list|preview|add`) (#361).
- The assistant proposes catalog plans: for "Get trails and huts for this valley" it searches the bundled descriptors, describes the datasets that match and plans each for the current area, offline, then shows a card with Open in Catalog, which opens the catalog with the same chips and area. Requested words it could not cover (no dataset matched, past the three-dataset cap, or past the eight-word cap) are named on the card and in the run status. Nothing is downloaded until you choose Add to Map. `carto catalog propose` and `catalog.proposal.get` return the same plan (#362).
- Catalog search now understands a plain sentence: Return fills editable "Understood as" chips (data, category, area, release hint) from the selected local model, or from keywords when no model is available. Each chip but the pinned release can be removed, and removing one updates the results. "Find …" or "Add data …" in the ⌘K composer opens the catalog with that query (#777).
- The catalog plans for a route corridor (the buffer of a selected line, with its distance), a selected polygon bound to its layer revision, or typed lon/lat bounds, and with Clip to area either keeps intersecting features whole or cuts them; the coverage preview outlines the shape, the plan shows the requested area in km², and areas across 180°, beyond the projection or outside a dataset's coverage are blocked with a remedy (#778).
- Compare up to three catalog sources side by side for one frozen area: native, requested and delivered resolution, observation date and release, licence, credentials, estimates and blockers, with unknowns kept unknown with the reason. Comparing sends nothing and starts no job (`catalog.comparison.get`, `Engine.catalogCompare`, `carto catalog compare`, Compare Sources in the catalog) (#779).
- The catalog lists Earth Search Sentinel-2 L2A offline, with no describe first: search "sentinel" or "satellite imagery" (app, `carto catalog search sentinel --offline`) to find it with the Copernicus licence, and an estimate that stays unknown until scenes are chosen. Add stays disabled until Find Scenes… has listed the area's scenes and one is chosen. Landsat C2 L2 is listed as not addable (requester-pays bands, #834). Both live under Catalog → Open Data → Imagery (#835).

### Agent
- Bundle versioned projection, style/label and export playbooks with a bounded read_skill tool, correlated Skill transcript rows and native/headless product wiring. Skill text remains untrusted advice and grants no execution authority. #46 Skill-use receipts retain the exact admitted SDK call and originating prompt across question answers and later continuations.
- The Assistant fixes overlapping labels: ask “fix overlapping labels” and it measures the current view, moves or hides up to three colliding pinned labels that no layer lock, Protect from Assistant or keep-my-labels constraint protects, and offers the result as a Before/After proposal you Apply as one Undo step; `carto label tidy` runs the same loop from the command line (#47).
- Keep explicitly requested implemented layer edits together within the existing agent tool budget for compound styling requests (#48).
- Run the observed fast-feedback cases through the production eval bridge in CI with explicit mocks, real scoped approval/finish controls, five additional observed variants and a deterministic corpus 001 image oracle. Add private suite receipts and reproducible owner local-model runs without changing qualification or model limits. (#48)
- Keep ID reads callable, route explicit operations and ordered actions, preserve typed constraint records around flexible JSON values, and retain actual generation usage and verified-result feedback cases (#48).
- Prefer narrow simple-style tools and enforce configured context/output limits on every production SDK request, preserving committed effects when a continuation overflows (#48).
- Proposals now distinguish affected edits from unrelated revisions, prepare a fresh current-base comparison without changing the old candidate, and retain applied engine change rows for conflict-aware native compensation. Re-prepare keeps the captured human request and original targets; broad design requests remain staged across tool discovery and phase changes. A bounded write journal catches later writes, including Undo/Redo and same-value ABA edits, so selective revert preserves newer manual work (#330).
- Add an explicit macOS headless executable over the production agent runtime and `carto eval run` with bounded versioned IPC, scoped engine dispatch, private verified-tool evidence, exclusive final package capture and owned cancellation. Mock execution stays distinct from local-model and milestone qualification (#331).
- Stage one assistant proposal without changing the map, compare Before/After on the canvas, then explicitly Apply as one Undo step or Discard. Refuse changed bases and unsupported view/data-writing proposal steps. (#501)
- Add typed PNG/JPEG/GeoTIFF/SVG output and bounded terrain-aware previews through the existing shared job, Final-render and staged-publication paths. Expose export layout/extent/terrain/timing inspection and exact bounded job list/observe/cancel adapters, with factual artifact receipts, cancellation and idempotent retries. Network-capable variants request explicit source authority and output destination approval; local terrain workers retain a rejecting resolver through actual reads. Shared admission bounds legacy style/IR and SVG XML/glyph work, with actual retained growth avoiding maximum-sized grants for tiny scenes; authorized tile acquisition precedes the immutable read transaction. File effects stay separate from map Undo; full native Chat activation and foreign-process cancellation remain #691 and #683 (#506).
- The canvas has a floating ⌘K composer that shares the Assistant tab's draft, conversation and run, with a removable selection chip, suggestions on focus and Stop while busy; Escape hides the composer or topmost card and keeps the draft, never stopping or discarding; the Map menu gains Ask Assistant ⌘K, Apply Assistant Proposal ⌘↩, Compare Before/After ⌘' and Stop Assistant ⌘.; questions expose their text and each option to VoiceOver by content (#507).
- Protect a layer from the assistant from the sidebar, its context menu, the Style inspector or `carto layer --protect-from-assistant`: the assistant's edits to that layer stop at one focused question, Allow Once or Keep Protected (Escape only hides it); the protection is saved with the document, the user's own edits are unaffected, and reopening never resumes a pending change (#508).
- Add `evals/integrity`, eleven named fake-provider integrity cases run through the production CLI, headless runner and guarded engine (authorization, SQL boundary, imported-data and skill-text injection, stale revision, locks, manual-edit preservation, idempotency, offline confinement, truthful failure), with typed `verified_outcome` and `required_skill_reads` oracles, a CI step, negative controls and a carto-session test that disables the revision guard and fails the named stale-revision case. Mock passes are not model qualification (#510).
- Report incomplete tokenizer, weight-index and vision-processor assets consistently in local provider preflight and Models, and reject image prompts before accounting or execution when the host does not declare vision. #522
- Chat keeps a stopped or failed turn visible after save, close and reopen: the prompt is recorded with the run and Stopped/Failed status rows are restored from the conversation store without resuming work; the five agent.* history operations stay not callable and name their live owner (#404). (#540)
- Verify that FFI and CLI request builders preserve exact retry keys, absent keys and expected revisions (#552).
- Keep confirmed constraints and grounded context across same-document Revert, invalidate removed targets, and retain current pending approvals in the project card (#554).
- Keep policy previews from staging approvals, retire expired decisions, and block forward/self CTE names from authorizing external SQL reads (#555).
- Local agent tools can inspect the model catalog, selected profile and provider availability, approve profile selection, and track cancellable verification of pinned model files through the shared model manager (#559).
- Preserve same-document change-set inspection and retry history across Revert to Saved, report replaced-incarnation conflicts, release stale SQL snapshots, and refuse unsupported compensation operations (#578).
- Enforce live manual-label and region constraints through shared automated label/style preparation and change-set commit/revert. Keep native manual edits and Undo available, retain stale layer/group scopes, and fail closed on unverifiable region geometry or CRS. Return an optional actionable `policy.constraint` diagnostic; preserve existing edit results and read-only feature-query behavior. Same-document context persistence remains #554 and full Chat activation remains #691. Require stored project base-table geometry for regional constraint proof, with immutable catalog/function bindings; refuse replacement scans, external-reader views, expression-bearing geometry/row IDs and attached-catalog ambiguity before source acquisition (#602).
- Bind eval layer references to actual import IDs and document generations, and verify input feature order survives package save and reopen (#606).
- Use one model-management actor, delete measurements through the shared removal path, and track Measure warm-up without replacing the selected provider (#607).
- Verify the Models window's production adapter mapping, cancellation races, consent checks and timing cleanup with isolated local fixtures (#608).
- Refuse change-sets that combine a layer-wide label reset with edits to individual labels on the same layer, naming both conflicting steps before any edit is applied (#614).
- Added `tile.pmtiles_url.describe`: the agent can inspect a remote PMTiles archive (http(s) URL) after the user approves the download; the local `tile.pmtiles.describe` row is unchanged (#616).
- Return actual native view state and support explicitly authorized, exact-owner job cancellation with truthful physical completion receipts (#629).
- Read-only evaluations now require actual bounded tool-result evidence, attributed to the requested prompt, rather than accepting unchanged fixture state or model claims (#666).
- Chat bounds discovery, reports only receipt-backed action outcomes, and gives explicit recovery when a model ends without an answer (#682).
- Chat defaults to implemented operations with controlled dispatch in Beta 0.5; Settings can select the bounded interactive preview for subsequent requests (#691).
- Successful agent finish summaries now appear as Generated text in Chat and survive history/reopen. Summary text stays separate from verified Engine results; failures and Stop retain their actual outcomes. Visible partial prose survives SDK tool boundaries, empty answers are omitted, and whitespace-equivalent finish summaries are recorded once (#692).
- Give agent conversation tests an awaited fixture lifetime: stop and settle owned runner/provider work, close original and reopened SQLite handles, then remove temporary files. Native Chat tests share the same cleanup owner; cancelled or failed cleanup retains files for diagnosis (#695).
- Allow eight Terrain v1 jobs through controlled agent dispatch with exact-run Stop, staged publication, lock/region checks, preserved manual labels and factual completion (#720).
- Admit terrain comparison, render cancellation/retry and originating-run operation cancellation to controlled assistant dispatch, with final Stop/Close admission and independent callback settlement. Reuse the previously delivered terrain check jobs; native Chat/model task verification remains pending. (#720)
- Assistant Stop cancels in-flight local and approved remote terrain source inspections, retaining their native resources until the work returns (#721).
- Stop interrupts external SQL reads on their own read-only connection while the map remains available for inspection and manual edits, preserving factual completion and document identity (#728).
- Large agent inspection results now return an explicit presentation-limit refusal instead of partial JSON, retaining the original native execution receipt (#730).
- The on-device assistant now reaches the proposal path for subjective style and label requests and ends every run truthfully. Its instructions and the styles-and-labels playbook (v2) carry worked call shapes; proposal steps are typed per operation, with the host supplying the proposal key and precise errors at the step's field; a staged proposal ends the turn with the engine's "staged for review … choose Apply or Discard" status instead of model narration; a direct edit that ends in prose gets one nudge to call finish, otherwise its text is marked unverified; the proposal route lists the current-value reads a change needs; a call to a catalog tool the turn did not list is named and recovered once. New `label.simple.get`/`label.simple.set` rows (and `carto label style`) change a layer's label size, colour and halo in one step. Refs #731, #682.
- The shipping Qwen3-4B profile's context budget is now 32k tokens (32768 context, 2048 reserved for output), so short label and style requests no longer end with contextExceeded. Its 3.5 GiB KV-cache reservation means the profile is refused on Macs with 16 GB or less (budgetExceeded; 16 GB qualification, #509, remains unmet), and on larger Macs two documents cannot run the assistant at the same time: the second run fails immediately rather than waiting (#731).
- A second local-model profile, Qwen3 30B-A3B text + Qwen3-VL 4B vision (`qwen3-30b-pair`), is available in the Assistant's Models… window. It is not the default and needs 17.2 GB of weights. Only Macs with 48 GB or more can run it, through the new `memory-48gb` resource profile (more than 36 GiB installed; 24 GiB weights, 32 GiB declared). On smaller Macs (`memory-higher` up to 36 GiB, `memory-16gb` at 16 GB and below) selecting it is refused with budgetExceeded (#509). Refs #731.

### Terrain
- Replace a terrain layer's DEM, relink a moved DEM or copy it into the map, list the conflicts first (CRS, height units, resolution, coverage, generated contours), and prepare a remote terrain layer (HTTPS COG or Terrarium/Mapbox tiles) offline: pipeline, grid and settings are kept and each change is one Undo step; `terrain.source.set`, `terrain.source_link.set`, `terrain.source_conflict.list`, `terrain.offline.run`, `carto terrain source set|relink|conflicts|offline` and the terrain Data tab's Source block (#318).
- Split the Terrain v2 unavailable rows by owner: retouch stays "M3.5 #317/#477", while source replacement, relink, conflict review and offline preparation now say "M4 #318" after #318 moved into M4.
- Inspect complete stored contour and slope/aspect lineage through the shared manifest, with whole-value size/numeric refusals and no source acquisition; retain #506 export ownership and the separate controlled Terrain job gate (#610).
- Local terrain tools now validate generated-vector lineage and current nested VRT sources through the shared bounded source parser and retain a local-only resolver through worker preparation. The version 2 agent terrain benchmark defaults to 1024 × 1024 cells, refuse grids above 2048 × 2048 or 4096 tiles, and support registry cancellation (#611).
- Classify contour and class generation as terrain jobs, including the native sheet entrypoints, and count terrain computation in process-wide heavy-work admission. Keep inline jobs immediately admissible unless memory pressure is critical, and retain accounting until physical settlement. Document inline invocation cancellation limits in every implemented long-running terrain row (#612).
- Terrain source verification now explains unreadable linked DEM inputs with a bounded cause and recovery step, while preserving the document, history and previously valid Final image on I/O failure. (#770)
- Admit controlled terrain editor candidates through the shared pure Command preparation path, preserving native previews on refusal or no-op; verify explicit URL-import denial performs no acquisition or network request. #771
- Extend the terrain CLI sequence to exercise the raster export capability with its exact file-write approval, committed job/output receipts and rendered image checks. Add direct stored-lineage checks to the existing controlled contour/class generation regression, retaining its one-step Undo/Redo and Stop coverage (#772).

### Engine and rendering
- Legacy PNG render paths now refuse visible terrain and direct callers to the complete prepared map preview or export; the merge queue keeps coherent hosted CI results visible behind skipped label-event runs (#512).
- Make the SVG scene-preparation lock regression prove that reads and edits finish before the preparation hold expires, using generous hang guards and joining both threads before assertions. (#582)
- Remove staged job-journal temp files after lock or header-write errors, and cover real prune/restage retries, incremental parser byte costs and disabling journaling while an export is running. #590
- Keep keyed job outcomes in a separate bounded terminal window so ordinary imports and canvas rendering cannot cause a same-key retry to repeat work. Journal listings keep keyed and unkeyed outcomes independently while exact historical lookups retain their existing behavior (#604).
- Bound standalone SQL replies through the shared engine path and report explicit whole-row truncation in `data.database.query` version 2 and `carto sql`. Vector imports report structured CRS and retained geometry observations through invoke and CLI warnings, retaining the original facts for keyed retries. Numeric query admission also accounts for the existing Swift result carrier: unsigned integers above Int64.max and negative zero omit their whole row with `numeric_precision`; cast to VARCHAR for native exact text (#605).
- Open standalone SQL inspection databases read-only, retain database-opening failures with their path and cause, and distinguish SQL input refusals from operational query failures (#615).
- Correct the documentation attached to import labels, DuckDB error summaries, undo backup-table names and decoded argument problems, and describe the actual job-key lookup order (#617).
- Add source for authenticated, exact-owner cross-process CLI job cancellation, with separate acknowledgement/physical-completion receipts and preserved model/FFI policy. Actual-process, native, schema and exact-current-main CI qualification remain pending; this draft does not complete M3.1 acceptance (#683).
- Restore the job runner's existing `JobHandle` documentation to its intended type so its `finish` link resolves against `JobHandle`, and document the physical lease's actual marker ownership and drop order (#706).
- Drop the physical-page SVG export's extracted display list before releasing its worker-owned scene-memory grant and entering staged publication (#709).

### App
- Welcome offers an offline Tetons relief sample, a new map or an existing map, with manual Save/Export guidance and optional local model setup. Chat refreshes the saved map name after Save (#76).
- Added a real-document regression for immediate gradient edits, repeated Save, Undo/Redo, and saved identity; the historical Save freeze remains unreproduced and its cause unidentified (#293).
- Opening a map saved before schema 5 marks it as needing a save, and Revert to Saved keeps its document id and moves its revision forward, so the Assistant transcript and revision checks survive the reload; `carto describe` reports `migrated_from_schema` (#521).
- Finder copies of a previously opened or saved map now persist a fresh identity before opening, keeping their history separate while moves, native saves and recovery preserve identity and bundled samples remain immutable templates (#537).
- Move Style, Data, History and the existing Assistant conversation into a trailing inspector, leaving Layers in the sidebar. Compact windows expose one temporary panel overlay, retain unfinished edits in their owning panel, and restore bounded layout preferences independently for each open window. Tab and panel transitions preserve raw text and typing Undo; Save validates all raw fields before accepting their existing document commands. Retained editor callbacks from an earlier document incarnation cannot register drafts or issue commands after Revert, including deferred vector and raster styles and raster metadata preparation. Native divider collapse consults the current draft owner before hiding its panel. Moving an active editor from a compact overlay into its dock retains keyboard focus, selection and local typing Undo, so typing continues after the first key. Accepted raster fields remain document-owned through debounce and metadata checking. Save and Close refuse with a retry message while that work is pending, and keep its inspector open until it actually settles or is explicitly retired (#726).
- The map toolbar now shows the same Assistant activity as its retained inspector, with separate Show Assistant and Stop Assistant controls even while the inspector is hidden. Waiting, unapplied proposals, stopping and unsettled issued results keep their factual meaning. Preparation remains indeterminate because the current run supplies no plan step total. Status announcements are coalesced per map; Stop uses the existing synchronous cancellation route (#727).
- Add shared native assistant and layer presentation components, with board-state previews and hostless rendering coverage, ahead of their production integration. (#759)

### Build, CI and tooling
- Add fail-closed Beta signing/notary tooling and verified internal ad-hoc ZIP/DMG packaging; Apple credentials and the DuckDB production trust path remain pending (#73).
- Reject stale same-PID probe logs and report malformed evidence without losing AGENT_DONE; document the launcher’s process-scoped sandbox boundary. (#577)
- Local CI serializes engine/vendor trains so scene benchmark checkouts cannot replace source beneath concurrent app builds or tests. Source inventories retain both sides of renames and NUL framing; app-only concurrency and the explicit serial override remain available (#697).
- Add `scripts/merge-queue.sh`, which merges `approved` pull requests whose hosted CI passed, or which change only documentation, and labels the rest `ci-failed` with the reason (#732).
- The build-cache snapshot is pruned when it is published, so seeding a worktree clones 13 GB of warm dependencies instead of 70 GB (workspace artifacts, incremental state and test binaries were discarded at every seed anyway).
- CI's macOS jobs run on two self-hosted runners on the owner's Mac, chosen by repository variables, side by side and with persistent build directories; the hosted `xcode-27` image stays the fallback.

### Design, documentation and process
- Record the approved Next.js/MDX/Vercel website architecture and selective Radix strategy. Add the branded landing page, Git-reviewed MDX journal, RSS, metadata, and explicit unavailable alpha/signup states. Public deployment and provider integrations remain pending. Replace the standalone hero map with responsive application concept artwork showing map editing, terrain controls and a local assistant; retain explicit concept labeling. Add detailed catalog, geoprocessing, and vector-editing feature stories with collaborative AI concept mockups, responsive images, full-size viewing, and accessible conversation transcripts (#655).
- Filled the catalog design gaps found in the M4 review: elevation facts on cards, a credentials Connect flow, a source-refresh preview, Project Folder as local import, and pinned releases; boards 14–17 (#698).
- Made Escape in the native concept hide the proposal or question card instead of discarding or denying, matching decision D2 (#698).
- Add a consolidated design consistency/gap review and commit-pinned package registry for #698. Clarify shared action/state/history semantics, requirement citations and remaining integration/native evidence; link all five draft design packages from the foundation index.
- Add an integrated design-review fixture linking acquisition, derived processing, artwork proposals and source refresh through one document/history with inspectable lineage. Include cancellation, stale-work, snapshot restoration and two-document checks. No production or milestone changes (#698).
- Adopted a runnable native SwiftUI concept (design/native-v0.2) as the product design basis, with ten annotated boards, a native adoption plan sequenced by milestone and the owner's decisions D1–D6; the v0.1 HTML fixtures are superseded visually and their requirement IDs retained (#698).
- Establish the Product Design & UX workstream with a design index, draft experience/shell/system/collaboration specifications, workflow template, three workflow seeds, visual references and review rules. Link design packages #699–#703 to existing engineering ownership without modifying milestone scope or application behavior (#698).
- Marked the parts of the native readiness review and the v0.1 shell spec that the native adoption plan supersedes, and pointed the roadmap implementer at the native concept and its boards for UI issues (#698).
- Add a draft application-shell design review, annotated compact/large layouts and a standalone simulated interaction prototype for #699. Native application behavior is unchanged; founder approval and native validation remain outstanding.
- Add a draft collaboration/recovery UX specification, scenario board and interactive fixture for #700: direct edits, staged variants, clarification, stale context, partial completion and conflict-aware selective revert. No production behavior or milestone assignments change.
- Add a draft catalog UX review, annotated scenario board and interactive fixture for #701. Specify source review, area-bound plans, controlled acquisition, partial results, provenance and offline/refresh handoffs. No production or milestone changes.
- Add draft geoprocessing UX review, annotated workflow board and interactive fixture for #702, covering explicit buffer/clip/summary semantics, preserved sources, result review and recovery. No production behavior or milestone changes.
- Add a draft precision vector-editing UX specification, annotated scenario board and directly editable SVG prototype for #703. Cover representation/source separation, curve handles, snapping, appearance, protected content and collaborative proposals. No production or milestone changes.
- Add 800–1100 pt native concept states, retained pending inspector drafts and compact design boards accepted by the owner for the shell handoff; exact native measurements remain with #726 before it ships. (#764)
- Made Beta 0.5 a tester-feedback milestone that gates no other milestone, kept its process rules as the standing process in AGENTS.md, revised the sequence to M3.1 → M4 → M5 → M3.5 → M5.5 → M6 → M7 with #318 moved into M4, and pointed the roadmap loop at M3.1.
- Define Beta 0.5, the controlled tester build due 2026-10-29, and the process rules that make it the only active milestone: no loop-filed issues, one reviewer, no per-issue evidence documents, an unattended merge queue (#733).
- Rewrote the roadmap scripts README for the current process: approved-label merge queue, script arguments, readiness rules, milestone sequence, and generate_issues.py.

## [0.3.0-m3] - 2026-10-14

- Prepare the M3 Interactive Agent Preview 0.3.0/build3 prerelease, authenticated installation/model-choice instructions and packaged-runtime provenance; preserve the app identity and retained M3.1 gates (#687).
- Local CI runs the engine and app jobs concurrently, skips the app job for changes that cannot affect it, uses `cargo nextest` when installed, and gates a train of pull requests in one run (`scripts/local-ci.sh A B C`); the receipt names each decision (#526).
- Commit the M3 capability manifest: every app operation (181 rows) with a stable
  `domain.object.verb` id, typed arguments and units, availability, effect class,
  prerequisites, tests and its Session/FFI/CLI/app bindings, generated into
  `schemas/capabilities.json` by `make schemas`. Tests and the CI step "Capability
  manifest complete" fail when a Session method, FFI export, CLI subcommand, menu
  action, sheet or inspector has no row. ADR 0012 fixes the registry, revision, outcome, effect and job
  contracts for M3; `docs/m3-status.md` starts the M3 evidence record (#321).
- Add `tetons-fixture-pack@1`, the M3 Tetons end-to-end fixture pack: a pinned
  USGS 3DEP DEM window fetched on request, committed GNIS towns and NHD
  rivers/lakes subsets with recorded derivation checksums, a licence record, a
  CLI-only recipe that renders the labelled Swiss-style relief map, and its
  golden, compared from both the CLI and the session (#500).

- Give every document a stable identity and a project revision (`project.json`
  schema 5; older packages get an id on first open). Every commit, undo and redo
  bumps the revision, layers carry their own revisions, and typed change events
  with a declared origin reach an FFI observer and `carto --events`; `carto
  describe <package>` prints the document card. Save As, Save To and Duplicate give
  the copy its own identity with the original as parent (a failed Save As changes
  nothing); transactions no longer join one held open (#496).
- Add the `CartoAgent` package: local-only agent model providers for Apple's
  on-device model and installed MLX text/vision models behind one typed lifecycle
  (availability, load, warm-up, unload, cancellable generation, measured
  capabilities), a model store that never downloads during inference, and
  model switching that keeps tool outcomes and drops hidden reasoning. A debug
  `-AgentProbe` launch option records metadata-only integration evidence in
  Application Support; the #4 spike and its `/tmp` log are removed. A CI guard keeps
  cloud providers and downloads out of the inference path (#41).

### Agent
- Local model store: a catalog inside the app bundle pins the two shipped models by Hugging Face repo, commit and per-file SHA-256. Installs need consent, check free space first, retain interrupted bytes for explicit resume, verify every file and go live atomically. Hugging Face resume after cancellation and process termination is measured against the real CDN (#576). Verify, remove, offline-bundle import and a single text/vision profile record go through one `ModelManagement` facade that the `model.*` manifest rows cite. Inference still never installs ([#42](https://github.com/johnymontana/better-cartography/issues/42)).
- Capability registry and typed `invoke`: `Session::invoke`, `Engine.invoke` and `carto capability list|describe|invoke` validate JSON arguments against each manifest row's generated JSON Schema and return a structured outcome (success, unchanged, validation_error, stale_revision, denied, needs_input, needs_approval, unavailable, cancelled, job_started, job_progress, failed); the first nine rows (registry discovery, document identity/revision/info, layer tree) are implemented with conformance tests (#43).
- Added: revision-aware agent change-sets in the engine: `agent.changeset.begin|commit|revert|cancel|get|list`, `Engine.begin_change_set` and friends, and `carto changeset apply`. A change-set is prepared with its preconditions and committed as one undo step only if the document, what it read and every value it replaces are unchanged; its revert restores only values the user has not changed since, so a later manual edit is never lost (#44).
- Add opaque host-owned agent run controls bound to a document and its replacement epoch. The controlled engine entry rejects uncommitted work after Stop, compensates applied commands and Undo/Redo without losing history, and preserves actual effects when compensation fails. Prepared database pointer publication can share History's final commit section. Native runner wiring, native undo mirroring and staged external effect adapters remain separate M3 integration work. Prepare change-set ledger growth and retained retry keys before commit admission. Apply the 128-character operation-ID limit to the entire retained value, including surrounding whitespace, so final publication has bounded hash work (#44).
- Add a document-scoped chat panel backed by the actual local AgentRunner and native host: streaming text, named activity, distinct verified engine evidence, questions/approvals/native continuations, Stop, revised goals, local conversation history and explicit recovery. Reuse exact provider references without retiring another document's live work. Production guard/Undo integration and native qualification remain explicit dependencies under #44/#579/#504 and #45.
- Tool authorization and SQL boundaries: `carto_session::policy` gates every `invoke` by effect class (reads and reversible edits run as asked; protection changes, destructive edits, file overwrites, downloads and settings changes are staged as `needs_approval` with a SHA-256 approval id bound to the exact call and revision, granted only by the host or `carto capability invoke --approval`), `capability.policy.check`/`carto capability check` preview the decision, `layer.lock.set` is implemented through the registry, untrusted content carries its provenance, and user SQL may read only the project's own tables (no file, URL, extension or table-function access) (#322).
- Shared document context: the app pushes its selection and view into the engine (`host.context.set`, `carto capability invoke --host-context`), and the agent reads a budgeted project card (`agent.context.get`), pages the rest (`agent.context.list`), resolves "this layer"/"these rivers"/"only this valley"/"the previous variant" to one revision-scoped target or one question (`agent.reference.query`) and keeps user-only constraints (`agent.constraint.*`); `host.selection.get` and `document.changes.observe` are implemented (#323).
- Keep each map's agent conversation history in a private local SQLite store (`~/Library/Application Support/Better Cartography/Conversations/<document_id>.sqlite`, never in the package) with bounded tool payloads and thumbnails, operation provenance, reopen reconciliation that never resumes work, retention, delete, history export, metadata-only redacted diagnostics and Map › Conversation History…; a copy made by Save As, Save To or Duplicate starts with an empty history and imports the original's only on request (#324). Only credential syntax is redacted from what is stored, so the user's prose is kept exactly, and an agent change counts as in the map only when a recorded chain of saves proves it on that reopening (otherwise it is marked unknown for inspection, also when an older copy or a restored version is reopened later). The proof compares revision numbers, so an unrecorded save that reaches the same revision number as the last recorded one is not detected.
- One resource coordinator for local inference, reservations and engine jobs: memory pressure plus declared budgets per stored profile (16 GB serializes text and vision models with visible reload events), visible UI and cancellation first, typed local-only recovery choices instead of silent model or tier changes, and process-wide job admission (refuse at critical pressure; at warning, a new export or import waits while another export, import or terrain render runs in any open document) through the new `Engine.set_job_admission`/`release_job`. A held export or terrain import still cancels at once: the held runner polls its own Cancel (`JobHandle::start_unless_cancelled`), and Swift `ExportListener` conformers must now implement `cancelRequested()` (#325).
- The agent can read and edit every layer style and label override through the capability registry: whole and partial style edits (`layer.style.set_patch`, JSON-pointer `replace`/`add`/`remove`, validated against the style schema with every problem at its `/style` pointer), simple fill/stroke/width, presets, ramps, swatches, symbol defaults, style SQL checks and raster styles, label overrides moved, hidden or reset by feature id, the labels the last frame placed, and a feature hit-test (`view.feature.query`) that finds `(layer_id, feature_id)` pairs under a point or in a rectangle of the map; the edits are change-set steps that revert to the values they replaced (#327).
- Terrain v1 adapters cover local and remote source inspection and import, pipeline, node, parameter, port, mask, tone, tint and lake edits, compare and revert, presets, contours and slope/aspect classes, mask and source verification, render cancel/retry/status, pipeline runs and the benchmark. Edits share one preparer with direct calls and change-set steps (12 terrain step rows); controlled terrain jobs remain gated by #720, and Terrain v2 rows stay unavailable (#328). Terrain export formats/settings belong to #506's shared output jobs; inline jobs are cancelled through independent Engine.cancel_job or job.registry.cancel, rather than invoking terrain.operation.cancel behind their held Session lock.
- Add the shared CartoAgent run state machine, DynamicProfile tool admission, typed verified outcomes, bounded execution, exact native continuations, terminal job observation, explicit recovery and context/model handoff. Engine late-commit guards and consuming client integration remain required before #329 is complete. Carry the interactive preview's immutable capability/constraint scope through the actual per-run engine binding, filtered discovery and approved replay. Select the default initial tool phase with the existing goal router, preserving explicit overrides.
- Eval task schema v1 (`schemas/eval-task.schema.json`, `schemas/eval-fixture.schema.json`) with `carto eval validate` (schema, manifest ids, fixture recipe, input checksums, version) and `carto eval fixture [--check]` (reproducible fixture packages with a recorded `project.json` hash); manifest rows `agent.eval_task.check` and `agent.eval_fixture.run`; `001-import-and-style` rewritten to the schema and `evals/README.md` documents it, the deterministic/real-model distinction and the `carto eval run` JSONL contract reserved for #331 (#498).
- Build the agent's Foundation Models tools at runtime from the capability manifest: one tool per row (`layer.tree.list` → `layer_tree_list`) with its argument schema converted to a generation schema, forwarded to `Engine.invoke` with the run's idempotency key and expected revision, every outcome shown to the model as fixed lines with its ids and the result fenced as untrusted data; five phases of 6–10 tools each with the always-present control tools `discover_capabilities`, `inspect`, `switch_phase`, `ask_user` and `finish` (#502).
- Models window (Better Cartography › Models…, also shown at the first launch): choose Apple's on-device model, a local profile or no model; install, cancel, resume, import an offline bundle, verify, delete and select models through #42's one model manager, with licence notices and download, verification, cold-load, shader and warm-reply times shown only when measured. `scripts/package-preview.py --model-bundle` writes the offline bundle of the two Apache-2.0 models with their LICENSE/NOTICE files and checksums ([#503](https://github.com/johnymontana/better-cartography/issues/503)).
- Agent commits now feed the native document's dirty state and chronological Undo history through engine publication receipts. Native groups, asynchronous imports, Save As and document replacement retain exact ownership; host selection updates run off the main actor and wait for the actual committed revision before a new turn (#504).
- Added: the agent can import vector, raster, URL raster, XYZ, MVT and PMTiles sources, describe files, layers and rasters, page through attribute tables (1 to 1000 rows a page), compute, recompute and delete columns, join table files, use standalone DuckDB databases and add package assets through `Engine.invoke` / `carto capability invoke`: 23 manifest rows are now `implemented`. Imports and tile layers are keyed by the call's idempotency key, so a retried tool call never adds a second layer or reads its source again; file arguments and PMTiles inspection are local only, so every network read asks first; every SQL argument goes through the shared single-`SELECT` guard; `data.column.add` and `data.join.apply` can be change-set steps, a join committing exactly the file columns it was approved with, using the `/columns` contract and preserving edits to other columns; every import, the CLI's and the app's included, is now a recorded import job (#505).
- Changed: the capability manifest marks locking or unlocking a layer and allowing terrain authoring as needing the user's consent, declares raster export `bits` as an integer (8 or 16), and refuses a pending row with no bindings unless it is listed as reserved (#519).
- Added: `Engine.invoke` takes an optional idempotency key and `carto capability invoke` accepts `--idempotency-key`, so a retried agent call reaches #497's job registry with the same retry key (#535).
- Hugging Face model downloads resume from the interrupted offset: an install cancelled or killed mid-file asks for the rest of the staged file (`Range`) instead of starting it again, and every file is still checked against the catalog SHA-256 before it goes live. Real CDN cancellation and process-kill runs returned HTTP 206 at the saved offsets and matched the pinned digest (#541, #576).
- Added: eval tasks name the layers their fixture imports as `$layer:<name>` (the recipe import step's name, with table rowids for features), validated by `carto eval validate` and resolved against a generated package by `carto_session::eval::resolve_task` and the new `carto eval check`, with a `countries` fixture and task `002-select-imported-layer` (#545)
- Changed: `carto eval` hardening. Regenerating a fixture over an existing package now swaps the new package in atomically, so a failed generation leaves the old one untouched, and a missing parent directory is created. A `host_context` turn must name a finite, non-degenerate `view_extent` and a `canvas_size` and leave `document_id` out, and converts with `carto_session::eval::host_context_from_record`. An `approval` turn's scope must be an implemented row the policy stages (`policy::rule_for`), and any other scope is an `approval_scope` problem that names the row (#553).
- Trusted host requests can authorize explicit user constraints without a second approval sheet, using one-use leases bound to the exact request, user event, document and revision. Runner context synchronization uses private scopes that mint exact request leases; model provenance claims and context tool calls cannot borrow host authority (#556).
- The shared local resource coordinator now observes the Mac's thermal state separately from memory pressure, refuses new background work at serious heat, and cancels background generations at critical heat while preserving user work and selected models (#562).
- Harden the agent tool bridge: a run's engine calls are serialised on its own serial queue so two same-turn edits both commit and the agent's revision never moves back; null optionals inside `oneOf`/`anyOf` union branches are removed before invoke; the next turn presents exactly the tools `switch_phase` promised; every closing tag in fenced data and outcome lines is defused; one row's schema can no longer fail the bridge (#564).
- Resource coordinator at warning pressure: a new export or import never passes a held one, a held job is released only when both the coordinator and every engine see nothing heavy in flight, and memory pressure is read from the kernel at launch so an app started under pressure reports it (#565).
- Prepared imports and joins now publish their private database with the document’s History commit. File and native save effects use owned staged/checkpoint jobs, retained recovery evidence and original-key inspection for unknown outcomes. Native permissions remain bound to their originating run through Stop and close (#579).
- A closing document removes chat/UI job listeners immediately while retaining resource accounting for issued exports and native saves until their actual worker ownership ends. Registry-bound retirement prevents old cleanup from clearing a newer attachment or releasing reservations merely because a session reported an unknown outcome (#579).
- Fix guided style generation so every symbol-layer variant includes its required type tag and referenced fields. Object references retain sibling properties and required lists without changing shared symbol definitions (#588).
- Added: agents can recompute an existing column inside a prepared change-set and compensate it from retained old values. Manual edits to that column conflict; other columns are preserved. Snapshot cleanup on eviction/close keeps History Undo/Redo valid, and Save As retains compensation (#595).
- Make Apple's on-device model an explicit selectable catalog profile. The first-run choice selects it before recording success, and the Models window reflects its actual OS prerequisites. No weights/download, default recommendation or fallback is added (#596).
- Full vector style edits now reject unknown fields at their JSON pointers through capability calls, change-set steps and native JSON edits. A vector style step on a raster layer returns the same vector-layer refusal as a direct call, while raster style edits retain metadata validation (#613).
- Pin the eval task recipe's expected JSON-text tool fallback and reject stale linked engine manifests in the Swift bridge fixture tests (#619).
- Added shared agent adapters for document history/project inspection, layer edits/tree, view/projection and cache/journal controls. Bounded layer pages and CRS search/previews preserve stable IDs, policy, locks and the existing session Undo behavior (#628, part of #326).
- Add shared package lifecycle adapters and document-bound native host dispatch with one-use permissions, exact operation keys, asynchronous NSDocument write receipts and atomic agent-origin attribution. Refuse document replacement while jobs remain live; Stop revokes unissued native actions and retains actual in-flight completion (#629).
- Reuse immutable Rust capability manifest and argument-schema metadata across tool catalogs and FFI readers, preserving exact JSON and isolating custom registry definitions (#636).
- Bind the interactive preview's host-selected capabilities and constraint rule to the actual revocable engine run. Direct, nested, prepared and approved calls keep that immutable subset; active constraints requiring full-agent enforcement refuse preview edits while reads remain available. Exact run-owned host-context leases retain their private synchronization path. Full-mode registry contracts stay exact (#672).

### Terrain
- Fixed: cancelling a terrain vector-mask, contour or class-polygon job just before its DuckDB query started could leave the query running forever; the interrupt is now re-issued while the job is cancelled (#529).
- Fit scripted terrain capability exports to all imported layers, allowing the pinned Tetons workflow to render while retaining the existing sampling footprint limit (#644).
- Reuse physically accounted cubic-sampling scratch within terrain source windows and skip resource-recovery queries for unblocked canvases. Store the Tetons recipe's native Zoom to Fit view through the shared capability. Native qualification remains pending until the running-app receipt is recorded (#659).

### Engine and rendering
- One job registry per document: exports, prepared imports and canvas terrain renders have job ids, states, counted progress, outputs and recorded outcomes, with cancel acknowledgement, idempotent retries, an admission hook, an FFI job observer and `carto job list|cancel`, which see only the jobs of their own process for now (#538) (#497).
- Fixed: cancelling a map export or All-layers bounds measurement before or between its snapshot queries no longer waits for the next DuckDB statement to finish; the interrupt is re-issued while the export is cancelled (#532).
- Added: a per-document job journal outside the package (`~/Library/Application Support/Better Cartography/Jobs/<document_id>/`), so `carto job list` shows every process's jobs of a map (the app's included, a crashed process's unfinished ones as `unknown_effect`), and a retried `carto export --idempotency-key` from another process reports the recorded job and starts nothing; cancelling another process's job is refused, naming its pid (#538).
- Job journal fixes: journal files are staged as `.tmp`, locked and renamed, so another process never reads a live job as `unknown_effect`; `job list` parses only the lines appended since the last call; host-context job cards show other processes' live jobs only; a job running at a Save As keeps reporting under the original document id until it ends (#563).
- Render cache and engine-lock tests prove ordering and bound only hangs, with a ceiling measured on the machine (#567).
- Host admission reconciliation can read an authoritative own-registry snapshot without the engine lock or journal IO, matching granted requests by registry and job UUID rather than ambiguous labels (#592). Export/import admission now preserves FIFO across delayed document callbacks, refuses new work at the pending limit, reconciles delayed grants against actual registry state, and bounds visible-render holds to one second without cancelling the canvas (#592).
- Reject non-finite view endpoints, derived dimensions and overflowing aspect fits before native/project publication or scene/export preparation. Preserve history on invalid requests and avoid overflowing the center of a valid large extent (#633).
- Terrain and canvas preview allocations now share the local coordinator's model/KV reservation policy. Native guards retain their reservations through physical cache/output/GPU lifetimes, refusals preserve the visible frame and selected quality, and genuine capacity recovery wakes live documents without own-cleanup retry loops (#639).
- Give the authoritative admission reconciliation test a bounded observation window beyond its production timer; keep registry safety and production timing unchanged (#662).

### App
- Fixed: an autosave that ran while a Save As was still writing could clear the copy's pending identity or write a forked id into the original, so a later save made the original and the copy share a `document_id`; document identity saves now decide fork and adoption from each save's own operation, and Duplicate forks exactly once (Save As/autosave overlap and the Duplicate written copy are covered by hostless tests; `MapDocument.duplicate()` end to end is covered by the native check only, because a hostless test bundle cannot register a document controller) (#520).
- Add complex style roundtrip regressions covering every symbol variant, native inspector records, one-field patches, manual label overrides, undo and package reopen (#603).

### Build, CI and tooling
- Added: `scripts/agent-offline/launch.py` runs the debug app's `-AgentProbe` (or any executable, for the #331 runner) network-denied with the M2 launcher's same-PID confinement, writing a receipt (binary hash, bundle id, argv, build) beside the probe log and qualifying the run only when the log's `network.loopback` is `EPERM`; the shared core is `scripts/sandbox/confine.py`, and the M2 terrain launcher is unchanged apart from three additive `launch-plan.json` keys (#518).
- Harden `tetons-fixture-pack@1` acquisition and golden checks: default fetch needs only the pinned USGS DEM, same-size tampering verifies SHA-256 refusal, and receipts record actual chip/Metal identity and explicit binary provenance. The owner approved the AOI/CRS and USGS GNIS/NHD baseline; Natural Earth was not used for these vectors. CPU terrain parity and cartographic/real-agent acceptance remain open (#523, #513, #47, #50).
- `testdata/fetch.sh` fetches Natural Earth from one pinned natural-earth-vector commit (`ca96624a`, identical to v5.1.2) and checks every file, present or downloaded, against the committed `testdata/natural-earth.sha256`, failing with both hashes and the bump procedure on a mismatch (#546).
- Compare every engine change in a local CI train against its original main base, including trains ending in a documentation PR. (#623)
- Collect pinned Skia GitHub-mirror dependency notices from their official GitHub repositories with the existing bounded tree/blob verification, and include plural `NOTICES` files (#689).

### Design, documentation and process
- Record M3 rounds 5–7 CI provenance, takeover rulings and the unmet actual 16 GB qualification gate. (#620)
- Record exact M3 rounds 8–9 merge receipts, capability coverage and retained native/hardware acceptance gates (#630).
- Record M3 rounds 10–11 exact local CI/merge-tree receipts, accepted native evidence, owner rulings and retained qualification gates (#643).
- Propose the Better Cartography brand foundation with audience, positioning, voice, naming rules, three original visual direction sketches and explicit owner selection. This proposal does not change app behavior or establish public alpha readiness (#648).
- Prepare D + G contour-ridge brand assets, outline logos, design tokens, component specimens and macOS icon candidates, including legacy exports and Icon Composer source layers. Assets remain under review; native app resources are unchanged (#649).
- Record M3 round 12 exact merge receipts and native resource checks. Preserve the unresolved Tetons rendering check and the unmet physical 16 GB qualification (#660).
- Record exact ordered M3 round13 merge/CI evidence and native terrain functional checks while retaining formal latency, actual-model and physical16GB qualification gates (#667).
- Split M3 into an Interactive Agent Preview and retained M3.1 Full Agent scope, with explicit acceptance indexes and an audited issue mapping. Preserve local-only inference, Stop/document/history integrity and exact CI/native preview checks; retain all full-agent capability, collaboration, evaluation, hardware and human requirements. Actual 16 GB qualification remains unmet. This scope update does not claim completion (#671).
- Record the merged and tree-verified interactive preview foundation train, local CI evidence, and retained native/model/16 GB acceptance gates (#678).
- Record the M3 Interactive Agent Preview exact CI, native/local-model evidence and unchanged-identity app handoff; retain full-agent quality/cancellation/qualification in M3.1 (#685).

## [0.2.0-m2] - 2026-10-13

- Draw terrain relief through the shared canvas layer stack, with bounded background
  work, compatible Preview/Final continuity, explicit fallback/error status, and
  aligned vector masks/tints. Terrain-only documents need no vector database and
  Zoom to All fits stored grid metadata. Retained pixels and immutable export
  snapshots preserve their source/resource lifetimes (#35).

- Generate physical slope/aspect class polygons from the native app or CLI, with
  exact cell boundaries, dissolved four-connected regions, nodata holes and a
  separate flat-aspect class. Shared immutable generations preserve lineage,
  style, labels, Undo and managed inputs through Save As (#316).

- Generate terrain contours from the native app or CLI with physical units, index
  styling, global seam stitching and bounded simplification. Prepared immutable
  vector generations retain lineage and managed elevation through Undo, regeneration
  and Save As; changed manual-label mappings require explicit review (#34).

- Add versioned physical Horn classic, Mark multidirectional, slope/aspect fields
  and ordered scalar-shade combination on CPU and Metal. Preserve legacy
  classic/equal-four results and explicit masks; typed CLI graphs use the shared
  bounded executor (#31).

### Added
- Versioned local-curvature light adjustment and finite-radius sky view on CPU and
  Metal, with stored Preview/Final ray schedules, strict terrain support and explicit
  numerical fallback. Parameters and physical elevation remain editable and unchanged
  across tile boundaries; canvas/export integration remains separate (#312).
- Add ground-unit Gaussian, bilateral and Perona–Malik terrain generalization
  on CPU and Metal, explicit log-scale shade blending, and six versioned
  Classic/Swiss-inspired starter presets shared by CLI and native adapters.
  These edit derived relief; original elevation and contour inputs remain intact (#32).
- Editable metre-based hypsometric/bathymetric tint ramps with continuous or stepped
  linear-light interpolation and explicit reference elevation. CPU/Metal color
  modulation preserves tint coverage when combining relief, while presets and
  document commands retain exact ramp settings (#314).
- Editable typed terrain masks for physical ranges and polygon coverage, with ground-unit
  feathering, relief flattening, bounded preparation and selective dependency caching.
  Broken references remain repairable; canvas/export integration remains pending (#313).
- Versioned aerial perspective, curves, levels, clamp, Gaussian blur and unsharp
  shade nodes, plus linear-premultiplied Normal/Multiply/Screen/Overlay composition.
  CPU and Metal use the same typed graph, cumulative support and explicit validity;
  presets retain editable parameters and bypass connections (#33).
- Bounded tiled terrain execution for legacy classic hillshade and grayscale color,
  with CPU/Metal parity, cumulative support planning, cancelable preview scheduling,
  retained memory accounting, compiled kernels and CLI timing reports (#30).
- Versioned terrain sources, metric processing grids and typed pipeline contracts, with
  safe schema-v1 migration and explicit unresolved legacy settings (#309).

### Build tooling
- Terrain tests share deterministic analytical DEM fixtures, validity-aware tiled/CPU/GPU
  comparisons and contour checks, plus opt-in checksum-pinned Alps and coastal DEM
  windows with explicit provenance and reference-generation settings (#310).
### Fixed
- Terrain diagnostics wrap their complete messages and repair guidance in Settings
  and the inspector; long lists scroll without hiding the sheet controls (#426).

## [0.1.0-m1] - 2026-10-11

### Build tooling
- Worktrees seed independent build caches from an immutable APFS snapshot published after
  local CI. Missing caches and failed clones fall back cleanly to a cold build; concurrent
  local CI runs serialize so they cannot copy or reset a running build (#244).
### Fixed
- PNG and GeoTIFF exports embed the selected print resolution, preserving physical page
  size in other applications for both 8-bit and 16-bit TIFF output (#304).
- Panning or zooming keeps a compatible previous raster image in map coordinates while
  the new window loads, so fresh vectors no longer replace it with blank paper (#302).
- Global raster imports fit within the map projection's finite latitude limits,
  and heavily zoomed-out reprojection still selects raster overviews when GDAL's
  automatic sampling misses the visible world (#298).
- Invalid custom projection errors use a plain accessible text node, avoiding
  recursive accessibility-label lookup in the selectable preview error (#299).
- Remote raster and PMTiles metadata sheets remain cancelable while loading and
  discard results after dismissal, so a canceled request cannot later add a layer
  or an Undo step. The raster URL sheet closes its native presentation on Add,
  Cancel, and Escape (#296).
- SQL completion refreshes newly discovered vector tile properties after a scene loads,
  using the reserved tile-cache namespace (#216, #258).
- Raster URL and PMTiles imports prepare metadata without changing history, then commit
  and register native Undo together so pending edits cannot reorder the two histories (#288).
- Save and Save As commit pending inspector text and debounced style edits before
  writing the package, so an immediate Save includes the visible edit (#293).
- Joined-table snapshots live in the reserved `__carto_join_` namespace, so later file
  imports cannot overwrite the source values used by Undo and Redo (#280).
- Table joins reject vector tile caches before reading a source file or changing data;
  joins continue to support imported vector layers (#205, #216).
- Vector tile caches use the reserved `__carto_tiles_` namespace, preventing file imports
  from replacing cached features or fetch records (#216, #258).
- Vector tiles retain curved boundaries in non-Mercator projections, clip buffered
  world edges correctly, and upgrade previously cached geometry offline (#281).
- Wide attribute tables use native reusable cells, preventing excessive memory use and
  stalls when opening or switching a layer with hundreds of columns (#204).

### Added
- Opt-in `CANVAS_METRICS` for optimized Release app builds, including presentation-gap
  diagnostics and a repeatable 10m Natural Earth trackpad acceptance checklist (#114).
- PMTiles v3 archives (#217): open local files or HTTP range URLs, inspect metadata with
  `carto tiles info`, and add one vector source layer, all layers as an undoable group,
  or a raster layer through `carto add --pmtiles` and File › Add Tile Layer. Gzip/zstd
  decoding, bounded directory/raster caches, persistent vector tile reuse, RGBA raster
  mosaics and projection warping share the existing tile styles and export backends.
- Add MVT vector tile layers from XYZ URLs, with persistent bounded caches, stable feature IDs,
  JSON attribute SQL and completion, projection-aware zoom selection, and the same styles and
  export backends as imported vectors (#216).
- Marker reshaping (#253): shape and SVG markers accept SQL-capable lateral `offset`
  and `smooth` settings, also editable in the inspector. Matching stroke values aligns
  interval ticks and vertices with smoothed, offset lines and polygon outlines; existing
  styles retain zero offset and no smoothing. The railway golden covers casing, dashes
  and ticks with offset 3 pt and smoothing 2.
- Table joins (#205): import CSV/TSV, Parquet, GeoPackage/DBF and optional XLSX attributes
  by key with `carto join` or the attribute pane’s Join Table sheet. One undo step adds
  selected columns, preserves feature ids and indexes, reports unmatched/conversion-lost
  keys, and rejects duplicate file keys. Imported snapshots remain available for redo.
  Nested and geometry attributes are refused to keep stable feature ids.
- Hatch and pattern polygon fills (#209): page-sized parallel or crossed hatches clipped
  per feature, optional background and SQL colour/width; PNG and SVG asset patterns with
  a shared page origin, scale and opacity. Skia uses repeating image shaders; SVG keeps
  clipping groups and deduplicates pattern definitions, with embedded or linked images.
  Typed FFI variants and JSON schemas preserve both kinds; `fills-3857` covers the output.
- App label editing (#200): choose Pan or Labels in the toolbar (L on the canvas).
  Select a label, drag it to move with a leader, drag its handle to rotate (Shift snaps
  to 15°), or double-click to edit its text. Context menus hide/reset labels and restore
  all labels in a layer, including hidden labels; every edit is one undo step and
  respects layer locks. Selection geometry stays clear during pan, zoom and rebuilds.
- The World regions preset and reproducible M1 reference map: countries by UN region,
  labelled countries and places, rivers and lakes in Equal Earth, with a committed
  1600 × 1000 golden image and Illustrator SVG layer/text checks (#28).
- XYZ/TMS raster sources (#215): GDAL reads and warps tiled basemaps, preserves older raster
  file JSON, caches tiles under the package, and carries source attribution. Add them with
  `carto add --xyz` or File › Add Tile Layer, including three presets and custom templates.
- App attribute table (#204): View › Attribute Table (⌥⌘T) opens a bottom pane for
  the selected vector layer, with sortable paged rows, SQL filtering with completion
  and validation, multiple selection and Zoom to Selection. Add, recalculate and delete
  columns through the SQL field calculator, each as one undo step; schema changes and
  their undo/redo update the style inspector’s completion.
- Remote COG loading (#214): HTTP range/cache defaults that respect the environment,
  a dedicated raster worker with bounded window reuse and progressive canvas scenes,
  and File › Add from URL… with metadata opened off the main thread. Exports wait for
  complete raster images; queued obsolete views are skipped without network reads.
- M0 foundations: monorepo layout, licenses, ADRs 0001–0008, CI, Makefile.
- Engine: project/style/display-list model with undo transactions and the `.bcarto` package
  (`carto-core`); DuckDB + spatial project database and GDAL access (`carto-data`); Skia raster
  backend and scene builder (`carto-render`); greedy label placer (`carto-labels`); CPU hillshade
  (`carto-terrain`); `carto-session`; UniFFI bindings (`carto-ffi`); `carto` CLI.
- App: AppKit/SwiftUI skeleton — `NSDocument` package with database working copy, window with
  layer sidebar and canvas, trackpad pan/zoom over an engine-rendered preview, Import Data.
- Tooling: `scripts/build-engine.sh` (XCFramework + Swift bindings), `deps/build-static.sh`
  (vcpkg static GDAL/PROJ/GEOS), `deps/fetch-duckdb.sh`, `testdata/fetch.sh`.
- Style editing (#3): undoable `SetStyle` command; style JSON get/set with validation and a
  fill/stroke/width view of the first rule in `carto-session`, `carto-ffi` and `carto style
  get|set`; a debounced fill/stroke/width inspector under the app's layer list.
- Metal canvas: the map view is an `MTKView` the engine draws into with Skia's Metal (Ganesh)
  backend (`carto-render::metal`, `Engine.render_into_texture`); the scene is cached and redrawn
  under a transform during pan, pinch and window resizes, and rebuilt once the view settles. Each
  gesture commits the view once, as an undoable step. `carto render --gpu` draws through the same
  Metal path headlessly (#1).
- Projection menu (#2): undoable `SetCrs` command; `set_crs` in `carto-session`, `carto-ffi`
  and `carto crs` validates the CRS with GDAL (no file or network access) and with DuckDB's
  PROJ, zooms to the data in it as one undo step and records nothing when the CRS is
  unchanged; a Map › Projection menu in the app with Web Mercator, Equal Earth, WGS 84,
  Robinson and a Custom… sheet.
- Display-list text (#19): `TextItem` gains a font (`FontSpec`: family, weight, italic,
  variation axes, OpenType features), tracking, a halo, alignment and an optional path; the
  Skia backends shape it with SkParagraph against the system fonts and draw the halo first,
  then the glyphs, on a straight baseline or along the path (`carto-render::text`;
  `cargo run -p carto-render --example text_sample -- out.png` renders a sample sheet).
- Golden-image and SVG snapshot harness (#25): `carto-testkit` (dev-only) compares renderings
  with reference PNGs by a perceptual DSSIM under a calibrated threshold and SVG text after
  normalization, rewrites references with `UPDATE_GOLDEN=1` and leaves actual and diff images
  in `engine/target/golden-diffs`, which CI uploads on failure; golden scenes for the raster
  backend in `carto-render/tests/golden.rs`, with the Metal backend checked against them.
- Data-driven styles (#8): a vector layer's rule compiles to one DuckDB query per render, with
  a column per `{"sql": …}` property and the filter as `WHERE`
  (`carto_data::style_query`); `color_ramp`, `interpolate_linear`, `step` and `size_by_scale`
  macros; `scale_denominator` and `view_bbox` (in the layer's CRS) in every expression. Style
  SQL DuckDB rejects, and values that can't be used, draw defaults and report warnings
  (`Session::last_render_warnings`, `carto render` on stderr, `Engine.lastRenderWarnings()`).
- Rules, scale ranges and symbol levels (#9): a vector layer draws every rule whose
  `min_scale`…`max_scale` holds the view's scale denominator (`Rule::applies_at`), one DuckDB
  query each with its filter, in rule order; rules out of range run no query. Every symbol
  layer of a symbol now draws, bottom to top (before, only the last fill, stroke and marker
  did, so a two-stroke casing drew one stroke). `"symbol_levels": true` on a style draws the
  layer one symbol-layer index at a time, in a group per level, so every casing lies under
  every fill. `carto render --extent minx,miny,maxx,maxy` renders another extent without
  saving it. Golden scenes `rules-3857`, `-city` and `-world` cover a road network at three
  zooms.
- Layer tree (#15): layers gain a blend mode, a lock and a scale range (`min_scale`/`max_scale`
  as scale denominators; written to `project.json` only when set, schema version unchanged).
  Undoable `MoveLayer`, `GroupLayers`, `UngroupLayers`, `SetLayerOpacity`, `SetLayerBlend`,
  `SetLayerScaleRange` and `SetLayerLocked` commands work at any depth, and `RemoveLayer` now
  removes nested layers. `carto-session` adds `move_layer`, `group_layers`, `ungroup_layer`,
  `rename_layer` and the property setters (each one undo step, `false` when unchanged); a
  locked layer, or anything in a locked group, refuses every edit but visibility and
  unlocking. The scene applies each layer's opacity and blend mode to its display-list group
  and leaves out layers outside their scale range. `LayerSummary` carries `parent_id`,
  opacity, blend, lock and scale range through `carto-ffi`; `carto layers` prints the tree
  with them, and `carto layer <pkg> <id> --name/--show/--hide/--opacity/--blend/--lock/
  --unlock/--min-scale/--max-scale`, `carto layer move|group|ungroup` edit it. The app's
  sidebar is an outline: drag rows to reorder or into groups, a context menu to group,
  ungroup, rename inline (or double-click), lock and set opacity and blend mode, and a layer
  inspector with an opacity slider, blend picker, lock and scale range. A layer's scale range
  hides the whole layer; a rule's (#9) selects rules within it.
- Projection-domain clipping (#12): geographic layers are clipped to each map projection's
  domain, read from the PROJ string GDAL's OSR exports for the CRS (`carto_data::domain`),
  before `ST_Transform`, instead of to ±85.05° for Web Mercator only. Cylindrical,
  pseudo-cylindrical and conic projections are split at `lon_0 ± 180°` (and Goode's
  interruptions), with latitude limits where a pole is at infinity; azimuthal, transverse
  and oblique projections are clipped to a spherical cap around their centre. Features
  outside the domain are dropped from renders and extents. Golden images of Natural Earth
  in Web Mercator, Equal Earth, LAEA Europe, north polar stereographic and Robinson
  (centred on Greenwich and on 150° E).
- Label engine v1 (#20): a `label` symbol layer (text, size, colour and priority as constants
  or style SQL; font, halo, point/line/polygon placement) and an `obstacle` flag on vector
  styles. `carto-labels` generates candidates (eight positions around a point with optional
  leader lines, curved positions along a line with repeats at most once per label width and
  an upright rule, a polygon's pole of inaccessibility via `polylabel` or its longest chord),
  seeds an R-tree with obstacles (markers, the parts in view of strokes of obstacle layers),
  places by priority and refines within an iteration budget (relocation, eviction of lower
  priorities, annealing from a fixed xorshift seed); output is deterministic and independent
  of input order. `build_scene` places every layer's labels in one pass into a `labels`
  group above all layers (one group per layer inside it, with the layer's opacity and blend
  mode) and warns once per layer about labels that found no room. `cargo bench -p
  carto-labels` asserts the 100 ms budget for placing 5 000 candidates (CI runs it); the
  `label_pass_time` example of `carto-session` times the whole pass on Natural Earth.
  `carto-labels` is built optimized in dev builds. Text baselines are no longer snapped to
  whole pixels, so labels do not jump while the view moves.
- SVG export (#22): `carto-render::svg` writes the display list as structured SVG — one `<g>`
  per layer with its id and name, `data-id` per feature, fills, strokes, dashes, opacity,
  `mix-blend-mode`, clip paths (a new `clip` on display-list groups, honoured by the Skia
  backends too; a clipped group is isolated in every backend, as SVG's `clip-path` makes
  it), editable `<text>` laid out as the raster backend lays it out (the family it draws
  with, weight, style, variation axes and OpenType features, `letter-spacing`,
  `text-anchor`, a `<tspan>` per line, `<textPath>` on a path, and the halo as a stroked
  twin underneath), and images embedded as base64 PNG or linked; coordinate precision,
  px/pt/mm page units and an Illustrator profile (ids named after layers, and
  `<layer>.<feature id>` for features, stable when other layers change).
  Placed labels (#20) export as editable text in the `labels` group, and layer and group
  opacity and blend modes (#15) on each `<g>`. `Session::render_svg`, and
  `Session::export_svg`, which writes the SVG and its linked images
  (`<stem>-image-<n>.png`) next to each other; both record the scene's warnings for
  `last_render_warnings`, as `render_png` does, and both are on the Swift `Engine` too.
  `carto export` (SVG, or PNG by extension; warnings on stderr). The inline golden scenes
  snapshot the SVG next to the PNG, and CI exports the Natural Earth demo with labelled
  places. The outlined-text option is #100.
- Label engine follow-ups (#106): `follow_shape` curves a polygon's label along the
  smoothed centreline of its largest part (cuts across its principal axis, as a line label
  with the bend limit), then falls back to the straight chord and the pole; it applies to
  polygons at least twice as long as they are wide, so compact ones keep horizontal text
  at their pole. An `"obstacle": true` layer now keeps other layers' labels out of its
  filled polygons too (`carto_labels::fill_obstacles` covers each polygon, clipped to the
  view, with bands of boxes; holes stay free); `"obstacle": "outline"` blocks only along
  strokes, as `true` did before. The halo's colour and width take style SQL like the
  label's other properties, and point placement takes `leader_color` and `leader_width`
  (the text's colour and 0.75 pt by default). `make bench-labels-baseline` and `make
  bench-labels` gate the placement benchmark against a stored criterion baseline with a
  20 % tolerance; CI keeps the absolute 100 ms budget. Golden scenes `labels-8857-obstacles`
  and `labels-8857-follow-shape`.
- Text that starts with a line break now starts a line below the anchor, as `TextItem`
  documents, instead of on its baseline.
- A stroke of zero (or negative) width now draws nothing in every backend, as in SVG and
  Illustrator, instead of Skia's one-pixel hairline.
- DuckDB errors keep their message in every binary that links Skia (#95): `carto sql`, style
  SQL warnings in `carto render` and the app, and `Engine` errors say e.g. "Conversion Error:
  Could not convert string 'abc' to INT32" instead of "Unhandled exception in
  ExecuteTaskInternal" or "prepare is null". Bound parameters work inside spatial functions,
  a failed statement no longer fails the next one, macros with untyped parameters can be
  created, and `carto sql "SELECT FROM WHERE"` reports a parser error instead of aborting.
  The cause was hidden `std::exception` typeinfo in Skia's prebuilt `libskia-bindings.a`;
  `skia-bindings` is now vendored in `vendor/` with a build-script patch that makes
  those symbols local (`vendor/skia-bindings/PATCH.md`).
- Render thread, per-layer cache and progressive canvas (#10): canvas scenes are built on a
  render thread of the scene cache (`carto-render::cache`) with its own DuckDB connections
  (`Database::try_clone`), never during a frame: a settled frame of a new view draws the
  previous scene moved into place and asks for the new one, which a `SceneObserver`
  (`Engine.set_scene_observer`; the Swift canvas redraws from it) hears about when it is
  ready; `last_frame_was_stale` says when a frame showed an older scene. Each table-backed
  vector layer is built on its own, in parallel (rayon), and kept per (layer source and
  style, CRS, viewport, data version; data versions are unique in the process, so no two
  documents share a layer picture), so a style edit rebuilds one layer and an undo none;
  `build_scene` gives the same display list for exports. The Metal canvas draws with 4×
  MSAA from Skia pictures recorded once per scene and per layer (`carto-render::picture`),
  runs of identical markers as one sprite atlas: a Natural Earth 1:10 m pan frame takes
  ~11 ms until the GPU is done, p95 under 12 ms (from ~250 ms). Layer queries read the view
  grown by one view size each way, as an `ST_Intersects` with a literal rectangle that
  DuckDB answers from the R-tree index (`carto_data::layer_window`); `query_styled`
  returns rows in table order whatever order the index yields. On the canvas a layer draws
  at most 2 M vertices, those in view first, with a warning; exports draw every feature.
  GeoParquet imports (`.parquet`, `.geoparquet`); a million points from GeoParquet are on
  screen about a second after the first frame. `cargo bench --workspace --bench scene
  --profile dev` asserts budgets for scene builds and that first frame, cold on every run
  (CI runs it with `-- --test`), and fails over +20 % against a saved baseline: `make
  bench-scene-baseline` and `make bench-scene` on one machine, and `scripts/bench-scene-ab.sh`
  (`make bench-scene-ab`), which CI runs on pull requests that change the engine against the
  commit they merge into. `canvas_frame_time` reports the stale redraw and the render-thread
  rebuild apart, and takes `--points N` and `--crs`; `testdata/fetch.sh --10m` fetches the
  1:10 m layers. `carto-render` and `carto-data` are built optimized in dev builds.
- SVG writer follow-ups (#107): in the Illustrator profile, features inside symbol-level
  groups are named after their layer (`streets.7`, not `symbol_level_1.7`), so their ids no
  longer shift when another layer turns symbol levels on; a symbol level's group is
  `<layer>-symbol_level_N`, and groups that are not layers (symbol levels, the labels)
  write `data-name` instead of `data-layer`. Illustrator-profile ids encode layer names as
  Illustrator writes them (a space `_`, other characters `_xHH_`: `Flüsse` →
  `Fl_xFC_sse`, `ne_110m` → `ne_x5F_110m`) instead of collapsing them to `_`.
  `write_svg`, and with it `Session::render_svg`/`export_svg`, `Engine.render_svg`/
  `export_svg` and `carto export`, refuses a zero page width or height
  (`RenderError::Surface`, as `render_png` does) and a precision above 6
  (`RenderError::SvgPrecision`); `carto export` has no bounds of its own on these, so it
  reports the engine's message.
- Render thread follow-ups (#115): a canvas scene that finishes after a newer request, or
  after the frames stopped asking for it (a frame that draws the scene it has without
  asking for another withdraws a pending request, and one not started is dropped), reaches
  the screen only when it shows the map the newest request asks for at another view, as
  mid-pinch past 2×; an edit superseded by the next or undone before its scene is built
  never shows. `carto_data::is_geographic` asks GDAL whether the CRS is geographic in
  degrees, whatever its spelling (`EPSG:4283`, WKT), and keeps the name list only for
  definitions GDAL cannot parse, so such layers get the geographic query window (clamped
  to the world, every longitude with a pole in view), `view_bbox` and projection-domain
  clipping. A feature in view that alone holds more than the canvas's 2 M-vertex layer
  budget is drawn even so, and the warning names it. `canvas_frame_time` adds a pinch past
  2× and reports the frame on which its rebuild arrives mid-gesture.
- Follow-shape labels keep their glyphs inside the polygon (#116): a position along the
  centreline is kept only when the text's whole band (its height, halo included, around
  the baseline) lies inside the part, not only the baseline's vertices
  (`carto_labels::candidates::band_inside`). The test is exact: no edge or vertex of the
  part, holes included, may pass through the band, so a small island, inlet or spike of
  coast under the text is found wherever it falls. The straight chord fallback is held to
  the same test, so where neither fits the text sits at the pole. The centreline's fit
  test measures the polygon across the line rather than along each oblique cut: a span
  passes when it is wide enough times the cosine of the line's angle to the principal axis,
  or when a disc 1.25 text heights across fits on it (`carto_labels::geom::clear_on_span`),
  so a thin crescent's steep ends no longer pass as wide enough, and a bay, bulge or island
  on one side, which moves the cut's midpoint sideways, no longer stops the line. The text's
  width was already measured along the curve. Over the Natural Earth world map, Pakistan's
  label, which curved out of the country, and the chord labels of Somalia, Cuba, Italy,
  Morocco and Paraguay (and Panama's over South America), which all crossed their borders,
  now take the positions at the pole, as Oman's does; Chile and Argentina still curve
  along their length. A session test checks every glyph of every follow-shape label along
  a path against the country it names, its corners and the border's vertices and edges.
  The `labels-8857-follow-shape` golden is unchanged.
- Style queries bind the render parameters (#112): `scale_denominator` and `view_bbox` are
  `?` parameters of the compiled query (`CompiledQuery::params`), as PLAN §4.6 says, so a
  rule's SQL no longer changes with the scale or the view; the query window stays literal
  for the R-tree index. `query_styled` no longer runs the query inside DuckDB's `query()`
  table function, which cannot see bound parameters; DuckDB's parser
  (`json_serialize_sql`, in a parse-only in-memory database opened once per process, on
  a connection of its own per `Database`, so that layers built in parallel check their
  queries in parallel) first checks that the whole query is exactly one `SELECT`, and
  style SQL that ends the statement and starts another is refused before anything runs
  ("Multiple statements provided"), with a warning, as before. Preparing the query is not
  that check, since `duckdb::Connection::prepare` runs every statement but the last. The
  scene builder runs a failed style query once, no longer twice (the #95 retry). Every
  `Session::last_render_warnings` entry is one line: style SQL warnings end with the
  first line of DuckDB's message only, and the warnings about features that got no
  usable value quote the property's SQL with each run of whitespace collapsed to one
  space (style SQL written over several lines) and escape control characters in the
  example value (`“Graz\n”`).
- Geographic layers on another prime meridian (#121): a layer whose geographic CRS counts
  longitudes from Paris (in degrees), Jakarta, Madrid or another meridian is clipped to the
  map projection's domain shifted by that meridian's offset, which GDAL gives
  (`carto_data::domain::prime_meridian_of`, read once per CRS with `is_geographic`), so it is
  cut and split where the map is, as the same data in WGS 84 is, rather than at
  Greenwich-based longitudes. The query window and `view_bbox` were already in the layer's
  own degrees (but see #136). Greenwich-based layers and the golden scenes are unchanged.
- The style query guard names each refusal after its cause (#123): `json_serialize_sql`
  gives the same `not implemented` answer for a lone non-`SELECT` and for one smuggled
  between two `SELECT`s, so on a refusal the statements are counted with DuckDB's
  `duckdb_extract_statements`, which runs none of them (through the C API, on a parse-only
  database of its own opened on the first refusal). "Multiple statements provided" now
  means more than one statement, a single non-`SELECT` is "style SQL must stay one SELECT
  statement: the query is not a SELECT", a syntax error stays DuckDB's `Parser Error: …`,
  and a single `SELECT` that the serializer cannot write but DuckDB runs (a `PIVOT` whose
  `IN` list holds an expression) is let through instead of refused as several statements.
- Scene regression gate interleaved (#120): `scripts/bench-scene-ab.sh` runs BASE's and the
  commit's scene benchmarks as two server processes asked for one turn at a time, base and
  head alternating, and fails a benchmark whose median per-round ratio is over 10 % slower
  (`TOLERANCE`; saved-baseline comparisons keep 20 %). Run one after the other, two runs of
  the same code on a hosted runner differed by up to 31 %; interleaved, by at most 2.6 %.
  The gate takes about a minute in CI, down from two.
- Agent runtime spike (#4, ADR 0004 addendum): `ListLayersTool`, a FoundationModels `Tool`
  over `Engine.listLayers()`; with `-AgentSpike mlx|system` (debug builds) one
  `LanguageModelSession` answers "What layers are in this map?" through Qwen3-4B-4bit on
  `MLXLanguageModel` (weights in Application Support) or `SystemLanguageModel`.
- Outlined SVG text (#100): `SvgOptions.outline_text` (carto-render, carto-session's
  `SvgExportOptions`, the carto-ffi records) and `carto export --outline-text` write text as
  the glyph outlines the raster backend draws, from the same shaped runs, straight or along
  the path: one `<path>` per font run, the halo as its stroked twin, each label a
  `<g data-text>` (named after its text in the Illustrator profile), at three decimals at
  least. resvg, a dev-dependency, renders the text sample sheet's outlined SVG like the PNG
  (DSSIM 0.026 at worst, at the 30 px curved italic, whose CoreText-drawn stems are a little
  heavier; under the golden threshold elsewhere) and its `<text>` SVG within calibrated looser
  thresholds; the sheet gains a two-line label and moves to `examples/text_sample/sheet.rs`.
- Style editing API for the inspector (#161): `describe_layer` (a vector layer's columns with
  their DuckDB types, geometry column, type and CRS, and row count) in `carto-session`,
  `Engine.describeLayer` and `carto describe`; `check_style_sql`, which compiles a filter or a
  colour, number or text expression into the query a render would run and only prepares it, so
  it reports the render warning's message (`Binder Error: …`, `Parser Error: …`, `Multiple
  statements provided`) before the SQL is in the style and runs nothing, in `carto-data`,
  `carto-session`, `Engine.checkStyleSql` and `carto style check`; `style_sql_helpers` (the
  helper macros and render parameters, derived from the macro SQL); and typed UniFFI style
  records (`StyleRules`, `StyleRule`, `SymbolLayerSpec`, …) converted losslessly in Rust with
  exhaustive matches, read and written by `Engine.styleRules`/`setStyleRules` as one undo step.
  The `view_bbox` grid's bound parameters are now typed, so DuckDB binds the whole query when
  it is prepared instead of deferring it to execution.
- Style library (#27): `carto_core::library` with 38 colour ramps (matplotlib, ColorBrewer's
  sequential, diverging and qualitative schemes at their largest class count, three
  hypsometric sets), 41 swatches in seven groups and nine style presets, all JSON compiled in
  from `carto-core/assets/`. `color_ramp(name, t)` takes any of the ramps, whatever their stop
  count (the original four are unchanged). Imported layers get the preset for their geometry
  and name (`default_style_for`): Natural Earth's rivers come in blue, lakes as label-blocking
  water, countries as pale admin areas and populated places as labelled dots.
  `list_style_presets`, `apply_style_preset` (one undo step), `color_ramps` and `swatches` in
  `carto-session` and `carto-ffi`; `carto style presets|apply|ramps|swatches`; golden scene
  `presets-8857`.
- Deleting layers (#151): Delete in the layer list's context menu, Edit › Delete and the
  Delete key delete the selected layers as one undo step ("Delete N Layers"), refusing locked
  layers with the engine's message; `remove_layers` in `carto-session` and `carto-ffi` removes
  several layers in one transaction (all or none), and `carto layer remove` exposes it.
- Out-of-scale layers in the layer list (#154): a row whose layer, or a group it is in, is
  outside its scale range at the current view is dimmed, with a help tag naming the range;
  the eye still shows only the visibility switch. The engine computes it once
  (`view_scale_denominator`, `layers_hidden_by_scale` in `carto-session` and `carto-ffi`, the
  renderer's own `map_scale_denominator`); `carto layers --width --height` marks such layers
  `out-of-scale` and prints the view's scale.
- PNG and GeoTIFF export at any DPI (#23): `carto_render::render_tiled` draws a display list in
  tiles of at most 2048 px under whole-pixel offsets (edge anti-aliasing aside, the
  single-surface picture) and hands
  rows of tiles to a streaming PNG writer (`png` crate) or `carto_data::GeoTiffWriter` (GDAL
  GTiff, tiled, LZW/Deflate, geotransform and CRS), so memory stays at one strip whatever the
  size. `Session::prepare_raster_export` builds the scene once for the page in points and
  returns a `RasterExportJob` that runs without the session (the app's engine lock is free
  meanwhile), reports strips and can be cancelled, leaving no file; world files and `.prj` on
  request. `render_png` is the same path, so `carto render` and `carto export` still write
  identical bytes. `carto export` gains `--format tiff`, `--dpi`, `--page WxH` (mm),
  `--transparent`, `--world-file`, `--compress`, `--extent` and `--progress`; carto-ffi adds
  `Engine.prepare_raster_export`, the `RasterExportJob` object and the `ExportListener`
  callback.
- JSON Schemas (#173): `schemas/project.schema.json`, `style.schema.json` and
  `preset.schema.json`, derived from the `carto-core` types with `schemars`
  (`carto_core::schema`) and written by `cargo run -p carto-core --example schemas`. Tests and
  a CI step fail while a committed schema is stale; the bundled presets, and projects and
  styles using every layer, symbol and placement kind, are tested to validate.
- App: export sheet (#24). File › Export… (⇧⌘E) exports the current view to SVG, PNG or
  GeoTIFF. Raster sizes are given in pixels (by default twice the canvas at 144 dpi) or as a
  page (A4–A1, Letter, Tabloid or custom, in mm or inches, portrait or landscape) at 72–600
  dpi or a custom resolution, and the sheet shows the resulting pixel size; there are also
  background, world-file and TIFF compression choices. SVG has unit, precision, Illustrator
  profile, linked images and outlined text. Raster exports run in the background with
  per-strip progress and Cancel (which leaves no file) while the canvas keeps drawing. Errors
  appear in the sheet; the result lists the files written and the render warnings, with
  Reveal in Finder and Share. Choices are remembered per format. Edit › Copy as SVG (⌥⌘C)
  puts the view on the clipboard as SVG and as text. Both items need at least one layer.
- App: style inspector (#14), replacing the fill/stroke/width editor. The selected vector
  layer's rules are listed top first (add with a copy of the selected rule's symbol, remove,
  rename in place, drag to reorder), with the selected rule's filter and scale range and its
  symbol-layer stack (add Fill, Stroke, Marker or Label with the engine's defaults, remove,
  drag to reorder); each colour and number is a constant (colour well with the library's
  swatches, field and stepper) or SQL, switched with "ƒ"; Fill, Stroke (colour, width, dash),
  Marker (shape, size, fill, outline) and a minimal Label (text, size, colour, font family)
  controls; "Symbol levels" and the "Blocks labels" obstacle picker; a Preset menu and Export
  and Import Style JSON. Every change is one `setStyleRules` call and one undo step, colour
  drags and list drags coalesced; outside changes (undo, another window) reload the editor.
  The sidebar's inspectors scroll under the layer list. `new_symbol_layer` in `carto-core`'s
  library, `carto-session` and `Engine.newSymbolLayer` gives a symbol layer of a kind with the
  defaults, a label reading the layer's `name` column.
- Raster export follow-ups (#164): 16-bit GeoTIFF (`RasterExportOptions.bits`, `carto export
  --bits 16`), drawn into a 16-bit Skia surface (`carto_render::StripRenderer`,
  `SampleDepth::Sixteen`) and written as `UInt16` bands; JPEG (`RasterFormat::Jpeg { quality }`,
  `carto export -o map.jpg --quality 85`) encoded strip by strip with the `jpeg-encoder` crate
  (`carto_render::write_jpeg`), always with `.jgw` and `.prj`, refusing a transparent
  background; `PREDICTOR=2` for LZW and DEFLATE TIFFs; `--tfw` as another name for
  `--world-file`; `RasterInfo.band_type` (`carto info` prints `type=`). A 30 000 × 20 000 px
  export peaks at 356 MB as JPEG and 1000 MB as 16-bit DEFLATE TIFF. The export sheet gains
  JPEG in the format picker, a Quality slider and the GeoTIFF Bits choice; carto-ffi adds
  `RasterFormat.jpeg` and `RasterExportOptions.bits`.
- Export extent (#165): SVG exports take an extent as raster exports do (`SvgExportOptions.extent`,
  and an `extent` argument of `Session::render_svg`; `extent` on carto-ffi's `SvgOptions` and
  `SvgExportOptions`), grown to the page's aspect, never cropped, with the view and the undo
  history unchanged. `Session::data_extent` (`Engine.data_extent`) is the padded extent of
  every layer that Zoom to All shows. `carto export --extent` works for every format and takes
  `all` as well as `minx,miny,maxx,maxy`. The export sheet's Extent picker offers Current view,
  All layers and Custom (four fields in map units, filled from the view the canvas shows) and
  shows the map units per pixel (or point) of the result.
- Attribute table engine (#202): `Database::query_table` reads a page (1–1000 rows) of a
  layer's table with typed cells (`CellValue`: null, boolean, integer, real, text, or DuckDB's
  text for other types) and feature ids, sorted by a column with `NULL`s last and filtered by
  user SQL that is guarded as style SQL is (one `SELECT`, prepared before it runs, nothing
  written), with the filtered row count; `check_filter` checks a filter without running it and
  `features_extent` gives chosen features' extent in the map CRS. `carto-session` and
  `carto-ffi` add `query_table`, `check_table_filter`, `features_extent` and
  `zoom_to_features` (one undo step), and `carto table <pkg> <layer> [--limit] [--offset]
  [--sort COL[:desc]] [--filter SQL] [--json]` prints a page.
- Projection picker, engine side (#26). `carto_data::crs_catalog` lists the PROJ database's
  geographic 2D and projected CRSs (EPSG, ESRI, IGNF, OGC; about 9 400, read once from GDAL)
  with name, area of use, bounds and method, and searches them by code, name or area (a
  country adjective such as "swiss" finds the country). `Session::suggest_crs` proposes
  projections for the data's extent: world projections, polar stereographic, a LAEA and an
  Albers PROJ string centred on the data, or the smallest national grids and UTM zones whose
  area of use holds it (LV95 first for Switzerland). `Session::preview_in_crs` renders the
  map in another CRS to PNG without touching the project, its history or the canvas cache,
  through the new `carto_render::build_scene_with` (`SceneOptions`: a vertex budget, no label
  pass). carto-ffi adds `Engine.search_crs`, `suggest_crs` and `preview_in_crs` and the
  `CrsEntry`, `CrsSuggestion` and `LonLatBounds` records; the CLI adds `carto crs search`,
  `carto crs suggest` and `carto crs preview` beside the unchanged `carto crs <package>
  [crs]`.
- App: SQL expression field in the style inspector (#162), for rule filters and every
  property in SQL mode. Monospaced, growing to six lines; Return or focus loss commits,
  Shift-Return starts a new line, Escape reverts, and typing undoes within the field until
  it commits. A popover offers the layer's columns (with their types, from
  `Engine.describeLayer`, fetched once per layer for the document) and then the style SQL
  helpers starting with the word at the cursor: ↑/↓, Tab or Return, Escape, ⌥Esc for all;
  columns like `pop est` are inserted quoted. 300 ms after the last keystroke
  `Engine.checkStyleSql` runs off the main thread and DuckDB's message shows under the field
  in red, or a green check; invalid SQL can still be committed. Under the editor, the
  canvas's last render warnings about the layer. A hostless unit-test bundle for the app's
  plain logic (`make app-test`, run in CI).
- Gradient fills and strokes (#208): a `fill` or `stroke` symbol layer takes a `gradient`,
  linear at an angle (0 left to right, 90 bottom to top) or radial, across each feature's
  bounding box, with 2 to 8 stops whose colours are constants or SQL (`FillGradientStop(n)`
  and `StrokeGradientStop(n)` slots); a stop whose SQL gives no usable colour takes the
  layer's colour, with one warning naming the stop. The display list's `Paint` gains
  `gradient: Option<Gradient>` (`Linear`/`Radial`, in bounding-box or point units; `Paint`
  hashes with it), drawn by the Skia backends as a gradient shader on the item's bounds and
  by the SVG writer as one `<linearGradient>`/`<radialGradient>` per distinct gradient in
  `<defs>`, referenced by `url(#…)`; a path without area falls back to the solid colour in
  both. carto-ffi adds `GradientSpec`, `GradientKindSpec` and `StopSpec` records,
  `SymbolLayerSpec.fill(color:gradient:)` and `StrokeSpec.gradient`; the app's inspector
  keeps a layer's gradient when its colour is edited. New golden scene `gradients-8857`.
- Scale-dependent generalization (#11): zoomed out, lines and polygons are read from a copy
  of their table simplified for the scale (`ST_SimplifyPreserveTopology` at 0.3 pt on paper,
  rounded down to a power-of-two bucket of metres, from 2 m), made once per table and bucket
  as `<table>__gen<bucket>` with an R-tree index (`carto_data::generalization`,
  `Database::generalized_source`) and joined to the table `USING (rowid)`, so ids, filters,
  style SQL (a bare `rowid` included) and labels are unchanged. A window is tested against
  both the copy's geometry and the table's, each through its R-tree index, so that zoomed in
  to a town a large table is not read whole for the join (`build_scene 1M lines 1:25k` in the
  scene bench). The 1:10 m countries' world view draws about 85 % fewer coordinates and
  builds in about 30 ms instead of 170 ms, indistinguishable by the golden threshold. Points,
  layers in an unknown unit and scales above about 1 : 19 000 read the table as stored;
  re-importing a table drops its copies once it is replaced, without holding the lock copies
  are made under while the file is read. `"generalize": false` in a style
  (`StyleRules.generalize`, `carto style set --json`, *Simplify when zoomed out* in the style
  inspector) turns it off for a layer.
- Markers (#206): `diamond`, `cross`, `x`, `star` and `bar` shapes beside `circle`, `square`
  and `triangle`, each inscribed in the circle of its size (`carto-render::markers`);
  `rotation` in degrees clockwise, a constant or SQL (`{"sql": "BEARING"}`, the
  `Property::MarkerRotation` column); and `placement`: `point` (points; a line's midpoint, the
  pole of inaccessibility of the polygon clipped to the view, as labels), `vertices`, or
  `interval` (`spacing`, `align`, `offset`) along lines and polygon rings, which draws a
  railway's ticks. Markers on lines and polygons follow symbol levels and carry their
  feature. carto-ffi's `SymbolLayerSpec.marker`
  gains `rotation` and `placement` (`MarkerPlacementSpec`) and `MarkerShapeSpec` the new
  shapes; the app's marker inspector offers every shape and keeps rotation and placement.
  `carto_labels::pole` and `ring_area` are public. Golden scene `markers-3857`.
- Raster layers in the engine (#212): a raster layer reads a window of a GDAL raster for the
  view (`carto_data::RasterReader`: a north-up raster in the map CRS straight from the file,
  any other warped with `GDALWarp`, GDAL picking the overview that fits) at two samples per
  point, colours it by its `RasterStyle` (one band through a named ramp or stops, stepped or
  blended, `min`/`max` from the band's statistics when unset; or RGB with levels and an alpha
  band; resampling; nodata transparent) and draws it as one image, in the canvas, PNG, TIFF,
  JPEG and SVG (embedded or linked). A raster that cannot be read is a render warning, not a
  failed render. `Session::import_raster` (`carto add` detects a raster; `Engine.import_raster`),
  `raster_style`/`set_raster_style` as one undo step (`SetRasterStyle`), `carto style get|set`
  for raster layers (`--json` also takes inline JSON), and carto-ffi's `RasterStyleSpec`,
  `BandStyleSpec`, `RampSpec`, `LevelsSpec`, `Resampling` and `Engine.raster_info`. Zoom to All,
  the "All layers" extent and a CRS change frame raster layers too. `project.json` keeps schema
  1: a raster layer written before reads with the default style.
- App: label layer editor in the style inspector (#163). A `label` symbol layer edits its
  text, size, colour and priority (constants or SQL), font family (installed families, or the
  system font), weight (Thin…Black) and italic, halo on/off with colour and width (constants or
  SQL, 1 pt when switched on), and placement: by geometry, point (offset, leader length,
  leader colour or the text's, leader width), line (repeat, upright) or polygon (follow shape);
  switching the type starts from the engine's defaults. Lengths clamp to non-negative values
  with two decimals; every control has help from the engine README's "Labels" table. Each
  change is one style edit and one undo step.
- Stroke shapes (#210): a `stroke` symbol layer gains `cap` (`butt`, `round`, `square`),
  `join` (`miter`, `round`, `bevel`), `offset` (points to the left of the line, constant or
  SQL, the `StrokeOffset` slot), `smooth` (0–4 Chaikin iterations) and `arrows` (`start`, `end`,
  `size` × width, filled or `closed: false` open heads), defaults left out of the JSON.
  `carto_render::geometry` smooths, offsets (mitre joins limited to 4 × the offset, inside
  hairpin segments dropped) and adds arrow heads to the projected polyline, so the canvas, PNG
  and SVG agree and labels do not move; one path per head carries the feature. A gradient
  stroke keeps its gradient on the reshaped line; its heads are painted the solid colour the
  gradient has where each sits. Markers placed along lines and rings (#206) follow the
  feature's own geometry, as labels do, not a stroke's smoothed or offset line. carto-ffi's
  `StrokeSpec` gains `cap`, `join`, `offset`, `smooth` and `arrows`; the style inspector's
  stroke shows cap and join (also on a marker's outline), offset, smoothing and arrow heads;
  golden scene `strokes-3857`; style schemas regenerated.
- Label overrides, engine slice (#21): `LabelOverride` (position in the layer's CRS, rotation,
  hidden, text) per feature id on `LayerKind::Vector` (`label_overrides`, absent when empty, so
  schema 1 keeps its shape), with the undoable `SetLabelOverride` and `ClearLabelOverrides`
  commands. The label pass fixes a label at its position whatever is in the way, keeps
  automatic labels clear of it, joins it to its feature with a leader when the anchor is off
  the feature, turns labels about their anchor (text on a two-point path, rotated collision
  boxes), drops hidden labels without a warning and replaces their text.
  `carto_data::transform_points` maps points between CRSs. `TextItem.feature` names a label's
  feature: the SVG export writes `data-id` and an id `<layer>.<fid>` on each label (both
  profiles). `Session` gains `set_label_override`, `clear_label_override`,
  `clear_label_overrides`, `label_overrides`, `placed_labels` (the last canvas frame's labels
  with their boxes in canvas points) and `label_anchor_from_canvas`; carto-ffi mirrors them
  (`LabelOverride`, `PlacedLabel`, `MapPoint`, `CanvasPoint` records); `carto label
  list|set|clear`.
- App: projection picker (#201). Map › Projection… (⇧⌘P) opens a sheet listing the engine's
  suggestions for the data (with their reasons), starred favourites (kept across sessions) and
  catalog search results (debounced, each with code, kind and area of use; deprecated entries
  greyed), the current CRS ticked; ↑/↓ walk the list from the search field, Return or a
  double-click applies, Escape cancels. A 320 × 200 preview of the data in the highlighted
  CRS renders in the background, one at a time and cached, with its area of use and bounds;
  an invalid CRS shows the engine's message there and disables Apply. The Custom tab builds a
  PROJ string for Lambert azimuthal equal-area, Albers, Lambert conformal conic,
  orthographic, Robinson, Equal Earth or plate carrée from centre, standard parallels and
  false easting/northing, prefilled from the data, or takes any code, PROJ string or WKT;
  Map › Projection › Custom… opens it. Apply is one undo step.
- SVG markers and package assets (#207): `Session::import_asset` copies a file into the
  package's `assets/` under a unique name (`pin-2.svg`), kept in memory until the first save
  for a session without a package and read back by `open_package`; `list_assets`,
  `asset_data`, `set_assets`; `carto asset add|list`; FFI `Engine.importAsset`, `listAssets`,
  `assetData`, `setAssets`. A `svg_marker` symbol layer (`{"type": "svg_marker", "asset":
  "pin.svg", "size": 14, "fill": "#e53935"}`, with `rotation`, `placement` and an optional
  `stroke` recolour, each a constant or SQL) draws an asset parsed by `usvg`
  (`carto-render::svg_symbol`: transforms resolved, `<text>` as glyph outlines, gradients,
  patterns and images in their average colour with a warning) as a group of paths per
  marker carrying its feature, so SVG exports keep them as vectors named `<layer>.<fid>` and
  labels keep off them. Parsed symbols are cached per name and content. A missing asset
  draws nothing and warns once per layer (`layer “places”: asset “pin.svg” is not in the
  package`). carto-ffi's `SymbolLayerSpec.svgMarker`; the app's File › Import Symbol…, and
  its documents read and write `assets/` through the engine. `SceneOptions` carries the
  assets (it is no longer `Copy`). Golden scene `svg-markers-3857`. `NOTICE` lists `usvg`
  (Apache-2.0 OR MIT).
- Field calculator, engine (#203): the first commands that change data. `AddColumn`,
  `SetColumn` and `DropColumn` (`carto-session::data_commands`) add a column computed from a
  SQL expression, recompute one or drop one, each as one undo step and one database
  transaction that keeps feature ids and the R-tree index; recomputed and dropped values are
  restored exactly from `__carto_undo_<n>` backup tables, which a package drops when it opens.
  `Command::touches_data` and `History::last_touched_data` make undo and redo of such a step
  rebuild the canvas scene. `add_column`/`set_column`/`drop_column`/`check_column_expr` in
  `carto-session` and `carto-ffi` check the lock, the name (never `rowid`, which would
  shadow the feature ids), the expression (one `SELECT` giving one value, so a smuggled
  statement is refused before anything runs) and the type first; `carto column add|set|drop` saves the package.
- App: raster import and raster inspector (#213). File › Import Data… also offers GeoTIFF,
  JPEG 2000, ERDAS .img, VRT, NetCDF, ASCII grid and PNG/JPEG with a world file, and adds each
  file through `Engine.import_file`, which routes it by `carto_session::is_raster_file`
  (`carto add` uses the same `Session::import_file`); routing opens the file and reads no
  features. `file_kind` (raster, vector or unknown) tells them apart by layer count, and
  `carto_data::vector_layer_count` opens a file without counting features. A raster layer's
  inspector edits its style in place of the vector style editor: Single band (band, library
  ramp with a swatch strip per ramp, Min/Max with "From data", Stepped) or RGB (red, green,
  blue and alpha bands, black and white points, a logarithmic gamma slider 0.2–5),
  resampling and transparent nodata; edits settle after 100 ms into one `set_raster_style`
  call and one undo step, an undo reloads the controls, a locked layer shows them disabled.
  The band popups come from `Engine.layer_raster_info`, read off the main actor.

### Changed
- App: remove the unused monospaced and multiline options from `CommitTextField` (#249);
  expression and label editing use the dedicated expression field.
- The app targets macOS 27.0 (ADR 0006), and so does the engine since its CI job moved to the
  macOS 27 image (#148). The app links mlx-swift-lm 3.32.3, swift-huggingface and
  swift-transformers; building it needs Xcode's Metal toolchain.
- `com.bettercartography` is the final organisation prefix (#5).

### Fixed
- Remote raster metadata and style validation release the engine lock while reading HTTP;
  the raster inspector validates edits off the main actor and refuses stale prepared edits (#214).
- App: Copy as SVG renders off the main actor so large maps keep the window responsive
  (#243). A second copy is disabled while one runs; closing the document discards its
  pending clipboard result.
- Field calculator feature IDs (#266): refuse nested and geometry result/target columns
  before add, recompute or delete changes data or history. Joins share the same resolved
  type guard, including aliases; scalar calculations and their undo/redo keep stable IDs.
- SVG scene construction and label placement use an independent snapshot outside the
  app engine mutex, so Copy as SVG and SVG export let the canvas keep responding. The
  export retains its captured view, styles and assets; data edits during preparation
  refuse the result with a clear retry message before any SVG is exposed or written (#262).
- User columns and imported table schemas refuse the engine's reserved `__carto_` prefix
  in any case, before changing existing data. CLI SQL queries cannot inject mutations
  that bypass those checks (#258).
- CRS searches prefer whole name words and world-area projections for method queries;
  `robinson` now lists ESRI:54030 World_Robinson before sphere and county grids (#255).
- Invalid custom projection parameters report PROJ's specific diagnostic, including
  degenerate Albers standard parallels, instead of an unrecognized-CRS message (#256).
- Paris prime-meridian clipping uses PROJ's transformation offset instead of its rounded
  CRS metadata; the seam and transformed vertices agree to within 1e-12 degrees (#245).
- SQL guard messages describe SQL neutrally, so attribute-table filter errors no longer
  refer to style SQL (#247).
- `square` and `triangle` markers draw their shape; every marker was drawn as a circle (#206).
  A marker layer on lines or polygons, which drew nothing, now marks them by its placement.
- SVG and PNG export no longer freeze the canvas (#172): the engine's lock is held only while the
  scene is built and its labels placed. `Session::prepare_svg_export` returns an `SvgExportJob`
  that writes the SVG and its linked images without the session, with step progress and cancel
  (`Engine.prepare_svg_export`, `SvgExportJob.run`); `Engine.export_svg`, `render_svg` and
  `render_png` release the lock the same way. The export sheet's SVG export shows progress and
  can be cancelled; a cancelled or failed SVG export deletes the files it wrote.
- GeoTIFF exports with an alpha band ask GDAL for `ALPHA=NON-PREMULTIPLIED`; the
  `ALPHA=UNASSOCIATED` they passed is not a value GDAL knows, and it warned on every export
  (#164).
- A reopened package's geometry columns keep their CRS (`carto describe` shows
  `GEOMETRY('EPSG:4326')`, not `GEOMETRY`): database files are now written in DuckDB's `v1.5.0`
  storage format, the first that stores it; the default `v1.0.0` dropped it on reopen. Packages
  from before keep plain `GEOMETRY` (their layers' CRS, in `project.json`, was always right).
  Imports no longer carry the `OGC_FID` row number GDAL makes up for GeoJSON, Shapefile,
  FlatGeobuf or CSV; it stays only when it holds the source's own feature ids. Integer columns
  were already integers: `POP_EST` is `DOUBLE` because Natural Earth has a fractional value in
  it (#186).
- An import that fails part way (after its layer is added) no longer leaves its undo
  transaction open: the layer and view it changed are reverted and nothing is recorded, so the
  next edit is its own undo step instead of folding into the "Import" step. Every multi-command
  step in `carto-session` (import, projection change, removing several layers) now runs through
  `History::transaction`, which reverts and closes the step on any error; a failed projection
  change used to record a half-applied step (#168).
- `carto export` to PNG or TIFF refuses `--precision` and `--unit`, naming them ("--precision
  applies to SVG only"), as it refused `--illustrator`; it used to accept them and ignore them.
  Flags that do not apply to the format are now checked before the package is opened (#169).
- `PresetGeometry::of_type` reads the library's own geometry names (`polygon`, `line`, `point`)
  as well as OGC type names, so `preset_for(name, Some("line"))` picks a line preset rather
  than a polygon one (#198).
- A geographic layer on another datum than the map's (NAD27, NTF with `+towgs84`) is cut where
  the map cuts the globe even though PROJ moves it by the datum shift after the cut: its slits
  along the map's seams are as wide as the shift (measured once per layer and map CRS), wider
  towards the poles, and its sheet stops a few hundredths of a degree short of the poles. The
  clip makes such a layer's geometry valid first. Natural Earth countries written by `ogr2ogr
  -t_srs EPSG:4267` used to fail on Robinson 150 with a `TopologyException`, and pieces cut at a
  seam could land on the far edge of the map as a streak (#177).
- The sliver Fiji drew across an Equal Earth map from a layer in EPSG:4807 (NTF (Paris) in
  grads) is gone with #177's datum-wide slits; tests now hold a polygon and a line in EPSG:4807
  across the map's cut to two pieces, one at each edge, as in WGS 84 (#195).
- An imported layer of more than one kind of geometry (points and polygons in one GeoJSON) draws
  every kind: its default style has each kind's preset, polygons under lines under points, each
  rule filtered by `ST_GeometryType`. The style used to follow the first feature's type alone,
  so a point first left the polygons undrawn (#170).
- Style SQL with a query parameter of its own (`POP_EST > ?`, `$1`, `$name`) is refused by
  `carto style check` and the render alike, with "style SQL can't use query parameters"; the
  check used to pass it, as DuckDB can't bind a parameter it has no value for, and the render
  then rejected it or bound a render value to it. A `'?'` in a string literal is still fine
  (#187).
- Packages saved from the app now hold their database as `data.duckdb`; it was written as
  `export-<UUID>.duckdb`, so a reopened map was empty (#139).
- A package whose `data.duckdb` is missing no longer opens as an empty map that the next
  autosave writes without data: an `export-*.duckdb` from before #139 is read instead, and a
  package with no database refuses to open; saving keeps an existing database when there is
  nothing to export (#145).
- View › Zoom In, Zoom Out and Zoom to Fit work wherever focus is, and a click on the map
  focuses the canvas (#140).
- The Layer inspector's "Hide beyond" label no longer wraps a few letters per line (#141).
- The style query guard lets a single statement through only when `json_serialize_sql`
  wrote it or reported `serialization` (a `SELECT` it cannot write) (#137): any other error
  class for one statement, such as one a later DuckDB's serializer reports, is refused in
  DuckDB's words (`<Class> Error: …`, first line only) instead of passed to the binder.
- Geographic layers on another prime meridian past their own ±180° (#136): data PROJ
  wrote from WGS 84 onto the Paris meridian keeps Greenwich's −180..180, −182.34..177.66
  east of Paris, so the query window (`layer_window`) and `view_bbox`, clamped to the
  layer's −180..180, left out the parts of Chukotka, Fiji and Antarctica west of
  Greenwich's antimeridian: the canvas lacked them while an export drew them. Both now
  clamp to a world widened by the meridian's offset on both sides
  (`carto_data::db::world_lon_reach`), and a pole in view reaches those longitudes. The
  projection domain's cut is also judged where PROJ wraps: `projected_lon` takes the
  source's prime meridian and wraps at Greenwich's ±180°, not the layer's, so vertices on
  Paris −182.34° (Greenwich −180°) need no clip on a Greenwich-centred map, as WGS 84's
  do not, and a geometry reaching that meridian from the other copy's side is clipped a
  slit short of it rather than streaking. Greenwich-based layers and the golden scenes
  are unchanged.
- Geographic layers in grads (#132): EPSG:4807, NTF (Paris), counts in grads from the
  Paris meridian, so `is_geographic` did not count it and its layers were neither clipped
  to the projection's domain nor split at its cut (streaking across a world map), nor
  were their query window and `view_bbox` clamped to the world. Any angular unit now
  counts: the domain is drawn in degrees and scaled into the layer's unit, and the window
  and `view_bbox` clamp to the world and reach the poles in it (±100 grads), so such a
  layer is clipped, split and windowed where the same data in WGS 84 is. Layers in
  degrees, the golden scenes and the domains of #121/#136 are unchanged; a map whose own
  CRS is in grads now has its scale worked out as for degrees.
- Named prime meridians (`+pm=<name>`) take PROJ's exact values (#159): Copenhagen was
  12.57788° rather than 12°34′40.35″ = 12.577875°, and the others were rounded to 9
  decimals, so a vertex PROJ wrote exactly on the meridian-shifted cut could fall on the
  wrong side of it. A test checks each against PROJ to 1e-12°.
- The scale of a map whose own CRS is geographic in grads (#179): `scale_denominator` took
  a geographic map's units as degrees, so a map in EPSG:4807 was about 10 % off its scale
  in WGS 84 (1 grad is 0.9°), which moved scale ranges, rules and `size_by_scale`.
  `Viewport::scale_denominator` takes the unit's size in degrees
  (`carto_data::geographic_degrees_per_unit`), and the same view in EPSG:4807 and
  EPSG:4326 has the same scale.
- One invalid geometry no longer fails the import or the render of a geographic layer
  clipped to the map projection's domain (#178): where GEOS cannot take the difference
  (`TopologyException: side location conflict`, as for Natural Earth's Russia moved into
  NTF (Paris) in grads), it is taken again of the geometry made valid (`ST_MakeValid`), or
  the feature is left out if even that fails, and a render warning counts the features
  repaired or left out. Geometries GEOS clips as they are, the golden scenes among them,
  are unchanged.
- No visible layer draws nothing in silence (#218): a vector layer that reads a file directly
  (`VectorSource::File`), which the renderer does not draw yet, now adds one render warning
  naming the layer and its file to every render, canvas and export alike, as raster and
  terrain layers do until they are drawn; before, all three were skipped without a word.
  Imports always make table layers, so such a layer only comes from a hand-written
  `project.json`; drawing it through `ST_Read` is left for later.
