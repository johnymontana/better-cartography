// Better Cartography — proprietary, see app/LICENSE.
import CartoEngine
import Foundation

/// Callbacks share one synchronized ledger and never synchronously enter
/// an engine or actor. The engine retains its selected source for process life.
public final class NativeResourceBridge<Event: ReservationEvent>: NativeResourceAdmission {
    private let owner: (any Sendable)?
    private let ledger: ReservationLedger<Event>
    private let budgetMessage: String
    private let watches: [Task<Void, Never>]

    /// A coordinator that already monitors the inputs supplies its own ledger
    /// so concurrent reservations are charged against the same total.
    public init(owner: any Sendable, ledger: ReservationLedger<Event>, budgetMessage: String) {
        self.owner = owner
        self.ledger = ledger
        self.budgetMessage = budgetMessage
        watches = []
    }

    /// Standalone admission for a host with no assistant. Refresh the ledger
    /// when pressure or thermal state changes so idle refused work can retry.
    public init(profile: ResourceProfile, pressure: any MemoryPressureSource = SystemMemoryPressureSource(),
                thermal: any ThermalStateSource = SystemThermalStateSource()) where Event == NativeReservationEvent {
        owner = nil
        budgetMessage = "Shared resources are in use. Retry when running work finishes."
        let pressureChanges = pressure.levels
        let thermalChanges = thermal.levels
        let ledger = ReservationLedger<Event>(profile: profile, pressure: pressure, thermal: thermal,
                                              broadcaster: Broadcaster())
        self.ledger = ledger
        watches = [
            Task { for await _ in pressureChanges { _ = ledger.capacityEpoch } },
            Task { for await _ in thermalChanges { _ = ledger.capacityEpoch } },
        ]
    }

    deinit { for task in watches { task.cancel() } }

    public var capacityChanges: AsyncStream<UInt64> { ledger.capacityChanges }

    public func reserve(request: NativeResourceRequest) -> NativeResourceDecision {
        guard request.scopeId != 0 else {
            return .refused(reason: "Invalid native work identity", capacityEpoch: ledger.capacityEpoch)
        }
        guard let bytes = Int64(exactly: request.bytes) else {
            return .refused(reason: "The preview is too large; reduce the window or output size", capacityEpoch: ledger.capacityEpoch(for: request.scopeId))
        }
        let priority: WorkPriority = switch request.priority {
        case .visibleUi: .visibleUI
        case .userRequest: .userRequest
        case .background: .background
        }
        let kind: Event.Kind = switch request.kind { case .preview: .preview; case .terrainRender: .terrainRender }
        switch ledger.reserveNative(ReservationRequest(kind: kind, bytes: bytes, priority: priority,
                                                        label: request.label), at: .now, scope: request.scopeId) {
        case .granted(let reservation):
            return .granted(leaseId: reservation.id.uuidString)
        case .refused(let refusal, let epoch):
            return .refused(reason: message(refusal), capacityEpoch: epoch)
        }
    }
    public func release(leaseId: String) { if let id = UUID(uuidString: leaseId) { ledger.release(id) } }
    public func capacityEpoch(scopeId: UInt64) -> UInt64 { ledger.capacityEpoch(for: scopeId) }
    public func setCapacityObserver(observer: any NativeResourceCapacityObserver) { ledger.setCapacityObserver(observer) }

    private func message(_ refusal: ReservationProblem) -> String {
        switch refusal {
        case .pressure: "Memory pressure is elevated; close other work or retry when it eases"
        case .thermal: "The device is hot. Allow it to cool and retry."
        case .budgetExceeded: budgetMessage
        case .reservationLimit: "Too much rendering work is retained; close unused documents and retry"
        }
    }
}
