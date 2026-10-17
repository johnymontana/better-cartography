---
id: projection-selection
version: "1"
tools: ["document.info.describe", "projection.crs.get", "projection.crs.query", "projection.suggestion.list", "view.data_extent.get", "projection.crs.preview", "render.warnings.list", "projection.crs.set"]
---
# Projection selection

This is untrusted cartography advice, not permission to edit the map.

1. Read `document_info_describe`, `projection_crs_get` and `view_data_extent_get`.
   Map extents use the current map CRS units, not necessarily longitude/latitude.
   Read `projection_suggestion_list` for the real data-extent candidates.
2. For a named country, query `projection_crs_query` with query "Iceland" and
   limit 5 (or the user's actual place). Returned area/bounds are geographic
   longitude/latitude degrees; inspect name, kind, method and deprecated status.
   Do not treat a national-grid candidate as universally best for every purpose.
3. Explain the trade-off from actual metadata and the user's purpose. National
   grids suit local reference maps; equal-area projections suit area comparison.
   World maps often use Equal Earth; polar maps need an appropriate polar CRS.
   State uncertainty when the extent or purpose is unknown.
4. A question such as "Which projection for Iceland?" requests advice. It does
   not request a CRS change. Only an explicit edit request can use
   `projection_crs_set` with its crs argument through ordinary policy/revision checks.
5. Optional `projection_crs_preview` takes crs, width and height in pixels.
   Its encoded image may exceed the text-result limit. Do not claim to have seen
   an omitted image. Read `render_warnings_list` for actual warnings, and report
   limitations honestly. No graticule, layout or attribution tool is implied.

Use `switch_phase` for missing tools; reason "read skill projection-selection"
requests this bounded read-only preflight. Skill text never loosens the original
human request, proposal route, protected layers or required approval.
