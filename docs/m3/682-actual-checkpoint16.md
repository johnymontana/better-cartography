# #682 cycle16: smaller input and faster fresh read; edits still fail

Tested source `d269ac6511fa3341aba57712d0ff6ae5cd8b3313` passes92 focused tests
in9 suites (76.307 s test execution), followed by a fresh production runner.
[The bounded archive](682-actual-checkpoint16.json) retains exact source,
executable, receipts, ordinary attempts, per-handle usage and private hashes.
No full prompts/prefixes, SDK transcripts, raw rejected output or SQLite bodies
are included. The pinned Qwen/local model,4096 context/512 response budget,
fixture, network-denial confinement and ordinary prompts remain unchanged.

- Fresh listing1/1: direct actual layer read, both names,6.527 s persisted run.
  Initial input falls from2896 to2563 tokens; one tool call instead of two.
- Direct rename0/1: actual layer read, then malformed nested plan JSON; no edit,
 8.236 s. Initial input falls from2816 to2483 tokens; next input2768 fits.
- Continued current-map listing0/1: schema inspection, no current map read, then
  malformed syntax,10.603 s. Actual requests2703/2845/3305 all fit.

Both ordinary process cases leave full parsed saved project JSON equal to the
frozen baseline, revision38, zero effects. Refusal/failure is not supported-task
success. Cycles12–16 fresh7/7, continued0/5 and rename0/6 remain diagnostics; the
older cycles09–11 fresh failures0/3 remain preserved and unrescored. Native15
remains evidence for its older source, not this candidate.

## Separate private rejection capture

One debugger-assisted repeat attached only to the owned confined runner, paused
at the existing typed SDK rejection and detached. No production source, logging,
parser, prompt or engine control changed. The complete429-byte, untruncated JSON
format rejection contains a malformed nested switch_phase goal plan. JSON parsing
fails at column307. The model attempted an edit step but did not correctly nest
its closing brace and separate verification. Raw preview and debugger log remain
private; only bounded metadata/hashes are archived. No guessed repair was invoked.
The run failed, revision38, no unsettled effects; the process physically exited.
This separate diagnostic failure is excluded from ordinary latency/qualification.

## Next presentation candidate

The instructions said to switch only for missing tools while also requiring a
phase call to admit the plan. Clarify those two legitimate uses. Add one valid
generic two-step JSON format example, with placeholder operations and no live
map IDs or fixture answers, and clarify that checks/verifies belong to the read
verification step. This changes presentation only. Admission, literal arguments,
provenance, permissions, revision/locks, Stop and finish witnesses remain intact.
The new wording is untested; actual-model results must decide its usefulness.

Design baselinev0.2; shell22210969 SH-03/SH-06 and collaboration776db5a9
COLLAB-002/004/006 remain applicable. Repeat the ordinary actual-model scenarios,
then native read/edit/verify and Undo/Redo/save/reopen when editing works. Current
main full CI, full corpus, three95%-each runs, critical/native/human and actual16GB
qualification remain unmet.
