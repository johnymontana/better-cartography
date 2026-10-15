# #682 headless plan-protocol fixture compatibility

This is source-only, uncompiled and unexecuted. It does not qualify headless
execution, model quality, Stop or process cleanup until the actual executable
regressions run in a root-scheduled window. Existing checkpoint failures remain.

## Shared mock transport ownership

Root approved moving exactly the reviewed plan-protocol mock foundation from
`b9d893f6` (#666 source work) into #682 to avoid a circular CI dependency:

- `HeadlessMockWitnesses.swift`, exact Git blob
  `7cfacb443d1fa013b1f08f854f0ed4e6d915bd50`.
- `HeadlessMockWitnessTests.swift`, exact Git blob
  `a21f7282d4ac630c1c69a8a89b593b1e1611b853`.
- The five-line `HeadlessConfiguration` finish-only mock resolver hunk.

No #666 evaluator, archive, verified-tool assertion, script or CI feature hunk
was copied. #666 must deduplicate these exact files/hunk on rebase after #682 is
accepted. Its assertion feature and quality evidence remain separately owned.

This existing bounded resolver substitutes only finish witness placeholders such
as `__RUN_KEY_2__` from actual paired SDK tool-output headers in the latest actual
receipt run. It cannot alter capability arguments, invent receipts/keys, resolve
targets, or affect local providers, runner policy or authority. Malformed,
ambiguous, prose-supplied and missing receipts fail closed. Its original source
and tests were copied byte for byte and are not a second resolver.

## Projection fixture migration

The tracked mock and native/headless equivalence fixture use six explicit calls:
switch to the CRS read window; inspect actual CRS; submit the frozen plan;
perform the exact planned change; read final CRS at the new revision; finish with
actual observed read/edit/verification keys and a model-authored answer step.
The global document CRS operation has no target-ID argument to ground; engine
scope/document/revision/constraints and the exact effect plan remain mandatory.
Final verification compares the actual root JSON string with the requested CRS.

The smoke task/IPC fixture tool budget changes from4 to6 to accommodate these
six actual control/domain calls; the wall limit, production run/context/output
limits, tool-window maximum, engine policy and mock qualification stay unchanged.
The verified-tool archive now contains three actual completions: read, edit,
fresh read. The equivalence test checks their exact operation sequence, success
results, actual0→1 revision/package identity, native final state equivalence and
public IPC redaction. It retains merged #695's awaited owner/cleanup semantics.

## Stop and SIGTERM entry proof

For delayed-mutation process tests only, the explicit mock effect turn emits one
redacted progress marker immediately before its existing cancellable delay, then
the actual mutation call. Tests wait for that real executor event and inspect
only their owned current run's SQLite store read-only. They require the runner's
durable admitted plan event for the exact CRS effect, goal epoch0, and no prepared
CRS effect row. This is runner-origin admission evidence; the marker's model text
is not authority or completion proof. A missing-plan refusal or first generation
start cannot satisfy the entry assertion.

The tests then send real protocol Stop or real CLI SIGTERM, await child/process
settlement, and check refused/unqualified outcome, no in-flight/unknown effect,
one actual initial read receipt, revision0 and the reopened package's unchanged
EPSG:3857. Malformed IPC, unexpected EOF, independent actual processes, absent
verified models and existing bounded process-group cleanup assertions remain.
Every Python read-only SQLite connection closes before the next action or fixture
removal; raw SQLite is not copied or committed.

Only static Python AST/JSON parsing and `git diff --check` have run. Actual SDK,
headless executable, Stop/SIGTERM, EOF and cleanup tests remain required; source
assertions alone establish none of those runtime claims.
