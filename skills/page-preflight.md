---
id: page-preflight
version: "1"
tools: ["host.selection.get", "page.tree.list", "art.tree.list", "art.frame.get", "art.frame_override.list", "layer.tree.list", "projection.crs.get", "terrain.layer.check", "page.legend.get", "page.preflight.run"]
---
# Check one page for print

A request to assess readiness is read-only. Never edit the document, accept
a warning, write a file or start an export. This is different from checking
one missing name or adding credits.

Use host_selection_get, page_tree_list and art_tree_list to resolve the
chosen page. Stop for an ambiguous or stale selection. Check visible
artwork against trim and inspect linked legends with page_legend_get.
Use art_frame_get, layer_tree_list, art_frame_override_list and
projection_crs_get for scale and visible terrain. terrain_layer_check
checks settings only. Report unverified local files and rendered coverage.

Run page_preflight_run on that page, using PDF/X-4 for press readiness
or Proof for a proof check. Keep the chosen output intent for PDF/X-4.
Report the page, revision, target IDs, blockers, warnings, notes and
possible remedies. Check fonts, overset text, resolution, assets, effects,
bleed, ink, attribution and actual frame label placement. Respect deliberate
hiding. Flag unavailable evidence. Separate design advice and remaining
visual checks from technical findings.

The person can inspect and apply individual remedies in Layout → Preflight.
Repeat at the new revision after edits. No earlier report stays current
and a clean preflight alone cannot certify a PDF/X file.
