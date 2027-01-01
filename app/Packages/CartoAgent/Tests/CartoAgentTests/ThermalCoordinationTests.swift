// Better Cartography — proprietary, see app/LICENSE.
import CartoEngine
import Foundation
import Synchronization
import Testing
@testable import CartoAgent
@testable import class CartoResources.SystemThermalStateSource
@testable import enum CartoResources.ThermalStateLevel

struct ThermalCoordinationTests {
    @Test(.timeLimit(.minutes(1))) func concurrentSystemCallbacksCannotPublishAStaleNominalLevel() async throws {
        let (source, stream) = try await Task.detached { try Self.concurrentlyChangedSource() }.value
        var iterator = stream.makeAsyncIterator()
        #expect(source.current == .critical)
        #expect(await iterator.next() == .nominal)
        #expect(await iterator.next() == .critical)
    }

    private static func concurrentlyChangedSource() throws -> (SystemThermalStateSource, AsyncStream<ThermalStateLevel>) {
        let center = NotificationCenter()
        let reader = Mutex((level: ThermalStateLevel.fair, blockNext: false))
        let firstEntered = DispatchSemaphore(value: 0)
        let continueFirst = DispatchSemaphore(value: 0)
        let source = SystemThermalStateSource(center: center) {
            let (value, blocked) = reader.withLock { state in
                let result = (state.level, state.blockNext)
                state.blockNext = false
                return result
            }
            if blocked {
                firstEntered.signal()
                continueFirst.wait()
            }
            return value
        }
        let stream = source.levels
        let callbacks = DispatchGroup()
        reader.withLock { $0.level = .nominal; $0.blockNext = true }
        callbacks.enter()
        DispatchQueue.global().async {
            center.post(name: ProcessInfo.thermalStateDidChangeNotification, object: nil)
            callbacks.leave()
        }
        defer { continueFirst.signal() }
        try #require(firstEntered.wait(timeout: .now() + 2) == .success)
        reader.withLock { $0.level = .critical }
        let secondStarted = DispatchSemaphore(value: 0)
        let secondFinished = DispatchSemaphore(value: 0)
        callbacks.enter()
        DispatchQueue.global().async {
            secondStarted.signal()
            center.post(name: ProcessInfo.thermalStateDidChangeNotification, object: nil)
            secondFinished.signal()
            callbacks.leave()
        }
        try #require(secondStarted.wait(timeout: .now() + 2) == .success)
        // With the old unlocked reader, callback B reaches the critical read while A
        // is gated, then A publishes stale nominal last. A serialized callback waits.
        _ = secondFinished.wait(timeout: .now() + .milliseconds(100))
        continueFirst.signal()
        try #require(callbacks.wait(timeout: .now() + 2) == .success)
        return (source, stream)
    }

    @Test func systemSourceSeedsAndDeliversIndependentThermalNotifications() async throws {
        for (system, expected) in [(ProcessInfo.ThermalState.nominal, ThermalStateLevel.nominal),
                                  (.fair, .fair), (.serious, .serious), (.critical, .critical)] {
            #expect(ThermalStateLevel.level(of: system) == expected)
        }
        let center = NotificationCenter()
        let level = Mutex(ThermalStateLevel.serious)
        var source: SystemThermalStateSource? = SystemThermalStateSource(center: center, read: { level.withLock { $0 } })
        weak var weakSource = source
        #expect(source?.current == .serious)
        var iterator = try #require(source?.levels).makeAsyncIterator()
        level.withLock { $0 = .critical }
        center.post(name: ProcessInfo.thermalStateDidChangeNotification, object: nil)
        #expect(await iterator.next() == .critical)
        #expect(source?.current == .critical)
        source = nil
        #expect(weakSource == nil, "the notification observer must not retain the source")
        #expect(await iterator.next() == nil)
    }

    @Test func nominalAndFairAllowBackgroundWorkAndSeriousIsASeparateRefusal() async throws {
        for level in [ThermalStateLevel.nominal, .fair, .serious, .critical] {
            let coordinator = ResourceCoordinator(profile: Coordination.higher, pressure: FakeMemoryPressureSource(),
                                                  thermal: FakeThermalStateSource(level))
            let text = ScriptedProvider(role: .text)
            await coordinator.register(text, role: .text)
            let snapshot = await coordinator.snapshot()
            #expect(snapshot.pressure == .normal && snapshot.thermal == level)
            #expect(coordinator.admission.current.thermal == level)
            if level < .serious {
                await coordinator.release(try await coordinator.acquireModel(role: .text, priority: .background))
                let reservation = try await coordinator.reserve(.init(kind: .preview, bytes: 1, priority: .background, label: "probe"))
                await coordinator.release(reservation)
            } else {
                let refusal = await #expect(throws: ResourceRefusal.self) {
                    try await coordinator.acquireModel(role: .text, priority: .background)
                }
                #expect(refusal?.reason == .thermal(level))
                #expect(refusal?.choices.contains(.retry) == true)
                let reservation = await #expect(throws: ResourceRefusal.self) {
                    try await coordinator.reserve(.init(kind: .preview, bytes: 1, priority: .background, label: "probe"))
                }
                #expect(reservation?.reason == .thermal(level))
            }
            // Thermal state never refuses user or visible work by itself.
            for priority in [WorkPriority.userRequest, .visibleUI] {
                await coordinator.release(try await coordinator.acquireModel(role: .text, priority: priority))
                let reservation = try await coordinator.reserve(.init(kind: .preview, bytes: 1, priority: priority, label: "visible"))
                await coordinator.release(reservation)
            }
        }
    }

    @Test func criticalStopsOnlyBackgroundAndNeverChangesResidentModelOrProfile() async throws {
        let thermal = FakeThermalStateSource()
        let coordinator = ResourceCoordinator(profile: Coordination.higher, pressure: FakeMemoryPressureSource(), thermal: thermal)
        let recorder = EventRecorder(coordinator)
        let text = ScriptedProvider(role: .text)
        await coordinator.register(text, role: .text)
        let background = try await coordinator.acquireModel(role: .text, priority: .background)
        let user = try await coordinator.acquireModel(role: .text, priority: .userRequest)
        let visible = try await coordinator.acquireModel(role: .text, priority: .visibleUI)
        let bg = try await coordinator.generate(Coordination.request(), lease: background)
        let userRun = try await coordinator.generate(Coordination.request(), lease: user)
        let visibleRun = try await coordinator.generate(Coordination.request(), lease: visible)
        #expect(await Coordination.eventually { text.active == 3 })

        thermal.set(.serious)
        #expect(await recorder.wait { $0.contains(.thermalChanged(.serious)) })
        let refusal = await #expect(throws: ResourceRefusal.self) {
            try await coordinator.generate(Coordination.request(), lease: background)
        }
        #expect(refusal?.reason == .thermal(.serious))
        #expect(!bg.isFinished && !userRun.isFinished && !visibleRun.isFinished)

        thermal.set(.critical)
        #expect(await recorder.wait { $0.contains(.generationCancelled(bg.id, reason: .thermal(.critical))) })
        await #expect(throws: CancellationError.self) { try await bg.result() }
        #expect(!userRun.isFinished && !visibleRun.isFinished)
        #expect(text.loads == 1 && text.unloads == 0)
        #expect(await coordinator.snapshot().profileID == Coordination.higher.id)
        #expect(!recorder.events.contains { if case .modelEvicted = $0 { true } else { false } })
        let recovery = try #require(recorder.events.compactMap { event -> ResourceRefusal? in
            if case .recoveryRequired(let refusal) = event, refusal.reason == .thermal(.critical) { return refusal }
            return nil
        }.last)
        #expect(recovery.choices.contains(.retry))
        let retry = await #expect(throws: ResourceRefusal.self) { try await coordinator.resolve(recovery, choice: .retry) }
        #expect(retry?.reason == .thermal(.critical))
        thermal.set(.fair)
        #expect(await recorder.wait { $0.contains(.thermalChanged(.fair)) })
        try await coordinator.resolve(recovery, choice: .retry)
        #expect(text.loads == 1 && text.unloads == 0, "retry must not replace/reload the user's model")
        let resumed = try await coordinator.generate(Coordination.request(), lease: background)
        coordinator.cancel(resumed)
        text.finish(userRun)
        text.finish(visibleRun)
        _ = try await userRun.result()
        _ = try await visibleRun.result()
    }

    @Test func thermalChangeIsAppliedWhileAModelLoadHoldsTheGate() async throws {
        let thermal = FakeThermalStateSource()
        let coordinator = ResourceCoordinator(profile: Coordination.higher, pressure: FakeMemoryPressureSource(), thermal: thermal)
        let recorder = EventRecorder(coordinator)
        let text = ScriptedProvider(role: .text)
        let gate = text.holdLoads()
        await coordinator.register(text, role: .text)
        let loading = Task { try await coordinator.acquireModel(role: .text, priority: .userRequest) }
        #expect(await recorder.wait { $0.contains { $0.isLoading(.text) } })
        thermal.set(.critical)
        #expect(await recorder.wait { $0.contains(.thermalChanged(.critical)) })
        #expect(await coordinator.snapshot().thermal == .critical)
        let refusal = await #expect(throws: ResourceRefusal.self) {
            try await coordinator.reserve(.init(kind: .preview, bytes: 1, priority: .background, label: "bg"))
        }
        #expect(refusal?.reason == .thermal(.critical))
        gate.open()
        await coordinator.release(try await loading.value)
        #expect(text.loads == 1 && text.unloads == 0)
    }

    @Test func aLateBackgroundLoadRetainsWeightsWithoutStartingNewGeneration() async throws {
        let thermal = FakeThermalStateSource()
        let coordinator = ResourceCoordinator(profile: Coordination.higher, pressure: FakeMemoryPressureSource(), thermal: thermal)
        let recorder = EventRecorder(coordinator)
        let text = ScriptedProvider(role: .text)
        let gate = text.holdLoads()
        await coordinator.register(text, role: .text)
        let loading = Task { try await coordinator.acquireModel(role: .text, priority: .background) }
        #expect(await recorder.wait { $0.contains { $0.isLoading(.text) } })
        thermal.set(.serious)
        #expect(await recorder.wait { $0.contains(.thermalChanged(.serious)) })
        gate.open()
        let refusal = await #expect(throws: ResourceRefusal.self) { try await loading.value }
        #expect(refusal?.reason == .thermal(.serious))
        #expect(text.loads == 1 && text.unloads == 0 && text.active == 0)
        let snapshot = await coordinator.snapshot()
        #expect(snapshot.leases.isEmpty && snapshot.residentModels[.text] == text.identity)
        #expect(snapshot.reservations.map(\.request.kind) == [.modelWeights(.text)])
        #expect(await recorder.wait { $0.contains { $0.isLoaded(.text) } })
    }

    @Test func seriousSerializesFurtherHeavyJobsWithoutCancellingRunningUserWork() async throws {
        let thermal = FakeThermalStateSource(.serious)
        let coordinator = ResourceCoordinator(profile: Coordination.higher, pressure: FakeMemoryPressureSource(), thermal: thermal)
        let recorder = EventRecorder(coordinator)
        let control = FakeJobControl()
        let bridge = coordinator.attach(to: control)
        let admission = try #require(control.admission)
        let first = Coordination.job("thermal-a", state: .queued)
        let second = Coordination.job("thermal-b", state: .queued)
        #expect(admission.admit(request: Coordination.admissionRequest(for: first), live: []) == .admit)
        bridge.jobChanged(event: JobEvent(sequence: 1, job: first))
        #expect(admission.admit(request: Coordination.admissionRequest(for: second), live: []) == .hold)
        bridge.jobChanged(event: JobEvent(sequence: 2, job: second))
        #expect(await recorder.wait { $0.contains { if case .jobHeld(jobID: second.id, reason: _) = $0 { true } else { false } } })
        #expect(recorder.events.contains {
            if case .jobHeld(jobID: second.id, reason: let reason) = $0 { return reason.contains("thermal state serious") }
            return false
        })
        #expect(control.released.isEmpty && control.cancelled.isEmpty)
        bridge.jobChanged(event: JobEvent(sequence: 3, job: Coordination.job(first.id, state: .completed)))
        #expect(await recorder.wait { $0.contains(.jobReleased(jobID: second.id)) })
        #expect(control.released == [second.id] && control.cancelled.isEmpty)
        thermal.set(.nominal)
        #expect(await recorder.wait { $0.contains(.thermalChanged(.nominal)) })
        #expect(await coordinator.snapshot().pressure == .normal)
        bridge.detach()
    }

    @Test func criticalMemoryStillUsesItsExistingRefusal() async throws {
        let coordinator = ResourceCoordinator(profile: Coordination.higher, pressure: FakeMemoryPressureSource(.critical),
                                              thermal: FakeThermalStateSource(.fair))
        let refusal = await #expect(throws: ResourceRefusal.self) {
            try await coordinator.reserve(.init(kind: .preview, bytes: 1, priority: .userRequest, label: "manual"))
        }
        #expect(refusal?.reason == .pressure(.critical))
        #expect(await coordinator.snapshot().thermal == .fair)
    }
}
