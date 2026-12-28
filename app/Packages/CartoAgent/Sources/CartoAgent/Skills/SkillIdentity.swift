// Better Cartography — proprietary, see app/LICENSE.
import Foundation

public struct SkillIdentity: Codable, Sendable, Hashable {
    public let id: String
    public let version: String
    public let sha256: String
    public init(id: String, version: String, sha256: String) {
        self.id = id; self.version = version; self.sha256 = sha256
    }
}

public struct BundledSkill: Sendable, Equatable {
    public let identity: SkillIdentity
    public let tools: [String]
    public let text: String
}

/// Host-local delivery evidence, never an engine completion or permission.
public struct SkillReadReceipt: Sendable, Equatable {
    public let key: OperationKey
    public let identity: SkillIdentity
    public let delivery: ResultDelivery
    public let observedByModel: Bool

    var metadata: JSONValue {
        .object(["tool": .string(SkillToolName.read), "identity": identity.jsonValue,
                 "result_delivery": delivery.metadata, "observed_by_model": .bool(observedByModel)])
    }
}

extension SkillIdentity {
    var jsonValue: JSONValue {
        .object(["id": .string(id), "version": .string(version), "sha256": .string(sha256)])
    }
    /// History can retain a previous revision. Never reread a file to display it.
    public var isValid: Bool {
        SkillCatalog.ids.contains(id) && !version.isEmpty && version.first != "0"
            && version.utf8.allSatisfy { (48...57).contains($0) }
            && sha256.utf8.count == 64 && sha256.utf8.allSatisfy { (48...57).contains($0) || (97...102).contains($0) }
    }
}
