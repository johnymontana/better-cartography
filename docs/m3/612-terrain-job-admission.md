# Terrain job classification and admission — #612

Source checkpoint based on accepted main `309747ffff55a3fb44821b1ade03ee5d45ea2989`,
2026-10-15. This record describes source and intended regression coverage, **not
executed runtime evidence**. Cache seeding, compilation, schema generation,
tests, native verification and exact-current-main local CI are queued behind
the exclusive implementation/qualification window. #612 remains open.

Static checks passed on this source checkpoint: `cargo fmt --all --check`,
Swift frontend parsing of the two changed coordination files and new test file,
and `git diff --check`. Parsing is not typechecking or a passing test run.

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
