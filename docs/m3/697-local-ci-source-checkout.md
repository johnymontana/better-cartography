# #697 — keep local CI source stable for every job

The scene A/B gate temporarily checks out base in the local CI worktree. The
previous concurrent engine/app scheduler could therefore remove new Swift files
while Xcode was compiling tests. This happened in #694's exact-merge run
`e3bd99e7e2252819f51bcc8ddc2511b54b2e5727`, base `896868aa`, head `0cf08646`:
the eight new `Headless*Tests.swift` inputs disappeared during the base checkout.
That run failed and was not used as merge evidence.

#694 subsequently passed every gate in the existing explicit serial mode on
merge `912c50b3`, then merged as `309747ff`. Its accepted tree is
`03e6769af9f80d1781ad71cdd69daa4052ac2555`. That is the historical workaround
receipt, not validation of this source change.

## Scheduling contract

`local-ci.sh` now asks the existing planner to choose serial execution whenever
the complete train changes `engine/` or `vendor/`. Those are the same path
families which can activate the scene gate. It compares original main (`base`)
to the final train (`merge`), not merely the last PR's parent. App-only changes
retain concurrency; `CARTO_LOCAL_CI_SERIAL=1` retains its explicit override.
One-job runs are reported as serial.

Changed-path inventories disable rename detection and use NUL framing. Moving an
engine/vendor file out still activates safe scheduling, and moving an app file
out still requires the app job. A destination-only rename inventory could miss
the removed source even though the real path-filtered scene gate sees it.

No jobs, tests, budgets or failure handling are removed. The actual benchmark
script and its source-restoration traps are unchanged. Serial dispatch finishes
each job pipeline before starting another and stops after failure; no app job
can consume a temporarily checked-out base. The receipt reports the chosen mode.

## Verification

On the source checkpoint, all **13** `test_local_ci_plan` tests passed in 1.644 s:

```sh
python3 -m unittest discover -s scripts/tests -p test_local_ci_plan.py -v
bash -n scripts/local-ci.sh
git diff --check
```

The new regression executes the actual scheduling and dispatch blocks from
`local-ci.sh`, with a held source reader and real Git base/candidate checkouts
in a temporary repository. The default finishes the reader before checkout.
The deliberately concurrent negative control holds base until the reader
reopens its new Swift file, reproduces `FileNotFoundError` and fails. Its worker
then restores the candidate. A real engine rename-out case exercises the same
reader ordering, and an app rename-out case preserves app-job admission.
Separate deadlines are hang ceilings; assertions use observed ordering and
actual source contents. No Cargo, Xcode, model or rendering runs occur in these
tests. The fixture's restoration is its explicit `finally`; it does not claim
to inject failures into the unchanged real benchmark script.

Independent source review caught the rename-out hole in the first draft; it
was corrected before this checkpoint. New full local CI and final review of the
correction remain pending. Rust and app source are unchanged from `309747ff`;
their earlier accepted CI does not substitute for validation of this scheduler.

For final integrated validation, invoke this candidate's `scripts/local-ci.sh`
from its worktree with an engine/app PR train and without forcing serial mode.
The entrypoint and planner must be the reviewed candidate versions; invoking
an older main-checkout script would exercise the old scheduler. Verify the
receipt selects serial, all gates pass, and merged main matches the tested
tree. Native app/agent, model and 16 GB qualification are outside this issue.

## Actual combined pre-PR validation — 2026-10-15

The independently reviewed final source passed combined pre-PR validation at
merge `a842ba9e4b9cc7556259f5ac8aa2e12bfd2a5701`, tree
`ff0e862cb33184076ef1d6852e2cbe1ed71d1184`, based on main `309747ff`.
Formatting, strict workspace/all-target Clippy, both canonical schema checks and
the full Rust workspace passed with GPU and pinned terrain fixtures required.
Current paired Release engine bindings were generated; full Debug native tests
passed 221 app tests in 32 suites and 468 agent tests in 75 suites, with no SQLite
unlink warning found. The app and production headless runner both built.

Exact candidate heads, commands, exit codes, durations and log hashes are in
[697-prepr09.json](697-prepr09.json). This is a combined pre-PR receipt,
not the mandatory exact-current-main full local CI: benchmark budgets, interleaved
scene regression, CLI and actual-process gates remain required before merge.
The evidence-only commit following this run changes no executable source.
Full native Chat activation, actual model/corpus/16 GB and human gates remain
separate; no such qualification is claimed here.
