// Better Cartography — proprietary, see app/LICENSE.
import CartoEngine
import Foundation
import Testing
@testable import CartoAgent

/// What normalisation changes, and what it must leave for the engine to refuse (#502).
struct ArgumentNormalizerTests {
    static let schema = #"""
        {"type": "object", "additionalProperties": false, "required": ["layer_id", "parent_id", "options"],
         "properties": {
           "layer_id": {"type": "string"},
           "parent_id": {"type": ["string", "null"]},
           "name": {"type": "string"},
           "range": {"type": ["number", "null"]},
           "extent": {"$ref": "#/$defs/project.Bbox"},
           "options": {"type": "object", "x-shape": "free"}},
         "$defs": {"project.Bbox": {"type": "object", "required": ["min_x"],
                   "properties": {"min_x": {"type": "number"}, "label": {"type": "string"}}}}}
        """#

    static func normalize(_ json: String) throws -> ArgumentNormalizer.Result {
        let bridged = try SchemaBridge.generationSchema(argumentSchema: try JSONValue.parse(schema), rowID: "test.row.set")
        #expect(bridged.jsonTextProperties == ["options"])
        return ArgumentNormalizer.normalize(json, bridged: bridged)
    }

    static func object(_ result: ArgumentNormalizer.Result) throws -> JSONValue {
        guard case .arguments(let json) = result else { throw CocoaError(.coderInvalidValue) }
        return try JSONValue.parse(json)
    }

    /// #731: a typed proposal step passes unchanged, a catch-all step's JSON-text
    /// arguments are parsed, and an omitted optional operation_id is not added.
    @Test func proposalStepsKeepTypedArgumentsAndParseCatchAllText() throws {
        let (catalog, _) = try BridgeFixtures.catalog(invoker: Engine())
        let tool = try #require(catalog.tool(named: "agent_proposal_begin"))
        let typed = ##"{"title":"T","rationale":"R","base_revision":9,"steps":[{"operation":"style.simple.set","arguments":{"layer_id":"a","fill":"#2a6fb0"}}]}"##
        let out = try Self.object(ArgumentNormalizer.normalize(typed, bridged: tool.bridged))
        #expect(out == (try JSONValue.parse(typed)))
        #expect(out["operation_id"] == nil)
        let text = #"{"title":"T","rationale":"R","base_revision":9,"steps":[{"operation":"layer.style.set","arguments":"{\"layer_id\":\"a\",\"style\":{\"rules\":[]}}"}]}"#
        let parsed = try Self.object(ArgumentNormalizer.normalize(text, bridged: tool.bridged))
        guard case .array(let steps)? = parsed["steps"] else { Issue.record("no steps"); return }
        #expect(steps.first?["arguments"]?["layer_id"] == .string("a"))
    }

    @Test func nullsOfOptionalArgumentsAreAbsence() throws {
        let out = try Self.object(try Self.normalize(#"""
            {"layer_id": "a", "parent_id": null, "name": null, "range": null, "options": "{}",
             "extent": {"min_x": 1, "label": null}}
            """#))
        #expect(out["name"] == nil)
        // A nullable argument keeps its null: null means something there.
        #expect(out["range"] == .null)
        #expect(out["parent_id"] == .null)
        // Nested optional nulls too.
        #expect(out["extent"] == .object(["min_x": .integer(1)]))
        #expect(out["options"] == .object([:]))
    }

    @Test func requiredNullableArgumentsLeftOutAreSentAsNull() throws {
        let out = try Self.object(try Self.normalize(#"{"layer_id": "a", "options": "{\"k\": [1, 2]}"}"#))
        #expect(out["parent_id"] == .null)
        #expect(out["options"] == .object(["k": .array([.integer(1), .integer(2)])]))
    }

    @Test func whatTheEngineMustRefuseIsSentUnchanged() throws {
        let out = try Self.object(try Self.normalize(#"{"layer_id": null, "name": "", "bogus": 1, "options": "{}"}"#))
        #expect(out["layer_id"] == .null)
        #expect(out["name"] == .string(""))
        #expect(out["bogus"] == .integer(1))
        // Not an object, or not JSON: passed through for the engine's own problem.
        #expect(try Self.normalize("[1]") == .arguments("[1]"))
        #expect(try Self.normalize("{nope") == .arguments("{nope"))
    }

    @Test func jsonTextThatIsNotJSONIsALocalValidationError() throws {
        guard case .invalid(let problems) = try Self.normalize(#"{"layer_id": "a", "options": "{oops"}"#) else {
            Issue.record("expected a validation error")
            return
        }
        #expect(problems.map(\.path) == ["/options"])
        #expect(problems.map(\.code) == ["invalid_json"])
    }
}
