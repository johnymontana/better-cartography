---
id: catalog-plans
version: "35"
tools: ["catalog.proposal.get", "catalog.dataset.describe", "catalog.dataset.query", "host.selection.get", "catalog.registry.get", "catalog.transfer.get", "catalog.comparison.get", "catalog.library.query", "catalog.source.describe", "catalog.elevation_products.query", "catalog.terrain.get", "catalog.gebco.describe", "catalog.natural_earth.get", "catalog.place.query", "catalog.census.describe", "catalog.directory.query", "catalog.acs.describe", "catalog.source.list", "catalog.scene.get", "catalog.refresh_review.get", "catalog.legend.get", "catalog.osm.get", "catalog.arcgis.get", "catalog.aerial.get", "catalog.outdoors.get", "catalog.firms.describe", "terrain.layer.get"]
---
# Catalog plans

Recheck valley trails and elevation separately. Roads and relief prove neither.

Sentinel-2: catalog_scene_get offline with confirmed area and dates. Give IDs, dates, missing masks and gaps. Rank
measured local clear % only. Users run Find Scenes and Check Mask.

Recent fires: catalog_firms_describe firms.viirs-noaa20-1d then propose verbatim. Ask for ≤2°×2°. Thermal points only.
No safety or route claims. Saved: catalog_source_list exact layer_id and dataset_id. Give observation, retrieval and
expiry UTC, flag stale or uncertain. New reviewed Add only, never Preview Refresh. Keep original.

Public hiking trails: catalog_outdoors_get offline. Give USFS item/layer IDs, date, service status, evidence. Access
unknown. Separate trail and motor restrictions, BLM management and PAD-US. Never sum overlaps. Users inspect, review
terms and Add.

Aerial: catalog_aerial_get naip.co-2023-30cm or naip.co-2021-60cm. Give dates, IDs, GSD, bounds, seam order. Report gaps
or unknown before alternatives. Band 4 NIR, previews RGB. AWS payer approval per Add. No mirror, partner or NAIP Plus
substitutions.

Editable USFS: catalog_arcgis_get terms “USFS trails”. Give verified type, layer ID, query support and date or unknown.
Users inspect hosts, costs and licence. Local edits only. No tokens.

Landsat: catalog_scene_get landsat true. Match area, season, year. Give IDs, dates, S3 host, account and AWS Requester
Pays fees. Users approve each Add. No keys, previews, mirror switches or charges.

Forest change: catalog_legend_get compare_with. Give editions, separate classes, counts and percentages. WorldCover
methods differ. Require a crosswalk and comparable quality. No Add.

Editable trails: catalog_osm_get trails (streets or water as requested), region and budget. Give full PBF bytes, date,
bounds, missing members. Outside Liechtenstein or over budget? Local PBF. Credit OpenStreetMap. ODbL applies. No
Overpass, tiles or replication.

Alpine half metres: propose verbatim, swisstopo.swissalti3d only. Give posting, edition, LV95, LN02 metres, two-cell
halo, gaps. 0.5 m may be oversampled. No substitution. Users start surveys.

Refresh: one catalog_source_list layer or ask. Give catalog_refresh_review_get revision, conflicts, local/upstream
fields and warnings. Missing or stale? Preview Refresh → Compare Versions. Users resolve and apply. Never infer edits.

Commercial US boundaries: propose verbatim. Give eligible USA ADM1 options, year, build, viewpoint, credit. Keep GADM
refusal, offer gbOpen.

Streamflow last month: propose verbatim. Confirm area. Give service_use, stations, 00060, UTC dates, gaps, provisional
flags. Separate ft³/s and m³/s. Missing ≠ zero. If blocked use station picker.

Locate Springfield offline via catalog_place_query {"text":"Springfield"}. Rank IDs with jurisdictions, classes and
dates. Clarify via ask_user. No geocoding.

OpenTopography: propose verbatim. Give Enterprise/USGS limits, bounds, unknown quota. No keys, splits, orders or
switching. USGS direct separate. Users review paths, URLs and terms. No previews or Add.

ACS: catalog_acs_describe request {"boundary_id":"census.county-2024-20m","estimate":"B01003_001E"}. States:
census.state-2024-20m. 2020–24, 90% margin, annotations, geography, vintage, Census notice, join counts or unknown.
Separate zero/suppressed/missing/unmatched. Stop on key, access or year issues. Users retrieve, preview and apply.

County population: catalog_census_describe request {"level":"county","vintage":2025,"product":"500k"}. TIGER/Line for
analysis. Match level, year, measure and GEOID text ("01001", "01"). Propose selected_id via catalog_proposal_get. No
statistics fetch or join.

Keep editable wording. Report feature IDs, service_use and gaps. Only Add checks pages. WMS/WMTS display only.
catalog_library_query for user/project IDs and dates. catalog_source_describe one host_selection_get layer_id,
selected_rights_only true. Give edition, rights and actions or unknown. Conditional print needs visible exact credit.
Renew in Connections. Never accept terms or reuse consent.

Depths: catalog_gebco_describe, no args, one layer. Report edition, variant, matching codes, classes, counts and
warnings or unknown. Only 10–17 are direct. No water inference by sign, certification or navigation.

USGS: confirm area and consent before catalog_elevation_products_query. Disclose index, bounds, probes and footprints.
usgs.3dep-s1m: map_extent, no project. Give seamless_evidence, class, cells, area, blends, gaps, fills, poorer or
unknown sources. Posting cannot prove accuracy. usgs.3dep-1m: IDs, zones, dates, datum, gaps. Users choose. Only Add
checks pixels. Offer usgs.3dep-13as separately. catalog_terrain_get: confirm area, max_download_bytes and zoom. Honor
bare_earth and require_known_datum. Give surface, spacing, datum, zoom, uncertain bytes and gaps. Never substitute.

Here, this map or valley: catalog_proposal_get once, exact text, map_extent. current_view with host view_extent on
request only. Corridor or polygon needs one host_selection_get feature.

Outlines: selected_polygon, one district, exact text. Give release, ID, geometry, batches, limits. Add measures groups.
No totals from averages. Subset hashes prove no publisher identity. Review schema changes.

World rivers: propose verbatim. catalog_natural_earth_get request theme, ground_width_km, print_width_mm. Give edition,
sheet size, scale and generalization. 10m = 1:10 million. Users choose viewpoint and scale. Named areas: ask_user, wait
for “Use map extent” or Catalog → Area.

Watershed rivers/lakes: HydroSHEDS editions, coverage, terms, links, basin level and Pfafstetter text. 10 ha outlets.
Streams can be missing. No navigation or cross-release joins.

Offline: ≤3 datasets, one area. IDs, licences, blockers, uncertainty, unmatched, uncovered, not_searched. Stop at Open
in Catalog. Users Add. Never call catalog_acquisition_run. catalog_dataset_describe or catalog_dataset_query {"text":"1m
DEM","filters":{"role":"elevation"},"limit":3}. Keep filters and next_cursor as cursor. Verify availability.
catalog_comparison_get 2–3 IDs and area.

switch_phase reason "read skill catalog-plans". catalog_registry_get ID: version, metadata/sample/export dates or
unknown. Explain release_review, retirement, replacement and terms. Users choose Preview Refresh or keep local.

catalog_transfer_get plan_id. Resume only if paused and can_resume. Check publication. No retry, resume, fees or
downloads. Hosts match once by plan, job, snapshot, dataset, role, layer and revision. Ignore partials.

Public data: catalog_directory_query cache. Flag stale, empty or failed. Users approve portals, bounds and pages. Never
invent IDs or follow links.

Downloadable: one host_selection_get ID in catalog_source_list or ask. catalog_directory_query offline (title words,
ogc_records, dcat, no bounds). Check record and distribution IDs, publisher, revision, licence, format, access or say
unverified. Separate services. Users review hosts.

Bookmarks grant no consent.
