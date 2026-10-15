// Better Cartography — proprietary, see app/LICENSE.
import CartoEngine
import Foundation
import Synchronization
import Testing
@testable import CartoAgent

struct JobBridgeRetirementTests {
    private static func waitForGate(_ gate: DispatchSemaphore) async -> Bool {
        await withCheckedContinuation { continuation in
            DispatchQueue.global(qos: .utility).async {
                continuation.resume(returning: gate.wait(timeout: .now() + 5) == .success)
            }
        }
    }

    private final class Observer: JobObserver {
        private let value = Mutex<[JobEvent]>([])
        var events: [JobEvent] { value.withLock { $0 } }
        func jobChanged(event: JobEvent) { value.withLock { $0.append(event) } }
    }

    private static func snapshot(_ id: String = "test-registry", physical: [String], settled: Bool = true,
                                 jobs: [JobRecord] = []) -> JobRetirementSnapshot {
        JobRetirementSnapshot(registryId: id, jobs: jobs.map { JobAdmissionEntry(job: $0, held: false) },
                              sequence: .max, physicalLiveJobIds: physical, settled: settled)
    }

    private static func coordinator() -> ResourceCoordinator {
        ResourceCoordinator(profile: Coordination.higher, pressure: FakeMemoryPressureSource(.warning),
                            thermal: FakeThermalStateSource())
    }

    private static func running(_ id: String, on bridge: EngineJobBridge) {
        #expect(bridge.admit(request: Coordination.admissionRequest(for: Coordination.job(id, state: .queued)), live: []) == .admit)
        bridge.jobChanged(event: JobEvent(sequence: 1, job: Coordination.job(id, state: .queued)))
        bridge.jobChanged(event: JobEvent(sequence: 2, job: Coordination.job(id, state: .running)))
    }

    @Test func physicalSettlementNeverReportsAnUnfinishedAttachmentAsQuiescent() async throws {
        let coordinator = Self.coordinator()
        let control = FakeJobControl()
        let bridge = EngineJobBridge(coordinator: coordinator, control: control, admission: coordinator.admission)
        let before = await bridge.physicalSettlementSnapshot()
        #expect(!before.registrationReady && !before.isQuiescent && before.registries.isEmpty)
        bridge.start(control: control)
        defer { bridge.detach() }
        let registration = try #require(control.registrations.first)
        registration.setSnapshots([Self.snapshot(physical: [], settled: false)])
        #expect(!(await bridge.physicalSettlementSnapshot()).isQuiescent)
        registration.setSnapshots([Self.snapshot(physical: ["issued"], jobs: [Coordination.job("issued", state: .unknownEffect)]),
                                   Self.snapshot("replacement-registry", physical: [])])
        let owned = await bridge.physicalSettlementSnapshot()
        #expect(owned.registrationReady && !owned.isQuiescent)
        #expect(owned.registries.count == 2 && owned.registries[0].physicalLiveJobIDs == ["issued"])
        #expect(!registration.retired && !registration.cleared, "Reading settlement grants no cleanup authority")
        registration.setSnapshots([Self.snapshot(physical: [], jobs: [Coordination.job("issued", state: .unknownEffect)])])
        #expect((await bridge.physicalSettlementSnapshot()).isQuiescent)
        #expect(!registration.retired && !registration.cleared)
        bridge.detach()
        #expect(await Coordination.eventually { @Sendable in registration.cleared })
        let retired = await bridge.physicalSettlementSnapshot()
        #expect(retired.registrationReady && retired.isQuiescent)
        #expect(retired.registries.first?.registryID == "test-registry")
    }

    @MainActor @Test func closeAcknowledgesWhilePhysicalSnapshotIsBlockedAndKeepsIssuedAccounting() async throws {
        let coordinator = Self.coordinator()
        let controls = [FakeJobControl(), FakeJobControl()]
        let bridges = controls.map { coordinator.attach(to: $0) }
        defer { bridges.forEach { $0.detach() } }
        let registration = try #require(controls[0].registrations.first)
        let observer = Observer()
        bridges[0].add(observer: observer)
        Self.running("issued", on: bridges[0])
        let entered = DispatchSemaphore(value: 0)
        let returning = DispatchSemaphore(value: 0)
        defer { returning.signal() }
        let evidence = Mutex([Self.snapshot(physical: ["issued"], jobs: [Coordination.job("issued", state: .unknownEffect)])])
        let reads = Mutex(0)
        registration.setReader {
            let first = reads.withLock { value in value += 1; return value == 1 }
            if first {
                entered.signal()
                returning.wait()
            }
            return evidence.withLock { $0 }
        }
        let start = ContinuousClock.now
        bridges[0].detach()
        #expect(start.duration(to: .now) < Coordination.higher.targets.schedulingResponse)
        let enteredInTime = await Self.waitForGate(entered)
        #expect(enteredInTime)
        bridges[0].jobChanged(event: JobEvent(sequence: 3, job: Coordination.job("issued", state: .unknownEffect)))
        #expect(observer.events.count == 2)
        #expect(coordinator.admission.current.runningExportOrImportCount == 1)
        let waiting = Coordination.job("waiting", state: .queued)
        #expect(bridges[1].admit(request: Coordination.admissionRequest(for: waiting), live: []) == .hold)
        bridges[1].jobChanged(event: JobEvent(sequence: 1, job: waiting))
        #expect(await Coordination.eventually { @Sendable in await coordinator.snapshot().heldJobIDs == ["waiting"] })
        #expect(controls[1].released.isEmpty)
        #expect(!registration.cleared)
        evidence.withLock { $0 = [Self.snapshot(physical: [], jobs: [Coordination.job("issued", state: .unknownEffect)])] }
        returning.signal()
        #expect(await Coordination.eventually { @Sendable in registration.cleared && controls[1].released == ["waiting"] })
        #expect(coordinator.admission.current.runningExportOrImportCount == 1)
        #expect(controls[0].released.isEmpty, "Close never starts held or unissued work")
        #expect(observer.events.count == 2, "Closed UI receives no late status callbacks")
    }

    @Test func unknownOutcomeDoesNotReleaseAStillOwnedHandle() async throws {
        let coordinator = Self.coordinator()
        let controls = [FakeJobControl(), FakeJobControl()]
        let bridges = controls.map { coordinator.attach(to: $0) }
        defer { bridges.forEach { $0.detach() } }
        let registration = try #require(controls[0].registrations.first)
        registration.setSnapshots([Self.snapshot(physical: ["issued"], jobs: [Coordination.job("issued", state: .unknownEffect)])])
        Self.running("issued", on: bridges[0])
        bridges[0].jobChanged(event: JobEvent(sequence: 3, job: Coordination.job("issued", state: .unknownEffect)))
        let waiting = Coordination.job("waiting", state: .queued)
        #expect(bridges[1].admit(request: Coordination.admissionRequest(for: waiting), live: []) == .hold)
        bridges[1].jobChanged(event: JobEvent(sequence: 1, job: waiting))
        #expect(await Coordination.eventually { @Sendable in await coordinator.snapshot().heldJobIDs == ["waiting"] })
        #expect(coordinator.admission.current.runningExportOrImportCount == 1)
        #expect(controls[1].released.isEmpty)
        registration.setSnapshots([Self.snapshot(physical: [], jobs: [Coordination.job("issued", state: .unknownEffect)])])
        #expect(await Coordination.eventually { @Sendable in controls[1].released == ["waiting"] })
        #expect(!registration.cleared, "An open document retains its hook attachment")
    }

    @Test func onlyTheEvidenceSubscriberSurvivesCloseUntilActualCallbackSettlement() async throws {
        let coordinator = Self.coordinator()
        let control = FakeJobControl()
        let bridge = coordinator.attach(to: control)
        let registration = try #require(control.registrations.first)
        registration.setSnapshots([Self.snapshot(physical: ["issued"], jobs: [Coordination.job("issued", state: .unknownEffect)])])
        let ui = Observer(), evidence = Observer()
        bridge.add(observer: ui)
        bridge.add(observer: evidence, retainUntilSettlement: true)
        Self.running("issued", on: bridge)
        bridge.detach()
        bridge.jobChanged(event: JobEvent(sequence: 3, job: Coordination.job("issued", state: .unknownEffect)))
        #expect(ui.events.count == 2)
        #expect(evidence.events.last?.job.state == .unknownEffect)
        #expect(!registration.cleared)
        bridge.jobChanged(event: JobEvent(sequence: 4, job: Coordination.job("issued", state: .completed)))
        #expect(evidence.events.last?.job.state == .completed)
        #expect(ui.events.count == 2)
        registration.setSnapshots([Self.snapshot(physical: [], jobs: [Coordination.job("issued", state: .completed)])])
        #expect(await Coordination.eventually { @Sendable in registration.cleared })
        let count = evidence.events.count
        bridge.jobChanged(event: JobEvent(sequence: 5, job: Coordination.job("issued", state: .running)))
        #expect(evidence.events.count == count)
    }

    @Test func provisionalAdmissionRemainsUntilExactAbortEvenDuringRetirement() async throws {
        let coordinator = Self.coordinator()
        let control = FakeJobControl()
        let bridge = coordinator.attach(to: control)
        defer { bridge.detach() }
        let registration = try #require(control.registrations.first)
        registration.setSnapshots([Self.snapshot(physical: [], settled: false)])
        let request = Coordination.admissionRequest(for: Coordination.job("provisional", state: .queued))
        #expect(bridge.admit(request: request, live: []) == .admit)
        bridge.detach()
        #expect(coordinator.admission.current.runningExportOrImportCount == 1)
        #expect(!registration.cleared)
        bridge.registrationAborted(request: request)
        #expect(coordinator.admission.current.runningExportOrImportCount == 0)
        #expect(!registration.cleared, "The actual registration delivery is still settling")
        registration.setSnapshots([Self.snapshot(physical: [], settled: true)])
        #expect(await Coordination.eventually { @Sendable in registration.cleared })
    }

    @Test func oldCleanupCannotClearNewerSameRegistryHooksOrReservations() async throws {
        let coordinator = Self.coordinator()
        let control = FakeJobControl()
        let old = coordinator.attach(to: control)
        let oldRegistration = try #require(control.registrations.first)
        let entered = DispatchSemaphore(value: 0)
        let returning = DispatchSemaphore(value: 0)
        defer { returning.signal() }
        let reads = Mutex(0)
        oldRegistration.setReader {
            let first = reads.withLock { value in value += 1; return value == 1 }
            if first {
                entered.signal()
                returning.wait()
            }
            return [Self.snapshot(physical: [])]
        }
        old.detach()
        let enteredInTime = await Self.waitForGate(entered)
        #expect(enteredInTime)
        let fresh = coordinator.attach(to: control)
        defer { fresh.detach() }
        let freshRegistration = try #require(control.registrations.last)
        freshRegistration.setSnapshots([Self.snapshot(physical: ["fresh"], jobs: [Coordination.job("fresh", state: .running)])])
        Self.running("fresh", on: fresh)
        returning.signal()
        #expect(await Coordination.eventually { @Sendable in oldRegistration.cleared })
        #expect(ObjectIdentifier(try #require(control.observer)) == ObjectIdentifier(fresh))
        #expect(ObjectIdentifier(try #require(control.admission)) == ObjectIdentifier(fresh))
        #expect(coordinator.admission.current.runningExportOrImportCount == 1)
        old.registrationAborted(request: Coordination.admissionRequest(for: Coordination.job("fresh", state: .queued)))
        #expect(coordinator.admission.current.runningExportOrImportCount == 1)
        #expect(!freshRegistration.retired && !freshRegistration.cleared)
        freshRegistration.setSnapshots([Self.snapshot(physical: [])])
    }

    @Test func emptyReplacementCannotEraseAnOlderRegistryWorker() async throws {
        let coordinator = Self.coordinator()
        let control = FakeJobControl()
        let bridge = coordinator.attach(to: control)
        defer { bridge.detach() }
        let registration = try #require(control.registrations.first)
        Self.running("issued", on: bridge)
        registration.setSnapshots([Self.snapshot(physical: ["issued"], jobs: [Coordination.job("issued", state: .unknownEffect)]),
                                   Self.snapshot("replacement-registry", physical: [])])
        bridge.detach()
        bridge.jobChanged(event: JobEvent(sequence: 3, job: Coordination.job("issued", state: .unknownEffect)))
        #expect(coordinator.admission.current.runningExportOrImportCount == 1)
        #expect(!registration.cleared)
        registration.setSnapshots([Self.snapshot(physical: [], jobs: [Coordination.job("issued", state: .unknownEffect)]),
                                   Self.snapshot("replacement-registry", physical: [])])
        #expect(await Coordination.eventually { @Sendable in registration.cleared })
        #expect(coordinator.admission.current.runningExportOrImportCount == 0)
    }
}
