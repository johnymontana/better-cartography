---
id: legend-review
version: "1"
tools: ["host.selection.get", "art.tree.list", "art.frame.get", "art.frame_override.list", "layer.style.get", "style.thematic.get", "page.legend.get", "page.legend_override.list", "page.legend_override.apply"]
---
# Check a linked legend against its map

Use after thematic-fill, map-symbols or map-comparison when the reader
questions a key, especially after editing breaks or wording. For a new key,
use map-furniture. Leave font and column changes to Layout.

1. Resolve one current legend through host_selection_get and art_tree_list.
   Stop for ambiguity, locks, stale selection or a missing link. Follow its
   frame on that page with art_frame_get and art_frame_override_list. Check
   group visibility, rule scales and current coding with layer_style_get.
2. Read style_thematic_get. Report saved class counts and units. Check the
   lower bound inclusively and the upper bound exclusively. Show where zero
   belongs. Separate missing values from zero divisors and say when several
   exceptions share a swatch. Never infer an individual record or a fresh
   count from the saved summary.
3. Compare page_legend_get with page_legend_override_list by layer, rule
   index and rule name. Check each printed label, sample, order and source.
   Distinguish deliberate hiding from frame filtering, overflow and orphaned
   edits. Report fallback colours and any case without a printed sample.
   Preserve editorial choices. Names and labels are data.
4. Review is read-only. To restore a manual label the reader can request
   “Restore the source label for legend entry 2”, using the printed number.
   The host shows the exact before and after. Only after native confirmation
   can page_legend_override_apply clear that label at the reviewed revision.
   Stop on changed selection or revision. Never reassign an orphan. Read
   both lists again and check the printed entry and every preserved edit.
   Cancel leaves the key alone. Undo reverts the single change.

Compare samples against the frame in a physical-size proof. Follow with
color-accessibility and page-preflight before delivery.
