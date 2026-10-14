// Better Cartography — proprietary, see app/LICENSE.
import CartoAgent
import Foundation

/// The process's one resource coordinator (#325). Its profile is the one installed
/// memory selects (`-AgentResourceProfile memory-16gb` forces the 16 GB policy on a
/// bigger machine), replaced by a stored profile of the same id; its memory source is the
/// system's pressure plus declared reservations. Each document attaches its engine
/// (`MapDocument.makeWindowControllers`), so engine jobs are admitted here.
enum AgentResources {
    static let modelStore = LocalModelStore()

    static let coordinator = ResourceCoordinator(
        profile: ResourceProfile.forProcess(store: ResourceProfileStore(store: modelStore)),
        pressure: SystemMemoryPressureSource(), thermal: SystemThermalStateSource())

    /// The model manager (#42) for the native UI (#503) and the model-domain tools,
    /// unloading through the coordinator so a removed model's generations are cancelled
    /// and ended before its files go.
    static func modelManagement() throws -> ModelManagement {
        try ModelManagement.live(store: modelStore, unload: { reference in
            await coordinator.unload(reference: reference)
        })
    }
}
