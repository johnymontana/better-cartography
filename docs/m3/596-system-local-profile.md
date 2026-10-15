# Selectable system-local model profile

The shipped catalog previously contained only the MLX pair. The first-run system
button recorded setup.system without selecting a profile; the runner consequently
kept the MLX default candidate. Add an explicit text-only apple-system-local profile
and select it through the existing ModelManagement/ProfileStore path before recording
setup success. No weights, download, fallback, recommendation or qualified-default
claim is added. The pair's pinned files/default candidate remain unchanged.

The actual adapter maps each OS availability prerequisite to profile selectability.
The first-run system button and profile picker use that same catalog record. Duplicate
system buttons are removed; other first-run/profile choices wait while the explicit
system selection is being persisted. Missing catalog/failed selection leaves setup
unanswered and reports the actual failure, rather than claiming a selected model.

Each explicit profile, system or no-model choice advances a main-actor generation.
Older installations may finish but cannot select their profile or record setup after
a newer choice. An already issued profile write is allowed to settle; the newest
choice waits for it before writing and recording its own result. Older refresh
responses cannot overwrite the current choice. Independent source review found and
then confirmed the correction of the stale-install/profile-write race.

Integration review also found that the Models controller previously changed only the
ProfileStore, leaving an existing Chat's engine control admitted. Actual native profile
selection and deletion now acquire the shared app preparation hold, Stop every open
Chat through its cached document mirror, and wait for real model-management completion
before releasing their exact hold. Maps remain open. The window explains that model
changes stop active replies. This uses the existing core admission boundary; the UI
hold grants no invocation authority.

Draft native tests extend the serialized Chat suite and use the actual Models
controller, ModelManagement/ProfileStore, Runner and production Engine binding. An
explicit SDK fake holds the old reply; both successful System selection and a real
unknown-profile failure must revoke the minted binding, reject a later otherwise
allowed opacity call, preserve the map and release the hold. They remain unexecuted
until the integration build window. They do not claim an entered-Rust-apply hook or
actual-model inference. The fixture backend keeps its document weak to avoid retaining
the document/engine through a presentation cycle.

Validation so far: offline catalog regeneration/check, Swift frontend parsing and
diff checks pass. A lightweight Foundation/Observation Swift package compiled the
actual `ModelManagerModel.swift` and its actual tests (only a testable import was
added): all 21 tests passed with no warnings. Gated tests cover an older waiting
installation followed by System or None, and an already issued older profile write
followed by System. The local harness receipt records source/test SHA-256 values at
`/private/tmp/bcarto-596-native-model-state/source-receipt.json`; its final log is
`/tmp/bcarto-596-model-state-final.log`.
The rerun after transition wording changes failed one old inactive-model deletion
wording assertion; its log is `/tmp/bcarto-596-model-state-transition.log`. This draft
initially recorded that rerun as passing before its exit status was inspected; that
claim is corrected here. The assertion now reflects the actual preserved history and
stopped reply behavior. The corrected rerun passed all 21 tests with exit 0; its log is
`/tmp/bcarto-596-model-state-transition-corrected.log`. Controller/helper/native tests are
separate pending checks, not part of the lightweight result.

The skip-model status now describes continued map editing without asserting that
no weights exist: a previously issued installation can still finish. The actual
21-test lightweight suite passed again with exit 0 after this wording correction
(`/tmp/bcarto-596-model-state-neutral-skip-permitted.log`). Its first sandboxed
attempt could not write the Swift compiler cache and did not run tests; that log
is retained at `/tmp/bcarto-596-model-state-neutral-skip.log`. The permitted rerun
used normal Swift cache access. Full native validation remains pending.

Additional tests cover real catalog/profile persistence without installing weights
and the actual native catalog/availability mapping, but their full CartoAgent/native
execution remains pending. Full actual bindings/Swift/Xcode/local CI and running-app
model selection remain pending. The lightweight backend tests do not establish
actual-model inference or M3 preview acceptance.

Native steps after integration: launch Better Cartography with its existing identity;
open Better Cartography > Models; select Apple's on-device model in Profile (or the
first-run choice if shown). Verify it is selected and needs no MLX installation. Open
an owned map's Chat, send a read-only request, then a simple stroke edit; record actual
SDK/model/build/hardware and verify the visible engine result, Undo and Save/reopen.
If the OS model is unavailable, its prerequisite remains visible and the runner must
refuse; explicitly select a verified local MLX profile instead. No automatic switch.

Formal hardware/model/corpus qualification remains M3.1 #509/#511. Actual 16 GB
qualification is unmet. This change is required by M3 preview #670; it does not change
the name Better Cartography or bundle com.bettercartography.app.
