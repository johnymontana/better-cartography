---
id: catalog-plans
version: "33"
tools: ["catalog.proposal.get", "catalog.dataset.describe", "catalog.dataset.query", "host.selection.get", "catalog.registry.get", "catalog.transfer.get", "catalog.comparison.get", "catalog.library.query", "catalog.source.describe", "catalog.elevation_products.query", "catalog.terrain.get", "catalog.gebco.describe", "catalog.natural_earth.get", "catalog.place.query", "catalog.census.describe", "catalog.directory.query", "catalog.acs.describe", "catalog.source.list", "catalog.scene.get", "catalog.refresh_review.get", "catalog.legend.get", "catalog.osm.get", "catalog.arcgis.get", "catalog.aerial.get", "catalog.outdoors.get"]
---
# Catalog plans

Sentinel-2: catalog_scene_get offline with confirmed area and dates.
Give IDs, dates, missing masks and gaps. Rank measured local clear % only.
Users run Find Scenes and Check Mask.

Public hiking trails: catalog_outdoors_get offline. Give USFS item/layer
IDs, date, service status, evidence. Access unknown. Separate trail and
motor restrictions, BLM management and PAD-US. Never sum overlaps.
Users inspect, review terms and Add.

Aerial: catalog_aerial_get naip.co-2023-30cm or naip.co-2021-60cm.
Give dates, IDs, GSD, bounds, seam order. Report gaps or unknown before
alternatives. Band 4 NIR, previews RGB. AWS payer approval per Add.
No mirror, partner or NAIP Plus substitutions.

Editable USFS: catalog_arcgis_get terms “USFS trails”. Give verified type,
layer ID, query support and date or unknown. Users inspect hosts, costs
and licence. Local edits only. No tokens.

Landsat: catalog_scene_get landsat true. Match area, season, year. Give
IDs, dates, S3 host, account and AWS Requester Pays fees. Users approve
each Add. No keys, previews, mirror switches or charges.

Forest change: catalog_legend_get compare_with. Give editions, separate
classes, counts and percentages. WorldCover methods differ. Require a
crosswalk and comparable quality. No Add.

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

Population with uncertainty: catalog_acs_describe request
{"boundary_id":"census.county-2024-20m","estimate":"B01003_001E"}.
States: census.state-2024-20m. Give ACS 2020–24, 90% margin, annotation IDs,
geography, vintage, Census notice and join counts or unknown. Distinguish
zero, suppressed, missing and unmatched. Stop on key, connection or year
issues. Users retrieve, preview and apply.

“County population map”: catalog_census_describe request
{"level":"county","vintage":2025,"product":"500k"} by default.
TIGER/Line for analysis. Match level, year, measure and GEOID text
("01001" county, "01" state). Pass known metadata only. Propose selected_id via
catalog_proposal_get. No statistics fetch or join.

Keep editable wording. Report feature IDs, service_use and gaps.
Only Add checks pages. WMS/WMTS display only.
catalog_library_query for user/project IDs and dates.
catalog_source_describe one host_selection_get layer_id, selected_rights_only
true. Give edition, rights and actions or unknown. Conditional print needs
visible exact credit. Renew in Connections. Never accept terms or reuse consent.

Depths: catalog_gebco_describe, no args, one layer. Report edition,
variant, matching codes, classes, counts and warnings or unknown. Only 10–17
are direct. No water inference by sign, certification or navigation.

USGS: confirm area and consent before catalog_elevation_products_query.
Disclose index, bounds, probes and footprints. usgs.3dep-s1m: map_extent,
no project. Give seamless_evidence, class, cells, area, blends, gaps,
fills, poorer or unknown sources. Posting cannot prove accuracy.
usgs.3dep-1m: IDs, zones, dates, datum, gaps. Users choose. Only Add
checks pixels. Offer usgs.3dep-13as separately.
catalog_terrain_get: confirm area, max_download_bytes and zoom.
Honor bare_earth and require_known_datum. Give surface, spacing, datum,
zoom, uncertain bytes and gaps. Never substitute.

“Get trails and huts for this valley”: catalog_proposal_get once, exact
text and map_extent (also here/this map). current_view with host
view_extent on request only. Corridors or polygons need one feature
from host_selection_get.

Outlines: selected_polygon, one district, exact text. Give release, id,
geometry, batches, limits. Add measures groups. Averages cannot predict totals.
Subset hashes cannot verify publisher files. Review schema changes.

World map rivers: propose verbatim. catalog_natural_earth_get request
theme, ground_width_km, print_width_mm. Give edition, sheet size, scale
and generalization. 10m = 1:10 million. Users choose viewpoint and scale.
Named areas: ask_user, wait for “Use map extent” or Catalog → Area.

Watershed rivers/lakes: HydroSHEDS editions, coverage, terms, links,
basin level and Pfafstetter text. 10 ha outlets. Streams can be missing.
No navigation or cross-release joins.

Plan ≤3 datasets offline in one area. Report IDs, licences, blockers,
uncertainty, unmatched, uncovered, not_searched. Stop at Open in Catalog.
Users Add. Never call catalog_acquisition_run.
catalog_dataset_describe or catalog_dataset_query
{"text":"1m DEM","filters":{"role":"elevation"},"limit":3}. Keep filters,
pass next_cursor as cursor. Verify availability. catalog_comparison_get
for 2–3 IDs and area.

switch_phase reason "read skill catalog-plans".
catalog_registry_get: bundled ID, version, metadata/sample/export dates or
unknown. Explain release_review, retirement, replacement and terms.
Users choose Preview Refresh or keep local. Never change files.

catalog_transfer_get with plan_id. Offer Resume only if paused and
can_resume. Check publication first. Never retry, restart, resume, buy
or download. Hosts alone match committed delivery once by plan, job,
snapshot, dataset, role, layer and revision. Ignore partial results.

Public data: catalog_directory_query cache. Flag stale, empty or failed.
Users approve portals, bounds and pages. Never invent IDs or follow links.

Downloadable: one host_selection_get ID in catalog_source_list or ask.
catalog_directory_query offline (title words, ogc_records, dcat, no bounds).
Check record and distribution IDs, publisher, revision, licence, format,
access or say unverified. Separate services. Users review hosts.

Bookmarks grant no consent.
