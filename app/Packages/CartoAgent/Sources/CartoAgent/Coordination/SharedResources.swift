// Better Cartography — proprietary, see app/LICENSE.
import CartoResources

// Preserve the Mac app's CartoAgent API. The shared ledger carries the agent's
// typed reservations and events without depending on any provider type.
public typealias Reservation = CartoResources.Reservation<ResourceKind>
public typealias ReservationRequest = CartoResources.ReservationRequest<ResourceKind>
public typealias WorkPriority = CartoResources.WorkPriority
public typealias ResourceProfile = CartoResources.ResourceProfile
public typealias LatencyTargets = CartoResources.LatencyTargets
public typealias RunBudgets = CartoResources.RunBudgets
public typealias MemoryPressureLevel = CartoResources.MemoryPressureLevel
public typealias MemoryPressureSource = CartoResources.MemoryPressureSource
public typealias SystemMemoryPressureSource = CartoResources.SystemMemoryPressureSource
public typealias FakeMemoryPressureSource = CartoResources.FakeMemoryPressureSource
public typealias ThermalStateLevel = CartoResources.ThermalStateLevel
public typealias ThermalStateSource = CartoResources.ThermalStateSource
public typealias SystemThermalStateSource = CartoResources.SystemThermalStateSource
public typealias FakeThermalStateSource = CartoResources.FakeThermalStateSource

typealias Broadcaster = CartoResources.Broadcaster
typealias ReservationLedger = CartoResources.ReservationLedger<CoordinatorEvent>
typealias NativeResourceBridge = CartoResources.NativeResourceBridge<CoordinatorEvent>
typealias ReservationProblem = CartoResources.ReservationProblem

extension CoordinatorEvent: ReservationEvent {
    public typealias Kind = ResourceKind
}
