// Better Cartography — proprietary, see app/LICENSE.
import CartoAgent
import Foundation

/// The process's one resource coordinator (#325). Its profile is the one installed
/// memory selects (`-AgentResourceProfile memory-16gb` forces the 16 GB policy on a
/// bigger machine), replaced by a stored profile of the same id; its memory source is the
/// system's pressure plus declared reservations. Each document attaches its engine
/// (`MapDocument.makeWindowControllers`), so engine jobs are admitted here.
enum AgentResources {
    private struct Stores: Sendable {
        let models: LocalModelStore
        let conversations: ConversationService
    }
    private static let stores = Result<Stores, any Error> {
        #if DEBUG
        if let root = try DebugAgentQARoot.load(arguments: CommandLine.arguments,
                bundleValue: Bundle.main.object(forInfoDictionaryKey: DebugAgentQARoot.bundleKey)) {
            return Stores(models: LocalModelStore(rootDirectory: root.appending(path: "Models", directoryHint: .isDirectory)),
                          conversations: ConversationService(rootDirectory: root.appending(path: "Conversations", directoryHint: .isDirectory)))
        }
        #endif
        return Stores(models: LocalModelStore(), conversations: ConversationService())
    }
    static var modelStore: LocalModelStore {
        switch stores {
        case .success(let stores): stores.models
        case .failure: preconditionFailure("Local agent stores must be validated before opening documents")
        }
    }
    static var conversationService: ConversationService {
        switch stores {
        case .success(let stores): stores.conversations
        case .failure: preconditionFailure("Local agent stores must be validated before opening documents")
        }
    }

    private static let startup = Result<ResourceCoordinator, any Error> {
        let validatedStores = try stores.get() // Invalid fixture fails before documents open.
        let profile: ResourceProfile
        #if DEBUG
        if let fixture = try DebugResourceProfileFixture.load(arguments: CommandLine.arguments,
                bundleValue: Bundle.main.object(forInfoDictionaryKey: "CartoResourceProfileFixture")) {
            profile = fixture
        } else {
            profile = ResourceProfile.forProcess(store: ResourceProfileStore(store: validatedStores.models))
        }
        #else
        profile = ResourceProfile.forProcess(store: ResourceProfileStore(store: validatedStores.models))
        #endif
        return ResourceCoordinator(profile: profile, pressure: SystemMemoryPressureSource(), thermal: SystemThermalStateSource())
    }

    /// main validates startup before creating engines or document controllers.
    static func startupCoordinator() throws -> ResourceCoordinator { try startup.get() }
    static var coordinator: ResourceCoordinator {
        switch startup {
        case .success(let coordinator): coordinator
        case .failure: preconditionFailure("Local resources must be initialized before opening documents")
        }
    }

    /// The model manager (#42) for the native UI (#503) and the model-domain tools,
    /// unloading through the coordinator so a removed model's generations are cancelled
    /// and ended before its files go.
    private static let management = Result<ModelManagement, any Error> {
        try ModelManagement.live(store: modelStore, unload: { reference in
            await coordinator.unload(reference: reference)
        })
    }
    static func modelManagement() throws -> ModelManagement { try management.get() }
}
