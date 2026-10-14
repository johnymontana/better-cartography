# #520 Make document identity saves per-operation against autosave overlap

## What shipped

- `app/Sources/Document/DocumentPackageIO.swift`, `DocumentIdentitySaves` (still `final class … :
  Sendable` over one `Mutex<State>`; the static `writesCopy(_:hasSavedLocation:)` policy and its
  table test are unchanged):
  - `State { saveAsForks, adoption }`; the shared `writesCopy` flag is gone.
  - `willSave(_:hasSavedLocation:)` changes state only for `.saveAsOperation` (sets `saveAsForks`,
    clears `adoption`). Save To and every autosave leave it alone.
  - `contents(for:engine:)` decides from the operation it is given: `.saveToOperation` always
    writes a forked copy and stores nothing; `.saveAsOperation` forks iff `saveAsForks` (read, not
    consumed) and stores the fork as `adoption`; Save and every autosave write the engine's own
    identity.
  - `didSave(_ operation:, error:, engine:)` (new first parameter): only `.saveAsOperation`
    consumes `adoption` and clears the state; the engine adopts it only when `error == nil`. Every
    other operation returns `false` and touches nothing.
  - `didDuplicate(_ copy:, of original:) -> Bool` is idempotent: it forks only when the copy still
    has the original's id, so a Duplicate forks exactly once whichever operation AppKit writes its
    temp copy with.
  - Doc comment notes that at most one Save As is in flight per document (its panel is modal), so
    one slot is enough; a second overlapping Save As is out of scope.
- `app/Sources/Document/MapDocument.swift`: the `didSave` call passes `saveOperation`; `duplicate()`
  calls `didDuplicate(copy.engine, of: engine)`. Nothing else changed (`unblockUserInteraction()`
  stays; AppKit's save sequencing is untouched).
- `app/Tests/DocumentPackageIOTests.swift`: `PackageWriteProbe.lastOperation` (set in the probe's
  `write(to:…)`), `PackageProbeDocument.duplicate()` mirroring MapDocument's, the new `didSave`
  signature, and three tests:
  - `identityStateIsPerOperation(ordering:)` (helper level, three orderings: autosave inside the
    Save As write, autosave across its capture, failed Save As). Verified to fail against the old
    shared-state logic (7 issues: the adoption cleared in "inside", the fork consumed by the
    autosave in "across") and pass with the fix.
  - `anAutosaveDuringASaveAsLeavesTheOriginalAndTheCopyWithDifferentIds` (AppKit level: Save As
    to B held at its capture, an edit and an autosave, release, then a plain Save; A keeps
    `{original, nil}`, B and the engine are `{forked, original}` after every step).
  - `duplicateWritesExactlyOneFork` (runs `NSDocument.duplicate()` up to its write, records the
    operation and checks the written identity; then proves `didDuplicate` on both shapes: a Save To
    copy is not forked again, a Save copy forks once, a second call is a no-op).
  - `aDuplicateGetsItsOwnIdentity` updated to the new signature.
- `changelog.d/520-identity-saves-per-operation.md`.

No engine, FFI, CLI, manifest, schema or `app/project.yml` change.

## Recorded AppKit behaviour (hostless, macOS 27.0.1, Xcode 27.0)

- Autosave requested while a Save As writer is held after its capture: AppKit queued the
  autosave's `save(to:)` behind the Save As (`saveCallbacks` did not increase during the 200 ms
  window). The test asserts only the identity invariant, not the ordering.
- `NSDocument.duplicate()` wrote its temp copy with `.autosaveElsewhereOperation` (raw value 3),
  so the written copy keeps the original's id and `didDuplicate` forks it once.

## Verification

- `make bindings` (generated `carto_ffi.swift` contains `forkDocumentIdentity`).
- `xcodebuild … test -only-testing:BetterCartographyTests/DocumentPackageIOTests`: 33 tests passed.
- Same, with the old shared-state logic temporarily restored behind the new signatures:
  `identityStateIsPerOperation` failed with 7 issues (`** TEST FAILED **`); the fix restored.
- `make app-test`: BetterCartographyTests 127 tests in 18 suites passed, CartoAgentTests 44 tests in
  8 suites passed, `** TEST SUCCEEDED **`.
- `make app`: `** BUILD SUCCEEDED **`, no new warnings in the changed files.
- Engine gates (no engine change): `cargo fmt --all --check`, `cargo clippy --workspace
  --all-targets -- -D warnings`, `cargo test --workspace`.

## Deferred (human / native)

- AppKit's real autosave/Save As ordering in the running app (the hostless test records it but
  asserts only the invariant).
- `MapDocument.duplicate()` end to end: `super.duplicate()` fails hostless at document-controller
  registration, so only its written temp copy and the idempotent helper are covered.

## Native check

1. `make run`; File › New; File › Import Data… and pick any file from `testdata/natural-earth`.
2. Cmd-S to `A.bcarto`.
3. Import another layer and wait about 1 s, so an autosave is pending.
4. File › Save As… `B.bcarto`.
5. Import or edit once more and press Cmd-S.
6. `engine/target/debug/carto describe A.bcarto` and `… B.bcarto`: A keeps its `document_id`
   with `parent_document_id -`; B has a different `document_id` whose parent is A's.
7. File › Duplicate on B; Cmd-S the copy to `C.bcarto`; `carto describe C.bcarto` shows a third
   id whose `parent_document_id` is B's (one fork, not two).

## Contract deviations

None.
