// Better Cartography — proprietary, see app/LICENSE.
import CartoEngine
import Foundation
import Synchronization

/// The engine calls the coordinator needs (#497's job registry, #325's admission
/// hook). `Engine` conforms; tests use a fake.
public protocol JobControl: AnyObject, Sendable {
    func setJobObserver(observer: JobObserver?)
    func setJobAdmission(admission: JobAdmission?)
    func releaseJob(jobId: String) -> Bool
    func cancelJob(jobId: String) throws -> Bool
}

extension Engine: JobControl {}

/// What the admission hook decides from: refreshed by the coordinator (pressure,
/// declared bytes, budget) and by the bridge (running exports and imports), read under
/// the registry lock without touching the engine or awaiting the actor.
public struct AdmissionSnapshot: Sendable, Equatable {
    public var pressure: MemoryPressureLevel
    public var declaredBytes: Int64
    public var budgetBytes: Int64
    public var runningExportOrImportCount: Int

    public init(pressure: MemoryPressureLevel, declaredBytes: Int64, budgetBytes: Int64, runningExportOrImportCount: Int) {
        self.pressure = pressure
        self.declaredBytes = declaredBytes
        self.budgetBytes = budgetBytes
        self.runningExportOrImportCount = runningExportOrImportCount
    }
}

/// The admission policy, pure so it is tested as a table.
///
/// - An inline job (it runs inside an engine call, under the engine lock) is admitted
///   unless pressure is critical, then refused; it is never held, since holding it would
///   block every engine call (`Engine.cancelJob` included).
/// - Any other job: refused at critical pressure; held at warning pressure while an
///   export or import runs (one heavy job at a time); otherwise admitted. The
///   coordinator releases held jobs when the running one ends or pressure returns to
///   normal.
///
/// Mirrored terrain renders never reach the hook: the session inserts them in
/// `reconcile_terrain_jobs` without `admit`, and the render controller's own
/// `WaitingForCapacity` scheduling decides when they run. The coordinator only records
/// them as live jobs: no rule here holds, refuses or cancels a terrain render, and
/// nothing reserves `.terrainRender` yet. A caller that must stop one uses
/// `EngineJobBridge.cancel(jobID:)` (`Engine.cancelJob`). Declaring terrain and render
/// reservations at their call sites is M6 #70's (renderer and database budgets).
public enum AdmissionDecider {
    public static let criticalReason = "memory pressure critical: retry when it eases or cancel running work"

    public static func decide(_ request: JobAdmissionRequest, live: [JobRecord], snapshot: AdmissionSnapshot) -> Admission {
        if snapshot.pressure == .critical { return .refuse(reason: criticalReason) }
        if request.inline { return .admit }
        let running = max(snapshot.runningExportOrImportCount, live.filter { $0.kind.isHeavy && $0.state.isRunning }.count)
        if snapshot.pressure == .warning, running > 0 { return .hold }
        return .admit
    }
}

extension JobKind {
    /// Exports and imports: the jobs admission may hold.
    var isHeavy: Bool { self == .export || self == .import }
}

extension JobState {
    var isRunning: Bool { self == .running || self == .cancelling }
    var isTerminal: Bool {
        switch self {
        case .completed, .failed, .cancelled, .unknownEffect: true
        case .queued, .running, .cancelling: false
        }
    }
}

/// The coordinator's admission inputs, shared by every bridge.
final class AdmissionBox: Sendable {
    private let value: Mutex<AdmissionSnapshot>

    init(_ snapshot: AdmissionSnapshot) { value = Mutex(snapshot) }

    var current: AdmissionSnapshot { value.withLock { $0 } }

    func set(_ snapshot: AdmissionSnapshot) { value.withLock { $0 = snapshot } }
}

/// One engine's connection to the coordinator: its job observer and its admission hook
/// (#325). `ResourceCoordinator.attach(to:)` makes it; the caller retains it and calls
/// `detach()` when the document closes.
///
/// The engine has one observer slot and one admission slot, both taken here; others
/// (#329's runner) subscribe through `add(observer:)`. Both callbacks run on the
/// engine's thread, under the registry lock and possibly the engine lock: they decide
/// from snapshots, never call the engine, and forward to the coordinator through one
/// ordered queue, so the actor sees events in sequence order.
public final class EngineJobBridge: JobObserver, JobAdmission, Sendable {
    public struct ID: Hashable, Sendable {
        public let rawValue: UUID
    }

    enum Message: Sendable {
        case attached(any JobControl, EngineJobBridge)
        /// `held` when the admission hook held this (newly registered) job.
        case event(JobEvent, held: Bool)
        case refused(JobKind, String)
        case detached
    }

    private struct State {
        weak var control: (any JobControl)?
        var attached = true
        /// Every request answered `.admit` or `.hold` (both register), waiting for its
        /// job's first event, in admission order: admission and insertion happen under one
        /// registry lock and events are delivered in sequence order, and terrain renders
        /// never pass through `admit`, so the first `queued` event of each new export or
        /// import id is the head's. Matching (kind, label, operation, key) only guards
        /// against a stale head: an entry whose event never came (the bridge attached
        /// mid-registration, a session replaced between admission and delivery) is
        /// dropped when a later entry matches, so it never wedges later holds.
        var pendingAdmissions: [(request: JobAdmissionRequest, held: Bool)] = []
        /// Live jobs this bridge has seen; terminal ones leave.
        var live: Set<String> = []
        /// Running (or cancelling) exports and imports.
        var running: Set<String> = []
        var observers: [any JobObserver] = []
    }

    static let pendingAdmissionLimit = 64
    public let id = ID(rawValue: UUID())
    private let state: Mutex<State>
    private let admission: AdmissionBox
    private let inbox: AsyncStream<Message>.Continuation

    init(coordinator: ResourceCoordinator, control: any JobControl, admission: AdmissionBox) {
        self.admission = admission
        var initial = State()
        initial.control = control
        state = Mutex(initial)
        let (stream, continuation) = AsyncStream.makeStream(of: Message.self, bufferingPolicy: .unbounded)
        inbox = continuation
        let id = self.id
        Task {
            for await message in stream {
                await coordinator.bridgeMessage(id, message)
            }
        }
    }

    deinit { inbox.finish() }

    /// Take the engine's observer and admission slots.
    func start(control: any JobControl) {
        inbox.yield(.attached(control, self))
        control.setJobObserver(observer: self)
        control.setJobAdmission(admission: self)
    }

    /// Also hear every job event, on the engine's thread (same rules as the engine's
    /// observer: never call the engine synchronously).
    public func add(observer: any JobObserver) {
        state.withLock { $0.observers.append(observer) }
    }

    /// Give the engine's slots back and stop forwarding. Idempotent.
    public func detach() {
        let control: (any JobControl)? = state.withLock { state in
            guard state.attached else { return nil }
            state.attached = false
            state.observers = []
            return state.control
        }
        guard let control else { return }
        control.setJobObserver(observer: nil)
        control.setJobAdmission(admission: nil)
        inbox.yield(.detached)
        inbox.finish()
    }

    /// Cancel a job at once, without the coordinator: exports and imports through the
    /// registry, a terrain render through its controller (`Engine.cancelJob`).
    public func cancel(jobID: String) throws -> Bool {
        guard let control = state.withLock({ $0.control }) else { return false }
        return try control.cancelJob(jobId: jobID)
    }

    // MARK: - Engine callbacks (registry lock held)

    public func admit(request: JobAdmissionRequest, live: [JobRecord]) -> Admission {
        var snapshot = admission.current
        let attached = state.withLock { state -> Bool in
            snapshot.runningExportOrImportCount = state.running.count
            return state.attached
        }
        guard attached else { return .admit }
        let decision = AdmissionDecider.decide(request, live: live, snapshot: snapshot)
        switch decision {
        case .hold, .admit:
            state.withLock { state in
                state.pendingAdmissions.append((request, decision == .hold))
                // Bounded: an entry older than this many registrations is stale.
                if state.pendingAdmissions.count > Self.pendingAdmissionLimit { state.pendingAdmissions.removeFirst() }
            }
        case .refuse(let reason): inbox.yield(.refused(request.kind, reason))
        }
        return decision
    }

    public func jobChanged(event: JobEvent) {
        let job = event.job
        let (forward, held, observers) = state.withLock { state -> (Bool, Bool, [any JobObserver]) in
            guard state.attached else { return (false, false, []) }
            var held = false
            if !state.live.contains(job.id) {
                if job.kind != .terrainRender, job.state == .queued,
                   let index = state.pendingAdmissions.firstIndex(where: { Self.matches($0.request, job) }) {
                    held = state.pendingAdmissions[index].held
                    state.pendingAdmissions.removeSubrange(...index)
                }
                if !job.state.isTerminal { state.live.insert(job.id) }
            } else if job.state.isTerminal {
                state.live.remove(job.id)
            }
            if job.kind.isHeavy, job.state.isRunning { state.running.insert(job.id) } else { state.running.remove(job.id) }
            return (true, held, state.observers)
        }
        guard forward else { return }
        for observer in observers { observer.jobChanged(event: event) }
        inbox.yield(.event(event, held: held))
    }

    static func matches(_ request: JobAdmissionRequest, _ job: JobRecord) -> Bool {
        request.kind == job.kind && request.label == job.label && request.operationId == job.operationId
            && request.idempotencyKey == job.idempotencyKey
    }
}
