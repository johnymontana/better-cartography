// Better Cartography — proprietary, see app/LICENSE.
import CartoEngine
import Foundation
import FoundationModels
import Testing
@testable import CartoAgent

/// #564: one row's schema cannot fail the bridge. Level 3 (every argument as JSON text)
/// is unreachable with the macOS 27.0 SDK on the real manifest, so the `assemble` seam
/// refuses whole-row builds here; the engine still validates every value.
struct SchemaFallbackTests {
    static func manifest(id: String, arguments: [String]) -> String {
        let rows = arguments.map {
            #"{"name": "\#($0)", "type": "json", "unit": "none", "required": true, "doc": "\#($0)."}"#
        }
        return #"""
            {"operations": [{"id": "\#(id)", "domain": "map", "kind": "action", "summary": "A test row.",
              "arguments": [\#(rows.joined(separator: ","))], "availability": {"state": "implemented"},
              "effect": "reversible_edit"}]}
            """#
    }

    static let schema = #"""
        {"type": "object", "additionalProperties": false, "required": ["amount", "name", "box"],
         "properties": {
           "amount": {"type": "number", "minimum": 0, "maximum": 1},
           "name": {"type": "string"},
           "box": {"$ref": "#/$defs/t.Box"}
         },
         "$defs": {"t.Box": {"type": "object", "required": ["w"], "properties": {"w": {"type": "number"}}}}}
        """#

    struct Refused: Error {}

    @Test func everyArgumentBecomesJSONTextWhenTheWholeRowIsRefused() throws {
        var builds = 0
        let bridged = try SchemaBridge.generationSchema(argumentSchema: try JSONValue.parse(Self.schema), rowID: "map.box.set",
                                                        order: ["amount", "name", "box"]) { root, dependencies in
            builds += 1
            if builds <= 2 { throw Refused() }
            return try GenerationSchema(root: root, dependencies: dependencies)
        }
        #expect(builds == 3)
        #expect(bridged.jsonTextProperties == ["amount", "name", "box"])
        // `box` had a dependency, so level 2 took it; level 3 took the rest.
        #expect(bridged.fallbacks.map(\.argument) == ["box", "amount", "name"])
        #expect(bridged.fallbacks[0].reason.hasPrefix("combined schema: "))
        #expect(bridged.fallbacks.dropFirst().allSatisfy { $0.reason.hasPrefix("whole schema: ") })

        // The tool still invokes: every JSON text is parsed back before the engine sees it.
        let invoker = ScriptedInvoker(manifestJSON: Self.manifest(id: "map.box.set", arguments: ["amount", "name", "box"]),
                                      outcomes: ["map.box.set": [#"{"outcome": "unchanged", "revision": 0}"#]])
        let manifest = try CapabilityManifest.load(from: invoker)
        let row = try #require(manifest.row(id: "map.box.set"))
        let tool = ManifestTool(row: row, bridged: bridged, invoker: invoker, turn: TurnContext(runID: UUID(), startingRevision: 0))
        let outcome = tool.invoke(argumentsJSON: #"{"amount": "0.5", "name": "\"Rivers\"", "box": "{\"w\": 2}"}"#)
        #expect(outcome.outcome == .unchanged(revision: 0))
        let sent = try JSONValue.parse(try #require(invoker.calls.last).argumentsJSON)
        #expect(sent == (try JSONValue.parse(#"{"amount": 0.5, "name": "Rivers", "box": {"w": 2}}"#)))
        // Text that is not JSON is the local `invalid_json`, in the engine's shape.
        let bad = tool.invoke(argumentsJSON: #"{"amount": "half", "name": "\"x\"", "box": "{}"}"#)
        #expect(bad.outcome.tag == "validation_error")
        #expect(bad.text.contains("error: /amount invalid_json"))
    }

    @Test func aRefusedLevelTwoWithoutDependenciesStillBuilds() throws {
        var builds = 0
        let schema = try JSONValue.parse(#"{"type": "object", "properties": {"a": {"type": "integer"}, "b": {"type": "boolean"}}}"#)
        let bridged = try SchemaBridge.generationSchema(argumentSchema: schema, rowID: "map.flat.set") { root, dependencies in
            builds += 1
            if builds <= 2 { throw Refused() }
            return try GenerationSchema(root: root, dependencies: dependencies)
        }
        #expect(bridged.jsonTextProperties == ["a", "b"])
        #expect(bridged.fallbacks.allSatisfy { $0.reason.hasPrefix("whole schema: ") })
    }

    /// The SDK refusing even the string-only schema (level 3) still never throws: the row
    /// takes no arguments, every argument is listed, and a call reaches the engine with
    /// `{}` so its validation error names what is missing.
    @Test func aRefusedLevelThreeFallsBackToNoArguments() throws {
        var builds = 0
        let bridged = try SchemaBridge.generationSchema(argumentSchema: try JSONValue.parse(Self.schema), rowID: "",
                                                        order: ["amount", "name", "box"]) { _, _ in
            builds += 1
            throw Refused()
        }
        #expect(builds == 3)
        #expect(bridged.jsonTextProperties.isEmpty)
        #expect(bridged.fallbacks.map(\.argument) == ["amount", "name", "box"])
        #expect(bridged.fallbacks.allSatisfy { $0.reason.hasPrefix("whole schema: no arguments could be bridged: ") })

        let invoker = ScriptedInvoker(manifestJSON: Self.manifest(id: "map.box.set", arguments: ["amount", "name", "box"]),
                                      outcomes: ["map.box.set": [#"{"outcome": "unchanged", "revision": 0}"#]])
        let manifest = try CapabilityManifest.load(from: invoker)
        let row = try #require(manifest.row(id: "map.box.set"))
        let tool = ManifestTool(row: row, bridged: bridged, invoker: invoker, turn: TurnContext(runID: UUID(), startingRevision: 0))
        _ = tool.invoke(argumentsJSON: "{}")
        #expect(try JSONValue.parse(try #require(invoker.calls.last).argumentsJSON) == .object([:]))
    }

    @Test func theRealManifestNeverReachesLevelThree() throws {
        let (catalog, _) = try BridgeFixtures.catalog(invoker: Engine())
        #expect(!catalog.fallbacks.contains { $0.reason.hasPrefix("whole schema: ") || $0.reason.hasPrefix("combined schema: ") })
    }

    @Test(arguments: ["not json", #"{"capability": {}}"#, #"{"argument_schema": true}"#, #"{"argument_schema": "{}"}"#])
    func anUnreadableDescriptionIsAnUnknownOperation(_ description: String) {
        let invoker = ScriptedInvoker(manifestJSON: Self.manifest(id: "map.odd.set", arguments: ["value"]),
                                      schemas: ["map.odd.set": description])
        #expect(throws: ToolCatalogError.unknownOperation("map.odd.set")) {
            _ = try ToolBridge(invoker: invoker, runID: UUID())
        }
    }

    /// A row whose only argument takes any value (`true`) builds, as JSON text.
    @Test func aRowTheSDKCannotTypeStillBuildsTheBridge() throws {
        let invoker = ScriptedInvoker(manifestJSON: Self.manifest(id: "map.any.set", arguments: ["value"]),
                                      schemas: ["map.any.set": #"{"argument_schema": {"type": "object", "required": ["value"], "properties": {"value": true}}}"#],
                                      outcomes: ["map.any.set": [#"{"outcome": "unchanged", "revision": 0}"#]])
        let bridge = try ToolBridge(invoker: invoker, runID: UUID())
        let tool = try #require(bridge.catalog.tool(named: "map_any_set"))
        #expect(tool.bridged.jsonTextProperties == ["value"])
        #expect(bridge.catalog.fallbacks.map(\.argument) == ["value"])
        #expect(tool.invoke(argumentsJSON: #"{"value": "[1, \"two\", null]"}"#).outcome == .unchanged(revision: 0))
        #expect(try JSONValue.parse(try #require(invoker.calls.last).argumentsJSON)
                == (try JSONValue.parse(#"{"value": [1, "two", null]}"#)))
    }
}
