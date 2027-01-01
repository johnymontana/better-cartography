---
id: analysis-sensitivity
version: "1"
tools: ["host.selection.get","layer.tree.list","data.layer.describe","data.projection.describe","data.geometry.check","table.page.query","data.derived.describe","data.derived.preview","data.derived.apply"]
---
# Compare two spatial assumptions

Use this when a reader asks how a different straight-line distance limit,
boundary rule or buffer radius changes the answer. A single buffer belongs
to distance-buffer. A single join belongs to spatial-relationships.

1. Confirm one change. Compare two inclusive nearest limits or two fixed
   positive buffer radii in metres or kilometres. Reject missing or mixed
   units. For point-in-polygon inclusion compare within and covered_by.
   Keep the primary layer, second layer, stable key fields, feature
   selection, projection, precision and output mode constant.
2. Check `host_selection_get`, `layer_tree_list` and `data_layer_describe`.
   Require one stable integer or text key per input named id, code, key or
   ending in _id. Check selected primary row IDs against stable values via
   `table_page_query`. The second layer is always complete. Never turn a
   partial or stale selection into a whole-layer comparison.
3. Use `data_projection_describe` for each layer. Confirm one local projected
   EPSG code. Review coverage and the 1% sampled scale error limit for
   distance work. Restrict distance operations to 256 primary features.
   Use `data_geometry_check` for validity and independent input snapshots.
4. Present the exact two assumptions and layer order for review. For each
   call `data_derived_describe` followed by `data_derived_preview` with
   the identical request. Check the document, revision, keyed input
   fingerprints, selection, counts and conflicts. Output fingerprints
   include result bytes and may differ. Stop on any input change.
5. Report stable matches, gains, losses and exclusions from the complete
   primary totals. A wider nearest limit is inclusive and retains all
   earlier matches. Nearest output rows include unmatched records with
   null distances. Only up to 64 key samples are available. Identify
   examples as samples unless complete. A planar straight line ignores
   routes, barriers and travel time. For location use unique primary keys.
   Within excludes boundary-only points. Covered by retains them. For
   buffers compare output and collapsed shapes and chord error. Never
   translate buffer counts into a list of sites served.
6. Discard leaves all layers intact. Recheck the chosen report and open
   the live offer in Geoprocessing → Prepare Vector Layer. Review Estimate
   and Run again. Only the user's native Add can publish the selected
   result through `data_derived_apply` as a new layer. Undo reverses Add.
   Never submit a write or replacement from chat.
