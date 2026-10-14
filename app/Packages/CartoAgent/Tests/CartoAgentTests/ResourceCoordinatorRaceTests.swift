// Better Cartography — proprietary, see app/LICENSE.
import CartoEngine
import Foundation
import Testing
@testable import CartoAgent

/// Races and stuck work around the coordinator's gate, eviction and the bridge's
/// admission bookkeeping (#325 review).
struct ResourceCoordinatorRaceTests {
    // MARK: - Provider replacement

    /// An acquisition queued behind a `register` loads the new provider, never the one it
    /// replaced.
    @Test func anAcquisitionQueuedBehindRegisterLoadsTheNewProvider() async throws {
        let coordinator = ResourceCoordinator(profile: Coordination.higher, pressure: FakeMemoryPressureSource(), thermal: FakeThermalStateSource())
        let old = ScriptedProvider(role: .text, repo: "test/old")
        let new = ScriptedProvider(role: .text, repo: "test/new")
        let vision = ScriptedProvider(role: .vision)
        await coordinator.register(old, role: .text)
        await coordinator.register(vision, role: .vision)
        // A vision load holds the gate.
        let gate = vision.holdLoads()
        let loading = Task { try await coordinator.acquireModel(role: .vision, priority: .userRequest) }
        try await Task.sleep(for: .milliseconds(50))
        let registering = Task { await coordinator.register(new, role: .text) }
        try await Task.sleep(for: .milliseconds(50))
        // Sees the old provider before the gate, then queues behind register.
        let acquiring = Task { try await coordinator.acquireModel(role: .text, priority: .userRequest) }
        try await Task.sleep(for: .milliseconds(50))
        gate.open()
        _ = try await loading.value
        await registering.value
        let lease = try await acquiring.value
        #expect(lease.identity.reference.repo == "test/new")
        #expect(new.loads == 1 && old.loads == 0)
    }

    /// While `register`'s wait for the old model's generation is held, the old model is
    /// not leased again and other roles still load; once it ends, the new provider loads.
    @Test func registerWaitsOutsideTheGateAndNeverReleasesTheOldModel() async throws {
        let coordinator = ResourceCoordinator(profile: Coordination.higher, pressure: FakeMemoryPressureSource(), thermal: FakeThermalStateSource())
        let old = ScriptedProvider(role: .text, repo: "test/old")
        let new = ScriptedProvider(role: .text, repo: "test/new")
        let vision = ScriptedProvider(role: .vision)
        await coordinator.register(old, role: .text)
        await coordinator.register(vision, role: .vision)
        old.ignoreCancellation()
        let lease = try await coordinator.acquireModel(role: .text, priority: .userRequest)
        let handle = try await coordinator.generate(Coordination.request(), lease: lease)
        #expect(await Coordination.eventually { old.active == 1 })

        let registering = Task { await coordinator.register(new, role: .text) }
        try await Task.sleep(for: .milliseconds(50))
        // The old model is retiring: refused with a wait choice, not leased.
        let refusal = await #expect(throws: ResourceRefusal.self) {
            try await coordinator.acquireModel(role: .text, priority: .visibleUI)
        }
        #expect(refusal?.choices.contains(.waitForGeneration(handle.id)) == true)
        // The gate is free: visible UI on the other role is not queued behind it.
        let ui = try await coordinator.acquireModel(role: .vision, priority: .visibleUI)
        #expect(ui.role == .vision)
        #expect(old.unloads == 0, "never unloaded under a running generation")

        old.finish(handle)
        await registering.value
        #expect(old.unloads == 1 && old.unloadsWhileGenerating == 0)
        let next = try await coordinator.acquireModel(role: .text, priority: .userRequest)
        #expect(next.identity.reference.repo == "test/new" && new.loads == 1 && old.loads == 1)
    }

    /// The model manager's unload waits for a generation that does not end without
    /// holding the coordinator.
    @Test func unloadForRemovalDoesNotBlockVisibleUI() async throws {
        let coordinator = ResourceCoordinator(profile: Coordination.higher, pressure: FakeMemoryPressureSource(), thermal: FakeThermalStateSource())
        let text = ScriptedProvider(role: .text)
        let vision = ScriptedProvider(role: .vision)
        await coordinator.register(text, role: .text)
        await coordinator.register(vision, role: .vision)
        text.ignoreCancellation()
        let lease = try await coordinator.acquireModel(role: .text, priority: .background)
        let handle = try await coordinator.generate(Coordination.request(), lease: lease)
        let unloading = Task { await coordinator.unload(reference: text.identity.reference) }
        try await Task.sleep(for: .milliseconds(50))
        let ui = try await coordinator.acquireModel(role: .vision, priority: .visibleUI)
        #expect(ui.role == .vision && text.unloads == 0)
        text.finish(handle)
        await unloading.value
        #expect(text.unloads == 1 && text.unloadsWhileGenerating == 0)
    }

    // MARK: - Eviction

    /// A running generation as important as the request (its lease released) makes the
    /// eviction refuse before anything changes: a less important lease on the same model
    /// keeps its lease and nothing is cancelled.
    @Test func anEvictionThatCannotSucceedChangesNothing() async throws {
        let coordinator = ResourceCoordinator(profile: Coordination.sixteenGB, pressure: FakeMemoryPressureSource(), thermal: FakeThermalStateSource())
        let recorder = EventRecorder(coordinator)
        let text = ScriptedProvider(role: .text)
        let vision = ScriptedProvider(role: .vision)
        await coordinator.register(text, role: .text)
        await coordinator.register(vision, role: .vision)
        let background = try await coordinator.acquireModel(role: .text, priority: .background)
        let backgroundRun = try await coordinator.generate(Coordination.request(), lease: background)
        let user = try await coordinator.acquireModel(role: .text, priority: .userRequest)
        let userRun = try await coordinator.generate(Coordination.request(), lease: user)
        await coordinator.release(user)

        let start = ContinuousClock.now
        let refusal = await #expect(throws: ResourceRefusal.self) {
            try await coordinator.acquireModel(role: .vision, priority: .userRequest)
        }
        #expect(start.duration(to: .now) < .milliseconds(250), "refused up front, not after the scheduling bound")
        #expect(refusal?.reason == .busy(holder: .userRequest, role: .text))
        #expect(refusal?.choices.contains(.waitForGeneration(userRun.id)) == true)
        #expect(await coordinator.snapshot().leases.contains(background))
        #expect(!backgroundRun.isFinished && !userRun.isFinished)
        try await Task.sleep(for: .milliseconds(20))
        #expect(!recorder.events.contains { if case .generationCancelled = $0 { true } else { false } })
        #expect(text.unloads == 0 && vision.loads == 0)
        text.finish(backgroundRun)
        text.finish(userRun)
    }

    /// Once committed, an eviction whose cancelled, less important generation does not end
    /// within the scheduling bound is refused, and that cancellation stands (as
    /// `ResourceRefusal` documents): the lease is revoked, the generation was reported
    /// cancelled, the model stays resident.
    @Test func aCommittedEvictionThatTimesOutKeepsItsCancellation() async throws {
        let coordinator = ResourceCoordinator(profile: Coordination.sixteenGB, pressure: FakeMemoryPressureSource(), thermal: FakeThermalStateSource())
        let recorder = EventRecorder(coordinator)
        let text = ScriptedProvider(role: .text)
        let vision = ScriptedProvider(role: .vision)
        await coordinator.register(text, role: .text)
        await coordinator.register(vision, role: .vision)
        text.ignoreCancellation()
        let background = try await coordinator.acquireModel(role: .text, priority: .background)
        let handle = try await coordinator.generate(Coordination.request(), lease: background)

        let refusal = await #expect(throws: ResourceRefusal.self) {
            try await coordinator.acquireModel(role: .vision, priority: .userRequest)
        }
        #expect(refusal?.reason == .busy(holder: .background, role: .text))
        #expect(refusal?.choices.contains(.waitForGeneration(handle.id)) == true)
        #expect(recorder.contains(.generationCancelled(handle.id, reason: .serializedForRole(.vision))))
        let snapshot = await coordinator.snapshot()
        #expect(!snapshot.leases.contains(background))
        #expect(snapshot.residentModels[.text] != nil && text.unloads == 0)
        await #expect(throws: ResourceRefusal.self) { try await coordinator.generate(Coordination.request(), lease: background) }

        // Once it ends, the same request succeeds.
        text.finish(handle)
        _ = try? await handle.result()
        let lease = try await coordinator.acquireModel(role: .vision, priority: .userRequest)
        #expect(lease.role == .vision && text.unloads == 1 && text.unloadsWhileGenerating == 0)
    }

    // MARK: - Events

    /// The init-time `events` stream nobody reads keeps only the newest events.
    @Test func theUnreadEventsStreamIsBounded() async throws {
        let coordinator = ResourceCoordinator(profile: Coordination.higher, pressure: FakeMemoryPressureSource(), thermal: FakeThermalStateSource())
        for index in 0..<(ResourceCoordinator.eventsBufferLimit + 100) {
            let reservation = try await coordinator.reserve(ReservationRequest(kind: .preview, bytes: 1, priority: .userRequest,
                                                                               label: "preview \(index)"))
            await coordinator.release(reservation)
        }
        let count = Locked(0)
        let reader = Task {
            for await _ in coordinator.events { count.withLock { $0 += 1 } }
        }
        try await Task.sleep(for: .milliseconds(100))
        reader.cancel()
        #expect(count.withLock { $0 } == ResourceCoordinator.eventsBufferLimit)
    }

    // MARK: - Bridge admission bookkeeping

    /// An admitted export whose `queued` event arrives after a later, identical export was
    /// held is not taken for the held one.
    @Test func anAdmittedAndAHeldJobWithIdenticalLabelsAreTold() async throws {
        let coordinator = ResourceCoordinator(profile: Coordination.sixteenGB, pressure: FakeMemoryPressureSource(.warning), thermal: FakeThermalStateSource())
        let engine = FakeJobControl()
        let bridge = coordinator.attach(to: engine)
        let observer = try #require(engine.observer)
        let admission = try #require(engine.admission)
        let label = "Export x.png"
        let a = Coordination.job("a", state: .queued, label: label)
        let b = Coordination.job("b", state: .queued, label: label)
        let other = Coordination.job("run", kind: .import, state: .running, label: "import")
        // An import already runs, so the second export is held; the first was admitted
        // before it started.
        #expect(admission.admit(request: Coordination.admissionRequest(for: a), live: []) == .admit)
        observer.jobChanged(event: JobEvent(sequence: 1, job: other))
        #expect(admission.admit(request: Coordination.admissionRequest(for: b), live: [other]) == .hold)
        observer.jobChanged(event: JobEvent(sequence: 2, job: a))
        observer.jobChanged(event: JobEvent(sequence: 3, job: b))
        #expect(await Coordination.eventually { await coordinator.snapshot().heldJobIDs == ["b"] })
        observer.jobChanged(event: JobEvent(sequence: 4, job: Coordination.job("run", kind: .import, state: .completed, label: "import")))
        // The admitted export is still in flight (it has not reported `running` yet).
        try await Task.sleep(for: .milliseconds(50))
        #expect(engine.released.isEmpty)
        observer.jobChanged(event: JobEvent(sequence: 5, job: Coordination.job("a", state: .running, label: label)))
        observer.jobChanged(event: JobEvent(sequence: 6, job: Coordination.job("a", state: .completed, label: label)))
        #expect(await Coordination.eventually { engine.released == ["b"] })
        bridge.detach()
    }

    /// A held request whose `queued` event never arrives does not keep later holds from
    /// being recorded and released.
    @Test func aStaleHoldDoesNotWedgeLaterOnes() async throws {
        let coordinator = ResourceCoordinator(profile: Coordination.sixteenGB, pressure: FakeMemoryPressureSource(.warning), thermal: FakeThermalStateSource())
        let engine = FakeJobControl()
        let bridge = coordinator.attach(to: engine)
        let observer = try #require(engine.observer)
        let admission = try #require(engine.admission)
        let running = Coordination.job("run", state: .running, label: "Export run.png")
        observer.jobChanged(event: JobEvent(sequence: 1, job: running))
        let lost = Coordination.job("lost", state: .queued)
        #expect(admission.admit(request: Coordination.admissionRequest(for: lost), live: [running]) == .hold)
        // The matching open-registry snapshot proves this unpublished record
        // absent. A replacement/closed registry would not justify forgetting it.
        let later = Coordination.job("later", state: .queued)
        #expect(admission.admit(request: Coordination.admissionRequest(for: later), live: [running]) == .hold)
        observer.jobChanged(event: JobEvent(sequence: 2, job: later))
        #expect(await Coordination.eventually { await coordinator.snapshot().heldJobIDs == ["later"] })
        observer.jobChanged(event: JobEvent(sequence: 3, job: Coordination.job("run", state: .completed, label: "Export run.png")))
        // Reconciliation is triggered after five seconds, then snapshots and
        // actor delivery are asynchronous. Observe beyond that trigger, while
        // retaining an explicit bound and the production timing unchanged.
        #expect(await Coordination.eventually(timeout: .seconds(10)) { engine.released == ["later"] })
        bridge.detach()
    }
}
