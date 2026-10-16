# #604 — bounded keyed job retention

## Combined development check — 2026-10-15

[The preserved combined record](604-combined-development01.json) captures the exact
604 → 683 → 605 → 602 → 611 composition, both attempts and verified step-log hashes.
Formatting, strict workspace/all-target Clippy, canonical schemas and GPU/terrain-required
`cargo test --workspace` passed: **2,026 passed, six existing test ignores and two
ignored doctests**. The first attempt stopped at the old adapter-owner allowlist;
the reviewed test-only correction recognizes the retained #629 native adapter owner.
This is a historical development result. Later source changes, including the separate
#605 Swift numeric-carrier correction, require their own checks. Full exact-current-main
CI and app/native/model/hardware acceptance remain separate gates.

Source-only checkpoint, 2026-10-15. Base: `309747ffff55a3fb44821b1ade03ee5d45ea2989`.
Branch: `codex/604-keyed-job-retention`.

## Contract and implementation

`JobRegistry` has independent terminal windows of `TERMINAL_RECORDS` (64)
for keyed jobs, unkeyed non-canvas jobs, and unkeyed terrain renders. Key
presence wins over job kind, including the public terrain-render constructor
and an empty but present key. Thus any amount of unkeyed churn leaves the
keyed window intact. Later distinct keyed completions can expire its oldest
record; unlimited keyed retention is not promised. A retry while the record
is retained returns the original `Existing` record without another effect.

Live jobs, physically retained callbacks, admission, cancellation, outcomes
and observer delivery keep their existing behavior. Lists merge terminal
windows by original terminal sequence after live jobs in registration order.
`JobJournal::read_others` uses the same retention classification across all
foreign files. Full append-only events, exact record/key lookup, `read_all`,
file pruning and writer-liveness interpretation are unchanged. Journal exact
lookup can therefore retain an outcome beyond its displayed window while
the corresponding file remains available. No public wire schema changes.

ADR 0012 records the bounded retention amendment.

## Added regression coverage — source drafted, UNRUN

- `jobs::tests::unkeyed_import_churn_preserves_keyed_export_and_import_retries`:
  one real keyed raster export and vector import, followed by 128 real
  unkeyed imports alternating public `import_vector` and `import_file`.
  Delete both original input and output before retries; require exact
  `Existing` outcomes, no recreated output, no added import/revision and no
  extra observer events. All churn imports must still report completion.
- `jobs::tests::keyed_unkeyed_and_canvas_windows_are_bounded_and_keep_live_jobs`:
  mixed public keyed job constructors and all four terminal outcomes, keyed
  terrain and terrain-render jobs, an empty key, unkeyed terrain jobs, canvas
  churn, queued/running jobs, exact record retries, three independent bounds
  and terminal event ordering. A key displaced by later keyed work can
  start again, explicitly exercising the bounded-window limit.
- `job_journal::tests::unkeyed_import_churn_keeps_keyed_journal_listings_and_public_retries`:
  real keyed export/import and 128 real public imports, another session's
  incremental journal cache/listing, deleted-input/output retries, complete
  historical events and stable completed outcomes after writer exit.
- `job_journal::tests::journal_terminal_windows_are_bounded_across_files_without_truncating_key_history`:
  two actual journal writers, per-class bounds aggregated across files,
  live queued/running records, and exact lookup/retry of an outcome no longer
  in the displayed window. These are separate session/file-lock owners in
  one test process, not an actual two-process qualification claim.

## Validation and integration gates

No build, test, schema generation, cache seed, model load or GUI action was
run for this checkpoint because the root agent owns the current exclusive
full-CI train. Source formatting and `git diff --check` are the only local
checks; they do not establish compilation or behavior. Focused registry and
journal tests, strict workspace Clippy, full GPU-required workspace tests
and exact-current-main local CI remain **UNRUN**.

Before runtime validation, rebase onto the accepted train containing #506
(PR #713) and #612 (PR #714). Apply this retention metadata to #506's bounded
foreign `inspection_page` path as well, preserving its 1–32 record pages,
16 KiB detail bound and exact-ID historical lookup behavior. That integration
is explicitly pending at this checkpoint; do not treat the source branch
as ready to merge. #683's separate owner-bound cancellation source work is
not copied here; preserve its owner, epoch and physical completion facts
when combining branches later.

No actual-model quality, full-agent acceptance or actual 16 GB qualification
is claimed by this change.

## Source integration with accepted bounded registry adapters

Rebased onto accepted main `b8010812e2c3680884c518378902b9b0b9d91082`;
`codex/604-pre-b801-2d80cca1` preserves the independently reviewed checkpoint.
The only rebase conflict combined JobInspection and TerminalClass imports.
The new #506 borrowed journal inspection projection now applies the same
independent keyed/unkeyed/canvas windows before UUID paging, rather than its
older combined64 window. It still captures only the bounded candidates and
keeps the existing 1..32 page/16KiB detail limits; exact-job inspection does
not use the displayed history window. No full payload cloning or broader
model authority was added.

The actual128-import journal regression now also traverses unchanged bounded
registry pages and requires exactly the retained native-list IDs, including
both original keyed outcomes. Root source review of the original checkpoint
found no concrete P1/P2; this new projection/test delta still needs independent
review, compilation and runtime checks. All executable gates remain UNRUN.

## Actual focused development validation

Source `0d4928e89d43b5460e415aa6e29777d642ccbe82` passed formatting, strict
workspace/all-target Clippy and both canonical schema checks on merge
`a9c35f80b596998c61c863c14508929e26a748e3`, based on accepted main `b8010812`.
All34 job tests and17 journal tests passed, including the new actual128-import
retry/listing cases, bounded mixed classes and foreign inspection pages.
GPU and pinned terrain fixtures were required. Exact commands, durations and
log hashes are in [604-development-check01.json](604-development-check01.json).
The wrapper was first invoked with an extra bash argument and returned126
before any checkout/build/test; the corrected invocation produced this receipt.

Independent source integration review found no P1/P2 in bounded paging, exact
lookup, gone-writer classification or retained payload limits. This is focused
development evidence, not full current-main CI. Workspace/app, performance/CLI
and final exact-head merge gates remain required; no model/native qualification
is claimed. The following commit records evidence only.
