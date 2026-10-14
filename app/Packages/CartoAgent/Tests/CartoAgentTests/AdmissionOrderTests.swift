// Better Cartography — proprietary, see app/LICENSE.
import CartoEngine
import Foundation
import Testing
@testable import CartoAgent

struct AdmissionOrderTests {
    @Test(arguments: [MemoryPressureLevel.warning, .normal])
    func reverseInboxDeliveryCannotReleaseTheLaterAdmission(_ pressure: MemoryPressureLevel) async throws {
        let coordinator = ResourceCoordinator(profile: Coordination.higher, pressure: FakeMemoryPressureSource(pressure),
                                              thermal: FakeThermalStateSource(pressure == .normal ? .serious : .nominal))
        let controls = [FakeJobControl(), FakeJobControl(), FakeJobControl()]
        let bridges = controls.map { coordinator.attach(to: $0) }
        defer { bridges.forEach { $0.detach() } }
        let a = Coordination.job("a", state: .queued)
        let b = Coordination.job("b", state: .queued)
        let c = Coordination.job("c", state: .queued)
        #expect(bridges[0].admit(request: Coordination.admissionRequest(for: a), live: []) == .admit)
        bridges[0].jobChanged(event: JobEvent(sequence: 1, job: a))
        #expect(bridges[1].admit(request: Coordination.admissionRequest(for: b), live: []) == .hold)
        #expect(bridges[2].admit(request: Coordination.admissionRequest(for: c), live: []) == .hold)
        bridges[2].jobChanged(event: JobEvent(sequence: 1, job: c))
        #expect(await Coordination.eventually { await coordinator.snapshot().heldJobIDs == ["c"] })
        bridges[0].jobChanged(event: JobEvent(sequence: 2, job: Coordination.job("a", state: .completed)))
        #expect(await Coordination.eventually { !(await coordinator.snapshot().liveJobIDs.contains("a")) })
        #expect(controls[2].released.isEmpty, "B's pending sequence precedes C even before its event arrives")
        bridges[1].jobChanged(event: JobEvent(sequence: 1, job: b))
        #expect(await Coordination.eventually { controls[1].released == ["b"] })
        #expect(controls[2].released.isEmpty)
        bridges[1].jobChanged(event: JobEvent(sequence: 2, job: Coordination.job("b", state: .completed)))
        #expect(await Coordination.eventually { controls[2].released == ["c"] })
    }

    @Test func normalPressureRecoveryStillHonorsAnEarlierPendingAdmission() async throws {
        let pressure = FakeMemoryPressureSource(.warning)
        let coordinator = ResourceCoordinator(profile: Coordination.higher, pressure: pressure, thermal: FakeThermalStateSource())
        let recorder = EventRecorder(coordinator)
        let controls = [FakeJobControl(), FakeJobControl(), FakeJobControl()]
        let bridges = controls.map { coordinator.attach(to: $0) }
        defer { bridges.forEach { $0.detach() } }
        for (index, id) in ["a", "b", "c"].enumerated() {
            let job = Coordination.job(id, state: .queued)
            #expect(bridges[index].admit(request: Coordination.admissionRequest(for: job), live: []) == (index == 0 ? .admit : .hold))
            if index != 1 { bridges[index].jobChanged(event: JobEvent(sequence: 1, job: job)) }
        }
        #expect(await Coordination.eventually { await coordinator.snapshot().heldJobIDs == ["c"] })
        pressure.set(.normal)
        #expect(await recorder.wait { $0.contains(.pressureChanged(.normal)) })
        #expect(controls[2].released.isEmpty)
        bridges[1].jobChanged(event: JobEvent(sequence: 1, job: Coordination.job("b", state: .queued)))
        #expect(await recorder.wait { events in
            events.compactMap { if case .jobReleased(let id) = $0 { id } else { nil } } == ["b", "c"]
        })
    }

    @Test func missingRegistrationExpiresAndWakesAnotherEnginesHeldJob() async throws {
        let coordinator = ResourceCoordinator(profile: Coordination.higher, pressure: FakeMemoryPressureSource(.warning),
                                              thermal: FakeThermalStateSource())
        let stale = FakeJobControl()
        let waiting = FakeJobControl()
        let bridgeA = EngineJobBridge(coordinator: coordinator, control: stale, admission: coordinator.admission,
                                      pendingAdmissionMaxAge: .milliseconds(100))
        bridgeA.start(control: stale)
        let bridgeB = coordinator.attach(to: waiting)
        defer { bridgeA.detach(); bridgeB.detach() }
        #expect(bridgeA.admit(request: Coordination.admissionRequest(for: Coordination.job("missing", state: .queued)), live: []) == .admit)
        let b = Coordination.job("b", state: .queued)
        #expect(bridgeB.admit(request: Coordination.admissionRequest(for: b), live: []) == .hold)
        bridgeB.jobChanged(event: JobEvent(sequence: 1, job: b))
        #expect(await Coordination.eventually { waiting.released == ["b"] })
        #expect(coordinator.admission.current.runningExportOrImportCount == 1, "only the real released B remains counted")
        #expect(stale.released.isEmpty)
    }

    @Test func aLateHeldEventAfterExpiryIsStillReleasedAfterCurrentWork() async throws {
        let coordinator = ResourceCoordinator(profile: Coordination.higher, pressure: FakeMemoryPressureSource(.warning),
                                              thermal: FakeThermalStateSource())
        let controls = [FakeJobControl(), FakeJobControl(), FakeJobControl()]
        let a = coordinator.attach(to: controls[0])
        let b = EngineJobBridge(coordinator: coordinator, control: controls[1], admission: coordinator.admission,
                                pendingAdmissionMaxAge: .milliseconds(100))
        b.start(control: controls[1])
        let c = coordinator.attach(to: controls[2])
        defer { a.detach(); b.detach(); c.detach() }
        let jobs = ["a", "b", "c"].map { Coordination.job($0, state: .queued) }
        #expect(a.admit(request: Coordination.admissionRequest(for: jobs[0]), live: []) == .admit)
        a.jobChanged(event: JobEvent(sequence: 1, job: jobs[0]))
        #expect(b.admit(request: Coordination.admissionRequest(for: jobs[1]), live: []) == .hold)
        #expect(c.admit(request: Coordination.admissionRequest(for: jobs[2]), live: []) == .hold)
        c.jobChanged(event: JobEvent(sequence: 1, job: jobs[2]))
        #expect(await Coordination.eventually { coordinator.admission.current.heldExportOrImportCount == 1 })
        a.jobChanged(event: JobEvent(sequence: 2, job: Coordination.job("a", state: .completed)))
        #expect(await Coordination.eventually { controls[2].released == ["c"] })
        b.jobChanged(event: JobEvent(sequence: 1, job: jobs[1]))
        #expect(await Coordination.eventually { await coordinator.snapshot().heldJobIDs == ["b"] })
        #expect(controls[1].released.isEmpty)
        c.jobChanged(event: JobEvent(sequence: 2, job: Coordination.job("c", state: .completed)))
        #expect(await Coordination.eventually { controls[1].released == ["b"] })
    }

    @Test func repeatedVisibleRendersCannotStarveAnExportOrCancelTheCanvas() async throws {
        let coordinator = ResourceCoordinator(profile: Coordination.higher, pressure: FakeMemoryPressureSource(.warning),
                                              thermal: FakeThermalStateSource())
        let control = FakeJobControl()
        let bridge = coordinator.attach(to: control)
        defer { bridge.detach() }
        bridge.jobChanged(event: JobEvent(sequence: 1, job: Coordination.job("render", kind: .terrainRender, state: .running)))
        let export = Coordination.job("export", state: .queued)
        let started = ContinuousClock.now
        #expect(bridge.admit(request: Coordination.admissionRequest(for: export), live: []) == .hold)
        bridge.jobChanged(event: JobEvent(sequence: 2, job: export))
        #expect(await Coordination.eventually { await coordinator.snapshot().heldJobIDs == ["export"] })
        #expect(control.released.isEmpty)
        // Render progress updates keep coming, but do not reset the export's deadline.
        for sequence in UInt64(3)...5 {
            bridge.jobChanged(event: JobEvent(sequence: sequence, job: Coordination.job("render", kind: .terrainRender, state: .running)))
            try await Task.sleep(for: .milliseconds(50))
        }
        #expect(control.released.isEmpty)
        #expect(await Coordination.eventually { control.released == ["export"] })
        #expect(started.duration(to: .now) >= ResourceCoordinator.renderHoldLimit)
        #expect(control.cancelled.isEmpty)
        #expect(coordinator.admission.current.runningTerrainRenderCount == 1)
        let second = Coordination.job("second", state: .queued)
        #expect(bridge.admit(request: Coordination.admissionRequest(for: second), live: []) == .hold)
        bridge.jobChanged(event: JobEvent(sequence: 6, job: second))
        #expect(await Coordination.eventually { await coordinator.snapshot().heldJobIDs == ["second"] })
        try await Task.sleep(for: .milliseconds(1100))
        #expect(control.released == ["export"], "the bound bypasses terrain, never a running export")
        bridge.jobChanged(event: JobEvent(sequence: 7, job: Coordination.job("export", state: .completed)))
        #expect(await Coordination.eventually { control.released == ["export", "second"] })
    }
}
