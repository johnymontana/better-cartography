// Better Cartography — proprietary, see app/LICENSE.

/// Host-owned descriptions compiled from skills/catalog.json. Metadata helps
/// select playbooks. Only the existing run scope and policy authorize tools.
public enum SkillCatalog {
    /// The smallest host tool surface covering all operations in the playbook.
    public enum Scope: String, Sendable { case full, interactivePreview }

    public struct Entry: Sendable, Equatable {
        public let identity: SkillIdentity
        public var id: String { identity.id }
        public let purpose: String
        public let positiveRequests: [String]
        public let contrastingRequests: [String]
        public let inputRoles: [String]
        public let outputRoles: [String]
        public let inspectionTools: [String]
        public let scope: Scope
    }

    public static let ids = entries.map(\.id)
}
