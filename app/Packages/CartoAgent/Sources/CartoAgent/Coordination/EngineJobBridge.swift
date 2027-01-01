// Better Cartography — proprietary, see app/LICENSE.
import CartoEngine
import CartoResources
import Foundation
import Synchronization

/// The engine calls the coordinator needs (#497's job registry, #325's admission
/// hook). `Engine` conforms; tests use a fake.
public protocol JobOperations: AnyObject, Sendable {
    func releaseJob(jobId: String) -> Bool
    func cancelJob(jobId: String) throws -> Bool
    func jobAdmissionSnapshot() -> JobAdmissionSnapshot
}

public protocol JobControl: JobOperations {
    func attachJobBridge(observer: any JobObserver, admission: any JobAdmission) -> any JobRegistration
}

/// One exact hook attachment. Retiring freezes its registry ownership without
/// waiting for an engine operation; later snapshots and cleanup stay on that owner.
public protocol JobRegistration: JobOperations {
    func retire()
    func clearHooks() -> Bool
    func jobRetirementSnapshots() -> [JobRetirementSnapshot]
}

extension Engine: JobControl {
    public func attachJobBridge(observer: any JobObserver, admission: any JobAdmission) -> any JobRegistration {
        attachJobRegistration(observer: observer, admission: admission)
    }
}

extension JobRegistrationControl: JobRegistration {}

/// Physical ownership evidence from this bridge's exact native attachment.
/// It conveys no invocation authority and never changes a logical job outcome.
public struct JobPhysicalSettlementSnapshot: Sendable, Equatable {
    public struct Registry: Sendable, Equatable {
        public var registryID: String
        public var sequence: UInt64
        public var physicalLiveJobIDs: [String]
        public var settled: Bool

        public init(registryID: String, sequence: UInt64, physicalLiveJobIDs: [String], settled: Bool) {
            self.registryID = registryID
            self.sequence = sequence
            self.physicalLiveJobIDs = physicalLiveJobIDs
            self.settled = settled
        }
    }

    public var registrationReady: Bool
    public var registries: [Registry]

    public init(registrationReady: Bool, registries: [Registry]) {
        self.registrationReady = registrationReady
        self.registries = registries
    }

    public var isQuiescent: Bool {
        registrationReady && !registries.isEmpty && registries.allSatisfy { $0.settled && $0.physicalLiveJobIDs.isEmpty }
    }

    fileprivate init(_ snapshots: [JobRetirementSnapshot]) {
        self.init(registrationReady: true, registries: snapshots.map {
            Registry(registryID: $0.registryId, sequence: $0.sequence,
                     physicalLiveJobIDs: $0.physicalLiveJobIds, settled: $0.settled)
        })
    }
}

/// What the admission hook decides from: the coordinator refreshes pressure, declared
/// bytes and budget; the job counts are process-wide, summed over every attached bridge
/// (one per open document) by `AdmissionBox`. Read under the registry lock without
/// touching the engine or awaiting the actor.
public struct AdmissionSnapshot: Sendable, Equatable {
    public var pressure: MemoryPressureLevel
    public var thermal: ThermalStateLevel
    public var declaredBytes: Int64
    public var budgetBytes: Int64
    /// Heavy jobs (export, import and terrain computation) in flight: admitted (or
    /// released) and not physically settled, including one not yet reported `running`.
    /// The original public field name is retained for source compatibility.
    public var runningExportOrImportCount: Int
    /// Mirrored terrain renders running (or cancelling) in this process.
    public var runningTerrainRenderCount: Int
    /// Heavy jobs the hook held and the coordinator has not released, process-wide,
    /// including one whose `queued` event has not arrived yet (#565).
    /// The original public field name is retained for source compatibility.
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
///   block ordinary engine invocation. Host registry cancellation stays outside that lock.
/// - Exports, imports and terrain computation are heavy. An admitted inline terrain
///   job counts too: a later worker must wait until its physical owner settles.
/// - Other heavy jobs refuse at critical pressure. At warning pressure or serious
///   thermal state, they hold behind running heavy jobs, visible terrain, or an
///   earlier held admission. Global admission stamps preserve FIFO across documents
///   even when queued callbacks arrive out of order. Running visible terrain may hold
///   the oldest heavy worker for at most one second; heavy workers remain serialized.
///
/// Terrain render jobs are mirrored from the native controller and never reach this
/// heavy-work hook. This policy never cancels the canvas or changes terrain quality.
/// Native terrain/preview byte reservations are implemented separately under #639.
/// Delayed registration evidence triggers an authoritative own-registry snapshot after
/// five seconds; age alone cannot erase a granted or already-running job. Closed or
/// replacement registry absence cannot prove completion.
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
    /// Shared heavy-work accounting, independent of whether this invocation is inline.
    /// Inline jobs cannot be held; they still block later workers until physical settlement.
    var isHeavy: Bool {
        switch self {
        case .export, .import, .terrain, .model: true
        case .terrainRender: false
        }
    }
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
        /// Held heavy jobs, also those whose `queued` event has not arrived.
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
        case attached(any JobOperations, EngineJobBridge)
        /// `held` when the admission hook held this (newly registered) job.
        case event(JobEvent, held: Bool, admission: AdmissionBox.Decision?)
        case admissionsChanged
        case registrationAbsent(String)
        case ownershipEnded(String)
        case refused(JobKind, String)
        case retiring
        case detached
    }

    private struct State {
        var registration: (any JobRegistration)?
        var starting = true
        var startupMessages: [Message] = []
        /// UI subscriptions end immediately at close. Registry accounting continues
        /// until a retirement snapshot proves no actual worker owns resources.
        var attached = true
        var accounting = true
        var retirementTask: Task<Void, Never>?
        /// A terminal/unknown record describes the logical outcome. A handle may
        /// still own an issued worker until its actual callback and drop finish.
        var physicalPending: Set<String> = []
        var registryIDs: [String: String] = [:]
        /// A retired sealed owner cannot issue later work. Keep only its compact
        /// final proof after hooks clear, without retaining arbitrary job payloads.
        var finalSettlement: JobPhysicalSettlementSnapshot?
        /// Age triggers authoritative reconciliation, never blind grant removal.
        var pendingAdmissions: [PendingAdmission] = []
        var expiryTask: Task<Void, Never>?
        var reconciling = false
        var nextReconcileAfter: ContinuousClock.Instant = .now
        var heldAdmissions: [String: AdmissionBox.Decision] = [:]
        var grants: [String: PendingAdmission] = [:]
        var uncertain: Set<String> = []
        /// Per-job epochs protect local release transitions, which emit no event.
        var nextEpoch: UInt64 = 0
        var epochs: [String: UInt64] = [:]
        var sequences: [String: UInt64] = [:]
        var terminalOrder: [String] = []
        /// Live jobs this bridge has seen; terminal ones leave.
        var live: Set<String> = []
        /// Heavy jobs the hook held and the coordinator has not released.
        var held: Set<String> = []
        /// Heavy jobs in flight: admitted or released and not physically settled, whether or
        /// not they reported `running` yet (a released job stays `queued` until its runner
        /// wakes, and counts from the release on).
        var inFlight: Set<String> = []
        /// Running (or cancelling) mirrored terrain renders.
        var terrainRunning: Set<String> = []
        var observers: [UUID: any JobObserver] = [:]
        var settlementObservers = Set<UUID>()

        /// Admitted heavy requests whose job has not reported yet count as in flight too.
        var heavyCount: Int {
            inFlight.count + pendingAdmissions.filter { !$0.held && $0.request.kind.isHeavy }.count
        }

        /// Held heavy jobs, also a held request whose `queued` event has not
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
        state = Mutex(State())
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
        state.withLock {
            $0.expiryTask?.cancel()
            $0.retirementTask?.cancel()
        }
        admission.remove(id)
        inbox.finish()
    }

    /// Take the engine's observer and admission slots.
    func start(control: any JobControl) {
        let registration = control.attachJobBridge(observer: self, admission: self)
        let retired = state.withLock { state in
            state.registration = registration
            // Callbacks may race the atomic hook installation. Publish the receipt
            // first, then their evidence, so the actor never loses an early job.
            inbox.yield(.attached(registration, self))
            for message in state.startupMessages { inbox.yield(message) }
            state.startupMessages.removeAll()
            state.starting = false
            return !state.attached
        }
        if retired { beginRetirement(registration) }
        else { beginOwnershipWatch(registration) }
    }

    /// Also hear every job event, on the engine's thread (same rules as the engine's
    /// observer: never call the engine synchronously).
    @discardableResult
    public func add(observer: any JobObserver, retainUntilSettlement: Bool = false) -> UUID {
        let id = UUID()
        state.withLock { state in
            if state.attached {
                state.observers[id] = observer
                if retainUntilSettlement { state.settlementObservers.insert(id) }
            }
        }
        return id
    }

    public func removeObserver(_ id: UUID) {
        let removed = state.withLock { state in
            state.settlementObservers.remove(id)
            return state.observers.removeValue(forKey: id)
        }
        withExtendedLifetime(removed) {}
    }

    /// Remove document UI listeners immediately. Issued work keeps its exact registry
    /// observation and admission counts until physical ownership has actually ended.
    /// No engine/session lock, registry read or hook cleanup runs on this caller.
    public func detach() {
        let detached = state.withLock { state -> ((any JobRegistration)?, [UUID: any JobObserver])? in
            guard state.attached else { return nil }
            state.attached = false
            let observers = state.observers.filter { !state.settlementObservers.contains($0.key) }
            state.observers = state.observers.filter { state.settlementObservers.contains($0.key) }
            if state.starting { state.startupMessages.append(.retiring) }
            else { inbox.yield(.retiring) }
            return (state.registration, observers)
        }
        if let registration = detached?.0 { beginRetirement(registration) }
        // Subscriber deinitializers may reenter this bridge. Their owners leave only
        // after the bridge mutex is released.
        withExtendedLifetime(detached?.1) {}
    }

    /// Cancel a job at once, without the coordinator: heavy computation through the
    /// registry, a terrain render through its controller (`Engine.cancelJob`).
    /// Acknowledgement alone never releases physical ownership or admission counts.
    public func cancel(jobID: String) throws -> Bool {
        guard let control = state.withLock({ $0.registration }) else { return false }
        return try control.cancelJob(jobId: jobID)
    }

    /// Internal scheduling diagnostic; observing it takes no engine/registry lock.
    var isReconciling: Bool { state.withLock { $0.reconciling } }

    /// Read actual worker/callback ownership without retiring this attachment.
    /// An unfinished attachment is never reported as an empty successful proof.
    /// Registry reads run off MainActor and cooperative executor workers.
    public func physicalSettlementSnapshot() async -> JobPhysicalSettlementSnapshot {
        let captured = state.withLock { state in (state.registration, state.finalSettlement, state.starting) }
        if let final = captured.1 { return final }
        guard !captured.2, let registration = captured.0 else {
            return JobPhysicalSettlementSnapshot(registrationReady: false, registries: [])
        }
        return JobPhysicalSettlementSnapshot(await Self.retirementSnapshots(registration))
    }

    private func send(_ message: Message) {
        state.withLock { state in
            if state.starting { state.startupMessages.append(message) }
            else { inbox.yield(message) }
        }
    }

    private func beginRetirement(_ registration: any JobRegistration) {
        // This freezes/seals only the captured owner. It is a tiny mirror gate;
        // snapshot reads and hook cleanup below run on background GCD workers.
        registration.retire()
        beginOwnershipWatch(registration)
    }

    private func beginOwnershipWatch(_ registration: any JobRegistration) {
        state.withLock { state in
            guard state.accounting, state.retirementTask == nil,
                  !state.attached || !state.physicalPending.isEmpty else { return }
            state.retirementTask = Task.detached(priority: .utility) { [self, registration] in
                while !Task.isCancelled {
                    let snapshots = await Self.retirementSnapshots(registration)
                    let progress = reconcilePhysicalOwnership(snapshots)
                    if progress == .readyToRetire,
                       await Self.clearRetiredHooks(registration) {
                        finishRetirement(snapshots)
                        return
                    }
                    if progress == .idle { return }
                    do { try await Task.sleep(for: .milliseconds(100)) }
                    catch { return }
                }
            }
        }
    }

    private static func retirementSnapshots(_ registration: any JobRegistration) async -> [JobRetirementSnapshot] {
        await withCheckedContinuation { continuation in
            DispatchQueue.global(qos: .utility).async {
                continuation.resume(returning: registration.jobRetirementSnapshots())
            }
        }
    }

    private static func clearRetiredHooks(_ registration: any JobRegistration) async -> Bool {
        await withCheckedContinuation { continuation in
            DispatchQueue.global(qos: .utility).async {
                continuation.resume(returning: registration.clearHooks())
            }
        }
    }

    private enum OwnershipProgress { case watching, idle, readyToRetire }

    private func finishRetirement(_ snapshots: [JobRetirementSnapshot]) {
        let finalSettlement = JobPhysicalSettlementSnapshot(snapshots)
        let observers = state.withLock { state in
            state.accounting = false
            state.expiryTask?.cancel()
            state.expiryTask = nil
            state.retirementTask = nil
            state.registration = nil
            state.finalSettlement = finalSettlement
            admission.remove(id)
            let observers = state.observers
            state.observers = [:]
            state.settlementObservers = []
            return observers
        }
        withExtendedLifetime(observers) {}
        send(.detached)
        inbox.finish()
    }

    private func reconcilePhysicalOwnership(_ snapshots: [JobRetirementSnapshot]) -> OwnershipProgress {
        var ended: [String] = []
        let progress = state.withLock { state -> OwnershipProgress in
            guard state.accounting else { return .idle }
            if !state.attached {
                for snapshot in snapshots {
                    for entry in snapshot.jobs where snapshot.physicalLiveJobIds.contains(entry.job.id) {
                        let job = entry.job
                        state.registryIDs[job.id] = snapshot.registryId
                        if job.kind.isHeavy,
                           !state.pendingAdmissions.contains(where: { $0.request.jobId == job.id }),
                           !state.held.contains(job.id) { state.inFlight.insert(job.id) }
                        if job.kind == .terrainRender, job.state.isRunning { state.terrainRunning.insert(job.id) }
                        state.physicalPending.insert(job.id)
                    }
                }
            }
            for id in state.physicalPending {
                let registryID = state.registryIDs[id]
                let matching = registryID.map { expected in snapshots.filter { $0.registryId == expected } } ?? snapshots
                guard !matching.isEmpty,
                      matching.allSatisfy({ !$0.physicalLiveJobIds.contains(id) }),
                      matching.contains(where: { $0.sequence >= (state.sequences[id] ?? 0) }) else { continue }
                remove(&state, id: id)
            }
            if !state.attached {
                // A sealed owner cannot register later. An authoritative settled
                // snapshot may therefore prove a provisional grant never issued,
                // even after session close suppressed its final observer delivery.
                for pending in state.pendingAdmissions {
                    let request = pending.request
                    guard let snapshot = snapshots.first(where: { $0.registryId == request.registryId }),
                          snapshot.settled, !snapshot.physicalLiveJobIds.contains(request.jobId) else { continue }
                    state.pendingAdmissions.removeAll { $0.request == request }
                    remove(&state, id: request.jobId)
                    ended.append(request.jobId)
                }
                for id in state.live {
                    let registryID = state.registryIDs[id]
                    let matching = registryID.map { expected in snapshots.filter { $0.registryId == expected } } ?? snapshots
                    guard !matching.isEmpty,
                          matching.allSatisfy({ $0.settled && !$0.physicalLiveJobIds.contains(id) }),
                          matching.contains(where: { $0.sequence >= (state.sequences[id] ?? 0) }) else { continue }
                    remove(&state, id: id)
                    ended.append(id)
                }
            }
            publish(state)
            let quiescent = !snapshots.isEmpty && snapshots.allSatisfy { $0.settled && $0.physicalLiveJobIds.isEmpty }
            if !state.attached, quiescent, state.pendingAdmissions.isEmpty,
               state.physicalPending.isEmpty, state.live.isEmpty {
                return .readyToRetire
            }
            if state.attached, state.physicalPending.isEmpty {
                state.retirementTask = nil
                return .idle
            }
            return .watching
        }
        for id in ended { send(.ownershipEnded(id)) }
        send(.admissionsChanged)
        return progress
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
            state.nextEpoch += 1
            state.epochs[jobID] = state.nextEpoch
        }
    }

    /// False may mean already released/running, not only cancelled. Retain its slot
    /// until an authoritative same-registry snapshot or terminal callback proves end.
    func releaseUncertain(_ jobID: String) {
        state.withLock { state in
            guard state.accounting else { return }
            state.uncertain.insert(jobID)
        }
        beginReconciliation()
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
        guard state.accounting else { return }
        let pending = state.pendingAdmissions.filter(\.held).map { $0.decision.sequence }
        let reported = state.heldAdmissions.values.map(\.sequence)
        admission.setCounts(id, heavy: state.heavyCount, terrain: state.terrainRunning.count,
                            held: state.heldCount, oldestHeldSequence: (pending + reported).min())
    }

    // MARK: - Engine callbacks (registry lock held)

    public func admit(request: JobAdmissionRequest, live: [JobRecord]) -> Admission {
        let decision = state.withLock { state -> Admission in
            guard state.attached else { return .refuse(reason: "document closed: no new job admission") }
            guard state.pendingAdmissions.count < Self.pendingAdmissionLimit else {
                return .refuse(reason: "pending registration limit reached: wait for job evidence or inspect the local registry")
            }
            let decision = admission.admit(id, heavy: request.kind.isHeavy) { snapshot in
                AdmissionDecider.decide(request, live: live, snapshot: snapshot)
            }
            switch decision.admission {
            case .hold, .admit:
                state.pendingAdmissions.append(PendingAdmission(request: request, decision: decision))
                publish(state)
                scheduleExpiration(&state)
            case .refuse: break
            }
            return decision.admission
        }
        if case .refuse(let reason) = decision { send(.refused(request.kind, reason)) }
        return decision
    }

    /// Actual engine evidence that this exact provisional admission never
    /// published. Runs without engine/registry locks and emits no terminal job.
    public func registrationAborted(request: JobAdmissionRequest) {
        let removed = state.withLock { state -> Bool in
            guard state.accounting, !state.live.contains(request.jobId), state.grants[request.jobId] == nil,
                  let index = state.pendingAdmissions.firstIndex(where: { $0.request == request }) else { return false }
            state.pendingAdmissions.remove(at: index)
            publish(state)
            return true
        }
        if removed { send(.admissionsChanged) }
    }

    private struct Candidate: Sendable {
        let grant: PendingAdmission
        let epoch: UInt64
        let pending: Bool
    }

    private func scheduleExpiration(_ state: inout State) {
        guard state.expiryTask == nil, !state.reconciling,
              let first = state.pendingAdmissions.first else { return }
        let deadline = max(first.decision.admittedAt + pendingMaxAge, state.nextReconcileAfter)
        state.expiryTask = Task { [weak self] in
            do { try await Task.sleep(until: deadline, clock: ContinuousClock()) }
            catch { return }
            self?.beginReconciliation()
        }
    }

    private func beginReconciliation() {
        let captured = state.withLock { state -> ((any JobOperations), [Candidate])? in
            state.expiryTask = nil
            guard state.accounting, !state.reconciling, let control = state.registration else { return nil }
            var candidates = state.pendingAdmissions.filter {
                $0.decision.admittedAt.duration(to: .now) >= pendingMaxAge
            }.map { Candidate(grant: $0, epoch: state.epochs[$0.request.jobId] ?? 0, pending: true) }
            candidates += state.uncertain.compactMap { id in
                state.grants[id].map { Candidate(grant: $0, epoch: state.epochs[id] ?? 0, pending: false) }
            }
            guard !candidates.isEmpty else { scheduleExpiration(&state); return nil }
            state.reconciling = true
            return (control, candidates)
        }
        guard let (control, candidates) = captured else { return }
        // Registry reads can wait behind admission callbacks. Never read under a
        // bridge lock or on a cooperative actor worker: that would invert locks.
        DispatchQueue.global(qos: .utility).async { [weak self] in
            let snapshot = control.jobAdmissionSnapshot()
            self?.reconciled(snapshot, candidates: candidates)
        }
    }

    private func reconciled(_ snapshot: JobAdmissionSnapshot, candidates: [Candidate]) {
        var forwarding: [(JobEvent, Bool, AdmissionBox.Decision, [any JobObserver])] = []
        var absent: [String] = []
        state.withLock { state in
            state.reconciling = false
            guard state.accounting else { return }
            for candidate in candidates {
                let request = candidate.grant.request
                let id = request.jobId
                guard request.registryId == snapshot.registryId,
                      (state.epochs[id] ?? 0) == candidate.epoch,
                      (state.sequences[id] ?? 0) <= snapshot.sequence else { continue }
                if candidate.pending {
                    guard state.pendingAdmissions.contains(where: { $0.decision.sequence == candidate.grant.decision.sequence }) else { continue }
                } else {
                    guard state.uncertain.contains(id) else { continue }
                }
                let entry = snapshot.jobs.first { $0.job.id == id }
                if snapshot.closed && (entry == nil || entry?.job.state == .unknownEffect) {
                    // Closing a registry can leave an already-started export working.
                    // Missing records in a replacement/closed registry cannot erase it.
                    continue
                }
                state.pendingAdmissions.removeAll { $0.decision.sequence == candidate.grant.decision.sequence }
                if let entry {
                    let event = JobEvent(sequence: snapshot.sequence, job: entry.job)
                    let isHeld = entry.held && entry.job.state == .queued
                    observe(&state, event: event, grant: candidate.grant, held: isHeld)
                    forwarding.append((event, isHeld, candidate.grant.decision, Array(state.observers.values)))
                } else {
                    // Matching open registry, read after atomic insertion, proves the
                    // registration absent or already ended and pruned. No fake terminal.
                    remove(&state, id: id)
                    state.nextEpoch += 1
                    state.epochs[id] = state.nextEpoch
                    state.sequences[id] = snapshot.sequence
                    state.terminalOrder.append(id)
                    trimTerminals(&state)
                    absent.append(id)
                }
                state.uncertain.remove(id)
            }
            publish(state)
            state.nextReconcileAfter = .now + pendingMaxAge
            scheduleExpiration(&state)
            if !state.uncertain.isEmpty, state.expiryTask == nil {
                let deadline = state.nextReconcileAfter
                state.expiryTask = Task { [weak self] in
                    do { try await Task.sleep(until: deadline, clock: ContinuousClock()) }
                    catch { return }
                    self?.beginReconciliation()
                }
            }
        }
        for (event, held, stamp, observers) in forwarding {
            for observer in observers { observer.jobChanged(event: event) }
            send(.event(event, held: held, admission: stamp))
        }
        for id in absent { send(.registrationAbsent(id)) }
        send(.admissionsChanged)
        if let registration = state.withLock({ $0.registration }) { beginOwnershipWatch(registration) }
    }

    private func remove(_ state: inout State, id: String) {
        state.physicalPending.remove(id)
        state.registryIDs.removeValue(forKey: id)
        state.live.remove(id)
        state.held.remove(id)
        state.heldAdmissions.removeValue(forKey: id)
        state.inFlight.remove(id)
        state.terrainRunning.remove(id)
        state.grants.removeValue(forKey: id)
        state.uncertain.remove(id)
    }

    private func trimTerminals(_ state: inout State) {
        while state.terminalOrder.count > Self.pendingAdmissionLimit {
            let old = state.terminalOrder.removeFirst()
            state.epochs.removeValue(forKey: old)
            state.sequences.removeValue(forKey: old)
        }
    }

    private func observe(_ state: inout State, event: JobEvent, grant: PendingAdmission?, held: Bool) {
        let job = event.job
        if let grant { state.registryIDs[job.id] = grant.request.registryId }
        state.nextEpoch += 1
        state.epochs[job.id] = state.nextEpoch
        state.sequences[job.id] = event.sequence
        if job.state.isTerminal {
            state.live.remove(job.id)
            if state.inFlight.contains(job.id) || state.terrainRunning.contains(job.id) || state.held.contains(job.id) {
                state.physicalPending.insert(job.id)
            } else {
                remove(&state, id: job.id)
            }
            state.terminalOrder.append(job.id)
            trimTerminals(&state)
        } else {
            state.live.insert(job.id)
            if let grant { state.grants[job.id] = grant }
            if job.kind.isHeavy {
                if held {
                    state.held.insert(job.id)
                    state.heldAdmissions[job.id] = grant?.decision
                    state.inFlight.remove(job.id)
                } else {
                    state.held.remove(job.id)
                    state.heldAdmissions.removeValue(forKey: job.id)
                    state.inFlight.insert(job.id)
                }
            }
            if job.kind == .terrainRender, job.state.isRunning { state.terrainRunning.insert(job.id) }
            else { state.terrainRunning.remove(job.id) }
        }
    }

    public func jobChanged(event: JobEvent) {
        let (forward, held, stamp, observers) = state.withLock { state -> (Bool, Bool, AdmissionBox.Decision?, [any JobObserver]) in
            guard state.accounting, (state.sequences[event.job.id] ?? 0) < event.sequence else { return (false, false, nil, []) }
            let index = state.pendingAdmissions.firstIndex { $0.request.jobId == event.job.id }
            let grant = index.map { state.pendingAdmissions.remove(at: $0) } ?? state.grants[event.job.id]
            let held = event.job.state == .queued && (grant?.held ?? state.held.contains(event.job.id))
            observe(&state, event: event, grant: grant, held: held)
            publish(state)
            return (true, held, grant?.decision, Array(state.observers.values))
        }
        guard forward else { return }
        for observer in observers { observer.jobChanged(event: event) }
        send(.event(event, held: held, admission: stamp))
        if let registration = state.withLock({ $0.registration }) { beginOwnershipWatch(registration) }
    }

}
