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

/// What the admission hook decides from: the coordinator refreshes pressure, declared
/// bytes and budget; the job counts are process-wide, summed over every attached bridge
/// (one per open document) by `AdmissionBox`. Read under the registry lock without
/// touching the engine or awaiting the actor.
public struct AdmissionSnapshot: Sendable, Equatable {
    public var pressure: MemoryPressureLevel
    public var thermal: ThermalStateLevel
    public var declaredBytes: Int64
    public var budgetBytes: Int64
    /// Exports and imports in flight in this process: admitted (or released) and not yet
    /// ended, so also one that has not reported `running` yet.
    public var runningExportOrImportCount: Int
    /// Mirrored terrain renders running (or cancelling) in this process.
    public var runningTerrainRenderCount: Int
    /// Exports and imports the hook held and the coordinator has not released, process-wide,
    /// including one whose `queued` event has not arrived yet (#565).
    public var heldExportOrImportCount: Int

    public init(pressure: MemoryPressureLevel, declaredBytes: Int64, budgetBytes: Int64, runningExportOrImportCount: Int,
                runningTerrainRenderCount: Int = 0, heldExportOrImportCount: Int = 0,
                thermal: ThermalStateLevel = .nominal) {
        self.pressure = pressure
        self.thermal = thermal
        self.declaredBytes = declaredBytes
        self.budgetBytes = budgetBytes
        self.runningExportOrImportCount = runningExportOrImportCount
        self.runningTerrainRenderCount = runningTerrainRenderCount
        self.heldExportOrImportCount = heldExportOrImportCount
    }
}

/// The admission policy, pure so it is tested as a table. It is process-wide: the counts
/// in `snapshot` cover every open document, so at warning pressure one heavy job runs in
/// the whole app, not one per document.
///
/// - An inline job (it runs inside an engine call, under the engine lock) is admitted
///   unless pressure is critical, then refused; it is never held, since holding it would
///   block every engine call (`Engine.cancelJob` included).
/// - Any other job: refused at critical pressure; held at warning pressure while an
///   export, an import or a terrain render is in flight (one heavy job at a time), or
///   while an earlier export or import is still held: no job passes a held one (#565);
///   otherwise admitted. The coordinator releases held jobs, oldest first and across
///   documents, once nothing heavy is in flight (in both its own view and this
///   snapshot's) or pressure returns to normal.
///
/// Mirrored terrain renders never reach the hook: the session inserts them in
/// `reconcile_terrain_jobs` without `admit`, and the render controller's own
/// `WaitingForCapacity` scheduling decides when they run. The coordinator counts the
/// running ones (a running render holds exports and imports at warning until it ends; this
/// rule is provisional until the owner rules on the #325 terrain-render hook) and offers them
/// as `.waitForJob` choices; it never holds, refuses or cancels a render itself, and
/// nothing reserves `.terrainRender` yet. A caller that must stop one uses
/// `EngineJobBridge.cancel(jobID:)` (`Engine.cancelJob`). Scheduling renders against
/// model work and declaring terrain and render reservations at their call sites is
/// #329's and M6 #70's (renderer and database budgets).
public enum AdmissionDecider {
    public static let criticalReason = "memory pressure critical: retry when it eases or cancel running work"

    public static func decide(_ request: JobAdmissionRequest, live: [JobRecord], snapshot: AdmissionSnapshot) -> Admission {
        if snapshot.pressure == .critical { return .refuse(reason: criticalReason) }
        if request.inline { return .admit }
        let heavy = max(snapshot.runningExportOrImportCount, live.filter { $0.kind.isHeavy && $0.state.isRunning }.count)
        let terrain = max(snapshot.runningTerrainRenderCount,
                          live.filter { $0.kind == .terrainRender && $0.state.isRunning }.count)
        if snapshot.pressure == .warning || snapshot.thermal >= .serious,
           heavy + terrain + snapshot.heldExportOrImportCount > 0 { return .hold }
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

/// The admission inputs shared by every bridge: the coordinator's part (pressure,
/// declared bytes, budget) and each bridge's in-flight counts, summed process-wide.
final class AdmissionBox: Sendable {
    private struct Counts {
        var heavy: Int
        var terrain: Int
        /// Held exports and imports, also those whose `queued` event has not arrived.
        var held: Int
        var oldestHeldSequence: UInt64?
    }

    private struct State {
        var base: AdmissionSnapshot
        var counts: [EngineJobBridge.ID: Counts] = [:]
        var nextSequence: UInt64 = 0
    }

    private let value: Mutex<State>

    init(_ snapshot: AdmissionSnapshot) { value = Mutex(State(base: snapshot)) }

    var current: AdmissionSnapshot { value.withLock { Self.snapshot($0) } }

    private static func snapshot(_ state: State) -> AdmissionSnapshot {
        var snapshot = state.base
        snapshot.runningExportOrImportCount = state.counts.values.reduce(0) { $0 + $1.heavy }
        snapshot.runningTerrainRenderCount = state.counts.values.reduce(0) { $0 + $1.terrain }
        snapshot.heldExportOrImportCount = state.counts.values.reduce(0) { $0 + $1.held }
        return snapshot
    }

    /// Decide from the process-wide snapshot and, for an export or import, count it for
    /// `id` in the same critical section: in flight when admitted, held when held. So two
    /// engines registering at once cannot both see nothing in flight, and a registration
    /// cannot pass one held an instant earlier on another engine. The bridge's next
    /// `setCounts` includes it.
    struct Decision: Sendable {
        let admission: Admission
        let sequence: UInt64
        let admittedAt: ContinuousClock.Instant
    }

    /// The minimum includes held requests whose first event has not arrived. An actor
    /// cannot release a later known job while an earlier engine's inbox is delayed.
    var oldestHeldSequence: UInt64? {
        value.withLock { $0.counts.values.compactMap(\.oldestHeldSequence).min() }
    }

    func admit(_ id: EngineJobBridge.ID, heavy: Bool, decide: (AdmissionSnapshot) -> Admission) -> Decision {
        value.withLock { state in
            let decision = decide(Self.snapshot(state))
            state.nextSequence += 1
            let sequence = state.nextSequence
            if heavy {
                let empty = Counts(heavy: 0, terrain: 0, held: 0, oldestHeldSequence: nil)
                switch decision {
                case .admit: state.counts[id, default: empty].heavy += 1
                case .hold:
                    state.counts[id, default: empty].held += 1
                    let old = state.counts[id]?.oldestHeldSequence ?? sequence
                    state.counts[id]?.oldestHeldSequence = min(old, sequence)
                case .refuse: break
                }
            }
            return Decision(admission: decision, sequence: sequence, admittedAt: .now)
        }
    }

    /// The coordinator's part; the job counts stay the bridges'.
    func set(_ snapshot: AdmissionSnapshot) {
        value.withLock { state in
            state.base.pressure = snapshot.pressure
            state.base.thermal = snapshot.thermal
            state.base.declaredBytes = snapshot.declaredBytes
            state.base.budgetBytes = snapshot.budgetBytes
        }
    }

    func setCounts(_ id: EngineJobBridge.ID, heavy: Int, terrain: Int, held: Int, oldestHeldSequence: UInt64?) {
        value.withLock { state in
            if heavy == 0, terrain == 0, held == 0 {
                state.counts.removeValue(forKey: id)
            } else {
                state.counts[id] = Counts(heavy: heavy, terrain: terrain, held: held, oldestHeldSequence: oldestHeldSequence)
            }
        }
    }

    func remove(_ id: EngineJobBridge.ID) {
        _ = value.withLock { $0.counts.removeValue(forKey: id) }
    }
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
        case event(JobEvent, held: Bool, admission: AdmissionBox.Decision?)
        case admissionsChanged
        case refused(JobKind, String)
        case detached
    }

    private struct State {
        weak var control: (any JobControl)?
        var attached = true
        /// Admitted requests awaiting their first event. Expiration removes their
        /// admission counts and wakes the coordinator, even with no later callback.
        var pendingAdmissions: [PendingAdmission] = []
        /// A bounded tombstone retains whether a late queued event was held. It never
        /// counts as in flight or blocks another engine while its event is missing.
        var expiredAdmissions: [PendingAdmission] = []
        var expiryTask: Task<Void, Never>?
        var heldAdmissions: [String: AdmissionBox.Decision] = [:]
        /// Live jobs this bridge has seen; terminal ones leave.
        var live: Set<String> = []
        /// Exports and imports the hook held and the coordinator has not released.
        var held: Set<String> = []
        /// Exports and imports in flight: admitted or released and not ended, whether or
        /// not they reported `running` yet (a released job stays `queued` until its runner
        /// wakes, and counts from the release on).
        var inFlight: Set<String> = []
        /// Running (or cancelling) mirrored terrain renders.
        var terrainRunning: Set<String> = []
        var observers: [any JobObserver] = []

        /// Admitted heavy requests whose job has not reported yet count as in flight too.
        var heavyCount: Int {
            inFlight.count + pendingAdmissions.filter { !$0.held && $0.request.kind.isHeavy }.count
        }

        /// Held exports and imports, also a held request whose `queued` event has not
        /// arrived: otherwise a registration in that gap would pass it (#565).
        var heldCount: Int {
            held.count + pendingAdmissions.filter { $0.held && $0.request.kind.isHeavy }.count
        }
    }

    private struct PendingAdmission: Sendable {
        let request: JobAdmissionRequest
        let decision: AdmissionBox.Decision
        var held: Bool { decision.admission == .hold }
    }

    static let pendingAdmissionLimit = 64
    static let pendingAdmissionMaxAge = Duration.seconds(5)
    private let pendingMaxAge: Duration
    public let id = ID(rawValue: UUID())
    private let state: Mutex<State>
    private let admission: AdmissionBox
    private let inbox: AsyncStream<Message>.Continuation

    init(coordinator: ResourceCoordinator, control: any JobControl, admission: AdmissionBox,
         pendingAdmissionMaxAge: Duration = EngineJobBridge.pendingAdmissionMaxAge) {
        self.admission = admission
        self.pendingMaxAge = pendingAdmissionMaxAge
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

    deinit {
        state.withLock { $0.expiryTask?.cancel() }
        admission.remove(id)
        inbox.finish()
    }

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

    /// Give the engine's slots back and stop forwarding. Idempotent. The coordinator then
    /// releases every job it still holds for this engine (nobody would release them
    /// otherwise, and a job not started from the UI has no Cancel to end it): from here
    /// on that engine's jobs are admitted without coordination.
    public func detach() {
        let control: (any JobControl)? = state.withLock { state in
            guard state.attached else { return nil }
            state.attached = false
            state.observers = []
            state.expiryTask?.cancel()
            state.expiryTask = nil
            return state.control
        }
        admission.remove(id)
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

    // MARK: - Coordinator bookkeeping

    /// The coordinator is about to release `jobID`: it counts as in flight from now,
    /// before it reports `running`, so neither a new registration nor the next release
    /// sees the gap.
    func markReleased(_ jobID: String) {
        update { state in
            state.held.remove(jobID)
            state.heldAdmissions.removeValue(forKey: jobID)
            state.inFlight.insert(jobID)
        }
    }

    /// The release found nothing to release (cancelled meanwhile, or its session gone):
    /// it is not in flight.
    func forget(_ jobID: String) {
        update { state in
            state.held.remove(jobID)
            state.heldAdmissions.removeValue(forKey: jobID)
            state.inFlight.remove(jobID)
        }
    }

    /// Mutate the state and publish this bridge's counts, under one lock so the counts
    /// never go backwards across concurrent callbacks.
    private func update(_ body: (inout State) -> Void) {
        state.withLock { state in
            body(&state)
            publish(state)
        }
    }

    private func publish(_ state: State) {
        guard state.attached else { return }
        let pending = state.pendingAdmissions.filter(\.held).map { $0.decision.sequence }
        let reported = state.heldAdmissions.values.map(\.sequence)
        admission.setCounts(id, heavy: state.heavyCount, terrain: state.terrainRunning.count,
                            held: state.heldCount, oldestHeldSequence: (pending + reported).min())
    }

    // MARK: - Engine callbacks (registry lock held)

    public func admit(request: JobAdmissionRequest, live: [JobRecord]) -> Admission {
        let decision = state.withLock { state -> Admission in
            guard state.attached else { return .admit }
            expire(&state, now: .now)
            let decision = admission.admit(id, heavy: request.kind.isHeavy) { snapshot in
                AdmissionDecider.decide(request, live: live, snapshot: snapshot)
            }
            switch decision.admission {
            case .hold, .admit:
                state.pendingAdmissions.append(PendingAdmission(request: request, decision: decision))
                if state.pendingAdmissions.count > Self.pendingAdmissionLimit {
                    rememberExpired(state.pendingAdmissions.removeFirst(), in: &state)
                }
                publish(state)
                scheduleExpiration(&state)
            case .refuse: break
            }
            return decision.admission
        }
        // Expiration/overflow may free a slot on another engine with no further event.
        inbox.yield(.admissionsChanged)
        if case .refuse(let reason) = decision { inbox.yield(.refused(request.kind, reason)) }
        return decision
    }

    private func rememberExpired(_ pending: PendingAdmission, in state: inout State) {
        state.expiredAdmissions.append(pending)
        if state.expiredAdmissions.count > Self.pendingAdmissionLimit { state.expiredAdmissions.removeFirst() }
    }

    private func expire(_ state: inout State, now: ContinuousClock.Instant) {
        while let first = state.pendingAdmissions.first,
              first.decision.admittedAt.duration(to: now) >= pendingMaxAge {
            rememberExpired(state.pendingAdmissions.removeFirst(), in: &state)
        }
    }

    /// One weakly capturing timer per bridge, bounded by the first pending request's
    /// age. It never calls an engine while an admission/registry callback is locked.
    private func scheduleExpiration(_ state: inout State) {
        guard state.expiryTask == nil, let first = state.pendingAdmissions.first else { return }
        let deadline = first.decision.admittedAt + pendingMaxAge
        state.expiryTask = Task { [weak self] in
            do { try await Task.sleep(until: deadline, clock: ContinuousClock()) }
            catch { return }
            self?.expirePendingAdmissions()
        }
    }

    private func expirePendingAdmissions() {
        state.withLock { state in
            state.expiryTask = nil
            guard state.attached else { return }
            expire(&state, now: .now)
            publish(state)
            scheduleExpiration(&state)
        }
        inbox.yield(.admissionsChanged)
    }

    public func jobChanged(event: JobEvent) {
        let job = event.job
        let (forward, held, stamp, observers) = state.withLock { state -> (Bool, Bool, AdmissionBox.Decision?, [any JobObserver]) in
            guard state.attached else { return (false, false, nil, []) }
            var stamp: AdmissionBox.Decision?
            if !state.live.contains(job.id) {
                if job.kind != .terrainRender, job.state == .queued {
                    if let index = state.pendingAdmissions.firstIndex(where: { Self.matches($0.request, job) }) {
                        stamp = state.pendingAdmissions[index].decision
                        for earlier in state.pendingAdmissions.prefix(index) { rememberExpired(earlier, in: &state) }
                        state.pendingAdmissions.removeSubrange(...index)
                    } else if let index = state.expiredAdmissions.firstIndex(where: { Self.matches($0.request, job) }) {
                        stamp = state.expiredAdmissions.remove(at: index).decision
                    }
                }
                if !job.state.isTerminal {
                    state.live.insert(job.id)
                    if job.kind.isHeavy {
                        if stamp?.admission == .hold {
                            state.held.insert(job.id)
                            state.heldAdmissions[job.id] = stamp
                        } else { state.inFlight.insert(job.id) }
                    }
                }
            } else if job.state.isTerminal {
                state.live.remove(job.id)
            }
            if job.state.isTerminal {
                state.held.remove(job.id)
                state.heldAdmissions.removeValue(forKey: job.id)
                state.inFlight.remove(job.id)
            } else if job.kind.isHeavy, job.state.isRunning {
                state.held.remove(job.id)
                state.heldAdmissions.removeValue(forKey: job.id)
                state.inFlight.insert(job.id)
            }
            if job.kind == .terrainRender, job.state.isRunning {
                state.terrainRunning.insert(job.id)
            } else { state.terrainRunning.remove(job.id) }
            publish(state)
            return (true, stamp?.admission == .hold, stamp, state.observers)
        }
        guard forward else { return }
        for observer in observers { observer.jobChanged(event: event) }
        inbox.yield(.event(event, held: held, admission: stamp))
    }

    static func matches(_ request: JobAdmissionRequest, _ job: JobRecord) -> Bool {
        request.kind == job.kind && request.label == job.label && request.operationId == job.operationId
            && request.idempotencyKey == job.idempotencyKey
    }
}
