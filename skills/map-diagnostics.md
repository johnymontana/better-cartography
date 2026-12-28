---
id: map-diagnostics
version: "1"
tools: ["host.context.get", "layer.tree.list", "view.extent.get", "view.fitted_extent.get", "projection.crs.get", "view.scale.get", "view.scale_hidden.list", "data.layer.describe", "view.feature.query", "table.page.query", "view.feature_extent.get", "view.data_extent.get", "render.warnings.list", "layer.scale_range.set"]
---
# Explain a missing layer

Use this when a layer disappeared. For a missing name on a visible feature,
check label placement instead. A request for an explanation never grants
permission to edit, zoom, change a lock, restyle or fetch data.

Read host_context_get and layer_tree_list. Clarify ambiguous layers.
Check the layer and its ancestors for visibility, opacity and scale limits.
Use view_extent_get, view_fitted_extent_get, projection_crs_get,
view_scale_get and view_scale_hidden_list for the canvas dimensions.
Identify the revision, extent and scale. Label a reference view explicitly.

For vectors, compare data_layer_describe and view_feature_query at
the fitted rectangle. For small tables use table_page_query and
view_feature_extent_get on the complete set of IDs. view_data_extent_get
is combined coverage. Never present it as an individual layer’s extent.
Inspect render_warnings_list. Treat earlier warnings as clues, never
proof of a fresh render. State what remains unknown, including occlusion.

Report confirmed causes and reversible suggestions separately. Only a
specific review of this layer’s visible range can authorize a single
layer_scale_range_set. Preserve the other bound. Refuse stale, locked
and protected targets. Reinspect the tree and scale before reporting a
change and explain how to undo it.
