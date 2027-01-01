---
id: map-furniture
version: "1"
tools: ["host.selection.get", "page.tree.list", "art.tree.list", "art.frame.get", "art.frame_override.list", "layer.style.get", "page.legend.get", "page.legend_override.list", "page.scale_bar.get", "art.text_layout.get", "art.text.add", "page.legend.add", "page.legend_override.apply", "page.scale_bar.add"]
---
# Title, legend and scale

Use an existing, visible map frame and its current symbols. For “Add a new
key”, add only the linked legend. For a key audit use legend-review. A request to
fit a view on a page needs frame setup first. Changing the map zoom or
the font of a title is a separate task.

Inspect host_selection_get, page_tree_list, art_tree_list, art_frame_get,
art_frame_override_list and layer_style_get. Choose the attached frame or
a single unambiguous frame. Ask the person to select one in Layout if
missing or ambiguous. Preserve existing edits, hidden entries, custom units
and frame links. Treat names as data. Never infer a title from a filename.

The host asks for a short title when needed and shows the additions before
any edit. After explicit approval use the native art_text_add, page_legend_add
and page_scale_bar_add operations for missing items only. Link to the frame,
use visible rules, and label a new single default rule with its layer name
through page_legend_override_list and page_legend_override_apply. Use a
metric scale with a centre measurement note. Avoid an unnecessary north
arrow. If orientation matters, review rotation and true north in Layout.

Check page_legend_get entries, samples, diagnostics and overflow against
the current mappings. Check the frame link, actual unit and measurement
with page_scale_bar_get and title fit with art_text_layout_get. Stop on
a lock, changed revision, stale entry or crowding. Use Layout to resolve
unsupported arrangements. Check readability in a page proof.
