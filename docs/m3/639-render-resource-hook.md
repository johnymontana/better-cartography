# #639 — production terrain and preview resource admission

## Contract

`installProcessNativeResources(admission:)` is host-only and installed once in app startup before any engine or Metal renderer. CLI callers that omit it keep the existing native terrain budget behavior. The installed source retains the selected process coordinator. Replacement and late installation are errors.

The synchronous `NativeResourceAdmission` callbacks are `reserve(request:)`, `release(leaseId:)`, `capacityEpoch(scopeId:)`, and `setCapacityObserver(observer:)`. They may run on allocation, worker, cache teardown, or GPU completion threads. They use bounded Mutex state, never await an actor, perform I/O, enter an engine, change the selected profile/quality, or synchronously wake a controller. Opaque grants remain owned by the native RAII reservation through the last allocation/cache/image/GPU owner. Logical cancellation does not release physical reservations.

The coordinator uses the same atomic reservation store for model weights (including provisional weights before asynchronous loading), KV and native terrain/preview guards. Failed loads unload before releasing their provisional reservation. Existing native terrain and submission bounds remain additional. Byte declarations cover known owned allocations and explicit GPU/cache allowance coefficients; they are not measured process/driver RSS or qualification on 16 GB hardware.

Native context IDs are issued by Rust and never accepted from capability/tool arguments. Scope zero is reserved for host profile/model/KV/pressure/thermal input. A bounded ledger retains the last two recoveries from distinct scopes; `capacityEpoch(scopeId:)` ignores the failed work's own cleanup but preserves external recovery racing failure publication. The host coalesces capacity callbacks on a dedicated dispatch queue. Native guards are recorded in bounded snapshots rather than per-allocation event payloads; the canvas capacity stream retains only the newest wake. The native fan-out retains weak live controllers only. A host-only newest-frame refusal receipt drives vector-preview retry and is invalidated by a newer canvas request or session replacement. No new model-callable authority or capability is exposed.

Refusal preserves the current terrain tier and last visible canvas frame and reports local recovery. A blocked terrain request does not retry until external capacity changes or its inputs change. The #592 one-second render-only export/import hold remains in shared job admission; this hook neither cancels the visible render nor adds another scheduling policy.

## Regression coverage

Private injected budgets avoid global test contamination. Tests cover retained output after logical cancellation, native/host refusal rollback, additional native hard bounds, cancellation while the host callback is blocked, weak listener fan-out outside locks, actual stalled scheduler work after document close, and capacity recovery before refusal publication without own-cleanup redraw loops.

Swift tests cover concurrent weights/KV/native reservation races, the bounded metadata limit, distinct-scope A/B/A recovery, pressure/thermal priority, and provisional weights while a provider load is suspended/fails. FFI process-isolated tests exercise once-before-runtime installation, actual Metal canvas refusal/recovery, retained last-frame pixels and stale/newest/session receipt invalidation. Submission tests prove host ownership transfers to native completion.

## Validation status

Engineering checks passed on the final resource-hook source, then the branch was rebased onto #642 `20a0f304d86d5464dad779ede85984829f2f433b`; that rebase adds only the prerequisite's evidence receipt.

- `cargo fmt --all --check`, strict workspace/all-targets Clippy, local-only/deployment guards and diff checks pass.
- `CARGO_INCREMENTAL=0 CARTO_REQUIRE_GPU=1 cargo test --workspace`: 1,737 passed, zero failed, eight intentionally ignored (aggregated output includes the process-isolated Metal child). Both capability coverage scanners pass. The private terrain regressions pass 5/5, all real controller regressions pass, and the actual Metal refusal/recovery verifies retained pixels and queue/GPU teardown. Fetched-data tests retain the repository's documented skip behavior when input is absent.
- Fresh debug UniFFI bindings/XCFramework generated and embedded terrain kernel verified. Full `xcodebuild test`: 158 native tests and 333 agent tests pass, including two banner tests, eight native-resource coordination tests and three Debug fixture-loader tests.
- Negative control restoring release-before-unload ran the actual eight-test suite and failed exactly two assertions in `suspendedPhysicalUnloadRetainsWeightsAgainstNativeAndKVRequests`: weights were released early and a preview was incorrectly admitted. The reviewed safe order was restored (verified identical) and the same eight tests passed.
- Root's independent reading review found no remaining must-fix after the physical-unload, vector-cache, bounded-capacity-stream and visible typed-recovery fixes.

Hardware: Apple M3 Max, Mac15,8, 64 GiB RAM, macOS 27.0.1. Native callbacks/GPU paths are exercised; arbitration tests use controlled providers/inputs and declared budgets, not actual model/hardware qualification.

Exact integration local CI and accepted-build GUI checks remain pending. The CUA server currently times out on launch; no running-app receipt is claimed. #325 and #509 parent qualification gates remain open; no actual 16 GB measurement is claimed.

## Isolated Debug QA profiles

The Debug-only loader accepts `-AgentResourceProfileFixture <absolute temporary JSON>` or the cloned bundle's `CartoResourceProfileFixture` Info.plist string. Both use `ResourceProfileStore` and the production coordinator/native hook. It reads no alternate policy and writes no user store/preferences. Missing, malformed, oversized, non-temporary or invalid profile input fails explicitly at startup. Release builds omit this fixture path.

Verified exported files are `/private/tmp/bcarto-639-qa/refused.json` (128 MiB minus one byte, no model/KV allowance) and `/private/tmp/bcarto-639-qa/recovered.json` (normal higher profile). The explicit export ran three actual test cases and verified both files. Xcode forwards this test input using `TEST_RUNNER_CARTO_NATIVE_RESOURCE_PROFILE_FIXTURES=/private/tmp/bcarto-639-qa` with the `DebugResourceProfileFixtureTests` suite; normal tests export nothing.

For CUA, clone the accepted **Debug** bundle under `/private/tmp`, put `CartoResourceProfileFixture` in that clone's Info.plist pointing to the refused file, re-sign the clone ad hoc after editing metadata, and leave the original bundle unchanged. Open a copy of `/private/tmp/bcarto-style603-fixture.bcarto`; the first cache reservation exceeds the test budget, so the real host hook must show **Preview paused** with the local reason and **Retry Preview**. Click the button once; it remains refused without changing selected profiles/quality or continuously redrawing. Quit the clone, point its metadata at the recovered file (re-sign), reopen the same fixture, and confirm normal canvas drawing with no refusal banner. This restart checks normal startup/clear behavior; in-process capacity recovery and retained pixels are separately proved by the real Metal regression. A malformed fixture must show the explicit startup error instead of silently using the user profile. None of these steps qualifies a 16 GB machine.

## Native verification steps for the accepted integration build

1. Launch the accepted bundle with the normal selected profile. Open the small terrain fixture and a vector map in separate documents.
2. Pan/zoom and change the explicit terrain quality tier, repeatedly replace preview requests, then close one document while rendering. Confirm the other document remains responsive, the selected tier remains unchanged and cancellation responds immediately.
3. On the vector-only map, confirm a typed refusal shows the **Preview paused** banner with the local reason and **Retry Preview** button; it must preserve the previous pixels and show no debug IDs. A successful retry or session replacement clears the banner. With the local coordinator probe/test input, retain a known model/KV reservation that exhausts the declared budget. Request a terrain/preview frame; confirm local refusal/status and preservation of the last visible pixels, with no continuous redraw loop.
4. Release that reservation or restore normal pressure/thermal state. Confirm one capacity recovery wakes the live document, rendering resumes and obsolete/closed documents are not revived.
5. Under warning pressure or serious thermal state, keep visible rendering active and start two exports/imports. Confirm the oldest leaves its render-only hold after at most one second; exports/imports remain serialized and the visible canvas is neither cancelled nor silently degraded.
6. Record the exact accepted tree, bundle path, named hardware/profile and limitations. Real 16 GB qualification is separate under #509.
