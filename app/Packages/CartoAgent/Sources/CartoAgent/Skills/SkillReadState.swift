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
        // Style requests phrased without "style", "label" or "colour" (#731).
        let styleWords = ["style", "label", "colour", "color", "fill", "stroke", "outline", "stand out", "darker",
                          "deeper", "lighter", "bolder", "halo"]
        if styleWords.contains(where: text.contains) { return "style-labels" }
        return nil
    }
    static let toolNames = ControlToolName.all + [SkillToolName.read]
}

protocol SkillReadObserving: Sendable {
    func beforeSkillRead(key: OperationKey, id: String) -> Bool
    func preparedSkillRead(_ receipt: SkillReadReceipt, text: String) -> Bool
    func failedSkillRead(key: OperationKey, message: String)
}

/// Trusted adapter bookkeeping, never model input or public receipt metadata.
/// Capture at SDK admission; a later answer/replay cannot retag an issued key.
final class SkillReadPromptOrigins: Sendable {
    private struct State {
        var current: Int?
        var keys: [OperationKey: Int] = [:]
    }
    private let state = Mutex(State())
    func beginPrompt(_ index: Int) { state.withLock { $0.current = index } }
    var currentIndex: Int? { state.withLock { $0.current } }
    func bind(_ key: OperationKey, to index: Int) -> Bool {
        state.withLock { value in
            if let existing = value.keys[key] { return existing == index }
            guard value.keys.count < 128 else { return false }
            value.keys[key] = index
            return true
        }
    }
    func index(for key: OperationKey) -> Int? { state.withLock { $0.keys[key] } }
}
