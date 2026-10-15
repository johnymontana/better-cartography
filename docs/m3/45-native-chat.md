# #45 native collaborative chat

The owner-selected M3 Interactive Agent Preview uses the shared host-selected
capability subset in `45-interactive-scope.md`. It permits verified map inspection,
constant simple fill/stroke edits and basic layer/view edits. Full styles, labels,
data/terrain mutation, agent export/native lifecycle and model Undo/Redo are
unavailable; ordinary native Save and chronological Undo remain in their menus.
The new scope/guard integration is source-only until its required checks pass.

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
Source regressions keep another document's real coordinator lease and generation
alive through both refusals and confirm selection/files are preserved. These new
checks remain unrun until the coordinated native build window.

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

The pre-scope draft compiled against accepted CI12's frozen generated CartoEngine package
(tested merge `d035b258f6571b54daca828ed33a10fb33f92d86`, tree
`5f9444c335d87ae4d9f9d83ea25f8f506888b4ff`) and the published Runner prerequisite.
Full Xcode verification at `327ee9ca` passed **174 native tests and 382 Agent
tests** using the frozen accepted package. The final focused rerun passed **21
tests**: 13 native/presentation tests and 8 provider/history/SDK continuation
tests, including queued progress/approval after Stop and an actual paused-question
revised-goal transition. First-run harness corrections retained
the actual nonstreaming SDK stage path and filtered separate correlation records
from engine outcomes. The selected test suites actually ran; no zero-test pass is
claimed. Local-only, deployment-target and diff guards pass. The Runner directory
inventory patch is identical to the prerequisite owner's pending patch and will be
deduplicated on integration. Final invocation-guard/observer integration remains
pending. Logs: `/private/tmp/carto-45-full.log` and
`/private/tmp/carto-45-focused-7.log`.
Presentation tests cover cumulative text, separate turns, verified stale outcomes,
operation keys, duplicate document names, same-UUID invalidation, native-only
continuations, bounded rows/text and truthful incomplete-effect summaries.
Coordinator tests use real concurrent acquisitions/generations to cover exact
reference reuse and different-reference refusal. Native boundary tests use the
actual Engine/router/runner/SwiftUI hosting controller and SDK fake provider, with
isolated temporary history. They are deterministic engineering checks, not local
model or hardware qualification.

The current source-only preview integration stacks the actual #579 native host
source `88cf1b74`, #637's private scoped runner and document-wide fact checks, and
its persistence-failure binding revocation correction. The generated package was
APFS-cloned from #579 after generation stopped; all five artifact hashes match
`/private/tmp/carto-45-bindings-provenance.json`. Updated code passes Swift source
parsing and diff checks only. Updated runtime tests have **not run**; the older
174/382 baseline does not qualify the scoped stack or new async host factory.

Chat presents the actual selected-scope event, including a retained-constraint
inspection-only reason. Cached identity/incarnation checks use the engine's shared
accepted lifecycle mirror. Actual coherent `documentInfo` reads remain off-main.
New source regressions exercise concurrent native host preparation, actual
same-UUID engine/package reopen and replacement host liveness. The current source
stacks #504's captured native history receipts and async host-context producer.
Chat awaits its actual latest-selection flush before preparing a runner, propagates
publication errors and rechecks the accepted incarnation/native preparation hold
after that await. Native Undo/dirty ownership remains the shared observer's;
Chat adds no verified-event bookkeeping. The updated ABI/package and native tests
are still required before the full native chat run.
An actual Engine/router/SDK-fake regression records the first `host.selection.get`
result and checks its selected stable ID/current revision without changing either
document. It remains an unrun engineering test, not a model qualification.

The first combined #504/#45/#596 Xcode run compiled the current native source,
then exposed six assertions in the #45 fixtures. The corrected source waits for
the actual fake provider's generate trace and SDK executor turn entry while the
run is busy; it does not assume a partial fake response arrives before a delayed
turn completes. The simple-style Undo fixture explicitly establishes constant
stroke fields through the real engine setter, since imported defaults can use
SQL. Same-UUID reopen permits recorded history to reload while still rejecting
the old reader's late response and any automatic run. Wait failures now report
the actual stage, activity, error and rows. These corrections have source parsing
and diff checks only; the coordinated runtime rerun remains required. Actual
local-model streaming and Stop remain running-app acceptance checks.

Production acceptance is **pending #44/#579 invocation guards and #504 native
change-observer/Undo integration**, accepted merge CI, actual local-model native
checks and the qualification gates. No duplicate dirty/Undo bookkeeping is added
in chat's verified-event presentation. #507 owns final command-bar/keyboard/
VoiceOver bindings; #508 owns inspect/edit constraints and proposal comparison.
This PR is Part of #45 while these required receipts remain absent.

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
