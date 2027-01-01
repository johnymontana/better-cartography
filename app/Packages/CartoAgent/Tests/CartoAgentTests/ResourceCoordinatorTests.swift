// Better Cartography — proprietary, see app/LICENSE.
import CartoEngine
import Foundation
import Testing
@testable import CartoAgent
@testable import class CartoResources.SystemMemoryPressureSource

/// The resource coordinator's policy (#325), driven by scripted providers, a fake
/// pressure source and a fake job registry. Nothing here measures: latency targets and
/// budgets are stored data (#509 measures them on named hardware).
struct ResourceCoordinatorTests {
    // MARK: - Models

    @Test func sixteenGBSerializesTextAndVisionWithVisibleReload() async throws {
        let coordinator = ResourceCoordinator(profile: Coordination.sixteenGB, pressure: FakeMemoryPressureSource(), thermal: FakeThermalStateSource())
        let recorder = EventRecorder(coordinator)
        let text = ScriptedProvider(role: .text)
        let vision = ScriptedProvider(role: .vision)
        await coordinator.register(text, role: .text)
        await coordinator.register(vision, role: .vision)

        let first = try await coordinator.acquireModel(role: .text, priority: .userRequest)
        await coordinator.release(first)
        let second = try await coordinator.acquireModel(role: .vision, priority: .userRequest)
        await coordinator.release(second)

        #expect(await recorder.wait { $0.contains { $0.isLoaded(.vision) } })
        let events = recorder.events
        let evicted = try #require(events.firstIndex(of: .modelEvicted(.text, reason: .serializedForRole(.vision))))
        let visionLoading = try #require(events.firstIndex { $0.isLoading(.vision) })
        let visionLoaded = try #require(events.firstIndex { $0.isLoaded(.vision) })
        let textLoaded = try #require(events.firstIndex { $0.isLoaded(.text) })
        #expect(textLoaded < evicted && evicted < visionLoading && visionLoading < visionLoaded)
        #expect(text.loads == 1 && text.unloads == 1 && !text.isLoaded)
        #expect(vision.loads == 1 && vision.unloads == 0 && vision.isLoaded)
        let snapshot = await coordinator.snapshot()
        #expect(Array(snapshot.residentModels.keys) == [.vision])
        #expect(snapshot.reservations.map(\.request.kind) == [.modelWeights(.vision)])
        #expect(snapshot.leases.isEmpty)

        // Back to text: the same serialization the other way.
        let third = try await coordinator.acquireModel(role: .text, priority: .userRequest)
        #expect(third.role == .text)
        #expect(await recorder.wait { $0.contains(.modelEvicted(.vision, reason: .serializedForRole(.text))) })
        #expect(text.loads == 2 && vision.unloads == 1)
    }

    @Test func higherProfileKeepsTextAndVisionResident() async throws {
        let coordinator = ResourceCoordinator(profile: Coordination.higher, pressure: FakeMemoryPressureSource(), thermal: FakeThermalStateSource())
        let recorder = EventRecorder(coordinator)
        let text = ScriptedProvider(role: .text)
        let vision = ScriptedProvider(role: .vision)
        await coordinator.register(text, role: .text)
        await coordinator.register(vision, role: .vision)
        for role in [ModelRole.text, .vision, .text, .vision] {
            let lease = try await coordinator.acquireModel(role: role, priority: .userRequest)
            await coordinator.release(lease)
        }
        let snapshot = await coordinator.snapshot()
        #expect(Set(snapshot.residentModels.keys) == [.text, .vision])
        #expect(text.loads == 1 && vision.loads == 1 && text.unloads == 0 && vision.unloads == 0)
        #expect(!recorder.events.contains { if case .modelEvicted = $0 { true } else { false } })
        #expect(snapshot.declaredBytes == 2 << 30)
    }

    @Test func aResidentModelIsLeasedWithoutReloading() async throws {
        let coordinator = ResourceCoordinator(profile: Coordination.sixteenGB, pressure: FakeMemoryPressureSource(), thermal: FakeThermalStateSource())
        let text = ScriptedProvider(role: .text)
        await coordinator.register(text, role: .text)
        let a = try await coordinator.acquireModel(role: .text, priority: .background)
        let b = try await coordinator.acquireModel(role: .text, priority: .userRequest)
        #expect(a.id != b.id && text.loads == 1)
        #expect(await coordinator.snapshot().leases.count == 2)
    }

    @Test func evictionCancelsBackgroundGenerationFirst() async throws {
        let coordinator = ResourceCoordinator(profile: Coordination.sixteenGB, pressure: FakeMemoryPressureSource(), thermal: FakeThermalStateSource())
        let recorder = EventRecorder(coordinator)
        let text = ScriptedProvider(role: .text)
        let vision = ScriptedProvider(role: .vision)
        await coordinator.register(text, role: .text)
        await coordinator.register(vision, role: .vision)

        let background = try await coordinator.acquireModel(role: .text, priority: .background)
        let handle = try await coordinator.generate(Coordination.request(), lease: background)
        #expect(await Coordination.eventually { text.active == 1 })

        let lease = try await coordinator.acquireModel(role: .vision, priority: .userRequest)
        #expect(lease.role == .vision)
        await #expect(throws: CancellationError.self) { try await handle.result() }
        #expect(await recorder.wait { $0.contains(.modelEvicted(.text, reason: .serializedForRole(.vision))) })
        let events = recorder.events
        let cancelled = try #require(events.firstIndex(of: .generationCancelled(handle.id, reason: .serializedForRole(.vision))))
        let evicted = try #require(events.firstIndex(of: .modelEvicted(.text, reason: .serializedForRole(.vision))))
        #expect(cancelled < evicted)
        #expect(text.unloadsWhileGenerating == 0 && text.unloads == 1)
        // The background lease was revoked with its model.
        await #expect(throws: ResourceRefusal.self) { try await coordinator.generate(Coordination.request(), lease: background) }
    }

    @Test func aUserRequestGenerationIsNeverEvictedByAnEqualPriorityRequest() async throws {
        let coordinator = ResourceCoordinator(profile: Coordination.sixteenGB, pressure: FakeMemoryPressureSource(), thermal: FakeThermalStateSource())
        let text = ScriptedProvider(role: .text)
        let vision = ScriptedProvider(role: .vision)
        await coordinator.register(text, role: .text)
        await coordinator.register(vision, role: .vision)

        let lease = try await coordinator.acquireModel(role: .text, priority: .userRequest)
        let handle = try await coordinator.generate(Coordination.request(), lease: lease)

        // The lease is held: refused at once with local choices; nothing changed.
        let refusal = await #expect(throws: ResourceRefusal.self) {
            try await coordinator.acquireModel(role: .vision, priority: .userRequest)
        }
        #expect(refusal?.reason == .busy(holder: .userRequest, role: .text))
        #expect(refusal?.choices.contains(.waitForGeneration(handle.id)) == true)
        #expect(refusal?.choices.contains(.unloadModel(.text)) == true)
        #expect(!handle.isFinished && text.unloads == 0 && vision.loads == 0)

        // The lease is released but the generation still runs at userRequest: it cannot be
        // cancelled for an equal-priority request, so the request is refused again at once.
        await coordinator.release(lease)
        let again = await #expect(throws: ResourceRefusal.self) {
            try await coordinator.acquireModel(role: .vision, priority: .userRequest)
        }
        #expect(again?.reason == .busy(holder: .userRequest, role: .text))
        #expect(!handle.isFinished && text.unloads == 0 && vision.loads == 0)

        // Waiting for it is the user's choice.
        let choice = RecoveryChoice.waitForGeneration(handle.id)
        let waiting = Task { try await coordinator.resolve(try #require(again), choice: choice) }
        try await Task.sleep(for: .milliseconds(50))
        text.finish(handle)
        try await waiting.value
        _ = try await handle.result()
        let visionLease = try await coordinator.acquireModel(role: .vision, priority: .userRequest)
        #expect(visionLease.role == .vision && text.unloadsWhileGenerating == 0)
    }

    @Test func visibleUIOutranksAUserRequestLease() async throws {
        let coordinator = ResourceCoordinator(profile: Coordination.sixteenGB, pressure: FakeMemoryPressureSource(), thermal: FakeThermalStateSource())
        let text = ScriptedProvider(role: .text)
        let vision = ScriptedProvider(role: .vision)
        await coordinator.register(text, role: .text)
        await coordinator.register(vision, role: .vision)
        let lease = try await coordinator.acquireModel(role: .text, priority: .userRequest)
        #expect(lease.role == .text)
        let ui = try await coordinator.acquireModel(role: .vision, priority: .visibleUI)
        #expect(ui.role == .vision && text.unloads == 1)
    }

    @Test func unloadForRemovalCancelsAndEndsGenerationsFirst() async throws {
        let coordinator = ResourceCoordinator(profile: Coordination.higher, pressure: FakeMemoryPressureSource(), thermal: FakeThermalStateSource())
        let recorder = EventRecorder(coordinator)
        let text = ScriptedProvider(role: .text)
        await coordinator.register(text, role: .text)
        let lease = try await coordinator.acquireModel(role: .text, priority: .userRequest)
        let handle = try await coordinator.generate(Coordination.request(), lease: lease)
        await coordinator.unload(reference: ModelReference(kind: .mlx, repo: "test/text", revision: "abc"))
        #expect(handle.isFinished)
        #expect(text.unloads == 1 && text.unloadsWhileGenerating == 0)
        #expect(await recorder.wait { $0.contains(.generationCancelled(handle.id, reason: .removed)) })
        #expect(await recorder.wait { $0.contains(.modelEvicted(.text, reason: .removed)) })
        #expect(await coordinator.snapshot().reservations.isEmpty)
        // Another model's reference unloads nothing.
        await coordinator.unload(reference: ModelReference(kind: .mlx, repo: "test/other"))
        #expect(text.unloads == 1)
    }

    @Test func registeringAnotherProviderUnloadsThePreviousOne() async throws {
        let coordinator = ResourceCoordinator(profile: Coordination.higher, pressure: FakeMemoryPressureSource(), thermal: FakeThermalStateSource())
        let recorder = EventRecorder(coordinator)
        let old = ScriptedProvider(role: .text, repo: "test/old")
        let new = ScriptedProvider(role: .text, repo: "test/new")
        await coordinator.register(old, role: .text)
        let lease = try await coordinator.acquireModel(role: .text, priority: .userRequest)
        await coordinator.register(new, role: .text)
        #expect(old.unloads == 1)
        #expect(await recorder.wait { $0.contains(.modelEvicted(.text, reason: .profileChanged)) })
        await #expect(throws: ResourceRefusal.self) { try await coordinator.generate(Coordination.request(), lease: lease) }
        let next = try await coordinator.acquireModel(role: .text, priority: .userRequest)
        #expect(next.identity.reference.repo == "test/new" && new.loads == 1)
    }

    @Test func aFailedLoadIsRefusedWithLocalChoicesOnly() async throws {
        let coordinator = ResourceCoordinator(profile: Coordination.sixteenGB, pressure: FakeMemoryPressureSource(), thermal: FakeThermalStateSource())
        await coordinator.setDowngradeProfiles(["system-only"])
        let text = ScriptedProvider(role: .text)
        text.failLoads(.assetsMissing(repo: "test/text", expectedPath: "/models"))
        await coordinator.register(text, role: .text)
        let refusal = await #expect(throws: ResourceRefusal.self) {
            try await coordinator.acquireModel(role: .text, priority: .userRequest)
        }
        #expect(refusal?.reason == .loadFailed(.assetsMissing(repo: "test/text", expectedPath: "/models")))
        #expect(refusal?.choices == [.retry, .useProfile("system-only")])
        // useProfile is the caller's to apply: resolving it changes nothing here.
        try await coordinator.resolve(try #require(refusal), choice: .useProfile("system-only"))
        #expect(await coordinator.snapshot().residentModels.isEmpty)
        // A choice the refusal did not offer is refused.
        await #expect(throws: ResourceRefusal.self) {
            try await coordinator.resolve(try #require(refusal), choice: .cancelBackgroundWork)
        }
        // An unregistered role is refused, not loaded.
        await #expect(throws: ResourceRefusal.self) { try await coordinator.acquireModel(role: .vision, priority: .userRequest) }
    }

    @Test func staleLeasesAndCallbacksAreIgnored() async throws {
        let coordinator = ResourceCoordinator(profile: Coordination.sixteenGB, pressure: FakeMemoryPressureSource(), thermal: FakeThermalStateSource())
        let text = ScriptedProvider(role: .text)
        await coordinator.register(text, role: .text)
        let lease = try await coordinator.acquireModel(role: .text, priority: .userRequest)
        await coordinator.release(lease)
        await coordinator.release(lease)
        await #expect(throws: ResourceRefusal.self) { try await coordinator.generate(Coordination.request(), lease: lease) }
        #expect(await coordinator.snapshot().leases.isEmpty)
        // Cancel never waits on the actor and is idempotent.
        let live = try await coordinator.acquireModel(role: .text, priority: .userRequest)
        let handle = try await coordinator.generate(Coordination.request(), lease: live)
        coordinator.cancel(handle)
        coordinator.cancel(handle)
        await #expect(throws: CancellationError.self) { try await handle.result() }
    }

    // MARK: - Pressure

    @Test func criticalPressureUnloadsIdleModelsCancelsBackgroundAndNeverReloadsByItself() async throws {
        let pressure = FakeMemoryPressureSource()
        let coordinator = ResourceCoordinator(profile: Coordination.higher, pressure: pressure, thermal: FakeThermalStateSource())
        let recorder = EventRecorder(coordinator)
        let text = ScriptedProvider(role: .text)
        let vision = ScriptedProvider(role: .vision)
        await coordinator.register(text, role: .text)
        await coordinator.register(vision, role: .vision)

        // Text: idle (no lease). Vision: a user request and a background generation.
        await coordinator.release(try await coordinator.acquireModel(role: .text, priority: .userRequest))
        let user = try await coordinator.acquireModel(role: .vision, priority: .userRequest)
        let userHandle = try await coordinator.generate(Coordination.request(), lease: user)
        let background = try await coordinator.acquireModel(role: .vision, priority: .background)
        let backgroundHandle = try await coordinator.generate(Coordination.request(), lease: background)

        pressure.set(.critical)
        #expect(await recorder.wait { $0.contains { $0.isRecoveryRequired } })
        let events = recorder.events
        #expect(events.contains(.pressureChanged(.critical)))
        #expect(events.contains(.generationCancelled(backgroundHandle.id, reason: .pressure(.critical))))
        #expect(events.contains(.modelEvicted(.text, reason: .pressure(.critical))))
        #expect(!events.contains(.generationCancelled(userHandle.id, reason: .pressure(.critical))))
        await #expect(throws: CancellationError.self) { try await backgroundHandle.result() }
        #expect(!userHandle.isFinished, "a user request is never cancelled by pressure")
        #expect(text.unloads == 1 && vision.unloads == 0)
        guard case .recoveryRequired(let recovery)? = events.last(where: \.isRecoveryRequired) else {
            Issue.record("no recovery")
            return
        }
        #expect(recovery.reason == .pressure(.critical))
        #expect(recovery.choices.contains(.retry) && recovery.choices.contains(.unloadModel(.vision)))

        // Loading under critical pressure is refused; background work is refused.
        await #expect(throws: ResourceRefusal.self) { try await coordinator.acquireModel(role: .text, priority: .userRequest) }
        await #expect(throws: ResourceRefusal.self) { try await coordinator.generate(Coordination.request(), lease: background) }
        // Retrying while it is still critical is refused again.
        await #expect(throws: ResourceRefusal.self) { try await coordinator.resolve(recovery, choice: .retry) }

        // Pressure eases: nothing reloads until the user retries.
        pressure.set(.normal)
        #expect(await recorder.wait { $0.contains(.pressureChanged(.normal)) })
        try await Task.sleep(for: .milliseconds(50))
        #expect(text.loads == 1)
        try await coordinator.resolve(recovery, choice: .retry)
        #expect(text.loads == 2 && text.isLoaded)
        vision.finish(userHandle)
        _ = try await userHandle.result()
    }

    @Test func warningRefusesNewBackgroundWorkOnly() async throws {
        let pressure = FakeMemoryPressureSource(.warning)
        let coordinator = ResourceCoordinator(profile: Coordination.sixteenGB, pressure: pressure, thermal: FakeThermalStateSource())
        let text = ScriptedProvider(role: .text)
        await coordinator.register(text, role: .text)
        let refusal = await #expect(throws: ResourceRefusal.self) {
            try await coordinator.acquireModel(role: .text, priority: .background)
        }
        #expect(refusal?.reason == .pressure(.warning))
        await #expect(throws: ResourceRefusal.self) {
            try await coordinator.reserve(ReservationRequest(kind: .preview, bytes: 1, priority: .background, label: "bg"))
        }
        let lease = try await coordinator.acquireModel(role: .text, priority: .userRequest)
        #expect(lease.role == .text)
        let reservation = try await coordinator.reserve(ReservationRequest(kind: .export, bytes: 1, priority: .userRequest, label: "export"))
        await coordinator.release(reservation)
    }

    // MARK: - Reservations

    @Test func reservationLedgerRefusesOverBudgetAndReleases() async throws {
        var profile = Coordination.sixteenGB
        profile.declaredBudgetBytes = 4 << 30
        profile.kvCacheBudgetBytes = 1 << 30
        let coordinator = ResourceCoordinator(profile: profile, pressure: FakeMemoryPressureSource(), thermal: FakeThermalStateSource())
        let recorder = EventRecorder(coordinator)
        let export = try await coordinator.reserve(ReservationRequest(kind: .export, bytes: 3 << 30, priority: .userRequest, label: "export"))
        let preview = ReservationRequest(kind: .preview, bytes: 2 << 30, priority: .visibleUI, label: "preview")
        let refusal = await #expect(throws: ResourceRefusal.self) { try await coordinator.reserve(preview) }
        #expect(refusal?.reason == .budgetExceeded(declared: 3 << 30, requested: 2 << 30, budget: 4 << 30))
        #expect(await recorder.wait { $0.contains { if case .reservationRefused(preview, _) = $0 { true } else { false } } })
        await coordinator.release(export)
        await coordinator.release(export)
        #expect(await recorder.wait { $0.contains(.reservationReleased(export.id)) })
        let granted = try await coordinator.reserve(preview)
        #expect(await coordinator.snapshot().declaredBytes == 2 << 30)
        // The KV-cache budget is its own.
        let kv = await #expect(throws: ResourceRefusal.self) {
            try await coordinator.reserve(ReservationRequest(kind: .kvCache(.text), bytes: 3 << 29, priority: .userRequest, label: "kv"))
        }
        #expect(kv?.reason == .budgetExceeded(declared: 0, requested: 3 << 29, budget: 1 << 30))
        await coordinator.release(granted)
        #expect(await coordinator.snapshot().declaredBytes == 0)
    }

    /// #731: the shipping pair reserves 3.5 GiB of KV cache per generation, the most
    /// the built-in memory-higher profile's 4 GiB KV budget admits (a full 32768-token
    /// fp16 window would be ~4.5 GiB). A second concurrent generation's reservation
    /// does not fit beside it. The built-in memory-16gb profile's 1 GiB KV budget
    /// refuses it (16 GB qualification is #509's unmet gate).
    @Test func theShippingPairKVReservationAgainstTheBuiltInProfiles() async throws {
        let limits = try #require(ModelCatalog.shipped().profile(id: ModelProfile.defaultID)?.runLimits)
        #expect(limits.kvCacheBytes == 3_758_096_384)
        let request = ReservationRequest(kind: .kvCache(.text), bytes: limits.kvCacheBytes, priority: .userRequest, label: "kv")
        let higher = ResourceCoordinator(profile: .higher, pressure: FakeMemoryPressureSource(), thermal: FakeThermalStateSource())
        let granted = try await higher.reserve(request)
        #expect(await higher.snapshot().declaredBytes == limits.kvCacheBytes)
        let second = await #expect(throws: ResourceRefusal.self) { try await higher.reserve(request) }
        #expect(second?.reason == .budgetExceeded(declared: limits.kvCacheBytes, requested: limits.kvCacheBytes,
                                                  budget: ResourceProfile.higher.kvCacheBudgetBytes))
        await higher.release(granted)
        let vision = try await higher.reserve(ReservationRequest(kind: .kvCache(.vision), bytes: limits.kvCacheBytes,
                                                                 priority: .userRequest, label: "critique"))
        await higher.release(vision)
        let sixteen = ResourceCoordinator(profile: .sixteenGB, pressure: FakeMemoryPressureSource(), thermal: FakeThermalStateSource())
        let refusal = await #expect(throws: ResourceRefusal.self) { try await sixteen.reserve(request) }
        #expect(refusal?.reason == .budgetExceeded(declared: 0, requested: limits.kvCacheBytes,
                                                   budget: ResourceProfile.sixteenGB.kvCacheBudgetBytes))
    }

    /// #731: the Qwen3-30B-A3B pair's weights (the catalog's total_bytes for its text
    /// and vision entries, ≈16.0 + 2.9 GiB) stay resident together on memory-48gb, with
    /// its 3.5 GiB KV reservation beside them inside the declared budget. memory-higher
    /// (up to 36 GiB installed) and memory-16gb refuse the 30B text model with
    /// budgetExceeded before loading anything, instead of overcommitting the machine.
    @Test func theThirtyBPairIsAdmittedOnFortyEightGBAndRefusedBelow() async throws {
        let catalog = try ModelCatalog.shipped()
        let profile = try #require(catalog.profile(id: "qwen3-30b-pair"))
        let textEntry = try #require(catalog.entry(repo: profile.text.repo))
        let visionReference = try #require(profile.vision)
        let visionEntry = try #require(catalog.entry(repo: visionReference.repo))
        let limits = try #require(profile.runLimits)
        #expect(textEntry.id == "qwen3-30b-a3b-instruct-2507-4bit" && textEntry.reference == profile.text)
        #expect(limits.kvCacheBytes == 3_758_096_384 && limits.contextTokens == 32_768)

        let large = ResourceCoordinator(profile: Coordination.fortyEightGB, pressure: FakeMemoryPressureSource(), thermal: FakeThermalStateSource())
        let text = ScriptedProvider(role: .text, weightsBytes: textEntry.totalBytes, reference: profile.text)
        let vision = ScriptedProvider(role: .vision, weightsBytes: visionEntry.totalBytes, reference: visionReference)
        await large.register(text, role: .text)
        await large.register(vision, role: .vision)
        for role in [ModelRole.text, .vision] {
            await large.release(try await large.acquireModel(role: role, priority: .userRequest))
        }
        let kv = try await large.reserve(ReservationRequest(kind: .kvCache(.text), bytes: limits.kvCacheBytes,
                                                            priority: .userRequest, label: "kv"))
        let resident = await large.snapshot()
        #expect(Set(resident.residentModels.keys) == [.text, .vision])
        #expect(text.unloads == 0 && vision.unloads == 0)
        #expect(resident.declaredBytes == textEntry.totalBytes + visionEntry.totalBytes + limits.kvCacheBytes)
        #expect(resident.declaredBytes <= ResourceProfile.fortyEightGB.declaredBudgetBytes)
        await large.release(kv)

        for smaller in [Coordination.higher, Coordination.sixteenGB] {
            #expect(textEntry.totalBytes > smaller.weightsBudgetBytes)
            let coordinator = ResourceCoordinator(profile: smaller, pressure: FakeMemoryPressureSource(), thermal: FakeThermalStateSource())
            let refused = ScriptedProvider(role: .text, weightsBytes: textEntry.totalBytes, reference: profile.text)
            await coordinator.register(refused, role: .text)
            let refusal = await #expect(throws: ResourceRefusal.self) {
                try await coordinator.acquireModel(role: .text, priority: .userRequest)
            }
            #expect(refusal?.reason == .budgetExceeded(declared: 0, requested: textEntry.totalBytes,
                                                       budget: smaller.weightsBudgetBytes), "\(smaller.id)")
            #expect(refused.loads == 0)
        }
    }

    @Test func loadingReservesWeightsAndEvictionReleasesThem() async throws {
        let coordinator = ResourceCoordinator(profile: Coordination.sixteenGB, pressure: FakeMemoryPressureSource(), thermal: FakeThermalStateSource())
        let recorder = EventRecorder(coordinator)
        let text = ScriptedProvider(role: .text, weightsBytes: 3 << 30)
        let system = ScriptedProvider(role: .vision, weightsBytes: nil, kind: .system)
        await coordinator.register(text, role: .text)
        await coordinator.register(system, role: .vision)
        await coordinator.release(try await coordinator.acquireModel(role: .text, priority: .userRequest))
        let loaded = await coordinator.snapshot()
        let weights = try #require(loaded.reservations.first)
        #expect(weights.request.kind == .modelWeights(.text) && weights.request.bytes == 3 << 30)
        #expect(loaded.declaredBytes == 3 << 30)
        #expect(await recorder.wait { $0.contains(.reservationGranted(weights)) })

        // A weights reservation over what is left of the weights budget is refused.
        await #expect(throws: ResourceRefusal.self) {
            try await coordinator.reserve(ReservationRequest(kind: .modelWeights(.vision), bytes: 2 << 30, priority: .userRequest, label: "w"))
        }

        // The system model declares no weights of its own; loading it evicts text (one
        // resident model) and releases text's reservation.
        await coordinator.release(try await coordinator.acquireModel(role: .vision, priority: .userRequest))
        let after = await coordinator.snapshot()
        #expect(await recorder.wait { $0.contains(.reservationReleased(weights.id)) })
        #expect(after.reservations.map(\.request.bytes) == [0] && after.declaredBytes == 0)

        // A model larger than the weights budget is refused before anything unloads.
        let huge = ScriptedProvider(role: .text, repo: "test/huge", weightsBytes: 5 << 30)
        await coordinator.register(huge, role: .text)
        let refusal = await #expect(throws: ResourceRefusal.self) {
            try await coordinator.acquireModel(role: .text, priority: .userRequest)
        }
        #expect(refusal?.reason == .budgetExceeded(declared: 0, requested: 5 << 30, budget: 4 << 30))
        #expect(system.unloads == 0 && huge.loads == 0)
    }

    // MARK: - Job admission

    @Test(arguments: [
        // (inline, pressure, running exports, expected)
        (false, MemoryPressureLevel.normal, 0, Admission.admit),
        (false, .normal, 1, .admit),
        (false, .warning, 0, .admit),
        (false, .warning, 1, .hold),
        (false, .critical, 0, .refuse(reason: AdmissionDecider.criticalReason)),
        (true, .normal, 1, .admit),
        (true, .warning, 1, .admit),
        (true, .critical, 0, .refuse(reason: AdmissionDecider.criticalReason)),
    ])
    func admissionDeciderTable(inline: Bool, pressure: MemoryPressureLevel, running: Int, expected: Admission) {
        let request = Coordination.admissionRequest(for: Coordination.job("new", state: .queued), inline: inline)
        let snapshot = AdmissionSnapshot(pressure: pressure, declaredBytes: 0, budgetBytes: 1, runningExportOrImportCount: running)
        #expect(AdmissionDecider.decide(request, live: [], snapshot: snapshot) == expected)
        // The live records count as well as the snapshot.
        let live = (0..<running).map { Coordination.job("live\($0)", kind: .import, state: .running) }
        let fromLive = AdmissionSnapshot(pressure: pressure, declaredBytes: 0, budgetBytes: 1, runningExportOrImportCount: 0)
        #expect(AdmissionDecider.decide(request, live: live, snapshot: fromLive) == expected)
        // An inline job is never held.
        if inline { #expect(AdmissionDecider.decide(request, live: live, snapshot: snapshot) != .hold) }
    }

    @Test func bridgeHoldsAnExportUnderWarningAndReleasesItWhenTheRunningOneEnds() async throws {
        let pressure = FakeMemoryPressureSource(.warning)
        let coordinator = ResourceCoordinator(profile: Coordination.sixteenGB, pressure: pressure, thermal: FakeThermalStateSource())
        let recorder = EventRecorder(coordinator)
        let engine = FakeJobControl()
        let bridge = coordinator.attach(to: engine)
        let observer = try #require(engine.observer)
        let admission = try #require(engine.admission)

        // Nothing runs: the first export is admitted; while it runs a second is held.
        let running = Coordination.job("a", state: .running)
        #expect(admission.admit(request: Coordination.admissionRequest(for: running), live: []) == .admit)
        observer.jobChanged(event: JobEvent(sequence: 1, job: Coordination.job("a", state: .queued)))
        observer.jobChanged(event: JobEvent(sequence: 2, job: running))

        let queued = Coordination.job("b", state: .queued)
        #expect(admission.admit(request: Coordination.admissionRequest(for: queued), live: [running]) == .hold)
        observer.jobChanged(event: JobEvent(sequence: 3, job: queued))
        #expect(await recorder.wait { $0.contains { if case .jobHeld(jobID: "b", _) = $0 { true } else { false } } })
        #expect(await Coordination.eventually { await coordinator.snapshot().heldJobIDs == ["b"] })
        #expect(engine.released.isEmpty)

        // The running export ends: the held one is released.
        observer.jobChanged(event: JobEvent(sequence: 4, job: Coordination.job("a", state: .completed)))
        #expect(await recorder.wait { $0.contains(.jobReleased(jobID: "b")) })
        #expect(engine.released == ["b"])
        #expect(await Coordination.eventually { await coordinator.snapshot().heldJobIDs.isEmpty })
        bridge.detach()
    }

    @Test func bridgeReleasesEveryHeldJobWhenPressureReturnsToNormal() async throws {
        let pressure = FakeMemoryPressureSource(.warning)
        let coordinator = ResourceCoordinator(profile: Coordination.sixteenGB, pressure: pressure, thermal: FakeThermalStateSource())
        let recorder = EventRecorder(coordinator)
        let engine = FakeJobControl()
        let bridge = coordinator.attach(to: engine)
        let observer = try #require(engine.observer)
        let admission = try #require(engine.admission)
        observer.jobChanged(event: JobEvent(sequence: 1, job: Coordination.job("run", kind: .import, state: .running, label: "import")))
        for (index, id) in ["h1", "h2"].enumerated() {
            let job = Coordination.job(id, state: .queued)
            #expect(admission.admit(request: Coordination.admissionRequest(for: job), live: []) == .hold)
            observer.jobChanged(event: JobEvent(sequence: UInt64(index + 2), job: job))
        }
        #expect(await Coordination.eventually { await coordinator.snapshot().heldJobIDs == ["h1", "h2"] })
        // A terrain render (mirrored, never admitted) is only observed.
        observer.jobChanged(event: JobEvent(sequence: 9, job: Coordination.job("t", kind: .terrainRender, state: .queued, label: "Terrain render")))
        #expect(await Coordination.eventually { await coordinator.snapshot().liveJobIDs.contains("t") })
        #expect(try bridge.cancel(jobID: "t") && engine.cancelled == ["t"])
        pressure.set(.normal)
        #expect(await recorder.wait { $0.contains(.jobReleased(jobID: "h1")) && $0.contains(.jobReleased(jobID: "h2")) })
        #expect(Set(engine.released) == ["h1", "h2"])
        bridge.detach()
    }

    @Test func bridgeRefusesAtCriticalAndIgnoresEventsAfterActualRetirement() async throws {
        let pressure = FakeMemoryPressureSource(.critical)
        let coordinator = ResourceCoordinator(profile: Coordination.sixteenGB, pressure: pressure, thermal: FakeThermalStateSource())
        let recorder = EventRecorder(coordinator)
        let engine = FakeJobControl()
        let bridge = coordinator.attach(to: engine)
        let admission = try #require(engine.admission)
        let observer = try #require(engine.observer)
        let inline = JobAdmissionRequest(registryId: "test-registry", jobId: "inline",
                                         kind: .import, operationId: "data.raster.import", idempotencyKey: nil, label: "import", inline: true)
        #expect(admission.admit(request: inline, live: []) == .refuse(reason: AdmissionDecider.criticalReason))
        #expect(await recorder.wait { $0.contains(.jobRefused(kind: .import, reason: AdmissionDecider.criticalReason)) })

        observer.jobChanged(event: JobEvent(sequence: 1, job: Coordination.job("x", state: .running)))
        #expect(await Coordination.eventually { await coordinator.snapshot().liveJobIDs == ["x"] })
        bridge.detach()
        #expect(await Coordination.eventually { engine.observer == nil && engine.admission == nil })
        #expect(await Coordination.eventually { await coordinator.snapshot().liveJobIDs.isEmpty })
        // A late callback (the engine was delivering) changes nothing.
        observer.jobChanged(event: JobEvent(sequence: 2, job: Coordination.job("late", state: .running)))
        #expect(admission.admit(request: inline, live: []) == .refuse(reason: "document closed: no new job admission"))
        try await Task.sleep(for: .milliseconds(50))
        #expect(await coordinator.snapshot().liveJobIDs.isEmpty)
    }

    @Test func waitForJobResolvesWhenTheJobEnds() async throws {
        let coordinator = ResourceCoordinator(profile: Coordination.sixteenGB, pressure: FakeMemoryPressureSource(.critical), thermal: FakeThermalStateSource())
        let engine = FakeJobControl()
        let bridge = coordinator.attach(to: engine)
        let observer = try #require(engine.observer)
        observer.jobChanged(event: JobEvent(sequence: 1, job: Coordination.job("e", state: .running)))
        #expect(await Coordination.eventually { await coordinator.snapshot().liveJobIDs == ["e"] })
        let refusal = ResourceRefusal(reason: .pressure(.critical), choices: [.waitForJob(jobID: "e")])
        let waiting = Task { try await coordinator.resolve(refusal, choice: .waitForJob(jobID: "e")) }
        try await Task.sleep(for: .milliseconds(30))
        observer.jobChanged(event: JobEvent(sequence: 2, job: Coordination.job("e", state: .cancelled)))
        try await waiting.value
        bridge.detach()
    }

    // MARK: - Stress

    /// Alternating text/vision acquisitions on the 16 GB profile with random cancels,
    /// finishes and abandoned background generations: never more than one model
    /// resident, every handle ends, loads balance unloads, nothing unloads under a
    /// running generation, and late callbacks (released leases) change nothing.
    @Test func alternatingTextAndVisionStress() async throws {
        let coordinator = ResourceCoordinator(profile: Coordination.sixteenGB, pressure: FakeMemoryPressureSource(), thermal: FakeThermalStateSource())
        let text = ScriptedProvider(role: .text)
        let vision = ScriptedProvider(role: .vision)
        await coordinator.register(text, role: .text)
        await coordinator.register(vision, role: .vision)
        var random = SplitMix(seed: 325)
        var handles: [GenerationHandle] = []
        var released: [ModelLease] = []
        var refusals = 0
        for iteration in 0..<200 {
            let role: ModelRole = iteration.isMultiple(of: 2) ? .text : .vision
            let provider = role == .text ? text : vision
            let priority: WorkPriority = random.next() % 3 == 0 ? .background : .userRequest
            let lease: ModelLease
            do throws(ResourceRefusal) {
                lease = try await coordinator.acquireModel(role: role, priority: priority)
            } catch {
                // Only a generation the request may not cancel, still running after the
                // scheduling bound, refuses here.
                let other: ModelRole = role == .text ? .vision : .text
                guard case .busy(_, other) = error.reason else {
                    Issue.record("unexpected refusal \(error)")
                    continue
                }
                refusals += 1
                for handle in handles where !handle.isFinished { coordinator.cancel(handle) }
                continue
            }
            let snapshot = await coordinator.snapshot()
            #expect(snapshot.residentModels.count <= 1)
            let handle = try await coordinator.generate(Coordination.request(), lease: lease)
            handles.append(handle)
            switch random.next() % 4 {
            case 0: coordinator.cancel(handle)
            case 1: provider.finish(handle)
            case 2 where priority == .background: break // left running: the next eviction cancels it
            default:
                provider.finish(handle)
                _ = try? await handle.result()
            }
            await coordinator.release(lease)
            released.append(lease)
        }
        for handle in handles where !handle.isFinished { coordinator.cancel(handle) }
        for handle in handles { _ = try? await handle.result() }
        #expect(handles.allSatisfy { $0.isFinished })
        // Stale: released leases start nothing and change nothing.
        for lease in released.suffix(5) {
            await coordinator.release(lease)
            await #expect(throws: ResourceRefusal.self) { try await coordinator.generate(Coordination.request(), lease: lease) }
        }
        let snapshot = await coordinator.snapshot()
        #expect(snapshot.residentModels.count <= 1 && snapshot.leases.isEmpty)
        let resident = snapshot.residentModels.count
        #expect(text.loads + vision.loads == text.unloads + vision.unloads + resident)
        #expect(text.unloadsWhileGenerating == 0 && vision.unloadsWhileGenerating == 0)
        #expect(snapshot.reservations.count == resident)
        #expect(refusals < 200)
    }

    // MARK: - Profiles

    @Test func profileSelectionBoundary() {
        #expect(ResourceProfile.builtIn.map(\.id) == ["memory-16gb", "memory-higher", "memory-48gb"])
        #expect(ResourceProfile.select(physicalMemoryBytes: 17_179_869_184).id == "memory-16gb")
        #expect(ResourceProfile.select(physicalMemoryBytes: 8 << 30).id == "memory-16gb")
        #expect(ResourceProfile.select(physicalMemoryBytes: 17_179_869_185).id == "memory-higher")
        #expect(ResourceProfile.select(physicalMemoryBytes: 24 << 30) == .higher)
        #expect(ResourceProfile.select(physicalMemoryBytes: 32 << 30) == .higher)
        #expect(ResourceProfile.select(physicalMemoryBytes: 36 << 30) == .higher)
        #expect(ResourceProfile.select(physicalMemoryBytes: (36 << 30) + 1) == .fortyEightGB)
        #expect(ResourceProfile.select(physicalMemoryBytes: 48 << 30) == .fortyEightGB)
        #expect(ResourceProfile.select(physicalMemoryBytes: 64 << 30) == .fortyEightGB)
        #expect(ResourceProfile.select(physicalMemoryBytes: 128 << 30) == .fortyEightGB)
        #expect(ResourceProfile.sixteenGB.residentModelLimit == 1 && ResourceProfile.higher.residentModelLimit == 2
                && ResourceProfile.fortyEightGB.residentModelLimit == 2)
        // #731: only memory-48gb's budgets hold the Qwen3-30B-A3B pair; the others are unchanged.
        #expect(ResourceProfile.sixteenGB.weightsBudgetBytes == 4 << 30 && ResourceProfile.sixteenGB.kvCacheBudgetBytes == 1 << 30
                && ResourceProfile.sixteenGB.declaredBudgetBytes == 6 << 30)
        #expect(ResourceProfile.higher.physicalMemoryUpperBound == 36 << 30)
        #expect(ResourceProfile.higher.weightsBudgetBytes == 12 << 30 && ResourceProfile.higher.kvCacheBudgetBytes == 4 << 30
                && ResourceProfile.higher.declaredBudgetBytes == 20 << 30)
        #expect(ResourceProfile.fortyEightGB.physicalMemoryUpperBound == nil)
        #expect(ResourceProfile.fortyEightGB.weightsBudgetBytes == 24 << 30 && ResourceProfile.fortyEightGB.kvCacheBudgetBytes == 4 << 30
                && ResourceProfile.fortyEightGB.declaredBudgetBytes == 32 << 30)
        #expect(ResourceProfile.forProcess(physicalMemoryBytes: 64 << 30, override: "memory-16gb") == .sixteenGB)
        #expect(ResourceProfile.forProcess(physicalMemoryBytes: 64 << 30, override: "memory-higher") == .higher)
        #expect(ResourceProfile.forProcess(physicalMemoryBytes: 32 << 30, override: "memory-48gb") == .fortyEightGB)
        #expect(ResourceProfile.forProcess(physicalMemoryBytes: 64 << 30, override: "nonsense") == .fortyEightGB)
        #expect(ResourceProfile.forProcess(physicalMemoryBytes: 32 << 30, override: "nonsense") == .higher)
        #expect(ResourceProfile.forProcess(physicalMemoryBytes: 16 << 30, override: nil) == .sixteenGB)
    }

    @Test func targetsAndBudgetsRoundTripThroughTheStore() throws {
        let root = try TemporaryDirectory()
        let store = ResourceProfileStore(store: LocalModelStore(rootDirectory: root.url))
        #expect(store.url.lastPathComponent == "resource-profile.json")
        #expect(try store.load() == nil)
        var stored = ResourceProfile.sixteenGB
        stored.targets = LatencyTargets(acknowledgment: .milliseconds(7), warmSimpleEditP95: .seconds(3),
                                        schedulingResponse: .milliseconds(11), minimumWarmRuns: 4)
        stored.runBudgets = RunBudgets(maxToolCalls: 5, maxRepairs: 1, maxCritiques: 0, wallClock: .seconds(9))
        stored.kvCacheBudgetBytes = 123
        try store.save(stored)
        #expect(try store.load() == stored)
        // A stored profile replaces the built-in one of the same id only.
        #expect(ResourceProfile.forProcess(physicalMemoryBytes: 8 << 30, override: nil, store: store) == stored)
        #expect(ResourceProfile.forProcess(physicalMemoryBytes: 64 << 30, override: nil, store: store) == .fortyEightGB)
        #expect(ResourceProfile.forProcess(physicalMemoryBytes: 32 << 30, override: nil, store: store) == .higher)
        // The value types alone round-trip too.
        let decoder = JSONDecoder()
        let encoder = JSONEncoder()
        #expect(try decoder.decode(LatencyTargets.self, from: encoder.encode(LatencyTargets())) == LatencyTargets())
        #expect(try decoder.decode(RunBudgets.self, from: encoder.encode(RunBudgets())) == RunBudgets())
    }

    @Test func fakePressureSourceStreamsChangesOnly() async {
        let source = FakeMemoryPressureSource(.normal, footprint: 42)
        var iterator = source.levels.makeAsyncIterator()
        source.set(.normal)
        source.set(.warning)
        #expect(await iterator.next() == .warning)
        #expect(source.current == .warning && source.processFootprintBytes() == 42)
        #expect(MemoryPressureLevel.critical > .warning && WorkPriority.visibleUI < .background)
        #expect(SystemMemoryPressureSource.physicalFootprint().map { $0 > 0 } == true)
        #expect(SystemMemoryPressureSource.level(of: [.warning]) == .warning)
        #expect(SystemMemoryPressureSource.level(of: [.critical]) == .critical)
        #expect(SystemMemoryPressureSource.level(of: [.normal]) == .normal)
    }
}

/// A deterministic generator, so the stress test is reproducible.
struct SplitMix {
    var state: UInt64
    init(seed: UInt64) { state = seed }

    mutating func next() -> UInt64 {
        state &+= 0x9E37_79B9_7F4A_7C15
        var z = state
        z = (z ^ (z >> 30)) &* 0xBF58_476D_1CE4_E5B9
        z = (z ^ (z >> 27)) &* 0x94D0_49BB_1331_11EB
        return z ^ (z >> 31)
    }
}
