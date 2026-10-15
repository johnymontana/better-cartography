// Better Cartography — proprietary, see app/LICENSE.
import CartoEngine
import Foundation
import Testing
@testable import CartoAgent

/// Pressure recovery bookkeeping and process-wide job admission (#325 review, fix 2).
struct ResourceCoordinatorAdmissionTests {
    // MARK: - Pressure reload

    /// Critical pressure unloads idle text; once it eases the user loads vision. A later
    /// `.retry` of an unrelated refusal reloads nothing and evicts nothing, with the vision
    /// lease held or released.
    @Test func aStalePressureUnloadIsNotReloadedByAnUnrelatedRetry() async throws {
        let pressure = FakeMemoryPressureSource()
        let coordinator = ResourceCoordinator(profile: Coordination.sixteenGB, pressure: pressure, thermal: FakeThermalStateSource())
        let recorder = EventRecorder(coordinator)
        let text = ScriptedProvider(role: .text)
        let vision = ScriptedProvider(role: .vision)
        await coordinator.register(text, role: .text)
        await coordinator.register(vision, role: .vision)
        await coordinator.release(try await coordinator.acquireModel(role: .text, priority: .userRequest))

        pressure.set(.critical)
        #expect(await recorder.wait { $0.contains(.modelEvicted(.text, reason: .pressure(.critical))) && $0.contains { $0.isRecoveryRequired } })
        pressure.set(.normal)
        #expect(await Coordination.eventually { await coordinator.snapshot().pressure == .normal })
        let lease = try await coordinator.acquireModel(role: .vision, priority: .userRequest)

        // An unrelated refusal that offers `.retry`: a background reservation at warning.
        pressure.set(.warning)
        #expect(await Coordination.eventually { await coordinator.snapshot().pressure == .warning })
        let refusal = await #expect(throws: ResourceRefusal.self) {
            try await coordinator.reserve(ReservationRequest(kind: .preview, bytes: 1, priority: .background, label: "bg"))
        }
        let unrelated = try #require(refusal)
        #expect(unrelated.choices.contains(.retry))
        try await coordinator.resolve(unrelated, choice: .retry)
        #expect(text.loads == 1 && vision.unloads == 0 && vision.loads == 1)
        #expect(await coordinator.snapshot().leases.contains(lease))

        // Released, the vision model is still not unloaded for text.
        await coordinator.release(lease)
        try await coordinator.resolve(unrelated, choice: .retry)
        #expect(text.loads == 1 && vision.unloads == 0)
        #expect(!recorder.events.contains(.modelEvicted(.vision, reason: .serializedForRole(.text))))
    }

    /// Two critical episodes on the 16 GB profile: `.retry` reloads only the most recent
    /// role, never one and then the other.
    @Test func retryReloadsOnlyTheMostRecentRoleWhenOneModelIsResident() async throws {
        let pressure = FakeMemoryPressureSource()
        let coordinator = ResourceCoordinator(profile: Coordination.sixteenGB, pressure: pressure, thermal: FakeThermalStateSource())
        let recorder = EventRecorder(coordinator)
        let text = ScriptedProvider(role: .text)
        let vision = ScriptedProvider(role: .vision)
        await coordinator.register(text, role: .text)
        await coordinator.register(vision, role: .vision)
        await coordinator.release(try await coordinator.acquireModel(role: .text, priority: .userRequest))
        pressure.set(.critical)
        #expect(await recorder.wait { $0.contains(.modelEvicted(.text, reason: .pressure(.critical))) })
        pressure.set(.normal)
        #expect(await Coordination.eventually { await coordinator.snapshot().pressure == .normal })
        await coordinator.release(try await coordinator.acquireModel(role: .vision, priority: .userRequest))
        pressure.set(.critical)
        #expect(await recorder.wait { $0.contains(.modelEvicted(.vision, reason: .pressure(.critical))) })
        pressure.set(.normal)
        #expect(await Coordination.eventually { await coordinator.snapshot().pressure == .normal })

        let recovery = ResourceRefusal(reason: .pressure(.critical), choices: [.retry])
        try await coordinator.resolve(recovery, choice: .retry)
        #expect(vision.loads == 2 && text.loads == 1)
        #expect(await coordinator.snapshot().residentModels.keys.sorted { $0.rawValue < $1.rawValue } == [.vision])
        // Consumed: a second retry loads nothing.
        try await coordinator.resolve(recovery, choice: .retry)
        #expect(vision.loads == 2 && text.loads == 1)
    }

    /// The pressure watcher is not stuck behind a model load: while a load holds the
    /// gate, critical then normal pressure reaches the snapshot and releases a held job.
    @Test func pressureChangesAreAppliedWhileALoadHoldsTheGate() async throws {
        let pressure = FakeMemoryPressureSource(.warning)
        let coordinator = ResourceCoordinator(profile: Coordination.sixteenGB, pressure: pressure, thermal: FakeThermalStateSource())
        let text = ScriptedProvider(role: .text)
        await coordinator.register(text, role: .text)
        let engine = FakeJobControl()
        let bridge = coordinator.attach(to: engine)
        let observer = try #require(engine.observer)
        let admission = try #require(engine.admission)
        let running = Coordination.job("run", kind: .import, state: .running, label: "import")
        observer.jobChanged(event: JobEvent(sequence: 1, job: running))
        let held = Coordination.job("h", state: .queued)
        #expect(admission.admit(request: Coordination.admissionRequest(for: held), live: [running]) == .hold)
        observer.jobChanged(event: JobEvent(sequence: 2, job: held))
        #expect(await Coordination.eventually { await coordinator.snapshot().heldJobIDs == ["h"] })

        let gate = text.holdLoads()
        let loading = Task { try await coordinator.acquireModel(role: .text, priority: .userRequest) }
        try await Task.sleep(for: .milliseconds(50))
        pressure.set(.critical)
        #expect(await Coordination.eventually { await coordinator.snapshot().pressure == .critical })
        #expect(admission.admit(request: Coordination.admissionRequest(for: Coordination.job("x", state: .queued)), live: [])
            == .refuse(reason: AdmissionDecider.criticalReason))
        pressure.set(.normal)
        #expect(await Coordination.eventually { await coordinator.snapshot().pressure == .normal })
        #expect(await Coordination.eventually { engine.released == ["h"] })
        #expect(text.loads == 0, "the load is still waiting")
        gate.open()
        _ = try await loading.value
        bridge.detach()
    }

    // MARK: - Released jobs in flight

    /// At warning a released export counts as in flight until it reports `running`: a
    /// terrain-render progress event (or any other event) in between does not release a
    /// second held job, and a new registration is held.
    @Test func aReleasedJobCountsAsRunningUntilItStarts() async throws {
        let coordinator = ResourceCoordinator(profile: Coordination.sixteenGB, pressure: FakeMemoryPressureSource(.warning), thermal: FakeThermalStateSource())
        let recorder = EventRecorder(coordinator)
        let engine = FakeJobControl()
        let bridge = coordinator.attach(to: engine)
        let observer = try #require(engine.observer)
        let admission = try #require(engine.admission)
        let a = Coordination.job("a", state: .running)
        #expect(admission.admit(request: Coordination.admissionRequest(for: a), live: []) == .admit)
        observer.jobChanged(event: JobEvent(sequence: 1, job: Coordination.job("a", state: .queued)))
        observer.jobChanged(event: JobEvent(sequence: 2, job: a))
        for (index, id) in ["b", "c"].enumerated() {
            let job = Coordination.job(id, state: .queued)
            #expect(admission.admit(request: Coordination.admissionRequest(for: job), live: [a]) == .hold)
            observer.jobChanged(event: JobEvent(sequence: UInt64(3 + index), job: job))
        }
        #expect(await Coordination.eventually { await coordinator.snapshot().heldJobIDs == ["b", "c"] })

        observer.jobChanged(event: JobEvent(sequence: 5, job: Coordination.job("a", state: .completed)))
        #expect(await Coordination.eventually { engine.released == ["b"] })
        // b is released but still `queued`. A terrain-render progress event arrives.
        let terrain = Coordination.job("t", kind: .terrainRender, state: .queued, label: "Terrain render")
        observer.jobChanged(event: JobEvent(sequence: 6, job: terrain))
        #expect(await Coordination.eventually { await coordinator.snapshot().liveJobIDs.contains("t") })
        try await Task.sleep(for: .milliseconds(50))
        #expect(engine.released == ["b"], "one heavy job at a time")
        // A registration in the gap is held too.
        let d = Coordination.job("d", state: .queued)
        #expect(admission.admit(request: Coordination.admissionRequest(for: d), live: [terrain]) == .hold)

        observer.jobChanged(event: JobEvent(sequence: 7, job: Coordination.job("b", state: .running)))
        try await Task.sleep(for: .milliseconds(30))
        #expect(engine.released == ["b"])
        observer.jobChanged(event: JobEvent(sequence: 8, job: Coordination.job("b", state: .completed)))
        #expect(await recorder.wait { $0.contains(.jobReleased(jobID: "c")) })
        #expect(engine.released == ["b", "c"])
        bridge.detach()
    }

    /// A release that finds the job cancelled meanwhile frees the slot for the next one.
    @Test func aReleaseOfACancelledJobPassesTheSlotOn() async throws {
        let coordinator = ResourceCoordinator(profile: Coordination.sixteenGB, pressure: FakeMemoryPressureSource(.warning), thermal: FakeThermalStateSource())
        let engine = FakeJobControl()
        let bridge = coordinator.attach(to: engine)
        let observer = try #require(engine.observer)
        let admission = try #require(engine.admission)
        let running = Coordination.job("run", state: .running, label: "Export run.png")
        observer.jobChanged(event: JobEvent(sequence: 1, job: running))
        for (index, id) in ["gone", "next"].enumerated() {
            let job = Coordination.job(id, state: .queued)
            #expect(admission.admit(request: Coordination.admissionRequest(for: job), live: [running]) == .hold)
            observer.jobChanged(event: JobEvent(sequence: UInt64(2 + index), job: job))
        }
        #expect(await Coordination.eventually { await coordinator.snapshot().heldJobIDs == ["gone", "next"] })
        engine.markNotHeld("gone")
        engine.setAdmissionSnapshot(JobAdmissionSnapshot(registryId: "test-registry", sequence: 5, closed: false,
            jobs: [JobAdmissionEntry(job: Coordination.job("gone", state: .cancelled), held: false),
                   JobAdmissionEntry(job: Coordination.job("next", state: .queued), held: true)]))
        observer.jobChanged(event: JobEvent(sequence: 4, job: Coordination.job("run", state: .completed, label: "Export run.png")))
        #expect(await Coordination.eventually { engine.released == ["next"] })
        bridge.detach()
    }

    // MARK: - Process-wide admission

    /// Two documents: an export running in one holds the other's at warning, and the held
    /// one is released when the first ends.
    @Test func admissionAtWarningIsProcessWide() async throws {
        let coordinator = ResourceCoordinator(profile: Coordination.sixteenGB, pressure: FakeMemoryPressureSource(.warning), thermal: FakeThermalStateSource())
        let first = FakeJobControl()
        let second = FakeJobControl()
        let bridgeA = coordinator.attach(to: first)
        let bridgeB = coordinator.attach(to: second)
        let observerA = try #require(first.observer)
        let admissionA = try #require(first.admission)
        let observerB = try #require(second.observer)
        let admissionB = try #require(second.admission)

        let a = Coordination.job("a", state: .queued)
        #expect(admissionA.admit(request: Coordination.admissionRequest(for: a), live: []) == .admit)
        // Admitted, not yet reported: the other document's export is held already.
        let b = Coordination.job("b", state: .queued)
        #expect(admissionB.admit(request: Coordination.admissionRequest(for: b), live: []) == .hold)
        observerA.jobChanged(event: JobEvent(sequence: 1, job: a))
        observerA.jobChanged(event: JobEvent(sequence: 2, job: Coordination.job("a", state: .running)))
        observerB.jobChanged(event: JobEvent(sequence: 1, job: b))
        #expect(await Coordination.eventually { await coordinator.snapshot().heldJobIDs == ["b"] })
        #expect(coordinator.admission.current.runningExportOrImportCount == 1)

        observerA.jobChanged(event: JobEvent(sequence: 3, job: Coordination.job("a", state: .completed)))
        #expect(await Coordination.eventually { second.released == ["b"] })
        #expect(first.released.isEmpty)
        bridgeA.detach()
        bridgeB.detach()
        #expect(await Coordination.eventually { @Sendable in
            coordinator.admission.current.runningExportOrImportCount == 0
        })
    }

    /// The decider counts running terrain renders, from the snapshot or from `live`, at
    /// warning only; an inline job is never held for one.
    @Test func theDeciderHoldsBehindARunningTerrainRenderAtWarningOnly() {
        let request = Coordination.admissionRequest(for: Coordination.job("new", state: .queued))
        let inline = Coordination.admissionRequest(for: Coordination.job("new", state: .queued), inline: true)
        let render = Coordination.job("t", kind: .terrainRender, state: .running, label: "Terrain render")
        let waiting = Coordination.job("w", kind: .terrainRender, state: .queued, label: "Terrain render")
        func snapshot(_ level: MemoryPressureLevel, terrain: Int) -> AdmissionSnapshot {
            AdmissionSnapshot(pressure: level, declaredBytes: 0, budgetBytes: 1, runningExportOrImportCount: 0,
                              runningTerrainRenderCount: terrain)
        }
        #expect(AdmissionDecider.decide(request, live: [], snapshot: snapshot(.warning, terrain: 1)) == .hold)
        #expect(AdmissionDecider.decide(request, live: [render], snapshot: snapshot(.warning, terrain: 0)) == .hold)
        #expect(AdmissionDecider.decide(request, live: [waiting], snapshot: snapshot(.warning, terrain: 0)) == .admit)
        #expect(AdmissionDecider.decide(request, live: [render], snapshot: snapshot(.normal, terrain: 1)) == .admit)
        #expect(AdmissionDecider.decide(inline, live: [render], snapshot: snapshot(.warning, terrain: 1)) == .admit)
    }

    /// A running terrain render holds an export at warning; its end releases it.
    @Test func aRunningTerrainRenderHoldsExportsAtWarning() async throws {
        let coordinator = ResourceCoordinator(profile: Coordination.sixteenGB, pressure: FakeMemoryPressureSource(.warning), thermal: FakeThermalStateSource())
        let engine = FakeJobControl()
        let bridge = coordinator.attach(to: engine)
        let observer = try #require(engine.observer)
        let admission = try #require(engine.admission)
        let render = Coordination.job("t", kind: .terrainRender, state: .running, label: "Terrain render")
        observer.jobChanged(event: JobEvent(sequence: 1, job: render))
        #expect(coordinator.admission.current.runningTerrainRenderCount == 1)
        let export = Coordination.job("e", state: .queued)
        #expect(admission.admit(request: Coordination.admissionRequest(for: export), live: [render]) == .hold)
        observer.jobChanged(event: JobEvent(sequence: 2, job: export))
        #expect(await Coordination.eventually { await coordinator.snapshot().heldJobIDs == ["e"] })
        observer.jobChanged(event: JobEvent(sequence: 3, job: Coordination.job("t", kind: .terrainRender, state: .completed,
                                                                               label: "Terrain render")))
        #expect(await Coordination.eventually { engine.released == ["e"] })
        bridge.detach()
    }

    // MARK: - Detach

    /// Retirement seals held work and clears the ledger only after actual empty-owner proof.
    @Test func detachNeverReleasesHeldJobs() async throws {
        let coordinator = ResourceCoordinator(profile: Coordination.sixteenGB, pressure: FakeMemoryPressureSource(.warning), thermal: FakeThermalStateSource())
        let recorder = EventRecorder(coordinator)
        let engine = FakeJobControl()
        let bridge = coordinator.attach(to: engine)
        let observer = try #require(engine.observer)
        let admission = try #require(engine.admission)
        let registration = try #require(engine.registrations.first)
        let running = Coordination.job("run", state: .running, label: "Export run.png")
        observer.jobChanged(event: JobEvent(sequence: 1, job: running))
        let held = Coordination.job("h", state: .queued)
        #expect(admission.admit(request: Coordination.admissionRequest(for: held), live: [running]) == .hold)
        observer.jobChanged(event: JobEvent(sequence: 2, job: held))
        #expect(await Coordination.eventually { await coordinator.snapshot().heldJobIDs == ["h"] })
        bridge.detach()
        #expect(registration.retired)
        #expect(await Coordination.eventually { @Sendable in
            let snapshot = await coordinator.snapshot()
            return registration.cleared && snapshot.heldJobIDs.isEmpty
        })
        #expect(!recorder.contains(.jobReleased(jobID: "h")))
        #expect(engine.released.isEmpty)
    }
}
