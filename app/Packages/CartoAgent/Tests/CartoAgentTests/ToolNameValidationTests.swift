// Better Cartography — proprietary, see app/LICENSE.
import CartoEngine
import Foundation
import Testing
@testable import CartoAgent

/// Tool names against the manifest and skill references (#502): a duplicate name could
/// send a call to the wrong operation, so the catalog refuses it.
struct ToolNameValidationTests {
    static func manifest(_ ids: [String]) -> String {
        let rows = ids.map { id in
            #"{"id": "\#(id)", "domain": "layer", "kind": "inspect", "summary": "x", "arguments": [], "availability": {"state": "implemented"}, "effect": "inspect"}"#
        }
        return #"{"operations": [\#(rows.joined(separator: ","))]}"#
    }

    @Test func scopedFixtureBridgesOnlyRequestedRowsInManifestOrder() throws {
        let manifest = Self.manifest(["test.z", "test.invalid", "test.a"])
        _ = try BridgeFixtures.catalog(invoker: ScriptedInvoker(manifestJSON: manifest))
        let invoker = ScriptedInvoker(manifestJSON: manifest, schemas: ["test.invalid": "{}"])
        let (catalog, _) = try BridgeFixtures.catalog(invoker: invoker, operationIDs: ["test.a", "test.z"])
        #expect(catalog.names == ["test_z", "test_a"])
        #expect(throws: ToolCatalogError.unknownOperation("test.missing")) {
            _ = try BridgeFixtures.catalog(invoker: invoker, operationIDs: ["test.missing"])
        }
        #expect(throws: ToolCatalogError.unknownOperation("test.invalid")) {
            _ = try BridgeFixtures.catalog(invoker: invoker)
        }
    }

    @Test func schemaReuseRequiresIdenticalSDKInputs() {
        func input(id: String = "fixture.order", summary: String = "Café",
                   names: [String] = ["a", "b"], description: String = "{}") -> ToolSchemaInput {
            let arguments = names.map { ParameterRow(name: $0, type: "string", required: false) }
            let row = CapabilityRow(id: id, domain: "layer", kind: "inspect", summary: summary, arguments: arguments)
            return ToolSchemaInput(row: row, description: description)
        }
        let original = input()
        #expect(original == input())
        #expect(original != input(id: "fixture.other"))
        #expect(original != input(summary: "Cafe\u{301}"))
        #expect(original != input(names: ["b", "a"]))
        #expect(original != input(description: "{ }"))
    }

    @Test func rebuildingTheCatalogBindsEachActionToItsOwnInvokerAndTurn() throws {
        let id = "fixture.warm.action"
        let manifest = #"{"operations":[{"id":"\#(id)","domain":"layer","kind":"action","effect":"reversible_edit","availability":{"state":"implemented"}}]}"#
        for revision in [UInt64(8), 2] {
            let run = UUID()
            let success = #"{"outcome":"success","revision":\#(revision + 1)}"#
            let invoker = ScriptedInvoker(manifestJSON: manifest, outcomes: [id: [success]], revision: revision)
            let (catalog, turn) = try BridgeFixtures.catalog(invoker: invoker, run: run)
            let action = try #require(catalog.tool(named: "fixture_warm_action"))
            #expect(action.invoke(argumentsJSON: "{}").outcome.tag == "success")
            let key = OperationKey(runID: run, index: 1).description
            let expected = ScriptedInvoker.Call(operationID: id, argumentsJSON: "{}", expectedRevision: revision, idempotencyKey: key)
            #expect(invoker.calls == [expected])
            #expect(turn.lastKnownRevision == revision + 1)
        }
    }

    @Test func rebuildingTheSameRowUsesItsCurrentArgumentSchema() throws {
        let id = "fixture.warm.shape"
        let manifest = Self.manifest([id])
        let input = #"{"value":"{}"}"#
        for (type, expected) in [("string", input), ("object", #"{"value":{}}"#), ("string", input)] {
            let schema = #"{"argument_schema":{"type":"object","properties":{"value":{"type":"\#(type)"}}}}"#
            let invoker = ScriptedInvoker(manifestJSON: manifest, schemas: [id: schema],
                                          outcomes: [id: [#"{"outcome":"success","revision":0}"#]])
            let (catalog, _) = try BridgeFixtures.catalog(invoker: invoker)
            let tool = try #require(catalog.tool(named: "fixture_warm_shape"))
            #expect(tool.invoke(argumentsJSON: input).outcome.tag == "success")
            #expect(invoker.calls.first?.argumentsJSON == expected)
        }
        for invalid in ["{", "{}", #"{"argument_schema":null}"#] {
            let invoker = ScriptedInvoker(manifestJSON: manifest, schemas: [id: invalid])
            #expect(throws: ToolCatalogError.unknownOperation(id)) {
                _ = try BridgeFixtures.catalog(invoker: invoker)
            }
        }
    }

    @Test func duplicateToolNamesAreRefused() throws {
        // `layer.tree.list` and `layer_tree.list` would both be `layer_tree_list`.
        let invoker = ScriptedInvoker(manifestJSON: Self.manifest(["layer.tree.list", "layer_tree.list"]))
        #expect(throws: ToolCatalogError.duplicateName("layer_tree_list")) {
            _ = try BridgeFixtures.catalog(invoker: invoker)
        }
        // A row may not take a control tool's name either.
        let control = ScriptedInvoker(manifestJSON: Self.manifest(["finish"]))
        #expect(throws: ToolCatalogError.duplicateName("finish")) { _ = try BridgeFixtures.catalog(invoker: control) }
    }

    @Test func aRowTheEngineCannotDescribeIsRefused() throws {
        final class Undescribed: CapabilityInvoker {
            func capabilitiesJSON() -> String { ToolNameValidationTests.manifest(["fixture.warm.missing"]) }
            func describeCapability(id: String) throws -> String { throw CocoaError(.featureUnsupported) }
            func invoke(operationID: String, argumentsJSON: String, expectedRevision: UInt64?, idempotencyKey: String?) throws -> String { "" }
            func currentRevision() -> UInt64 { 0 }
        }
        let missing = Undescribed()
        _ = try BridgeFixtures.catalog(invoker: ScriptedInvoker(manifestJSON: missing.capabilitiesJSON()))
        #expect(throws: ToolCatalogError.unknownOperation("fixture.warm.missing")) {
            _ = try BridgeFixtures.catalog(invoker: missing)
        }
    }

    @Test func citedToolNamesAreCheckedAgainstTheManifest() throws {
        let (catalog, _) = try BridgeFixtures.catalog(invoker: Engine())
        let text = "Call `set_projection`, then `EPSG:8857` or `x` or `layer_tree_list`, `finish` and `discover_capabilities`."
        #expect(catalog.validateReferences(in: text) == ["set_projection"])
        #expect(ToolCatalog.citedToolNames(in: text) == ["set_projection", "layer_tree_list", "discover_capabilities"])
    }

    /// Every reference resolves against current capabilities or genuine SDK tools.
    @Test func skillReferencesResolveWithoutExemptions() throws {
        let root = URL(filePath: #filePath).deletingLastPathComponent().appending(path: "../../../../../").standardized
        let (catalog, _) = try BridgeFixtures.catalog(invoker: Engine())
        var files = 0
        for directory in ["skills", "evals", "evals/tasks"] {
            let url = root.appending(path: directory)
            let entries = (try? FileManager.default.contentsOfDirectory(at: url, includingPropertiesForKeys: nil)) ?? []
            for file in entries where ["md", "yaml", "yml"].contains(file.pathExtension) {
                files += 1
                let unknown = Set(catalog.validateReferences(in: try String(contentsOf: file, encoding: .utf8)))
                #expect(unknown.isEmpty, "\(file.lastPathComponent): \(unknown.sorted())")
            }
        }
        #expect(files > 0, "no skills found under \(root.path)")
    }
}
