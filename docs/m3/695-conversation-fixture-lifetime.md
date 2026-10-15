# #695 — conversation test fixture lifetime

## Failure and ownership

The exact-merge local CI run for #693 passed its assertions but logged SQLite
`vnode unlinked while in use` and invalidated descriptor diagnostics for owned
`CartoAgentTests-*/Conversations/*.sqlite` files and their WAL/SHM companions.
The same log includes the native `Chat45-*` fixture paths. These are temporary
fixture lifetime violations; this evidence does not establish corruption of a
user's conversation data. Product restored-history lifecycle remains #540.

`AgentRunnerTests.Harness` is a value whose first field owns the temporary
directory. Releasing that field removes its files, while other fields and the
runner's asynchronous drive, coordinator generation tracking and job relay can
still retain the store. A temporary `ConversationService` tracks stores weakly
and does not own fixture cleanup. Reopening through another service adds another
independent connection. Native Chat test defers similarly removed the directory
while the actual backend/session/runner retained a connection. Assertions passing,
receiving a terminal event, or relying on unspecified value/property destruction
order did not express the required file ownership.

## Test-only correction

A Swift Testing `TestScoping` trait installs one task-local cleanup owner for each
test invocation, including parameterized cases. The installed Xcode 27 Testing
module exposes the used `TestScoping.provideScope(for:testCase:performing:)` API.
There is no global cross-test store or runner registry.

- Temporary directories in these scopes are removed only by awaited cleanup.
- Original and reopened handles are tracked weakly, preserving existing tests'
  intended connection/deinitialization behavior. Still-live handles close before
  any owned directory is removed.
- Runner/coordinator registration is explicit. Cleanup subscribes before Stop,
  joins tracked preparation/transition/native-callback tasks, observes actual
  terminal persistence and waits for provider retirement. Existing cancellation,
  failure and late-result assertions are retained. The affected harnesses create
  private coordinators; this owner never registers or unloads the application's
  process-wide coordinator or another test's provider.
- Entered native callback gates also release in test defers so a thrown assertion
  cannot strand issued work. Joining the callback remains mandatory before close.
- Native Chat uses a test-only forwarding backend to track actual preparation and
  history tasks and the returned production runner. Closing fixture admission
  rejects subsequent reads, and held sessions are forgotten only at quiescence.
  App and package tests compile the same cleanup source.
- If settlement, cancellation checks or cleanup fail, the failure is reported and
  remaining files are retained. A body error is preserved alongside the reported
  cleanup error. A cancelled wait is never treated as proof of quiescence.

No production API or application behavior changes. No test is skipped, SQLite
errors are not suppressed, and no user history paths are inspected or removed.

## Deterministic coverage

`ConversationFixtureLifetimeTests` covers:

1. Two retained connections opened through different services close before the
   owned directory disappears; subsequent writes fail on both handles.
2. A body that throws while paused on a real SDK `ask_user` turn still cancels,
   retires the private fixture provider and closes the store, preserving the original error.
3. An issued native callback held by a latch keeps its SQLite file/connection
   usable throughout cleanup; its actual result is recorded before close.
4. Cancelled cleanup retains its usable database and directory for diagnosis;
   a later explicit uncancelled cleanup owns close and deletion.
5. Concurrent independent scopes cancel/delete only their own document fixtures,
   including leaving another scope's resident vision provider untouched.
6. A real SDK vision critique followed by a text model switch leaves both current
   providers resident; cleanup retires both actual residents before closing the
   store, without relying on the original text model reference.

The existing actual SDK/runner/Stop/partial evidence tests remain authoritative;
these scripted fixtures establish lifecycle semantics, not real-model quality,
performance, 16 GiB qualification or human acceptance.

## Validation

Source base: main `896868aa` (#693). Source-only checks completed:

- Swift frontend parsing for all CartoAgent tests and NativeAgentChatTests: pass.
- `git diff --check`: pass.

The source was later rebased without implementation changes onto main
`309747ff`; the first combined pre-PR focused run tested merge `998b0d70`, tree
`e4839f7b`, with this branch at `5f3d6886`. The preserved log is
`/tmp/m31-prepr-train03-20261015/sqlite-focused.log`.

That focused run compiled and passed all five initial lifecycle regressions,
12 native Chat tests, and the other selected actual SDK runner/finish checks.
The 54 selected package tests in three suites recorded four issues from two
failing tests: `visualCritiqueUsesTheVisionLeaseAndItsIndependentIterationBudget`
and `modelSwitchQuiescesAndStartsANewRunWithoutReplayingOldCalls`. Both failed
cleanup's `liveCoordinatorResources` assertion. The process ended with exit 65;
this run is retained as failed evidence. An initial scan found no SQLite unlink
warning, which does not establish repeated warning-free acceptance.

The cleanup owner incorrectly retained only the harness's initial text model
reference. The critique test also loaded vision; its lease was released, but the
vision weights reservation remained resident. The switch test retired the
original text provider and loaded a replacement; unloading the original reference
left the replacement's weights reservation. The correction retires all actual
resident references only on explicitly fixture-private coordinators after all
owned runners/callbacks have settled. The original lease/reservation/job assertions
remain, and cleanup additionally requires no resident models. A sixth lifecycle
regression covers an actual vision critique plus text replacement, and the
concurrent-scope regression verifies another scope's vision resident survives.

The next root-owned pre-PR run used integration merge
`3c352f0fc6cabfb49a14bde83bbc419eb38c1b2c`, tree
`79ef57b3aaa08bcd5bf0c5345b180a2c757933b1`, including the corrected branch head
`0b049fc6`. Its receipt and logs are in `/tmp/m31-prepr-native04-20261015/`.
Both focused runs passed 55 package tests in three suites and 12 native Chat
tests, with no SQLite unlink/invalidation diagnostic in either focused log.

The subsequent full bundle passed 221 native tests in 32 suites but failed the
468-test package run in 75 suites with six issues. Three were newly merged
`AgentContinuationTests` cases which called the shared runner harness without
opting into `ConversationFixtureLifetime`. The other three were stale export-tool
expectations owned by #506; this branch does not edit those assertions. The full
run ended with exit 65, so the receipt remains failed.

That full log also preserved one SQLite unlink diagnostic at line 1348 for the
owned `native-conversations/*.sqlite-shm` fixture in
`HeadlessRuntimeTests.productionRuntimeAndNativeRouterProduceTheSameActualEdit`.
The native equivalence side created its own service/store/runner without scoped
registration. Its passing assertions and terminal event did not own the
connection through directory cleanup. This follow-up adds both missing suite
traits and explicitly registers the actual native store, runner and private
coordinator.

The headless runtime intentionally owns its store privately. Its existing `done`
path checks actual physical settlement before publication. The test now joins
the runtime task on every cleanup path and uses a throwing async quiescence hook:
require the actual no-in-flight/no-unknown completion and release of the weak
runtime owner, then retire the private headless coordinator and require empty
resources before any files are removed. Failed setup/settlement retains files;
no substitute reopened connection or production close API is introduced.

A source audit confirms all 19 conversation factory/shared-harness caller files
opt into the lifetime trait. Parsing and diff checks pass for this follow-up;
its repeated focused/full-bundle runtime validation and exact current-main local
CI remain pending. The successful focused runs do not waive the failed full
receipt or establish full-agent/model/hardware acceptance.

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
[695-prepr09.json](695-prepr09.json). This is a combined pre-PR receipt,
not the mandatory exact-current-main full local CI: benchmark budgets, interleaved
scene regression, CLI and actual-process gates remain required before merge.
The evidence-only commit following this run changes no executable source.
Full native Chat activation, actual model/corpus/16 GB and human gates remain
separate; no such qualification is claimed here.
