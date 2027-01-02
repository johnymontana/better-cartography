// Better Cartography — proprietary, see app/LICENSE.
import Foundation
import Synchronization

/// Run-local presentation, not authority. Shared by the switch promise and bridge.
final class SkillReadState: Sendable {
    private struct State {
        var pending: String?
        var delivered: String?
        var rankInspections = false
        var clarify = false
    }
    private let state = Mutex(State())
    private let eligible: @Sendable (String) -> Bool
    init(library: BundledSkillLibrary, manifest: CapabilityManifest,
         scope: AgentCapabilityScope, limits: AgentRunLimits) {
        // This is an early rejection bound. The ordinary context builder still
        // checks the complete transcript, schema and reserved output budget.
        eligible = { id in
            guard limits.isValid, limits.toolCalls >= 2,
                  let entry = SkillCatalog.entries.first(where: { $0.id == id }),
                  scope.isFull || entry.scope == .interactivePreview,
                  entry.inspectionTools.allSatisfy({ id in
                      guard let row = manifest.row(id: id) else { return false }
                      return scope.allows(id) && row.kind == "inspect" && row.isImplemented
                  }),
                  let skill = try? library.read(id: entry.id),
                  let body = skill.delivery.presentedJSON,
                  limits.contextTokens - limits.reservedOutputTokens > (body.count + 3) / 4 else { return false }
            return true
        }
    }
    var pendingID: String? { state.withLock { $0.pending } }
    var deliveredID: String? { state.withLock { $0.delivered } }
    var needsClarification: Bool { state.withLock { $0.clarify } }
    func request(_ id: String) {
        guard eligible(id) else { return }
        state.withLock {
            guard $0.pending == nil else { return }
            $0.pending = id
            $0.clarify = false
        }
    }
    func clarify() { state.withLock { $0.clarify = true } }
    func answered() { state.withLock { $0.clarify = false } }
    func completeBoundary() {
        state.withLock {
            $0.delivered = $0.pending
            $0.pending = nil
            $0.rankInspections = true
        }
    }
    func takeInspections() -> [String] {
        let id = state.withLock { value -> String? in
            // Ordinary ranking consumes the hint once. A native review still
            // needs the identity of the last delivered skill across switches.
            guard value.rankInspections else { return nil }
            value.rankInspections = false
            return value.delivered
        }
        return SkillCatalog.entries.first { $0.id == id }?.inspectionTools ?? []
    }
    static func requestedID(reason: String) -> String? {
        let reason = reason.trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
        return BundledSkillLibrary.ids.first { reason == "read skill " + $0 }
    }
    static func hint(for goal: String) -> String? {
        if case .playbook(let id) = SkillDiscovery.choose(goal) { return id }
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
