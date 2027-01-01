// Better Cartography — proprietary, see app/LICENSE.
import CartoEngine
import Foundation
import Testing
@testable import CartoAgent
@testable import class CartoResources.SystemMemoryPressureSource

/// `SystemMemoryPressureSource` starts at the kernel's current level, so a coordinator
/// created under existing pressure reports it (#565).
struct MemoryPressureSeedTests {
    @Test func kernelPressureLevelsMapToDispatchLevels() {
        #expect(SystemMemoryPressureSource.level(ofKernelPressure: 1) == .normal)
        #expect(SystemMemoryPressureSource.level(ofKernelPressure: 2) == .warning)
        #expect(SystemMemoryPressureSource.level(ofKernelPressure: 4) == .critical)
        for unknown: Int32? in [0, 3, 8, -1, nil] {
            #expect(SystemMemoryPressureSource.level(ofKernelPressure: unknown) == .normal)
        }
    }

    @Test func aSystemSourceStartsAtTheKernelLevel() {
        #expect(SystemMemoryPressureSource(kernelPressure: { 2 }, monitorChanges: false).current == .warning)
        #expect(SystemMemoryPressureSource(kernelPressure: { 4 }, monitorChanges: false).current == .critical)
        #expect(SystemMemoryPressureSource(kernelPressure: { nil }, monitorChanges: false).current == .normal)
    }

    /// The real reader answers on this Mac (the value is whatever the system's level is).
    @Test(.enabled(if: SystemMemoryPressureSource.readKernelPressure() != nil,
                   "Kernel memory-pressure sysctl is unavailable on this host"))
    func theKernelReaderAnswers() {
        #expect(SystemMemoryPressureSource.readKernelPressure() != nil)
    }

    @Test func aCoordinatorCreatedUnderWarningPressureReportsIt() async throws {
        let coordinator = ResourceCoordinator(profile: Coordination.sixteenGB,
                                              pressure: SystemMemoryPressureSource(kernelPressure: { 2 }, monitorChanges: false), thermal: FakeThermalStateSource())
        let recorder = EventRecorder(coordinator)
        #expect(await coordinator.snapshot().pressure == .warning)
        #expect(coordinator.admission.current.pressure == .warning)
        let refusal = await #expect(throws: ResourceRefusal.self) {
            try await coordinator.reserve(ReservationRequest(kind: .preview, bytes: 1, priority: .background, label: "bg"))
        }
        #expect(refusal?.reason == .pressure(.warning))

        let engine = FakeJobControl()
        let bridge = coordinator.attach(to: engine)
        let admission = try #require(engine.admission)
        let first = Coordination.job("first", state: .queued)
        let second = Coordination.job("second", state: .queued)
        #expect(admission.admit(request: Coordination.admissionRequest(for: first), live: []) == .admit)
        #expect(admission.admit(request: Coordination.admissionRequest(for: second), live: []) == .hold)
        try await Task.sleep(for: .milliseconds(30))
        #expect(!recorder.events.contains { if case .pressureChanged = $0 { true } else { false } })
        bridge.detach()
    }

    @Test func aCoordinatorCreatedUnderCriticalPressureRefusesJobs() async throws {
        let coordinator = ResourceCoordinator(profile: Coordination.sixteenGB,
                                              pressure: SystemMemoryPressureSource(kernelPressure: { 4 }, monitorChanges: false), thermal: FakeThermalStateSource())
        #expect(await coordinator.snapshot().pressure == .critical)
        let engine = FakeJobControl()
        let bridge = coordinator.attach(to: engine)
        let admission = try #require(engine.admission)
        let export = Coordination.job("e", state: .queued)
        #expect(admission.admit(request: Coordination.admissionRequest(for: export), live: [])
            == .refuse(reason: AdmissionDecider.criticalReason))
        bridge.detach()
    }
}
