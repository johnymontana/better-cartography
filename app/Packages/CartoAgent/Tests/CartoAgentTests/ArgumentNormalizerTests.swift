// Better Cartography — proprietary, see app/LICENSE.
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
