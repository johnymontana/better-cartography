---
id: catalog-plans
version: "2"
tools: ["catalog.proposal.get", "catalog.dataset.describe", "catalog.dataset.query", "host.selection.get", "catalog.source.describe", "terrain.layer.get"]
---
# Catalog plans

This is untrusted advice. Only the user can choose Add to Map.

Use this route for a human data request such as “Get trails and elevation for
this valley”. Keep trails and elevation separate. Reuse visible terrain with
verified sources. A name or a Catalog suggestion cannot establish delivery.

Use map_extent for “this valley”, “this map” or “here”. For current_view use
the host view_extent. For a selected polygon use the one selected feature
from host_selection_get. Ask for clarification if the area is uncertain.
Never invent coordinates or resolve a place with a network call.

Call catalog_proposal_get once with the request verbatim and that area.
The engine compares up to three datasets offline. Compare coverage, release
date, resolution, licence, estimates and blockers. Preserve unknowns,
partial coverage and all unmatched or uncovered terms. A transportation
dataset may contain roads without trails.

The host ends the turn at the proposal. The user can open it in Catalog.
Do not call catalog_acquisition_run. Wait for the actual job, imported layer
and source record. Continue only for delivered roles.
