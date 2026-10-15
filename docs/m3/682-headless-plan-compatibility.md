# #682 headless plan-protocol fixture compatibility

Checkpoint08 passes headless unit equivalence, the actual mock smoke eval and
all six executable process cases after the independently reviewed readiness
correction. The first failed Stop/SIGTERM assertions remain retained. These are
explicit-mock mechanisms, not generated-model or hardware qualification; see
[682-context-checkpoint08.md](682-context-checkpoint08.md).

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

The first checkpoint08 executable trial failed both readiness assertions: SDK
text was delivered after its configured five-second delay, with an effect already
prepared. The helper correctly refused that late marker. The owned diagnostic
also had an instrumentation error (`state` instead of the actual `status` column),
then forcibly cleaned up its process; it cannot establish that no effect occurred.
Those failures remain retained and are not cancellation coverage.

The reviewed test-only correction selects the third actual `generation_started`
event in the same run: this fixed mock's first outer generation switches to the
read tool, its second reads and admits the plan, and its third is the requested
effect turn. It also freshly reads the owned current-run SQLite event to require
the exact admitted frozen epoch0 CRS plan and zero prepared/committed CRS effect
rows, then checks revision0. Earlier queued generation starts cannot select the
window. The effect turn keeps its real five-second cancellable delay and original
CRS call; no SDK text marker, new protocol or production readiness seam is used.
Generation readiness is not permission or an effect receipt.

The tests then send real protocol Stop or real CLI SIGTERM, await child/process
settlement, and check refused/unqualified outcome, no in-flight/unknown effect,
one actual initial read receipt, revision0 and the reopened package's unchanged
EPSG:3857. Malformed IPC, unexpected EOF, independent actual processes, absent
verified models and existing bounded process-group cleanup assertions remain.
Every Python read-only SQLite connection closes before the next action or fixture
removal; raw SQLite is not copied or committed.

The actual smoke and four other executable IPC tests passed at9ede57a9. The
reviewed process-only correction at8dc035fb then passed all six cases, including
the unchanged Stop/SIGTERM final assertions. App/engine subtrees and both binary
hashes were verified identical before that rerun. All failed attempts remain in
the checkpoint08 receipt; raw SQLite stays local.
