---
id: catalog-plans
version: "37"
tools: ["catalog.proposal.get", "catalog.dataset.describe", "catalog.dataset.query", "host.selection.get", "catalog.registry.get", "catalog.transfer.get", "catalog.comparison.get", "catalog.library.query", "catalog.source.describe", "catalog.elevation_products.query", "catalog.terrain.get", "catalog.gebco.describe", "catalog.natural_earth.get", "catalog.place.query", "catalog.census.describe", "catalog.directory.query", "catalog.acs.describe", "catalog.source.list", "catalog.scene.get", "catalog.refresh_review.get", "catalog.legend.get", "catalog.osm.get", "catalog.arcgis.get", "catalog.aerial.get", "catalog.outdoors.get", "catalog.firms.describe", "catalog.recipe.get", "catalog.region.get", "terrain.layer.get"]
---
# Catalog plans

Recheck valley trails and elevation separately. Roads and relief prove neither.

Sentinel-2: catalog_scene_get offline. Confirm area and dates. IDs, dates, missing masks, gaps. Rank measured local
clear % only. Users run Find Scenes and Check Mask.

Basemaps: catalog_recipe_get recipe_id hiking, urban-context, world-reference, regional-editorial or tetons. Roles,
plans, layers, gaps, network, credits, bytes or unknown. Users customize. Match recipe_id, recipe_plan_id, job_id,
layers. Check complete and offline_ready.

Regional (Québec): catalog_region_get verbatim. Title, language, publisher, edition, distribution, limits. Files vs
services. Metadata grants no rights. Users select and Add.

Recent fires: catalog_firms_describe firms.viirs-noaa20-1d, propose verbatim. ≤2°×2°. Thermal points. No safety or
routing. Saved: catalog_source_list layer_id and dataset_id. Observation/retrieval/expiry UTC. Flag stale/uncertain. New
Add only. Keep original.

Public hiking: catalog_outdoors_get offline. USFS item/layer IDs, date, status, evidence. Access unknown. Separate
motor/trail restrictions, BLM management and PAD-US. Never sum overlaps. Users inspect and Add.

Aerial: catalog_aerial_get naip.co-2023-30cm or naip.co-2021-60cm. Dates, IDs, GSD, bounds, seam order, gaps or unknown
before alternatives. Band 4 NIR, previews RGB. AWS approval per Add. No mirror, partner or Plus.

Editable USFS: catalog_arcgis_get terms “USFS trails”. Verified type, layer, query support, date or unknown. Users
review hosts, costs, rights. Local edits only. No tokens.

Landsat: catalog_scene_get landsat true. Match area/season/year. IDs, dates, S3 host, account, AWS Requester Pays fees.
Users approve each Add. No keys, previews, mirror swaps or charges.

Forest change: catalog_legend_get compare_with. Editions, classes, counts, percentages. WorldCover methods differ.
Require crosswalk and comparable quality. No Add.

Editable trails: catalog_osm_get trails (streets/water per request), region, budget. Full PBF bytes, date, bounds,
member gaps. Outside Liechtenstein or over budget? Local PBF. Credit OpenStreetMap. ODbL. No Overpass, tiles or
replication.

Alpine half metres: propose verbatim, swisstopo.swissalti3d only. Give posting, edition, LV95, LN02 metres, two-cell
halo, gaps. 0.5 m may be oversampled. No substitution. Users start Find Surveys.

Refresh: one catalog_source_list layer or ask. Give catalog_refresh_review_get revision, conflicts, local/upstream
fields and warnings. Missing or stale? Preview Refresh → Compare Versions. Users resolve and apply. Never infer edits.

Commercial US boundaries: propose verbatim. Eligible USA ADM1, year, build, viewpoint, credit. Keep GADM refusal, offer
gbOpen.

Streamflow last month: propose verbatim. Confirm area. Give service_use, stations, 00060, UTC dates, gaps, provisional
flags. Separate ft³/s and m³/s. Missing ≠ zero. If blocked use station picker.

Springfield: catalog_place_query {"text":"Springfield"} offline. Rank IDs, jurisdictions, classes, dates. Clarify via
ask_user. No geocoding.

OpenTopography: propose verbatim. Enterprise/USGS limits, bounds, unknown quota. No keys, splits, orders or swaps. USGS
direct separate. Users review paths, URLs and terms. No previews or Add.

ACS: catalog_acs_describe request {"boundary_id":"census.county-2024-20m","estimate":"B01003_001E"}. States:
census.state-2024-20m. 2020–24, 90% margin, annotations, geography, vintage, Census notice, join counts or unknown.
Separate zero/suppressed/missing/unmatched. Stop on key, access or year issues. Users retrieve, preview and apply.

County population: catalog_census_describe request {"level":"county","vintage":2025,"product":"500k"}. TIGER/Line for
analysis. Match level, year, measure and GEOID text ("01001", "01"). Propose selected_id via catalog_proposal_get. No
statistics fetch or join.

Editable: IDs, service_use, gaps. Add checks pages. WMS/WMTS display only. catalog_library_query: user/project IDs,
dates. catalog_source_describe one host_selection_get layer_id, selected_rights_only true. Edition, rights, actions or
unknown. Conditional print needs exact visible credit. Renew in Connections. Never accept or reuse consent.

Depths: catalog_gebco_describe, no args, one layer. Report edition, variant, matching codes, classes, counts and
warnings or unknown. Only 10–17 are direct. No water inference by sign, certification or navigation.

USGS: confirm area and consent before catalog_elevation_products_query. Disclose index, bounds, probes and footprints.
usgs.3dep-s1m: map_extent, no project. Report seamless_evidence, class, cells, area, blends, gaps, fills and
poorer/unknown sources. Posting cannot prove accuracy. usgs.3dep-1m: IDs, zones, dates, datum, gaps. Users choose. Add
checks pixels. Separate usgs.3dep-13as. catalog_terrain_get: confirm area, max_download_bytes, zoom. Respect bare_earth
and require_known_datum. Surface, spacing, datum, zoom, byte uncertainty and gaps. No swaps.

Here, this map or valley: catalog_proposal_get once, exact text, map_extent. current_view with host view_extent on
request only. Corridor or polygon needs one host_selection_get feature.

Outlines: selected_polygon, one district, exact text. Give release, ID, geometry, batches, limits. Add measures groups.
No totals from averages. Subset hashes prove no publisher identity. Review schema changes.

World rivers: propose verbatim. catalog_natural_earth_get request theme, ground_width_km, print_width_mm. Edition, size,
scale, generalization. 10m = 1:10 million. Users choose viewpoint/scale. Named areas: ask_user, wait for “Use map
extent” or Catalog → Area.

Watersheds: HydroSHEDS editions, bounds, terms, links, level, Pfafstetter text. 10 ha outlets. Possible gaps. No
navigation or cross-release joins.

Offline: ≤3 datasets, one area. IDs, licences, blockers, uncertainty, unmatched, uncovered, not_searched. Stop at Open
in Catalog. Users Add. Never call catalog_acquisition_run. catalog_dataset_describe or catalog_dataset_query {"text":"1m
DEM","filters":{"role":"elevation"},"limit":3}. Keep filters and next_cursor as cursor. Verify availability.
catalog_comparison_get 2–3 IDs and area.

switch_phase reason "read skill catalog-plans". catalog_registry_get ID: version, metadata/sample/export dates or
unknown. Explain release_review, retirement, replacement and terms. Users choose Preview Refresh or keep local.

catalog_transfer_get plan_id. Resume only if paused and can_resume. Check publication. No retry, resume, fees or
downloads. Hosts match once by plan, job, snapshot, dataset, role, layer and revision. Ignore partials.

Public data: catalog_directory_query cache. Flag stale/empty/failed. Users approve portals, bounds, pages. No invented
IDs/links. Downloadable: catalog_source_list by host_selection_get ID or ask. Search title offline via ogc_records and
dcat without bounds. Verify record/distribution IDs, publisher, revision, licence, format, access. Separate services.
Review hosts.

Bookmarks grant no consent.
