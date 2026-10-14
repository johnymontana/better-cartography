- Keep each map's agent conversation history in a private local SQLite store
  (`~/Library/Application Support/Better Cartography/Conversations/<document_id>.sqlite`,
  never in the package) with bounded tool payloads and thumbnails, operation provenance,
  reopen reconciliation that never resumes work, retention, delete, history export,
  metadata-only redacted diagnostics and Map › Conversation History…; a copy made by
  Save As, Save To or Duplicate starts with an empty history and imports the original's
  only on request (#324). Only credential syntax is redacted from what is stored, so the
  user's prose is kept exactly, and an agent change counts as in the map only when a
  recorded chain of saves proves it on that reopening (otherwise it is marked unknown
  for inspection, also when an older copy or a restored version is reopened later). The
  proof compares revision numbers, so an unrecorded save that reaches the same revision
  number as the last recorded one is not detected.
