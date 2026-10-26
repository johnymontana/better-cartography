// Better Cartography — proprietary, see app/LICENSE.
import CartoAgent
import Foundation

enum AgentSkillRow {
    static func valid(_ identity: SkillIdentity) -> Bool {
        ["projection-selection", "style-labels", "export", "catalog-plans"].contains(identity.id)
            && !identity.version.isEmpty && identity.version.first != "0"
            && identity.version.utf8.allSatisfy { (48...57).contains($0) }
            && identity.sha256.utf8.count == 64
            && identity.sha256.utf8.allSatisfy { (48...57).contains($0) || (97...102).contains($0) }
    }
    static func history(_ event: ConversationEvent) -> AgentChatRow? {
        guard event.kind == .toolResult, event.capabilityID == nil, let run = event.runID,
              let key = event.operationKey, key.runID == run, let payload = event.payload, !payload.truncated,
              let value = try? JSONValue.parse(payload.json), value["tool"] == .string("read_skill"),
              value["observed_by_model"] == .bool(true), value["result_delivery"]?["status"] == .string("complete"),
              let identityJSON = value["identity"],
              let identity = try? JSONDecoder().decode(SkillIdentity.self, from: Data(identityJSON.jsonText.utf8)), valid(identity) else { return nil }
        return .init(kind: .skill, text: "\(identity.id) v\(identity.version) · \(identity.sha256)",
                     runID: run, operationKey: key.description)
    }
}
