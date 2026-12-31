---
id: offline-review
version: "1"
tools: ["catalog.offline.describe", "catalog.source.list", "layer.tree.list", "view.extent.get", "host.context.get", "view.fitted_extent.get", "view.lonlat_extent.get", "data.derived.list", "data.raster.list", "data.raster.get", "terrain.vector_lineage.get", "terrain.source_conflict.list", "terrain.source.verify"]
---
# Check offline readiness

Audit only. Never acquire files, modify the document, test the network,
infer credentials or turn an unknown into ready. Pinning, downloading,
copying and relinking each require their own user authorization.

Use catalog_offline_describe, catalog_source_list and layer_tree_list.
Include hidden layers in the inventory. For each layer
separate local rendering from original files pinned for reuse. Explain
partial deliveries, unreadable sources, missing links, and what the
user can do next. Visited tiles cannot demonstrate full coverage.

Use view_extent_get. For an attached canvas check host_context_get and
view_fitted_extent_get. Convert coverage bounds with view_lonlat_extent_get
and compare the delivered and originally requested areas. Bounds may
exclude part of the view. An enclosing rectangle can still contain gaps.

For local terrain use terrain_source_conflict_list and the read-only
terrain_source_verify job. Check linked GeoTIFFs with data_raster_get.
Avoid remote checks. Unknown or unavailable inputs remain unverified.
Use data_derived_list and data_raster_list to check recipe inputs.
Use terrain_vector_lineage_get for generated vectors. Historical
lineage records are insufficient to certify offline regeneration.
