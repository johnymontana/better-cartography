# #324 conversation storage, operation provenance and privacy controls

Branch `issue-324-conversation-history-store`. Swift (CartoAgent `Conversation/` and a
minimal app entry point); the Rust changes are the manifest rows and
`PreparedPackageContents.revision()` in `carto-ffi`.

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
  (prompts, tool arguments, tool outputs; structure kept so it still decodes). What is
  stored is the user's own text: `DiagnosticsRedactor.redactCredentials` matches credential
  syntax only (URL userinfo, an `Authorization:`/`Proxy-Authorization:` value, a bare
  `Bearer <token>`, `token=`/`api_key=`/`password=` pairs, JSON `"password": "…"` pairs,
  `X-Api-Key:` headers, JWTs, `hf_`/`ghp_`/`sk-`/`xox?-` keys, AWS key ids), and every
  value must look like a credential: after `Authorization:` and a scheme (`Bearer`,
  `Basic`, `Digest`, `Token`, …) any token value (`Basic dXNlcjpwYXNz` included); an
  `Authorization:` value without a scheme, or a bare `Bearer`, 16+ token characters with a
  digit or `+/=`, or 24+; a credential-named `name=value` or JSON pair, 6+ characters with
  a digit or symbol, or 24+; an API-key header, 8+ with a digit or `+/=`, or 24+. So prose
  such as "Authorization: pending approval", "Authorization: 2024-10-13 meeting", "basic
  information about the token budget", `secret=true`, `token=1` or `{"secret": "garden"}`
  is kept exactly. The looser "any word after bearer/basic/token" heuristic is applied only to
  diagnostics export output (`redact(text:)`), never to what is stored. Hidden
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
  nothing while the directory's total size is within the budget. Reconciliation only
  records: running → `interrupted`; pending approval → `expired("reopened")` (and can never
  be granted afterwards); prepared without job → flagged `abandoned`; prepared with job →
  completed `committed`, failed/cancelled `failed`, anything else `unknown` +
  `requiresInspection` (never retried, not changed by a later open).
- **Is a committed effect in the document?** Revision numbers alone cannot say: a session
  that reopens an older save numbers its edits from there, so an unsaved effect at 11 and a
  file saved at 12 by a later session that never opened the history look "in". The store
  therefore keeps the document's own facts: it is keyed by `document_id`; each session row
  records the revision the map was *opened* at (`MapDocument.read(from:)` →
  `DocumentConversationSession.documentOpened`) and its last save's revision
  (`MapDocument.write` takes it from the written contents, `PreparedPackageContents.revision()`,
  and the save's completion records it once the save succeeded, via
  `DocumentConversationSession.recordSave`, off the main actor; a session that saves a map
  with history opens the store for that even if the agent was never used); each committed
  effect records the session that committed it. On reopen, a committed effect stays
  `committed`, flagged `inDocument`, only if the most recent recorded save is at exactly the
  reopened revision and, walking back, the save before each session in that chain opened is
  at exactly that session's opening revision, and the effect's session is in the chain with
  a last save at or above the effect's revision. Otherwise it becomes `unknown` +
  `requiresInspection`, plus `notInDocument` when its session recorded no save that includes
  it (event detail `proof: not_saved`), or `proof: unverified_lineage` when it did but no
  recorded chain leads to the reopened file (an unrecorded save, an older copy, another
  Mac). The proof is derived again on every reopen, also for an effect an earlier reopen
  flagged `inDocument`: reopening an older copy or a restored version at a revision the
  chain does not reach drops `inDocument` and makes the effect `unknown` +
  `requiresInspection` (event detail `was_in_document`); an effect still proven is not
  rewritten, so a second reopen at the same revision changes nothing. A re-read of the map
  while its store is held (File › Revert To, a version restored from Browse All Versions)
  is a new opening: the held store records a new `sessions` row at the revision read
  (`documentOpened`), without reconciling the process's own runs and approvals, so a later
  chain cannot run through the session's earlier opening. The proof compares revision
  numbers only, with no per-save fingerprint: revisions grow by one per change (undo and
  redo included), so an unrecorded save that happens to land on the same revision number
  as the latest recorded save (an older copy edited elsewhere by the same number of
  changes) passes it. See Limitations. A newer schema is `incompatibleSchema`, a damaged/foreign file `corrupt`;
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
  integer `days`, 0 = forever). Manifest now 185 operations (rebased on #534's
  registry): implemented 9, pending-adapter 151, host-only 18, unavailable 7.

## Verification (headless)

| Command | Result |
|---|---|
| `make bindings && make app-test` | BetterCartographyTests 130 tests in 19 suites, CartoAgentTests 111 tests in 19 suites, all pass, `** TEST SUCCEEDED **` (round 4, rebased on `origin/main` 1c928cb) |
| `make app` | `** BUILD SUCCEEDED **` (round 4) |
| `cd engine && cargo fmt --all --check` | clean |
| `cd engine && cargo clippy --workspace --all-targets -- -D warnings` | clean |
| `cd engine && cargo test -p carto-session capabilities` | 18 passed |
| `cd engine && cargo run -p carto-session --example capabilities -- --check` | up to date; 185 operations: implemented 9, pending-adapter 151, host-only 18, unavailable 7 |
| `cd engine && cargo nextest run --workspace` | 1407 passed, 6 skipped (round 4, after the rebase); `cargo test --doc --workspace` ok |
| `scripts/check-agent-local-only.sh` | `agent local-only guard: ok` |

New Swift tests: `ConversationStoreTests`, `HistoryIsolationTests` (uses the real
`Engine.forkDocumentIdentity`), `ReopenReconciliationTests`, `RetentionTests`,
`RedactionTests` (incl. a static check that no agent source and no app
`Sources/Document/Conversation*` source calls a logging API outside `#if DEBUG` regions,
which are stripped rather than whole files skipped), `StoreReviewFixTests` (raw-column
redaction, once-per-session open, import provenance, export mode, empty files),
`StoreReviewRound2Tests` (opening-revision reconciliation, scheduled retention of an
unopened store, import normalisation, bounded transcript tool data, eviction order),
`StoreReviewRound3Tests` (prose kept exactly in every stored column, credential syntax
redacted, the loose heuristic diagnostics-only; an effect stays unknown when a later
session never opened the store or an unrecorded save breaks the chain, and is proven by a
recorded chain of saves),
`StoreReviewRound4Tests` (an older copy reopened at a lower revision loses `inDocument`
and a second reopen changes nothing; a revert while the store is held starts a new session
so it cannot prove an earlier save; a read before the store is held only moves the
opening; a version-1 file from an earlier development build gains the five columns, keeps
its data, and its committed effect without a session reconciles to `unknown`),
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
   document session, not per showing). Change a layer's opacity in B and File › Save; after
   a second, `sqlite3 "$CONV/<B id>.sqlite" 'SELECT revision, saved_revision FROM sessions'`
   prints one row whose `saved_revision` is set and above `revision` (the save was recorded
   for reconciliation; still one row). With the sheet shown once, change the opacity
   again, then File › Revert To › Last Saved Version and confirm: the same query prints a
   second row whose `revision` is the reverted map's (a re-read while the history is open
   starts a new session). Close B.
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
  `agent.*` rows (stay `pending-adapter #324` until their `invoke` adapter exists), #497's job registry
  adopting `JobOutcomeSource` (the app passes `NoJobOutcomes` meanwhile), constraint
  recognition (#44/#508), the full chat/history UI (#45/#507/#508).
- Detecting a Finder-copied package (shared id) and forking its identity on open.

## Contract deviations

- `EffectReconciler.reconcile(store:jobs:currentRevision:now:)` takes the reopened
  document's revision (the start of the chain of recorded saves).
- Committed-effect proof (review round 3): `EffectFlag.inDocument`,
  `ReconciliationReport.inDocument`, `EffectRecord.sessionID`, `ConversationStore.sessionID`
  and `recordSave(revision:)`, `DocumentConversationSession.documentWritten`,
  `takeWrittenSave()` and `recordSave(documentID:revision:packagePath:)`, the engine's
  `PreparedPackageContents.revision()`, and schema-1 columns `sessions.opened_seq`,
  `saved_revision`, `saved_seq`, `saved_at` and `effects.session_id` (added on open to a
  file an earlier development build wrote). A committed effect not provably in the document
  is `unknown` + `requiresInspection` (with `notInDocument` when its session never saved it),
  not `committed` + `notInDocument` as before.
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
- `DocumentConversationSession.documentOpened(documentID:revision:packagePath:)` records
  the opening revision; `store(documentID:…currentRevision:)` uses it for that id's
  reconciliation. Called while the id's store is held (round 4), it starts a new session
  row in that store (internal `ConversationStore.beginSession`); if the row cannot be
  written the handle records no session, so its later saves are not recorded.
- Round 4: reconciliation re-derives the proof of every committed effect with a
  `revisionAfter` on each reopen and demotes one flagged `inDocument` that the current
  chain does not prove. `MapDocument.write` records no save for `.saveToOperation` or
  `.autosaveElsewhereOperation`.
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
  what the previous process left. A revert re-reads the package and starts a new session
  row in the held store, but does not reconcile the store again (its runs and approvals
  are this process's).
- The proof that an effect is in the document is conservative: a save the store could not
  record (history unreadable at the time, the app stopping between the write and the
  record, an edit on another Mac or of an older copy) leaves every effect before it
  `unknown`. An undo of an agent effect within its own session is not visible to
  reconciliation; the runner (#329) must record it on the effect. The proof matches
  revision numbers only (no fingerprint of the saved file): an unrecorded save that lands
  on the same revision number as the latest recorded save, such as an older copy edited
  elsewhere by exactly as many changes and then reopened, is indistinguishable from the
  recorded one and passes. A second live session on
  the same store (a Finder copy open in two windows) reconciles the first's committed
  effects as well as its runs.
- Imported attachments are newer than the copy's own by insertion order, so the copy's
  per-document budget evicts its own older thumbnails first. Two windows of one Finder-copied
  package (shared id) are two sessions: the second open reconciles the first's live runs.
- Store opens, retention and export still run synchronously on the main actor from the
  sheet; with the eviction short-circuit and transient opens skipping `quick_check` the
  cost is one schema check per store. Moving them off the main actor belongs with #45's
  history UI.

## Review round 4

- Must fix: every reopen re-derives the proof of each committed effect with a
  `revisionAfter`; an effect flagged `inDocument` that the current chain does not prove
  (an older copy or a restored version reopened at a lower revision) loses the flag and
  becomes `unknown` + `requiresInspection`. Still-proven effects are not rewritten.
  `StoreReviewRound4Tests.reopeningAnOlderCopyDropsTheProof` (A saves 11, B proves at 11,
  C reopens at 10 → unknown; a second reopen changes nothing).
- A re-read while the store is held starts a new `sessions` row
  (`documentOpened` → `ConversationStore.beginSession`); test
  `aRevertWhileTheHistoryIsHeldStartsANewSession` (the false proof of the review's
  scenario is gone).
- Revision-number-only proof: stated as a limitation (no fingerprint added).
- Redaction: any token value after `Authorization:` and a scheme; a schemeless
  `Authorization:` value needs 16+ characters with a digit or `+/=` (or 24+); credential
  `name=value` and JSON pairs need 6+ characters with a digit or symbol (or 24+). Tests in
  `StoreReviewRound3Tests` (Basic case, `password=hunter2`, a long quoted password; prose
  `secret=true`, `token=1`, `{"secret": "garden"}`, "Authorization: 2024-10-13 meeting").
- Migration test `anEarlyVersion1FileIsMigrated`.
- Rebased on `origin/main` 1c928cb (#534); `make schemas` up to date; manifest counts
  updated.
- `MapDocument.write` skips `.autosaveElsewhereOperation`; `recordSave` comment corrected.
