// Better Cartography — proprietary, see app/LICENSE.
import CartoEngine
import Foundation

/// The native source retains its selected coordinator for process lifetime.
/// Callbacks use its same Mutex ledger and never synchronously call the actor.
final class NativeResourceBridge: NativeResourceAdmission {
    private let owner: ResourceCoordinator
    private let ledger: ReservationLedger
    init(owner: ResourceCoordinator, ledger: ReservationLedger) { self.owner = owner; self.ledger = ledger }

    func reserve(request: NativeResourceRequest) -> NativeResourceDecision {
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
        let kind: ResourceKind = switch request.kind { case .preview: .preview; case .terrainRender: .terrainRender }
        switch ledger.reserveNative(ReservationRequest(kind: kind, bytes: bytes, priority: priority,
                                                        label: request.label), at: .now, scope: request.scopeId) {
        case .granted(let reservation):
            return .granted(leaseId: reservation.id.uuidString)
        case .refused(let refusal, let epoch):
            return .refused(reason: Self.message(refusal), capacityEpoch: epoch)
        }
    }
    func release(leaseId: String) { if let id = UUID(uuidString: leaseId) { ledger.release(id) } }
    func capacityEpoch(scopeId: UInt64) -> UInt64 { ledger.capacityEpoch(for: scopeId) }
    func setCapacityObserver(observer: any NativeResourceCapacityObserver) { ledger.setCapacityObserver(observer) }

    private static func message(_ refusal: ResourceRefusal) -> String {
        switch refusal.reason {
        case .pressure: "Memory pressure is elevated; close other work or retry when it eases"
        case .thermal: "The Mac is hot; allow it to cool and retry"
        case .budgetExceeded: "Shared resources are in use; unload a local model or retry when running work finishes"
        case .reservationLimit: "Too much rendering work is retained; close unused documents and retry"
        default: "Local resources are unavailable; retry when running work finishes"
        }
    }
}
