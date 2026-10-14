# #324 conversation storage, operation provenance and privacy controls

Branch `issue-324-conversation-history-store`. Swift only (CartoAgent `Conversation/`
and a minimal app entry point); the only Rust change is the manifest rows.

## What shipped

- **Store** (`app/Packages/CartoAgent/Sources/CartoAgent/Conversation/`):
  `SQLiteConnection` (system `SQLite3`, no third-party package; WAL, foreign keys,
  `secure_delete`), `ConversationSchema` (version 1 in `PRAGMA user_version`, the tables
  and indexes of the shared contract), `ConversationRecords` (contract value types,
  snake_case JSON), `ConversationStore` (one per document file, synchronous, one lock),
  `ConversationService` (directory owner: open/reconcile, remove, remove all, retention,
  prune, import from parent, history export), `EffectReconciler` + `JobOutcomeSource`
  (+ `FakeJobOutcomeSource`, `NoJobOutcomes`), `DiagnosticsRedactor`, `DiagnosticsExport`.
- **Location and protection**: `~/Library/Application Support/Better Cartography/Conversations/`
  (0700), `<document_id>.sqlite` (0600; SQLite gives `-wal`/`-shm` the same mode) and
  `retention.json` (0600). Never inside the `.bcarto`. No custom cryptography: the
  assumption is the per-user home directory, these POSIX modes and FileVault. Deleted rows
  are overwritten (`secure_delete`) and the WAL is checkpointed after a delete/prune.
- **What is recorded**: runs (model identity, goal, base/final revision, transcript with
  reasoning entries removed and images replaced by a placeholder, ≤ 4 MiB), an append-only
  event log (prompts, user-visible rationale, responses, tool calls/results as
  `BoundedJSON` — args ≤ 8 KiB, results ≤ 16 KiB, original size and SHA-256 kept —,
  effects, approvals, constraints, goal, questions, attachments, sessions), effects keyed
  by `OperationKey` (`op:<run>:<index>`, the idempotency string for #43/#497), approvals
  bound by `bindingSHA256`, constraints/questions with their source event (provenance).
  Credentials are redacted before anything is written to the file: event text and payloads,
  run and conversation goals, conversation titles, and every string of a stored transcript
  (prompts, tool arguments, tool outputs; structure kept so it still decodes). Hidden
  reasoning is never stored. The stored transcript bounds tool data like the events do: a
  tool call's arguments over 8 KiB become `{"truncated": true, "bytes", "sha256", "prefix"}`,
  and a tool output's segments share one 16 KiB budget, cut with
  `… [truncated: N bytes, sha256 …]` (a structured segment over it becomes text).
- **Bounds**: attachment ≤ 512 KiB (`overBudget`), ≤ 32 MiB per document and ≤ 256 MiB
  across the root, evicted oldest first by when each was added (per document: insertion
  order; across documents: the `attachment.added` event's time), not by the event it belongs
  to (`blob = NULL, evicted = 1`, the record and an `attachment.evicted` event stay).
  Retention (`Keep forever` / 30 / 90 days) deletes conversations unused for longer, for
  every map: when the setting changes, when a map's store opens, and through
  `ConversationService.scheduleRetention()`, which `AppDelegate` starts at launch (first
  pass at once, then daily, off the main actor), so a map never reopened is pruned too.
- **Reopen**: `ConversationService.store(for:…)` checks the schema, prunes, reconciles and
  records the session (package path redacted). The app reaches it only through the
  document's `DocumentConversationSession` (`MapDocument.conversationSession`), which calls
  it once per document id per document session (again after a Save As adopts a new id, or
  after the history is deleted), so showing the sheet again never interrupts a live run,
  expires a current approval or adds a `sessions` row. Transient opens (retention, eviction)
  reuse an open store or skip the full-file `quick_check`; cross-document eviction opens
  nothing while the directory's total size is within the budget. Reconciliation compares
  effects with the revision the map was *opened* at: `MapDocument.read(from:)` reports it
  with `DocumentConversationSession.documentOpened(documentID:revision:)`, so edits made
  before the history is first opened do not hide an earlier session's unsaved effects; the
  `sessions.revision` row records the same value. Reconciliation only records: running →
  `interrupted`; pending approval → `expired("reopened")` (and can never be granted
  afterwards); prepared without job → flagged `abandoned`; prepared with job → completed
  `committed`, failed/cancelled `failed`, anything else `unknown` + `requiresInspection`
  (never retried, not changed by a later open); committed above the reopened revision →
  `notInDocument`. A newer schema is `incompatibleSchema`, a damaged/foreign file `corrupt`;
  both leave the file byte-for-byte unchanged and never touch the engine.
- **Save As / duplicate / relink policy**: history is keyed by `document_id`. Every in-app
  copy path (Save As, Save To, Duplicate) already forks the id (#496/#520), so a copy starts
  with an empty store recording `parent_document_id` in `meta`. History is shared only by
  the explicit "Import history from original…" (`importHistory`, copies rows once, remaps
  provenance, records `history.imported`). Nothing arrives live: pending approvals arrive
  expired ("imported"), running runs interrupted (with `run.interrupted`), and every effect
  is flagged `imported` — an unfinished one without a job also `abandoned`, one with a job
  (or already unknown) `unknown` + `requiresInspection` — and the copy's reconciliation
  leaves imported effects alone (their revisions and jobs are the original's). A Finder-level
  copy keeps the id and therefore shares one store; each session records its package path
  (hashed) so the audit shows both. Detecting that and forking on open is out of scope
  (limitation below).
- **Controls**: Map › Conversation History… (`MapDocument.manageConversationHistory(_:)`,
  `ConversationHistorySheet`, `ConversationHistoryModel`): list (title, start, last use,
  runs, size; this map and all maps), Export… (one or all, JSON), Delete…, Delete All…
  (NSAlert: "Removes this map's conversation records from this Mac. The map, its file and
  its undo history are not changed. This can't be undone."), Export Diagnostics…,
  retention popup, and "Import history from original…" shown only when the parent id has a
  store. An unreadable store shows "history unavailable … The map is not affected", and
  Delete All… stays enabled there ("Removes this map's unreadable conversation history file
  from this Mac …"), deleting the files without opening them. Viewing never creates a store,
  and read-only opens never give an empty file a schema. The history export is written 0600.
- **Diagnostics**: JSONL of metadata only (`at, kind, run_id, capability_id,
  outcome_kind, duration_ms, bytes, model, host`); never `text` or `payload`; host values
  redacted. Written only from the sheet's button, mode 0600; no telemetry, no upload (the
  local-only guard forbids networking in `Conversation/`). The #41 probe log is DEBUG-only
  and metadata-only and is left as is (no `/tmp` transcript exists any more).
- **Manifest**: `agent.history.list|export|remove` keep `pending-adapter #324` and now cite
  `bindings.native = ["MapDocument.manageConversationHistory", "ConversationHistorySheet"]`;
  new rows `agent.diagnostics.export` (action, file_overwrite, file_write + user_consent,
  `path`) and `agent.retention.set` (action, settings_change, user_consent, optional
  integer `days`, 0 = forever). Manifest now 185 operations: implemented 0,
  pending-adapter 160, host-only 18, unavailable 7.

## Verification (headless)

| Command | Result |
|---|---|
| `make bindings && make app-test` | BetterCartographyTests 130 tests in 19 suites, CartoAgentTests 99 tests in 17 suites, all pass (round 2) |
| `cd engine && cargo fmt --all --check` | clean |
| `cd engine && cargo clippy --workspace --all-targets -- -D warnings` | clean |
| `cd engine && cargo test -p carto-session capabilities` | 18 passed |
| `cd engine && cargo run -p carto-session --example capabilities -- --check` | up to date |
| `cd engine && cargo test --workspace` | see PR |
| `scripts/check-agent-local-only.sh` | `agent local-only guard: ok` |

New Swift tests: `ConversationStoreTests`, `HistoryIsolationTests` (uses the real
`Engine.forkDocumentIdentity`), `ReopenReconciliationTests`, `RetentionTests`,
`RedactionTests` (incl. a static check that no agent source and no app
`Sources/Document/Conversation*` source calls a logging API outside `#if DEBUG` regions,
which are stripped rather than whole files skipped), `StoreReviewFixTests` (raw-column
redaction, once-per-session open, import provenance, export mode, empty files),
`StoreReviewRound2Tests` (opening-revision reconciliation, scheduled retention of an
unopened store, import normalisation, bounded transcript tool data, eviction order),
`TranscriptPersistenceTests`, `BoundedPayloadTests`, and app
`ConversationHistoryModelTests`.

## Native check (needs a person or GUI agent)

Debug build (`make app`); `APP` is `app/build/Build/Products/Debug/Better Cartography.app`;
`CONV` is `~/Library/Application Support/Better Cartography/Conversations`.

1. `open "$APP"`; File › New, File › Import Data…
   `testdata/natural-earth/ne_110m_admin_0_countries.geojson`, File › Save… as `~/Desktop/A.bcarto`.
2. Map › Conversation History…: "This map has no conversation history.", retention
   "Keep forever", no "Import history from original…", Delete All… disabled. Done.
   `ls "$CONV"` shows no file for this map (viewing creates nothing).
3. Quit; relaunch seeded: `open "$APP" --args -SeedConversationHistory YES` (DEBUG only);
   open `A.bcarto`; Map › Conversation History…: one row "Sample conversation (debug seed)",
   1 run, a size. `ls -le "$CONV"`: directory `drwx------`, `<id>.sqlite` `-rw-------`.
4. Select the row, Export…: `history.json` holds the prompt text and the `layer.tree.list`
   tool call. Export Diagnostics…: `diagnostics.jsonl` is `-rw-------` and holds event kinds
   and the model, not "How many layers".
5. Retention → 30 days; close and reopen the sheet: 30 days; `"$CONV/retention.json"` has
   `"days" : 30`. Set it back to Keep forever.
6. Quit and relaunch without the seed argument; open A; File › Save As… `~/Desktop/B.bcarto`.
   Map › Conversation History… on B: empty, with "Import history from original…". Click it,
   confirm: the sample conversation appears; a second import says "Nothing new to import."
7. Open A; File › Duplicate: the duplicate's sheet is empty and offers the import likewise.
8. On A, Delete All…: the alert reads "Removes this map's conversation records from this
   Mac. The map, its file and its undo history are not changed. This can't be undone."
   Confirm: the list is empty; A's `<id>.sqlite`, `-wal`, `-shm` are gone; B's file remains;
   A still edits, undoes and saves normally.
8a. Open B; show and close Map › Conversation History… three times; then
   `sqlite3 "$CONV/<B id>.sqlite" 'SELECT COUNT(*) FROM sessions'` prints 1 (one per
   document session, not per showing). Close B.
8b. With the app quit, `printf 'not a database' > "$CONV/<B id>.sqlite"`; open B; Map ›
   Conversation History…: "history unavailable …", Delete All… enabled, its alert reads
   "Removes this map's unreadable conversation history file from this Mac …"; confirm: the
   file is gone, the sheet says "This map has no conversation history.", B still edits.
9. Release build (`xcodebuild -configuration Release`) once #45 has a chat UI: run a
   conversation and confirm Console and `~/Library/Logs` contain no prompt text (tracked
   by #540).

## Deferred (not doable headlessly, or owned elsewhere)

Tracked by #540 (runner, invoke and job-registry integration, the Release logging check
behind #324 Acceptance bullet 2, and the FileVault/permissions attestation) and #537
(Finder copies).

- Native Save As / Save To / Duplicate / Revert sequence in the running app (steps above).
- Release-build Console/`~/Library/Logs` inspection during a real conversation (needs #45).
- Attesting the OS-protection assumption (FileVault on, per-user home) on the shipping Mac.
- Runner integration (#329 calls the recorder: prompts, rationale, tool calls, effects),
  `invoke` outcomes feeding `setEffect` (#43/#502), the agent path of the five
  `agent.*` rows (stay `pending-adapter #324` until `invoke` exists), #497's job registry
  adopting `JobOutcomeSource` (the app passes `NoJobOutcomes` meanwhile), constraint
  recognition (#44/#508), the full chat/history UI (#45/#507/#508).
- Detecting a Finder-copied package (shared id) and forking its identity on open.

## Contract deviations

- `EffectReconciler.reconcile(store:jobs:currentRevision:now:)` takes the reopened
  document's revision (needed for `notInDocument`).
- `ConversationStore.setEffect` gains a defaulted `capabilityID:` (a new effect otherwise
  takes it from the latest event with its key).
- Extra readers/writers beyond the contract: `runs(conversationID:)`, `approvals(runID:)`,
  `attachments(conversationID:)`, `goal(conversationID:)`, `openQuestions(conversationID:)`,
  `dismissQuestion(_:)`, `sessions()`, `ApprovalRecord.binding(...)`,
  `DiagnosticsRedactor.redactCredentials(_:)`, `OperationKey(string:)`, `NoJobOutcomes`,
  `ConversationEvent.storeScope` (the all-zero UUID for store-level events), and
  `ConversationService.init(rootDirectory:clock:)`.
- `DiagnosticsRedactor.redact(path:)` always hashes a `.bcarto` path, even under home (a
  map's name can identify a client); other home paths become `~/…`.
- `EffectFlag.imported` ("imported") joins the contract's three flags; reconciliation skips
  effects carrying it. `ConversationService.importedReason` names the reason recorded.
- `DocumentConversationSession.documentOpened(documentID:revision:)` records the opening
  revision; `store(documentID:…currentRevision:)` uses it for that id's reconciliation.
- `ConversationService.scheduleRetention(every:) -> Task<Void, Never>` (launch + daily).
- `DocumentConversationSession` (CartoAgent) is the per-document entry point the app uses;
  `ConversationStore`/`SQLiteConnection` init gain a defaulted `verify:` (`quick_check`).
- The app unit-test bundle compiles `ConversationHistoryModel.swift` (pure, no CartoAgent
  import) rather than the sheet, which imports CartoAgent and AppKit.

## Limitations

- A Finder copy of a package shares its original's history (same `document_id`) until a
  later issue detects it and forks the identity on open; sessions record both paths
  (hashed) so the history shows it.
- The store is opened (and reconciled) lazily, at the first use in a document session
  (the sheet today), against the revision the map was opened at. **Contract for #329:**
  the runner must call `DocumentConversationSession.store(…)` before reading
  `pendingApprovals()`, run states or effects; until that first call the file still holds
  what the previous process left. A revert re-reads the package but does not reconcile the
  held store again.
- Imported attachments are newer than the copy's own by insertion order, so the copy's
  per-document budget evicts its own older thumbnails first. Two windows of one Finder-copied
  package (shared id) are two sessions: the second open reconciles the first's live runs.
- Store opens, retention and export still run synchronously on the main actor from the
  sheet; with the eviction short-circuit and transient opens skipping `quick_check` the
  cost is one schema check per store. Moving them off the main actor belongs with #45's
  history UI.
