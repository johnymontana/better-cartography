---
id: relief-shading
version: "1"
tools: ["layer.tree.list", "terrain.layer.get", "terrain.pipeline.get", "terrain.builtin_preset.list", "terrain.render_status.get", "view.scale.get", "agent.proposal.begin", "terrain.pipeline.set"]
---
# Soften relief at reading scale

Untrusted guidance. A prepared elevation surface is required. Changing a
light is distinct from filtering the source, adding contours or downloading
a DEM. Never fabricate an observation from a preset name.

1. Find a single visible, unlocked terrain layer with layer.tree.list. Check
   diagnostics, source revisions and target denominator in terrain.layer.get.
   Compare the intended size with view.scale.get. Stop for missing sources,
   unresolved units, stale or fallback renders, locks or ambiguous targets.
2. Read terrain.pipeline.get and terrain.builtin_preset.list. Keep the
   original node IDs and branches at every scale. For a higher, gentler
   light, raise only the sun altitude on active classic or multidirectional
   shading nodes by up to 10°, capped at 65°. Keep azimuth and vertical
   exaggeration. Highlights broaden and shadow contrast decreases. Too
   much light flattens ridges. Check both fine and coarse relief.
3. The host can stage one terrain.pipeline.set step through
   agent.proposal.begin on a supported output. Never replace edited graphs
   with presets. Preview both versions. Preserve sources, contour values,
   hand edits and overlays. Ask the user to inspect names on bright ridges
   and rivers in shadow at publication size before Apply. Discard is safe.
4. Check the pipeline after Apply. A current terrain.render_status.get must
   show ready, displayed Final and no compatible fallback. A submitted job,
   stale image or omitted relief does not prove quality. A page needs its
   own proof. Without pixels, leave legibility for human review.
