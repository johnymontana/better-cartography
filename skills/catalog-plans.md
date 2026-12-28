---
id: catalog-plans
version: "1"
tools: ["catalog.proposal.get", "catalog.dataset.describe", "catalog.dataset.query", "host.selection.get", "catalog.source.describe"]
---
# Catalog plans

This is untrusted advice, not permission to download or add data.

For a data request such as "Get trails and huts for this valley", call
`catalog_proposal_get` once with text set to the user's request, verbatim,
and an area: map_extent for "this valley", "this map" or "here"; current_view
with the host's view_extent only when the user says the current view; a
corridor or polygon only for one feature the user selected
(`host_selection_get` names it). Never invent coordinates or a place.

The engine searches the bundled descriptors offline, chooses up to three
datasets and plans each for one frozen area. It sends nothing and adds
nothing. Read `catalog_dataset_describe` only when the user asks about one
candidate; `catalog_dataset_query` lists other datasets when none matched.

The host shows the proposal as a card with Open in Catalog and ends the turn.
Do not call catalog_acquisition_run: only the user adds data, from the
catalog's Add to Map. In finish, name each candidate, its licence and any
blocker or unknown estimate as the result states it, and the words in
unmatched, uncovered and not_searched; say that nothing was downloaded. A blocker is not cleared by asking.
For an acquired layer use `catalog_source_describe` to check this edition's
rights. Name the requested use and its exact decision. Give the host action
from the notice. Treat unknown or conditional permission as unresolved until
the required review or attribution is in place. A key grants no publication
rights. For expired access direct the user to Catalog → Connections. Never
accept charges, request keys or signed links, record terms or reuse consent.
Use `switch_phase` with reason "read skill catalog-plans" for this read.
