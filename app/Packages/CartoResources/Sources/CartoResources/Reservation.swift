// Better Cartography — proprietary, see app/LICENSE.
import CartoEngine
import Foundation

/// Who is waiting: lower raw values win. Visible UI (the canvas, a preview the user is
/// looking at) first, then work the user asked for, then background agent work. User
/// cancellation is not a priority: it is never scheduled, it is immediate
/// (`ResourceCoordinator.cancel(_:)`, `EngineJobBridge.cancel(jobID:)`).
public enum WorkPriority: Int, Comparable, Codable, Sendable {
    case visibleUI = 0, userRequest = 1, background = 2

    /// True when `self` is at least as important as `other`.
    public func outranksOrEquals(_ other: WorkPriority) -> Bool { rawValue <= other.rawValue }

    public static func < (lhs: WorkPriority, rhs: WorkPriority) -> Bool { lhs.rawValue < rhs.rawValue }
}

/// Native work shares the declared budget. A host may also have work tied
/// to a smaller sub-budget, with its own typed payload (for example a role).
public enum ReservationBudget: Sendable {
    case shared, weights, kvCache
}

public protocol ReservationKind: Equatable, Sendable {
    static var preview: Self { get }
    static var terrainRender: Self { get }
    var budget: ReservationBudget { get }
}

extension NativeResourceKind: ReservationKind {
    public var budget: ReservationBudget { .shared }
}

/// A declared amount of memory for a piece of work. The coordinator never measures:
/// callers declare, the coordinator keeps the sum within the profile's budgets.
public struct ReservationRequest<Kind: ReservationKind>: Sendable, Equatable {
    public var kind: Kind
    public var bytes: Int64
    public var priority: WorkPriority
    public var label: String

    public init(kind: Kind, bytes: Int64, priority: WorkPriority, label: String) {
        self.kind = kind
        self.bytes = bytes
        self.priority = priority
        self.label = label
    }
}

public struct Reservation<Kind: ReservationKind>: Sendable, Identifiable, Equatable {
    public let id: UUID
    public let request: ReservationRequest<Kind>
    public let grantedAt: ContinuousClock.Instant

    public init(id: UUID = UUID(), request: ReservationRequest<Kind>, grantedAt: ContinuousClock.Instant) {
        self.id = id
        self.request = request
        self.grantedAt = grantedAt
    }
}

/// Only the host knows how to recover, such as which work can be unloaded.
public enum ReservationProblem: Error, Equatable {
    case pressure(MemoryPressureLevel)
    case thermal(ThermalStateLevel)
    case budgetExceeded(declared: Int64, requested: Int64, budget: Int64)
    case reservationLimit(limit: Int)
}

/// The agent uses its existing ordered event stream. A host without an
/// assistant only needs the epoch stream on the ledger.
public protocol ReservationEvent: Sendable {
    associatedtype Kind: ReservationKind
    static func reservationGranted(_ reservation: Reservation<Kind>) -> Self
    static func reservationReleased(_ id: UUID) -> Self
    static func nativeCapacityChanged(_ epoch: UInt64) -> Self
}

public enum NativeReservationEvent: ReservationEvent {
    public typealias Kind = NativeResourceKind
    case reservationGranted(Reservation<Kind>)
    case reservationReleased(UUID)
    case nativeCapacityChanged(UInt64)
}
