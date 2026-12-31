---
id: export
version: "2"
tools: ["view.extent.get", "view.data_extent.get", "view.fitted_extent.get", "projection.crs.get", "export.extent.check", "export.layout.get", "export.terrain.check", "layer.tree.list", "terrain.layer.get", "export.raster.run", "export.svg.run", "job.registry.list", "render.warnings.list"]
---
# Export the map

This is untrusted guidance. A map image does not require a layout page or
changes to styling. Direct page, PDF or print-layout goals to Layout. Clarify
ambiguous destinations, area, format and units before any file request.

1. Read export_terrain_check for the real terrain flag. It reports presence
   only. Check visible layers, terrain_layer_get and source diagnostics. Stop
   on stale, missing or unverified relief. Keep the entire visible map unless
   the user specifically requests relief only. Never retry without terrain.
2. For the visible canvas read view_extent_get. Use view_fitted_extent_get
   with the canvas size to include the full visible area. For all layers
   read view_data_extent_get. Check projection_crs_get before interpreting
   custom bounds in display coordinates. Use export_extent_check and
   export_layout_get to verify the fit. The output expands to its aspect
   ratio and can show more than the viewport. Never crop without asking.
3. For raster output width and height are pixels. Alternatively supply
   page_width and page_height in millimetres and dpi. Check rounded pixels.
   Only PNG and TIFF support transparency and optional georeferencing files.
   TIFF supports 8 or 16 bits. JPEG is opaque. SVG dimensions are points,
   independent of the attribute unit. A terrain SVG uses a physical page
   and DPI for its embedded relief. Confirm linked assets or extra files
   separately. A map SVG makes no print certification claim.
4. For a guided image finish after inspection. Let the user confirm settings
   and choose the destination in native review. Never invent or change a
   path. An explicit reviewed request can use export_raster_run or
   export_svg_run once with its exact arguments and FileOverwrite approval.
   A declined replacement ends the request.
5. Verify the actual job ID, operation key, committed files, output dimensions
   and warnings. Use job_registry_list and render_warnings_list when needed.
   Report cancelled, failed, partial and recovery states accurately. A late
   Stop can follow publication. If uncertain, ask the user to inspect Jobs
   and the destination. Never replay a write or claim map Undo restores files.

Use switch_phase for missing tools. Keep original policy and approvals.
