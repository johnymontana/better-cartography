// Better Cartography — proprietary, see app/LICENSE.
import Foundation
import Testing
@testable import CartoAgent

@Suite("Host-selected interactive capability scope")
struct AgentCapabilityScopeTests {
    private let scope = AgentCapabilityScope.interactivePreview
    private let registry: JSONValue = .object([
        "schema_version": .integer(7), "future_metadata": .object(["retain": .bool(true)]),
        "operations": .array([
            .object(["id": .string("layer.opacity.set"), "kind": .string("action"),
                     "arguments": .array([.object(["name": .string("opacity"), "required": .bool(true)])]),
                     "tests": .array([.string("actual_shared_engine_test")]),
                     "bindings": .object(["session": .array([.string("Session.set_opacity")])]),
                     "future_field": .array([.integer(1), .string("keep exactly")])]),
            .object(["id": .string("capability.registry.run"), "tests": .array([.string("excluded evidence")])]),
            .object(["id": .string("agent.changeset.begin")]),
            .object(["id": .string("document.package.save")]),
        ]),
    ])

    @Test func filtersWholeRowsAndPreservesActualRetainedEvidence() throws {
        let filtered = try JSONValue.parse(scope.filteredManifestJSON(registry.jsonText))
        #expect(filtered["schema_version"] == registry["schema_version"])
        #expect(filtered["future_metadata"] == registry["future_metadata"])
        #expect(filtered["operations"] == .array([try #require(registry["operations"]?.arrayValue?.first)]))
        #expect(!filtered.jsonText.contains("excluded evidence"))
    }

    @Test func actualRegistryResultKeepsRevisionAndReportsFilteredCount() throws {
        let result = try scope.filteredRegistryListOutcome(.success(revision: 31, result: registry, summary: "4 capabilities"))
        guard case .success(let revision, let filtered, let summary) = result else { Issue.record("Expected actual registry success"); return }
        #expect(revision == 31)
        #expect(filtered["operations"]?.arrayValue?.count == 1)
        #expect(summary == "1 capabilities in Interactive Agent Preview")
        #expect(try scope.filteredRegistryListOutcome(.cancelled(jobID: nil)) == .cancelled(jobID: nil))
        #expect(try scope.filteredRegistryListOutcome(.staleRevision(expected: 30, actual: 31)) == .staleRevision(expected: 30, actual: 31))
    }

    @Test func fullScopeIsAnExactPassthrough() throws {
        #expect(AgentCapabilityScope.full.isFull && !AgentCapabilityScope.full.refuseConstrainedMutations)
        let text = " {\"operations\":[]} "
        #expect(try AgentCapabilityScope.full.filteredManifestJSON(text) == text)
        let outcome = Outcome.success(revision: 8, result: registry, summary: "actual unmodified summary")
        #expect(try AgentCapabilityScope.full.filteredRegistryListOutcome(outcome) == outcome)
        #expect(AgentCapabilityScope.full.allows("capability.registry.run"))
        #expect(AgentCapabilityScope.full.refusal(for: "document.package.save") == nil)
    }

    @Test func hostSelectionCarriesOneImmutableConstraintRule() {
        #expect(scope.refuseConstrainedMutations && !scope.isFull)
        let custom = AgentCapabilityScope(name: "Host-selected inspection", allowedOperationIDs: ["document.info.describe"])
        #expect(!custom.refuseConstrainedMutations)
        #expect(custom.allows("document.info.describe") && !custom.allows("layer.opacity.set"))
        let constrained = AgentCapabilityScope(name: "Read constrained maps", allowedOperationIDs: nil, refuseConstrainedMutations: true)
        #expect(!constrained.isFull && constrained.refuseConstrainedMutations)
    }

    @Test func retainedFactsDeriveOnlyActualSelectedInspectorsWithoutGrantingOrExpanding() {
        let manifest = CapabilityManifest(rows: [
            CapabilityRow(id: "layer.tree.list", domain: "layer", kind: "inspect", summary: "Actual inspector"),
            CapabilityRow(id: "style.simple.set", domain: "style", kind: "action", summary: "Actual edit"),
            CapabilityRow(id: "terrain.layer.get", domain: "terrain", kind: "inspect", summary: "Excluded inspector"),
        ])
        let readOnly = scope.inspectionOnly(using: manifest)
        #expect(readOnly.allowedOperationIDs == ["layer.tree.list"])
        #expect(readOnly.refuseConstrainedMutations && !readOnly.isFull)
        #expect(readOnly.refusal(for: "style.simple.set") == .unavailable(state: "preview-retained-constraints", owner: "#554", milestone: "M3.1 Full Agent"))
        #expect(readOnly.refusal(for: "terrain.layer.get") == scope.refusal(for: "terrain.layer.get"))
        #expect(readOnly.inspectionOnly(using: manifest).allowedOperationIDs == readOnly.allowedOperationIDs)
        #expect(readOnly.inspectionOnly(using: manifest).refusal(for: "style.simple.set") == readOnly.refusal(for: "style.simple.set"))
        #expect(scope.allows("style.simple.set"), "Reduction does not mutate the original host scope")
    }

    @Test func previewExcludesAllIndirectAndDeferredMutationPaths() {
        for id in ["capability.registry.run", "agent.changeset.begin", "agent.changeset.commit", "agent.changeset.revert",
                   "document.history.undo", "document.history.redo", "document.package.save", "document.package.open",
                   "layer.style.set", "layer.style.set_patch", "style.preset.apply", "style.raster.set", "style.sql.check",
                   "layer.lock.set", "layer.tree.remove", "layer.tree.move", "label.override.set", "label.override.remove",
                   "data.column.set", "data.vector.import", "data.database.query", "table.page.query",
                   "terrain.pipeline.set", "terrain.render.retry", "render.png.render", "export.png.start",
                   "agent.constraint.add", "host.context.set", "layer.opacity.set.future"] {
            #expect(!scope.allows(id), "Unexpected preview operation: \(id)")
            #expect(scope.refusal(for: id) == .unavailable(state: "outside-interactive-preview", owner: nil, milestone: "M3.1 Full Agent"))
        }
    }

    @Test func onlyExplicitSimpleMutationsAreSelected() throws {
        let edits: Set<String> = ["layer.name.set", "layer.opacity.set", "layer.visibility.set", "layer.blend.set",
                                  "layer.scale_range.set", "style.simple.set", "view.extent.set",
                                  "view.extent.set_to_data", "view.extent.set_to_features"]
        let manifestURL = URL(fileURLWithPath: #filePath).deletingLastPathComponent().deletingLastPathComponent()
            .deletingLastPathComponent().deletingLastPathComponent().deletingLastPathComponent()
            .deletingLastPathComponent().appendingPathComponent("schemas/capabilities.json")
        let manifest = try CapabilityManifest(json: String(contentsOf: manifestURL, encoding: .utf8))
        let selected = manifest.rows.filter { scope.allows($0.id) }
        #expect(Set(selected.map(\.id)) == scope.allowedOperationIDs)
        #expect(Set(selected.filter { $0.kind != "inspect" }.map(\.id)) == edits)
        #expect(selected.allSatisfy { $0.isImplemented })
        #expect(selected.filter { $0.kind != "inspect" }.allSatisfy { $0.undoable && $0.effect == "reversible_edit" })
    }

    @Test func malformedSubsetMetadataFailsClosed() {
        for text in ["not JSON", "{}", "{\"operations\":[{}]}"] {
            #expect(throws: (any Error).self) { try scope.filteredManifestJSON(text) }
        }
    }
}
