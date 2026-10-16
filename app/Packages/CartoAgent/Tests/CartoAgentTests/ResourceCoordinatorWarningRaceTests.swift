// Better Cartography — proprietary, see app/LICENSE.
import CartoEngine
import Foundation
import Testing
@testable import CartoAgent

/// Orderings of bridge callbacks and actor deliveries that must not let two heavy jobs
/// run at warning pressure (#565). Bridge callbacks are synchronous, so the tests order
/// them on the test thread; only actor-side state is awaited.
struct ResourceCoordinatorWarningRaceTests {
    /// Two documents: B's held export reaches the actor before A's admitted export has
    /// reported at all. The actor sees nothing in flight, but the bridges' box does, so B
    /// stays held until A ends.
    @Test func aHeldEventArrivingBeforeTheAdmittedOnesIsNotReleased() async throws {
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
        let b = Coordination.job("b", state: .queued)
        #expect(admissionA.admit(request: Coordination.admissionRequest(for: a), live: []) == .admit)
        #expect(admissionB.admit(request: Coordination.admissionRequest(for: b), live: []) == .hold)
        // B's event first; A's has not been delivered.
        observerB.jobChanged(event: JobEvent(sequence: 1, job: b))
        #expect(await Coordination.eventually { await coordinator.snapshot().heldJobIDs == ["b"] })
        try await Task.sleep(for: .milliseconds(50))
        #expect(second.released.isEmpty, "A was admitted and has not ended")
        #expect(coordinator.admission.current.runningExportOrImportCount == 1)

        observerA.jobChanged(event: JobEvent(sequence: 1, job: a))
        observerA.jobChanged(event: JobEvent(sequence: 2, job: Coordination.job("a", state: .running)))
        try await Task.sleep(for: .milliseconds(30))
        #expect(second.released.isEmpty)
        observerA.jobChanged(event: JobEvent(sequence: 3, job: Coordination.job("a", state: .completed)))
        #expect(await Coordination.eventually { second.released == ["b"] })
        #expect(first.released.isEmpty)
        bridgeA.detach()
        bridgeB.detach()
    }

    /// One document: a new export C registers after A ended on the engine but before the
    /// actor handled that end. C is held behind the already-held B (no FIFO jumping), B is
    /// released alone, then C.
    @Test func aJobArrivingBeforeTheActorHandlesAnEndIsHeldBehindTheQueue() async throws {
        let coordinator = ResourceCoordinator(profile: Coordination.sixteenGB, pressure: FakeMemoryPressureSource(.warning), thermal: FakeThermalStateSource())
        let engine = FakeJobControl()
        let bridge = coordinator.attach(to: engine)
        let observer = try #require(engine.observer)
        let admission = try #require(engine.admission)

        let a = Coordination.job("a", state: .queued)
        #expect(admission.admit(request: Coordination.admissionRequest(for: a), live: []) == .admit)
        observer.jobChanged(event: JobEvent(sequence: 1, job: a))
        let running = Coordination.job("a", state: .running)
        observer.jobChanged(event: JobEvent(sequence: 2, job: running))
        let b = Coordination.job("b", state: .queued)
        #expect(admission.admit(request: Coordination.admissionRequest(for: b), live: [running]) == .hold)
        observer.jobChanged(event: JobEvent(sequence: 3, job: b))
        #expect(await Coordination.eventually { await coordinator.snapshot().heldJobIDs == ["b"] })
        #expect(coordinator.admission.current.heldExportOrImportCount == 1)

        // A ends; before anything awaits, C registers: nothing runs, but B waits.
        observer.jobChanged(event: JobEvent(sequence: 4, job: Coordination.job("a", state: .completed)))
        let c = Coordination.job("c", state: .queued)
        #expect(admission.admit(request: Coordination.admissionRequest(for: c), live: [b]) == .hold)
        #expect(coordinator.admission.current.heldExportOrImportCount == 2)
        observer.jobChanged(event: JobEvent(sequence: 5, job: c))

        #expect(await Coordination.eventually { engine.released == ["b"] })
        #expect(await Coordination.eventually { await coordinator.snapshot().heldJobIDs == ["c"] })
        try await Task.sleep(for: .milliseconds(50))
        #expect(engine.released == ["b"], "one heavy job at a time")
        #expect(coordinator.admission.current.heldExportOrImportCount == 1)
        #expect(coordinator.admission.current.runningExportOrImportCount == 1)

        observer.jobChanged(event: JobEvent(sequence: 6, job: Coordination.job("b", state: .running)))
        observer.jobChanged(event: JobEvent(sequence: 7, job: Coordination.job("b", state: .completed)))
        #expect(await Coordination.eventually { engine.released == ["b", "c"] })
        observer.jobChanged(event: JobEvent(sequence: 8, job: Coordination.job("c", state: .running)))
        observer.jobChanged(event: JobEvent(sequence: 9, job: Coordination.job("c", state: .completed)))
        #expect(await Coordination.eventually { await coordinator.snapshot().liveJobIDs.isEmpty })
        // Actor delivery and the bridge's physical-worker proof settle separately.
        #expect(await Coordination.eventually {
            let settled = coordinator.admission.current
            return settled.heldExportOrImportCount == 0 && settled.runningExportOrImportCount == 0
        })
        #expect(coordinator.admission.current.heldExportOrImportCount == 0)
        #expect(coordinator.admission.current.runningExportOrImportCount == 0)
        bridge.detach()
    }

    /// The decider holds behind a held export or import at warning only; an inline job is
    /// never held.
    @Test func theDeciderHoldsBehindAHeldJobAtWarningOnly() {
        let request = Coordination.admissionRequest(for: Coordination.job("new", state: .queued))
        let inline = Coordination.admissionRequest(for: Coordination.job("new", state: .queued), inline: true)
        func snapshot(_ level: MemoryPressureLevel, held: Int) -> AdmissionSnapshot {
            AdmissionSnapshot(pressure: level, declaredBytes: 0, budgetBytes: 1, runningExportOrImportCount: 0,
                              runningTerrainRenderCount: 0, heldExportOrImportCount: held)
        }
        #expect(AdmissionDecider.decide(request, live: [], snapshot: snapshot(.warning, held: 1)) == .hold)
        #expect(AdmissionDecider.decide(request, live: [], snapshot: snapshot(.warning, held: 0)) == .admit)
        #expect(AdmissionDecider.decide(request, live: [], snapshot: snapshot(.normal, held: 1)) == .admit)
        #expect(AdmissionDecider.decide(inline, live: [], snapshot: snapshot(.warning, held: 1)) == .admit)
        #expect(AdmissionDecider.decide(request, live: [], snapshot: snapshot(.critical, held: 1))
            == .refuse(reason: AdmissionDecider.criticalReason))
    }
}
