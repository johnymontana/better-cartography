// Better Cartography — proprietary, see app/LICENSE.
import CartoEngine
import Foundation
import FoundationModels
import Synchronization
@testable import CartoAgent

/// A latch: `wait()` returns once `open()` was called (before or after).
final class Latch: Sendable {
    private struct State {
        var open = false
        var waiters: [CheckedContinuation<Void, Never>] = []
    }

    private let state = Mutex(State())

    func open() {
        let waiters = state.withLock { state -> [CheckedContinuation<Void, Never>] in
            state.open = true
            defer { state.waiters = [] }
            return state.waiters
        }
        for waiter in waiters { waiter.resume() }
    }

    func wait() async {
        await withCheckedContinuation { continuation in
            let resumeNow = state.withLock { state -> Bool in
                if state.open { return true }
                state.waiters.append(continuation)
                return false
            }
            if resumeNow { continuation.resume() }
        }
    }
}

/// A provider whose load, unload and generations are counted, and whose generations end
/// only when the test finishes them or they are cancelled. It records an unload that
/// happens while one of its generations still runs (a coordinator invariant violation).
final class ScriptedProvider: AgentModelProvider {
    let identity: ModelIdentity
    let role: ModelRole

    private struct State {
        var loads = 0
        var unloads = 0
        var loaded = false
        var active = 0
        var unloadsWhileGenerating = 0
        var loadGate: Latch?
        var unloadGate: Latch?
        var unloading = false
        var loadFailure: ProviderError?
        var ignoresCancellation = false
        var generations: [GenerationHandle.ID: Latch] = [:]
    }

    private let state = Locked(State())

    init(role: ModelRole, repo: String? = nil, weightsBytes: Int64? = 1 << 30, kind: ProviderKind = .mlx,
         reference: ModelReference? = nil) {
        self.role = role
        self.identity = ModelIdentity(reference: reference ?? ModelReference(kind: kind, repo: repo ?? "test/\(role.rawValue)"),
                                      runtime: "scripted", weightsBytes: weightsBytes)
    }

    var loads: Int { state.withLock { $0.loads } }
    var unloads: Int { state.withLock { $0.unloads } }
    var isLoaded: Bool { state.withLock { $0.loaded } }
    var active: Int { state.withLock { $0.active } }
    var isUnloading: Bool { state.withLock { $0.unloading } }
    var unloadsWhileGenerating: Int { state.withLock { $0.unloadsWhileGenerating } }
    var generationsStarted: Int { state.withLock { $0.generations.count } }

    func finishAllGenerations() {
        for latch in state.withLock({ Array($0.generations.values) }) { latch.open() }
    }

    /// The next loads wait until the returned latch opens.
    func holdLoads() -> Latch {
        let latch = Latch()
        state.withLock { $0.loadGate = latch }
        return latch
    }

    func holdUnloads() -> Latch {
        let latch = Latch()
        state.withLock { $0.unloadGate = latch }
        return latch
    }

    func failLoads(_ error: ProviderError?) { state.withLock { $0.loadFailure = error } }

    /// Later generations ignore cancellation (an MLX call that cannot be interrupted):
    /// they end only through `finish(_:)`.
    func ignoreCancellation() { state.withLock { $0.ignoresCancellation = true } }

    /// Let a generation complete.
    func finish(_ handle: GenerationHandle) {
        state.withLock { $0.generations[handle.id] }?.open()
    }

    func availability() async -> ProviderAvailability { .available }

    func capabilityReport() async -> CapabilityReport {
        CapabilityReport(declared: ProviderCapabilities(toolCalling: true, guidedGeneration: true, vision: role == .vision, reasoning: false))
    }

    func load(progress: @Sendable @escaping (LoadProgress) -> Void) async throws {
        let (gate, failure) = state.withLock { ($0.loadGate, $0.loadFailure) }
        if let gate { await gate.wait() }
        if let failure { throw failure }
        progress(LoadProgress(stage: .loadingWeights, fraction: 0.5))
        progress(LoadProgress(stage: .ready, fraction: 1))
        state.withLock {
            $0.loads += 1
            $0.loaded = true
        }
    }

    func warmUp() async throws {}

    func unload() async {
        let gate = state.withLock { state in state.unloading = true; return state.unloadGate }
        if let gate { await gate.wait() }
        state.withLock {
            $0.unloading = false
            if $0.active > 0 { $0.unloadsWhileGenerating += 1 }
            $0.unloads += 1
            $0.loaded = false
        }
    }

    func generate(_ request: GenerationRequest) -> GenerationHandle {
        let latch = Latch()
        let stubborn = state.withLock { $0.ignoresCancellation }
        let handle = GenerationHandle.start { [state] _ in
            state.withLock { $0.active += 1 }
            defer { state.withLock { $0.active -= 1 } }
            if stubborn {
                await latch.wait()
                return GenerationResult(transcript: Transcript(entries: []), text: "done", total: .zero)
            }
            await withTaskCancellationHandler {
                await latch.wait()
            } onCancel: {
                latch.open()
            }
            try Task.checkCancellation()
            return GenerationResult(transcript: Transcript(entries: []), text: "done", total: .zero)
        }
        state.withLock { $0.generations[handle.id] = latch }
        return handle
    }

    var lifecycleEvents: AsyncStream<ProviderLifecycleEvent> { AsyncStream { $0.finish() } }
}

/// The engine's job slots, without an engine.
final class FakeJobControl: JobControl {
    private struct State {
        var observer: (any JobObserver)?
        var admission: (any JobAdmission)?
        var released: [String] = []
        var cancelled: [String] = []
        var notHeld: Set<String> = []
        var snapshot = JobAdmissionSnapshot(registryId: "test-registry", sequence: 0, closed: false, jobs: [])
        var snapshotReader: (@Sendable () -> JobAdmissionSnapshot)?
        var registrationOwner: UUID?
        var registrations: [FakeJobRegistration] = []
    }

    private let state = Mutex(State())

    var observer: (any JobObserver)? { state.withLock { $0.observer } }
    var admission: (any JobAdmission)? { state.withLock { $0.admission } }
    var released: [String] { state.withLock { $0.released } }
    var cancelled: [String] { state.withLock { $0.cancelled } }
    var registrations: [FakeJobRegistration] { state.withLock { $0.registrations } }
    func setAdmissionSnapshot(_ snapshot: JobAdmissionSnapshot) { state.withLock { $0.snapshot = snapshot } }
    func setSnapshotReader(_ reader: @escaping @Sendable () -> JobAdmissionSnapshot) { state.withLock { $0.snapshotReader = reader } }
    func jobAdmissionSnapshot() -> JobAdmissionSnapshot {
        let (reader, snapshot) = state.withLock { ($0.snapshotReader, $0.snapshot) }
        return reader?() ?? snapshot
    }

    /// `releaseJob` answers false for these (cancelled meanwhile).
    func markNotHeld(_ id: String) { state.withLock { _ = $0.notHeld.insert(id) } }

    func setJobObserver(observer: (any JobObserver)?) { state.withLock { $0.observer = observer } }

    func setJobAdmission(admission: (any JobAdmission)?) { state.withLock { $0.admission = admission } }

    func attachJobBridge(observer: any JobObserver, admission: any JobAdmission) -> any JobRegistration {
        let registration = FakeJobRegistration(control: self)
        state.withLock { state in
            state.registrationOwner = registration.id
            state.observer = observer
            state.admission = admission
            state.registrations.append(registration)
        }
        return registration
    }

    fileprivate func clearRegistration(_ id: UUID) {
        let callbacks = state.withLock { state -> ((any JobObserver)?, (any JobAdmission)?)? in
            guard state.registrationOwner == id else { return nil }
            state.registrationOwner = nil
            let callbacks = (state.observer, state.admission)
            state.observer = nil
            state.admission = nil
            return callbacks
        }
        withExtendedLifetime(callbacks) {}
    }

    func releaseJob(jobId: String) -> Bool {
        state.withLock { state in
            guard !state.notHeld.contains(jobId) else { return false }
            state.released.append(jobId)
            return true
        }
    }

    func cancelJob(jobId: String) throws -> Bool {
        state.withLock { $0.cancelled.append(jobId) }
        return true
    }
}

/// Explicit physical-ownership evidence, separate from the fake's logical job
/// snapshots. No real worker exists unless a test deliberately supplies one.
/// The weak control is assigned only during initialization; mutable evidence is
/// protected by Mutex, including reads from the bridge's background proof worker.
final class FakeJobRegistration: JobRegistration, @unchecked Sendable {
    private struct State {
        var retired = false
        var cleared = false
        var snapshots = [JobRetirementSnapshot(registryId: "test-registry", jobs: [], sequence: .max,
                                               physicalLiveJobIds: [], settled: true)]
        var reader: (@Sendable () -> [JobRetirementSnapshot])?
    }

    let id = UUID()
    private weak var control: FakeJobControl?
    private let state = Mutex(State())

    init(control: FakeJobControl) { self.control = control }
    var retired: Bool { state.withLock { $0.retired } }
    var cleared: Bool { state.withLock { $0.cleared } }
    func setSnapshots(_ snapshots: [JobRetirementSnapshot]) { state.withLock { $0.snapshots = snapshots } }
    func setReader(_ reader: @escaping @Sendable () -> [JobRetirementSnapshot]) { state.withLock { $0.reader = reader } }
    func retire() { state.withLock { $0.retired = true } }
    func clearHooks() -> Bool {
        guard jobRetirementSnapshots().allSatisfy({ $0.settled && $0.physicalLiveJobIds.isEmpty }) else { return false }
        state.withLock { $0.cleared = true }
        control?.clearRegistration(id)
        return true
    }
    func jobRetirementSnapshots() -> [JobRetirementSnapshot] {
        let (reader, snapshots) = state.withLock { ($0.reader, $0.snapshots) }
        return reader?() ?? snapshots
    }
    func jobAdmissionSnapshot() -> JobAdmissionSnapshot {
        control?.jobAdmissionSnapshot() ?? JobAdmissionSnapshot(registryId: "test-registry", sequence: 0, closed: true, jobs: [])
    }
    func releaseJob(jobId: String) -> Bool { control?.releaseJob(jobId: jobId) ?? false }
    func cancelJob(jobId: String) throws -> Bool { try control?.cancelJob(jobId: jobId) ?? false }
}

/// Every event of one coordinator, in order.
final class EventRecorder: Sendable {
    private let recorded = Locked<[CoordinatorEvent]>([])
    private let task: Task<Void, Never>

    init(_ coordinator: ResourceCoordinator) {
        let stream = coordinator.subscribe()
        let recorded = recorded
        task = Task {
            for await event in stream { recorded.withLock { $0.append(event) } }
        }
    }

    deinit { task.cancel() }

    var events: [CoordinatorEvent] { recorded.withLock { $0 } }

    /// True once `predicate` holds, false after `timeout`.
    func wait(timeout: Duration = .seconds(5), until predicate: ([CoordinatorEvent]) -> Bool) async -> Bool {
        let deadline = ContinuousClock.now + timeout
        while ContinuousClock.now < deadline {
            if predicate(events) { return true }
            try? await Task.sleep(for: .milliseconds(5))
        }
        return predicate(events)
    }

    func contains(_ event: CoordinatorEvent) -> Bool { events.contains(event) }
}

enum Coordination {
    /// The 16 GB policy with a short scheduling bound, so refusal paths finish quickly.
    static var sixteenGB: ResourceProfile {
        var profile = ResourceProfile.sixteenGB
        profile.targets.schedulingResponse = .milliseconds(300)
        return profile
    }

    static var higher: ResourceProfile {
        var profile = ResourceProfile.higher
        profile.targets.schedulingResponse = .milliseconds(300)
        return profile
    }

    static var fortyEightGB: ResourceProfile {
        var profile = ResourceProfile.fortyEightGB
        profile.targets.schedulingResponse = .milliseconds(300)
        return profile
    }

    static func request() -> GenerationRequest {
        GenerationRequest(prompt: Prompt("hello"))
    }

    static func job(_ id: String, kind: JobKind = .export, state: JobState, label: String? = nil) -> JobRecord {
        JobRecord(id: id, kind: kind, operationId: kind == .terrainRender ? nil : "export.raster.run", idempotencyKey: nil,
                  label: label ?? "Export \(id).png", state: state, cancelRequested: false, progress: nil, outputs: [],
                  resultJson: nil, diagnostic: nil, recoveryDirectory: nil)
    }

    static func admissionRequest(for job: JobRecord, inline: Bool = false) -> JobAdmissionRequest {
        JobAdmissionRequest(registryId: "test-registry", jobId: job.id,
                            kind: job.kind, operationId: job.operationId, idempotencyKey: job.idempotencyKey,
                            label: job.label, inline: inline)
    }

    /// Wait until `condition` holds (polling), false after `timeout`.
    static func eventually(timeout: Duration = .seconds(5), _ condition: () async -> Bool) async -> Bool {
        let deadline = ContinuousClock.now + timeout
        while ContinuousClock.now < deadline {
            if await condition() { return true }
            try? await Task.sleep(for: .milliseconds(5))
        }
        return await condition()
    }
}

extension CoordinatorEvent {
    var isLoading: Bool { if case .modelLoading = self { true } else { false } }

    func isLoading(_ role: ModelRole) -> Bool {
        if case .modelLoading(role, _) = self { true } else { false }
    }

    func isLoaded(_ role: ModelRole) -> Bool {
        if case .modelLoaded(role, _, _) = self { true } else { false }
    }

    var isRecoveryRequired: Bool { if case .recoveryRequired = self { true } else { false } }
}
