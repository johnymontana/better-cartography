// Better Cartography — proprietary, see app/LICENSE.
import Foundation

/// A cancelled SDK generation may have no transcript after a real effect. Retain
/// its bounded durable effect facts separately, with no arguments, approvals,
/// user-event IDs, operation keys, file paths or executable restored authority.
enum RetainedRunFacts {
    static func text(store: ConversationStore, conversationID: UUID) throws -> String {
        guard let run = try store.latestTerminalRun(conversationID: conversationID) else { return "None." }
        let effects = store.effects(runID: run.id).suffix(16)
        guard !effects.isEmpty else { return "None." }
        let identifierCharacters = CharacterSet(charactersIn: "abcdefghijklmnopqrstuvwxyz0123456789._-")
        return effects.map { effect in
            let knownIdentifier = effect.capabilityID.utf8.count <= 128
                && effect.capabilityID.unicodeScalars.allSatisfy {
                    identifierCharacters.contains($0)
                }
            let capability = knownIdentifier && !effect.capabilityID.isEmpty ? effect.capabilityID : "unrecognized capability"
            let before = effect.revisionBefore.map(String.init) ?? "unknown"
            let after = effect.revisionAfter.map(String.init) ?? "unknown"
            let inspection = effect.flags.contains(EffectFlag.requiresInspection) ? "; inspection required" : ""
            return "\(capability): \(effect.status.rawValue), revision \(before) → \(after)\(inspection)."
        }.joined(separator: "\n")
    }
}
