# #666 verified tool-result assertions

Source checkpoint on #694 foundation `0cf08646`. No runtime, native, model-quality,
pass-rate, performance or actual 16 GB qualification is claimed. #509 remains UNMET.
The separate #331 worktree and production Runner/inference loop are unchanged.

## Task and scoring contract

The additive task assertion is `assert: verified_tool`, with operation ID, optional
top-level exact-JSON argument subset, optional trusted script prompt index, structured
result pointer and the existing Equals/Count/Exists/Contains comparison. A tool
assertion can never be a fixture precondition. Fixture layer references resolve in
argument subsets and expected values through the existing shared resolver.

The shared reader alone constructs `VerifiedTools`; a model-authored JSON value or
record vector cannot be passed to the evaluator. The CLI supplies the actual checked
archive. No expected query is executed, no generated prose is accepted as evidence,
and no operation ID is rewritten to hide wrapper/native provenance. The latest
matching attempted key wins; only that key's latest consistent successful resolution
can provide a result. Matching earlier success cannot hide a later failed attempt.
Contradictory terminal answers fail conservatively. An unchanged outcome has no
structured result and cannot satisfy a result assertion.

`expected.read_only` requires an actual inspection assertion. Multi-prompt read-only
tasks explicitly declare `expected.read_only_turns`, at most 128 distinct actual
prompt indices, and each requested-read turn needs attributed inspection evidence.
Clarification prompts need not be declared as reads. Every tool assertion in such a
task needs an explicit prompt index. #48 corpus/human review must declare all requested
reads; no attempt is made to infer intent from model or user prose. The annotation
grants no permission and does not replace final-state preservation assertions.

## Archive provenance and versioning

The writer emits schema version 2. `turn_index` comes from trusted IPC script context
at the actual verified event, never model arguments. The operation key's embedded run
UUID must match the actual runner event. Repeated approval/native resolutions retain
the originating prompt; a new key after an answer binds the answer's prompt. The CLI
checks each index against the resolved script's actual prompt turns. Version 1 remains
readable as unscoped historical evidence; it cannot satisfy a turn-specific assertion.
A v1 record with v2 fields, missing v2 attribution or unknown version is rejected.

Async jobs preserve the original `job_started` outcome and gain a separate typed
`job` record from the authoritative terminal runner summary. Actual job ID and exact
original operation key must agree; native job operation names are retained without
assuming they equal the manifest row. Completion requires a known completed registry
result. Unresolved, failed, cancelled, unknown and conflicting job evidence fails.
Foreign keys, colliding IDs or changed original arguments/revision/turn/operation fail
the shared reader. All intermediate tool records remain intact. A conflicting later
job state is not assumed to be an authorized reconciliation without sequence proof.

The private fixed-path file remains mode 0600 under a mode 0700 directory; no-follow
regular-file checks, receipt SHA-256/count, 32 MiB total, 16 MiB line and 20,000 records
remain unchanged. Public diagnostics contain no table values, prompts or generated
answers. The explicitly selected local executable is trusted host input, not remote
attestation; checksum correctness cannot authenticate arbitrary caller-selected code.

## Review and planned checks

Source regressions cover typed comparisons without a database/query execution,
missing/wrong operations/arguments/results, latest attempts, approval/native pending
resolution, denial/stale/unavailable/failure/cancellation, unknown or failed jobs,
foreign keys, colliding job IDs, changed call provenance and legacy/v2 turn rules.
Task validation covers mandatory read evidence, explicit requested-read turns,
clarification-positive attribution, references and invalid preconditions.

The separate `scripts/test-headless-assertions.py` exercises the actual CLI and
production executable with explicit fake-provider scripts: actual requested read,
finish-only/model-claim missing read, wrong operation/arguments/result, declined
network inspection, earlier read/later skipped request, and clarification then read.
Its frozen plan/witness arguments and actual observed-key tokens coordinate with
#682's control-tool fixture contract. It never changes the inference loop. The
existing #331 Stop, malformed IPC, EOF, process isolation and SIGTERM tests remain
required and are not edited by this issue.

Build caches have not been seeded. Compilation, canonical schema generation,
focused Rust/Swift/process checks, strict workspace checks and exact-current-main
serial local CI remain pending a coordinated build window. #694 must land and this
branch rebase cleanly before a distinct #666 PR opens. Source-only formatting and
static checks do not establish runtime acceptance or model qualification.
