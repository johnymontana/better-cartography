# 0014. Catalog descriptors, plans and the provider contract

Status: accepted
Date: 2026-10-18

## Context

M4 ([#58](https://github.com/johnymontana/better-cartography/issues/58)) adds data
acquisition: a tester searches a catalog, reads an honest plan and adds a clipped,
editable working copy. Every M4 issue depends on
[#51](https://github.com/johnymontana/better-cartography/issues/51) for the shared
types: #336 (the acquisition job and its stages), #338 (credentials), #57 (the source
record), the provider issues (#339, #340, #352, #353), #359/#360 (offline and refresh)
and #52/#362 (the catalog UI and the assistant). The catalog design review
([`701-catalog-review.md`](../design/reviews/701-catalog-review.md), CAT-01 to CAT-07)
requires search and detail to work with no network, unknown estimates and licences to
stay unknown, the area to be frozen when a plan is prepared, and the UI, the CLI and the
assistant to reach the same plan. ADR 0012 requires every new operation to be a
manifest row with a schema, prerequisites, policy and conformance tests.

## Decision

A pure-data crate, `engine/crates/carto-catalog`, owns the types and the provider
contract. It depends on `carto-core` (for `Bbox`), serde, schemars, thiserror and sha2;
it has no HTTP client, no database and no `carto-data`. `carto-session` exposes it as
three inspections, and `carto-ffi` and `carto-cli` wrap those.

Fixed decisions:

- **Descriptors ship with the app.** `carto-catalog/assets/descriptors.json`
  (`{"schema_version": 1, "cached_on": "YYYY-MM-DD", "descriptors": [...]}`) is embedded
  with `include_str!` and parsed once per process (`Catalog::bundled()`). It is refreshed
  on release. Search, describe and plan read only it (CAT-01); the catalog sends no
  request, ever. A bundle of another `schema_version`, a repeated id or a provider the
  build does not know is refused.
- **Licence status is `known | check | varies`.** A plan for a `check` licence has
  `acquirable: false` with `Blocker::LicenceToCheck`; `varies` has
  `Blocker::LicenceVaries` naming the per-item evidence it needs (CAT-03A). Nothing
  turns them into `known`; a generic acknowledgement is not evidence.
- **The area is frozen at plan time** as lon/lat bounds with explicit
  `crs: "EPSG:4326"` and `axis_order: "lon_lat"`, the map CRS and the rectangle read
  (`source_crs`, `source_extent`) and the document revision it was read at
  (`frozen_at_revision`) (CAT-02A). M4's first slice has two areas, `map_extent`
  (`Session::view_extent`) and `current_view` (the caller's snapshot of the canvas, the
  app's `HostContext.view_extent`). `carto_data::window::layer_window` decides
  whether the rectangle lies inside the map projection's valid region; the frozen
  bounds are the rectangle itself, mapped along its edge (64 samples a side) and not
  padded, so they are the same on a projected map as on a geographic one. They are
  not `layer_window`'s query envelope, which pads by 1/32 a side for rendering, and
  `clip: true` clips to them. A pole inside the rectangle gives every longitude up to
  the pole. A view that holds everything the projection can show
  (`Database::world_extent`), such as an Equal Earth world map whose corners lie beyond
  its outline, is the whole world, -180..180 by -90..90. Any other area that is not
  one lon/lat rectangle, because it reaches beyond the projection's outline or
  crosses the antimeridian (its edge's longitudes, unwrapped, pass ±180°), is never
  widened or folded. A `current_view` snapshot is refused at `/view_extent` (`range`)
  with the remedy. For `map_extent`, which the caller did not pass, the plan has
  `Blocker::AreaUnsupported` with the remedy and every estimate unknown. Its `area`
  is then only an envelope (every longitude, the area's latitudes). A search with that
  area returns its hits with every estimate unknown for the same reason. Corridor,
  polygon, typed bounds and split areas are #778.
- **Requested and delivered are distinct fields.** A plan fills only
  `requested_detail` and the requested area; `SourceSnapshot` carries
  `delivered_area`, `delivered_detail` and `delivered_count`.
- **An estimate is `{value, reason}`.** `value: null` always has a reason. Estimates
  come only from numbers measured from pinned files (Natural Earth's file size and
  feature count). Overture's are unknown ("Overture publishes no per-area counts;
  footers are read during the job"). Copernicus GLO-30's request count is unknown too.
  The count of 1° cells computed from the frozen area bounds the tiles, not the
  requests, because each tile is read with several byte-range requests. So the reason
  names that bound: "at most N 1° tiles touch the area …". A known value with a
  qualifier keeps it, and the CLI prints it beside the number. No estimate is derived
  from a fixture or an illustration.
- **"Known" is what was recorded, not a live check.** `LicenceStatus::Known` means
  the terms were recorded from the provider's documentation. `Licence::checked_on` and
  `Release::verified_on` say whether a live check confirmed them. Every Overture and
  Natural Earth entry in this bundle has `null` there, and the CLI prints
  "not checked live" / "not verified live". #339, #340 and #353 record the dates.
- **No blockers is not an acquisition.** This build has no `catalog.acquisition.run`.
  The CLI prints `acquirable yes: no blockers; running it needs the acquisition job
  (#336), not in this build`, and the assistant's summary says the same. The plan's
  `acquirable` field keeps its contract meaning, `blockers.is_empty()`.
  `Blocker::ProviderUnavailable` is not emitted for the bundled providers. It is for a
  provider whose job is missing once #336 runs plans.
- **Credentials are opaque references.** `CredentialRef` is `none`,
  `required {provider_profile}` or `profile {profile_id}`; never a URL, token or secret.
  #338 stores and resolves profiles.
- **No document transaction spans network work.** #51 commits nothing at all: a plan is
  an inspection. #336 runs a plan as one `JobKind::Import` job, binds it to
  `plan_id`, refuses to publish when the document is no longer at the reviewed plan's
  `frozen_at_revision`, and makes one Undo step per add.

### Types

`DatasetDescriptor` (id `<provider_id>.<product>`, provider, product, title, summary,
geometry, coverage, release, licence, attribution flag, columns, bundled sample rows,
elevation facts, detail, source location, network disclosure, credential need, feature
key, keywords, estimate basis, and two additive fields beyond the issue's contract:
`pinned_assets`, the measured files of a pinned release, and `feature_count`, counted
from them), `Area`/`AreaKind`/`GeographicBounds`, `PlanRequest` (`clip` defaults to
true, `credential` to none), `AcquisitionPlan` (`plan_id` is the lowercase hex SHA-256 of
the compact JSON of `{area, clip, dataset_id, layer_name, release_id}`; `result` is
`clipped_working_copy`; `acquirable == blockers.is_empty()`), `Estimates`, `Stage`,
`Blocker`, `SourceSnapshot` (with `Completeness` and `ResolvedAsset`), and
`SearchRequest`/`SearchPage`/`SearchHit`/`MatchReason`. All are
`Serialize + Deserialize + JsonSchema`, snake_case, with unknown fields refused.
`schemas/catalog.schema.json` holds them under `$defs`; it is generated by
`cargo run -p carto-session --example capabilities` and Swift (#52) decodes against it.

Search is a case-insensitive token match over title, product, provider name, keywords,
column names and the geometry word (singular finds plural). A hit's score is the number
of fields that matched, ties sort by id, empty text lists everything, and each hit lists
`matched: [{field, term}]`, the "why it matched" of board 04.

### The provider contract

```rust
pub trait Provider: Send + Sync {
    fn id(&self) -> &str;
    fn descriptors(&self) -> &[DatasetDescriptor];
    fn stages(&self, descriptor: &DatasetDescriptor) -> Vec<Stage>;
    fn estimate(&self, descriptor: &DatasetDescriptor, area: Option<&Area>) -> Estimates;
    fn plan(&self, descriptor: &DatasetDescriptor, area: Area, request: &PlanRequest,
            cached_on: &str) -> AcquisitionPlan; // default: licence/credential/coverage blockers
}
```

A provider declares its descriptors, its network disclosure (each descriptor's
`network`: destination host, what is sent, whether requests can reveal the area), its
stage names and its estimates. The default `plan` applies the shared rules (licence,
credential, coverage); an override must keep them. The bundled families are
`BundledProvider`. A provider issue that needs its own implementation passes it to
`Catalog::from_providers(providers, cached_on)`, which checks that ids are unique and
that each descriptor carries its provider's id. A test provider outside the bundled
families exercises the default `plan` rules. The plan → `SourceSnapshot` step is
#336's job, which runs the stages and records what was delivered. Stage names, which
#336 reports as `JobProgress.stage`:

| Provider | Stages |
|---|---|
| Overture | `resolve_release`, `read_footers`, `download`, `verify`, `clip_write`, `add_layer` |
| Natural Earth | `resolve_release`, `download`, `verify`, `clip_write`, `add_layer` |
| Copernicus, AWS Terrain Tiles | `resolve_release`, `list_tiles`, `download`, `verify`, `clip_write`, `add_layer` |

The bundle holds `overture.places` (CDLA-Permissive-2.0), `overture.buildings` and
`overture.transportation` (ODbL-1.0), `overture.land_cover` (licence `check`, the
required negative case), `natural-earth.ne_10m_admin_0_countries` and
`natural-earth.ne_110m_admin_0_countries` (public domain, pinned to commit
`ca96624a56bd078437bca8184e78163e5039ad19` with the SHA-256 `testdata/fetch.sh`
verifies), `copernicus.glo-30` (DSM, metres, EGM2008, 30 m, 2021 release; licence and
attribution from the 2026-10-11 review in `testdata/terrain/sources.json`) and
`aws.terrain-tiles` (no fixed release; Terrarium tiles z0–z15 by `xyz`, z13 by default).
Its licence was `varies` until #352 recorded the evidence: the AWS Open Data Registry's
`terrain-tiles.yaml` names the tilezen/joerd attribution page as the licence, the page
pinned at commit `0b86765` matched master byte for byte on 2026-10-21, and its "Required
attribution when using Mapzen's hosted service" block is the dataset's attribution, so
the licence is `known` ("Mixed open sources (Terrain Tiles attribution)"). `varies`
still blocks with `Blocker::LicenceVaries` for any dataset that has it. The
Overture release id is a published one recorded offline with `verified_on: null`; #340's
live smoke verifies it and the per-theme licence text.

### Capability ids

ADR 0012 fixes `domain.object.verb` and its `VERBS` vocabulary, so the issue's working
names map onto ids in a new `catalog` domain; `plan` is not a verb and this ADR does not
amend the vocabulary:

| Issue name | Row | Session | FFI | CLI |
|---|---|---|---|---|
| `catalog.search` | `catalog.dataset.query` | `Session::catalog_search` | `Engine.catalog_search` | `carto catalog search` |
| `catalog.describe` | `catalog.dataset.describe` | `Session::catalog_describe` | `Engine.catalog_describe` | `carto catalog describe` |
| `catalog.plan` | `catalog.acquisition.preview` | `Session::catalog_plan` | `Engine.catalog_plan` | `carto catalog plan` |

All three are `inspect` rows with the `inspect` effect and no `network` prerequisite, so
the policy allows them without approval. `catalog.acquisition.preview` needs an open
document. `data.catalog.query`, registered as unavailable until M4 and never
implemented, is retired. `catalog.acquisition.run` (a `job` row with the `download`
effect, the `network` prerequisite, Undo and Cancel, taking `plan_id` and the plan
inputs) is reserved for #336. The FFI takes and returns JSON text, like
`describe_capability`; `carto catalog … --json` prints the same JSON, byte for byte
what the assistant's `catalog.acquisition.preview` returns for the same inputs (CAT-07).

## Alternatives considered

- Fetch descriptors from provider catalogs at search time — breaks CAT-01 (offline
  search), sends the user's interest before any consent and makes results depend on the
  network.
- Put the types in `carto-data` — drags GDAL and DuckDB into every consumer of a plan
  and makes "no network code" unenforceable by dependency tree.
- Extend `VERBS` with `search` and `plan` — a change to ADR 0012's contract for a naming
  preference; `query`, `describe` and `preview` already say it.
- Store a credential URL or token in the plan — leaks secrets into logs, model context
  and portable projects; references keep them in the Keychain (#338).
- Estimate Overture sizes from a fixture or the design boards' numbers — fabricated
  estimates are what CAT-03A forbids.

## Consequences

- Every M4 issue consumes these types verbatim; a change to them is a schema change
  with a regenerated `schemas/catalog.schema.json`.
- Refreshing the bundle is a release task: regenerate the descriptors, update
  `cached_on`, review licence text, and record live verification dates once #340/#353
  run them.
- #52 renders board 04/14 from `SearchPage`, `DatasetDescriptor` and `AcquisitionPlan`;
  it adds no logic of its own.
- #336 must keep the stage names, bind its job to `plan_id`, refuse stale plans and
  produce a `SourceSnapshot`; #57 stores it.
