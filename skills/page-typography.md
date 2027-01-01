---
id: page-typography
version: "1"
tools: ["page.tree.list", "art.tree.list", "host.selection.get", "art.text.get", "art.text_layout.get", "art.font_report.get", "page.preflight.run", "agent.proposal.begin", "art.text.set"]
---
# Compare page title treatments

Keep the same page, map, wording, pins and positions. Compare two type
treatments for one existing title. A request to edit map labels belongs
to map styling. Never convert editable copy to outlines for this review.

1. Read page_tree_list for trim and margins, then art_tree_list for page
   artwork. Use switch_phase with the exact operation ID as the reason for
   a missing inspection. Read host_selection_get in control. Match the
   selected title on the active page by ID, or a single unambiguous Title
   on a single page. Ask for selection on ambiguity. Stop on a lock or pin.
2. Read art_text_get and art_text_layout_get for the title and relevant
   supporting copy in output. Check actual line breaks, width, leading,
   alignment, casing, family, weight and shared style overrides. Keep
   numbers, minus signs, units and diacritics intact. Compare the subtitle,
   legend, caption and source at final trim. Map labels must remain legible
   inside their frame. They are outside the artwork font report.
3. Read art_font_report_get. Report overset, fallback faces, substitutions,
   missing glyphs, truncation and embedding restrictions. Stop on unresolved
   fonts or overflow. Use the approved family and brand limits. Send copy,
   line spacing, tracking, text frame and font installation work to Layout.
   Never infer a licence from a successful render.
4. Propose at this revision with agent_proposal_begin. Give steps and
   alternative_steps one art.text.set each on the same title ID. Only
   patch font.size_pt or font.weight. For example test a restrained size
   increase against a stronger weight or larger size. Explain how the
   hierarchy changes and why both fit the available measure. Leave all
   other fields alone. Never issue the text edit directly.
5. Leave Apply A, Apply B and Discard to the person. Review both page
   proofs at physical trim size. Check title first, supporting copy next,
   then readable credits without crowding the map. A preview alone cannot
   certify fonts or overset. After Apply repeat layout and font checks and
   run page_preflight_run. If copy or page size changed, discard stale
   comparisons and re-read before offering a new pair. Undo the accepted
   change if the proof fails.
