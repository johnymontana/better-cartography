// Better Cartography — proprietary, see app/LICENSE.
import CartoEngine
import Foundation
import FoundationModels
import Testing
@testable import CartoAgent

/// #588: inspect the SDK's encoded generation schema, not just the engine's source
/// schema. A discriminator beside a reference must survive guided generation.
struct SchemaReferenceSiblingTests {
    static func resolved(_ value: JSONValue, in root: JSONValue) throws -> JSONValue {
        var current = value
        var seen: Set<String> = []
        while let ref = current["$ref"]?.stringValue {
            try #require(ref.hasPrefix("#/$defs/") && seen.insert(ref).inserted)
            current = try #require(root["$defs"]?[String(ref.dropFirst("#/$defs/".count))])
        }
        return current
    }

    @Test func nestedAliasesKeepSiblingPropertiesAndEveryRequiredList() throws {
        let (bridged, schema) = try SchemaBridgeTests.bridge(#"""
            {"type": "object", "required": ["first", "second", "plain"], "properties": {
              "first": {"$ref": "#/$defs/Alias", "properties": {"kind": {"const": "first"}, "id": {"type": "string"}},
                        "required": ["kind", "id"]},
              "second": {"$ref": "#/$defs/Alias", "properties": {"kind": {"const": "second"}}, "required": ["kind", "gap"]},
              "plain": {"$ref": "#/$defs/Base"}},
             "$defs": {
              "Base": {"type": "object", "properties": {"id": {"type": "string"}, "gap": {"type": "number"}}, "required": ["id"]},
              "Alias": {"$ref": "#/$defs/Base", "properties": {"payload": {"$ref": "#/$defs/Nested"}}, "required": ["payload"]},
              "Nested": {"$ref": "#/$defs/Inner", "properties": {"extra": {"type": "string"}}, "required": ["extra"]},
              "Inner": {"type": "object", "properties": {"text": {"type": "string"}}, "required": ["text"]}}}
            """#)
        #expect(bridged.fallbacks.isEmpty)
        let first = try Self.resolved(#require(schema["properties"]?["first"]), in: schema)
        let second = try Self.resolved(#require(schema["properties"]?["second"]), in: schema)
        let plain = try Self.resolved(#require(schema["properties"]?["plain"]), in: schema)
        #expect(Set(first["required"]?.arrayValue ?? []) == Set(["id", "kind", "payload"].map(JSONValue.string)))
        #expect(Set(second["required"]?.arrayValue ?? []) == Set(["gap", "id", "kind", "payload"].map(JSONValue.string)))
        #expect(first["properties"]?["id"]?["type"] == .string("string"), "identical overlapping schemas are supported")
        #expect(second["properties"]?["id"]?["type"] == .string("string"))
        for (object, tag) in [(first, "first"), (second, "second")] {
            let kind = try Self.resolved(#require(object["properties"]?["kind"]), in: schema)
            #expect(kind["enum"] == .array([.string(tag)]))
            let payload = try Self.resolved(#require(object["properties"]?["payload"]), in: schema)
            #expect(Set(payload["required"]?.arrayValue ?? []) == Set(["extra", "text"].map(JSONValue.string)))
        }
        #expect(plain["properties"]?["kind"] == nil, "a tagged use must not change its shared definition")
        #expect(plain["required"] == .array([.string("id")]))
    }

    @Test func requiredOnlySiblingsAreMerged() throws {
        let (bridged, schema) = try SchemaBridgeTests.bridge(#"""
            {"type": "object", "properties": {"value": {"$ref": "#/$defs/Base", "required": ["note"]}},
             "$defs": {"Base": {"type": "object", "properties": {"id": {"type": "string"}, "note": {"type": "string"}},
                                 "required": ["id"]}}}
            """#)
        #expect(bridged.fallbacks.isEmpty)
        let value = try Self.resolved(#require(schema["properties"]?["value"]), in: schema)
        #expect(value["required"] == .array(["id", "note"].map(JSONValue.string)))
    }

    @Test func nestedAllOfIsRefusedWithoutDroppingItsConstraints() throws {
        let (bridged, schema) = try SchemaBridgeTests.bridge(#"""
            {"type": "object", "properties": {
              "value": {"$ref": "#/$defs/Alias", "properties": {"kind": {"const": "label"}}, "required": ["kind"]},
              "fine": {"type": "string"}},
             "$defs": {
              "Alias": {"$ref": "#/$defs/Base", "required": ["text"]},
              "Base": {"type": "object", "properties": {"text": {"type": "string"}}, "allOf": [{"required": ["text"]}]}}}
            """#)
        #expect(bridged.jsonTextProperties == ["value"])
        #expect(bridged.fallbacks.count == 1)
        #expect(bridged.fallbacks.first?.reason.contains("allOf/not/if") == true)
        #expect(schema["properties"]?["fine"]?["type"] == .string("string"))
        #expect(schema["properties"]?["value"]?["description"]?.stringValue?.contains("JSON text") == true)
    }

    @Test func referenceSiblingCyclesFallBackInsteadOfRecursing() throws {
        let (bridged, _) = try SchemaBridgeTests.bridge(#"""
            {"type": "object", "properties": {"value": {"$ref": "#/$defs/A", "required": ["id"]}},
             "$defs": {"A": {"$ref": "#/$defs/B", "properties": {"id": {"type": "string"}}}, "B": {"$ref": "#/$defs/A"}}}
            """#)
        #expect(bridged.jsonTextProperties == ["value"])
        #expect(bridged.fallbacks.first?.reason.contains("recursive object reference with sibling fields") == true)
    }

    @Test func incompatibleSiblingTypesDoNotEraseTheReferencedFields() throws {
        let (bridged, _) = try SchemaBridgeTests.bridge(#"""
            {"type": "object", "properties": {"value": {"$ref": "#/$defs/Base", "type": "string", "required": ["id"]}},
             "$defs": {"Base": {"type": "object", "properties": {"id": {"type": "string"}}}}}
            """#)
        #expect(bridged.jsonTextProperties == ["value"])
        #expect(bridged.fallbacks.first?.reason.contains("incompatible types beside a reference") == true)
    }

    @Test func unequalOverlappingPropertySchemasRemainExplicitIntersections() throws {
        let (bridged, _) = try SchemaBridgeTests.bridge(#"""
            {"type": "object", "properties": {
              "conflictingType": {"$ref": "#/$defs/Base", "properties": {"id": {"type": "number"}}},
              "narrowedEnum": {"$ref": "#/$defs/Enum", "properties": {"id": {"type": "string", "enum": ["a"]}}}},
             "$defs": {
              "Base": {"type": "object", "properties": {"id": {"type": "string"}}},
              "Enum": {"type": "object", "properties": {"id": {"type": "string", "enum": ["a", "b"]}}}}}
            """#)
        #expect(bridged.jsonTextProperties == ["conflictingType", "narrowedEnum"])
        #expect(bridged.fallbacks.allSatisfy { $0.reason.contains("unequal overlapping property id") })
    }

    @Test func closedReferenceAndSiblingObjectsDoNotGainForbiddenFields() throws {
        let (bridged, _) = try SchemaBridgeTests.bridge(#"""
            {"type": "object", "properties": {
              "closedReference": {"$ref": "#/$defs/Closed", "properties": {"tag": {"const": "new"}}},
              "cannotReopenReference": {"$ref": "#/$defs/Closed", "additionalProperties": true,
                                       "properties": {"tag": {"const": "new"}}},
              "closedSibling": {"$ref": "#/$defs/Open", "additionalProperties": false,
                                "properties": {"tag": {"const": "new"}}}},
             "$defs": {
              "Closed": {"type": "object", "additionalProperties": false, "properties": {"id": {"type": "string"}}},
              "Open": {"type": "object", "properties": {"id": {"type": "string"}}}}}
            """#)
        #expect(bridged.jsonTextProperties == ["cannotReopenReference", "closedReference", "closedSibling"])
        #expect(bridged.fallbacks.allSatisfy { $0.reason.contains("forbidden by a closed") })
    }

    @Test func requiredSiblingFieldsWithoutSchemasAreNotSilentlyOmitted() throws {
        let (bridged, _) = try SchemaBridgeTests.bridge(#"""
            {"type": "object", "properties": {"value": {"$ref": "#/$defs/Base", "required": ["unknown"]}},
             "$defs": {"Base": {"type": "object", "properties": {"id": {"type": "string"}}}}}
            """#)
        #expect(bridged.jsonTextProperties == ["value"])
        #expect(bridged.fallbacks.first?.reason.contains("required sibling fields without property schemas") == true)
    }

    @Test func allRealSymbolLayerBranchesCarryTheirTagsAndFields() throws {
        let (catalog, _) = try BridgeFixtures.catalog(invoker: Engine())
        let tool = try #require(catalog.tool(named: "layer_style_set"))
        #expect(tool.bridged.fallbacks.isEmpty)
        let schema = try SchemaBridgeTests.encoded(tool.parameters)
        let sourceDefs = try #require(tool.bridged.argumentSchema["$defs"]?.objectValue)
        let key = try #require(sourceDefs.keys.first { $0.hasSuffix(".SymbolLayer") })
        let source = try #require(sourceDefs[key]?["oneOf"]?.arrayValue)
        let generated = try #require(schema["$defs"]?[SchemaBridge.schemaName(key)]?["anyOf"]?.arrayValue)
        #expect(generated.count == source.count)
        var tags: Set<String> = []
        var marker: JSONValue?
        for choice in generated {
            let branch = try Self.resolved(choice, in: schema)
            let tagSchema = try Self.resolved(#require(branch["properties"]?["type"]), in: schema)
            let tag = try #require(tagSchema["enum"]?.arrayValue?.first?.stringValue)
            #expect(tagSchema["enum"]?.arrayValue?.count == 1)
            tags.insert(tag)
            let original = try #require(source.first { $0["properties"]?["type"]?["const"] == .string(tag) })
            let target: JSONValue
            if let ref = original["$ref"]?.stringValue {
                target = try #require(sourceDefs[String(ref.dropFirst("#/$defs/".count))])
            } else {
                target = original
            }
            let expectedProperties = Set(target["properties"]?.objectValue?.keys.map { $0 } ?? []).union(["type"])
            #expect(Set(branch["properties"]?.objectValue?.keys.map { $0 } ?? []) == expectedProperties)
            let expectedRequired = Set(target["required"]?.arrayValue ?? []).union([.string("type")])
            #expect(Set(branch["required"]?.arrayValue ?? []) == expectedRequired)
            if tag == "marker" { marker = branch }
        }
        #expect(tags == ["fill", "hatch", "pattern", "stroke", "marker", "svg_marker", "label", "knockout"])
        let stroke = try Self.resolved(#require(marker?["properties"]?["stroke"]), in: schema)
        #expect(stroke["properties"]?["type"] == nil, "the marker's nested stroke remains an untagged StrokeSymbol")
    }
}
