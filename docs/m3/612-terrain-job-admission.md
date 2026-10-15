# Terrain job classification and admission — #612

Source checkpoint based on accepted main `309747ffff55a3fb44821b1ade03ee5d45ea2989`,
2026-10-15. This record describes source and intended regression coverage, **not
executed runtime evidence**. Cache seeding, compilation, schema generation,
tests, native verification and exact-current-main local CI are queued behind
the exclusive implementation/qualification window. #612 remains open.

Static checks passed on this source checkpoint: `cargo fmt --all --check`,
Swift frontend parsing of the two changed coordination files and new test file,
and `git diff --check`. Parsing is not typechecking or a passing test run.

## Native06 registration gap and source correction

Actual native QA of combined source `dd61b3e556585402a231338ebfa5e859e46991ab`,
tree `0580db967dfeca80b8e297368643ab6c27967f3d`, used the paired Debug app with
executable SHA-256
`8b8e81c5c82474a53fd6790817cd10e686134867100f357eaca0819d1611f56e`.
Contour and class generation, Undo/Redo, Save and reopen worked, but the owned
document's journal contained **no contour or class job records**. Its five jobs
covered vector import, PNG/SVG export and two terrain-import attempts. Native
registration/admission therefore **failed**, despite those successful GUI actions.
The earlier Session/invoke kind tests did not exercise this native FFI boundary.

The exact 25,058-byte [Native06 receipt](612-native06-preflight.json) is retained
with SHA-256
`48edcc891e318ea2475951e8e52f89f2477f0672319c553bee04ff32f9e4c8d3`.
Its full journal, source, build, document and hardware identities remain unchanged.
The receipt's other output and projection observations do not qualify this fix.

Source inspection confirmed `Engine.begin_contours` and `Engine.begin_classes`
used unregistered `Session.snapshot_contours` / `snapshot_classes`. They now call
the existing `snapshot_contours_job` / `snapshot_classes_job` with a fresh default
native `JobRequest` and no idempotency key. `Started::into_new()` preserves a
truthful existing-job error if that variant is ever returned; no panic or second
registry is introduced. The shared snapshot already carries the registered
handle through outside-lock preparation and the prepared owner until one short
Command publication, error or abandonment. Existing native cancel controls are
the registry's cancel hooks.

This correction has static formatting/diff checks only at this checkpoint.
The new FFI regressions below have not been compiled or run. Strict checks,
rebuilt bindings/app, actual native generation of both products with observed
registry/admission records, and exact-current-main CI are still required. The
old Native06 GUI success cannot stand in for that missing registration check.

## Classification and resource contract

| Shared Session work | Job kind | Admission treatment |
|---|---|---|
| Elevation-source import, including remote linked import | `Import` | Heavy |
| Contour and slope/aspect class generation or regeneration | `Terrain` | Heavy |
| Terrain mask/source verification, pipeline execution, procedural benchmark | `Terrain` | Heavy |
| Canvas terrain rendering | `TerrainRender` | Existing separately mirrored visible-render accounting |
| Raster/SVG map output | `Export` | Heavy |

Contours and classes now set their kind before the existing registry admission
callback. They retain their original operation IDs, cancel controls, snapshots,
preparation, one-command publication, resource leases and idempotency paths.
Previously journaled `Import` records remain readable as originally recorded;
this change does not rewrite historical evidence. No enum case, wire shape or
capability argument contract is added.

Swift `JobKind.isHeavy` explicitly classifies all four current enum cases.
The existing admission box, provisional grants, process-wide FIFO, cancellation
and physical ownership reconciliation account for `.terrain` just as they do
`.import` and `.export`. The original public snapshot field names
`runningExportOrImportCount` and `heldExportOrImportCount` remain source compatible;
their documented meaning is now all heavy jobs. Native byte reservations and
the shared memory ledger still enforce actual resource limits independently
of these counts.

At warning memory pressure or serious thermal state, a non-inline heavy worker
waits behind heavy work in any open document. Terrain computation has the same
physical lifetime rule: cancel acknowledgement, `cancelling`, and even a logical
terminal record cannot free a still-owned worker's admission slot. It does not
receive the bounded visible-render-only hold exception.

**Inline work retains the established exception:** it runs while its caller
owns the engine lock, so it is admitted unless memory pressure is critical and
is never held there. An admitted inline terrain operation nevertheless counts
as heavy work for later workers in other documents. This is an admission
classification fix, not an assertion that all inline work is serialized across
documents. No new scheduler or asynchronous terrain execution path is introduced.

## Invocation and cancellation contract

The summaries returned by actual capability discovery now state the limit on
local/remote terrain import, pipeline execution, mask/source verification,
contour generation and class generation: these handlers run inline; a second
`invoke` cannot interrupt the first. Host Stop and `Engine.cancel_job` use the
existing registry/run control outside the engine invocation. Cancellation
acknowledgement means a request was accepted, not that physical work ended.

The cancel row no longer implies that a later `job.registry.cancel` model call
can interrupt an inline call or that foreign-process cancellation is implemented.
#683 retains foreign-process ownership/transport/physical-completion acceptance.
The current benchmark remains explicitly non-cancellable in this checkpoint;
#611 owns its bounded cooperative cancellation and must update that summary and
its discovery assertion with the implementation.

Tool bridge #502 and production runner #329 own keeping cancellation out of the
serial invocation slot: Stop admission closes immediately, cancellation retains
the original run/registry identity, and evidence/physical settlement survives the
logical terminal event. Existing engine/run controls implement that route;
this issue does not add a competing loop or authorization path. The GitHub
ownership handoff must be linked from #502/#329 before #612 closes.

## Focused regression source

- `generated_vectors_use_terrain_jobs_for_worker_and_inline_admission` enters
  actual Session contour/class snapshot paths, checks the kind delivered to the
  real registry admission callback for worker and inline calls, and verifies
  their original cancel controls are still reached without a revision change.
- Existing contour/class adapter equivalence tests now assert the completed
  registry record is `Terrain`, while import equivalence continues to assert
  `Import`. Existing verification/pipeline/benchmark kind checks remain.
- `TerrainAdmissionTests` exercises actual Swift bridge admission across two
  documents for inline and worker terrain, under warning pressure and serious
  thermal state, before initial queued delivery and after cancellation. Waiting
  export/import/terrain workers stay held until explicit physical ownership
  evidence settles. These are protocol tests with simulated pressure/ownership,
  not actual CPU/GPU/RSS or 16 GB qualification.
- A pure decision regression preserves normal-pressure admission, critical
  refusal, running/cancelling live terrain accounting and the inline exception.
- `terrain_job_discovery_exposes_inline_cancel_limits` invokes actual registry
  descriptions and checks that the model-visible summaries carry this contract,
  including the current benchmark limitation.
- `native_import_contour_and_class_entrypoints_register_their_actual_job_kinds`
  enters the actual typed FFI APIs under an attached native observer/admission
  registration. Import remains `Import`; contours/classes reach admission as
  `Terrain`, non-inline and unkeyed, report real lifecycle/result records, retain
  physical ownership through preparation, and preserve one-command Undo/Redo.
- `native_terrain_admission_hold_and_cancel_retain_the_actual_worker_until_settlement`
  inspects the real held FFI registration, releases it, then gates its actual
  preparation progress callback. A project read while that callback is entered
  checks that worker preparation is outside `Engine.with`. Cancellation through
  the captured registration acknowledges even while the test holds the engine
  mutex, reaches the original native control, and remains `cancelling` with a
  live physical owner until the callback returns. Queued cancellation separately
  retains the captured owner until preparation consumes it. These are controlled
  fixture cases, not CPU/GPU cancel-latency or hardware qualification.
- `native_terrain_admission_refusal_and_abandoned_owners_have_truthful_outcomes`
  refuses at the actual FFI admission boundary without a job or document edit,
  records abandoned queued/prepared jobs as failed, and settles their physical
  owners. Fresh unkeyed native calls receive distinct job IDs.

## Pending validation and native handoff

Independent source review of checkpoint `6d3b9369` found no P1/P2 findings, with
compilation explicitly pending. The first combined pre-PR run then stopped in
strict Clippy: the new actual cancellation test needed a mutable `Session` for
`cancel_job`. That test declaration is corrected; the failed run is retained at
`/tmp/m31-prepr-train-20261015/clippy.log` (merge `fa3dff40`). No passing runtime
result is claimed from that run.

The next combined run passed strict workspace/all-target Clippy and core schemas,
then correctly refused stale capability/job schemas. Running the shared canonical
generator produced only this issue's nine terrain summaries and the `JobKind`
terrain description. Those exact generated deltas are now committed here; no
output-adapter rows or unrelated schema changes were copied from the train.
The failing check remains in `/tmp/m31-prepr-train02-20261015/capability-schemas.log`.

Required before opening a PR: Rust formatting, strict workspace Clippy and full
workspace tests; regenerate and check affected schemas; current engine bindings
and Swift package/native checks. Full local CI must test the exact PR head merged
with then-current main, with GPU and pinned terrain fixtures required and no
competing builds or renders. Review and passing validation of the final source
remain required.

Native behavior handoff, after building the reviewed source:

1. Open an owned map and import a prepared local DEM through the ordinary terrain
   import sheet. Keep the original input available. Confirm the terrain layer
   appears and one document Undo removes the import; Redo restores it.
2. Select the terrain layer, open its Contours tool, choose valid native defaults
   and Generate. Confirm a vector layer appears; one document Undo removes only
   that generated layer and Redo restores it. Inspect the job registry: the import
   is `import`, while the generated contour job is `terrain`.
3. Repeat with the native slope/aspect class tool. Confirm the completed job is
   `terrain`, generated settings remain editable, and one Undo/Redo is preserved.
4. Start a sufficiently large contour/class generation and press Cancel in its
   native sheet. Confirm no late generated layer/history step appears and another
   document remains usable. Preserve actual progress/job/physical-settlement
   evidence; a visible Cancel click alone proves neither callback ordering nor
   physical completion.
5. Save and reopen the owned map, confirming its original terrain inputs,
   generated layers/settings and deliberate style edits persist.

Native Chat remains `interactivePreview`; these source changes do not expose
full terrain tools there. Full native integration #691, remote Terrain v1 agent
coverage #328, descriptor/benchmark work #611, actual 16 GB #509, actual-model
corpus qualification and human acceptance remain separate unmet gates.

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
[612-prepr09.json](612-prepr09.json). This is a combined pre-PR receipt,
not the mandatory exact-current-main full local CI: benchmark budgets, interleaved
scene regression, CLI and actual-process gates remain required before merge.
The evidence-only commit following this run changes no executable source.
Full native Chat activation, actual model/corpus/16 GB and human gates remain
separate; no such qualification is claimed here.

The rebuilt app was then checked through computer use. Both native contour and
slope-class workers now produced actual `terrain` journal records, each with
queued/running/prepare/commit/completed transitions and the real generated layer
ID. Each generation retained one-step Undo/Redo. Save/close/reopen preserved all
six layers and the four original IDs in the owned map, now saved at revision16.
Exact executable/source, journal records and scope limits are in
[612-native09-postflight.json](612-native09-postflight.json). The pre-fix failure
remains in [612-native06-preflight.json](612-native06-preflight.json). Manual
large-job cancellation was not inferred from these quick GUI completions;
the separate actual held-callback FFI tests prove physical-lifetime behavior.
Known projection-boundary refusal #495 remains outside this correction.
