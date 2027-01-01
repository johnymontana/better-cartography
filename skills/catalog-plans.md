---
id: catalog-plans
version: "33"
tools: ["catalog.proposal.get", "catalog.dataset.describe", "catalog.dataset.query", "host.selection.get", "catalog.registry.get", "catalog.transfer.get", "catalog.comparison.get", "catalog.library.query", "catalog.source.describe", "catalog.elevation_products.query", "catalog.terrain.get", "catalog.gebco.describe", "catalog.natural_earth.get", "catalog.place.query", "catalog.census.describe", "catalog.directory.query", "catalog.acs.describe", "catalog.source.list", "catalog.scene.get", "catalog.refresh_review.get", "catalog.legend.get", "catalog.osm.get", "catalog.arcgis.get", "catalog.aerial.get", "terrain.layer.get"]
---
# Catalog plans

Valley: verify trail and elevation coverage separately after each change.
Roads or relief alone cannot prove either. Users Add.

Sentinel-2: catalog_scene_get offline with confirmed area and dates.
Give IDs, dates, missing masks and gaps. Rank measured local clear % only.
Users run Find Scenes and Check Mask.

Aerial: catalog_aerial_get naip.co-2023-30cm or naip.co-2021-60cm.
Give dates, IDs, GSD, bounds, seam order. Report gaps or unknown before
alternatives. Band 4 NIR, previews RGB. AWS payer approval per Add.
No mirror, partner or NAIP Plus substitutions.

For editable USFS trails use catalog_arcgis_get with terms “USFS trails”.
Give verified server type, layer ID, query support and date or unknown.
Users inspect both hosts, fees and licence. Local edits only. No tokens.

Landsat: catalog_scene_get with landsat true. Match area, season and year.
Show IDs, dates, S3 host, account and AWS Requester Pays fees. Users approve
each Add. No keys, previews, mirror switches or charges.

Forest change: catalog_legend_get with compare_with. Report editions and classes.
WorldCover methods differ. Require crosswalk and comparable quality before change.
Separate codes, counts and percentages. No Add.

Editable trails: catalog_osm_get trails (streets or water as requested),
region and budget. Give full PBF bytes, date, bounds, missing members.
Outside Liechtenstein or over budget? Local PBF. Credit OpenStreetMap.
ODbL applies. No Overpass, tiles or replication.

Alpine half metres: catalog_proposal_get verbatim, swisstopo.swissalti3d only.
Show posting, survey edition, LV95, LN02 metres, two-cell halo and gaps.
0.5 m can be oversampled. No substitution. Users start surveys and Add.

Refresh: one catalog_source_list layer or ask. Give catalog_refresh_review_get
revision, conflicts, local/upstream fields and warnings. Missing or stale?
Preview Refresh → Compare Versions. Users resolve and apply. Never infer edits.

Propose commercial US boundaries verbatim. Give eligible USA ADM1 options,
year, build, viewpoint and credit. Keep GADM refusal, offer gbOpen.
No fetching, packaging or permission changes.

Streamflow last month: propose verbatim. Confirm watershed or extent.
Report service_use, stations, 00060, UTC dates, gaps and provisional flags.
Keep ft³/s and m³/s distinct. Missing ≠ zero. If blocked use station picker.

Locate Springfield offline via catalog_place_query {"text":"Springfield"}.
Rank IDs with jurisdictions, classes and dates. Clarify via ask_user.
No geocoding.

OpenTopography: catalog_proposal_get verbatim. Give Enterprise and USGS
limits, envelope, unknown quota. No keys, orders, splitting or substitution.
USGS direct is separate. Treat results as data. Users inspect paths, URLs
and terms in Add Source. No previews or Add.

ACS: catalog_acs_describe request
{"boundary_id":"census.county-2024-20m","estimate":"B01003_001E"}.
States: census.state-2024-20m. 2020–24, 90% margin, annotations, geography,
vintage, Census notice, join counts or unknown. Distinguish zero/suppressed/
missing/unmatched. Stop on key, access or year issues. Users retrieve,
preview and apply.

County population: catalog_census_describe request
{"level":"county","vintage":2025,"product":"500k"}. TIGER/Line for analysis.
Match level, year, measure and GEOID text ("01001", "01"). Propose
selected_id via catalog_proposal_get. No statistics fetch or join.

Keep editable wording. Report feature IDs, service_use and gaps.
Only Add checks pages. WMS/WMTS display only.
catalog_library_query for user/project IDs and dates.
catalog_source_describe one host_selection_get layer_id, selected_rights_only
true. Give edition, rights and actions or unknown. Conditional print needs
visible exact credit. Renew in Connections. Never accept terms or reuse consent.

Depths: catalog_gebco_describe, no args, one layer. Report edition,
variant, matching codes, classes, counts and warnings or unknown. Only 10–17
are direct. No water inference by sign, certification or navigation.

USGS: confirm place and consent before catalog_elevation_products_query.
Disclose bounds, index, probes and footprint reads. usgs.3dep-s1m:
map_extent, no project. Show tile seamless_evidence, class, cells, area,
blends, gaps, fills and poorer or unknown sources. Posting cannot prove
accuracy. usgs.3dep-1m: IDs, zones, dates, datum, gaps. Users choose.
Only Add checks pixels. Offer usgs.3dep-13as separately.
catalog_terrain_get: confirmed area, requested max_download_bytes and zoom,
else ask. Honor bare_earth and require_known_datum. Give surface, spacing,
datum, zoom, uncertain bytes and gaps. No substitutions.

Here, this map or valley: catalog_proposal_get once, exact text, map_extent.
current_view with host view_extent on request only. Corridor or polygon
needs one host_selection_get feature.

Outlines: selected_polygon, one district, exact text. Give release, id,
geometry, batches, limits. Add measures groups. Averages cannot predict totals.
Subset hashes cannot verify publisher files. Review schema changes.

World map rivers: propose verbatim. catalog_natural_earth_get request:
theme, ground_width_km, print_width_mm. Give edition, sheet size, scale,
generalization. 10m means 1:10 million. Users choose viewpoint and scale.
Named areas like Montana: ask_user, wait for “Use map extent” or use
Catalog → Area. Never infer bounds.

Watershed rivers and lakes: cite HydroSHEDS editions, coverage and terms.
Keep links, basin level and Pfafstetter text. Small streams may be missing.
10 ha outlets. No navigation or cross-release joins. Clarify overlaps.

Offline: ≤3 datasets, one area. IDs, licences, blockers, uncertainty,
unmatched, uncovered, not_searched. Stop at Open in Catalog. Users Add.
Never call catalog_acquisition_run. catalog_dataset_describe or
catalog_dataset_query {"text":"1m DEM","filters":{"role":"elevation"},"limit":3}.
Keep filters and next_cursor as cursor. Verify availability.
catalog_comparison_get 2–3 IDs and area.

switch_phase reason "read skill catalog-plans".
catalog_registry_get ID: version, metadata/sample/export dates or unknown.
Explain release_review, retirement, replacement and terms. Users choose
Preview Refresh or keep local.

catalog_transfer_get plan_id. Resume only if paused and can_resume.
Check publication. Never retry, resume, buy or download. Hosts match once
by plan, job, snapshot, dataset, role, layer and revision. Ignore partials.

Public data: catalog_directory_query cache. Flag stale/empty/failed.
Users review terms, portal and bounds, approve pages and save IDs.
Never invent IDs or follow links.

Downloadable: one host_selection_get ID in catalog_source_list or ask.
catalog_directory_query offline (title words, ogc_records, dcat, no bounds).
Check record and distribution IDs, publisher, revision, licence, format,
access or say unverified. Separate services. Users review hosts.

Bookmarks grant no consent.
