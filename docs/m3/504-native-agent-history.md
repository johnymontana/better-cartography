# #504 Native history integration

This branch is in progress over the actual #579 engine source. It does not yet
enable native Chat or qualify native dirty/Undo/save behavior.

The first component assigns stable native history-step identities and records
actual stack movement/depth/integrity separately from model change-event JSON.
Prepared native receipt nodes publish at the actual History commit, retaining
declared origin and document incarnation. Model event drains cannot consume them.
The native mirror detaches queued ownership in one pointer move; decoding and
destruction run after the mirror lock is released. Application, rollback, I/O,
schema work and caller-sized copies stay outside cancellation publication gates.

An epoch-bound native edit lease starts before a native command/group, drains
earlier receipts at that same boundary, and refuses agent final publication while
native grouping is active. A losing applied command compensates outside the gate.
An old incarnation cannot drain a replacement's receipts or release its lease.
The lease is history ordering, not final native mutation authority. Prepared
Raster/PMTiles commit wrappers still need actual under-Session epoch validation
and revocable Close admission before that integration is complete.

The real Foundation UndoManager probe is
`/private/tmp/m3-504-undo-group-proof.swift` with receipt `.log`. A caller-owned
group containing manual-A, nested agent-B and manual-C receives callbacks
manual-C → agent-B → manual-A on one Undo. A nested agent group does not preserve
a separate unit. The public begin hook also observes automatic event grouping,
so ownership must be marked by the native adapter; existing caller groups cannot
be force-closed to manufacture acceptance.

`CARGO_INCREMENTAL=0 cargo test -p carto-core --lib` passed all 161 tests
(`/tmp/m3-504-core-native-history.log`), including four new native mirror tests:
actual origin/step/Undo/Redo survives model-event drain; native grouping refuses
without revision/Undo changes; an old lease cannot drain or release a replacement;
and native editing plus Stop acknowledge while an agent application is gated,
then compensate without a committed revision or event. Formatting/diff checks
pass. Session/FFI extensions are source-only; no fresh bindings or native app
checks have run on this branch. Builds are held for the foundation local-CI train.

Remaining work is the cached native observer/inbox, exact chronological AppKit
registration, immediate dirty state and model-checkpoint integration, async
existing HostContextSync producer, final prepared-import binding, removal of the
temporary picker Undo compatibility registration, and meaningful native tests
for grouping, interleaving, save/reopen, two documents and stale callbacks. Full
M3.1 programmatic agent Undo/Redo and native-only capability automation are not
qualified by this first core receipt.
