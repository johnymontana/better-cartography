// Better Cartography — proprietary, see app/LICENSE.
import Foundation

/// An immutable host choice of the operations a run may present and dispatch.
/// This is tool-surface policy, not mutation authority: the actual run binding,
/// Rust schema/policy and commit control still govern every allowed invocation.
/// It is deliberately absent from model arguments and conversation serialization.
public struct AgentCapabilityScope: Sendable, Equatable {
    public let name: String
    /// nil means the ordinary full manifest. A subset names exact registry IDs;
    /// domains, effects and similarly named wrappers never imply permission.
    public let allowedOperationIDs: Set<String>?
    /// The engine checks its actual current constraints atomically with a
    /// controlled mutation; this flag is never inferred from model text.
    public let refuseConstrainedMutations: Bool
    private let retainedConstraintMutationIDs: Set<String>

    public init(name: String, allowedOperationIDs: Set<String>?, refuseConstrainedMutations: Bool = false) {
        self.name = name
        self.allowedOperationIDs = allowedOperationIDs
        self.refuseConstrainedMutations = refuseConstrainedMutations
        retainedConstraintMutationIDs = []
    }

    private init(name: String, allowedOperationIDs: Set<String>, refuseConstrainedMutations: Bool,
                 retainedConstraintMutationIDs: Set<String>) {
        self.name = name
        self.allowedOperationIDs = allowedOperationIDs
        self.refuseConstrainedMutations = refuseConstrainedMutations
        self.retainedConstraintMutationIDs = retainedConstraintMutationIDs
    }

    public var isFull: Bool { allowedOperationIDs == nil && !refuseConstrainedMutations }

    public static let full = AgentCapabilityScope(name: "Full Agent", allowedOperationIDs: nil)
    public static let interactivePreview = AgentCapabilityScope(
        name: "Interactive Agent Preview", allowedOperationIDs: [
            "capability.engine.describe", "capability.registry.list", "capability.registry.describe",
            "document.identity.get", "document.info.describe", "document.project.get",
            "document.revision.get", "document.revision.check", "document.history.get", "document.changes.observe",
            "agent.context.get", "agent.context.list", "agent.constraint.list",
            "host.context.get", "host.selection.get",
            "layer.tree.list", "layer.tree.query", "layer.blend.list", "layer.style.get",
            "data.layer.describe", "data.raster_layer.describe", "projection.crs.get",
            "style.simple.get", "style.raster.get", "style.preset.list", "style.ramp.list",
            "style.swatch.list", "style.symbol_default.get", "style.sql_helper.list",
            "view.extent.get", "view.scale.get", "view.scale_hidden.list", "view.data_extent.get",
            "view.feature_extent.get", "view.fitted_extent.get", "view.feature.query",
            "layer.name.set", "layer.opacity.set", "layer.visibility.set", "layer.blend.set", "layer.scale_range.set",
            "style.simple.set", "view.extent.set", "view.extent.set_to_data", "view.extent.set_to_features",
        ], refuseConstrainedMutations: true)

    public func allows(_ id: String) -> Bool { allowedOperationIDs?.contains(id) ?? true }

    public func refusal(for operationID: String) -> Outcome? {
        guard !allows(operationID) else { return nil }
        if retainedConstraintMutationIDs.contains(operationID) {
            return .unavailable(state: "preview-retained-constraints", owner: "#554", milestone: "M3.1 Full Agent")
        }
        return .unavailable(state: "outside-interactive-preview", owner: nil, milestone: "M3.1 Full Agent")
    }

    /// The host can conservatively reduce a preview with retained facts. Classify
    /// only actual selected registry rows; never parse their constraint text or
    /// restore permission. The returned IDs are minted into the engine control.
    public func inspectionOnly(using manifest: CapabilityManifest) -> AgentCapabilityScope {
        let selected = manifest.rows.filter { allows($0.id) }
        return AgentCapabilityScope(name: "Read-only \(name)",
            allowedOperationIDs: Set(selected.filter { $0.kind == "inspect" }.map(\.id)),
            refuseConstrainedMutations: refuseConstrainedMutations,
            retainedConstraintMutationIDs: retainedConstraintMutationIDs.union(
                selected.filter { $0.kind != "inspect" }.map(\.id)))
    }

    /// Keep each retained Rust row, schema/evidence/bindings and unknown fields
    /// intact. Excluded rows disappear as a whole; no local capability is invented.
    public func filteredManifestJSON(_ json: String) throws -> String {
        guard allowedOperationIDs != nil else { return json }
        return try filteredManifestValue(JSONValue.parse(json)).jsonText
    }

    /// Discovery invokes the real registry before filtering its successful result.
    /// Refusals, stale/cancelled outcomes and every other actual answer pass through.
    public func filteredRegistryListOutcome(_ outcome: Outcome) throws -> Outcome {
        guard allowedOperationIDs != nil, case .success(let revision, let result, _) = outcome else { return outcome }
        let filtered = try filteredManifestValue(result)
        let count = filtered["operations"]?.arrayValue?.count ?? 0
        return .success(revision: revision, result: filtered, summary: "\(count) capabilities in \(name)")
    }

    private func filteredManifestValue(_ value: JSONValue) throws -> JSONValue {
        guard var document = value.objectValue, let operations = document["operations"]?.arrayValue else {
            throw CapabilityManifestError.malformed("the registry result has no operations array")
        }
        var retained: [JSONValue] = []
        for row in operations {
            guard let id = row["id"]?.stringValue else {
                throw CapabilityManifestError.malformed("a registry row has no operation id")
            }
            if allows(id) { retained.append(row) }
        }
        document["operations"] = .array(retained)
        return .object(document)
    }
}
