---
id: source-credits
version: "1"
tools: ["host.selection.get", "page.tree.list", "art.tree.list", "art.frame.get", "art.frame_override.list", "layer.tree.list", "catalog.source.list", "catalog.source.describe", "catalog.dataset.describe", "terrain.layer.get", "page.attribution.get", "page.preflight.run", "art.text_layout.get", "page.attribution.add", "art.text.add"]
---
# Check page credits

Review the sources behind the visible map. A request to find data or hide a
layer named Credits is a different task. This review is offline and never
establishes permission to redistribute the data.

Use host_selection_get, page_tree_list, art_tree_list, art_frame_get,
art_frame_override_list and layer_tree_list for the frame, visibility,
scale and existing text. Without a frame give a source inventory only.
Check catalog_source_list, catalog_source_describe and the bundled
catalog_dataset_describe. Preserve the exact required text. Distinguish it
from courtesy lines and report restricted, unknown or missing terms.
For local data use verified notices tied to the layer ID. Check recorded
terrain provenance with terrain_layer_get. Never infer terms from a name,
a URL, a text item or a model response. Never fetch missing metadata.

Inspect page_attribution_get and page_preflight_run. The person reviews
the actual credit lines and proposed placement. Only after approval can
the host add a missing frame-linked block with page_attribution_add or
approved local notice text with art_text_add. Preserve manual text and
avoid duplicates. Re-read the block, check art_text_layout_get, and run
preflight again. Stop for a changed source, lock, missing licence, stale
block, conflicting credit or clipping. Recheck static text whenever data
changes. Use Layout to reconcile existing credits or crowded pages.
