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
            func capabilitiesJSON() -> String { ToolNameValidationTests.manifest(["layer.tree.list"]) }
            func describeCapability(id: String) throws -> String { throw CocoaError(.featureUnsupported) }
            func invoke(operationID: String, argumentsJSON: String, expectedRevision: UInt64?, idempotencyKey: String?) throws -> String { "" }
            func currentRevision() -> UInt64 { 0 }
        }
        #expect(throws: ToolCatalogError.unknownOperation("layer.tree.list")) {
            _ = try BridgeFixtures.catalog(invoker: Undescribed())
        }
    }

    @Test func citedToolNamesAreCheckedAgainstTheManifest() throws {
        let (catalog, _) = try BridgeFixtures.catalog(invoker: Engine())
        let text = "Call `set_projection`, then `EPSG:8857` or `x` or `layer_tree_list`, `finish` and `discover_capabilities`."
        #expect(catalog.validateReferences(in: text) == ["set_projection"])
        #expect(ToolCatalog.citedToolNames(in: text) == ["set_projection", "layer_tree_list", "discover_capabilities"])
    }

    /// The repository's skills and eval tasks, read through the Swift catalog: every name
    /// it cannot resolve is one the Rust test `skill_and_eval_tool_references_resolve`
    /// records as stale (`STALE_SKILL_TOOLS`, owned by #46), never a new one.
    @Test func skillReferencesResolveOrAreKnownStale() throws {
        let root = URL(filePath: #filePath).deletingLastPathComponent().appending(path: "../../../../../").standardized
        let stale: Set<String> = ["read_skill", "describe_layer", "get_warnings", "suggest_crs", "render_preview",
                                  "set_projection"]
        let (catalog, _) = try BridgeFixtures.catalog(invoker: Engine())
        var files = 0
        for directory in ["skills", "evals", "evals/tasks"] {
            let url = root.appending(path: directory)
            let entries = (try? FileManager.default.contentsOfDirectory(at: url, includingPropertiesForKeys: nil)) ?? []
            for file in entries where ["md", "yaml", "yml"].contains(file.pathExtension) {
                files += 1
                let unknown = Set(catalog.validateReferences(in: try String(contentsOf: file, encoding: .utf8)))
                #expect(unknown.isSubset(of: stale), "\(file.lastPathComponent): \(unknown.subtracting(stale).sorted())")
            }
        }
        #expect(files > 0, "no skills found under \(root.path)")
    }
}
