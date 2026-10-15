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
5. Concurrent independent scopes cancel/delete only their own document fixtures.

The existing actual SDK/runner/Stop/partial evidence tests remain authoritative;
these scripted fixtures establish lifecycle semantics, not real-model quality,
performance, 16 GiB qualification or human acceptance.

## Validation

Source base: main `896868aa` (#693). Source-only checks completed:

- Swift frontend parsing for all CartoAgent tests and NativeAgentChatTests: pass.
- `git diff --check`: pass.

Focused repeated Xcode suites, the full hostless app/package test bundle and
exact current-main local CI are pending the shared build window. No claim of
runtime completion is made until those results are recorded here.
