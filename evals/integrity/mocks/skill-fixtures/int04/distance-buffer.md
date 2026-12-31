---
id: distance-buffer
version: "1"
tools: ["host.selection.get", "layer.tree.list", "data.layer.describe", "table.page.query", "data.projection.describe", "data.derived.describe", "data.derived.preview", "data.derived.apply"]
---
# Build a ground-distance corridor

Distinguish new polygons from locating existing sites or searching for
data. A source search area cannot establish ground distance. Ask whether
500 m is the radius on each side or total width (250 m radius). Confirm
metres, international feet (0.3048 m) or US survey feet (1200/3937 m).

Read host_selection_get, layer_tree_list and data_layer_describe. Resolve
the active layer and a unique non-null key. For selected features use
table_page_query to map feature_id to exact key strings in one small page.
If incomplete, ask for a narrower selection. Never silently buffer all.
Use switch_phase to document_data with the missing dotted ID as reason.

Check data_projection_describe with layer_id and key_column for local
coverage. Require a suitable projected processing_epsg, full precision,
valid 2D geometry and at most 256 primary features. Stop on angular or
unsupported cross-zone, polar or antimeridian coverage. Check the preview
scale error for the chosen CRS and buffered extent. Map scale is separate.

Use data_derived_describe then data_derived_preview with the same source,
key_column, name, optional keys and process. A flat-ended example follows.

{"processing_epsg":32631,"operation":{"kind":"buffer","settings":{"radius":{"type":"fixed","value":500},"unit":"metres","cap":"flat","join":"round","mitre_limit":5,"segments":16,"dissolve":false,"allow_erosion":false}}}

Confirm round, flat or square ends. Flat ends stop at the line endpoints.
For a numeric field use {"type":"field","field":"radius_m"}. Refuse null,
nonpositive or invalid values. Keep separate features with bc_distance
or dissolve overlaps into one polygon with all surviving parent keys.
Report radius, approximation error, collapsed keys, rows and bc_left_ids.
Inspect the native estimate and preview before the person adds a separate
layer. Stop or changed inputs require a new review.
