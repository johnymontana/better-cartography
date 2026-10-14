// Better Cartography — proprietary, see app/LICENSE.
import CartoEngine
import Foundation
import FoundationModels
import Testing
@testable import CartoAgent

/// The real engine's manifest through the bridge (#502): every row becomes a tool, names
/// are unique, and the arguments the SDK cannot type are a pinned list.
struct ManifestFixtureTests {
    @Test func everyManifestRowBecomesOneUniquelyNamedTool() throws {
        let engine = Engine()
        let manifest = try CapabilityManifest.load(from: engine)
        #expect(manifest.rows.count > 100)
        let (catalog, _) = try BridgeFixtures.catalog(invoker: engine)
        #expect(catalog.tools.count == manifest.rows.count)
        #expect(Set(catalog.names).count == catalog.names.count)
        for row in manifest.rows {
            let tool = try #require(catalog.tool(named: row.toolName), "\(row.id)")
            #expect(tool.row.id == row.id)
            #expect(manifest.operationID(forTool: tool.name) == row.id)
        }
        #expect(CapabilityManifest.toolName(for: "layer.tree.list") == "layer_tree_list")
        #expect(manifest.operationID(forTool: "layer_tree_list") == "layer.tree.list")
        #expect(manifest.operationID(forTool: "set_projection") == nil)
        // Rows that are not implemented are tools too, and say so.
        let crs = try #require(catalog.tool(named: "projection_crs_set"))
        #expect(!crs.row.isImplemented)
        #expect(crs.description.contains("Not callable in this build: pending-adapter (#326)"))
        // No control tool name is a row's.
        #expect(Set(ControlToolName.all).isDisjoint(with: catalog.names))
    }

    /// Arguments carried as JSON text. The eight free-form `object` arguments (`x-shape`)
    /// always are; anything else here is a shape `SchemaBridge` or the SDK cannot take:
    /// `style.raster.set style` reaches `project.RampSpec`, whose stops are
    /// `prefixItems` tuples (`[number, colour]`). Every `$defs` tree else, the terrain
    /// pipeline, node and input unions included, is accepted by
    /// `GenerationSchema(root:dependencies:)` of the macOS 27.0 SDK. A change to this
    /// list is a reviewed change.
    static let pinnedFallbacks: [String] = [
        "capability.registry.run arguments",
        "export.layout.get size",
        "render.svg.render options",
        "style.raster.set style",
        "terrain.classes.run aoi",
        "terrain.contours.run aoi",
        "terrain.layer.import sources",
        "terrain.node.set_parameter value",
        "terrain.source.describe source",
    ]

    @Test func theFallbackListIsPinned() throws {
        let (catalog, _) = try BridgeFixtures.catalog(invoker: Engine())
        let actual = catalog.fallbacks.map { "\($0.operationID) \($0.argument)" }.sorted()
        for fallback in catalog.fallbacks.sorted(by: { ($0.operationID, $0.argument) < ($1.operationID, $1.argument) }) {
            print("fallback: \(fallback.operationID) \(fallback.argument): \(fallback.reason)")
        }
        #expect(actual == Self.pinnedFallbacks)
        // Every free-form object argument of the manifest is among them.
        let manifest = try CapabilityManifest.load(from: Engine())
        let objects = manifest.rows.flatMap { row in row.arguments.filter { $0.type == "object" }.map { "\(row.id) \($0.name)" } }
        #expect(Set(objects).isSubset(of: Set(actual)))
        for fallback in catalog.fallbacks {
            let tool = try #require(catalog.tool(named: CapabilityManifest.toolName(for: fallback.operationID)))
            #expect(tool.bridged.jsonTextProperties.contains(fallback.argument))
        }
    }

    @Test func aManifestRowAddedLaterNeedsNoSwiftChange() throws {
        // A row and a field this build has never heard of.
        let json = #"""
            {"operations": [{"id": "map.future.thing", "version": 3, "domain": "map", "kind": "action",
              "summary": "Something a later issue adds.", "arguments": [
                {"name": "amount", "type": "number", "unit": "fraction", "required": true, "doc": "How much."}],
              "result": {"type": "boolean"}, "availability": {"state": "pending-adapter", "owner": "#999"},
              "effect": "reversible_edit", "prerequisites": [], "cancellable": false, "undoable": true,
              "brand_new_field": {"x": 1}}]}
            """#
        let schema = #"""
            {"argument_schema": {"type": "object", "additionalProperties": false, "required": ["amount"],
              "properties": {"amount": {"type": "number", "minimum": 0, "maximum": 1, "x-unit": "fraction",
                                        "description": "How much."}}}}
            """#
        let invoker = ScriptedInvoker(manifestJSON: json, schemas: ["map.future.thing": schema])
        let (catalog, _) = try BridgeFixtures.catalog(invoker: invoker)
        let tool = try #require(catalog.tool(named: "map_future_thing"))
        #expect(tool.row.version == 3)
        #expect(catalog.fallbacks.isEmpty)
        // An unknown domain is presented by the control phase.
        #expect(ToolPhase.phase(forDomain: "map") == .control)
    }
}
