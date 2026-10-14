// Better Cartography — proprietary, see app/LICENSE.
import CartoEngine
import Dispatch
import Foundation
import Synchronization

/// One atomic check-and-reserve store for model weights, KV and native guards.
/// Native callbacks never await the coordinator actor or reenter an engine.
final class ReservationLedger: Sendable {
    static let reservationLimit = 8192
    enum NativeAttempt: Sendable { case granted(Reservation); case refused(ResourceRefusal, epoch: UInt64) }
    private struct Entry { let reservation: Reservation; let sequence: UInt64; let scope: UInt64 }
    private struct Recovery { let scope: UInt64; let epoch: UInt64 }
    private struct State {
        var profile: ResourceProfile
        var pressure: MemoryPressureLevel
        var thermal: ThermalStateLevel
        var entries: [UUID: Entry] = [:]
        var bytes: Int64 = 0
        var weights: Int64 = 0
        var kv: Int64 = 0
        var sequence: UInt64 = 0
        var epoch: UInt64 = 0
        var latestRecovery = Recovery(scope: 0, epoch: 0)
        var previousDifferentRecovery = Recovery(scope: 0, epoch: 0)
        var pressureChoices: [RecoveryChoice] = [.retry]
        var budgetChoices: [RecoveryChoice] = [.retry]
        var observer: (any NativeResourceCapacityObserver)?
        var wakeScheduled = false
        var lastPublishedEpoch: UInt64?
    }
    private let state: Mutex<State>
    private let pressureSource: any MemoryPressureSource
    private let thermalSource: any ThermalStateSource
    private let broadcaster: Broadcaster<CoordinatorEvent>
    private let capacityBroadcaster = Broadcaster<UInt64>()
    var capacityChanges: AsyncStream<UInt64> {
        capacityBroadcaster.stream(bufferingPolicy: .bufferingNewest(1))
    }
    private let wakeQueue = DispatchQueue(label: "com.bettercartography.native-resource-capacity")

    init(profile: ResourceProfile, pressure: any MemoryPressureSource, thermal: any ThermalStateSource,
         broadcaster: Broadcaster<CoordinatorEvent>) {
        pressureSource = pressure; thermalSource = thermal; self.broadcaster = broadcaster
        state = Mutex(State(profile: profile, pressure: pressure.current, thermal: thermal.current))
    }

    var reservations: [Reservation] {
        state.withLock { $0.entries.values.sorted { $0.sequence < $1.sequence }.map(\.reservation) }
    }
    var declaredBytes: Int64 { state.withLock { $0.bytes } }
    var weightsBytes: Int64 { state.withLock { $0.weights } }
    var kvBytes: Int64 { state.withLock { $0.kv } }
    var capacityEpoch: UInt64 {
        capacityEpoch(for: 0)
    }
    func capacityEpoch(for scope: UInt64) -> UInt64 {
        let (epoch, wake) = state.withLock { state in
            refreshInputs(&state)
            return (recoveryEpoch(state, excluding: scope), scheduleWake(&state))
        }
        enqueueWake(wake)
        return epoch
    }

    func update(profile: ResourceProfile, pressureChoices: [RecoveryChoice], budgetChoices: [RecoveryChoice]) {
        let wake = state.withLock { state in
            refreshInputs(&state)
            if state.profile != profile { state.profile = profile; advanceCapacity(&state, scope: 0) }
            state.pressureChoices = pressureChoices; state.budgetChoices = budgetChoices
            return scheduleWake(&state)
        }
        enqueueWake(wake)
    }

    func reserve(_ request: ReservationRequest, at instant: ContinuousClock.Instant) throws(ResourceRefusal) -> Reservation {
        let (result, _) = reserveAttempt(request, at: instant, scope: 0)
        return try result.get()
    }
    func reserveNative(_ request: ReservationRequest, at instant: ContinuousClock.Instant, scope: UInt64) -> NativeAttempt {
        let (result, epoch) = reserveAttempt(request, at: instant, scope: scope)
        switch result { case .success(let reservation): return .granted(reservation)
        case .failure(let refusal): return .refused(refusal, epoch: epoch) }
    }
    private func reserveAttempt(_ request: ReservationRequest, at instant: ContinuousClock.Instant, scope: UInt64)
        -> (Result<Reservation, ResourceRefusal>, UInt64) {
        let (result, epoch, wake) = state.withLock { state -> (Result<Reservation, ResourceRefusal>, UInt64, Bool) in
            refreshInputs(&state)
            let refusal = problem(request, state: state)
            if let refusal {
                if scope == 0 { broadcaster.send(.reservationRefused(request, refusal)) }
                return (.failure(refusal), recoveryEpoch(state, excluding: scope), scheduleWake(&state))
            }
            let reservation = Reservation(request: request, grantedAt: instant)
            state.sequence += 1
            state.entries[reservation.id] = Entry(reservation: reservation, sequence: state.sequence, scope: scope)
            let bytes = max(0, request.bytes)
            state.bytes += bytes
            if case .modelWeights = request.kind { state.weights += bytes }
            if case .kvCache = request.kind { state.kv += bytes }
            // Stream publication follows the mutation under this mutex;
            // AsyncStream yield does not execute a consumer synchronously.
            if scope == 0 { broadcaster.send(.reservationGranted(reservation)) }
            return (.success(reservation), recoveryEpoch(state, excluding: scope), scheduleWake(&state))
        }
        enqueueWake(wake)
        return (result, epoch)
    }

    @discardableResult func release(_ id: UUID) -> Bool {
        let (released, wake) = state.withLock { state -> (Bool, Bool) in
            guard let entry = state.entries.removeValue(forKey: id) else { return (false, false) }
            let request = entry.reservation.request
            let bytes = max(0, request.bytes)
            state.bytes -= bytes
            if case .modelWeights = request.kind { state.weights -= bytes }
            if case .kvCache = request.kind { state.kv -= bytes }
            advanceCapacity(&state, scope: entry.scope)
            if entry.scope == 0 { broadcaster.send(.reservationReleased(id)) }
            return (true, scheduleWake(&state))
        }
        enqueueWake(wake)
        return released
    }

    func setCapacityObserver(_ observer: any NativeResourceCapacityObserver) {
        let wake = state.withLock { state in
            state.observer = observer
            return scheduleWake(&state)
        }
        enqueueWake(wake)
    }

    private func problem(_ request: ReservationRequest, state: State) -> ResourceRefusal? {
        if state.thermal >= .serious, request.priority == .background {
            return ResourceRefusal(reason: .thermal(state.thermal), choices: state.pressureChoices)
        }
        if state.pressure == .critical, request.priority != .visibleUI {
            return ResourceRefusal(reason: .pressure(.critical), choices: state.pressureChoices)
        }
        if state.pressure == .warning, request.priority == .background {
            return ResourceRefusal(reason: .pressure(.warning), choices: state.pressureChoices)
        }
        if state.entries.count >= Self.reservationLimit {
            return ResourceRefusal(reason: .reservationLimit(limit: Self.reservationLimit), choices: state.budgetChoices)
        }
        let bytes = max(0, request.bytes)
        if case .modelWeights = request.kind,
           bytes > available(state.profile.weightsBudgetBytes, used: state.weights) {
            return ResourceRefusal(reason: .budgetExceeded(declared: state.weights, requested: bytes,
                                                          budget: state.profile.weightsBudgetBytes), choices: state.budgetChoices)
        }
        if case .kvCache = request.kind,
           bytes > available(state.profile.kvCacheBudgetBytes, used: state.kv) {
            return ResourceRefusal(reason: .budgetExceeded(declared: state.kv, requested: bytes,
                                                          budget: state.profile.kvCacheBudgetBytes), choices: state.budgetChoices)
        }
        if bytes > available(state.profile.declaredBudgetBytes, used: state.bytes) {
            return ResourceRefusal(reason: .budgetExceeded(declared: state.bytes, requested: bytes,
                                                          budget: state.profile.declaredBudgetBytes), choices: state.budgetChoices)
        }
        return nil
    }

    private func refreshInputs(_ state: inout State) {
        let pressure = pressureSource.current, thermal = thermalSource.current
        if state.pressure != pressure || state.thermal != thermal {
            state.pressure = pressure; state.thermal = thermal; advanceCapacity(&state, scope: 0)
        }
    }
    private func scheduleWake(_ state: inout State) -> Bool {
        guard state.observer != nil, !state.wakeScheduled, state.lastPublishedEpoch != state.epoch else { return false }
        state.wakeScheduled = true
        return true
    }
    private func enqueueWake(_ needed: Bool) {
        guard needed else { return }
        wakeQueue.async { [weak self] in self?.publishCapacity() }
    }
    private func publishCapacity() {
        let (observer, epoch) = state.withLock { state in
            state.wakeScheduled = false
            state.lastPublishedEpoch = state.epoch
            return (state.observer, state.epoch)
        }
        // Never on an allocation/guard-drop stack or beneath a store/native
        // lock. The native observer holds only weak live controller listeners.
        observer?.capacityChanged()
        capacityBroadcaster.send(epoch)
        broadcaster.send(.nativeCapacityChanged(epoch))
    }
    private func available(_ budget: Int64, used: Int64) -> Int64 { budget > used ? budget - used : 0 }
    private func advanceCapacity(_ state: inout State, scope: UInt64) {
        state.epoch += 1
        if state.latestRecovery.scope != scope { state.previousDifferentRecovery = state.latestRecovery }
        state.latestRecovery = Recovery(scope: scope, epoch: state.epoch)
    }
    private func recoveryEpoch(_ state: State, excluding scope: UInt64) -> UInt64 {
        if scope == 0 { return state.epoch }
        return state.latestRecovery.scope == scope ? state.previousDifferentRecovery.epoch : state.latestRecovery.epoch
    }
}
