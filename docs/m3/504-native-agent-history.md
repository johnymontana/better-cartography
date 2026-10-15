# #504 — native history for the interactive preview

This change connects actual engine publications to the native document. It is the
native history/dirty/Save foundation for M3 Interactive Agent Preview (#670), with
full selective-revert presentation and model-driven Undo/Redo retained in M3.1.

## Ownership and ordering

- Core `History` prepares immutable receipts before final publication. Each receipt
  names its actual document/incarnation, monotonic sequence, origin, revision,
  affected facets, exact Undo step UUID, stack movement/depth and integrity result.
  The existing model change-event wire and capability manifest remain unchanged.
- The independent native queue cannot be consumed by a model event reader. A
  native edit can adopt the same immutable prefix while an observer is still
  decoding it. Acknowledgement follows inbox adoption; queue decoding, callbacks
  and displaced-owner destruction run outside the publication/Stop gates.
- Cached native edit admissions exclude Agent publication until actual native work
  and Undo registration finish. Cancelling a metadata sheet releases UI callbacks
  immediately but keeps that admission until its original blocking worker settles.
  Raster/PMTiles final wrappers validate the captured document epoch under Session
  before consuming their source-only preparation, then use the shared handlers.
  Close revokes an already-entered native command's final commit permission.
- Caller/event-owned AppKit groups retain their ordering lease until their real
  end. Agent units use a separate group at level zero. Save As retains the exact
  History and step identities. A replacement inherits only the native ordering
  nonce gate; its receipt queue, Undo identities and mutation authority stay fresh.
- Native observer adoption records model checkpoints before UI delivery. Atomic
  model-incarnation checks reject a read/replacement interposed after the receipt
  identity precheck. Per-step native targets deduplicate registrations and bind
  Undo/Redo to the actual Core top step; a delayed callback cannot traverse another
  document or a newer step. Integrity failures add no fictitious Undo unit.
  Native Undo/Redo entry drains committed receipts before AppKit chooses its next
  target, including a background Agent commit whose UI notification is still queued.
- UI state refresh coalesces worker reads, validates revision/incarnation around a
  bounded snapshot, and applies only to the captured document. The existing host
  context producer publishes off MainActor through a strict lifecycle/revision
  setter. An immediate next preparation drains receipts and awaits that actual
  state refresh before flushing the latest selection.
- Native conversation reopening uses the shared `EngineJobOutcomeSource` from
  #331 rather than a source that reports no job outcomes. Missing/unknown outcomes
  remain factual; no inference or authority is restored from history.

## Actual verification

Source is based on accepted main `eed961083f95144b16607f38c59731b09abed8d1`
(CI14 tree `349b7b978980ccf896f6526b0150aa2a411eb3a5`).

- Six public FFI regressions passed for paused observer delivery, entered Close,
  exact native target/top-step identity, fresh-History group retention, and actual
  Raster/PMTiles preparation preservation across replacement/Close.
- Core native tests passed, including retained-History Save As, a native group
  arriving during an entered Agent apply, independent model/native event drains,
  and concurrent acknowledgement/decoding of a long immutable receipt prefix on
  a 64 KiB worker stack.
- Final source `0a9629b9` passed formatting, strict workspace Clippy and the full
  GPU-required workspace: 1,886 top-level tests plus one isolated native child,
  zero failures; six ignored tests and two ignored doctests. The final private
  `Arc::into_inner` correction is included. Debug bindings were regenerated from
  this engine tree after these checks.
- Native app tests are implemented for native→agent→native Undo/Redo, two documents,
  retained caller groups across actual saved-copy identity adoption and package
  reads, delayed receipt adoption across Save As/read, cancelled original metadata
  work, immediate next-turn context, and stale native context publication.
  Final combined #504/#45/#596 source
  `ebf15c1d1873eb049b6e63961461163a9a5ad60d` passed all **219 native tests in
  32 suites** (11.915 seconds). This includes the final read→Save As cleanup and
  immediate background-Agent-commit→native-Undo regressions. Native history,
  host context, metadata admission, actual Chat and Models cases passed together.
  Log: `/tmp/bcarto-m3-preview-combined-xcode-4.log`.
  All **425 CartoAgent tests** passed on earlier combined source `2933cabe`; its
  CartoAgent package is byte-for-byte unchanged in the final combined source.
  That earlier run exposed six Chat fixture/wait issues, repaired before the final
  green native run. Log: `/tmp/bcarto-m3-preview-combined-xcode-2.log`.
- Root's actual System-model GUI smoke used **Better Cartography** with its
  `com.bettercartography.app` identity. Inspection and an Agent opacity edit worked;
  a subsequent manual opacity edit to 80% undid to the Agent's 60%, then to the
  original 100%. Redo restored 60%, then 80%. Follow-up selected-layer inspection
  reported actual opacity `0.8` at revision 10, and Save wrote revision 10 in the
  actual package JSON. This is a basic interactive smoke receipt, not full Agent14
  or hardware qualification.

Generated bindings are ignored build artifacts, never committed. The immutable
package receipt is `/tmp/m3-504-bindings-provenance.json`; local detailed logs are
`/tmp/m3-504-native-ordering-ffi.log`, `/tmp/m3-504-native-drop.log`,
`/tmp/m3-504-clippy-final.log`, `/tmp/m3-504-workspace-final.log` and
`/tmp/m3-504-bindings-final.log`. No fake-provider result is real-model qualification.
The qualified engine tree is `095d46a323c52f1c9dfb1c4dc8d53b9e565732ec`;
the frozen Debug archive SHA-256 is
`3a9caea0daf0431272cdbcab24d5562d6116395f588856bf14c0cfbc9b9d0e8f`.
Subsequent native ordering/cleanup corrections change Swift only.

## Native verification steps

1. Launch the exact tested **Better Cartography** app (`com.bettercartography.app`).
   Open/import a small line map, select the line layer, then save the document.
2. Choose an actually available local model in Models. Open Agent Chat and request
   one supported constant edit, such as a thinner stroke. Verify the actual
   inspector/engine result, dirty dot and one operation-labelled native Undo unit.
3. Make another native edit. Use Edit → Undo twice: the native edit is reversed
   first, then the Agent edit. Redo twice and verify both actual values/order.
   Keep another open map unchanged throughout.
4. Save, reopen the actual package, and verify the Agent edit persisted. Undo away
   from the saved state and verify the document becomes dirty.
5. Exercise an explicit native group and Save As while work is pending. A revised
   Agent mutation remains refused until the native group/work actually settles;
   no caller-owned group is force-closed and no old prepared edit retargets a
   replacement. Closing acknowledges promptly without a late native registration.
6. Immediately send a follow-up inspection after a completed edit. Verify its
   first actual selection tool receives the new revision and current selection.

Exact-current-main local CI remains required before merging. The actual System
GUI smoke above covers the basic interaction; model proposals, broad external
automation and advanced selective reverts are not qualified by these preview tests. Actual 16 GB #509
qualification remains UNMET.
