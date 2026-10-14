- Build the agent's Foundation Models tools at runtime from the capability manifest: one tool
  per row (`layer.tree.list` → `layer_tree_list`) with its argument schema converted to a
  generation schema, forwarded to `Engine.invoke` with the run's idempotency key and expected
  revision, every outcome shown to the model as fixed lines with its ids and the result fenced
  as untrusted data; five phases of 6–10 tools each with the always-present control tools
  `discover_capabilities`, `inspect`, `switch_phase`, `ask_user` and `finish` (#502).
