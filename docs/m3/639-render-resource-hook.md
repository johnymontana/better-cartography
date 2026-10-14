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

In progress. Initial private terrain regressions pass (5/5). Full Rust, generated bindings, Swift/native suites, independent review, exact integration local CI and accepted-build GUI checks remain pending. No 16 GB measurement is claimed; #509 remains the qualification gate.

## Native verification steps for the accepted integration build

1. Launch the accepted bundle with the normal selected profile. Open the small terrain fixture and a vector map in separate documents.
2. Pan/zoom and change the explicit terrain quality tier, repeatedly replace preview requests, then close one document while rendering. Confirm the other document remains responsive, the selected tier remains unchanged and cancellation responds immediately.
3. On the vector-only map, confirm a typed refusal shows the **Preview paused** banner with the local reason and **Retry Preview** button; it must preserve the previous pixels and show no debug IDs. A successful retry or session replacement clears the banner. With the local coordinator probe/test input, retain a known model/KV reservation that exhausts the declared budget. Request a terrain/preview frame; confirm local refusal/status and preservation of the last visible pixels, with no continuous redraw loop.
4. Release that reservation or restore normal pressure/thermal state. Confirm one capacity recovery wakes the live document, rendering resumes and obsolete/closed documents are not revived.
5. Under warning pressure or serious thermal state, keep visible rendering active and start two exports/imports. Confirm the oldest leaves its render-only hold after at most one second; exports/imports remain serialized and the visible canvas is neither cancelled nor silently degraded.
6. Record the exact accepted tree, bundle path, named hardware/profile and limitations. Real 16 GB qualification is separate under #509.
