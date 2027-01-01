---
id: frame-orientation
version: "1"
tools: ["host.selection.get","page.tree.list","art.tree.list","art.frame.get","art.frame_override.list","page.frame_grid.list","page.north_arrow.get","page.scale_bar.get","page.frame_grid.set","page.north_arrow.add"]
---
# Read a rotated map sheet

Use the selected live frame on one page. Review is read-only unless the
user specifically requested one grid or linked arrow. A scale bar alone
belongs to map furniture. No navigation or magnetic bearing is certified.

1. Match host_selection_get to page_tree_list, art_tree_list, art_frame_get
   and art_frame_override_list. Confirm visible top-level art, page, frame
   ID, CRS, rotation and resolved scale. Ask for a selection on ambiguity.
2. Use page_frame_grid_list to compare WGS 84 meridians and parallels in
   degrees with a projected distance grid. A 1 km grid means 1,000 m in
   projection space. Require a verified linear conversion. For geographic
   frames choose a suitable projected grid CRS in Layout or ask for a
   graticule. Never silently change the map projection.
3. Report frame-centre convergence and true and grid north clockwise from
   page up. The frame and view can both rotate. A linked arrow can have a
   different reference. Use page_north_arrow_get and page_scale_bar_get.
   Report scale variation, suppressed labels, projection gaps and missing
   measurements explicitly. Check whether an arrow adds useful context.
4. Only the host can offer a complete replacement through page_frame_grid_set.
   It keeps each original style, interval, CRS, order and label. Show the
   addition and require review. For an explicit arrow request, review a
   single page_north_arrow_add linked to that frame. Existing arrow or
   interval edits stay in Layout. Locks, stale replies and Cancel stop.
5. Re-read the result. Check line density, edge collisions and trim at
   final size, then use page-preflight. Offer Undo if the proof suffers.
   A graticule may be enough when the reader already knows the orientation.
