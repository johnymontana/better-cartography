// Better Cartography — proprietary, see app/LICENSE.
import Foundation
import Observation

/// Native UI preparation ownership only. A History import holds new Chat starts
/// until its actual transaction finishes; the runner still owns all run authority
/// and derives its scope from the actual store at the next explicit start.
@MainActor @Observable
final class DocumentHistoryActivity {
    static let shared = DocumentHistoryActivity()
    private var imports: [String: Set<UUID>] = [:]

    func isImporting(documentID: String) -> Bool { imports[documentID]?.isEmpty == false }
    func beginImport(documentID: String) -> UUID {
        let id = UUID(); imports[documentID, default: []].insert(id); return id
    }
    func finishImport(documentID: String, id: UUID) {
        imports[documentID]?.remove(id)
        if imports[documentID]?.isEmpty == true { imports.removeValue(forKey: documentID) }
    }
}
