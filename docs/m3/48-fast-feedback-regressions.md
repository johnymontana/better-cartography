# #48 — small everyday feedback task draft

Source-only checkpoint from fetched `origin/main`
`b8010812e2c3680884c518378902b9b0b9d91082`, 2026-10-15. Disk check found20GiB
available; no issue48 worktree existed, so the isolated
`codex/48-fast-feedback-regressions` worktree was created. No cache was seeded.

Six tasks live under `evals/regressions/fast-feedback/`, separate from default
`evals/tasks/` discovery. They implement the owner-directed #48 feedback amendment:
list, direct rename, inspect/rename/verify, compound stroke/width/opacity,
width-only preservation and continued read/rename/current-read. The detailed
oracle derivation, explicit planned commands and schema gaps are in that
directory's README. Existing fixtures, full-corpus tasks and shared status files
are unchanged; no Rust, Swift, runner, schema or fixture machinery is added.

The expected values derive from the existing countries fixture/pin, shared
list/rename/style conformance and core serialization/partial-update contracts.
Observed #682 native failures motivated the requests, never their oracle values.
The previous `682-native-preflight.json` width-only/compound/rename failures
remain retained in #682's branch; scripted checkpoint08 mechanisms do not become
actual-model passes here. Canonical lowercase hex and native float versus Swift
integral JSON representation are accounted for explicitly in the expectations.

#666 source inspected was `b9d893f6dcc9b98d18248fae2493983c6434b73a`; its later
`9059bd4d` six-case scorer controls remain mechanism evidence pending runtime.
These task files require actual v2 prompt attribution, including FF06's separate
prompt0 and prompt2 reads; #682's current v1 runner cannot qualify those assertions.
Their presence outside default discovery preserves that integration dependency.
FF03 cannot prove initial/final ordering for identical same-prompt inspections;
the task and README state its final-result scope. No invented ordering, prose,
Stop/restart or restored-history assertion is supplied. #730 delivery/final-answer
and #510 broader integrity acceptance remain separate.

Only static source review and `git diff --check` are performed. No YAML parser,
schema validator, fixture generation/hash check, tests, build, model inference,
GUI, GitHub mutation, push or PR was run. All tasks are **UNEXECUTED / UNQUALIFIED**;
they require independent source review, exact fixture/oracle runtime checking and
human validation before any freeze/qualification claim. The full >=100 tasks,
three actual runs each >=95% and every critical/native/human/hardware gate remain
unchanged. No deferred maintenance issue is absorbed.

The source-review adjustment removes implementation-path coaching from all six
cases' prompts. They now ask ordinary semantic questions/edits and resulting-value
confirmation, preserving every actual-read assertion. An alternative valid read
strategy can currently trigger a one-path scorer false negative; preserve its
trace and resolve the scorer authoring gap instead of labelling it an agent task
failure. No prompt or assertion is tailored to make discovery/orchestration look
successful, and no runtime/freeze claim accompanies this adjustment.
