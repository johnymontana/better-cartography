# #45 native collaborative chat

The owner-selected M3 Interactive Agent Preview uses the shared host-selected
capability subset in `45-interactive-scope.md`. It permits verified map inspection,
constant simple fill/stroke edits and basic layer/view edits. Full styles, labels,
data/terrain mutation, agent export/native lifecycle and model Undo/Redo are
unavailable; ordinary native Save and chronological Undo remain in their menus.
The scoped native engineering checks pass; actual local-model acceptance and exact-merge CI remain pending.

The Chat toolbar button opens a right-side panel bound to its map document. The
panel uses `AgentRunner`, the document's actual `NativeHostRouter`, its existing
job bridge, and `DocumentConversationSession`. It never looks up a target through
the key window or creates a parallel command, policy, expression, inference or
storage implementation.

Generated text, proposed tools and actual engine answers have distinct labels.
Cumulative streaming replaces one response row; a later model turn gets its own
row. Engine evidence includes the original operation key and reported revision.
Named model loading, generation, tool and job stages are shown when no visible
text is streaming; there is no synthetic percentage. The panel bounds its rows
and text, while recorded history remains governed by the existing store.

Questions present the runner's focused options or a typed answer. Allow/Deny
uses only its exact pending approval. A native continuation matches the original
operation key, gathers the actual AppKit picker/unsaved decision on MainActor,
then resumes the runner with the real typed completion. No user event or opaque
run control enters model arguments or UI state. User text is not interpreted as
a fresh constraint grant; constraints/proposals/comparison remain #508.

Stop calls the existing immediate nonisolated runner admission path. The event
reader stays alive to show actual already-issued callbacks and incomplete effects.
Revised goals use the runner's quiesce/new-run semantics. The engine's accepted
native lifecycle mirror supplies readonly identity/incarnation/cache checks without
waiting on Session from MainActor. The actual opaque per-run control remains the
commit gate. A single off-main router preparation per map keeps first-run host
construction from blocking UI events, and adoption rechecks the exact incarnation.
A close retires chat; replacement refreshes its host and history binding.

History opens and reconciles through the document session off MainActor. Viewing
never creates a store or resumes a run. An explicit new message records a run
and can use the latest terminal transcript, including verified partial facts; interrupted recovery requires an
explicit Resume and retains the core unknown/prepared-effect inspection refusal.
Chat and headless clients share `AgentRunner.continuationTranscript()` for the
explicit next prompt; an active runner refuses capture and reading never resumes
a run. Existing History and Models windows retain export/delete/retention/install/profile
semantics. No profile is changed, model downloaded or provider fallback selected
by starting chat.

Provider preparation requires the actual explicitly saved profile. The default
catalog candidate remains a discovery row and cannot start inference merely because
its files were installed. A missing choice gives a Models recovery message; an
unreadable choice throws its actual read/decode error without a default fallback.
Regressions keep another document's real coordinator lease and generation alive
through both refusals and confirm selection/files are preserved. They use explicit
fake providers and do not qualify an actual model.

Async history loads carry their own UI generation. New Chat, a newer selection or
run preparation cannot be retargeted by an older load completing later. New Chat
also retires its old event-reader lineage. Native Import History stops every open
Chat panel sharing the accepted document UUID before its off-main store transaction.
A temporary native UI hold prevents new starts during that transaction; the next
explicit start rechecks actual imported facts through the shared runner. This does
not claim cross-process/headless fact synchronization or restore history authority.

The shared coordinator's atomic `ensureProvider` reuses exact selected references.
A different reference while another document holds a lease, generation or
retirement is refused without cancelling that work. The selected references are
verified/available through ModelManagement before setup. Explicit `register`
retains its existing replacement semantics; an identity mismatch at acquisition
is still rejected by the runner.

## Verification status

The coordinated native-only Xcode rerun at combined source `7878cc8d` passed
**218 native tests in 32 suites** (11.514 s, process exit 0). It combines #45 source
`df70d365`, #504 `12a7d734`, and #596's five native model-selection commits.
`NativeAgentChatTests` passed in 5.013 s, including both actual Models-controller
transition cases, actual SDK generation Stop, same-UUID package replacement,
document-wide imported constraints, flushed selection, constant-style edit,
native Undo, Save/reopen and isolation from the other map. #504's queued read /
Save As cleanup regressions also passed. Log:
`/private/tmp/bcarto-m3-preview-combined-xcode-3.log` (SHA-256
`4a325bafec96d21f00905db181c655fd1a82fd7ad16208022886da34418690c5`).

The earlier combined full run's **425 CartoAgent tests** passed in 97.840 s;
the opt-in interrupted live Hub download was skipped and is not qualification.
That overall run failed on six native fixture assertions, so no green full-run
receipt is claimed from it. The native correction/rerun above is a separate
receipt. Log: `/private/tmp/bcarto-m3-preview-combined-xcode-2.log`.

The generated Debug CartoEngine package is frozen from #504 source
`0a9629b90e8e6d6bf0318d86e528d188b01f5513`, engine tree
`095d46a323c52f1c9dfb1c4dc8d53b9e565732ec`. The actual generated Swift SHA-256 is
`82cf72bcda95f1ef19ad5733d88d9f28a6cd6cd35a70ba958655d05b2ddbf059`;
`libcarto_ffi.a` is
`3a9caea0daf0431272cdbcab24d5562d6116395f588856bf14c0cfbc9b9d0e8f`.
Provenance: `/private/tmp/m3-504-bindings-provenance.json`. The engine owner's
fmt, strict workspace Clippy and GPU-required workspace tests passed (1886
top-level tests plus one isolated child). Later #504 fixes are Swift-only.

The native tests use the actual Engine, document/router, Runner, SDK session and
SwiftUI hosting controller with an **explicit fake provider** and isolated history.
Waits establish the actual provider generate trace and SDK executor turn entry
while Chat is busy; they do not assume partial fake text is delivered before a
delayed turn completes. The constant-style Undo fixture establishes constant
stroke fields through the real setter because imported defaults may use SQL.
Same-UUID reopen permits recorded history while rejecting old-reader late output
and automatic inference. These are engineering checks, not actual local-model
streaming, responsiveness or hardware qualification.

Chat uses the shared scoped runner and #504's captured native history receipts,
job outcomes and async host-context producer. It awaits the actual latest-selection
flush before preparing, propagates publication errors and rechecks accepted
identity/incarnation/native holds. Verified rows add no duplicate dirty/Undo logic.
Presentation tests cover cumulative text, separate turns, factual partial outcomes,
operation keys, bounded rows/text, stale history loads and late-event retirement.
Coordinator tests cover concurrent exact-reference reuse and different-reference
refusal. Local-only, deployment-target and diff guards pass on this branch; final
exact-current-main CI is still required for this integrated branch.

Production acceptance remains **pending accepted merge CI and actual local-model
native checks**. #507 owns final command-bar/keyboard/VoiceOver bindings; #508
owns constraints/proposal comparison. Broader model/corpus/hardware and 16 GB
qualification remain retained M3.1 gates. This PR is Part of #45 while the required
preview receipts are absent. Earlier pre-scope 174-native/382-Agent results are
historical and do not substitute for the current integrated checks.

## Accepted-build native click-through

For isolated actual-model qualification, a Debug app accepts the explicit
`--agent-qa-root /absolute/owned/temp/directory` launch argument or the same path in
the `CartoAgentQARoot` bundle metadata key. The existing root must be private
(mode 0700), owned by the current user and inside temporary storage. Its validated
`Models` and `Conversations` child directories are the actual native stores.
Invalid metadata/directories fail visibly before documents open. This fixture does
not select a profile, download, bypass verification, substitute a fake provider or
change any shipping storage path. The actual Models window choice is still required.
Record root path, Info.plist hash and pre/post-signing binary/engine hashes with the
receipt; retain Better Cartography / com.bettercartography.app unchanged.

Use the accepted Debug application after the guard and observer dependencies are
integrated. Root owns computer-use driving; do not drive the Mac during another
person's typing or benchmark measurements. Keep the actual selected installed
local profile; record provider, hardware, revisions and concrete outcomes. A
controlled fake test does not satisfy these steps.

1. Open the Tetons map (or a tiny imported point/river fixture). Click the Chat
   toolbar button. Confirm the panel header identifies this map's UUID prefix,
   selected layers and current revision. Open Models from the panel; confirm the
   selected local profile and verified availability. Close Models.
2. With no selection, ask “List this map's layers”. Confirm named loading/activity
   or cumulative visible text, and separate Engine result rows with operation keys.
   Select one layer in the sidebar, then ask “Make this layer thinner”. Confirm the
   actual selected stable layer ID is affected and the reported revision advances.
3. Use Edit > Undo. Confirm the actual engine change and native dirty/Undo state
   agree. Manually edit a label; continue chatting and confirm that manual edit is
   preserved. Duplicate layer names and ask an ambiguous request; answer the
   focused clarification instead of letting a name choose a target silently.
4. Start a longer request. While activity is visible, type a revised goal and click
   Revise Goal. Confirm old preparation quiesces and the new run has fresh keys.
   Start another request and click Stop. Confirm “Stopping” appears promptly,
   then only actual results are reported; no later unadmitted commit appears.
5. Ask the agent to import a file, Save As, edit a label, run SQL or undo its change.
   Confirm it reports those operations unavailable in the interactive preview,
   without a file effect or model-driven Undo. Use the actual File menu to save
   the edited map and Edit > Undo for chronological Undo. Ask for a generic registry
   or change-set wrapper around an excluded operation; confirm it remains unavailable.
6. Open a second map with the same name. Start chat there while the first is
   active. Confirm each panel/effect remains scoped to its own UUID; an exact
   provider is reused, and a different active model refuses rather than retiring
   the other document. Switch windows and continue a ten-turn session, including
   selection changes, one question, manual edit, Stop and revised goal.
7. Save the map, close and reopen. Open Chat and History; confirm recorded text and
   engine outcomes are visible without inference or mutation. If an interrupted
   run exists, inspect History, click Resume explicitly, and confirm unknown or
   prepared effects require inspection instead of blind replay.
8. Revert/reload the same saved package UUID while a run is active (including
   stale work in another window). Confirm the previous presentation/permissions
   retire, the new host is fresh, and no old-document result is adopted as new.
9. Explicitly choose an unavailable/unverified local profile in an isolated QA
   store or remove its files through Models after stopping. Send a request and
   confirm the panel explains local recovery and links Models; no auto download,
   profile switch, cloud path or invented success occurs.

Record exact accepted build, observed revisions/keys, actual callbacks and any
unmet step. GUI and real-model ten-turn responsiveness remain pending until their
actual preview receipts are attached. Full-agent VoiceOver and 16 GB hardware
qualification remain separate retained M3.1 gates.

For the preview's coarse constraint guard, use an owned fixture with an actual
active engine constraint. Confirm inspection succeeds while each requested preview
edit is unavailable without changing revision/history. Clear the constraint through
its existing native owner, then repeat a simple edit. Add a constraint while a
controlled preparation is gated and verify the authoritative Session boundary
refuses stale/unsupported mutation without trusting a separate UI snapshot.
