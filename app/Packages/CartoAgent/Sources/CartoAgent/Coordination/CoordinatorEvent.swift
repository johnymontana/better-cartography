// Better Cartography — proprietary, see app/LICENSE.
import CartoEngine
import CartoResources
import Foundation

/// What the coordinator did, in order. This is the feedback contract: the chat UI
/// (#45/#507) and the runner (#329) render these (a reload notice for
/// `.modelEvicted` + `.modelLoading`, the choices of `.recoveryRequired`); the
/// coordinator shows nothing itself.
public enum CoordinatorEvent: Sendable, Equatable {
    case pressureChanged(MemoryPressureLevel)
    case thermalChanged(ThermalStateLevel)
    case modelLoading(ModelRole, LoadProgress)
    case modelLoaded(ModelRole, ModelIdentity, in: Duration)
    case modelEvicted(ModelRole, reason: EvictionReason)
    case generationCancelled(GenerationHandle.ID, reason: EvictionReason)
    case reservationGranted(Reservation)
    case reservationReleased(Reservation.ID)
    case reservationRefused(ReservationRequest, ResourceRefusal)
    /// Coalesced off allocation/guard-drop stacks. A refused visible frame can
    /// request one redraw; successful frames ignore their own release wake.
    case nativeCapacityChanged(UInt64)
    case jobHeld(jobID: String, reason: String)
    case jobReleased(jobID: String)
    case jobRefused(kind: JobKind, reason: String)
    /// The UI/#329 shows `choices`; nothing happens until `resolve(_:choice:)`.
    case recoveryRequired(ResourceRefusal)
}

/// The coordinator's state at one moment, for the UI, the probe and tests.
public struct CoordinatorSnapshot: Sendable, Equatable {
    public var profileID: String
    public var pressure: MemoryPressureLevel
    public var thermal: ThermalStateLevel
    public var residentModels: [ModelRole: ModelIdentity]
    public var leases: [ModelLease]
    public var reservations: [Reservation]
    public var declaredBytes: Int64
    public var processFootprintBytes: Int64?
    public var liveJobIDs: [String]
    public var heldJobIDs: [String]
}
