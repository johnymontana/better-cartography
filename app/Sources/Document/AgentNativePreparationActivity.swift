// Better Cartography — proprietary, see app/LICENSE.
import Foundation
import Observation

/// Native UI preparation ownership only. Explicit model transitions hold all Chat
/// starts; a History import holds the exact document UUID. Actual engine controls,
/// runner scope selection and the resource coordinator remain authoritative.
@MainActor @Observable
final class AgentNativePreparationActivity {
    static let shared = AgentNativePreparationActivity()
    static let holdMessage = "Wait for the Models or History action to finish before starting a new run."
    private var imports: [String: Set<UUID>] = [:]
    private var modelTransitions: Set<UUID> = []

    func isPreparing(documentID: String) -> Bool {
        !modelTransitions.isEmpty || imports[documentID]?.isEmpty == false
    }
    func beginHistoryImport(documentID: String) -> UUID {
        let id = UUID(); imports[documentID, default: []].insert(id); return id
    }
    func finishHistoryImport(documentID: String, id: UUID) {
        imports[documentID]?.remove(id)
        if imports[documentID]?.isEmpty == true { imports.removeValue(forKey: documentID) }
    }

    func beginModelTransition() -> UUID {
        let id = UUID(); modelTransitions.insert(id); return id
    }
    func finishModelTransition(id: UUID) { modelTransitions.remove(id) }

    func performModelTransition<T>(stopChats: @MainActor () -> Void,
                                   operation: @MainActor () async throws -> T) async rethrows -> T {
        let id = beginModelTransition()
        defer { finishModelTransition(id: id) }
        stopChats()
        return try await operation()
    }
}
