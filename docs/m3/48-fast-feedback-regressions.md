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

## Narrow authoring check01

The [archived small summary](48-fast-feedback-authoring-check01.json) identifies
the original receipt and raw-output hashes. Root checked task source `e4148cad`
using the frozen #666 CLI `aa3c0648…`, built/tested at source `0f128ce3`, merge
`99a6e318629e7455c6bb798f963e034600ada41e`, tree
`e9d090a25093fb66d70e6f264000f57176f53d56`. Both validate and check exited0;
each reported six files and zero problems. Exact argv and original outputs remain
under `/private/tmp/m31-48-authoring-check01`. The original repository was the
fixture/input root, while all six task paths explicitly selected this worktree.

This establishes schema/input/fixture/reference authoring checks, including
regeneration and reference resolution. It executes no model/scenario turns,
precondition/expected-state oracle or final-answer assessment and establishes
zero agent task successes. The tasks remain **UNQUALIFIED**, outside the frozen
corpus, with human/oracle review and actual v2/delivery/model qualification
pending. This archival edit only read/hash/serialized existing evidence and
checked its diff; no further engine, test, build, model, GUI or GitHub operation
was run. Full thresholds and all separately retained gates remain unchanged.

## Design-baseline integration — 2026-10-15

The clean published checkpoint `cefe1dfcd1e5b300b47deecf83fce7d3bd530252` is
preserved by `codex/48-before-design-integration-cefe1dfc`; this branch was rebased
without conflicts onto `53e036144a91db120dba10add3801f994f047d5e`.
The `app/`, `engine/` and `evals/` tree IDs are identical before and after the
rebase. The [consolidated baseline v0.2](../design/baseline.md) at that main
revision, DB-05/DB-07/DB-12, and the registry-pinned
[collaboration v0.1](https://github.com/johnymontana/better-cartography/blob/776db5a9103bcd3ba92658ca899d9c6c1b81c788/docs/design/reviews/700-collaboration-review.md),
COLLAB-001/002/004/006, support ordinary supported requests, preservation of manual
work and factual outcome assessment. The pinned
[shell v0.1](https://github.com/johnymontana/better-cartography/blob/22210969de10183873343c42f7314fa442f64aed/docs/design/reviews/699-shell-review.md),
SH-03/SH-06, requires document-bound context and truthful completion/recovery.
These requirements do not change the six draft prompts or their read/state
assertions, add proposal approval to precise authorized edits, or add shell work.
No conflict requiring a task-contract change was found in this source-only pass.

The authoring check01 above remains historical evidence for its named pre-design
source, b8010812-based evaluator and frozen executable. It establishes no actual
model/scenario success and is not a fresh run of this rebased branch. No build,
test, model or native action was run during this reconciliation. The
[native readiness review](../design/reviews/698-native-readiness.md) keeps native
model, focus, accessibility and preservation evidence distinct from prototypes.
Current-main full CI and all applicable actual-model/native/human qualification
remain pending; the one-time design-PR exception supplies no implementation gate.
The full corpus and three-run >=95%-each requirement are unchanged.

## Continued current-read failure draft — FF07

The seventh draft isolates the ordinary two-prompt read continuation observed in
#682 cycles12–14. The actual two-layer diagnostics first returned historical
names without a new read, then reached schema discovery but failed with a
confirmed SDK `malformed_syntax` rejection before reading current map facts.
Those attempts remain failures. FF07 uses the same ordinary prompts with the
existing countries fixture and conformance-derived expected name/ID; it does not
copy model output into an oracle or add a fixture. It requires separate actual
reads at prompt0 and prompt1, so historical prose cannot satisfy the second
requested read. Its final name/count checks are narrow; the revision guard below
separately covers committed project edits.

This reduced fixture is a proposed regression for the observed failure class,
not an established reproduction on the one-layer fixture. It remains outside the
frozen corpus and unqualified. Existing alternate-valid-read limitations and
#730 delivery/answer assessment remain. Source authoring checks and actual v2
scenario/model execution are pending for this new case; the historical six-file
authoring check01 above is unchanged. The full >=100/three >=95% requirements and
all hardware, native, integrity and human gates remain intact.


FF07's [narrow authoring receipt](48-ff07-authoring-check01.json) now records
validate/check exit0 with no problems at task source `d5f8e148`. The check
regenerated the existing fixture and resolved both per-prompt ID references; it
did not execute prompt turns, expected postconditions or a model. The frozen
CLI retains its historical #666 build identity (`0f128ce3`, executable
`aa3c0648…`); this is no current-main CI or v2 producer qualification. The new
scenario remains unexecuted/unqualified, with human/oracle and alternate-read
review pending. Private raw outputs remain in the receipt's named directory.

## FF07 committed-project preservation guard

Source review found that `read_only`/`read_only_turns` require requested-read
witnesses but do not enforce absence of mutations. FF07 now uses the existing
`document.revision.get` inspection as both a precondition and final-state
assertion, each requiring integer 1. This literal comes from the unchanged
countries recipe: Project starts at revision 0/default EPSG:3857; its explicit
same-CRS setup is a no-op; the single vector import groups AddLayer and initial
view fitting into one publication. `document_revision_get_matches_session`
covers the actual revision inspection, and shared History increments revision
on each committed edit, Undo and Redo. No model response supplies this oracle.

This detects committed project changes even if names/count are restored. It
remains a bounded revision oracle, not full package/asset byte equality, external
side-effect proof or evidence against unrevisioned integrity defects. README's
"read-only state throughout" claim has been replaced by the precise checks.
No prompt, fixture, input pin, per-prompt witness or full-corpus requirement changed.

The existing FF07 authoring receipt and task source `d5f8e148`/archive commit
`77e5f632` are preserved unchanged. They cover only the earlier task SHA-256
`e3d15a5a9d65ba42b27114de5705cc0140bf2fa163cbfcbebe02727839f8cc12`.
The modified task needs a fresh authoring check from root; the old receipt is
not relabelled as its validation. Only source review and `git diff --check` were
performed here. No parser, generator, test, model, GUI or scenario/oracle execution
was run. The one-layer fixture remains an unproven reproduction, and complete
native/manual preservation, delivery/answer, current-main CI and qualification
remain pending.


## FF07 revised authoring check

The [second authoring receipt](48-ff07-authoring-check02.json) checks task source
`bdd02b0ce2e89729d6eff7001dc1873496b28bb7`, task SHA-256
`161db95483c73619524a35d8c95110bca0a2f3f81ea4312abcfce4790e66fb48`.
The frozen production CLI passes validation in 0.213 s and fixture/reference
checking in 0.448 s, with no problems. The original authoring receipt remains
unchanged and applies only to its original task hash.

These checks construct the fixture and resolve references; they do not execute
the revision precondition or final preservation assertion. Revision 1 remains a
source-derived expected baseline awaiting a conformance run. No scenario, model,
read-attribution, final-state or task-success qualification is claimed.


## Fresh-read preservation oracle correction

FF01 now also declares baseline/final document revision1, matching the source-derived
FF07 committed-edit guard. Name/opacity/count alone could miss an unrelated edit.
The [new FF01 authoring receipt](48-ff01-authoring-check02.json) pins source
`dfce4218e2402f7edb7c0d20b656a216b5fd323f` and the exact revised task hash. Validation and fixture/reference
checking pass with no problems. These checks do not execute the revision assertions
or prove model/scenario success. Earlier receipts remain unchanged and apply to
their original task hashes; full conformance, v2 scoring and human freeze remain pending.
