// Better Cartography — proprietary, see app/LICENSE.
import CartoEngine
import Foundation
import Testing
@testable import CartoAgent

struct AdmissionOrderTests {
    @Test func abortedUnpublishedAdmissionImmediatelyReleasesItsReservationAndFIFO() async throws {
        let coordinator = ResourceCoordinator(profile: Coordination.higher, pressure: FakeMemoryPressureSource(.warning),
                                              thermal: FakeThermalStateSource())
        let controls = [FakeJobControl(), FakeJobControl()]
        let bridges = controls.map { coordinator.attach(to: $0) }
        defer { bridges.forEach { $0.detach() } }
        let absent = Coordination.admissionRequest(for: Coordination.job("never-published", state: .queued))
        #expect(bridges[0].admit(request: absent, live: []) == .admit)
        let waiting = Coordination.job("waiting", state: .queued)
        #expect(bridges[1].admit(request: Coordination.admissionRequest(for: waiting), live: []) == .hold)
        bridges[1].jobChanged(event: JobEvent(sequence: 1, job: waiting))
        #expect(await Coordination.eventually { await coordinator.snapshot().heldJobIDs == ["waiting"] })
        bridges[0].registrationAborted(request: absent)
        #expect(await Coordination.eventually { controls[1].released == ["waiting"] })
        #expect(coordinator.admission.current.runningExportOrImportCount == 1)
        #expect(coordinator.admission.current.heldExportOrImportCount == 0)
        #expect(!(await coordinator.snapshot().liveJobIDs.contains("never-published")))
        #expect(controls[0].released.isEmpty && controls[0].cancelled.isEmpty)
    }

    @Test func lateAbortCannotClearAReusedDifferentRegistryRequestOrAnActualPublishedJob() async throws {
        let coordinator = ResourceCoordinator(profile: Coordination.higher, pressure: FakeMemoryPressureSource(),
                                              thermal: FakeThermalStateSource())
        let control = FakeJobControl()
        let bridge = coordinator.attach(to: control)
        defer { bridge.detach() }
        let registration = try #require(control.registrations.first)
        let job = Coordination.job("reused", state: .queued)
        let old = Coordination.admissionRequest(for: job)
        #expect(bridge.admit(request: old, live: []) == .admit)
        bridge.registrationAborted(request: old)
        #expect(coordinator.admission.current.runningExportOrImportCount == 0)
        var newer = old
        newer.registryId = "another-registry"
        newer.idempotencyKey = "another-run"
        #expect(bridge.admit(request: newer, live: []) == .admit)
        bridge.registrationAborted(request: old)
        #expect(coordinator.admission.current.runningExportOrImportCount == 1)
        registration.setSnapshots([JobRetirementSnapshot(registryId: newer.registryId, jobs: [], sequence: 2,
                                                         physicalLiveJobIds: [job.id], settled: true)])
        bridge.jobChanged(event: JobEvent(sequence: 1, job: job))
        bridge.registrationAborted(request: newer)
        #expect(coordinator.admission.current.runningExportOrImportCount == 1)
        bridge.jobChanged(event: JobEvent(sequence: 2, job: Coordination.job("reused", state: .completed)))
        #expect(coordinator.admission.current.runningExportOrImportCount == 1,
                "Logical completion cannot discard a still-owned handle")
        registration.setSnapshots([JobRetirementSnapshot(registryId: newer.registryId, jobs: [], sequence: 2,
                                                         physicalLiveJobIds: [], settled: true)])
        // Only the same captured registry can prove the handle's physical Drop;
        // the default fake's test-registry absence cannot settle another-registry.
        #expect(await Coordination.eventually { @Sendable in coordinator.admission.current.runningExportOrImportCount == 0 })
    }
    private static func wait(_ semaphore: DispatchSemaphore) -> Bool {
        semaphore.wait(timeout: .now() + 2) == .success
    }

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

    @Test func aRealHeldRegistrationSurvivesDelayedDeliveryAndPreservesFIFO() async throws {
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
        controls[1].setAdmissionSnapshot(JobAdmissionSnapshot(registryId: "test-registry", sequence: 10, closed: false,
                                                             jobs: [JobAdmissionEntry(job: jobs[1], held: true)]))
        #expect(a.admit(request: Coordination.admissionRequest(for: jobs[0]), live: []) == .admit)
        a.jobChanged(event: JobEvent(sequence: 1, job: jobs[0]))
        #expect(b.admit(request: Coordination.admissionRequest(for: jobs[1]), live: []) == .hold)
        #expect(c.admit(request: Coordination.admissionRequest(for: jobs[2]), live: []) == .hold)
        c.jobChanged(event: JobEvent(sequence: 1, job: jobs[2]))
        #expect(await Coordination.eventually { await coordinator.snapshot().heldJobIDs == ["b", "c"] })
        #expect(coordinator.admission.current.heldExportOrImportCount == 2)
        a.jobChanged(event: JobEvent(sequence: 2, job: Coordination.job("a", state: .completed)))
        #expect(await Coordination.eventually { controls[1].released == ["b"] })
        #expect(controls[2].released.isEmpty)
        b.jobChanged(event: JobEvent(sequence: 1, job: jobs[1])) // actual delayed old queued callback
        #expect(coordinator.admission.current.runningExportOrImportCount == 1)
        #expect(coordinator.admission.current.heldExportOrImportCount == 1)
        b.jobChanged(event: JobEvent(sequence: 11, job: Coordination.job("b", state: .completed)))
        #expect(await Coordination.eventually { controls[2].released == ["c"] })
    }

    @Test func aRealRunningRegistrationIsNeverExpiredByAge() async throws {
        let coordinator = ResourceCoordinator(profile: Coordination.higher, pressure: FakeMemoryPressureSource(.warning),
                                              thermal: FakeThermalStateSource())
        let first = FakeJobControl()
        let second = FakeJobControl()
        let a = EngineJobBridge(coordinator: coordinator, control: first, admission: coordinator.admission,
                                pendingAdmissionMaxAge: .milliseconds(100))
        a.start(control: first)
        let b = coordinator.attach(to: second)
        defer { a.detach(); b.detach() }
        first.setAdmissionSnapshot(JobAdmissionSnapshot(registryId: "test-registry", sequence: 10, closed: false,
                                                        jobs: [JobAdmissionEntry(job: Coordination.job("a", state: .running), held: false)]))
        #expect(a.admit(request: Coordination.admissionRequest(for: Coordination.job("a", state: .queued)), live: []) == .admit)
        let waiting = Coordination.job("b", state: .queued)
        #expect(b.admit(request: Coordination.admissionRequest(for: waiting), live: []) == .hold)
        b.jobChanged(event: JobEvent(sequence: 1, job: waiting))
        #expect(await Coordination.eventually { await coordinator.snapshot().liveJobIDs.contains("a") })
        #expect(second.released.isEmpty && coordinator.admission.current.runningExportOrImportCount == 1)
        a.jobChanged(event: JobEvent(sequence: 11, job: Coordination.job("a", state: .completed)))
        #expect(await Coordination.eventually { second.released == ["b"] })
    }

    @Test func aReplacementRegistryCannotProveAnOlderGrantedRequestAbsent() async throws {
        let coordinator = ResourceCoordinator(profile: Coordination.higher, pressure: FakeMemoryPressureSource(.warning),
                                              thermal: FakeThermalStateSource())
        let first = FakeJobControl()
        first.setAdmissionSnapshot(JobAdmissionSnapshot(registryId: "replacement", sequence: 10, closed: false, jobs: []))
        let a = EngineJobBridge(coordinator: coordinator, control: first, admission: coordinator.admission,
                                pendingAdmissionMaxAge: .milliseconds(50))
        a.start(control: first)
        defer { a.detach() }
        #expect(a.admit(request: Coordination.admissionRequest(for: Coordination.job("old", state: .queued)), live: []) == .admit)
        try await Task.sleep(for: .milliseconds(150))
        #expect(coordinator.admission.current.runningExportOrImportCount == 1)
        first.setAdmissionSnapshot(JobAdmissionSnapshot(registryId: "test-registry", sequence: 10, closed: true, jobs: []))
        try await Task.sleep(for: .milliseconds(150))
        #expect(coordinator.admission.current.runningExportOrImportCount == 1)
    }

    @Test func pendingSaturationRefusesWithoutDiscardingGrantedWork() async throws {
        let coordinator = ResourceCoordinator(profile: Coordination.higher, pressure: FakeMemoryPressureSource(),
                                              thermal: FakeThermalStateSource())
        let control = FakeJobControl()
        let bridge = coordinator.attach(to: control)
        defer { bridge.detach() }
        for index in 0..<EngineJobBridge.pendingAdmissionLimit {
            #expect(bridge.admit(request: Coordination.admissionRequest(for: Coordination.job("pending-\(index)", state: .queued)), live: []) == .admit)
        }
        let refused = bridge.admit(request: Coordination.admissionRequest(for: Coordination.job("overflow", state: .queued)), live: [])
        guard case .refuse(let reason) = refused else { Issue.record("overflow must refuse new work"); return }
        #expect(reason.contains("pending registration limit"))
        #expect(coordinator.admission.current.runningExportOrImportCount == EngineJobBridge.pendingAdmissionLimit)
    }

    @Test func aFalseReleaseForAlreadyRunningWorkKeepsItsSlot() async throws {
        let coordinator = ResourceCoordinator(profile: Coordination.higher, pressure: FakeMemoryPressureSource(.warning),
                                              thermal: FakeThermalStateSource())
        let control = FakeJobControl()
        let bridge = coordinator.attach(to: control)
        defer { bridge.detach() }
        #expect(bridge.admit(request: Coordination.admissionRequest(for: Coordination.job("a", state: .queued)), live: []) == .admit)
        bridge.jobChanged(event: JobEvent(sequence: 1, job: Coordination.job("a", state: .queued)))
        #expect(bridge.admit(request: Coordination.admissionRequest(for: Coordination.job("b", state: .queued)), live: []) == .hold)
        bridge.jobChanged(event: JobEvent(sequence: 2, job: Coordination.job("b", state: .queued)))
        #expect(await Coordination.eventually { await coordinator.snapshot().heldJobIDs == ["b"] })
        control.markNotHeld("b")
        control.setAdmissionSnapshot(JobAdmissionSnapshot(registryId: "test-registry", sequence: 10, closed: false,
                                                          jobs: [JobAdmissionEntry(job: Coordination.job("b", state: .running), held: false)]))
        bridge.jobChanged(event: JobEvent(sequence: 3, job: Coordination.job("a", state: .completed)))
        #expect(await Coordination.eventually { await coordinator.snapshot().heldJobIDs.isEmpty })
        #expect(coordinator.admission.current.runningExportOrImportCount == 1)
        #expect(bridge.admit(request: Coordination.admissionRequest(for: Coordination.job("c", state: .queued)), live: []) == .hold)
        bridge.jobChanged(event: JobEvent(sequence: 11, job: Coordination.job("c", state: .queued)))
        #expect(await Coordination.eventually { await coordinator.snapshot().heldJobIDs == ["c"] })
        #expect(control.released.isEmpty)
        bridge.jobChanged(event: JobEvent(sequence: 12, job: Coordination.job("b", state: .completed)))
        #expect(await Coordination.eventually { control.released == ["c"] })
    }

    @Test func aStaleHeldSnapshotCannotOverwriteALocalReleaseWithoutAnEvent() async throws {
        let coordinator = ResourceCoordinator(profile: Coordination.higher, pressure: FakeMemoryPressureSource(.warning),
                                              thermal: FakeThermalStateSource())
        let control = FakeJobControl()
        let bridge = coordinator.attach(to: control)
        defer { bridge.detach() }
        let entered = DispatchSemaphore(value: 0)
        let returning = DispatchSemaphore(value: 0)
        let finished = DispatchSemaphore(value: 0)
        defer { returning.signal() }
        let stale = JobAdmissionSnapshot(registryId: "test-registry", sequence: 2, closed: false,
                                         jobs: [JobAdmissionEntry(job: Coordination.job("b", state: .queued), held: true)])
        control.setSnapshotReader {
            entered.signal()
            returning.wait()
            finished.signal()
            return stale
        }
        #expect(bridge.admit(request: Coordination.admissionRequest(for: Coordination.job("a", state: .queued)), live: []) == .admit)
        bridge.jobChanged(event: JobEvent(sequence: 1, job: Coordination.job("a", state: .queued)))
        #expect(bridge.admit(request: Coordination.admissionRequest(for: Coordination.job("b", state: .queued)), live: []) == .hold)
        bridge.jobChanged(event: JobEvent(sequence: 2, job: Coordination.job("b", state: .queued)))
        control.markNotHeld("b")
        bridge.jobChanged(event: JobEvent(sequence: 3, job: Coordination.job("a", state: .completed)))
        #expect(await Task.detached { Self.wait(entered) }.value)
        // A release changes held->in-flight without an engine event/sequence change.
        bridge.markReleased("b")
        returning.signal()
        #expect(await Task.detached { Self.wait(finished) }.value)
        #expect(await Coordination.eventually { !bridge.isReconciling })
        #expect(coordinator.admission.current.runningExportOrImportCount == 1)
        #expect(coordinator.admission.current.heldExportOrImportCount == 0)
        #expect(await coordinator.snapshot().heldJobIDs.isEmpty)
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
