# #538 Cross-process job visibility: carto job list/cancel and idempotency keys across processes

Delivers cross-process listing and idempotency keys for #497; cross-process cancel is
refused (naming the owning pid) and documented, not delivered. So of #497's two unticked
items, the task "Expose through an FFI observer and `carto job list|cancel`" is met, and
the acceptance item "Retried operation ids yield one job and one output; the CLI lists and
cancels a running export" is met except its cancel half for another process's export,
which stays unticked (corrected 2026-10-14, #563). The mechanism is recorded in ADR 0012,
"Jobs and cancellation", **Amended 2026-10-14 (#538)**.

## What shipped

- `engine/crates/carto-session/src/job_journal.rs` (new): `JobJournal`, a `JobObserver`
  writer of `<root>/<document_id>/<started_unix_ms>-<pid>-<nonce8>.jsonl` (header line
  `JournalHeader`, then one `JobEvent` per line as `carto --events export` prints it) and a
  reader of every other file of the document: `open(root, DocumentId)`, `read_others`,
  `record`, `find_key`, static `read_all(root, DocumentId)` (for #540, not wired). The
  writer holds `flock(LOCK_EX)` until its journal is dropped; a reader that gets
  `LOCK_SH|LOCK_NB` treats the writer as gone and reads its unfinished jobs as
  `unknown_effect` ("the process that ran this job (pid N, started T) is gone before it
  reported an end"). Liveness is checked before the file is read. Truncated/unparsable
  lines are skipped. `open` prunes gone writers' files older than 7 days and beyond the 64
  newest. `default_job_journal_directory()`: `CARTO_JOB_JOURNAL_DIR` path → it, empty →
  `None`, unset → `$HOME/Library/Application Support/Better Cartography/Jobs`.
  Mirrored terrain renders are not journaled (see Decisions).
- `engine/crates/carto-session/src/jobs.rs` (additive hooks only): `Table.journal`;
  `emit` queues the event for the journal too; `register` consults `find_key` after the
  own-table key lookup (through a new private `journaled_key`, read outside the lock);
  `list` appends `read_others()` de-duplicated by id (own wins); `record` falls back to the
  journal; `cancel` of an id the table does not hold asks the journal (terminal → `false`,
  live → refused naming the pid, absent → `JobNotFound`); `close` drops the journal after
  queueing the close events; `set_journal`, `journal`; `JobId::from_raw`; `JournalHeader`
  added to `$defs` of `schemas/jobs.schema.json`. `Session::cancel_job` no longer fails
  early in `terrain_target` for an id the table does not hold. The admission hook's doc
  says it sees own live jobs only.
- `engine/crates/carto-session/src/lib.rs`, `revision.rs`: `Session::set_job_journal_directory`
  and private `sync_job_journal`, called at the end of `load_project_json` and
  `set_document_identity` (fork/adopt), keeping the current journal when root and document
  id are unchanged. No journal without an explicit root.
- `engine/crates/carto-cli`: `open_cli_session` applies `default_job_journal_directory()`
  (`open_cli_session_in(package, root)` for tests); both export paths handle
  `Started::Existing` (`existing job <id> <state>`, `wrote <path>` per published output;
  exit 1 with the diagnostic for failed/cancelled/unknown_effect); help of `job`,
  `job list`, `job cancel` and `export --idempotency-key` rewritten. Every integration
  test harness (`tests/{capability,events,map_export,terrain_authoring,tetons_recipe}.rs`)
  sets `CARTO_JOB_JOURNAL_DIR=""`; `tests/jobs.rs` uses a temporary root.
- `engine/crates/carto-ffi`: new export block at the end of `jobs.rs`:
  `Engine.set_job_journal_directory(path: Option<String>)` (`None` = default root), stored
  in the new last `Engine` field `job_journal_directory` and applied in `replace_session`.
  `JobRecord`/`JobEvent` records unchanged.
- `app/Sources/Document/MapDocument.swift`: `engine.setJobJournalDirectory(path: nil)` in
  `init()` after `super.init()`.
- Manifest: new row `host.settings.set_job_journal_directory` (host.rs, after the
  tile-cache row); `job.registry.list` / `job.registry.cancel` summaries rewritten and new
  tests cited; EXCLUDED `default_job_journal_directory`. `schemas/capabilities.json` and
  `schemas/jobs.schema.json` regenerated.
- ADR 0012: dated amendment block under "Jobs and cancellation (#497)".

## Verification (headless, this branch)

From `engine/`:

- `cargo fmt --all --check`: clean.
- `cargo clippy --workspace --all-targets -- -D warnings`: clean.
- `cargo test --workspace`: every suite `ok`, 0 failed.
- `cargo test -p carto-session --lib job_journal`: 9 passed
  (`journal_writes_a_header_then_one_event_per_line`,
  `another_session_lists_a_live_job_of_this_process_as_running_then_completed`,
  `a_gone_process_journal_reads_live_records_as_unknown_effect`,
  `a_keyed_export_of_another_session_is_existing_and_starts_nothing`,
  `cancel_of_another_processs_job_is_refused_live_and_already_finished_terminal`,
  `a_truncated_last_line_is_ignored`, `save_as_rekeys_the_journal_to_the_new_document_id`,
  `old_journals_of_gone_processes_are_pruned`, `utc_formats_unix_seconds`).
- `cargo test -p carto-cli`: all pass, including the flipped unit test
  `jobs::tests::job_commands_list_and_cancel_a_running_export` (a second session of the same
  package and root lists the running export; its cancel fails naming this pid; after the
  end it prints `already finished`) and the renamed
  `tests/jobs.rs::events_export_prints_job_lines_and_job_list_sees_other_processes` (real
  binary, separate processes: B lists A's completed keyed export as text and JSON,
  `job cancel` prints `already finished`, the keyed retry prints `existing job <id>
  completed` + `wrote …`, exits 0 and does not recreate the deleted PNG; an unkeyed export
  runs again; a hand-written journal of a crashed process makes the keyed retry print
  `existing job <id> unknown_effect` and exit 1 with the pid diagnostic; with
  `CARTO_JOB_JOURNAL_DIR=""` another process sees `no jobs`).
- `cargo test -p carto-ffi jobs::`: 5 passed, including
  `engine_job_list_includes_journaled_jobs_of_another_engine`.
- `cargo run -p carto-session --example capabilities -- --check`: up to date;
  `cargo run -p carto-core --example schemas -- --check`: up to date.
- Hermeticity: after the workspace tests and `make app-test`,
  `~/Library/Application Support/Better Cartography/Jobs` does not exist.
- CLI smoke with `CARTO_JOB_JOURNAL_DIR=$(mktemp -d)`: `carto new /tmp/j538.bcarto --name
  Demo --crs EPSG:8857`, `add` Natural Earth 110m countries, `carto --events export
  /tmp/j538.bcarto -o /tmp/j538.png --idempotency-key k1` (events, `completed`, `wrote`),
  `carto job list` → `<id> export completed Export j538.png strips 1/1`; after deleting the
  PNG the keyed export prints `existing job <id> completed` / `wrote /tmp/j538.png`, exit 0,
  no file written; `render` and an SVG `export` succeed and `job list` then shows both jobs;
  the journal directory holds one `<ms>-<pid>-<nonce>.jsonl` per process under the document
  id, and the package holds no journal (`assets cache data.duckdb manifest.json
  project.json`). The rendered PNG was inspected.
- From the repo root: `make bindings`, `make app` (`** BUILD SUCCEEDED **`, no new
  `MapDocument.swift` warning), `make app-test` (`** TEST SUCCEEDED **`).

## Native check (needs the developer; not simulated)

1. `make run`, open a map with data (or File › New and add a layer), save it as
   `~/Desktop/Journal.bcarto`.
2. File › Export… (⇧⌘E), choose PNG, a large size (e.g. 8000 × 5000), export to the Desktop.
3. While it runs, in Terminal: `carto job list ~/Desktop/Journal.bcarto` → the app's export
   is listed `running` with stage `strips` or `rows` and counts; run again after it ends →
   `completed`.
4. While another large export runs: `carto job cancel ~/Desktop/Journal.bcarto <id>` → fails
   with "was started by another process (pid <app pid>) … cancel it where it runs"; after it
   ends the same command prints `already finished`.
5. Start a large export, and in Activity Monitor note the app's pid and force-quit it (or
   `kill -9 <pid>`); `carto job list ~/Desktop/Journal.bcarto` → that job `unknown_effect`,
   diagnostic naming the pid (`carto job list … --json`).
6. Relaunch the app, open the map, export again → `carto job list` shows the new job
   `completed` (and the old one still `unknown_effect`).
7. `ls -le ~/Library/Application\ Support/Better\ Cartography/Jobs` shows one directory per
   document id with `.jsonl` files; `ls ~/Desktop/Journal.bcarto` shows no journal file
   inside the package.

## Decisions / contract deviations

- Mirrored canvas terrain renders are not written to the journal: they have no external
  effect, no idempotency key, are cancelled through the render controller only, and churn
  one job per pan or zoom, which would grow each file without bound. They remain in the
  in-process list and observer events.
- The header's `started_unix` (and the file name's milliseconds) is when the journal was
  opened for the session, not the OS process start time; it only names the process in the
  diagnostic, rendered as UTC ISO 8601.
- A `flock` error other than "would block" (a file system without `flock`) counts the
  writer as alive, so no job is declared `unknown_effect` on a guess.
- `carto export` with an existing record prints the record's published outputs, not
  `--out`, even if the file was since removed (the job is not re-run).
- `open_cli_session_in(package, journal_root)` was added to the CLI so its unit test uses a
  temporary root instead of this Mac's.

## Deferred / known limits

- Cross-process cancel: refused with the owning pid (CLI help, `job.registry.cancel`
  summary, ADR); no transport to the owning process.
- Cross-process key races: two processes registering the same new key at the same moment
  both run (no cross-process lock).
- Network home directories where `flock` is unreliable may misreport liveness.
- A Save As while a job runs leaves that job's earlier events under the old document id;
  readers of the old id see it `unknown_effect` once the old journal is closed, while it
  completes under the new id.
- #540 (`JobOutcomeSource` from recorded job states) reads `JobJournal::read_all`; not
  implemented here.
- The in-app check above needs the developer.

## For docs/m3-status.md at merge

```markdown
### 2026-10-14 — #538 cross-process job journal (PR #558)

- Per-document append-only JSONL job journal outside the package
  (`~/Library/Application Support/Better Cartography/Jobs/<document_id>/`, override
  `CARTO_JOB_JOURNAL_DIR`, empty = off), `flock` liveness: `carto job list` lists every
  process's jobs (a gone process's unfinished ones `unknown_effect`), a keyed
  `carto export` retry from another process prints `existing job <id> <state>` and starts
  nothing; cross-process cancel is refused naming the pid (documented, not transported).
- New: `JobJournal`, `Session::set_job_journal_directory`, `Engine.set_job_journal_directory`
  (app calls it in `MapDocument.init()`), manifest row
  `host.settings.set_job_journal_directory`; ADR 0012 amended 2026-10-14.
- #497: the task "Expose through an FFI observer and `carto job list|cancel`" is met; the
  acceptance item "… the CLI lists and cancels a running export" is met except cross-process
  cancel, which is refused, so it stays unticked (corrected by #563). Native check pending
  (steps in docs/m3/538-cross-process-job-journal.md).
```

## Corrections — 2026-10-14 (#563)

- The opening paragraph and the `docs/m3-status.md` snippet above said #497's remaining
  items could be ticked. Cross-process listing and keys are delivered; cross-process cancel
  is refused, not delivered, so #497's acceptance item "the CLI lists and cancels a running
  export" stays unticked for its cancel half. Both passages are corrected in place.
- The Save As limit under "Deferred / known limits" is superseded: a job running at a Save
  As (or adopt, or another project) keeps writing to the journal it started in until it
  ends, so other processes see it `running` under the original document id and then its
  real outcome, never a false `unknown_effect`; a keyed retry against the original returns
  it as `Existing`. It is not listed under the copy's id by other processes (the app's own
  list has it). See ADR 0012, **Amended 2026-10-14 (#563)**, and
  `docs/m3/563-job-journal-race-cost-rekey.md`.
- Also fixed by #563: a reader that opened a journal file between its creation and its lock
  read the live writer as gone (files are now staged as `.tmp` and renamed once locked),
  and every list re-parsed every file (reads are now incremental).
