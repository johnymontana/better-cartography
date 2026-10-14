# #563 Job journal: reader race, list cost and re-key outcome

Follow-up of the #538 review (PR #558). Engine only (`carto-session`): no FFI, CLI, Swift,
schema or manifest change. The file name scheme `<ms>-<pid>-<nonce8>.jsonl`,
`JournalHeader`, `JobEvent` and `JobRecord` JSON are unchanged and the `job.registry.*`
rows stay `pending-adapter`. Recorded in ADR 0012, "Jobs and cancellation (#497)",
**Amended 2026-10-14 (#563)**.

## What shipped

- Race (`engine/crates/carto-session/src/job_journal.rs`). `JobJournal::create` is now
  `stage` (create `<stem>.tmp` with `create_new`, take `flock(LOCK_EX)`, write the header)
  then `publish` (rename to `<stem>.jsonl`). The lock rides the inode, so a `.jsonl` is
  never visible before its writer holds the lock, or without its header. Readers list only
  `.jsonl`. `prune` also removes every `.tmp` whose writer is gone, whatever its age. If
  another process prunes a staged file in the instant before its lock, the rename fails
  with `NotFound` and `create` stages it again under a new name, up to three times.
- Cost (`job_journal.rs`). Each `JobJournal` keeps a `ReadCache` keyed by path. Per file
  it holds the header, the byte offset after the last complete line parsed, the bytes seen
  and the last record per job id. Files are append-only, so the length validates the
  entry: a longer file is parsed from its cached offset only, a shorter one from scratch,
  an unchanged one not at all. A file with a missing, foreign or wrong-version header is
  ignored until its length changes. Liveness (`writer_gone`) is rechecked on every call,
  before the read. A file that leaves the directory leaves the cache. `read_all` uses a
  throwaway cache.
- Cards (`jobs.rs`, `host_context.rs`). `pub(crate) enum JobListScope { Own, ForeignLive,
  All }`, `JobRegistry::list_in(scope)` (`list()` = `list_in(All)`, unchanged) and
  `Session::job_list_in(scope)`. `Session::job_cards` uses `ForeignLive`, so a card holds
  this session's jobs plus other processes' live ones. Other processes' terminal and
  `unknown_effect` records stay in `job.registry.list`.
- Re-key (`jobs.rs`). `Table.retired: Vec<(Arc<JobJournal>, HashSet<JobId>)>`. When
  `set_journal` replaces the journal (a different `Arc`, or `None`) while exports or
  imports are live, the old journal is retired for exactly those ids (ids already retired
  keep their first journal). `emit` routes each event to the retired journal holding the
  id, else to the current one. A terminal event removes the id, and an empty entry is
  dropped; the outbox still holds the `Arc` until that line is written, so the old file's
  lock is released only after the last event lands. `close()` routes its terminal events
  the same way, then clears `retired`. Passing the same `Arc` back is a no-op.
  `sync_job_journal` and `set_document_identity` are unchanged.
- Docs: the ADR 0012 block above; `docs/m3/538-cross-process-job-journal.md` has its
  opening paragraph and status snippet corrected, plus a new `## Corrections — 2026-10-14
  (#563)` section; this file; `changelog.d/563-job-journal.md`.

## Acceptance

- A reader overlapping a writer's creation never reports a live job as `unknown_effect`:
  `a_reader_never_sees_a_journal_before_its_writer_holds_the_lock`. The test first shows
  the old window, where a file created but not yet locked reads as a gone writer. It then
  runs `stage` by hand and, from a second descriptor, checks the `.tmp` is locked, not
  listed, not read and not pruned. After `publish` the file is listed, already locked, with
  its header. A `Running` event reads live in both readers, and after the writer drops it
  reads `unknown_effect`. Also `prune_removes_staged_files_of_gone_writers_only`.
- `job list` / `record` cost is bounded:
  `a_journal_file_is_parsed_once_and_then_only_its_new_lines`. It uses a live file with a
  header, `Queued` and 10 000 `Running` progress lines. Two `job_list` calls, plus a
  `job_record` and a keyed `register`, parse it once (`parses() == 1`). One appended line
  is the second parse. Dropping the writer's lock gives `unknown_effect` with no parse.
- A running job stays live under the original id after Save As:
  `save_as_during_a_running_job_keeps_it_live_under_the_original_id` and
  `closing_a_session_ends_retired_journal_jobs_too`.
- Host-context cards: `host_context_cards_list_other_processes_live_jobs_only`. A gone
  process's `unknown_effect` and `completed` records are in `job_list()` but not in
  `context_snapshot().jobs`. Another session's running export is in both, and it leaves
  the other session's cards once it completes.
- No doc claims cross-process cancel: the #538 doc is corrected. ADR 0012 and the module
  docs say cancel of another process's live job is refused.

## Job list cost note (not a gate)

This was measured on an M3 Max, debug test profile, with
`cargo test -p carto-session --lib job_journal -- --nocapture`. The journal had one file of
10 002 lines (3 298 181 bytes):

- first `job_list` (full parse): 62.7 ms (304 ms in a run while other suites were
  building);
- the next `job_list` (cached, unchanged file): 0.15 ms (0.20 ms in the loaded run);
- each call after that costs one `read_dir`, then one `open`, one non-blocking `flock` and
  one `stat` per file, plus a parse of only the appended bytes. Per-file memory is the last
  record per job id, not one per line.

Before this change every list, record lookup, key lookup and host-context build re-read
and re-parsed every file in full, so each call cost what the first call costs now.

## Verification (headless, this branch)

From `engine/`:

- `cargo fmt --all --check`: clean.
- `cargo clippy --workspace --all-targets -- -D warnings`: clean.
- `cargo test -p carto-session --lib job_journal -- --nocapture`: 15 passed (9 existing,
  6 new), run 6 times, all green.
- `cargo test -p carto-session`: lib 429 passed, 3 ignored; the other targets pass.
- `cargo test -p carto-cli`: every target `ok`.
- `cargo test -p carto-ffi jobs::`: 10 passed.
- `cargo test --workspace`: every suite `ok`, 0 failed.
- `cargo run -p carto-session --example capabilities -- --check` and
  `cargo run -p carto-core --example schemas -- --check`: everything up to date (nothing
  in the manifest or schemas changed).
- CLI smoke with `CARTO_JOB_JOURNAL_DIR=/tmp/j563jobs`: `new /tmp/j563smoke.bcarto --name
  Demo --crs EPSG:8857`, `add` Natural Earth 110m countries, `render --out
  /tmp/j563smoke.png` (1600×1000, inspected), `export -o /tmp/j563smoke.svg`,
  `export -o /tmp/j563smoke-k.png --idempotency-key k563`. A second process's keyed
  retry prints `existing job <id> completed` / `wrote /tmp/j563smoke-k.png`. `job list`
  lists both exports `completed`. The journal directory holds only `.jsonl` files, one per
  process; no `.tmp` is left.
- Hermeticity: `~/Library/Application Support/Better Cartography/Jobs` existed before
  this branch's runs (14 document directories, the newest from 04:33, from earlier app or
  CLI use). No file or directory in it is newer than the start of this branch's test
  runs (`find … -newermt "2026-10-14 04:40"` is empty), so the tests wrote nothing there.

## Native check (needs the developer; not simulated)

1. `make run`, open a map with data and save it as `~/Desktop/Original.bcarto`.
2. File › Export… (⇧⌘E), PNG, a large size (e.g. 8000 × 5000), export to the Desktop.
3. While it runs, in Terminal: `carto job list ~/Desktop/Original.bcarto` lists it
   `running`.
4. While it still runs, File › Save As… `~/Desktop/Copy.bcarto`.
5. `carto job list ~/Desktop/Original.bcarto` still lists it `running` (not
   `unknown_effect`). `carto job list ~/Desktop/Copy.bcarto` does not list it.
   `carto job cancel ~/Desktop/Original.bcarto <id>` is refused, naming the app's pid.
6. After the export ends, `carto job list ~/Desktop/Original.bcarto` lists it `completed`.
   The app's own job list (the export UI) showed it throughout.
7. Export again from the app (now `Copy.bcarto`):
   `carto job list ~/Desktop/Copy.bcarto` lists that new job, and
   `carto job list ~/Desktop/Original.bcarto` does not.

## Decisions / contract deviations

- `create` retries `stage` + `publish` (up to three times) when the rename fails with
  `NotFound`. The planner's `.tmp` pruning "regardless of age" can remove a staged file in
  the instant between its `create_new` and its `flock`. Without the retry that race would
  disable the writer's journal; with it, the writer stages again under a new name.
- `Parsed` has a `seen_len` field besides `parsed_len`: the bytes read, including an
  incomplete last line. An unchanged file is then not re-read while its writer is in the
  middle of a line, and a file with a bad header is ignored until its length changes.
- `docs/m3-status.md` is not edited on this branch (the orchestrator's ground rule for
  shared files); the dated subsection is below for the merge.
- No other deviation from the round's #563 contract.

## Deferred

- The in-app Save As check above needs the developer (GUI).
- `flock` on a network home directory (SMB/NFS) stays an untested, documented limit.
- Cross-process cancel stays refused by design (ADR 0012); #497's acceptance item "the CLI
  lists and cancels a running export" remains unmet for its cancel half. Closing #497 is
  the orchestrator's decision.

## For docs/m3-status.md at merge

```markdown
### #563 correction to the #497/#538 record — 2026-10-14

- The #538 entry said #497's remaining items could be ticked. Correction: cross-process
  `carto job list` and idempotency keys are delivered and #497's task "Expose through an
  FFI observer and `carto job list|cancel`" is met; cross-process cancel is refused (naming
  the owning pid), not delivered, so #497's acceptance item "the CLI lists and cancels a
  running export" stays unticked for its cancel half.
- #563 (PR #587): journal files are staged as `.tmp`, locked and renamed, so no reader sees
  a live job as `unknown_effect`. Reads parse only appended lines (10 002-line journal:
  62.7 ms first list, 0.15 ms cached, debug, M3 Max). Host-context job cards hold own plus
  other processes' live jobs. A job running at a Save As keeps reporting under the
  original document id until it ends (supersedes the #538 Save As limit). ADR 0012
  amended 2026-10-14 (#563). Native Save As check pending (steps in
  docs/m3/563-job-journal-race-cost-rekey.md).
```
