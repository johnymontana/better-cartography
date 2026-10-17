// Better Cartography — proprietary, see app/LICENSE.
import Foundation
import Synchronization

/// Run-local presentation, not authority. Shared by the switch promise and bridge.
final class SkillReadState: Sendable {
    private let pending = Mutex<String?>(nil)
    var pendingID: String? { pending.withLock { $0 } }
    func request(_ id: String) { pending.withLock { $0 = id } }
    func completeBoundary() { pending.withLock { $0 = nil } }
    static func requestedID(reason: String) -> String? {
        let reason = reason.trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
        return BundledSkillLibrary.ids.first { reason == "read skill " + $0 }
    }
    static func hint(for goal: String) -> String? {
        let text = goal.lowercased()
        if text.contains("projection") || text.contains("crs") { return "projection-selection" }
        if text.contains("export") { return "export" }
        if text.contains("style") || text.contains("label") || text.contains("colour") || text.contains("color") { return "style-labels" }
        return nil
    }
    static let toolNames = ControlToolName.all + [SkillToolName.read]
}

protocol SkillReadObserving: Sendable {
    func beforeSkillRead(key: OperationKey, id: String) -> Bool
    func preparedSkillRead(_ receipt: SkillReadReceipt, text: String) -> Bool
    func failedSkillRead(key: OperationKey, message: String)
}
