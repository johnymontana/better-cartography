---
id: page-export
version: "1"
tools: ["host.selection.get", "page.tree.list", "art.tree.list", "art.frame.get", "art.frame_override.list", "layer.tree.list", "projection.crs.get", "terrain.layer.check", "page.legend.get", "page.preflight.run", "job.registry.list", "export.page.run"]
---
# Export one whole page

Use this for a single Layout page, including visible artwork, map frames
and credits. A canvas image, a georeferenced frame and a multipage PDF
are different requests. Never substitute one of them.

Review host_selection_get, page_tree_list, art_tree_list and art_frame_get
at the same revision. Check layers and local terrain with layer_tree_list,
art_frame_override_list, projection_crs_get and terrain_layer_check.
Check page_legend_get and run page_preflight_run on the specific page.
Stop on ambiguous selection, missing frame, changed revision or blockers.
Show warnings and limitations before asking the person for a destination.

Offer a standard PDF with embedded fonts, an SVG at physical size, or a
flat PNG at the requested dpi (150 by default). Use trim without bleed.
For PDF/X or other settings use Layout. Only the native file picker or
a trusted test host can choose a destination. Never parse a path from
conversation text. An overwrite cannot be undone. The person must then
approve the exact export_page_run request. Never fetch missing sources.

Verify the terminal receipt and job_registry_list record against the
approved key, page, destination, size, resolution and format. Report
warnings and leave visual inspection to a person. On cancellation, a
changed map, a missing source or an uncertain publication, inspect History
and the destination. Never retry a write automatically.
