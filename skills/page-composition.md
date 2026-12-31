---
id: page-composition
version: "1"
tools: ["page.tree.list", "art.tree.list", "host.selection.get", "art.frame.get", "page.legend.get", "page.scale_bar.get", "page.preflight.run", "agent.proposal.begin", "art.node.set"]
---
# Keep the map clear when placing a locator

Use this for a page with a main map, an existing live locator, a linked
legend and a scale bar. For missing artwork, ask for setup first. Creating
or retargeting a locator, changing a view or resolving a rotated frame
requires Layout. A locator earns its space when it tells readers where
the detailed map sits in a wider region. Ask before adding context.

1. Inspect host_selection_get, page_tree_list and art_tree_list. Confirm
   active page, actual trim, brand margins, locks, pins, grouping and
   available space. Keep the main map dominant. Read the title first,
   then the route, then the key, scale and credits. Keep credits readable.
   Never choose an object by its name alone.
2. Use switch_phase to output with the dotted inspection ID as the reason
   for each missing tool. Inspect both frames with art_frame_get. Match
   a smaller locator showing a broader extent in the same CRS, with the
   whole main extent inside. Acknowledge scale and orientation. Preserve
   frame overrides and check any true north arrow against the main map.
   Read page_legend_get and page_scale_bar_get. Both must link to the
   main frame ID. Stop on ambiguity, overflow or missing measurements.
3. Run page_preflight_run with the proof profile for the page. Report
   overset, bleed, font or attribution findings. Stop on overset. Reserve
   the entire main map rectangle, including the route and both endpoints.
   Keep a gutter of at least four points around each accessory. Align a
   side column or a footer to the map edges. Use measured bounds rather
   than guessed legend height. Respect wider brand margins.
4. With agent_proposal_begin stage only art.node.set translations of the
   locator or legend. Keep the first four transform entries. Adjust the
   last two by the desired horizontal and vertical offsets in page points.
   Omit fixed objects. No changes to the main frame, legend entries, scale
   link, data, extent, rotation or page setup. If space runs out use
   Layout to choose another composition. Never unlock or unpin.
5. Leave Apply or Discard to the person. Compare the native page proofs,
   then inspect a proof at final trim size. Verify both route endpoints,
   unobstructed key, context, scale units and any north arrow. After a
   page orientation or copy change, discard stale coordinates, repeat
   the reads, preflight and alignment checks, and propose anew. Reuse
   source layers without reprocessing them.
